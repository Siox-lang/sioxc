//! Recursive-descent parser: [`Token`] stream -> [`Module`] AST.
//!
//! Spec Stage 2 work items: module-item parser, type parser, expression
//! parser, statement parser, attribute parser, entity/impl/trait/struct/enum
//! parsers, instance-construction parser, pattern parser. Acceptance:
//! valid examples parse, invalid syntax yields useful spans, recovery works,
//! and the pretty-printer round-trips simple examples.
//!
//! Notes on a few intentional simplifications:
//! - `Comment` trivia is stripped on construction; the grammar never sees it.
//! - `a::b` is greedily a path; name resolution distinguishes namespaces,
//!   static members and attributes. Complex receivers use [`Expr::SysAttr`].
//! - Float / hex-string literal tokens map to [`Expr::Int`] (which stores raw
//!   text); a dedicated literal node can be added when a later stage needs it.

use crate::diag::lints::{Level, LintDirective};
use crate::diag::{Applicability, Diagnostic, DiagnosticSink, FileId, Span, SuggestionEdit};
use crate::syntax::ast::*;
use crate::syntax::cfg::CfgSet;
use crate::syntax::token::{Token, TokenKind};
use std::collections::HashMap;
use std::rc::Rc;

/// Keep diagnostic construction off the recursive parsing/expansion stack.
#[cold]
#[inline(never)]
pub(crate) fn report_retired_attribute(sink: &mut DiagnosticSink, span: Span) {
    sink.emit(
        Diagnostic::error("attribute access uses `::`, not `'`")
            .with_code(crate::diag::codes::RETIRED_ATTRIBUTE_ACCESS)
            .at(span)
            .suggest(span, "::", Applicability::MachineApplicable),
    );
}

/// The retired postfix array type `T[2][3]`: Rust's `[[T; 2]; 3]`. The
/// fix is offered where the source text is at hand (not in a macro body).
#[cold]
#[inline(never)]
fn report_retired_array_suffix(
    sink: &mut DiagnosticSink,
    span: Span,
    base: Option<&str>,
    indices: &[Option<String>],
    applicability: Applicability,
) {
    let replacement = base.map(|base| {
        indices
            .iter()
            .fold(base.to_string(), |inner, index| match index {
                Some(index) => format!("[{inner}; {index}]"),
                None => format!("[{inner}]"),
            })
    });
    let mut diagnostic = Diagnostic::error(match &replacement {
        Some(replacement) => format!("array types are written `{replacement}`"),
        None => "array types are written `[T; N]`".to_string(),
    })
    .with_code(crate::diag::codes::RETIRED_ARRAY_SUFFIX)
    .at(span)
    .help("an array type is `[T; N]`, `[T; lo..hi]` or unconstrained `[T]`, nested outside-in");
    if let Some(replacement) = replacement {
        diagnostic = diagnostic.suggest(span, replacement, applicability);
    }
    if applicability == Applicability::MaybeIncorrect {
        diagnostic = diagnostic
            .note("if the element name is a packed vector family, put its width in angle brackets");
    }
    sink.emit(diagnostic);
}

#[cold]
#[inline(never)]
fn report_retired_vector_suffix(sink: &mut DiagnosticSink, span: Span, fixed: Option<String>) {
    let mut diagnostic = Diagnostic::error("a vector's bounds go in angle brackets: `unsigned<8>`")
        .with_code(crate::diag::codes::RETIRED_ARRAY_SUFFIX)
        .at(span)
        .help("write `unsigned<8>` for a width or `unsigned<7..0>` for a range");
    if let Some(fixed) = fixed {
        diagnostic = diagnostic.suggest(span, fixed, Applicability::MachineApplicable);
    }
    sink.emit(diagnostic);
}

/// One position of a tuple `let` before it is declared.
enum LetPattern {
    /// `name` or `name: T`; `_` binds nothing.
    Name(Ident, Option<Type>),
    /// A nested `(..)`, with its span.
    Tuple(Vec<LetPattern>, Span),
}

/// Declare each name in a tuple `let` and return the assignment target
/// that stands for the whole pattern.
fn declare_let_pattern(pattern: LetPattern, whole: Option<&Type>, lets: &mut Vec<LetDecl>) -> Expr {
    match pattern {
        LetPattern::Name(name, ty) => {
            // A missing type is reported by the checker, as for any
            // `let`; the declaration's span is the name's, which is how
            // it tells a tuple position from a whole `let`.
            if name.text != "_" {
                lets.push(LetDecl {
                    attrs: Vec::new(),
                    name: name.clone(),
                    ty: ty.or_else(|| whole.cloned()),
                    value: None,
                    span: name.span,
                    is_static: false,
                });
            }
            Expr::Path(Path {
                span: name.span,
                segments: vec![name],
            })
        }
        LetPattern::Tuple(elems, tuple_span) => {
            let arity = elems.len();
            let elems = elems
                .into_iter()
                .enumerate()
                .map(|(index, elem)| {
                    // A written tuple type gives each position its own
                    // type; any other (an alias, `Pair<A, B>`) is read
                    // once aliases are expanded (`position_type`).
                    let ty = whole.map(|whole| match whole {
                        Type::Tuple { elems: types, .. } if types.len() == arity => {
                            types[index].clone()
                        }
                        other => position_type(other, index),
                    });
                    declare_let_pattern(elem, ty.as_ref(), lets)
                })
                .collect();
            Expr::Tuple {
                elems,
                span: tuple_span,
            }
        }
    }
}

/// A statement in implementation-member position.
fn impl_item_of(statement: Stmt) -> ImplItem {
    match statement {
        Stmt::Let(declaration) => ImplItem::Let(declaration),
        other => ImplItem::Stmt(other),
    }
}

/// The custom operators each source file sees: its own and those of the files
/// it reaches by `use` (language spec 3.25). An operator is read under the
/// table of the file its token was written in, so a macro body keeps its own
/// module's operators wherever it expands.
pub type FileOperators = HashMap<FileId, VisibleOperators>;

/// One file's visible custom operators: symbol to precedence.
pub type VisibleOperators = Rc<HashMap<String, u8>>;

/// Lightweight declaration pass used before the full Pratt parse. It finds
/// `impl BinaryOperator<"symbol", ...>` blocks with a precedence without parsing their
/// bodies, producing the operator table needed to group expressions.
pub fn discover_custom_operators(src: &str, tokens: &[Token]) -> HashMap<String, u8> {
    let text = |t: &Token| &src[t.span.start as usize..t.span.end as usize];
    let mut out = HashMap::new();
    let mut i = 0;
    let mut pending_precedence = None;
    while i < tokens.len() {
        if tokens[i].kind == TokenKind::Comment {
            i += 1;
            continue;
        }
        if tokens[i].kind == TokenKind::Pound {
            let mut j = i + 1;
            while j < tokens.len() && tokens[j].kind != TokenKind::RBracket {
                if tokens[j].kind == TokenKind::Ident && text(&tokens[j]) == "precedence" {
                    let mut k = j + 1;
                    while k < tokens.len() && tokens[k].kind != TokenKind::RBracket {
                        if tokens[k].kind == TokenKind::Int {
                            pending_precedence =
                                text(&tokens[k]).replace('_', "").parse::<u8>().ok();
                            break;
                        }
                        k += 1;
                    }
                }
                j += 1;
            }
            i = j.saturating_add(1);
            continue;
        }
        if tokens[i].kind == TokenKind::Pub && pending_precedence.is_some() {
            i += 1;
            continue;
        }
        let pending = pending_precedence.take();
        if tokens[i].kind == TokenKind::Impl {
            // The header runs to the body's `{`: generic parameters with
            // bounds pushed `BinaryOperator<"^^", ..>` past a fixed 20-token
            // window, and the operator went undeclared (#583).
            let limit = tokens[i..]
                .iter()
                .position(|token| token.kind == TokenKind::LBrace)
                .map_or(tokens.len(), |offset| i + offset);
            let mut j = i + 1;
            while j < limit {
                let contract = (tokens[j].kind == TokenKind::Ident)
                    .then(|| text(&tokens[j]))
                    .filter(|name| matches!(*name, "BinaryOperator" | "UnaryOperator"));
                if let Some(contract) = contract {
                    while j < limit && tokens[j].kind != TokenKind::StrLit {
                        j += 1;
                    }
                    if j < limit {
                        let symbol = text(&tokens[j]).trim_matches('"').to_string();
                        // `#[precedence = N]` before the impl, or the binding
                        // `attr precedence = N;` inside its body.
                        let precedence = pending.or_else(|| body_precedence(src, tokens, j));
                        // A reserved grammar symbol (`=`, `::`, …) must not enter
                        // the custom-operator table, or it would shadow the
                        // language's own use of the token; the type checker
                        // reports the impl as an error instead.
                        if let Some(precedence) = precedence {
                            if !crate::syntax::ast::is_reserved_operator(&symbol) {
                                // A prefix operator has a key of its own.
                                let key = if contract == "UnaryOperator" {
                                    crate::syntax::ast::unary_operator_key(&symbol)
                                } else {
                                    symbol
                                };
                                out.insert(key, precedence);
                            }
                        }
                    }
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
    out
}

/// The `N` of an `attr precedence = N;` binding directly inside the impl body
/// that opens after token `from`, if there is one.
fn body_precedence(src: &str, tokens: &[Token], from: usize) -> Option<u8> {
    let text = |t: &Token| &src[t.span.start as usize..t.span.end as usize];
    let open = (from..tokens.len()).find(|&k| tokens[k].kind == TokenKind::LBrace)?;
    let mut depth = 0usize;
    let mut k = open;
    while k < tokens.len() {
        match tokens[k].kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return None;
                }
            }
            TokenKind::Attr if depth == 1 => {
                let shape: Vec<&Token> = tokens[k + 1..]
                    .iter()
                    .filter(|t| t.kind != TokenKind::Comment)
                    .take(3)
                    .collect();
                if let [name, eq, value] = shape[..] {
                    if name.kind == TokenKind::Ident
                        && text(name) == "precedence"
                        && eq.kind == TokenKind::Eq
                        && value.kind == TokenKind::Int
                    {
                        return text(value).replace('_', "").parse::<u8>().ok();
                    }
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

/// What an `attr` item turned out to be once its shape was seen.
enum AttrItem {
    Decl(AttrDecl),
    Binding(AttrBinding),
}

/// How deeply expressions and blocks may nest. A recursive-descent parser has
/// no natural bound, so deeply nested input — or *unbalanced* input that looks
/// deeply nested, like a run of unclosed `(` — recursed until the stack
/// overflowed and the process aborted, with no diagnostic at all. Real
/// programs nest single digits deep. The bound has to hold on the *smallest*
/// stack the parser runs on, not the main thread's: a 2MB thread (a Rust test
/// thread, and plausibly a language-server worker) gives out well before the
/// 8MB main thread does, so this is set from the former.
const MAX_NESTING: u32 = 128;

/// Builds an AST from a token stream.
///
/// Parsing is best-effort: on an unexpected token the parser emits a
/// diagnostic and resynchronizes rather than stopping, so one run reports many
/// problems and later stages still receive a usable partial tree.
pub struct Parser<'a> {
    /// Source text, for slicing a token's lexeme back out.
    src: &'a str,
    /// The token stream being consumed.
    tokens: Vec<Token>,
    /// Index of the next token.
    pos: usize,
    /// Where parse diagnostics are emitted.
    sink: &'a mut DiagnosticSink,
    /// Each file's custom operators, discovered from its transitive import
    /// graph before this parse begins.
    custom_operators: Option<&'a FileOperators>,
    /// Lint directives (`#[allow(...)]`) read by the last `parse_attrs`,
    /// waiting for the item or statement they govern.
    pending_lints: Vec<LintDirective>,
    /// Every `use` read in a block, for the module.
    block_uses: Vec<Using>,
    /// Every lint directive with its governed extent, for the module.
    lints: Vec<LintDirective>,
    /// Current expression/block nesting, against `MAX_NESTING`.
    depth: u32,
    /// Whether the depth limit has already been reported, so one over-deep
    /// expression yields one diagnostic rather than one per level.
    depth_reported: bool,
    /// Inside a process or function body, where `for` and `if` are control
    /// flow rather than structure and so take no label.
    sequential: u32,
    /// Nesting depth of the statements directly in the innermost process or
    /// function body, where a `static let` may stand.
    body_depth: u32,
    /// Set by `static` for the `let` it introduces.
    static_let: bool,
    /// Each token's text, for a parser over macro tokens: they come from
    /// several files, and hygiene may have renamed an identifier.
    texts: Option<Vec<String>>,
    /// Identifier tokens read as other text, by span: a dependency mounted
    /// under an alias (`--module serial=…` of `module uart;`) reads its own
    /// root as the alias, its spans still those of the file (#911).
    renamed: HashMap<Span, String>,
    /// A composite expansion may contain leaves from several source files.
    expansion_site: Option<Span>,
    /// Index of the token consumed last, where text lookups start.
    last: usize,
    /// The argument tokens of every `name!(…)` read so far.
    macro_args: MacroArgTable,
    /// The statements after the first of a group `let a, b: T = v;` or a
    /// tuple `let (q: A, r: B) = e;`, waiting for the loop collecting items
    /// or statements to take them.
    grouped_lets: Vec<Stmt>,
    /// This file's vector families, `#[vector] struct Word([Logic]);`: their
    /// width goes in angle brackets (`Word<8>`). A family of another file is
    /// an ordinary applied type here, which `resolve::families` sizes.
    families: std::collections::HashSet<String>,
    /// The set conditional-compilation options (`--cfg`, host facts).
    /// Shared, and kept small: nested macro expansions each hold a parser
    /// on the stack.
    cfg: Rc<CfgSet>,
    /// Token indices where an attribute list with a false `#[cfg(..)]`
    /// began: the item, member or statement parsed from there is dropped.
    cfg_off: Vec<usize>,
}

impl<'a> Parser<'a> {
    /// A parser over `tokens`, reporting into `sink`.
    ///
    /// Comment and [`TokenKind::Unknown`] trivia are stripped here so the
    /// grammar never has to skip them; the lexer has already reported the
    /// latter.
    pub fn new(src: &'a str, tokens: Vec<Token>, sink: &'a mut DiagnosticSink) -> Self {
        // Strip comment trivia so the grammar can ignore it. The trailing `Eof`
        // is always kept.
        //
        // `Unknown` goes with it. The lexer has already reported that run of
        // unrecognized input, so every rule that met one added diagnostics
        // about a name or separator it could not find *after* the real cause
        // had been named — one stray token cost three to eight errors
        // depending on which list it landed in. Dropping it here fixes every
        // list at once, rather than teaching each of them the same lesson.
        let tokens: Vec<Token> = tokens
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Comment | TokenKind::Unknown))
            .collect();
        let mut parser = Parser {
            src,
            tokens,
            pos: 0,
            sink,
            custom_operators: None,
            pending_lints: Vec::new(),
            lints: Vec::new(),
            block_uses: Vec::new(),
            depth: 0,
            depth_reported: false,
            sequential: 0,
            body_depth: 0,
            static_let: false,
            texts: None,
            renamed: HashMap::new(),
            expansion_site: None,
            last: 0,
            macro_args: HashMap::new(),
            grouped_lets: Vec::new(),
            families: std::collections::HashSet::new(),
            cfg: Rc::default(),
            cfg_off: Vec::new(),
        };
        parser.scan_families();
        parser
    }

    /// Record the file's vector families (see [`Parser::families`]): each
    /// `#[vector] [pub] struct Name(`.
    fn scan_families(&mut self) {
        let kinds: Vec<&TokenKind> = self.tokens.iter().map(|token| &token.kind).collect();
        let text = |at: usize| {
            let span = self.tokens[at].span;
            self.src.get(span.start as usize..span.end as usize)
        };
        let mut names = Vec::new();
        for at in 0..kinds.len().saturating_sub(5) {
            if !(matches!(kinds[at], TokenKind::Pound)
                && matches!(kinds[at + 1], TokenKind::LBracket)
                && text(at + 2) == Some("vector")
                && matches!(kinds[at + 3], TokenKind::RBracket))
            {
                continue;
            }
            let mut next = at + 4;
            if matches!(kinds.get(next), Some(TokenKind::Pub)) {
                next += 1;
            }
            // A generic family (`ufixed<W, F>`) is sized by its parameters.
            if matches!(kinds.get(next), Some(TokenKind::Struct))
                && matches!(kinds.get(next + 1), Some(TokenKind::Ident))
                && matches!(kinds.get(next + 2), Some(TokenKind::LParen))
            {
                names.extend(text(next + 1));
            }
        }
        self.families = names.into_iter().map(str::to_string).collect();
    }

    fn is_family(&self, path: &Path) -> bool {
        path.segments.len() == 1 && self.families.contains(&path.segments[0].text)
    }

    /// A parser over a macro expansion's tokens. `sequential` says whether
    /// the expansion lands inside a process or function body; `at` is where
    /// an empty stream ends.
    pub fn from_macro_tokens(
        tokens: &[MacroToken],
        sink: &'a mut DiagnosticSink,
        operators: Option<&'a FileOperators>,
        sequential: bool,
        at: Span,
    ) -> Self {
        let end = tokens.last().map_or(at, |t| Span {
            start: t.span.end,
            ..t.span
        });
        let mut stream: Vec<Token> = tokens
            .iter()
            .map(|t| Token {
                kind: t.kind.clone(),
                span: t.span,
            })
            .collect();
        stream.push(Token {
            kind: TokenKind::Eof,
            span: end,
        });
        let mut parser = Parser::new("", stream, sink);
        parser.custom_operators = operators;
        let mut texts: Vec<String> = tokens.iter().map(|t| t.text.clone()).collect();
        texts.push(String::new());
        parser.texts = Some(texts);
        parser.expansion_site = Some(at);
        parser.sequential = u32::from(sequential);
        parser
    }

    /// `first.to(last)`, except across files inside a macro expansion: a
    /// cross-file range has no byte extent, so it covers the call site, while
    /// leaf spans keep their own provenance.
    fn cover_span(&self, first: Span, last: Span) -> Span {
        if first.file != last.file {
            if let Some(site) = self.expansion_site {
                return Span {
                    expansion: first.expansion.max(last.expansion),
                    ..site
                };
            }
        }
        first.to(last)
    }

    /// The whole token stream as one expression.
    pub fn expansion_expr(&mut self) -> Expr {
        let expr = self.parse_expr(false);
        self.expect_expansion_end();
        expr
    }

    /// The whole token stream as statements.
    pub fn expansion_stmts(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            let statement_start = self.span();
            let begin = self.pos;
            for attr in self.parse_attrs() {
                self.error_at(
                    attr.span,
                    "only a lint directive (`#[allow(...)]`, …) can be applied to a statement",
                );
            }
            let stmt = self.parse_stmt();
            let mut grouped = std::mem::take(&mut self.grouped_lets);
            if !self.cfg_removed(begin) {
                stmts.push(stmt);
                stmts.append(&mut grouped);
            }
            self.close_lint_scope(statement_start);
            if self.pos == before {
                self.bump();
            }
        }
        stmts
    }

    /// The whole token stream as implementation members.
    pub fn expansion_impl_items(&mut self) -> Vec<ImplItem> {
        let mut items = Vec::new();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            let item_start = self.span();
            if let Some(item) = self.parse_impl_item() {
                items.push(item);
            }
            items.extend(self.grouped_lets.drain(..).map(impl_item_of));
            self.close_lint_scope(item_start);
            if self.pos == before {
                self.bump();
            }
        }
        items
    }

    /// The whole token stream as module items.
    pub fn expansion_items(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            let item_start = self.span();
            let begin = self.pos;
            match self.parse_item() {
                Some(_) if self.cfg_removed(begin) => {}
                Some(item) => items.push(item),
                None => self.recover_to_item_boundary(),
            }
            self.close_lint_scope(item_start);
            if self.pos == before {
                self.bump();
            }
        }
        items
    }

    /// Whether the whole token stream is exactly one `kind` fragment. Run it
    /// over a scratch sink: only the answer matters.
    pub fn is_fragment(&mut self, kind: FragmentKind) -> bool {
        match kind {
            FragmentKind::Tokens => return true,
            FragmentKind::Expr => {
                self.parse_expr(false);
            }
            FragmentKind::Ident => {
                if !self.at(TokenKind::Ident) {
                    return false;
                }
                self.bump();
            }
            FragmentKind::Type => {
                self.parse_type();
            }
            FragmentKind::Path => {
                if !matches!(self.kind(), TokenKind::Ident | TokenKind::Super) {
                    return false;
                }
                self.parse_path();
            }
            FragmentKind::Stmt => {
                // A statement fragment is written without its `;`.
                if matches!(
                    self.kind(),
                    TokenKind::If | TokenKind::Match | TokenKind::For
                ) {
                    self.parse_stmt();
                    self.grouped_lets.clear();
                } else {
                    self.parse_expr(false);
                    if self.eat(TokenKind::Eq) {
                        self.parse_expr(false);
                    }
                }
            }
            FragmentKind::Item => {
                if self.parse_item().is_none() {
                    return false;
                }
            }
        }
        self.at(TokenKind::Eof) && !self.sink.has_errors()
    }

    /// The argument tokens of the `name!(…)` calls this parser read.
    pub fn take_macro_args(&mut self) -> MacroArgTable {
        std::mem::take(&mut self.macro_args)
    }

    /// The lint directives this parser read, with their extents.
    pub fn take_lints(&mut self) -> Vec<LintDirective> {
        std::mem::take(&mut self.lints)
    }

    fn expect_expansion_end(&mut self) {
        if !self.at(TokenKind::Eof) {
            self.error_here("this macro's expansion continues past one expression");
        }
    }

    /// Supply custom textual operators discovered before full expression
    /// parsing. Values use the parser's binding-power scale.
    pub fn with_custom_operators(mut self, operators: &'a FileOperators) -> Self {
        self.custom_operators = Some(operators);
        self
    }

    /// The custom operators the file of `span` sees, by symbol.
    fn operators_at(&self, span: Span) -> Option<&'a HashMap<String, u8>> {
        self.custom_operators?.get(&span.file).map(Rc::as_ref)
    }

    /// Read the identifiers at these spans as the given text (#911).
    pub fn with_renamed(mut self, renamed: HashMap<Span, String>) -> Self {
        self.renamed = renamed;
        self
    }

    /// Supply the conditional-compilation options `#[cfg]` and `cfg!` test.
    pub fn with_cfg(mut self, cfg: &CfgSet) -> Self {
        self.cfg = Rc::new(cfg.clone());
        self
    }

    /// Share already-allocated options, in place: a by-value builder would
    /// add a parser-sized temporary to every nested macro expansion's frame.
    pub fn share_cfg(&mut self, cfg: &Rc<CfgSet>) {
        self.cfg = Rc::clone(cfg);
    }

    /// Whether the attribute list read at `begin` held a false `#[cfg]`,
    /// forgetting it.
    fn cfg_removed(&mut self, begin: usize) -> bool {
        // Stacked false `#[cfg(a)] #[cfg(b)]` record `begin` once each (#892).
        let before = self.cfg_off.len();
        self.cfg_off.retain(|&at| at != begin);
        self.cfg_off.len() != before
    }

    /// The value of a whole token stream read as one cfg predicate: a
    /// `cfg!(..)` call's arguments, which macro expansion evaluates.
    pub fn cfg_predicate_value(&mut self) -> bool {
        let value = self.parse_cfg_predicate();
        if !self.at(TokenKind::Eof) {
            self.error_here("`cfg!` takes one predicate");
        }
        value
    }

    // --- top level ----------------------------------------------------------

    /// Parse one source file: `module <path>;` followed by its items.
    ///
    /// Always returns a [`Module`], partial if the source did not parse
    /// cleanly; check the sink for errors.
    pub fn parse_module(&mut self) -> Module {
        let start = self.span();
        self.expect(TokenKind::Module, "to begin a module");
        let path = self.parse_path();
        self.expect(TokenKind::Semi, "after the module path");

        // `#![allow(...)]` right after the module path governs the module.
        let mut inner = Vec::new();
        while self.at(TokenKind::Pound) && self.kind_at(self.pos + 1) == &TokenKind::Bang {
            let directive_start = self.span();
            self.bump(); // `#`
            self.bump(); // `!`
            self.expect(TokenKind::LBracket, "to open an inner directive");
            let word = self.parse_path();
            match self.parse_lint_directive(directive_start, &word) {
                Some(directive) => inner.push(directive),
                None => {
                    self.error_at(
                        word.span,
                        "only a lint level (`allow`, `warn`, `deny`, `forbid`) can be an \
                         inner `#![...]` directive",
                    );
                    while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
                        self.bump();
                    }
                    self.eat(TokenKind::RBracket);
                }
            }
        }

        let mut items = Vec::new();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            let item_start = self.span();
            let begin = self.pos;
            match self.parse_item() {
                Some(_) if self.cfg_removed(begin) => {}
                Some(item) => items.push(item),
                None => self.recover_to_item_boundary(),
            }
            self.close_lint_scope(item_start);
            // Guarantee forward progress even if a sub-parser consumed nothing.
            if self.pos == before {
                self.bump();
            }
        }
        let span = self.cover_span(start, self.prev_span());
        for mut directive in inner {
            directive.scope = span;
            self.lints.push(directive);
        }
        Module {
            path,
            items,
            lints: std::mem::take(&mut self.lints),
            span,
            macro_args: std::mem::take(&mut self.macro_args),
            derived_files: Vec::new(),
            block_uses: std::mem::take(&mut self.block_uses),
        }
    }

    /// Give the lint directives written since `start` the extent parsed
    /// since then: the item or statement they precede. Directives of an
    /// enclosing item were written before `start` and wait for its scope.
    fn close_lint_scope(&mut self, start: Span) {
        if self.pending_lints.is_empty() {
            return;
        }
        let scope = self.cover_span(start, self.prev_span());
        let (inside, outer): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_lints)
            .into_iter()
            .partition(|directive| directive.span.start >= start.start);
        self.pending_lints = outer;
        for mut directive in inside {
            directive.scope = scope;
            self.lints.push(directive);
        }
    }

    /// After `#[` and a path: if the path is a lint level, the rest of a
    /// `level(lint, ...)]` directive. `None` (consuming nothing) otherwise.
    fn parse_lint_directive(&mut self, start: Span, word: &Path) -> Option<LintDirective> {
        let level = match &word.segments[..] {
            [only] => Level::from_word(&only.text)?,
            _ => return None,
        };
        let mut names = Vec::new();
        if self.eat(TokenKind::LParen) {
            while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                let name = self.parse_ident();
                names.push((name.text, name.span));
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "to close a lint list");
        } else {
            self.sink.emit(
                Diagnostic::error(format!("malformed lint directive `#[{}]`", level.word()))
                    .with_code(crate::diag::codes::MALFORMED_LINT_DIRECTIVE)
                    .at(word.span)
                    .help(format!(
                        "name the lints it applies to: `#[{}(unused_signal)]`",
                        level.word()
                    )),
            );
            while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
                self.bump();
            }
        }
        self.expect(TokenKind::RBracket, "to close a directive");
        Some(LintDirective {
            level,
            word: word.span,
            names,
            span: self.cover_span(start, self.prev_span()),
            scope: start,
        })
    }

    /// Parse one top-level item. `None` after unrecoverable junk, having already
    /// reported and resynchronized.
    fn parse_item(&mut self) -> Option<Item> {
        let attrs = self.parse_attrs();
        let item_start = self.span();
        let is_pub = self.eat(TokenKind::Pub);
        let is_extern = self.eat(TokenKind::Extern);

        // `extern "C" { fn ...; }` — a foreign-function block.
        if is_extern && self.at(TokenKind::StrLit) {
            let start = self.span();
            if is_pub {
                self.error_at(
                    self.prev_span(),
                    "an extern block has no visibility; mark its functions `pub` individually",
                );
            }
            let t = self.bump();
            let abi = self.text_of(t.span).trim_matches('"').to_string();
            // "intrinsic" is the compiler's own (`core::intrinsics`), and
            // "runtime" the simulator's (`std::sim`, `std::fs`).
            if !matches!(abi.as_str(), "C" | "intrinsic" | "runtime") {
                self.error_at(t.span, "only the \"C\" ABI is supported");
            }
            self.expect(TokenKind::LBrace, "to open an extern block");
            let mut fns = Vec::new();
            while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                let before = self.pos;
                let fn_is_pub = self.eat(TokenKind::Pub);
                if self.eat(TokenKind::Fn) {
                    let fstart = self.span();
                    let name = self.parse_ident();
                    self.reject_operator_word(&name);
                    let f = self.parse_fn_after_name(fstart, name, fn_is_pub);
                    if f.body.is_some() {
                        self.error_at(f.name.span, "extern functions have no body");
                    }
                    fns.push(f);
                } else {
                    self.error_here("expected `fn` declarations in an extern block");
                }
                if self.pos == before {
                    self.bump();
                }
            }
            self.expect(TokenKind::RBrace, "to close an extern block");
            return Some(Item::ExternBlock {
                abi,
                fns,
                span: self.cover_span(start, self.prev_span()),
            });
        }

        let at_fn = self.at(TokenKind::Fn);
        let (directives, attrs) = self.take_fn_directives(attrs, at_fn);
        // `#[derive(Eq, Ord)]` belongs to the struct that follows (derive
        // proposal); every other directive stays on entities and impls.
        let mut derives = Vec::new();
        let mut vector = false;
        let mut kept = Vec::new();
        for attr in attrs {
            if attr.directive && path_text(&attr.name) == "vector" {
                self.take_vector(&attr);
                vector = true;
                continue;
            }
            if path_text(&attr.name) != "derive" {
                kept.push(attr);
                continue;
            }
            if !self.at(TokenKind::Struct) {
                self.error_at(attr.span, "`#[derive(...)]` applies to a struct");
            }
            if let Some(Expr::Tuple { elems, .. }) = &attr.value {
                derives.extend(elems.iter().filter_map(|elem| match elem {
                    Expr::Path(path) => path.segments.last().cloned(),
                    _ => None,
                }));
            }
        }
        let attrs = kept;
        if !attrs.is_empty() && !matches!(self.kind(), TokenKind::Entity | TokenKind::Impl) {
            self.error_here("attributes are only allowed on entities and implementations");
        }

        if self.at(TokenKind::Static) {
            let marker = self.bump().span;
            let help = if self.at(TokenKind::Fn) {
                "a module function never has a receiver; remove `static`"
            } else {
                "module-level state is not available; declare it in a process or function"
            };
            self.sink.emit(
                Diagnostic::error("`static` belongs to implementation members and locals")
                    .at(marker)
                    .help(help),
            );
        }
        let item = match self.kind() {
            TokenKind::Use => Item::Using(self.parse_use(is_pub)),
            TokenKind::Type => Item::Using(self.parse_type_alias(is_pub)),
            TokenKind::Using => Item::Using(self.parse_using(is_pub)),
            TokenKind::Const => Item::Const(self.parse_const(is_pub)),
            TokenKind::Fn => {
                let start = self.span();
                self.bump();
                let name = self.parse_ident();
                self.reject_operator_word(&name);
                let mut function = self.parse_fn_after_name(start, name, is_pub);
                directives.apply(&mut function);
                Item::Fn(function)
            }
            TokenKind::Struct => {
                let mut declaration = self.parse_struct(is_pub, item_start, vector);
                declaration.derives = derives;
                Item::Struct(declaration)
            }
            TokenKind::View => Item::View(self.parse_view(is_pub)),
            TokenKind::Enum => Item::Enum(self.parse_enum(is_pub)),
            TokenKind::Entity => {
                let entity = self.parse_entity(attrs, is_pub, is_extern);
                let name = entity.name.text.clone();
                let after = Span {
                    start: entity.span.end,
                    end: entity.span.end,
                    ..entity.span
                };
                self.reject_metadata(
                    &entity.attrs,
                    Some(&name),
                    Some(after),
                    "after the entity, write",
                );
                Item::Entity(entity)
            }
            TokenKind::Impl => {
                if is_pub {
                    self.error_at(
                        self.prev_span(),
                        "an `impl` block has no visibility; mark inherent methods `pub` individually",
                    );
                }
                Item::Impl(self.parse_impl(attrs))
            }
            TokenKind::Trait => Item::Trait(self.parse_trait(is_pub)),
            TokenKind::Macro => Item::Macro(self.parse_macro(is_pub)),
            TokenKind::Ident | TokenKind::Super if self.at_macro_call() => {
                let path = self.parse_path();
                self.bump(); // `!`
                let args = self.capture_macro_args();
                let span = self.cover_span(path.span, self.prev_span());
                if args.delim != MacroDelim::Brace {
                    self.expect(TokenKind::Semi, "after a macro invocation");
                }
                self.macro_args.entry(span).or_default().push(args);
                Item::MacroCall { path, span }
            }
            TokenKind::Attr => match self.parse_attr(is_pub) {
                AttrItem::Decl(declaration) if declaration.targets.is_empty() => {
                    self.error_at(
                        declaration.span,
                        "a module-level attribute names its targets (`for let, port`); \
                         a type attribute is declared inside the type's implementation",
                    );
                    Item::AttrDecl(declaration)
                }
                AttrItem::Decl(declaration) => Item::AttrDecl(declaration),
                AttrItem::Binding(binding) => Item::AttrBinding(binding),
            },
            _ => {
                self.error_here(
                    "expected an item (use, type, const, fn, struct, view, enum, entity, impl, trait, attr, macro)",
                );
                return None;
            }
        };
        Some(item)
    }

    /// Skip tokens until something that can begin a new item, so one bad item
    /// yields one diagnostic rather than a cascade.
    fn recover_to_item_boundary(&mut self) {
        while !self.at(TokenKind::Eof) {
            if matches!(
                self.kind(),
                TokenKind::Pound
                    | TokenKind::Pub
                    | TokenKind::Extern
                    | TokenKind::Using
                    | TokenKind::Use
                    | TokenKind::Type
                    | TokenKind::Fn
                    | TokenKind::Const
                    | TokenKind::Struct
                    | TokenKind::View
                    | TokenKind::Enum
                    | TokenKind::Entity
                    | TokenKind::Impl
                    | TokenKind::Trait
                    | TokenKind::Attr
                    | TokenKind::Macro
            ) {
                return;
            }
            let was_semi = self.at(TokenKind::Semi);
            self.bump();
            if was_semi {
                return;
            }
        }
    }

    // --- attributes ---------------------------------------------------------

    /// Parse any run of `#[...]` attribute applications.
    /// A `cfg` predicate, evaluated against the set options: `name`, `name =
    /// "value"`, `all(..)`, `any(..)` or `not(..)`.
    fn parse_cfg_predicate(&mut self) -> bool {
        let name = self.parse_ident();
        if self.at(TokenKind::LParen) && matches!(name.text.as_str(), "all" | "any" | "not") {
            self.bump();
            let mut values = Vec::new();
            while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                values.push(self.parse_cfg_predicate());
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "to close a cfg predicate");
            return match name.text.as_str() {
                "all" => values.iter().all(|value| *value),
                "any" => values.iter().any(|value| *value),
                _ => {
                    if values.len() != 1 {
                        self.error_at(name.span, "`not(..)` takes exactly one predicate");
                    }
                    !values.first().copied().unwrap_or(true)
                }
            };
        }
        if self.eat(TokenKind::Eq) {
            if !self.at(TokenKind::StrLit) {
                self.error_here("a cfg value is a string literal: `name = \"value\"`");
                return false;
            }
            let literal = self.bump();
            let value = self.text_of(literal.span).trim_matches('"').to_string();
            return self.cfg.contains(&name.text, Some(&value));
        }
        self.cfg.contains(&name.text, None)
    }

    fn parse_attrs(&mut self) -> Vec<Attr> {
        let begin = self.pos;
        let mut attrs = Vec::new();
        while self.at(TokenKind::Pound) {
            let start = self.span();
            self.bump(); // `#`
            if self.at(TokenKind::Bang) {
                self.error_here(
                    "an inner `#![...]` directive goes right after the module path, before any item",
                );
                self.bump();
            }
            self.expect(TokenKind::LBracket, "to open an attribute");
            let name = self.parse_path();
            if path_text(&name) == "cfg" {
                self.expect(TokenKind::LParen, "to open `#[cfg(...)]`");
                if !self.parse_cfg_predicate() {
                    self.cfg_off.push(begin);
                }
                self.expect(TokenKind::RParen, "to close `#[cfg(...)]`");
                self.expect(TokenKind::RBracket, "to close an attribute");
                continue;
            }
            if let Some(directive) = self.parse_lint_directive(start, &name) {
                self.pending_lints.push(directive);
                continue;
            }
            // `#[derive(Eq, Ord)]`: the traits, kept as a tuple of paths.
            if path_text(&name) == "derive" && self.eat(TokenKind::LParen) {
                let list = self.span();
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(Expr::Path(self.parse_path()));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "to close `#[derive(...)]`");
                self.expect(TokenKind::RBracket, "to close an attribute");
                attrs.push(Attr {
                    name,
                    value: Some(Expr::Tuple {
                        elems,
                        span: self.cover_span(list, self.prev_span()),
                    }),
                    span: self.cover_span(start, self.prev_span()),
                    directive: true,
                });
                continue;
            }
            // `#[inline(always)]`: the mode is kept as a path value.
            let directive = path_text(&name);
            if matches!(directive, "inline" | "track_caller") && self.eat(TokenKind::LParen) {
                let mode = self.parse_path();
                let close = format!("to close `#[{directive}(...)]`");
                self.expect(TokenKind::RParen, &close);
                self.expect(TokenKind::RBracket, "to close an attribute");
                attrs.push(Attr {
                    name,
                    value: Some(Expr::Path(mode)),
                    span: self.cover_span(start, self.prev_span()),
                    directive: true,
                });
                continue;
            }
            let value = if self.eat(TokenKind::Eq) {
                let value = self.parse_expr(false);
                if name.segments.len() == 1 && is_test_directive(&name.segments[0].text) {
                    self.sink.emit(
                        Diagnostic::error("a directive takes no value")
                            .at(expr_span(&value))
                            .help(format!(
                                "write `#[{}]`, or remove it",
                                name.segments[0].text
                            )),
                    );
                }
                Some(value)
            } else {
                None
            };
            self.expect(TokenKind::RBracket, "to close an attribute");
            attrs.push(Attr {
                name,
                value,
                span: self.cover_span(start, self.prev_span()),
                directive: true,
            });
        }
        attrs
    }

    /// `#[...]` is for compiler directives only: `#[test]` and the ones that
    /// say how a test runs. Metadata in it is reported with the binding that replaces it;
    /// the attribute stays in the tree so later stages still see it.
    fn reject_metadata(
        &mut self,
        attrs: &[Attr],
        object: Option<&str>,
        insert_at: Option<Span>,
        hint: &str,
    ) {
        for attr in attrs {
            let name = attr.name.segments.last().map_or("", |s| s.text.as_str());
            if is_test_directive(name) || is_fn_directive(attr) {
                continue;
            }
            let path = attr
                .name
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            let value = attr
                .value
                .as_ref()
                .map_or_else(|| "true".to_string(), crate::syntax::pretty::expr);
            let binding = match object {
                Some(object) => format!("attr {path} for {object} = {value};"),
                None => format!("attr {path} = {value};"),
            };
            let mut diagnostic = Diagnostic::error(format!(
                "`#[{path}]` is metadata; `#[...]` is only for compiler directives"
            ))
            .with_code(crate::diag::codes::METADATA_IN_DIRECTIVE)
            .at(attr.span)
            .help(format!("{hint} `{binding}`"));
            if let Some(original) = self
                .src
                .get(attr.span.start as usize..attr.span.end as usize)
                .filter(|text| {
                    self.texts.is_none() && text.starts_with("#[") && text.ends_with(']')
                })
            {
                // Copy value spelling rather than reprinting user expressions.
                let value = attr.value.as_ref().map_or(Some("true"), |_| {
                    // Expression spans omit grouping parentheses; use the whole value tail.
                    (attr.name.span.file == attr.span.file)
                        .then(|| {
                            self.src
                                .get(attr.name.span.end as usize..attr.span.end as usize - 1)
                        })
                        .flatten()?
                        .trim_start()
                        .strip_prefix('=')
                        .map(str::trim_start)
                });
                if let Some(value) = value {
                    let replacement = match object {
                        Some(object) => format!("attr {path} for {object} = {value};"),
                        None => format!("attr {path} = {value};"),
                    };
                    // Comments in the old wrapper may need to be relocated by hand.
                    let recovered = self.sink.diagnostics().iter().any(|diagnostic| {
                        diagnostic.severity == crate::diag::Severity::Error
                            && diagnostic.code != Some(crate::diag::codes::METADATA_IN_DIRECTIVE)
                    });
                    let applicability =
                        if recovered || original.contains("//") || original.contains("/*") {
                            Applicability::MaybeIncorrect
                        } else {
                            Applicability::MachineApplicable
                        };
                    if let Some(at) = insert_at {
                        diagnostic = diagnostic.suggest_edits(
                            vec![
                                SuggestionEdit {
                                    span: attr.span,
                                    replacement: String::new(),
                                },
                                SuggestionEdit {
                                    span: at,
                                    replacement: format!("\n{replacement}\n"),
                                },
                            ],
                            applicability,
                        );
                    }
                }
            }
            self.sink.emit(diagnostic);
        }
    }

    // --- use / type / const ------------------------------------------------

    /// Parse an import tree, the way Rust does, with renaming spelled `=`:
    /// `use a::b::C;`, `use L = a::b::C;`, `use a::{C, L = D, e::{F, self}};`,
    /// `use a::*;`. Paths may start with `self::` or `super::`. Nested groups
    /// are flattened into one list; each leaf keeps its `via` segments.
    fn parse_use(&mut self, is_pub: bool) -> Using {
        let start = self.span();
        self.bump(); // `use`
        let local = if self.at(TokenKind::Ident) && self.kind_at(self.pos + 1) == &TokenKind::Eq {
            let local = self.parse_ident();
            self.bump(); // `=`
            Some(local)
        } else {
            None
        };
        let path = self.parse_path();
        let mut names = Vec::new();
        let base = if local.is_none() && self.at_group_or_glob() {
            self.parse_use_suffix(Vec::new(), &mut names);
            path
        } else {
            // `use a::b::C;` — the last segment is the imported name.
            let mut segments = path.segments.clone();
            let name = segments.pop().unwrap_or_else(|| Ident {
                text: String::new(),
                span: path.span,
            });
            if segments.is_empty() {
                self.error_at(
                    path.span,
                    "an import names a module and an item in it: `use module::Item;`",
                );
            }
            names.push(ImportName {
                via: Vec::new(),
                name,
                local,
                glob: false,
                expanded: false,
            });
            Path {
                segments,
                span: path.span,
            }
        };
        self.expect(TokenKind::Semi, "after a `use`");
        Using {
            is_pub,
            kind: UsingKind::Import { base, names },
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Whether the cursor is at `::{` or `::*`, continuing an import path.
    fn at_group_or_glob(&self) -> bool {
        self.at(TokenKind::ColonColon)
            && matches!(
                self.kind_at(self.pos + 1),
                TokenKind::LBrace | TokenKind::Star
            )
    }

    /// After an import path: `::*` (a glob) or `::{ … }` (a group), each leaf
    /// recorded with the `via` segments leading to it.
    fn parse_use_suffix(&mut self, via: Vec<Ident>, out: &mut Vec<ImportName>) {
        self.bump(); // `::`
        if self.at(TokenKind::Star) {
            let star = self.bump();
            out.push(ImportName {
                via,
                name: Ident {
                    text: "*".to_string(),
                    span: star.span,
                },
                local: None,
                glob: true,
                expanded: false,
            });
            return;
        }
        self.bump(); // `{`
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            self.parse_import_member(&via, out);
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBrace, "to close an import list");
    }

    /// One member of an import group: `C`, `L = C`, `self`, `L = self`,
    /// `d::C`, `d::*`, or a nested group `d::{ … }`.
    fn parse_import_member(&mut self, via: &[Ident], out: &mut Vec<ImportName>) {
        if self.at(TokenKind::StrLit) {
            // Quoted operator-trait imports were removed with `impl "+"`.
            let name = self.parse_trait_name();
            out.push(ImportName {
                via: via.to_vec(),
                name,
                local: None,
                glob: false,
                expanded: false,
            });
            return;
        }
        let local = if (self.at(TokenKind::Ident)) && self.kind_at(self.pos + 1) == &TokenKind::Eq {
            let local = self.parse_ident();
            self.bump(); // `=`
            Some(local)
        } else {
            None
        };
        let path = self.parse_path();
        let mut segments = path.segments;
        if local.is_none() && self.at_group_or_glob() {
            let mut nested = via.to_vec();
            nested.append(&mut segments);
            self.parse_use_suffix(nested, out);
            return;
        }
        let name = segments.pop().unwrap_or_else(|| Ident {
            text: String::new(),
            span: self.prev_span(),
        });
        let mut full_via = via.to_vec();
        full_via.extend(segments);
        out.push(ImportName {
            via: full_via,
            name,
            local,
            glob: false,
            expanded: false,
        });
    }

    /// Parse a transparent type alias: `type Word = unsigned<32>;`, or generic
    /// `type Pair<T> = Packet<T>;`.
    fn parse_type_alias(&mut self, is_pub: bool) -> Using {
        let start = self.span();
        self.bump(); // `type`
        let name = self.parse_ident();
        let params = self.parse_params_opt();
        self.expect(TokenKind::Eq, "after a type alias name");
        let ty = self.parse_type();
        self.expect(TokenKind::Semi, "after a type alias");
        Using {
            is_pub,
            kind: UsingKind::Alias { name, params, ty },
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// The removed `using`: parse its old shape so later stages still see
    /// the import or alias, and report the `use`/`type` that replaces it.
    fn parse_using(&mut self, is_pub: bool) -> Using {
        let start = self.span();
        let keyword = self.bump(); // `using`
        let path = self.parse_path();

        let kind =
            if self.at(TokenKind::ColonColon) && self.kind_at(self.pos + 1) == &TokenKind::LBrace {
                self.bump(); // `::`
                self.bump(); // `{`
                let mut names = Vec::new();
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    names.push(ImportName {
                        via: Vec::new(),
                        name: self.parse_trait_name(),
                        local: None,
                        glob: false,
                        expanded: false,
                    });
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RBrace, "to close an import list");
                UsingKind::Import { base: path, names }
            } else if self.at(TokenKind::Eq) {
                self.bump(); // `=`
                let name = path.segments.last().cloned().unwrap_or_else(|| Ident {
                    text: String::new(),
                    span: path.span,
                });
                if path.segments.len() != 1 {
                    self.error_at(path.span, "an alias name must be a single identifier");
                }
                let ty = self.parse_type();
                UsingKind::Alias {
                    name,
                    params: Params::default(),
                    ty,
                }
            } else {
                let mut segments = path.segments.clone();
                let name = segments.pop().unwrap_or_else(|| Ident {
                    text: String::new(),
                    span: path.span,
                });
                UsingKind::Import {
                    base: Path {
                        segments,
                        span: path.span,
                    },
                    names: vec![ImportName {
                        via: Vec::new(),
                        name,
                        local: None,
                        glob: false,
                        expanded: false,
                    }],
                }
            };
        self.expect(TokenKind::Semi, "after a `using`");
        let using = Using {
            is_pub,
            kind,
            span: self.cover_span(start, self.prev_span()),
        };
        let replacement = crate::syntax::pretty::using_text(&using);
        let (what, keyword_now) = match using.kind {
            UsingKind::Import { .. } => ("an import", "`use`"),
            UsingKind::Alias { .. } => ("a type alias", "`type`"),
        };
        self.sink.emit(
            Diagnostic::error(format!(
                "`using` was split into `use` and `type`; this is {what}"
            ))
            .at(keyword.span)
            .help(format!("write `{replacement}` ({keyword_now})")),
        );
        using
    }

    /// Parse a `const` declaration.
    fn parse_const(&mut self, is_pub: bool) -> ConstDecl {
        let start = self.span();
        self.bump(); // `const`
        let name = self.parse_ident();
        self.expect(TokenKind::Colon, "before a const type");
        let ty = self.parse_type();
        self.expect(TokenKind::Eq, "before a const value");
        let value = self.parse_expr(false);
        self.expect(TokenKind::Semi, "after a const");
        ConstDecl {
            is_pub,
            name,
            ty,
            value,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    // --- struct / enum ------------------------------------------------------

    /// Parse a `struct`, including the newtype form `struct B(A);`.
    fn parse_struct(&mut self, is_pub: bool, start: Span, vector: bool) -> StructDecl {
        self.bump(); // `struct`
        let name = self.parse_ident();
        let params = self.parse_params_opt();
        // Newtype: `struct B(A);` — a distinct type over `A`'s representation
        // (spec 3.28). The form takes no body, so extension is not even
        // expressible, and it mirrors the constructor it declares: `B(x)`.
        let base = if self.eat(TokenKind::LParen) {
            let base = self.parse_type();
            self.expect(TokenKind::RParen, "to close a newtype base");
            self.expect(TokenKind::Semi, "after a newtype declaration");
            // An array (`struct Pair([unsigned<8>; 2])`) is no packed vector
            // unless the struct says `#[vector]`: it holds the array as its
            // position `.0`, as a tuple struct does.
            let array = matches!(base, Type::Indexed { vector: false, .. });
            let (base, fields) = if array && !vector {
                let span = crate::syntax::ast::type_span(&base);
                let field = Field {
                    is_pub,
                    name: Ident {
                        text: "0".to_string(),
                        span,
                    },
                    ty: base,
                    span,
                };
                (None, vec![field])
            } else {
                (Some(base), Vec::new())
            };
            return StructDecl {
                is_pub,
                name,
                params,
                base,
                fields,
                derives: Vec::new(),
                vector,
                span: self.cover_span(start, self.prev_span()),
            };
        } else {
            // `struct B : A` was the newtype form until parens replaced it.
            // Recognize it so the migration reads as one clear instruction
            // rather than "expected `{`" three tokens later.
            self.deprecated_colon_base("struct", &name.text)
        };
        self.expect(TokenKind::LBrace, "to open a struct body");
        let mut fields = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let fstart = self.span();
            let field_is_pub = self.eat(TokenKind::Pub);
            let fname = self.parse_ident();
            self.expect(TokenKind::Colon, "before a field type");
            let ty = self.parse_type();
            fields.push(Field {
                is_pub: field_is_pub,
                name: fname,
                ty,
                span: self.cover_span(fstart, self.prev_span()),
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBrace, "to close a struct body");
        StructDecl {
            is_pub,
            name,
            params,
            base,
            fields,
            derives: Vec::new(),
            vector,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse a `view` and its per-field directions.
    fn parse_view(&mut self, is_pub: bool) -> ViewDecl {
        let start = self.span();
        self.bump(); // `view`
        let name = self.parse_ident();
        let params = self.parse_params_opt();
        self.expect(TokenKind::For, "between a view name and its backing struct");
        let target = self.parse_type();
        self.expect(TokenKind::LBrace, "to open a view body");
        let mut fields = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let fstart = self.span();
            // `name direction` — the name leads, as everywhere else. A leading
            // direction is the older `out valid;` form; name the move once
            // instead of failing on `out` as a field name and cascading.
            if let Some(dir) = self.eat_direction() {
                let dir_span = self.prev_span();
                let name = self.parse_ident();
                self.sink.emit(
                    Diagnostic::error("a view field's direction goes after its name")
                        .at(self.cover_span(dir_span, self.prev_span()))
                        .help(format!(
                            "write `{} {}` — the name leads, as it does in a port",
                            name.text,
                            crate::syntax::pretty::dir_str(dir),
                        )),
                );
                if !self.at(TokenKind::RBrace) && !self.eat(TokenKind::Semi) {
                    self.expect(TokenKind::Comma, "after a view field");
                }
                fields.push(ViewField {
                    dir,
                    name,
                    span: self.cover_span(fstart, self.prev_span()),
                });
                continue;
            }
            let name = self.parse_ident();
            if self.eat(TokenKind::Colon) {
                self.error_here("view fields inherit their types from the backing struct");
                let _ = self.parse_type();
            }
            let Some(dir) = self.eat_direction() else {
                self.error_here("expected `in`, `out`, or `inout` after a view field name");
                self.bump();
                continue;
            };
            if !self.at(TokenKind::RBrace) {
                self.expect_member_separator("view field");
            }
            fields.push(ViewField {
                dir,
                name,
                span: self.cover_span(fstart, self.prev_span()),
            });
        }
        self.expect(TokenKind::RBrace, "to close a view body");
        ViewDecl {
            is_pub,
            name,
            params,
            target,
            fields,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse an `enum`, including the newtype form `enum Logic(ULogic);`.
    fn parse_enum(&mut self, is_pub: bool) -> EnumDecl {
        let start = self.span();
        self.bump(); // `enum`
        let name = self.parse_ident();
        // `enum Option<T> { .. }`: a sum type's type parameters.
        let params = self.parse_params_opt();
        // Newtype: `enum Logic(ULogic);` — the same variants under a new
        // nominal type (spec 3.28). Parenthesised like the struct form, and
        // like it takes no body, so an enum can never extend its base. The
        // parens sit on the enum's *name*, not on a variant, so there is no
        // clash with a payload-carrying variant should those ever land.
        let repr = if self.eat(TokenKind::LParen) {
            let base = self.parse_type();
            self.expect(TokenKind::RParen, "to close a newtype base");
            self.expect(TokenKind::Semi, "after a newtype declaration");
            return EnumDecl {
                is_pub,
                name,
                params,
                repr: Some(base),
                variants: Vec::new(),
                span: self.cover_span(start, self.prev_span()),
                sum_tag: false,
            };
        } else {
            self.deprecated_colon_base("enum", &name.text)
        };
        self.expect(TokenKind::LBrace, "to open an enum body");
        let mut variants = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let vstart = self.span();
            // Logic-literal variant names (`enum Bit { '0', '1' }`, spec Stage
            // 11) keep their quotes in the name text, matching use-site
            // literals.
            let vname = if self.at(TokenKind::CharacterLit) {
                let t = self.bump();
                Ident {
                    text: self.text_of(t.span).to_string(),
                    span: t.span,
                }
            } else {
                self.parse_ident()
            };
            // `Some(T)` / `Write { addr: A, data: D }`: a sum type's payload.
            let payload = if self.eat(TokenKind::LParen) {
                let mut types = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    types.push(self.parse_type());
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "to close a variant's payload");
                Some(VariantPayload::Tuple(types))
            } else if self.eat(TokenKind::LBrace) {
                let mut fields = Vec::new();
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    let field = self.parse_ident();
                    self.expect(TokenKind::Colon, "after a variant field's name");
                    fields.push((field, self.parse_type()));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RBrace, "to close a variant's fields");
                Some(VariantPayload::Struct(fields))
            } else {
                None
            };
            let value = if self.eat(TokenKind::Eq) {
                Some(self.parse_expr(false))
            } else {
                None
            };
            variants.push(EnumVariant {
                name: vname,
                value,
                payload,
                span: self.cover_span(vstart, self.prev_span()),
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBrace, "to close an enum body");
        EnumDecl {
            is_pub,
            name,
            params,
            repr,
            variants,
            span: self.cover_span(start, self.prev_span()),
            sum_tag: false,
        }
    }

    // --- entity -------------------------------------------------------------

    /// Parse an `entity` interface: its parameters and port list.
    fn parse_entity(&mut self, attrs: Vec<Attr>, is_pub: bool, is_extern: bool) -> EntityDecl {
        let start = self.span();
        self.bump(); // `entity`
        let name = self.parse_ident();
        let params = self.parse_params_opt();
        self.expect(TokenKind::LBrace, "to open an entity body");
        let mut ports = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let (port, terminated) = self.parse_port();
            ports.push(port);
            // A port that never reached its `;` leaves the rest of the line in
            // the stream, and each leftover token is then retried as a fresh
            // port — repeating the same three diagnostics per token. Skip to
            // the boundary so one malformed port reports once.
            if !terminated {
                self.recover_to_port_boundary();
            }
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RBrace, "to close an entity body");
        EntityDecl {
            attrs,
            is_pub,
            is_extern,
            name,
            params,
            ports,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parses one port. The flag reports whether it reached its terminating
    /// `,` — a port that did is a clean stopping point even if it errored
    /// earlier (`a Bit,`), so the caller must not then skip the next port.
    fn parse_port(&mut self) -> (Port, bool) {
        let start = self.span();
        // `name: Type direction` — a port reads like a struct field, with the
        // slot after the type holding either a direction (`clk: Bit in`) or a
        // view (`bus: Stream Source`, consumed by `parse_type`).
        //
        // A leading direction is the older `in clk: Bit;` form. Recognize it
        // and report the move once, rather than letting `in` fail as a port
        // name and cascade three more diagnostics across the same line.
        if let Some(dir) = self.eat_direction() {
            return self.legacy_leading_direction_port(start, dir);
        }
        if self.eat(TokenKind::Pub) {
            self.error_at(
                self.prev_span(),
                "entity ports are already part of the interface; remove `pub`",
            );
        }
        let name = self.parse_ident();
        self.expect(TokenKind::Colon, "before a port type");
        let ty = self.parse_type();
        let dir = self.eat_direction();
        // A trailing comma on the last port is optional, as in a struct.
        let terminated = self.at(TokenKind::RBrace) || self.expect_member_separator("port");
        let port = Port {
            dir,
            name,
            ty,
            attrs: Vec::new(),
            span: self.cover_span(start, self.prev_span()),
        };
        (port, terminated)
    }

    /// The `,` between two members of a brace-delimited body. A `;` there is
    /// the pre-migration separator, so it is consumed with a diagnostic that
    /// names the replacement — the alternative, "expected `,`", is accurate
    /// but leaves the reader to guess that the whole form changed.
    fn expect_member_separator(&mut self, what: &str) -> bool {
        if self.at(TokenKind::Semi) {
            let span = self.span();
            self.bump();
            self.sink.emit(
                Diagnostic::error(format!("a {what} is followed by `,`, not `;`"))
                    .at(span)
                    .help(
                        "every brace-delimited declaration in the language separates \
                         its members with commas, and the last one carries none",
                    ),
            );
            return true;
        }
        self.expect(TokenKind::Comma, &format!("after a {what}"))
    }

    /// The pre-migration port form, `in clk: Bit;`. Parsed in full so the
    /// entity still elaborates and later stages report on it, with one
    /// diagnostic naming the move instead of a cascade. The old `;` is
    /// accepted here as a terminator for the same reason — a file written
    /// against the old syntax should produce the one error that explains it.
    fn legacy_leading_direction_port(&mut self, start: Span, dir: Direction) -> (Port, bool) {
        let dir_span = self.prev_span();
        let name = self.parse_ident();
        self.expect(TokenKind::Colon, "before a port type");
        let ty = self.parse_type();
        self.sink.emit(
            Diagnostic::error("a port's direction goes after its type")
                .at(self.cover_span(dir_span, self.prev_span()))
                .help(format!(
                    "write `{}: {} {}` — a port reads like a struct field, with \
                     the slot after the type holding the direction",
                    name.text,
                    crate::syntax::pretty::type_str(&ty),
                    crate::syntax::pretty::dir_str(dir),
                )),
        );
        let terminated = self.at(TokenKind::RBrace)
            || self.eat(TokenKind::Semi)
            || self.expect(TokenKind::Comma, "after a port");
        let port = Port {
            dir: Some(dir),
            name,
            ty,
            attrs: Vec::new(),
            span: self.cover_span(start, self.prev_span()),
        };
        (port, terminated)
    }

    /// Panic-mode recovery inside an entity body: consume through the next
    /// `,` so the following port is parsed from a clean start.
    fn recover_to_port_boundary(&mut self) {
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            if self.eat(TokenKind::Comma) {
                return;
            }
            self.bump();
        }
    }

    // --- impl ---------------------------------------------------------------

    /// Parse an `impl` block, inherent or for a trait.
    fn parse_impl(&mut self, attrs: Vec<Attr>) -> ImplDecl {
        let start = self.span();
        self.bump(); // `impl`

        // Rust-style trait-impl parameters precede the trait:
        // `impl<T: Resolve> Resolve for [T]`. Keep the older target-impl form
        // `impl<W: integer> Counter<W> { ... }` below, where the parameters follow
        // the target name.
        let mut params = if self.at(TokenKind::Lt) {
            self.parse_params()
        } else {
            Params::default()
        };

        // `impl "+" for T` names an operator trait by its quoted string.
        let head_path = if self.at(TokenKind::StrLit) {
            let name = self.parse_trait_name();
            let span = name.span;
            Path {
                segments: vec![name],
                span,
            }
        } else {
            self.parse_path()
        };
        // A `<name: bound>` list declares impl parameters; a `<expr>` list is
        // generic arguments that stay inside the target type.
        let head_args = if self.at(TokenKind::Lt) {
            if params.params.is_empty() && self.angle_is_param_list(self.pos) {
                params = self.parse_params();
                None
            } else {
                Some(self.parse_generic_args())
            }
        } else {
            None
        };

        if self.at(TokenKind::For) {
            // `impl Trait<...> for [dir] Target` — `<...>` is the trait's type
            // arguments (`impl Add<integer> for Complex`).
            self.bump();
            let trait_ = Some(head_path);
            let target = self.parse_type();
            let inside = self.at(TokenKind::LBrace).then(|| {
                let brace = self.span();
                Span {
                    start: brace.end,
                    end: brace.end,
                    ..brace
                }
            });
            let items = self.parse_impl_body();
            self.reject_metadata(&attrs, None, inside, "inside the impl, write");
            return ImplDecl {
                attrs,
                params,
                trait_,
                trait_args: head_args.unwrap_or_default(),
                target,
                items,
                associated: Vec::new(),
                span: self.cover_span(start, self.prev_span()),
            };
        }

        // No trait: the head is the target type.
        let head_span = head_path.span;
        let mut target = Type::Path(head_path);
        if let Some(args) = head_args {
            target = Type::Generic {
                base: Box::new(target),
                args,
                span: head_span,
            };
        }
        // A view applied to its backing struct: `impl Stream<T> Source`. The
        // backing type leads and the view follows, as in a port's type slot.
        if !self.at(TokenKind::LBrace) {
            let backing = target;
            let view = match self.parse_type_core() {
                Type::Path(p) => p,
                _ => {
                    self.error_here("a view name after its backing type cannot have arguments");
                    Path {
                        segments: Vec::new(),
                        span: head_span,
                    }
                }
            };
            target = Type::View {
                view,
                target: Box::new(backing),
                span: self.cover_span(head_span, self.prev_span()),
            };
        }
        let inside = self.at(TokenKind::LBrace).then(|| {
            let brace = self.span();
            Span {
                start: brace.end,
                end: brace.end,
                ..brace
            }
        });
        let items = self.parse_impl_body();
        self.reject_metadata(&attrs, None, inside, "inside the impl, write");
        ImplDecl {
            attrs,
            params,
            trait_: None,
            trait_args: Vec::new(),
            target,
            items,
            associated: Vec::new(),
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse an impl body's brace-delimited member list.
    fn parse_impl_body(&mut self) -> Vec<ImplItem> {
        self.expect(TokenKind::LBrace, "to open an impl body");
        let mut items = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let item_start = self.span();
            if let Some(it) = self.parse_impl_item() {
                items.push(it);
            }
            items.extend(self.grouped_lets.drain(..).map(impl_item_of));
            self.close_lint_scope(item_start);
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RBrace, "to close an impl body");
        items
    }

    /// Parse one impl member. `None` after junk that was reported and skipped.
    fn parse_impl_item(&mut self) -> Option<ImplItem> {
        let begin = self.pos;
        let item = self.parse_impl_item_unfiltered();
        if self.cfg_removed(begin) {
            // `let a, b: T;` removes `b`, waiting in `grouped_lets`, too (#892).
            self.grouped_lets.clear();
            return None;
        }
        item
    }

    fn parse_impl_item_unfiltered(&mut self) -> Option<ImplItem> {
        // `#[external_clock] let p: Pll = { .. };` — per-instance attributes;
        // `#[cfg(..)]` applies to an associated type too (#892).
        let attrs = self.parse_attrs();
        // `type Item = integer;`: a trait's associated type, named here.
        if self.at(TokenKind::Type) {
            // Only `#[cfg]`, which `parse_attrs` has taken: anything else
            // was silently dropped (#915).
            if !attrs.is_empty() {
                self.error_here("attributes on impl items are only allowed on `let` declarations");
            }
            let start = self.span();
            self.bump();
            let name = self.parse_ident();
            self.expect(TokenKind::Eq, "to give an associated type");
            let ty = self.parse_type();
            self.expect(TokenKind::Semi, "after an associated type");
            return Some(ImplItem::Type {
                name,
                ty,
                span: self.cover_span(start, self.prev_span()),
            });
        }
        let at_fn = self.at(TokenKind::Fn)
            || self.at(TokenKind::Static) && matches!(self.kind_at(self.pos + 1), TokenKind::Fn)
            || self.at(TokenKind::Pub)
                && matches!(
                    self.kind_at(self.pos + 1),
                    TokenKind::Fn | TokenKind::Static
                );
        let (directives, attrs) = self.take_fn_directives(attrs, at_fn);
        if !attrs.is_empty() && !self.at(TokenKind::Let) {
            self.error_here("attributes on impl items are only allowed on `let` declarations");
        }
        let is_pub = self.eat(TokenKind::Pub);
        // Signals are private to the scope that declares them: a scoped
        // block's, a generate's or a process's. Exporting one is not part of
        // the language (yet).
        if is_pub && self.at(TokenKind::Let) {
            self.sink.emit(
                Diagnostic::error("a signal cannot be `pub`: it is private to its scope")
                    .at(self.prev_span())
                    .help(
                        "remove `pub`; to use a signal outside a scoped block, declare it \
                         in the enclosing scope and drive it from inside",
                    ),
            );
        }
        if is_pub
            && !self.at(TokenKind::Fn)
            && !self.at(TokenKind::Static)
            && !self.at(TokenKind::Attr)
            && !self.at(TokenKind::Let)
        {
            self.error_at(
                self.prev_span(),
                "only functions and attributes may be `pub` inside an implementation",
            );
        }
        // `update: process { ... }`, `stages: for ...`, `tap: if ...` — a
        // VHDL-style label. Nothing else at impl-item level starts with an
        // identifier and a single `:`.
        let label = self.parse_label();
        // `{ … }` opens a scoped block; `{hi, lo} = word;` is a concatenation
        // target, told apart by the `=` after its closing brace.
        if self.at(TokenKind::LBrace) && !self.brace_is_assignment_target() {
            return Some(ImplItem::Block(self.parse_impl_block(label)));
        }
        if let Some(label) = label.clone() {
            if !self.at(TokenKind::Process) {
                return Some(ImplItem::Stmt(self.parse_labelled_stmt(label)));
            }
        }
        match self.kind() {
            TokenKind::Attr => match self.parse_attr(is_pub) {
                AttrItem::Binding(binding) => Some(ImplItem::AttrBinding(binding)),
                AttrItem::Decl(declaration) if declaration.targets.is_empty() => {
                    Some(ImplItem::Attr(declaration))
                }
                AttrItem::Decl(declaration) => {
                    self.error_at(
                        declaration.span,
                        "a metadata attribute is declared at module level; inside an \
                         implementation `attr name: T = value;` declares a type attribute",
                    );
                    None
                }
            },
            TokenKind::Const => Some(ImplItem::Const(self.parse_const(false))),
            // `let value: T = e;` is state/signal; `fn send(self, ...) { ... }`
            // is a method.
            TokenKind::Let => {
                let start = self.span();
                self.bump();
                if self.at(TokenKind::LParen) {
                    if let Some(attr) = attrs.first() {
                        self.error_at(attr.span, "a tuple `let` takes no attributes");
                    }
                    return Some(impl_item_of(self.parse_let_tuple(start)));
                }
                let name = self.parse_ident();
                let declaration = self.parse_let_rest(attrs, start, name);
                let name = declaration.name.text.clone();
                // Below the `let`, where its name is known.
                let after = Span {
                    start: declaration.span.end,
                    ..declaration.span
                };
                self.reject_metadata(&declaration.attrs, Some(&name), Some(after), "write");
                Some(ImplItem::Let(declaration))
            }
            TokenKind::Fn => {
                let start = self.span();
                self.bump();
                let name = self.parse_ident();
                let mut function = self.parse_fn_after_name(start, name, is_pub);
                directives.apply(&mut function);
                self.implicit_receiver(&mut function);
                Some(ImplItem::Fn(function))
            }
            TokenKind::Static if self.kind_at(self.pos + 1) == &TokenKind::Fn => {
                let mut function = self.parse_static_fn();
                function.is_pub = is_pub;
                directives.apply(&mut function);
                Some(ImplItem::Fn(function))
            }
            TokenKind::Static if self.kind_at(self.pos + 1) == &TokenKind::Let => {
                self.sink.emit(
                    Diagnostic::error("`static let` is only available in processes and functions")
                        .at(self.span())
                        .help(
                            "every `let` in an entity body is already declared once; remove \
                             `static`",
                        ),
                );
                self.bump();
                self.parse_impl_item()
            }
            TokenKind::Process => Some(ImplItem::Process(self.parse_process(label))),
            TokenKind::In | TokenKind::Out | TokenKind::Inout => {
                // Bus-mode leaf direction: `in clk;`.
                let start = self.span();
                let dir = self.eat_direction().unwrap();
                let name = self.parse_ident();
                self.expect(TokenKind::Semi, "after a view field");
                Some(ImplItem::ModeField {
                    dir,
                    name,
                    span: self.cover_span(start, self.prev_span()),
                })
            }
            _ => Some(ImplItem::Stmt(self.parse_stmt())),
        }
    }

    /// `label: { members }` or `{ members }` at implementation level: a
    /// scoped block, parsed with the members an implementation's root accepts.
    fn parse_impl_block(&mut self, label: Option<Ident>) -> ImplBlock {
        let start = label.as_ref().map_or(self.span(), |label| label.span);
        self.expect(TokenKind::LBrace, "to open a scoped block");
        let mut items = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(item) = self.parse_impl_item() {
                items.push(item);
            }
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RBrace, "to close a scoped block");
        ImplBlock {
            label,
            items,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse an optional `label:` in front of a labelled construct.
    fn parse_label(&mut self) -> Option<Ident> {
        if self.at(TokenKind::Ident) && self.kind_at(self.pos + 1) == &TokenKind::Colon {
            let label = self.parse_ident();
            self.bump(); // `:`
            return Some(label);
        }
        None
    }

    /// Parse the statement after `label:`. A structural `for` or `if` and any
    /// assignment keep the label; anything else reports it and parses on
    /// without it.
    /// A process inside a generate `for`/`if`: one per iteration or branch.
    /// Inside a process or function there is no structure to hold one.
    fn process_stmt(&mut self, label: Option<Ident>) -> Stmt {
        if self.sequential > 0 {
            self.error_here("a process cannot be declared inside a process or function");
        }
        Stmt::Process(self.parse_process(label))
    }

    /// `label: process { ... }`, at `process`, with the label already read.
    fn parse_process(&mut self, label: Option<Ident>) -> ProcessDecl {
        let start = label.as_ref().map_or(self.span(), |label| label.span);
        let keyword = self.bump().span;
        let mut label = label;
        if self.at(TokenKind::Ident) {
            // The removed `process update { ... }` spelling: say what
            // replaces it and keep the name as the label.
            let old = self.parse_ident();
            let mut diagnostic = Diagnostic::error("a process name goes in front, as a label")
                .at(old.span)
                .help(format!("write `{}: process {{ ... }}`", old.text));
            if label.is_none() && self.texts.is_none() {
                if let Some(between) = self.src.get(keyword.end as usize..old.span.start as usize) {
                    diagnostic = diagnostic.suggest(
                        self.cover_span(keyword, old.span),
                        format!("{}:{between}process", old.text),
                        Applicability::MachineApplicable,
                    );
                }
            }
            self.sink.emit(diagnostic);
            label.get_or_insert(old);
        }
        self.sequential += 1;
        let saved = std::mem::replace(&mut self.body_depth, self.depth + 1);
        let body = self.parse_block();
        self.body_depth = saved;
        self.sequential -= 1;
        ProcessDecl {
            label,
            span: self.cover_span(start, body.span),
            body,
        }
    }

    /// `static let x: T = v;` in a process or function body: a local that
    /// keeps its value between activations and calls. Anywhere else, and
    /// `static` before anything but `let`, is an error.
    fn parse_static_stmt(&mut self) -> Stmt {
        let marker = self.bump().span;
        if self.at(TokenKind::Fn) {
            self.error_at(
                marker,
                "`static fn` declares an implementation or trait member without a receiver",
            );
        } else if !self.at(TokenKind::Let) {
            self.error_at(marker, "expected `let` after `static`");
            return self.parse_stmt();
        } else if self.sequential == 0 {
            self.sink.emit(
                Diagnostic::error("`static let` is only available in processes and functions")
                    .at(marker)
                    .help(
                        "every `let` in an entity body is already declared once; remove `static`",
                    ),
            );
        } else if self.depth != self.body_depth {
            self.sink.emit(
                Diagnostic::error("`static let` stands directly in a process or function body")
                    .at(marker)
                    .help(
                        "declare it before the `if`, loop or `match`, so it is initialized once \
                     whatever path runs first",
                    ),
            );
        } else if self.kind_at(self.pos + 1) == &TokenKind::LParen {
            self.error_at(
                marker,
                "a tuple `let` cannot be `static`; declare each name",
            );
        } else {
            self.static_let = true;
        }
        let stmt = self.parse_stmt();
        self.static_let = false;
        stmt
    }

    fn parse_labelled_stmt(&mut self, label: Ident) -> Stmt {
        if self.at(TokenKind::Process) {
            return self.process_stmt(Some(label));
        }
        if self.sequential > 0 && (self.at(TokenKind::For) || self.at(TokenKind::If)) {
            self.sink.emit(
                Diagnostic::error("a `for` or `if` inside a process or function takes no label")
                    .at(label.span)
                    .help(
                        "here it is control flow, not structure; only a `for` or `if` \
                         outside any process names a hierarchy scope",
                    ),
            );
            return self.parse_stmt();
        }
        if self.sequential == 0 && self.at(TokenKind::LBrace) {
            return self.structural_block(Some(label));
        }
        let mut statement = self.parse_stmt();
        let (slot, span) = match &mut statement {
            Stmt::For {
                label: slot, span, ..
            }
            | Stmt::Assign {
                label: slot, span, ..
            } => (slot, span),
            Stmt::If(iff) => (&mut iff.label, &mut iff.span),
            _ => {
                let what = if self.sequential > 0 {
                    "inside a process or function, only an assignment can be labelled"
                } else {
                    "only a `process`, a structural `for` or `if`, or an assignment can be \
                     labelled"
                };
                self.error_at(label.span, what);
                return statement;
            }
        };
        *span = self.cover_span(label.span, *span);
        *slot = Some(label);
        statement
    }

    /// Parse the rest of a `let` once its name has been consumed.
    fn parse_let_after_name(&mut self, start: Span, name: Ident) -> LetDecl {
        self.parse_let_rest(Vec::new(), start, name)
    }

    /// Parse a `let`'s optional type, optional initializer and terminator, with
    /// any attributes already collected.
    ///
    /// `let a, b: T = v;` declares each name with the type and initializer,
    /// as VHDL's `signal a, b : T := v;` does: the first is returned, the
    /// rest wait in `grouped_lets`. A tuple is extracted with parentheses,
    /// `let (q, r) = ..;`, so the two never share a spelling.
    fn parse_let_rest(&mut self, attrs: Vec<Attr>, start: Span, name: Ident) -> LetDecl {
        self.reject_operator_word(&name);
        let mut others = Vec::new();
        while self.eat(TokenKind::Comma) {
            let other = self.parse_ident();
            self.reject_operator_word(&other);
            others.push(other);
        }
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type())
        } else {
            None
        };
        let value = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr(false))
        } else {
            None
        };
        self.expect(TokenKind::Semi, "after a `let`");
        let declaration = LetDecl {
            attrs,
            name,
            ty,
            value,
            span: self.cover_span(start, self.prev_span()),
            is_static: std::mem::take(&mut self.static_let),
        };
        // Each further name's diagnostics point at it, not at the `let`.
        let grouped: Vec<_> = others
            .into_iter()
            .map(|name| {
                Stmt::Let(LetDecl {
                    span: self.cover_span(name.span, declaration.span),
                    name,
                    ..declaration.clone()
                })
            })
            .collect();
        self.grouped_lets.extend(grouped);
        declaration
    }

    /// Parse `let (q: A, r: B) = e;` after its `let`. Every name declares a
    /// type, by itself or through a tuple type on the whole pattern
    /// (`let (q, r): (A, B) = e;`), as every `let` does. It is the
    /// declarations followed by the tuple assignment `(q, r) = e;`: the first
    /// statement is returned and the rest wait in `grouped_lets`.
    fn parse_let_tuple(&mut self, start: Span) -> Stmt {
        let pattern = self.parse_let_pattern();
        let whole = self.eat(TokenKind::Colon).then(|| self.parse_type());
        self.expect(TokenKind::Eq, "to give a tuple `let` its value");
        let value = self.parse_expr(false);
        self.expect(TokenKind::Semi, "after a `let`");
        let span = self.cover_span(start, self.prev_span());
        // A written tuple type must match the pattern position for position:
        // `let (a, b): (real, integer, string)` dropped `string` in silence,
        // or reported against the truncated type (#169).
        if let (
            LetPattern::Tuple(elems, pattern_span),
            Some(Type::Tuple {
                elems: types,
                span: ty_span,
            }),
        ) = (&pattern, whole.as_ref())
        {
            if elems.len() != types.len() {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "this pattern binds {} position(s), but its type has {}",
                        elems.len(),
                        types.len()
                    ))
                    .with_code(crate::diag::codes::TYPE_MISMATCH)
                    .at(*pattern_span)
                    .label(*ty_span, "the type"),
                );
            }
        }
        let mut lets = Vec::new();
        let target = declare_let_pattern(pattern, whole.as_ref(), &mut lets);
        let mut stmts: Vec<Stmt> = lets.into_iter().map(Stmt::Let).collect();
        stmts.push(Stmt::Assign {
            label: None,
            target,
            value,
            after: None,
            span,
        });
        let first = stmts.remove(0);
        self.grouped_lets.append(&mut stmts);
        first
    }

    /// One position of a tuple `let`: `_`, `name`, `name: T`, or a nested
    /// `(..)`.
    fn parse_let_pattern(&mut self) -> LetPattern {
        if self.at(TokenKind::LParen) {
            let open = self.bump();
            let mut elems = vec![self.parse_let_pattern()];
            if !self.at(TokenKind::Comma) {
                self.error_here("a tuple `let` names two or more positions");
            }
            while self.eat(TokenKind::Comma) && !self.at(TokenKind::RParen) {
                elems.push(self.parse_let_pattern());
            }
            self.expect(TokenKind::RParen, "to close a tuple `let`");
            return LetPattern::Tuple(elems, self.cover_span(open.span, self.prev_span()));
        }
        let name = self.parse_ident();
        let ty = self.eat(TokenKind::Colon).then(|| self.parse_type());
        LetPattern::Name(name, ty)
    }

    /// Parse the rest of a function once its name has been consumed.
    fn parse_fn_after_name(&mut self, start: Span, name: Ident, is_pub: bool) -> FnDecl {
        let mut generics = self.parse_params_opt();
        let params = self.parse_fn_params();
        let ret = if self.eat(TokenKind::Arrow) {
            Some(self.parse_type())
        } else {
            None
        };
        self.parse_where_into(&mut generics);
        let body = if self.at(TokenKind::LBrace) {
            self.sequential += 1;
            let saved = std::mem::replace(&mut self.body_depth, self.depth + 1);
            let body = self.parse_block();
            self.body_depth = saved;
            self.sequential -= 1;
            Some(body)
        } else {
            self.expect(TokenKind::Semi, "after a method signature");
            None
        };
        FnDecl {
            is_pub,
            name,
            generics,
            params,
            ret,
            body,
            span: self.cover_span(start, self.prev_span()),
            inline: Inline::Auto,
            track_caller: false,
            is_static: false,
        }
    }

    /// An implementation or trait member without `static` has a receiver,
    /// implicit as C++'s `this`: it is recorded as the leading `self`
    /// parameter later stages already understand, at a zero-width span of its
    /// own. Writing `self` is the old spelling, retired now every source has
    /// moved over: it is an error that says what to drop, and still means
    /// the receiver so nothing after it cascades.
    fn implicit_receiver(&mut self, function: &mut FnDecl) {
        if let Some(receiver) = function.params.iter().find(|param| param.is_self) {
            self.sink.emit(
                Diagnostic::error("the receiver is implicit: remove the `self` parameter")
                    .at(receiver.span)
                    .help(format!(
                        "write `fn {}(...)`; a member without a receiver is `static fn {}(...)`",
                        function.name.text, function.name.text
                    )),
            );
            return;
        }
        let at = function.name.span.end;
        function.params.insert(
            0,
            FnParam {
                is_self: true,
                name: None,
                ty: None,
                span: Span {
                    start: at,
                    end: at,
                    ..function.name.span
                },
            },
        );
    }

    /// `static fn name(...)`: a member without a receiver. A `self`
    /// parameter contradicts the marker.
    fn parse_static_fn(&mut self) -> FnDecl {
        let start = self.span();
        self.bump(); // `static`
        self.bump(); // `fn`
        let name = self.parse_ident();
        let mut function = self.parse_fn_after_name(start, name, false);
        function.is_static = true;
        if let Some(receiver) = function.params.iter().find(|param| param.is_self) {
            self.sink.emit(
                Diagnostic::error("a `static fn` has no receiver")
                    .at(receiver.span)
                    .help("remove `self`, or remove `static` to make it a method"),
            );
        }
        function
    }

    /// Split `#[inline]`, with its modes, and `#[track_caller]` off the
    /// directives of a function. On anything else each is an error.
    fn take_fn_directives(&mut self, attrs: Vec<Attr>, at_fn: bool) -> (FnDirectives, Vec<Attr>) {
        let mut inline = None;
        let mut track_caller = false;
        let mut rest = Vec::new();
        for attr in attrs {
            if !is_fn_directive(&attr) {
                rest.push(attr);
                continue;
            }
            let name = path_text(&attr.name);
            if !at_fn {
                self.sink.emit(
                    Diagnostic::error(format!("`#[{name}]` applies to functions"))
                        .at(attr.span)
                        .help("put it on the `fn`, or remove it"),
                );
                continue;
            }
            let again = if name == "track_caller" {
                if let Some(value) = &attr.value {
                    self.sink.emit(
                        Diagnostic::error("`#[track_caller]` takes no arguments")
                            .at(expr_span(value))
                            .help("write `#[track_caller]`"),
                    );
                }
                std::mem::replace(&mut track_caller, true)
            } else {
                let mode = match &attr.value {
                    None => Inline::Hint,
                    Some(Expr::Path(path)) if path_text(path) == "always" => Inline::Always,
                    Some(Expr::Path(path)) if path_text(path) == "never" => Inline::Never,
                    Some(value) => {
                        self.sink.emit(
                            Diagnostic::error("`#[inline]` takes `always` or `never`")
                                .at(expr_span(value))
                                .help(
                                    "write `#[inline]`, `#[inline(always)]` or `#[inline(never)]`",
                                ),
                        );
                        continue;
                    }
                };
                inline.replace(mode).is_some()
            };
            if again {
                let message = format!("a function takes one `#[{name}]` directive");
                self.error_at(attr.span, message);
            }
        }
        let inline = inline.unwrap_or_default();
        let directives = FnDirectives {
            inline,
            track_caller,
        };
        (directives, rest)
    }

    /// `#[vector]` marks the struct that follows as a vector family; it
    /// takes no arguments.
    fn take_vector(&mut self, attr: &Attr) {
        if !self.at(TokenKind::Struct) {
            self.sink.emit(
                Diagnostic::error("`#[vector]` applies to a struct")
                    .with_code(crate::diag::codes::VECTOR_FAMILY)
                    .at(attr.span)
                    .help("declare a vector family as `#[vector] struct Word([Logic]);`"),
            );
        }
        if let Some(value) = &attr.value {
            self.sink.emit(
                Diagnostic::error("`#[vector]` takes no arguments")
                    .with_code(crate::diag::codes::VECTOR_FAMILY)
                    .at(expr_span(value)),
            );
        }
    }

    /// Parse an optional `where` clause and desugar its predicates onto the
    /// declaration's generic parameters: `where T: Ord` sets the bound of the
    /// param `T`, so `fn f<T>(..) where T: Ord` == `fn f<T: Ord>(..)`.
    fn parse_where_into(&mut self, generics: &mut Params) {
        if !(self.at(TokenKind::Ident) && self.cur_text() == "where") {
            return;
        }
        self.bump(); // `where`
        while !self.at(TokenKind::LBrace) && !self.at(TokenKind::Semi) && !self.at(TokenKind::Eof) {
            let tspan = self.span();
            let target = self.parse_type();
            self.expect(TokenKind::Colon, "in a `where` predicate");
            let bound = self.parse_type();
            // Attach the bound to the matching generic parameter.
            let head = match &target {
                Type::Path(p) if p.segments.len() == 1 => Some(p.segments[0].text.clone()),
                _ => None,
            };
            match head.and_then(|h| generics.params.iter_mut().find(|p| p.name.text == h)) {
                Some(p) => p.bound = Some(bound),
                None => self.error_at(tspan, "`where` names an unknown type parameter"),
            }
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
    }

    /// Parse a function's parameter list, allowing a leading `self` receiver.
    fn parse_fn_params(&mut self) -> Vec<FnParam> {
        self.expect(TokenKind::LParen, "to open a parameter list");
        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            let pstart = self.span();
            if self.at(TokenKind::SelfKw) {
                self.bump();
                params.push(FnParam {
                    is_self: true,
                    name: None,
                    ty: None,
                    span: self.cover_span(pstart, self.prev_span()),
                });
            } else {
                let name = self.parse_ident();
                self.reject_operator_word(&name);
                let ty = if self.eat(TokenKind::Colon) {
                    Some(self.parse_type())
                } else {
                    None
                };
                params.push(FnParam {
                    is_self: false,
                    name: Some(name),
                    ty,
                    span: self.cover_span(pstart, self.prev_span()),
                });
            }
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "to close a parameter list");
        params
    }

    // --- trait / attr decl --------------------------------------------------

    /// A trait name: an identifier, or a quoted operator string for operator
    /// traits (`trait "+"`, spec 3.25).
    fn parse_trait_name(&mut self) -> Ident {
        if self.at(TokenKind::StrLit) {
            // Pre-Rust-style operator traits were quoted (`impl "+" for T`).
            let t = self.bump();
            let text = self.text_of(t.span).trim_matches('"').to_string();
            self.error_at(
                t.span,
                format!(
                    "quoted operator traits were removed; use the operator's named trait (`Add`, …) or `BinaryOperator<\"{text}\", Rhs, Out>`"
                ),
            );
            Ident {
                text: "BinaryOperator".to_string(),
                span: t.span,
            }
        } else {
            self.parse_ident()
        }
    }

    /// Parse a `trait` and its required method signatures.
    fn parse_trait(&mut self, is_pub: bool) -> TraitDecl {
        let start = self.span();
        self.bump(); // `trait`
        let name = self.parse_trait_name();
        let params = self.parse_params_opt();
        self.expect(TokenKind::LBrace, "to open a trait body");
        let mut items = Vec::new();
        let mut types = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let istart = self.span();
            if self.eat(TokenKind::Pub) {
                self.error_at(
                    self.prev_span(),
                    "trait methods inherit the trait's visibility; remove `pub`",
                );
            }
            // `type Item;`: an associated type each impl names.
            if self.eat(TokenKind::Type) {
                types.push(self.parse_ident());
                self.expect(TokenKind::Semi, "after an associated type");
                continue;
            }
            if self.at(TokenKind::Static) && self.kind_at(self.pos + 1) == &TokenKind::Fn {
                items.push(self.parse_static_fn());
                if self.pos == before {
                    self.bump();
                }
                continue;
            }
            if !self.eat(TokenKind::Fn) {
                self.error_here("expected a `fn` method signature in trait body");
                break;
            }
            let mname = self.parse_ident();
            let mut function = self.parse_fn_after_name(istart, mname, false);
            self.implicit_receiver(&mut function);
            items.push(function);
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RBrace, "to close a trait body");
        TraitDecl {
            is_pub,
            name,
            params,
            items,
            types,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse an `attr` item: a declaration (`attr keep: Bool for let = false;`,
    /// with `: Type`) or a binding (`attr keep for probe = true;`, or
    /// objectless `attr precedence = 40;`). Only a declaration has a type.
    fn parse_attr(&mut self, is_pub: bool) -> AttrItem {
        let start = self.span();
        self.bump(); // `attr`
        let name = self.parse_path();
        if self.eat(TokenKind::Colon) {
            if name.segments.len() != 1 {
                self.error_at(
                    name.span,
                    "an attribute declaration names a single identifier",
                );
            }
            let name = name.segments.last().cloned().unwrap_or_else(|| Ident {
                text: String::new(),
                span: name.span,
            });
            return AttrItem::Decl(self.parse_attr_decl_rest(start, is_pub, name));
        }
        if is_pub {
            self.error_at(
                start,
                "an attribute binding has no visibility; only a declaration is `pub`",
            );
        }
        let object = if self.eat(TokenKind::For) {
            // `attr keep for counter.wrapped = true;`: a block member, named
            // as its flattened signal is (#402).
            let mut object = self.parse_ident();
            while self.at(TokenKind::Dot) {
                self.bump();
                let member = self.parse_ident();
                object.text = format!("{}.{}", object.text, member.text);
                object.span = Span {
                    end: member.span.end,
                    ..object.span
                };
            }
            Some(object)
        } else {
            None
        };
        self.expect(TokenKind::Eq, "before an attribute's bound value");
        let value = self.parse_expr(false);
        self.expect(TokenKind::Semi, "after an attribute binding");
        AttrItem::Binding(AttrBinding {
            name,
            object,
            value,
            span: self.cover_span(start, self.prev_span()),
        })
    }

    /// Parse an `attr` declaration after its name and `:` — the type, the
    /// target kinds it allows, and an optional default.
    fn parse_attr_decl_rest(&mut self, start: Span, is_pub: bool, name: Ident) -> AttrDecl {
        let ty = self.parse_type();
        // Targets are a fixed vocabulary that includes keywords (`entity`,
        // `let`, `port`, `instance`, ...), so accept any name-like token.
        // None is a type attribute, which only an implementation declares.
        let mut targets = Vec::new();
        if self.eat(TokenKind::For) {
            loop {
                targets.push(self.parse_word());
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
        } else if !self.at(TokenKind::Eq) {
            self.expect(TokenKind::For, "before attribute targets");
        }
        let default = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr(false))
        } else {
            None
        };
        self.expect(TokenKind::Semi, "after an attribute declaration");
        AttrDecl {
            is_pub,
            name,
            ty,
            targets,
            default,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    // --- statements ---------------------------------------------------------

    /// Parse a block, counting nesting depth against the recursion limit.
    fn parse_block(&mut self) -> Block {
        let start = self.span();
        if self.enter_nesting() {
            self.skip_over_deep(true);
            return Block {
                stmts: Vec::new(),
                span: start,
            };
        }
        let parsed = self.parse_block_inner(start);
        self.depth -= 1;
        parsed
    }

    /// Parse a block's braces and statements, with `start` already captured.
    fn parse_block_inner(&mut self, start: crate::diag::Span) -> Block {
        self.expect(TokenKind::LBrace, "to open a block");
        let mut stmts = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let statement_start = self.span();
            let begin = self.pos;
            // A statement takes lint directives, as in Rust; nothing else.
            for attr in self.parse_attrs() {
                self.error_at(
                    attr.span,
                    "only a lint directive (`#[allow(...)]`, …) can be applied to a statement",
                );
            }
            let stmt = self.parse_stmt();
            let mut grouped = std::mem::take(&mut self.grouped_lets);
            if !self.cfg_removed(begin) {
                stmts.push(stmt);
                stmts.append(&mut grouped);
            }
            self.close_lint_scope(statement_start);
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RBrace, "to close a block");
        Block {
            stmts,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// A scoped block inside a generate body (`acc: { let n: .. }`), outside
    /// any process: a generate `if` that always builds, so a label names a
    /// hierarchy scope (`stages[0].acc.n`) and its signals are private to it,
    /// as a scoped block's are at the implementation root.
    fn structural_block(&mut self, label: Option<Ident>) -> Stmt {
        let start = label.as_ref().map_or(self.span(), |label| label.span);
        let brace = self.span();
        let then = self.parse_block();
        Stmt::If(IfStmt {
            label,
            cond: Expr::Path(Path::boolean_literal("true".to_string(), brace)),
            then,
            else_: None,
            span: self.cover_span(start, self.prev_span()),
        })
    }

    /// Whether a `{` outside any process opens a scoped block rather than a
    /// concatenation: it starts with a member (`let`, a `process`, a
    /// generate, a label) or is empty.
    fn at_structural_block(&self) -> bool {
        self.sequential == 0
            && self.at(TokenKind::LBrace)
            && (matches!(
                self.kind_at(self.pos + 1),
                TokenKind::Let
                    | TokenKind::Process
                    | TokenKind::For
                    | TokenKind::If
                    | TokenKind::RBrace
            ) || (self.kind_at(self.pos + 1) == &TokenKind::Ident
                && self.kind_at(self.pos + 2) == &TokenKind::Colon))
    }

    /// Parse one statement.
    fn parse_stmt(&mut self) -> Stmt {
        if self.at_structural_block() {
            return self.structural_block(None);
        }
        if self.at(TokenKind::Use) {
            let using = self.parse_use(false);
            self.block_uses.push(using.clone());
            return Stmt::Use(using);
        }
        if let Some(label) = self.parse_label() {
            return self.parse_labelled_stmt(label);
        }
        match self.kind() {
            TokenKind::Let => {
                let start = self.span();
                self.bump();
                if self.at(TokenKind::LParen) {
                    return self.parse_let_tuple(start);
                }
                let name = self.parse_ident();
                Stmt::Let(self.parse_let_after_name(start, name))
            }
            TokenKind::Static => self.parse_static_stmt(),
            TokenKind::If => Stmt::If(self.parse_if()),
            TokenKind::Process => self.process_stmt(None),
            TokenKind::Match => Stmt::Match(self.parse_match()),
            TokenKind::For => self.parse_for(),
            TokenKind::While => {
                let start = self.span();
                self.bump(); // `while`
                let cond = self.parse_expr(true);
                let body = self.parse_block();
                Stmt::While {
                    cond,
                    body,
                    span: self.cover_span(start, self.prev_span()),
                }
            }
            TokenKind::Return => {
                let start = self.span();
                self.bump();
                let value = if self.at(TokenKind::Semi) {
                    None
                } else {
                    Some(self.parse_expr(false))
                };
                self.expect(TokenKind::Semi, "after a `return`");
                Stmt::Return {
                    value,
                    span: self.cover_span(start, self.prev_span()),
                }
            }
            // `wait <expr>;` / `await <expr>;` timing primitives (no parens):
            // modeled as a call. `await 10ns` advances time; `await clk.rising()`
            // waits for an edge; `await cond` waits until a condition holds.
            TokenKind::Ident if self.cur_text() == "wait" || self.cur_text() == "await" => {
                let start = self.span();
                // `await` is the one timing primitive; `wait` errors but is
                // parsed as `await` so later stages still run (best-effort).
                if self.cur_text() == "wait" {
                    self.error_here("`wait` was removed; use `await <duration>`");
                }
                let mut ident = self.parse_ident();
                ident.text = "await".to_string();
                let callee = Expr::Path(Path {
                    segments: vec![ident],
                    span: start,
                });
                let mut args = vec![self.parse_delay()];
                // `await <condition> for <time>;`: VHDL's `wait until … for …`,
                // a second argument.
                if self.eat(TokenKind::For) {
                    args.push(self.parse_delay());
                }
                self.expect(TokenKind::Semi, "after a timing primitive");
                let span = self.cover_span(start, self.prev_span());
                Stmt::Expr(Expr::Call {
                    callee: Box::new(callee),
                    type_args: Vec::new(),
                    qualifier: None,
                    args,
                    bang: false,
                    span,
                })
            }
            _ => self.parse_expr_or_assign_stmt(),
        }
    }

    /// The operand of `await`, `for` or `after`. A time literal written there
    /// may be longer than a `time` holds, one in parentheses may not: its span
    /// has them, which nothing else in the tree says.
    fn parse_delay(&mut self) -> Expr {
        let start = self.span();
        let mut delay = self.parse_expr(false);
        if let Expr::SuffixLit { span, .. } = &mut delay {
            *span = self.cover_span(start, self.prev_span());
        }
        delay
    }

    /// Parse a statement that begins with an expression: either an assignment or
    /// a bare expression statement.
    fn parse_expr_or_assign_stmt(&mut self) -> Stmt {
        let start = self.span();
        let lhs = self.parse_expr(false);
        if self.eat(TokenKind::Eq) {
            let value = self.parse_expr(false);
            // Optional VHDL-style delay: `clk = !clk after 5ns;`.
            let after = if self.at(TokenKind::Ident) && self.cur_text() == "after" {
                self.bump();
                Some(self.parse_delay())
            } else {
                None
            };
            self.expect(TokenKind::Semi, "after an assignment");
            Stmt::Assign {
                label: None,
                target: lhs,
                value,
                after,
                span: self.cover_span(start, self.prev_span()),
            }
        } else if let Some(op) = Self::compound_binop_impl(self.kind()) {
            // `x += e` desugars to `x = x + e` (spec 3.12).
            self.bump();
            let rhs = self.parse_expr(false);
            self.expect(TokenKind::Semi, "after a compound assignment");
            let span = self.cover_span(start, self.prev_span());
            let value = Expr::Binary {
                op,
                lhs: Box::new(lhs.clone()),
                rhs: Box::new(rhs),
                span,
            };
            Stmt::Assign {
                label: None,
                target: lhs,
                value,
                after: None,
                span,
            }
        } else {
            // No implicit tail-expression returns: every expression statement is
            // terminated by `;`. A function returns a value via `return`. A
            // `name!{…}` macro call is the exception, as in Rust.
            let braced = matches!(&lhs, Expr::Call { bang: true, span, .. }
                if self.macro_args.get(span).and_then(|calls| calls.last())
                    .is_some_and(|a| a.delim == MacroDelim::Brace));
            // A macro's expansion may end in an expression without `;`, as
            // Rust's does: `assert!(x);` expands to one expression statement.
            let expansion_tail = self.texts.is_some() && self.at(TokenKind::Eof);
            if (!braced || self.at(TokenKind::Semi)) && !expansion_tail {
                self.expect(TokenKind::Semi, "after an expression statement");
            }
            Stmt::Expr(lhs)
        }
    }

    /// The operator a compound assignment applies, so `x += 1` becomes
    /// `x = x + 1`. `None` for a plain `=`.
    fn compound_binop_impl(k: &TokenKind) -> Option<BinOp> {
        Some(match k {
            TokenKind::PlusEq => BinOp::Add,
            TokenKind::MinusEq => BinOp::Sub,
            TokenKind::StarEq => BinOp::Mul,
            TokenKind::SlashEq => BinOp::Div,
            TokenKind::PercentEq => BinOp::Rem,
            TokenKind::AmpEq => BinOp::And,
            TokenKind::PipeEq => BinOp::Or,
            _ => return None,
        })
    }

    /// Parse an `if` statement and any `else` chain.
    fn parse_if(&mut self) -> IfStmt {
        let start = self.span();
        self.bump(); // `if`
        let cond = self.parse_expr(true);
        let then = self.parse_block();
        let else_ = if self.eat(TokenKind::Else) {
            if self.at(TokenKind::If) {
                Some(Box::new(ElseBranch::If(self.parse_if())))
            } else {
                Some(Box::new(ElseBranch::Block(self.parse_block())))
            }
        } else {
            None
        };
        IfStmt {
            label: None,
            cond,
            then,
            else_,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Whether an opening `{` begins a struct literal (`{ .a = 1 }` / `{ .. }`)
    /// or a concatenation (`{ a, b }`) rather than a statement block.
    fn brace_starts_expr(&self) -> bool {
        if matches!(
            self.kind_at(self.pos + 1),
            TokenKind::Dot | TokenKind::DotDot
        ) {
            return true;
        }
        let mut cursor = self.pos + 1;
        let mut depth = 1usize;
        while cursor < self.tokens.len() && depth > 0 {
            match self.kind_at(cursor) {
                TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => {
                    depth += 1;
                }
                TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => {
                    depth -= 1;
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::Semi if depth == 1 => return false,
                TokenKind::Comma if depth == 1 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
            cursor += 1;
        }
        false
    }

    /// Parse a `match` statement and its arms.
    fn parse_match(&mut self) -> MatchStmt {
        let start = self.span();
        self.bump(); // `match`
        let scrutinee = self.parse_expr(true);
        self.expect(TokenKind::LBrace, "to open a match body");
        let mut arms = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let astart = self.span();
            let pattern = self.parse_pattern();
            self.expect(TokenKind::FatArrow, "after a match pattern");
            let body = if self.at(TokenKind::LBrace) && !self.brace_starts_expr() {
                self.parse_block()
            } else {
                // Single statement arm: `"00--" => op = Op::Alu,`.
                let sstart = self.span();
                let stmt = self.parse_arm_single_stmt();
                Block {
                    stmts: vec![stmt],
                    span: self.cover_span(sstart, self.prev_span()),
                }
            };
            self.eat(TokenKind::Comma);
            arms.push(MatchArm {
                pattern,
                body,
                span: self.cover_span(astart, self.prev_span()),
            });
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RBrace, "to close a match body");
        MatchStmt {
            scrutinee,
            arms,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse a `,`-terminated match arm body written as a single statement
    /// rather than a block.
    fn parse_arm_single_stmt(&mut self) -> Stmt {
        let start = self.span();
        // A `,`-terminated arm body: `=> return e`, `=> a = b`, or `=> e`.
        if self.at(TokenKind::Return) {
            self.bump();
            let value = if self.at(TokenKind::Comma) || self.at(TokenKind::RBrace) {
                None
            } else {
                Some(self.parse_expr(false))
            };
            return Stmt::Return {
                value,
                span: self.cover_span(start, self.prev_span()),
            };
        }
        let lhs = self.parse_expr(false);
        if self.eat(TokenKind::Eq) {
            let value = self.parse_expr(false);
            Stmt::Assign {
                label: None,
                target: lhs,
                value,
                after: None,
                span: self.cover_span(start, self.prev_span()),
            }
        } else {
            Stmt::Expr(lhs)
        }
    }

    /// Parse a `for` loop over a static range.
    fn parse_for(&mut self) -> Stmt {
        let start = self.span();
        self.bump(); // `for`
        let var = self.parse_ident();
        self.expect(TokenKind::In, "after the loop variable");
        let range = self.parse_expr(true);
        let body = self.parse_block();
        Stmt::For {
            label: None,
            var,
            range,
            body,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse a pattern, including `|` alternatives.
    fn parse_pattern(&mut self) -> Pattern {
        let start = self.span();
        let first = self.parse_pattern_atom();
        if !self.at(TokenKind::Pipe) {
            return first;
        }
        // `A | B | C`: an or-pattern.
        let mut alts = vec![first];
        while self.eat(TokenKind::Pipe) {
            alts.push(self.parse_pattern_atom());
        }
        Pattern::Or {
            alts,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse one pattern with no alternatives: a wildcard, path, bit pattern,
    /// range, or character literal.
    fn parse_pattern_atom(&mut self) -> Pattern {
        // `(p1, p2, ..)`; a parenthesized bound without a comma, `(N - 1)`,
        // stays a range bound.
        if self.at(TokenKind::LParen) && self.paren_holds_comma() {
            let open = self.bump();
            let mut elems = vec![self.parse_pattern()];
            while self.eat(TokenKind::Comma) && !self.at(TokenKind::RParen) {
                elems.push(self.parse_pattern());
            }
            self.expect(TokenKind::RParen, "to close a tuple pattern");
            return Pattern::Tuple {
                elems,
                span: self.cover_span(open.span, self.prev_span()),
            };
        }
        match self.kind() {
            TokenKind::Ident if self.cur_text() == "_" => {
                self.bump();
                Pattern::Wildcard
            }
            // Patterns and expressions select the registered Boolean enum.
            TokenKind::Ident if self.cur_text() == "true" || self.cur_text() == "false" => {
                let variant = self.cur_text().to_string();
                let t = self.bump();
                Pattern::Path(Path::boolean_literal(variant, t.span))
            }
            // A radix bit pattern `x"A?"` / `o"7?"` (spec 3.22): a one-letter
            // prefix glued to a string; `?` masks one radix group (nibble/triad)
            // as a don't-care.
            //
            // Any letter parses, exactly as in expression position: which
            // prefixes exist is std's to say, and which the compiler can
            // evaluate is `RADIX_PREFIXES`'. Type checking rejects the rest —
            // an undecodable pattern is already an error there. Matching
            // `"x" | "o"` here made an unsupported prefix a raw parse error in
            // a `match` and a clean diagnostic in an expression.
            TokenKind::Ident
                if is_prefix_letter(self.cur_text())
                    && self.kind_at(self.pos + 1) == &TokenKind::StrLit
                    && self.span_at(self.pos + 1).start == self.span().end =>
            {
                let p = self.bump();
                let base = self.text_of(p.span).to_string();
                let t = self.bump();
                let digits = self.text_of(t.span).trim_matches('"');
                Pattern::BitPattern {
                    text: format!("{base}\"{digits}\""),
                    span: self.cover_span(p.span, t.span),
                }
            }
            // A character literal (`'0'`, `'Z'`) selects a variant of a
            // char-valued enum, `Logic` above all. The same literal already
            // works in expression position (`l == '0'`), and a `match` over an
            // enum is spec 3.22; without this arm `Logic` — the one enum every
            // design uses — could not be matched on at all.
            TokenKind::CharacterLit => {
                let t = self.bump();
                let ch = char_literal_value(self.text_of(t.span));
                // `'a'..'z'`, as `('a')..'z'` already read (#979).
                if self.at(TokenKind::DotDot) {
                    let lo = Expr::CharLit { ch, span: t.span };
                    return self.finish_range_pattern(t.span, Some(lo));
                }
                Pattern::CharLit { ch, span: t.span }
            }
            // A bare-string bit pattern `"1-1-0000"` (spec 3.22): each char is
            // one bit, `-` (the `std_ulogic` don't-care) matches either value.
            // This replaces the old `b"…"` prefix form.
            TokenKind::StrLit => {
                let t = self.bump();
                let digits = self.text_of(t.span).trim_matches('"');
                Pattern::BitPattern {
                    text: format!("\"{digits}\""),
                    span: t.span,
                }
            }
            // A value or inclusive range: `5`, `0..9`, `-1..1`, and with
            // expression bounds `0..DEPTH - 1`, `10ns..20ns`, `..7`, `8..`.
            TokenKind::Int
            | TokenKind::Minus
            | TokenKind::Float
            | TokenKind::LParen
            | TokenKind::DotDot => {
                let start = self.span();
                let lo = (!self.at(TokenKind::DotDot)).then(|| self.parse_pattern_bound());
                self.finish_range_pattern(start, lo)
            }
            _ => {
                let start = self.span();
                let saved = self.pos;
                let path = self.parse_path();
                // `Option::Some(x)` / `Command::Write { addr, .. }`: a sum
                // type's variant with its payload.
                if self.at(TokenKind::LParen) {
                    self.bump();
                    let mut elems = Vec::new();
                    while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                        elems.push(self.parse_pattern());
                        if !self.eat(TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, "to close a variant pattern");
                    return Pattern::Variant {
                        path,
                        fields: VariantPatterns::Tuple(elems),
                        span: self.cover_span(start, self.prev_span()),
                    };
                }
                if self.at(TokenKind::LBrace) && path.segments.len() >= 2 {
                    self.bump();
                    let mut fields = Vec::new();
                    let mut rest = false;
                    while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                        if self.eat(TokenKind::DotDot) {
                            rest = true;
                            break;
                        }
                        let field = self.parse_ident();
                        let pattern = if self.eat(TokenKind::Colon) {
                            self.parse_pattern()
                        } else {
                            Pattern::Path(Path {
                                segments: vec![field.clone()],
                                span: field.span,
                            })
                        };
                        fields.push((field, pattern));
                        if !self.eat(TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(TokenKind::RBrace, "to close a variant pattern");
                    return Pattern::Variant {
                        path,
                        fields: VariantPatterns::Struct { fields, rest },
                        span: self.cover_span(start, self.prev_span()),
                    };
                }
                if matches!(
                    self.kind(),
                    TokenKind::Plus
                        | TokenKind::Minus
                        | TokenKind::Star
                        | TokenKind::Slash
                        | TokenKind::Percent
                        | TokenKind::Shl
                        | TokenKind::Shr
                ) {
                    // `DEPTH + 1..`: a bound computed from a constant.
                    self.pos = saved;
                    let lo = self.parse_pattern_bound();
                    self.finish_range_pattern(start, Some(lo))
                } else if self.at(TokenKind::DotDot) {
                    // `MIN..MAX`: a constant bound.
                    self.finish_range_pattern(start, Some(Expr::Path(path)))
                } else {
                    Pattern::Path(path)
                }
            }
        }
    }

    /// One range-pattern bound: an expression binding tighter than any
    /// comparison, so `..`, `|` and `=>` end it.
    fn parse_pattern_bound(&mut self) -> Expr {
        self.parse_bin(70, true)
    }

    /// The rest of a value or range pattern after its first bound: two
    /// integer literals stay a [`Pattern::Range`]; anything else is a
    /// [`Pattern::Bounds`], matched through the scrutinee's `Ord`.
    fn finish_range_pattern(&mut self, start: crate::diag::Span, lo: Option<Expr>) -> Pattern {
        let ranged = self.eat(TokenKind::DotDot);
        let hi = if !ranged {
            lo.clone()
        } else if matches!(
            self.kind(),
            // `)` closes an open range ending a tuple pattern (`(..0, 1..)`,
            // #302); `if` starts an arm's guard.
            TokenKind::FatArrow
                | TokenKind::Pipe
                | TokenKind::Comma
                | TokenKind::RBrace
                | TokenKind::RParen
                | TokenKind::If
        ) {
            None
        } else {
            Some(self.parse_pattern_bound())
        };
        let span = self.cover_span(start, self.prev_span());
        match (
            lo.as_ref().and_then(|bound| self.pattern_int(bound)),
            hi.as_ref().and_then(|bound| self.pattern_int(bound)),
        ) {
            (Some(lo), Some(hi)) => Pattern::Range { lo, hi, span },
            _ => Pattern::Bounds {
                lo: lo.map(Box::new),
                hi: hi.map(Box::new),
                span,
            },
        }
    }

    /// An integer literal bound (`5`, `-1`, `0xFF`) as a value, or `None` for
    /// any other expression (a suffix, a constant, arithmetic).
    fn pattern_int(&self, bound: &Expr) -> Option<i64> {
        let (text, negative) = match bound {
            Expr::Int { text, .. } => (text, false),
            Expr::Unary {
                op: UnOp::Neg, rhs, ..
            } => match rhs.as_ref() {
                Expr::Int { text, .. } => (text, true),
                _ => return None,
            },
            _ => return None,
        };
        let text = text.replace('_', "");
        let magnitude =
            if let Some(h) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                i128::from_str_radix(h, 16)
            } else if let Some(b) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
                i128::from_str_radix(b, 2)
            } else {
                text.parse()
            }
            .ok()?;
        i64::try_from(if negative { -magnitude } else { magnitude }).ok()
    }

    // --- expressions (Pratt) ------------------------------------------------

    /// Parse an expression. `no_struct` suppresses brace-initiated construction
    /// where a `{` would otherwise be read as a block, as in an `if` condition.
    fn parse_expr(&mut self, no_struct: bool) -> Expr {
        let start = self.span();
        if self.enter_nesting() {
            // Too deep: hand back a placeholder for the rest of this level,
            // so each enclosing level still finds its closer.
            self.skip_over_deep(false);
            return Expr::Int {
                text: String::new(),
                span: start,
            };
        }
        let parsed = self.parse_expr_inner(no_struct, start);
        self.depth -= 1;
        parsed
    }

    /// Parse an expression with `start` already captured and the nesting depth
    /// already counted.
    fn parse_expr_inner(&mut self, no_struct: bool, start: crate::diag::Span) -> Expr {
        if self.eat(TokenKind::DotDot) {
            if self.eat(TokenKind::Eq) {
                self.error_here("Siox ranges are already inclusive; use `..` instead of `..=`");
            }
            let hi = self
                .range_bound_follows()
                .then(|| Box::new(self.parse_bin(0, no_struct)));
            return Expr::PartialRange {
                lo: None,
                hi,
                span: self.cover_span(start, self.prev_span()),
            };
        }
        let lhs = self.parse_bin(0, no_struct);
        if self.at(TokenKind::DotDot) {
            self.bump();
            if self.eat(TokenKind::Eq) {
                self.error_here("Siox ranges are already inclusive; use `..` instead of `..=`");
            }
            if self.range_bound_follows() {
                let hi = self.parse_bin(0, no_struct);
                Expr::Range {
                    lo: Box::new(lhs),
                    hi: Box::new(hi),
                    span: self.cover_span(start, self.prev_span()),
                }
            } else {
                Expr::PartialRange {
                    lo: Some(Box::new(lhs)),
                    hi: None,
                    span: self.cover_span(start, self.prev_span()),
                }
            }
        } else {
            lhs
        }
    }

    /// Whether a range bound follows, distinguishing `v[..4]` from `v[..]`.
    fn range_bound_follows(&self) -> bool {
        !matches!(
            self.kind(),
            TokenKind::RBracket
                | TokenKind::RParen
                | TokenKind::RBrace
                | TokenKind::LBrace
                | TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::Gt
                | TokenKind::FatArrow
                | TokenKind::Eof
        )
    }

    /// Parse an infix expression by precedence climbing, stopping below
    /// `min_bp`. Custom operators contribute the binding power their impl
    /// declared.
    fn parse_bin(&mut self, min_bp: u8, no_struct: bool) -> Expr {
        let start = self.span();
        let mut lhs = self.parse_unary(no_struct);
        loop {
            // A declared operator spelled across several punctuation tokens
            // (`++`, `**`, `+-`) wins over the one-token core operator it
            // starts with: the longest operator is taken, as Rust's lexer does.
            let custom = self.custom_operator_at().filter(|found| found.3 > 1);
            let (op, lbp, rbp, consumed) = match self.kind() {
                _ if custom.is_some() => custom.expect("checked"),
                TokenKind::Star => (BinOp::Mul, 90, 91, 1),
                TokenKind::Slash => (BinOp::Div, 90, 91, 1),
                TokenKind::Percent => (BinOp::Rem, 90, 91, 1),
                TokenKind::Plus => (BinOp::Add, 80, 81, 1),
                TokenKind::Minus => (BinOp::Sub, 80, 81, 1),
                TokenKind::Shl => (BinOp::Shl, 70, 71, 1),
                TokenKind::Shr => (BinOp::Shr, 70, 71, 1),
                TokenKind::Lt => (BinOp::Lt, 60, 61, 1),
                TokenKind::Gt => (BinOp::Gt, 60, 61, 1),
                TokenKind::LtEq => (BinOp::Le, 60, 61, 1),
                TokenKind::GtEq => (BinOp::Ge, 60, 61, 1),
                TokenKind::EqEq => (BinOp::Eq, 50, 51, 1),
                TokenKind::BangEq => (BinOp::Ne, 50, 51, 1),
                // Core and declared custom textual operators lex as identifiers.
                TokenKind::Ident => match self.cur_text() {
                    "and" => (BinOp::And, 40, 41, 1),
                    "or" => (BinOp::Or, 30, 31, 1),
                    _ => match self.custom_operator_at() {
                        Some(found) => found,
                        None => break,
                    },
                },
                _ => match self.custom_operator_at() {
                    Some(found) => found,
                    // Punctuation that is not core syntax can only have been
                    // meant as an operator, so breaking here would end the
                    // expression and report the leftovers instead of the
                    // cause. Name it, and bind it tightest so it is always
                    // consumed at the innermost level — one diagnostic, and
                    // the rest of the expression still parses.
                    None if self.at(TokenKind::CustomOp) => {
                        let symbol = self.cur_text().to_string();
                        self.undeclared_operator(&symbol);
                        (
                            BinOp::Custom {
                                symbol,
                                precedence: u8::MAX,
                            },
                            u8::MAX,
                            u8::MAX,
                            1,
                        )
                    }
                    None => break,
                },
            };
            if lbp < min_bp {
                break;
            }
            for _ in 0..consumed {
                self.bump();
            }
            let rhs = self.parse_bin(rbp, no_struct);
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span: self.cover_span(start, self.prev_span()),
            };
        }
        lhs
    }

    /// Punctuation used as an operator that no `impl BinaryOperator<..>` declares.
    /// The parser learns its operators from those impls, so an undeclared one
    /// is indistinguishable from the end of an expression — which is why the
    /// symbol itself has to be named here rather than left to the caller.
    fn undeclared_operator(&mut self, symbol: &str) {
        let span = self.span();
        self.sink.emit(
            Diagnostic::error(format!("no operator `{symbol}` is declared"))
                .at(span)
                .help(format!(
                    "operators come from the standard library, not the grammar: \
                     declare one with `impl BinaryOperator<\"{symbol}\", Rhs, Out> \
                     for Lhs {{ attr precedence = N; … }}`"
                )),
        );
    }

    /// Longest declared custom operator beginning at the current token. This
    /// supports both word operators and punctuation split across lexer tokens.
    fn custom_operator_at(&self) -> Option<(BinOp, u8, u8, usize)> {
        let operators = self.operators_at(self.span())?;
        // The text of the current token and the tokens touching it, built
        // from the tokens so it also works over macro tokens.
        let mut tail = String::new();
        let mut ends = Vec::new();
        let mut i = self.pos;
        while i < self.tokens.len() && self.tokens[i].kind != TokenKind::Eof {
            if i > self.pos {
                let (prev, span) = (self.tokens[i - 1].span, self.tokens[i].span);
                if span.file != prev.file || span.start != prev.end {
                    break;
                }
            }
            tail.push_str(self.token_text(i));
            ends.push(tail.len());
            i += 1;
            if tail.len() > 16 {
                break; // longer than any operator
            }
        }
        let (symbol, &precedence) = operators
            .iter()
            .filter(|(symbol, _)| crate::syntax::ast::unary_operator_symbol(symbol).is_none())
            .filter(|(symbol, _)| tail.starts_with(symbol.as_str()))
            .max_by_key(|(symbol, _)| symbol.len())?;
        // The operator must end exactly where a token ends.
        let consumed = ends.iter().position(|&end| end == symbol.len())? + 1;
        Some((
            BinOp::Custom {
                symbol: symbol.clone(),
                precedence,
            },
            precedence,
            precedence.saturating_add(1),
            consumed,
        ))
    }

    /// A custom operator word acts as a reserved word wherever it is visible
    /// (owner, 2026-11-27, as VHDL reserves `and`): a function, variable or
    /// parameter of that name is an error. The operator stays callable by
    /// its string name, `"flip"(x)`.
    fn reject_operator_word(&mut self, name: &Ident) {
        let visible = self.operators_at(name.span).into_iter().flatten();
        let reserved = visible.map(|(key, _)| key).any(|key| {
            let symbol = crate::syntax::ast::unary_operator_symbol(key).unwrap_or(key);
            symbol == name.text
        });
        if reserved {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{}` is a custom operator here, so it cannot also name a function, \
                     variable or parameter",
                    name.text
                ))
                .at(name.span)
                .help(format!(
                    "rename it; the operator itself is called by name as `\"{}\"(..)`",
                    name.text
                )),
            );
        }
    }

    /// `"flip"(x)`, `"clip"(a, b)`: a custom operator called by its string
    /// name, as VHDL calls `"and"(a, b)`. One argument is the prefix
    /// operator, two the infix one.
    fn operator_call(
        operators: &HashMap<String, u8>,
        symbol: &str,
        mut args: Vec<Expr>,
        span: Span,
    ) -> Option<Expr> {
        match args.len() {
            1 => {
                let key = crate::syntax::ast::unary_operator_key(symbol);
                let precedence = *operators.get(&key)?;
                Some(Expr::Unary {
                    op: UnOp::Custom {
                        symbol: symbol.to_string(),
                        precedence,
                    },
                    rhs: Box::new(args.pop()?),
                    span,
                })
            }
            2 => {
                let precedence = *operators.get(symbol)?;
                let rhs = args.pop()?;
                let lhs = args.pop()?;
                Some(Expr::Binary {
                    op: BinOp::Custom {
                        symbol: symbol.to_string(),
                        precedence,
                    },
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                    span,
                })
            }
            _ => None,
        }
    }

    /// A prefix custom operator starting at the current token: its symbol,
    /// precedence and how many tokens it spans. A word must be a whole token;
    /// punctuation may span touching tokens, the longest declared match.
    fn custom_unary_at(&self) -> Option<(String, u8, usize)> {
        let operators = self.operators_at(self.span())?;
        let mut tail = String::new();
        let mut ends = Vec::new();
        let mut i = self.pos;
        while i < self.tokens.len() && self.tokens[i].kind != TokenKind::Eof {
            if i > self.pos {
                let (prev, span) = (self.tokens[i - 1].span, self.tokens[i].span);
                if span.file != prev.file || span.start != prev.end {
                    break;
                }
            }
            tail.push_str(self.token_text(i));
            ends.push(tail.len());
            i += 1;
            if tail.len() > 16 {
                break;
            }
        }
        let (symbol, precedence) = operators
            .iter()
            .filter_map(|(key, &precedence)| {
                crate::syntax::ast::unary_operator_symbol(key).map(|symbol| (symbol, precedence))
            })
            .filter(|(symbol, _)| tail.starts_with(symbol))
            .max_by_key(|(symbol, _)| symbol.len())?;
        let consumed = ends.iter().position(|&end| end == symbol.len())? + 1;
        Some((symbol.to_string(), precedence, consumed))
    }

    /// The text of the token at index `i`.
    fn token_text(&self, i: usize) -> &str {
        match &self.texts {
            Some(texts) => &texts[i],
            None => {
                let span = self.tokens[i].span;
                if let Some(text) = self.renamed.get(&span) {
                    return text;
                }
                &self.src[span.start as usize..span.end as usize]
            }
        }
    }

    /// Parse a prefix operator, or one of the expression forms that begins with
    /// a keyword such as `if` or `match`.
    fn parse_unary(&mut self, no_struct: bool) -> Expr {
        let start = self.span();
        // Rust-style if-expression: `if c { a } else { b }` (else required).
        if self.at(TokenKind::If) {
            return self.parse_if_expr();
        }
        // Match-expression: `match s { A => e1, _ => e2 }` in value position.
        if self.at(TokenKind::Match) {
            let m = self.parse_match();
            return Expr::Match {
                scrutinee: Box::new(m.scrutinee),
                arms: m.arms,
                span: m.span,
            };
        }
        // `!x` is what every C/Verilog/Rust habit reaches for, but `!` here
        // only ever marks a macro call (`assert!`). Take it as negation and say
        // so, instead of cascading "expected an expression" through the rest of
        // the statement.
        if self.at(TokenKind::Bang) && self.kind_at(self.pos + 1) != &TokenKind::LParen {
            let bang = self.bump();
            self.error_at(bang.span, "unary `!` is not an operator; use `not`");
            let rhs = self.parse_unary(no_struct);
            return Expr::Unary {
                op: UnOp::Not,
                rhs: Box::new(rhs),
                span: self.cover_span(start, self.prev_span()),
            };
        }
        // `flip x`: a prefix custom operator. Its operand takes every
        // operator binding tighter than it, so `flip a * b` is `(flip a) * b`
        // at precedence 100 and `flip (a * b)` at 85.
        if let Some((symbol, precedence, consumed)) = self.custom_unary_at() {
            for _ in 0..consumed {
                self.bump();
            }
            let rhs = self.parse_bin(precedence.saturating_add(1), no_struct);
            return Expr::Unary {
                op: UnOp::Custom { symbol, precedence },
                rhs: Box::new(rhs),
                span: self.cover_span(start, self.prev_span()),
            };
        }
        let op = match self.kind() {
            TokenKind::Minus => Some(UnOp::Neg),
            // `not` is the textual logical-negation prefix operator.
            TokenKind::Ident if self.cur_text() == "not" => Some(UnOp::Not),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let rhs = self.parse_unary(no_struct);
            return Expr::Unary {
                op,
                rhs: Box::new(rhs),
                span: self.cover_span(start, self.prev_span()),
            };
        }
        self.parse_postfix(no_struct)
    }

    /// `if c { a } else { b }` / `if c { a } else if d { b } else { c }` in
    /// expression position. A value-producing `if` must be total, so `else`
    /// is required; each branch is a single expression.
    fn parse_if_expr(&mut self) -> Expr {
        let start = self.span();
        self.bump(); // `if`
        let cond = self.parse_expr(true);
        self.expect(TokenKind::LBrace, "to open an if-expression branch");
        let then = self.parse_expr(false);
        self.expect(TokenKind::RBrace, "to close an if-expression branch");
        self.expect(
            TokenKind::Else,
            "— an `if` used as a value needs an `else` branch",
        );
        let els = if self.at(TokenKind::If) {
            self.parse_if_expr()
        } else {
            self.expect(TokenKind::LBrace, "to open the else branch");
            let e = self.parse_expr(false);
            self.expect(TokenKind::RBrace, "to close the else branch");
            e
        };
        Expr::IfExpr {
            cond: Box::new(cond),
            then: Box::new(then),
            els: Box::new(els),
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse postfix chains: field access, attributes, indexing, calls and
    /// construction.
    fn parse_postfix(&mut self, no_struct: bool) -> Expr {
        let start = self.span();
        let mut e = self.parse_primary(no_struct);
        loop {
            match self.kind() {
                // `e?`: marked as a call of `?`, a name no source can write;
                // `syntax::try_op` lowers it before resolution.
                TokenKind::CustomOp if self.cur_text() == "?" => {
                    e = self.question_mark(e, start);
                }
                TokenKind::Dot => {
                    e = self.field_access(e, start);
                }
                // Complex receivers use postfix attributes; simple paths are
                // classified during resolution. Diagnose the retired spelling.
                TokenKind::Tick | TokenKind::ColonColon => {
                    let accessor = self.bump();
                    if accessor.kind == TokenKind::Tick {
                        report_retired_attribute(self.sink, accessor.span);
                    }
                    let attr = self.parse_ident();
                    e = Expr::SysAttr {
                        base: Box::new(e),
                        attr,
                        span: self.cover_span(start, self.prev_span()),
                    };
                }
                TokenKind::LBracket => {
                    // `unsigned[8](x)`: a vector type's bounds, retired for
                    // `unsigned<8>(x)`.
                    self.warn_bracketed_vector(&e);
                    self.bump();
                    let index = self.parse_expr(false);
                    self.expect(TokenKind::RBracket, "to close an index");
                    e = Expr::Index {
                        base: Box::new(e),
                        index: Box::new(index),
                        span: self.cover_span(start, self.prev_span()),
                    };
                }
                TokenKind::LParen => {
                    let args = self.parse_call_args();
                    let span = self.cover_span(start, self.prev_span());
                    if let Expr::StrLit { text, span: at } = &e {
                        let text = text.clone();
                        let count = args.len();
                        let operators = self.operators_at(*at).filter(|operators| match count {
                            1 => operators
                                .contains_key(&crate::syntax::ast::unary_operator_key(&text)),
                            2 => operators.contains_key(&text),
                            _ => false,
                        });
                        if let Some(operators) = operators {
                            if let Some(operator) =
                                Self::operator_call(operators, &text, args, span)
                            {
                                e = operator;
                                continue;
                            }
                            break;
                        }
                        self.error_at(
                            span,
                            format!("no custom operator `{text}` takes {count} operand(s)"),
                        );
                    }
                    e = Expr::Call {
                        callee: Box::new(e),
                        type_args: Vec::new(),
                        qualifier: None,
                        args,
                        bang: false,
                        span,
                    };
                }
                // `ufixed<6, 2>::resize(x)`: an associated function of an
                // applied type, which is the call's `Self`.
                TokenKind::Lt
                    if matches!(e, Expr::Path(_))
                        && self.matched_angle_end(self.pos).is_some_and(|end| {
                            self.kind_at(end) == &TokenKind::ColonColon
                                && self.kind_at(end + 1) == &TokenKind::Ident
                                && (self.kind_at(end + 2) == &TokenKind::LParen
                                    // `Box1<integer>::pair<Bit>(..)`: arguments
                                    // of the function's own (#946).
                                    || self.kind_at(end + 2) == &TokenKind::Lt
                                        && self.angle_then_lparen(end + 2))
                        }) =>
                {
                    e = self.applied_type_call(e, start);
                }
                // `Word<8>(x)`, `Word<7..0>::left` of a family this file
                // declares: `<` opens its bounds, never a comparison. It
                // reads as the indexed form later stages know. So does
                // `[Word<8>; 2](..)` of any, where `;` follows.
                TokenKind::Lt
                    if matches!(&e, Expr::Path(path) if self.is_family(path))
                        && !self.matched_angle_end(self.pos).is_some_and(|end| {
                            self.kind_at(end) == &TokenKind::ColonColon
                                && self.kind_at(end + 2) == &TokenKind::LParen
                        })
                        || matches!(&e, Expr::Path(path)
                        if self.matched_angle_end(self.pos).is_some_and(|end| {
                            match self.kind_at(end) {
                                TokenKind::Semi => true,
                                // The retired `unsigned<8>[2]`.
                                TokenKind::LBracket => spelled_vector(path),
                                _ => false,
                            }
                        })) =>
                {
                    e = self.vector_bound_expr(e, start);
                }
                // `ufixed<8, 4>::low`, `Box1<16>::w`: an attribute of an
                // applied type, read on its default value, whose shape is the
                // type's (#893).
                TokenKind::Lt
                    if matches!(e, Expr::Path(_))
                        && self.matched_angle_end(self.pos).is_some_and(|end| {
                            self.kind_at(end) == &TokenKind::ColonColon
                                && self.kind_at(end + 1) == &TokenKind::Ident
                                && self.kind_at(end + 2) != &TokenKind::LParen
                                && self.kind_at(end + 2) != &TokenKind::ColonColon
                        }) =>
                {
                    e = self.applied_type_value(e, start);
                }
                TokenKind::Lt if matches!(e, Expr::Path(_)) && self.angle_then_lparen(self.pos) => {
                    e = self.generic_call(e, start);
                }
                // `assert!(...)`, `name![...]`, `name!{...}` — a macro call.
                // Its tokens are kept for a user macro; a built-in one reads
                // them as expressions.
                TokenKind::Bang
                    if self.kind_at(self.pos + 1) == &TokenKind::LParen
                        || (matches!(e, Expr::Path(_))
                            && matches!(
                                self.kind_at(self.pos + 1),
                                TokenKind::LBracket | TokenKind::LBrace
                            )) =>
                {
                    e = self.macro_call(e, start);
                }
                _ => break,
            }
        }
        e
    }

    // A level of nested expressions passes through `parse_postfix` once, so each
    // form that needs locals has a function, and a frame, of its own.

    /// `e.field`, or a tuple position `e.0`, after `e`.
    fn field_access(&mut self, mut e: Expr, start: Span) -> Expr {
        self.bump();
        // A tuple position: `t.0`. The lexer reads `t.0.1` as
        // `t` `.` `0.1`, so a real splits into two positions.
        let fields = match self.kind() {
            TokenKind::Int | TokenKind::Float
                if self
                    .cur_text()
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b == b'.') =>
            {
                let text = self.cur_text().to_string();
                let t = self.bump();
                let mut offset = t.span.start;
                text.split('.')
                    .map(|digits| {
                        let len = digits.len() as u32;
                        let span = Span {
                            start: offset,
                            end: offset + len,
                            ..t.span
                        };
                        offset += len + 1;
                        Ident {
                            text: digits.to_string(),
                            span,
                        }
                    })
                    .collect()
            }
            _ => vec![self.parse_ident()],
        };
        for field in fields {
            let span = self.cover_span(start, field.span);
            e = Expr::Field {
                base: Box::new(e),
                field,
                span,
            };
        }
        e
    }

    /// `e::name(..)` of an applied type `e<..>`, after `e`.
    fn applied_type_call(&mut self, e: Expr, start: Span) -> Expr {
        let Expr::Path(mut path) = e else {
            unreachable!()
        };
        let args = self.parse_applied_args(spelled_vector(&path));
        let qualifier = Type::Generic {
            base: Box::new(Type::Path(path.clone())),
            args,
            span: self.cover_span(start, self.prev_span()),
        };
        while self.eat(TokenKind::ColonColon) {
            path.segments.push(self.parse_ident());
        }
        path.span = self.cover_span(start, self.prev_span());
        let type_args = if self.at(TokenKind::Lt) {
            self.parse_call_generic_args(false)
        } else {
            Vec::new()
        };
        if !self.at(TokenKind::LParen) {
            self.error_here("expected `(`: a type with arguments heads a call");
        }
        let args = self.parse_call_args();
        Expr::Call {
            callee: Box::new(Expr::Path(path)),
            type_args,
            qualifier: Some(Box::new(qualifier)),
            args,
            bang: false,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// `e<..>(..)`, after `e`.
    fn generic_call(&mut self, e: Expr, start: Span) -> Expr {
        let bounds = matches!(&e, Expr::Path(path) if spelled_vector(path));
        let type_args = self.parse_call_generic_args(bounds);
        let args = self.parse_call_args();
        Expr::Call {
            callee: Box::new(e),
            type_args,
            qualifier: None,
            args,
            bang: false,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// The `<..>` of a call. A name-shaped argument (`string`, `unsigned<8>`)
    /// is a type here; a value (`32`) stays an expression.
    fn parse_call_generic_args(&mut self, bounds: bool) -> Vec<GenericArg> {
        self.parse_applied_args(bounds)
            .into_iter()
            .map(|arg| match arg {
                // An indexed name is a width: `unsigned<WIDTHS[0]>(x)`.
                GenericArg::Positional(Expr::Index { .. }) if bounds => arg,
                GenericArg::Positional(_) => match arg.as_type() {
                    Some(ty) => GenericArg::PositionalType(ty),
                    None => arg,
                },
                other => other,
            })
            .collect()
    }

    /// `e!(..)`, `e![..]` or `e!{..}`, after `e`.
    fn macro_call(&mut self, e: Expr, start: Span) -> Expr {
        self.bump(); // `!`
        let open = self.pos;
        let mut margs = self.capture_macro_args();
        let read = match margs.delim {
            MacroDelim::Paren => self.expression_args(&margs.tokens),
            _ => None,
        };
        let args = if let Some(args) = read {
            margs.parsed = true;
            args
        } else if margs.delim == MacroDelim::Paren && Self::is_builtin_macro(&e) {
            // A built-in macro's arguments are expressions: say
            // what is wrong with them where they are.
            let end = self.pos;
            self.pos = open;
            let args = self.parse_call_args();
            self.pos = end;
            margs.parsed = true;
            args
        } else {
            Vec::new()
        };
        let span = self.cover_span(start, self.prev_span());
        self.macro_args.entry(span).or_default().push(margs);
        Expr::Call {
            callee: Box::new(e),
            type_args: Vec::new(),
            qualifier: None,
            args,
            bang: true,
            span,
        }
    }

    /// Whether a path and `!` and an opening delimiter start here: a macro
    /// invocation in item position.
    fn at_macro_call(&self) -> bool {
        let mut i = self.pos;
        loop {
            if !matches!(self.kind_at(i), TokenKind::Ident | TokenKind::Super) {
                return false;
            }
            i += 1;
            if self.kind_at(i) != &TokenKind::ColonColon {
                break;
            }
            i += 1;
        }
        self.kind_at(i) == &TokenKind::Bang
            && matches!(
                self.kind_at(i + 1),
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace
            )
    }

    /// Whether `callee` names one of the compiler's built-in macros.
    fn is_builtin_macro(callee: &Expr) -> bool {
        is_builtin_macro(callee)
    }

    /// Read a macro call's delimited arguments, from the opening delimiter
    /// through the closing one, as tokens.
    fn capture_macro_args(&mut self) -> MacroArgs {
        let delim = match self.kind() {
            TokenKind::LParen => MacroDelim::Paren,
            TokenKind::LBracket => MacroDelim::Bracket,
            _ => MacroDelim::Brace,
        };
        MacroArgs {
            delim,
            tokens: self.capture_delimited(),
            parsed: false,
        }
    }

    /// The tokens as comma-separated expressions, if they are that. Read once:
    /// a call nested in another is read with it, and twice at each level was
    /// 2^n times.
    fn expression_args(&mut self, tokens: &[MacroToken]) -> Option<Vec<Expr>> {
        let at = self.prev_span();
        let cfg = Rc::clone(&self.cfg);
        let mut scratch = DiagnosticSink::new();
        let mut sub =
            Parser::from_macro_tokens(tokens, &mut scratch, self.custom_operators, false, at);
        sub.share_cfg(&cfg);
        sub.depth = self.depth;
        let args = sub.parse_comma_exprs();
        let whole = sub.at(TokenKind::Eof);
        let nested = sub.take_macro_args();
        if !whole || scratch.has_errors() {
            return None;
        }
        merge_macro_args(&mut self.macro_args, nested);
        for diagnostic in scratch.diagnostics() {
            self.sink.emit(diagnostic.clone());
        }
        Some(args)
    }

    /// Comma-separated expressions up to the end of the stream.
    fn parse_comma_exprs(&mut self) -> Vec<Expr> {
        let mut args = Vec::new();
        while !self.at(TokenKind::Eof) {
            args.push(self.parse_expr(false));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        args
    }

    /// The tokens between a balanced pair of delimiters, consuming both.
    fn capture_delimited(&mut self) -> Vec<MacroToken> {
        let open_span = self.span();
        self.bump(); // the opening delimiter
        let mut depth = 0usize;
        let mut tokens = Vec::new();
        loop {
            match self.kind() {
                TokenKind::Eof => {
                    self.error_at(open_span, "this delimiter is never closed");
                    return tokens;
                }
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace if depth == 0 => {
                    self.bump();
                    return tokens;
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                _ => {}
            }
            let t = self.bump();
            tokens.push(MacroToken {
                text: self.text_of(t.span).to_string(),
                kind: t.kind,
                span: t.span,
            });
        }
    }

    /// `macro name($a: expr, …) { body }`, at `macro`.
    fn parse_macro(&mut self, is_pub: bool) -> MacroDecl {
        let start = if is_pub {
            self.prev_span()
        } else {
            self.span()
        };
        self.bump(); // `macro`
        let name = self.parse_ident();
        self.expect(TokenKind::LParen, "to open the macro's parameters");
        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            if !self.expect(TokenKind::Dollar, "before a macro parameter (`$x: expr`)") {
                break;
            }
            let param = self.parse_ident();
            self.expect(TokenKind::Colon, "after a macro parameter's name");
            let kind_name = self.parse_word();
            let kind = FragmentKind::from_name(&kind_name.text).unwrap_or_else(|| {
                self.sink.emit(
                    Diagnostic::error(format!("`{}` is not a fragment kind", kind_name.text))
                        .at(kind_name.span)
                        .help("use expr, ident, type, path, stmt, item or tokens"),
                );
                FragmentKind::Tokens
            });
            // `$xs: expr...` takes the remaining arguments.
            let variadic =
                self.at(TokenKind::DotDot) && self.kind_at(self.pos + 1) == &TokenKind::Dot;
            if variadic {
                self.bump();
                self.bump();
            }
            params.push(MacroParam {
                name: param,
                kind,
                variadic,
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        if let Some(early) = params.iter().rev().skip(1).find(|p| p.variadic) {
            let span = early.name.span;
            self.error_at(
                span,
                "only the last macro parameter can take several arguments (`...`)",
            );
        }
        self.expect(TokenKind::RParen, "to close the macro's parameters");
        let body = if self.at(TokenKind::LBrace) {
            self.capture_delimited()
        } else {
            self.error_here("expected `{` to open the macro's body");
            Vec::new()
        };
        MacroDecl {
            is_pub,
            name,
            params,
            body,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse a parenthesized, comma-separated argument list.
    fn parse_call_args(&mut self) -> Vec<Expr> {
        self.expect(TokenKind::LParen, "to open a call");
        let mut args = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            args.push(self.parse_expr(false));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "to close a call");
        args
    }

    /// Parse a primary expression: a literal, path, parenthesized group,
    /// concatenation, or array.
    fn parse_primary(&mut self, no_struct: bool) -> Expr {
        let start = self.span();
        match self.kind() {
            TokenKind::Int | TokenKind::Float => {
                let t = self.bump();
                let text = self.text_of(t.span);
                let text = match t.kind {
                    TokenKind::Float => plain_decimal(text),
                    _ => None,
                }
                .unwrap_or_else(|| text.to_string());
                // An identifier glued to the number is a unit/type suffix:
                // `1ns`, `10MHz`, `5i` (the lexer splits them into two tokens).
                if self.at(TokenKind::Ident) && self.span().start == t.span.end {
                    let suffix = self.parse_ident();
                    let span = self.cover_span(t.span, self.prev_span());
                    return Expr::SuffixLit { text, suffix, span };
                }
                Expr::Int { text, span: t.span }
            }
            TokenKind::CharacterLit => {
                let t = self.bump();
                let ch = char_literal_value(self.text_of(t.span));
                Expr::CharLit { ch, span: t.span }
            }
            TokenKind::StrLit => {
                let t = self.bump();
                let raw = self.text_of(t.span);
                // One quote off each end: `"say \""` ends in an escaped quote,
                // which trimming every quote cut to a backslash (#642).
                let inner = raw
                    .strip_prefix('"')
                    .and_then(|raw| raw.strip_suffix('"'))
                    .unwrap_or(raw);
                let text = unescape(inner);
                Expr::StrLit { text, span: t.span }
            }
            // `(e)` groups; `(a, b, ..)` is a tuple.
            TokenKind::LParen => {
                let open = self.bump();
                let inner = self.parse_expr(false);
                if !self.at(TokenKind::Comma) {
                    self.expect(TokenKind::RParen, "to close a parenthesized expression");
                    return inner;
                }
                let mut elems = vec![inner];
                while self.eat(TokenKind::Comma) && !self.at(TokenKind::RParen) {
                    elems.push(self.parse_expr(false));
                }
                self.expect(TokenKind::RParen, "to close a tuple");
                Expr::Tuple {
                    elems,
                    span: self.cover_span(open.span, self.prev_span()),
                }
            }
            // `builtin # assert(…)`: a compiler primitive, for `core`'s macro
            // bodies (siox-paper/docs/language.md §3.30). It reads as the bang call the compiler
            // has always lowered; the expansion pass checks where it stands.
            TokenKind::Ident
                if self.cur_text() == "builtin"
                    && self.kind_at(self.pos + 1) == &TokenKind::Pound =>
            {
                let start = self.span();
                self.bump(); // `builtin`
                self.bump(); // `#`
                let name = self.parse_ident();
                let callee = Expr::Path(Path {
                    span: name.span,
                    segments: vec![name],
                });
                let args = if self.at(TokenKind::LParen) {
                    self.parse_call_args()
                } else {
                    self.error_here("expected `(` after a builtin primitive's name");
                    Vec::new()
                };
                Expr::Call {
                    callee: Box::new(callee),
                    type_args: Vec::new(),
                    qualifier: None,
                    args,
                    bang: true,
                    span: self.cover_span(start, self.prev_span()),
                }
            }
            TokenKind::Ident if self.cur_text() == "true" || self.cur_text() == "false" => {
                // Std owns the variants and values; resolution selects the
                // registered enum without looking up a user-spellable qualifier.
                let variant = self.cur_text().to_string();
                let t = self.bump();
                Expr::Path(Path::boolean_literal(variant, t.span))
            }
            // A one-letter prefix glued to a string is a bit-string literal:
            // `x"123ABC"` (hex) / `o"17"` (octal). The parser only recognizes
            // the *shape* (a single-letter prefix); which prefixes are valid is
            // owned by std's `impl Prefix for T` and checked in typeck. A bare
            // `"1010"` needs no prefix (it reads as a Logic array by context).
            TokenKind::Ident
                if is_prefix_letter(self.cur_text())
                    && self.kind_at(self.pos + 1) == &TokenKind::StrLit
                    && self.span_at(self.pos + 1).start == self.span().end =>
            {
                let p = self.bump();
                let base = self.text_of(p.span).chars().next().unwrap_or('x');
                let t = self.bump();
                let digits = self.text_of(t.span).trim_matches('"').to_string();
                Expr::BitStrLit {
                    base,
                    digits,
                    span: self.cover_span(p.span, t.span),
                }
            }
            TokenKind::Ident | TokenKind::SelfKw | TokenKind::Super => {
                self.parse_path_expr_or_construct(no_struct)
            }
            // A leading `{`: `{ .field = ... }` is a name-less struct literal
            // (typed from context); `{ a, b }` is a bit concatenation.
            TokenKind::LBrace
                if matches!(
                    self.kind_at(self.pos + 1),
                    TokenKind::Dot | TokenKind::DotDot
                ) =>
            {
                self.parse_construct(start, None)
            }
            TokenKind::LBrace => self.parse_concat(start),
            // `[a, b, c]` is an array literal (spec 3.23), distinct from `{..}`
            // concatenation and from `t[i]` indexing.
            TokenKind::LBracket => self.array_literal(start),
            _ => {
                self.error_here("expected an expression");
                // Synthesize a placeholder so callers can keep going.
                Expr::Int {
                    text: String::new(),
                    span: start,
                }
            }
        }
    }

    /// Parse `{a, b, c}` bit concatenation, most significant element first.
    fn parse_concat(&mut self, start: Span) -> Expr {
        self.expect(TokenKind::LBrace, "to open a concatenation");
        let mut parts = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            // `{ x, .b = 4 }` — spec 3.12: a connection block is all
            // positional or all `.port = value`, never both. Without this the
            // `.` restarted expression parsing and one mistake cascaded into
            // nine errors, none of which named the actual rule.
            if self.at(TokenKind::Dot) {
                self.error_here(
                    "a connection block is either all positional or all `.port = value`",
                );
                // Consume the rest of the block so the file still parses.
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    self.bump();
                }
                break;
            }
            parts.push(self.parse_expr(false));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBrace, "to close a concatenation");
        Expr::Concat {
            parts,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// A path expression, possibly an instance/struct construction. `::` is
    /// namespace/type selection or attributes, classified during resolution.
    /// Attributes on complex receivers are handled by the postfix loop.
    fn parse_path_expr_or_construct(&mut self, no_struct: bool) -> Expr {
        let start = self.span();
        let mut segments = vec![self.parse_ident()];
        while self.at(TokenKind::ColonColon)
            && matches!(
                self.kind_at(self.pos + 1),
                TokenKind::Ident | TokenKind::Super
            )
        {
            self.bump(); // `::`
            segments.push(self.parse_ident());
        }
        let path = Path {
            segments,
            span: self.cover_span(start, self.prev_span()),
        };

        // Construction: `Counter<W = 8> { ... }` or `Packet { ... }`.
        if self.at(TokenKind::Lt) && self.angle_then_brace(self.pos) {
            let args = self.parse_generic_args();
            let ty = Type::Generic {
                base: Box::new(Type::Path(path)),
                args,
                span: self.cover_span(start, self.prev_span()),
            };
            return self.parse_construct(start, Some(ty));
        }
        if self.at(TokenKind::LBrace) && !no_struct {
            return self.parse_construct(start, Some(Type::Path(path)));
        }
        Expr::Path(path)
    }

    /// Parse struct or instance construction, including the `..base` spread and
    /// positional arguments.
    fn parse_construct(&mut self, start: Span, ty: Option<Type>) -> Expr {
        self.expect(TokenKind::LBrace, "to open a construction");
        let mut args = Vec::new();
        // A leading `..base` is a struct spread-update: take every field from
        // `base`, then override with the explicit `.field = v` args that follow.
        let spread = if self.eat(TokenKind::DotDot) {
            let base = self.parse_expr(false);
            self.eat(TokenKind::Comma);
            Some(Box::new(base))
        } else {
            None
        };
        // A block is either all-named explicit (`.a = x`) or all positional
        // (`x, y` — bound by declaration order). Mixing the two is rejected once
        // we know which shape the first argument set. There is no bare `.a`
        // name-shorthand: a `.field` always takes a value. A spread forces the
        // named form.
        let mut positional: Option<bool> = spread.is_some().then_some(false);
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let cstart = self.span();
            let is_pos = !self.at(TokenKind::Dot);
            match positional {
                None => positional = Some(is_pos),
                Some(prev) if prev != is_pos => {
                    self.error_here("cannot mix positional and `.field` connections");
                }
                _ => {}
            }
            let (field, value) = if is_pos {
                // Positional: a bare expression, bound by ordinal position.
                (None, Some(self.parse_expr(false)))
            } else {
                self.expect(TokenKind::Dot, "before a connection field");
                let field = Some(self.parse_ident());
                let value = if self.eat(TokenKind::Eq) {
                    Some(self.parse_expr(false))
                } else {
                    self.error_here(
                        "a `.field` connection needs a value: `.field = signal` \
                         (or drop the dot for positional `{ signal }`)",
                    );
                    None
                };
                (field, value)
            };
            args.push(ConnectArg {
                field,
                value,
                span: self.cover_span(cstart, self.prev_span()),
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBrace, "to close a construction");
        Expr::Construct {
            ty,
            args,
            spread,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    // --- types --------------------------------------------------------------

    /// Parse a type expression, including a trailing view application.
    fn parse_type(&mut self) -> Type {
        let start = self.span();
        let first = self.parse_type_core();
        // Two adjacent type names form an applied view: `Stream<T> Source`.
        // The backing type comes first and the view follows it, matching a
        // port's `name: Type direction` shape — the slot after the type holds
        // either a direction or a view.
        if matches!(self.kind(), TokenKind::Ident) && self.cur_text() != "where" {
            let view_ty = self.parse_type_core();
            let view = match view_ty {
                Type::Path(p) => p,
                _ => {
                    self.error_here("a view name after its backing type cannot have arguments");
                    return first;
                }
            };
            return apply_view(first, view, self.cover_span(start, self.prev_span()));
        }
        first
    }

    /// Parse a type without view application: a path plus any generic arguments
    /// and index brackets.
    fn parse_type_core(&mut self) -> Type {
        let start = self.span();
        // `(A, B)` is a tuple; `(T)` is `T`. Either may be indexed after:
        // `(Bit, Bit)[4]`.
        let mut ty = if self.eat(TokenKind::LParen) {
            let first = self.parse_type();
            if self.at(TokenKind::Comma) {
                let mut elems = vec![first];
                while self.eat(TokenKind::Comma) && !self.at(TokenKind::RParen) {
                    elems.push(self.parse_type());
                }
                self.expect(TokenKind::RParen, "to close a tuple type");
                Type::Tuple {
                    elems,
                    span: self.cover_span(start, self.prev_span()),
                }
            } else {
                self.expect(TokenKind::RParen, "to close a parenthesized type");
                first
            }
        } else if self.eat(TokenKind::LBracket) {
            // `[T; N]`, `[T; lo..hi]`, unconstrained `[T]` (Rust's form).
            let element = self.parse_type();
            let index = if self.eat(TokenKind::Semi) {
                Some(Box::new(self.parse_expr(false)))
            } else {
                None
            };
            self.expect(TokenKind::RBracket, "to close an array type");
            if index.is_some()
                && matches!(&element, Type::Path(path) if self.is_family(path) || spelled_vector(path))
            {
                self.error_here("an array of vectors needs their width: `[unsigned<8>; N]`");
            }
            return Type::Indexed {
                base: Box::new(element),
                index,
                vector: false,
                span: self.cover_span(start, self.prev_span()),
            };
        } else {
            Type::Path(self.parse_path())
        };
        if matches!(&ty, Type::Path(path) if self.is_family(path)) && self.at(TokenKind::Lt) {
            let index = self.parse_vector_bound();
            ty = Type::Indexed {
                base: Box::new(ty),
                index: Some(Box::new(index)),
                vector: true,
                span: self.cover_span(start, self.prev_span()),
            };
        }
        if let (Type::Path(path), TokenKind::Lt) = (&ty, self.kind()) {
            let args = self.parse_applied_args(spelled_vector(path));
            ty = Type::Generic {
                base: Box::new(ty),
                args,
                span: self.cover_span(start, self.prev_span()),
            };
        }
        let base_end = self.prev_span();
        let mut retired_vector = None;
        if matches!(&ty, Type::Path(path) if self.is_family(path) || spelled_vector(path))
            && self.at(TokenKind::LBracket)
        {
            let (vector, fixed) = self.retired_vector_brackets(ty, start);
            retired_vector = Some(fixed);
            ty = vector;
        }
        let applicability = match &ty {
            Type::Path(path)
                if !matches!(path.segments.as_slice(), [name]
                if matches!(name.text.as_str(), "integer" | "natural" | "real" | "Char")) =>
            {
                Applicability::MaybeIncorrect
            }
            _ => Applicability::MachineApplicable,
        };
        let mut indices = Vec::new();
        while self.at(TokenKind::LBracket) {
            self.bump();
            let index = if self.at(TokenKind::RBracket) {
                None
            } else {
                Some(Box::new(self.parse_expr(false)))
            };
            self.expect(TokenKind::RBracket, "to close a type index");
            indices.push(index.as_ref().and_then(|index| {
                self.source_text(crate::syntax::ast::expr_span(index))
                    .map(str::to_string)
            }));
            ty = Type::Indexed {
                base: Box::new(ty),
                index,
                vector: false,
                span: self.cover_span(start, self.prev_span()),
            };
        }
        if !indices.is_empty() {
            let indexed = self.cover_span(start, self.prev_span());
            // A macro body has no file text to rewrite: no fix there.
            let base = retired_vector.unwrap_or_else(|| {
                self.source_text(self.cover_span(start, base_end))
                    .map(str::to_string)
            });
            let base = self.editable_type_text(indexed).and(base.as_deref());
            report_retired_array_suffix(self.sink, indexed, base, &indices, applicability);
        } else if let Some(fixed) = retired_vector {
            report_retired_vector_suffix(self.sink, type_span(&ty), fixed);
        }
        ty
    }

    /// Parse a `<...>` argument list, deciding per argument whether it is
    /// unambiguously type-shaped or must stay an expression until a later stage
    /// knows the parameter's kind.
    fn parse_generic_args(&mut self) -> Vec<GenericArg> {
        self.parse_applied_args(false)
    }

    /// The arguments of an applied type. `bounds`: its name is one whose
    /// width may be a bare sum (see [`spelled_vector`]).
    fn parse_applied_args(&mut self, bounds: bool) -> Vec<GenericArg> {
        self.expect(TokenKind::Lt, "to open a generic argument list");
        let mut args = Vec::new();
        while !self.at_generic_end() && !self.at(TokenKind::Eof) {
            if self.at(TokenKind::Ident) && self.kind_at(self.pos + 1) == &TokenKind::Eq {
                let name = self.parse_ident();
                self.bump(); // `=`
                if self.generic_arg_starts_nested_type() {
                    let ty = self.parse_type();
                    args.push(GenericArg::NamedType { name, ty });
                } else {
                    let value = self.parse_generic_value();
                    args.push(GenericArg::Named { name, value });
                }
            } else if bounds && !self.generic_arg_is_applied_type() {
                args.push(GenericArg::Positional(self.parse_bound_value()));
            } else if self.generic_arg_starts_nested_type() {
                args.push(GenericArg::PositionalType(self.parse_type()));
            } else {
                args.push(GenericArg::Positional(self.parse_generic_value()));
            }
            self.check_generic_operand();
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.close_generic("to close a generic argument list");
        args
    }

    /// A bare name can be either a value or a type parameter, but a path
    /// immediately followed by its own `<...>` is unambiguously a nested type
    /// application in a surrounding generic argument list.
    fn generic_arg_starts_nested_type(&self) -> bool {
        // `Vec<[integer; 4]>`, `Vec<[T]>`: an array type. `Foo<[1, 2]>`,
        // `Foo<[a, b]>`: an array value.
        if self.at(TokenKind::LBracket) {
            return self.type_shape_end(self.pos).is_some();
        }
        // `Option<(unsigned<8>, integer)>`: a tuple type. `(N)` is a value.
        if self.at(TokenKind::LParen) {
            return self.paren_holds_comma() && self.type_shape_end(self.pos).is_some();
        }
        if !self.at(TokenKind::Ident) {
            return false;
        }
        let mut position = self.pos + 1;
        while self.kind_at(position) == &TokenKind::ColonColon
            && self.kind_at(position + 1) == &TokenKind::Ident
        {
            position += 2;
        }
        // `Foo<T[2]>`: the retired postfix array type, parsed as a type to
        // report it with its fix. (A value argument is never an index.)
        if self.kind_at(position) == &TokenKind::LBracket {
            return true;
        }
        let mut cursor = position;
        while self.kind_at(cursor) == &TokenKind::LBracket {
            if self.kind_at(cursor + 1) == &TokenKind::RBracket {
                return true;
            }
            let mut depth = 0usize;
            loop {
                match self.kind_at(cursor) {
                    TokenKind::LBracket => depth += 1,
                    TokenKind::RBracket => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    TokenKind::Eof => return false,
                    _ => {}
                }
                cursor += 1;
            }
            cursor += 1;
        }
        self.kind_at(position) == &TokenKind::Lt
    }

    /// Whether the whole argument is an applied, tuple or array type, where a
    /// width could stand as well: `unsigned<Box<3>>` of a program's own
    /// `unsigned`. `WIDTHS[0]`, `f<8>(1)` and `Word<4>::length` are widths.
    fn generic_arg_is_applied_type(&self) -> bool {
        let Some(end) = self.type_shape_end(self.pos) else {
            return false;
        };
        let angles = (self.pos..end).fold(0i32, |open, i| match self.kind_at(i) {
            TokenKind::Lt => open + 1,
            TokenKind::Shl => open + 2,
            TokenKind::Gt => open - 1,
            TokenKind::Shr => open - 2,
            _ => open,
        });
        // A last `>>` that closes the surrounding list too, or that list's
        // own end or comma.
        let whole = angles < 0
            || matches!(
                self.kind_at(end),
                TokenKind::Comma | TokenKind::Gt | TokenKind::Shr
            );
        let applied = matches!(self.kind_at(end - 1), TokenKind::Gt | TokenKind::Shr);
        whole && (applied || !self.at(TokenKind::Ident))
    }

    /// The token index just past a type-shaped run starting at `i`, or `None`
    /// when the tokens there cannot be a type. Type-shaped: a path with
    /// optional `<...>` arguments (and retired `[..]` suffixes, kept so they
    /// still report E-P042), a tuple `(A, B)`, an array `[T; N]` or `[T]`. So
    /// `[1, 2]`, `[a, b]` and `[[1], [2]]` are not, while `[T]` and
    /// `[[T; 2]; 3]` are. A bare `[a]` reads as the open array type `[a]`.
    fn type_shape_end(&self, mut i: usize) -> Option<usize> {
        let skip_brackets = |mut i: usize| {
            let mut depth = 0usize;
            loop {
                match self.kind_at(i) {
                    TokenKind::LBracket => depth += 1,
                    TokenKind::RBracket => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i + 1);
                        }
                    }
                    TokenKind::Eof => return None,
                    _ => {}
                }
                i += 1;
            }
        };
        match self.kind_at(i) {
            TokenKind::Ident => {
                i += 1;
                while self.kind_at(i) == &TokenKind::ColonColon
                    && self.kind_at(i + 1) == &TokenKind::Ident
                {
                    i += 2;
                }
                if self.kind_at(i) == &TokenKind::Lt {
                    i = self.matched_angle_end(i)?;
                }
                while self.kind_at(i) == &TokenKind::LBracket {
                    i = skip_brackets(i)?;
                }
                Some(i)
            }
            TokenKind::LParen => loop {
                i = self.type_shape_end(i + 1)?;
                match self.kind_at(i) {
                    TokenKind::Comma => {}
                    TokenKind::RParen => return Some(i + 1),
                    _ => return None,
                }
            },
            TokenKind::LBracket => {
                let end = self.type_shape_end(i + 1)?;
                match self.kind_at(end) {
                    TokenKind::RBracket => Some(end + 1),
                    // The size or range after `;` is a value: skip it.
                    TokenKind::Semi => skip_brackets(i),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// One generic argument value: a postfix expression, optionally extended
    /// into a range (`integer<0..255>`, value-range constraints on numerics).
    /// Bounds may be negative (`integer<-32768..32767>`).
    fn parse_generic_value(&mut self) -> Expr {
        let start = self.span();
        let lo = self.parse_generic_atom();
        if self.at(TokenKind::DotDot) {
            self.bump();
            let hi = self.parse_generic_atom();
            let span = self.cover_span(start, self.prev_span());
            return Expr::Range {
                lo: Box::new(lo),
                hi: Box::new(hi),
                span,
            };
        }
        lo
    }

    /// A generic argument is a postfix expression, so `Bank<K * 2>` stops
    /// after `K` and the list then fails to close — reported as "expected `>`",
    /// which says nothing about the cause or the cure. The restriction is
    /// deliberate (`Bank<K > 2>` would otherwise be ambiguous, the problem
    /// Rust solves by requiring braces), and parentheses already work, so
    /// point at them.
    fn check_generic_operand(&mut self) {
        let operator = match self.kind() {
            TokenKind::Plus => "+",
            TokenKind::Minus => "-",
            TokenKind::Star => "*",
            TokenKind::Slash => "/",
            TokenKind::Percent => "%",
            TokenKind::Shl => "<<",
            // `>>` is deliberately absent: `close_generic` splits it into two
            // closing brackets so a bound like `struct Wrap<T: Meter<8>>`
            // parses, and reading it as a shift here would reject every one.
            _ => return,
        };
        let span = self.span();
        self.error_at(
            span,
            format!("`{operator}` needs parentheses here: write `(a {operator} b)`"),
        );
        // Consume the rest of the expression so the list can still close and
        // the parse keeps going (best-effort, per the stage conventions).
        self.bump();
        let _ = self.parse_generic_atom();
    }

    /// Parse one expression-shaped generic argument.
    fn parse_generic_atom(&mut self) -> Expr {
        if self.at(TokenKind::Minus) {
            let start = self.span();
            self.bump();
            let rhs = self.parse_postfix(false);
            let span = self.cover_span(start, self.prev_span());
            return Expr::Unary {
                op: UnOp::Neg,
                rhs: Box::new(rhs),
                span,
            };
        }
        self.parse_postfix(false)
    }

    // --- params -------------------------------------------------------------

    /// Parse a parameter list if one is present, otherwise return an empty one.
    fn parse_params_opt(&mut self) -> Params {
        if self.at(TokenKind::Lt) {
            self.parse_params()
        } else {
            Params::default()
        }
    }

    /// Parse a `<W: integer, T>` parameter list.
    fn parse_params(&mut self) -> Params {
        self.expect(TokenKind::Lt, "to open a parameter list");
        let mut params = Vec::new();
        while !self.at_generic_end() && !self.at(TokenKind::Eof) {
            let pstart = self.span();
            let name = self.parse_ident();
            let bound = if self.eat(TokenKind::Colon) {
                Some(self.parse_type())
            } else {
                None
            };
            params.push(Param {
                name,
                bound,
                span: self.cover_span(pstart, self.prev_span()),
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.close_generic("to close a parameter list");
        Params { params }
    }

    /// Parse a `::`-separated path.
    fn parse_path(&mut self) -> Path {
        let start = self.span();
        let mut segments = vec![self.parse_ident()];
        while self.at(TokenKind::ColonColon)
            && matches!(
                self.kind_at(self.pos + 1),
                TokenKind::Ident | TokenKind::Super
            )
        {
            self.bump(); // `::`
            segments.push(self.parse_ident());
        }
        Path {
            segments,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// Parse an identifier, accepting `self` since it may head a path.
    /// Whether the parenthesis at the cursor holds a comma at its own depth,
    /// which makes it a tuple rather than a grouping.
    /// Whether the `{ … }` starting here is followed by `=`: an assignment to
    /// a concatenation, not a scoped block.
    fn brace_is_assignment_target(&self) -> bool {
        let mut depth = 0usize;
        let mut pos = self.pos;
        loop {
            match self.kind_at(pos) {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return self.kind_at(pos + 1) == &TokenKind::Eq;
                    }
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            pos += 1;
        }
    }

    fn paren_holds_comma(&self) -> bool {
        let mut depth = 0usize;
        let mut pos = self.pos;
        loop {
            match self.kind_at(pos) {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::Comma if depth == 1 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
            pos += 1;
        }
    }

    fn parse_ident(&mut self) -> Ident {
        if self.at(TokenKind::Ident) || self.at(TokenKind::SelfKw) || self.at(TokenKind::Super) {
            let t = self.bump();
            Ident {
                text: self.text_of(t.span).to_string(),
                span: t.span,
            }
        } else {
            let at = self.span();
            let text = self.text_of(at).to_string();
            // `struct P { in: Bit }`: the word is where a name stands.
            let named = matches!(
                self.kind_at(self.pos + 1),
                TokenKind::Colon | TokenKind::Comma | TokenKind::Eq | TokenKind::RParen
            );
            if named && text.starts_with(|c: char| c.is_ascii_alphabetic()) {
                self.sink.emit(
                    Diagnostic::error(format!("`{text}` is a keyword, not a name"))
                        .at(at)
                        .help("choose another name"),
                );
                self.bump();
                return Ident { text, span: at };
            }
            self.error_here("expected an identifier");
            Ident {
                text: String::new(),
                span: at,
            }
        }
    }

    /// Like [`Self::parse_ident`] but also accepts keyword tokens used as plain
    /// names (e.g. attribute targets `entity`, `let`, `port`).
    fn parse_word(&mut self) -> Ident {
        if self.is_name_token() {
            let t = self.bump();
            Ident {
                text: self.text_of(t.span).to_string(),
                span: t.span,
            }
        } else {
            self.error_here("expected a name");
            Ident {
                text: String::new(),
                span: self.span(),
            }
        }
    }

    /// Whether the current token can serve as a name. Some keywords are also
    /// valid field and member names.
    fn is_name_token(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::Ident
                | TokenKind::SelfKw
                | TokenKind::Module
                | TokenKind::Using
                | TokenKind::Use
                | TokenKind::Type
                | TokenKind::Super
                | TokenKind::Pub
                | TokenKind::Entity
                | TokenKind::Impl
                | TokenKind::Struct
                | TokenKind::View
                | TokenKind::Enum
                | TokenKind::Trait
                | TokenKind::Attr
                | TokenKind::Const
                | TokenKind::Let
                | TokenKind::Fn
                | TokenKind::In
                | TokenKind::Out
                | TokenKind::Inout
                | TokenKind::If
                | TokenKind::Else
                | TokenKind::Match
                | TokenKind::For
                | TokenKind::Return
                | TokenKind::Extern
        )
    }

    /// Consume a direction keyword if one is present.
    fn eat_direction(&mut self) -> Option<Direction> {
        let dir = match self.kind() {
            TokenKind::In => Direction::In,
            TokenKind::Out => Direction::Out,
            TokenKind::Inout => Direction::Inout,
            _ => return None,
        };
        self.bump();
        Some(dir)
    }

    // --- angle-bracket lookahead --------------------------------------------

    /// True if the `<...>` starting at `i` contains a top-level `:` (a parameter
    /// list `<W: integer>` rather than a generic-argument list `<8>`).
    fn angle_is_param_list(&self, mut i: usize) -> bool {
        let mut depth = 0u32;
        loop {
            match self.kind_at(i) {
                TokenKind::Lt => depth += 1,
                TokenKind::Shl => depth += 2,
                TokenKind::Gt => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::Shr => {
                    depth = depth.saturating_sub(2);
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::Colon if depth == 1 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
    }

    /// True if the `<...>` starting at `i` is immediately followed by `{`,
    /// marking an instance construction `Counter<...> { ... }`.
    fn angle_then_brace(&self, i: usize) -> bool {
        match self.matched_angle_end(i) {
            Some(end) => self.kind_at(end) == &TokenKind::LBrace,
            None => false,
        }
    }

    /// True if the `<...>` starting at `i` is immediately followed by `(`,
    /// marking an explicitly typed call such as `read<string>(path)`.
    fn angle_then_lparen(&self, i: usize) -> bool {
        match self.matched_angle_end(i) {
            Some(end) => self.kind_at(end) == &TokenKind::LParen,
            None => false,
        }
    }

    /// The index of the `>` closing the angle list starting at `i`, accounting
    /// for nesting and for a `>>` that closes two levels at once. `None` when
    /// nothing closes it, which is how a `<` is told from a comparison. An
    /// angle list never spans a `;` or a brace, so the search stops there:
    /// otherwise `return a < b;` paired its `<` with a `>` lines later. A
    /// `;` inside brackets is an array type's (`read<[Char; 4]>`).
    /// Inside parentheses only what opens there closes there, so
    /// `unsigned<(N << 1)>` and `unsigned<(N >> 1)>` end at their last `>`.
    fn matched_angle_end(&self, mut i: usize) -> Option<usize> {
        let mut depth = 0u32;
        let mut brackets = 0u32;
        // The depth at each `(` still open.
        let mut parens: Vec<u32> = Vec::new();
        loop {
            let closes = match self.kind_at(i) {
                TokenKind::Gt => 1,
                TokenKind::Shr => 2,
                _ => 0,
            };
            match self.kind_at(i) {
                TokenKind::LBracket => brackets += 1,
                TokenKind::RBracket => brackets = brackets.saturating_sub(1),
                TokenKind::Semi if brackets > 0 => {}
                TokenKind::LParen => parens.push(depth),
                // The parenthesis around the `<` itself: a comparison.
                TokenKind::RParen => depth = parens.pop()?,
                TokenKind::Lt => depth += 1,
                TokenKind::Gt | TokenKind::Shr => {
                    let outer = parens.last().copied().unwrap_or(0);
                    depth = depth.saturating_sub(closes).max(outer);
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                TokenKind::Eof | TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => {
                    return None
                }
                _ => {}
            }
            i += 1;
        }
    }

    // --- cursor primitives --------------------------------------------------

    /// The token at the cursor, clamped to the final `Eof`.
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    /// The kind of the token at the cursor.
    fn kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    /// The kind of token `i`, clamped to the final `Eof`.
    /// `Box1<16>` before `::attr`: the type's default value, `Box1<16>()`.
    /// Out of line, so the recursive postfix parser's frame stays small.
    #[inline(never)]
    fn applied_type_value(&mut self, callee: Expr, start: Span) -> Expr {
        let bounds = matches!(&callee, Expr::Path(path) if spelled_vector(path));
        let type_args = self.parse_applied_args(bounds);
        Expr::Call {
            callee: Box::new(callee),
            type_args,
            qualifier: None,
            args: Vec::new(),
            bang: false,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    fn kind_at(&self, i: usize) -> &TokenKind {
        &self.tokens[i.min(self.tokens.len() - 1)].kind
    }

    /// The span of token `i`, clamped to the final `Eof`.
    fn span_at(&self, i: usize) -> Span {
        self.tokens[i.min(self.tokens.len() - 1)].span
    }

    /// Whether the cursor is on a token of kind `k`.
    fn at(&self, k: TokenKind) -> bool {
        self.peek().kind == k
    }

    /// The span of the token at the cursor.
    fn span(&self) -> Span {
        self.peek().span
    }

    /// The span of the previous token, used to point a diagnostic at what came
    /// before rather than at the unexpected token.
    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            self.tokens[0].span
        } else {
            self.tokens[(self.pos - 1).min(self.tokens.len() - 1)].span
        }
    }

    /// The source text of the token at the cursor.
    fn cur_text(&self) -> &str {
        match &self.texts {
            Some(texts) => &texts[self.pos.min(texts.len() - 1)],
            None => self.text_of(self.peek().span),
        }
    }

    /// `[a, b, c]`, an array `[value; count]` of one value, or the array type
    /// `[T; N]` of a conversion. Out of line: the primary expression frame
    /// stays small for deep macro recursion.
    #[inline(never)]
    fn array_literal(&mut self, start: Span) -> Expr {
        self.bump();
        let mut elems = Vec::new();
        if self.at(TokenKind::Semi) {
            self.error_here("expected the value to repeat before `;`: `[value; count]`");
            elems.push(Expr::Int {
                text: String::new(),
                span: self.span(),
            });
            return self.repeated(elems.swap_remove(0), start);
        }
        while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
            elems.push(self.parse_expr(false));
            if self.at(TokenKind::Semi) && elems.len() == 1 {
                return self.repeated(elems.swap_remove(0), start);
            }
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBracket, "to close an array literal");
        Expr::Array {
            elems,
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// The rest of `[element; count]`, from its `;`. What follows the bracket
    /// says which it is: a conversion (`[Bit; 4](din)`) and an attribute read
    /// (`[Logic; 8]::length`) name the array type, as the indexed form `T[N]`
    /// once was, and anything else is a value, repeated.
    fn repeated(&mut self, element: Expr, start: Span) -> Expr {
        let semi = self.span();
        self.bump();
        let count = if self.at(TokenKind::RBracket) {
            self.error_here("expected how many times after `;`: `[value; count]`");
            Expr::Int {
                text: String::new(),
                span: semi,
            }
        } else {
            self.parse_expr(false)
        };
        if self.at(TokenKind::Semi) {
            self.error_here(
                "an array repeats one value; for rows of them repeat the row: \
                 `[[value; columns]; rows]`",
            );
            while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
                self.bump();
            }
        }
        self.expect(TokenKind::RBracket, "to close an array");
        let span = self.cover_span(start, self.prev_span());
        if !matches!(self.kind(), TokenKind::LParen | TokenKind::ColonColon) {
            return Expr::Repeat {
                value: Box::new(element),
                count: Box::new(count),
                span,
            };
        }
        if matches!(&element, Expr::Path(path) if self.is_family(path) || spelled_vector(path)) {
            self.error_at(
                span,
                "an array of vectors needs their width: `[unsigned<8>; N]`",
            );
        }
        // `[[T; 2]; 3]`: what is in it is a type as well.
        fn as_type(element: Expr) -> Expr {
            match element {
                Expr::Repeat { value, count, span } => Expr::Index {
                    base: Box::new(as_type(*value)),
                    index: count,
                    span,
                },
                element => element,
            }
        }
        Expr::Index {
            base: Box::new(as_type(element)),
            index: Box::new(count),
            span,
        }
    }

    /// Read the vector the old `unsigned[8]` spelling meant. Keep its fix
    /// separate until we know whether subsequent array suffixes belong to it.
    #[inline(never)]
    fn retired_vector_brackets(&mut self, family: Type, start: Span) -> (Type, Option<String>) {
        self.bump();
        let index = self.parse_expr(false);
        self.expect(TokenKind::RBracket, "to close a vector's bounds");
        let span = self.cover_span(start, self.prev_span());
        let fixed = self
            .editable_type_text(span)
            .and_then(|_| self.source_text(crate::syntax::ast::expr_span(&index)))
            .map(|bounds| format!("{}<{bounds}>", crate::syntax::pretty::type_str(&family)));
        (
            Type::Indexed {
                base: Box::new(family),
                index: Some(Box::new(index)),
                vector: true,
                span,
            },
            fixed,
        )
    }

    /// Whole-type replacement must not discard comments between tokens.
    fn editable_type_text(&self, span: Span) -> Option<&str> {
        self.source_text(span)
            .filter(|text| !text.contains("/*") && !text.contains("//"))
    }

    /// The file text `span` covers, outside a macro body.
    fn source_text(&self, span: Span) -> Option<&str> {
        if self.texts.is_some() {
            return None;
        }
        self.src.get(span.start as usize..span.end as usize)
    }

    /// The source text `span` covers.
    fn text_of(&self, span: Span) -> &str {
        if let Some(texts) = &self.texts {
            // Macro tokens can share a span (an inserted qualifier, a
            // substituted argument used twice), so find the token by
            // position: callers ask about the token they just consumed or
            // one shortly before it.
            let last = self.last.min(self.tokens.len() - 1);
            let found = (0..=last)
                .rev()
                .chain(last + 1..self.tokens.len())
                .find(|&i| self.tokens[i].span == span);
            return found.map_or("", |i| &texts[i]);
        }
        if let Some(text) = self.renamed.get(&span) {
            return text;
        }
        &self.src[span.start as usize..span.end as usize]
    }

    /// Consume and return the token at the cursor.
    fn bump(&mut self) -> Token {
        self.last = self.pos;
        let t = self.peek().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        t
    }

    /// Whether the current token can close a generic `<...>` — a `>`, or a `>>`
    /// (`Shr`) that closes one level of a nested generic (`Box<Box<T>>`).
    fn at_generic_end(&self) -> bool {
        self.at(TokenKind::Gt) || self.at(TokenKind::Shr)
    }

    /// Close one generic `<...>`. A `>` is consumed normally; a `>>` is split in
    /// place — one `>` closes this level, the other stays for the enclosing
    /// generic — so `Box<Box<T>>` parses without a space between the angles.
    /// `e?`, marked as a call of `?` (see `parse_postfix`). Out of line, as
    /// [`Self::warn_bracketed_vector`] is.
    #[inline(never)]
    fn question_mark(&mut self, e: Expr, start: Span) -> Expr {
        let question = self.span();
        self.bump();
        Expr::Call {
            callee: Box::new(Expr::Path(Path {
                segments: vec![Ident {
                    text: "?".to_string(),
                    span: question,
                }],
                span: question,
            })),
            type_args: Vec::new(),
            qualifier: None,
            args: vec![e],
            bang: false,
            span: self.cover_span(start, question),
        }
    }

    /// Report that `unsigned[8]` in an expression is written `unsigned<8>`.
    /// Out of line: the postfix loop's frame stays small, as deep macro
    /// recursion runs through it.
    #[inline(never)]
    fn warn_bracketed_vector(&mut self, e: &Expr) {
        let Expr::Path(path) = e else {
            return;
        };
        if !spelled_vector(path) {
            return;
        }
        let family = path
            .segments
            .last()
            .map(|s| s.text.clone())
            .unwrap_or_default();
        self.sink.emit(
            Diagnostic::error(format!(
                "`{family}[..]` is written `{family}<..>`: a vector's bounds go in angle brackets"
            ))
            .with_code(crate::diag::codes::RETIRED_ARRAY_SUFFIX)
            .at(self.span())
            .help(format!(
                "write `{family}<8>(x)` for a width or `{family}<7..0>(x)` for a range"
            )),
        );
    }

    /// `unsigned<8>` in an expression, as the indexed form later stages
    /// read. Out of line, as [`Self::warn_bracketed_vector`] is.
    #[inline(never)]
    fn vector_bound_expr(&mut self, e: Expr, start: Span) -> Expr {
        let index = self.parse_vector_bound();
        Expr::Index {
            base: Box::new(e),
            index: Box::new(index),
            span: self.cover_span(start, self.prev_span()),
        }
    }

    /// A vector family's bounds, `<8>` or `<7..0>`, as the index
    /// expression later stages read: arithmetic binds inside, `>` closes.
    fn parse_vector_bound(&mut self) -> Expr {
        self.bump(); // `<`
        let bound = self.parse_bound_value();
        self.close_generic("to close a vector's bounds");
        bound
    }

    /// A width or range. Above shifts: `unsigned<8>>` closes two lists, and
    /// a bound never shifts (write `(W >> 1)` for one that does).
    fn parse_bound_value(&mut self) -> Expr {
        let start = self.span();
        let lo = self.parse_bin(80, true);
        if !self.eat(TokenKind::DotDot) {
            return lo;
        }
        let hi = self.parse_bin(80, true);
        Expr::Range {
            lo: Box::new(lo),
            hi: Box::new(hi),
            span: self.cover_span(start, self.prev_span()),
        }
    }

    fn close_generic(&mut self, ctx: &str) -> bool {
        if self.at(TokenKind::Gt) {
            self.bump();
            true
        } else if self.at(TokenKind::Shr) {
            // Rewrite `>>` to a single `>` covering its second character and
            // leave it at the current position for the outer close.
            let sp = self.peek().span;
            self.tokens[self.pos] = Token {
                kind: TokenKind::Gt,
                span: Span {
                    start: sp.start + 1,
                    end: sp.end,
                    ..sp
                },
            };
            true
        } else {
            self.expect(TokenKind::Gt, ctx)
        }
    }

    /// Consume the token if it is of kind `k`, reporting nothing either way.
    fn eat(&mut self, k: TokenKind) -> bool {
        if self.at(k) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// `struct B : A` / `enum B : A` — the pre-paren newtype spelling, and the
    /// shape an inheriting language would reach for. Report it precisely and
    /// keep parsing the base so the rest of the declaration still yields a
    /// usable AST (a body after it is extension, which typeck then names).
    fn deprecated_colon_base(&mut self, kw: &str, name: &str) -> Option<Type> {
        if !self.at(TokenKind::Colon) {
            return None;
        }
        let span = self.span();
        self.bump(); // `:`
        let base = self.parse_type();
        let base_txt = crate::syntax::pretty::type_str(&base);
        self.sink.emit(
            Diagnostic::error(format!("`{kw} {name} : {base_txt}` is not a declaration"))
                .at(span)
                .help(format!(
                    "a newtype is written with parentheses: `{kw} {name}({base_txt});`. \
                     To build a bigger type, hold this one as a field instead — \
                     derivation never adds members"
                )),
        );
        Some(base)
    }

    /// Consume a token of kind `k`, or report that `ctx` expected one. Returns
    /// whether it was found, so callers can continue either way.
    fn expect(&mut self, k: TokenKind, ctx: &str) -> bool {
        if self.at(k.clone()) {
            self.bump();
            true
        } else {
            let span = self.span();
            self.error_at(span, format!("expected {} {}", k.describe(), ctx));
            false
        }
    }

    /// Take one level of nesting. Returns true when the limit is reached, in
    /// which case the caller must not descend further.
    fn enter_nesting(&mut self) -> bool {
        if self.depth >= MAX_NESTING {
            if !self.depth_reported {
                self.depth_reported = true;
                self.error_here(format!(
                    "expression or block nests more than {MAX_NESTING} levels deep"
                ));
            }
            return true;
        }
        self.depth += 1;
        false
    }

    /// Skip what a nesting-limit placeholder stands for: a whole balanced
    /// group (`group`, a block), or the rest of the current level up to its
    /// unmatched closer or a top-level `;` or `,` (an expression). Without
    /// this every enclosing level reported its own missing closer, each
    /// quoting the whole line: 20000 parentheses printed gigabytes.
    fn skip_over_deep(&mut self, group: bool) {
        let mut depth = 0usize;
        loop {
            match self.kind() {
                TokenKind::Eof => return,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                    if group && depth == 0 {
                        self.bump();
                        return;
                    }
                }
                TokenKind::Semi | TokenKind::Comma if depth == 0 => return,
                _ => {}
            }
            self.bump();
        }
    }

    /// Report an error at the cursor.
    fn error_here(&mut self, msg: impl Into<String>) {
        let span = self.span();
        self.error_at(span, msg);
    }

    /// Report an error at `span`.
    fn error_at(&mut self, span: Span, msg: impl Into<String>) {
        self.sink.emit(Diagnostic::error(msg).at(span));
    }
}

/// A real literal with an exponent in plain decimal digits: `1.5e3` is
/// `1500.0` and `2.5e-1` is `0.25`. Exactly the same number, in the one
/// spelling every later stage reads: a real has a `.`, a unit scales its
/// whole part and its fraction (`1.5e3ns`). `None` without an exponent.
fn plain_decimal(text: &str) -> Option<String> {
    let (mantissa, exponent) = text.split_once(['e', 'E'])?;
    let exponent: i64 = exponent.replace('_', "").parse().ok()?;
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let (whole, fraction) = (whole.replace('_', ""), fraction.replace('_', ""));
    let digits = format!("{whole}{fraction}");
    // Where the point stands among `digits`, counted from their left.
    let point = whole.len() as i64 + exponent;
    let (whole, fraction) = match usize::try_from(point) {
        Err(_) => (
            String::new(),
            "0".repeat(point.unsigned_abs() as usize) + &digits,
        ),
        Ok(point) if point >= digits.len() => (
            digits.clone() + &"0".repeat(point - digits.len()),
            String::new(),
        ),
        Ok(point) => (digits[..point].to_string(), digits[point..].to_string()),
    };
    let whole = whole.trim_start_matches('0');
    Some(format!(
        "{}.{}",
        if whole.is_empty() { "0" } else { whole },
        if fraction.is_empty() { "0" } else { &fraction }
    ))
}

/// A bit-string prefix is a single letter glued to a string (`x"AB"`). The
/// parser recognizes the shape; std's `impl Prefix for T` owns which letters
/// are valid (checked in typeck), so a stray `q"…"` parses then errors clearly.
fn is_prefix_letter(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic()) && chars.next().is_none()
}

/// Process the standard escapes in a string literal body: `\\n`, `\\t`,
/// `\\r`, `\\0`, `\\"`, `\\\\`. An unknown escape keeps the backslash
/// verbatim (best-effort; the lexer already validated termination).
/// A `'c'` literal's character, its escape (`'\''`, `'\n'`) read (#645).
fn char_literal_value(text: &str) -> char {
    let inner = text
        .strip_prefix('\'')
        .and_then(|text| text.strip_suffix('\''))
        .unwrap_or(text);
    unescape(inner).chars().next().unwrap_or('?')
}

fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A directive of a function: `#[inline]`, `#[inline(..)]` or
/// `#[track_caller]`.
fn is_fn_directive(attr: &Attr) -> bool {
    attr.directive && matches!(path_text(&attr.name), "inline" | "track_caller")
}

/// What the directives of a function say.
struct FnDirectives {
    inline: Inline,
    track_caller: bool,
}

impl FnDirectives {
    fn apply(&self, function: &mut FnDecl) {
        function.inline = self.inline;
        function.track_caller = self.track_caller;
    }
}

/// A one-segment path's text; empty for a longer path.
fn path_text(path: &Path) -> &str {
    match path.segments.as_slice() {
        [only] => &only.text,
        _ => "",
    }
}

/// Apply a view to a type. On an array the view applies to each element, as a
/// port's direction does: `[Bus; 4] Source` is four `Bus Source` elements, so
/// indexing one yields the applied view.
fn apply_view(ty: Type, view: Path, span: Span) -> Type {
    match ty {
        Type::Indexed {
            base,
            index,
            vector,
            span,
        } => Type::Indexed {
            base: Box::new(apply_view(*base, view, span)),
            index,
            vector,
            span,
        },
        target => Type::View {
            view,
            target: Box::new(target),
            span,
        },
    }
}

/// A path spelled `unsigned` or `signed`: grammar and wording only. Its width
/// may be a bare sum (`unsigned<N + 6>`), and a retired `unsigned[8]` names
/// the new form. What the name is, a vector family or a type of the program's
/// own, the declaration it resolves to says.
fn spelled_vector(path: &Path) -> bool {
    path.segments
        .last()
        .is_some_and(|last| last.text == "unsigned" || last.text == "signed")
}

#[cfg(test)]
mod tests {

    /// A recursive-descent parser has no natural depth bound: 2000 nested
    /// parentheses — or the same run left *unclosed* — overflowed the stack
    /// and aborted the process with no diagnostic. The LSP shares this parser,
    /// so that took the editor's language server down with it.
    #[test]
    fn deep_nesting_is_reported_rather_than_overflowing_the_stack() {
        let nest = |n: usize, closed: bool| {
            format!(
                "module m;\nentity E {{ a: Bit in, y: Bit out }}\nimpl E {{ y = {}a{}; }}\n",
                "(".repeat(n),
                if closed { ")".repeat(n) } else { String::new() }
            )
        };
        // Real programs nest single digits deep; this much still parses.
        let mut sink = DiagnosticSink::new();
        crate::syntax::parse_module(FileId(0), &nest(100, true), &mut sink);
        assert_eq!(sink.error_count(), 0, "100 levels must still parse");

        // Past the limit it is a diagnostic, and only one of them.
        for closed in [true, false] {
            let mut sink = DiagnosticSink::new();
            crate::syntax::parse_module(FileId(0), &nest(2000, closed), &mut sink);
            let deep = sink
                .diagnostics()
                .iter()
                .filter(|d| d.message.contains("nests more than"))
                .count();
            assert_eq!(deep, 1, "one depth diagnostic, closed={closed}");
            // The levels below the limit still close (or report their own
            // missing closer once): no cascade quoting the line per level.
            // Unclosed: one missing `)` per level up to the limit, plus the
            // statement and impl closers.
            let bound = if closed { 1 } else { MAX_NESTING as usize + 4 };
            assert!(
                sink.error_count() <= bound,
                "{} errors, closed={closed}",
                sink.error_count()
            );
        }
    }
    use super::*;
    use crate::diag::FileId;

    /// Parse `src`, returning the module and its error count.
    fn parse(src: &str) -> (Module, usize) {
        let mut sink = DiagnosticSink::new();
        let m = crate::syntax::parse_module(FileId(0), src, &mut sink);
        (m, sink.error_count())
    }

    /// Parse `src`, asserting it produced no errors.
    fn parse_ok(src: &str) -> Module {
        let (m, errors) = parse(src);
        assert_eq!(errors, 0, "unexpected parse errors in:\n{src}");
        m
    }

    /// Parse `src` and return the diagnostics it produced.
    fn diagnostics(src: &str) -> Vec<Diagnostic> {
        let mut sink = DiagnosticSink::new();
        crate::syntax::parse_module(FileId(0), src, &mut sink);
        sink.diagnostics().to_vec()
    }

    /// The pre-migration port form. `in` is not a port name, so without a
    /// dedicated diagnostic it failed four times across one line and never
    /// mentioned that the direction had moved. One error, naming the fix.
    #[test]
    fn leading_direction_on_a_port_reports_the_move_once() {
        let diags = diagnostics("module m;\nentity E {\n  in clk: Bit;\n  out q: Bit;\n}\n");
        assert_eq!(diags.len(), 2, "one per port, got {diags:#?}");
        assert!(diags[0].message.contains("direction goes after its type"));
        assert!(diags[0]
            .help
            .as_ref()
            .is_some_and(|h| h.contains("clk: Bit in")));
    }

    /// The old form still yields a usable entity, per the best-effort rule:
    /// later stages report on it rather than seeing an empty port list.
    #[test]
    fn leading_direction_still_produces_the_ports() {
        let (m, _) = parse("module m;\nentity E {\n  in clk: Bit;\n  out q: Bit;\n}\n");
        let Some(Item::Entity(e)) = m.items.first() else {
            panic!("expected an entity")
        };
        let got: Vec<_> = e
            .ports
            .iter()
            .map(|p| (p.name.text.as_str(), p.dir))
            .collect();
        assert_eq!(
            got,
            [("clk", Some(Direction::In)), ("q", Some(Direction::Out))]
        );
    }

    #[test]
    /// A direction written before a view field name is reported once, with the
    /// move suggested, rather than cascading.
    fn leading_direction_on_a_view_field_reports_the_move_once() {
        let diags = diagnostics("module m;\nview V for S {\n  out a;\n  in b;\n}\n");
        assert_eq!(diags.len(), 2, "one per field, got {diags:#?}");
        assert!(diags[0].message.contains("direction goes after its name"));
        assert!(diags[0].help.as_ref().is_some_and(|h| h.contains("a out")));
    }

    /// `#[inline]` and its two modes attach to free functions and impl
    /// methods, and the printer writes them back.
    #[test]
    fn inline_directives_attach_to_functions() {
        let src = "module m;\n\n#[inline(never)]\nfn big() -> integer {\n    return 1;\n}\n\nimpl Add<T, T> for T {\n    #[inline(always)]\n    fn add(rhs: T) -> T {\n        return self;\n    }\n    #[inline]\n    pub fn hint() -> T {\n        return self;\n    }\n}\n";
        let m = parse_ok(src);
        let Item::Fn(big) = &m.items[0] else {
            panic!("expected fn")
        };
        assert_eq!(big.inline, Inline::Never);
        let Item::Impl(i) = &m.items[1] else {
            panic!("expected impl")
        };
        let modes: Vec<_> = i
            .items
            .iter()
            .filter_map(|item| match item {
                ImplItem::Fn(function) => Some(function.inline),
                _ => None,
            })
            .collect();
        assert_eq!(modes, [Inline::Always, Inline::Hint]);
        assert_eq!(crate::syntax::pretty::print_module(&m), src);
    }

    /// Tuple types, values, patterns and positions print back as written;
    /// `(T)` and `(e)` stay grouping.
    #[test]
    fn tuples_round_trip() {
        let src = "module m;\n\nfn f(p: (Bit, (unsigned<4>, Bit)), g: (Bit)) -> [(Bit, Bit); 2] {\n    match (p.0, p.1.1) {\n        ('1', _) | (_, '0') => {\n            return [(p.0, (g)), (p.1.1, '0')];\n        }\n        _ => {\n            return [('0', '0'), ('1', '1')];\n        }\n    }\n}\n";
        let m = parse_ok(src);
        let Item::Fn(f) = &m.items[0] else {
            panic!("expected fn")
        };
        assert!(matches!(&f.params[0].ty, Some(Type::Tuple { elems, .. }) if elems.len() == 2));
        assert!(matches!(&f.params[1].ty, Some(Type::Path(_))));
        let printed = crate::syntax::pretty::print_module(&m);
        assert_eq!(
            printed,
            src.replace("(g)", "g").replace("g: (Bit)", "g: Bit")
        );
    }

    /// `t.0.1` lexes its positions as one real; they read as two positions.
    #[test]
    fn nested_tuple_positions_split() {
        let m = parse_ok("module m;\nfn f(t: ((Bit, Bit), Bit)) -> Bit { return t.0.1; }\n");
        let Item::Fn(f) = &m.items[0] else {
            panic!("expected fn")
        };
        let Some(Stmt::Return {
            value: Some(Expr::Field { base, field, .. }),
            ..
        }) = f.body.as_ref().and_then(|body| body.stmts.first())
        else {
            panic!("expected a field return")
        };
        assert_eq!(field.text, "1");
        assert!(matches!(base.as_ref(), Expr::Field { field, .. } if field.text == "0"));
    }

    /// A tuple `let` is its declarations and then the tuple assignment; a
    /// whole-tuple type gives each name its position's type.
    #[test]
    fn tuple_let_declares_then_assigns() {
        let m = parse_ok(
            "module m;\nfn f() {\n    let (q: Bit, (r, _)): (Bit, (Logic, Bit)) = g();\n}\n",
        );
        let Item::Fn(f) = &m.items[0] else {
            panic!("expected fn")
        };
        assert_eq!(f.body.as_ref().map(|body| body.stmts.len()), Some(3));
        let printed = crate::syntax::pretty::print_module(&m);
        assert!(
            printed.contains("    let q: Bit;\n    let r: Logic;\n    (q, (r, _)) = g();\n"),
            "{printed}"
        );
    }

    /// A tuple `let` typed through an alias prints back as written: its
    /// names' types are position markers no source can spell.
    #[test]
    fn tuple_let_through_an_alias_round_trips() {
        let src =
            "module m;\n\nfn f() {\n    let (u, (v: Bit, _)): Pair<A, B> = g();\n    h(u);\n}\n";
        let m = parse_ok(src);
        assert_eq!(crate::syntax::pretty::print_module(&m), src);
    }

    /// Anything but a function, or any mode but `always`/`never`, is an error.
    #[test]
    fn inline_directive_misuse_is_reported() {
        let diags = diagnostics("module m;\n#[inline]\nstruct S { a: Bit }\n");
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("applies to functions")),
            "{diags:#?}"
        );
        let diags =
            diagnostics("module m;\n#[inline(sometimes)]\nfn f() -> integer { return 1; }\n");
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("`always` or `never`")),
            "{diags:#?}"
        );
    }

    /// A `;` between members is the old separator, and "expected `,`" alone
    /// left the reader to infer that the whole form had changed.
    #[test]
    fn semicolon_between_members_names_the_comma() {
        let diags = diagnostics("module m;\nentity E {\n  clk: Bit in;\n  q: Bit out\n}\n");
        assert_eq!(diags.len(), 1, "got {diags:#?}");
        assert!(diags[0].message.contains("`,`, not `;`"));
    }

    /// A run of unrecognized bytes is one mistake wherever it lands. It used
    /// to cost three to eight diagnostics depending on the list — each rule
    /// reporting the name or separator it could not find *after* the lexer had
    /// already named the cause. `Unknown` is trivia now, so this holds for
    /// every list in the grammar rather than the ones that were reported.
    #[test]
    fn a_stray_token_run_reports_once_in_any_list() {
        let cases = [
            ("entity ports", "entity E { a: Bit in, @@@ y: Bit out }"),
            ("struct body", "struct S { a: Bit, @@@ b: Bit }"),
            ("enum body", "enum E { A, @@@ B }"),
            (
                "view body",
                "struct S { a: Bit, b: Bit }\nview V for S { a out, @@@ b in }",
            ),
            (
                "param list",
                "entity E<W: integer, @@@ X: integer> { y: Bit out }",
            ),
            ("import list", "use std::bits::{unsigned, @@@ signed};"),
            (
                "impl statements",
                "entity E { a: Bit in, y: Bit out }\nimpl E { y = a; @@@ }",
            ),
            (
                "call arguments",
                "entity E { y: Bit out }\nimpl E { y = f(1, @@@ 2); }",
            ),
            (
                "array literal",
                "entity E { y: Bit out }\nimpl E { let a: [Bit; 2] = ['0', @@@ '1']; y = a[0]; }",
            ),
            (
                "match arms",
                "entity E { s: unsigned<2> in, y: Bit out }\n\
                 impl E { y = match s { 0 => '0', @@@ _ => '1' }; }",
            ),
        ];
        for (what, body) in cases {
            let diags = diagnostics(&format!("module m;\n{body}\n"));
            assert_eq!(diags.len(), 1, "in {what}: {diags:#?}");
            assert!(
                diags[0].message.contains("unexpected characters `@@@`"),
                "in {what}: {:?}",
                diags[0].message
            );
        }
    }

    /// Multi-byte input coalesces by character, not by byte, and the message
    /// quotes what was written. The old message formatted one byte as a
    /// `char`, which mangled anything non-ASCII.
    #[test]
    fn a_stray_token_run_is_quoted_by_character() {
        let diags = diagnostics("module m;\nimpl E { y = a; ¡¿ }\n");
        assert_eq!(diags.len(), 1, "got {diags:#?}");
        assert!(diags[0].message.contains("`¡¿`"), "{:?}", diags[0].message);
    }

    /// Dropping the token must not drop its neighbours: the ports on either
    /// side of the stray run still parse.
    #[test]
    fn a_stray_token_keeps_the_ports_around_it() {
        let (m, _) = parse("module m;\nentity E { a: Bit in, @@@ y: Bit out }\n");
        let Some(Item::Entity(e)) = m.items.first() else {
            panic!("expected an entity")
        };
        let names: Vec<&str> = e.ports.iter().map(|p| p.name.text.as_str()).collect();
        assert_eq!(names, ["a", "y"]);
    }

    /// The parser learns its operators from `impl BinaryOperator<..>`, so an
    /// undeclared one looked exactly like the end of an expression: `a % b`
    /// reported "expected `;` after a `let`" and left the reader hunting a
    /// punctuation error. Eleven diagnostics for one unknown symbol.
    #[test]
    fn an_undeclared_operator_is_named() {
        let diags = diagnostics("module m;\nimpl E { let a: integer = 1 ^ 2; }\n");
        assert_eq!(diags.len(), 1, "got {diags:#?}");
        assert!(diags[0].message.contains("no operator `^` is declared"));
        assert!(diags[0]
            .help
            .as_ref()
            .is_some_and(|h| h.contains("impl BinaryOperator<\"^\", ")));
    }

    /// A stray statement in an entity body used to be retried as a fresh port
    /// once per leftover token, repeating the same three diagnostics until the
    /// body ran out (14 errors for one mistake). Recovery skips to the `;`.
    #[test]
    fn malformed_port_reports_once() {
        let (_, errors) = parse("module m;\nentity E { a: Bit in, y = 1; }\n");
        assert!(errors <= 3, "one bad port should not cascade, got {errors}");
    }

    /// Recovery must not overshoot: a port that errored but still reached its
    /// `;` is a clean boundary, so the ports after it still parse.
    #[test]
    fn recovery_keeps_the_ports_after_a_bad_one() {
        let (m, _) = parse("module m;\nentity E { a Bit in, b: Bit in, c: Bit out, }\n");
        let Some(Item::Entity(e)) = m.items.first() else {
            panic!("expected an entity")
        };
        let names: Vec<&str> = e.ports.iter().map(|p| p.name.text.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
    }

    #[test]
    /// A module header and its imports parse into the expected shapes.
    fn module_header_and_imports() {
        let m = parse_ok(
            "module std::logic;\nuse std::logic::{Bit, Logic};\ntype Word = unsigned<32>;\n",
        );
        assert_eq!(m.path.segments.len(), 2);
        assert_eq!(m.path.segments[1].text, "logic");
        assert_eq!(m.items.len(), 2);
        assert!(matches!(&m.items[0], Item::Using(_)));
    }

    #[test]
    /// An entity's parameters and ports parse with their directions.
    fn entity_with_params_and_ports() {
        let m = parse_ok(
            "module m;\nentity Counter<W: integer> {\n  clk: Bit in,\n  rst: Logic in,\n  en: Bit in,\n  count: unsigned<W> out,\n}\n",
        );
        let Item::Entity(e) = &m.items[0] else {
            panic!("expected entity")
        };
        assert_eq!(e.name.text, "Counter");
        assert_eq!(e.params.params.len(), 1);
        assert_eq!(e.ports.len(), 4);
        assert_eq!(e.ports[0].dir, Some(Direction::In));
        assert_eq!(e.ports[3].dir, Some(Direction::Out));
    }

    #[test]
    /// Constants, structs and enums parse together.
    fn struct_enum_const() {
        let m = parse_ok(
            "module m;\nconst DEFAULT_WIDTH: usize = 8;\nstruct Packet<T> { valid: Bit, data: T }\nenum State {  Idle = 0, Start = 1, Shift = 2, Done = 3 }\n",
        );
        assert_eq!(m.items.len(), 3);
        let Item::Enum(e) = &m.items[2] else {
            panic!("expected enum")
        };
        assert_eq!(e.variants.len(), 4);
        // A variant-carrying enum has no base: `repr` is only ever the newtype
        // base now, and that form takes no body.
        assert!(e.repr.is_none());
    }

    /// `struct B(A);` is the newtype form; a body is not part of it, so
    /// extension cannot be written at all.
    #[test]
    fn newtype_is_parenthesised() {
        let m =
            parse_ok("module m;\nstruct A { x: Bit }\nstruct B(A);\nenum E { P }\nenum F(E);\n");
        let Item::Struct(s) = &m.items[1] else {
            panic!("expected struct")
        };
        assert!(
            s.base.is_some() && s.fields.is_empty(),
            "a newtype has a base and no fields"
        );
        let Item::Enum(e) = &m.items[3] else {
            panic!("expected enum")
        };
        assert!(
            e.repr.is_some() && e.variants.is_empty(),
            "same for the enum form"
        );
    }

    /// `struct B : A` was the newtype spelling before parens, and is the shape
    /// an inheriting language would reach for. Report it with the migration in
    /// the message rather than a bare "expected `{`" further along.
    #[test]
    fn colon_base_is_reported_with_the_new_spelling() {
        for src in [
            "module m;\nstruct A { x: Bit }\nstruct B : A;\n",
            "module m;\nstruct A { x: Bit }\nstruct B : A { y: Bit }\n",
            "module m;\nenum A { X }\nenum B : A;\n",
            "module m;\nenum A { X }\nenum B : A { Z }\n",
        ] {
            let mut sink = DiagnosticSink::new();
            crate::syntax::parse_module(FileId(0), src, &mut sink);
            let msgs: Vec<_> = sink
                .diagnostics()
                .iter()
                .map(|d| d.message.clone())
                .collect();
            assert!(
                msgs.iter().any(|m| m.contains("is not a declaration")),
                "want the migration message for:\n{src}\ngot {msgs:?}"
            );
            let helps: Vec<_> = sink
                .diagnostics()
                .iter()
                .filter_map(|d| d.help.clone())
                .collect();
            assert!(
                helps.iter().any(|h| h.contains("parentheses")),
                "the help should name the new spelling, got {helps:?}"
            );
        }
    }

    #[test]
    /// An impl body carries state and an explicit `process` block.
    fn impl_with_state_and_explicit_process() {
        let m = parse_ok(
            "module m;\nimpl<W: integer> Counter<W> {\n  const MAX: unsigned<W> = (1 << W) - 1;\n  let value: unsigned<W> = 0;\n  update: process {\n    if clk.rising() {\n      if rst == '1' {\n        value = 0;\n      } else {\n        value = value + 1;\n      }\n    }\n  }\n  count = value;\n}\n",
        );
        let Item::Impl(i) = &m.items[0] else {
            panic!("expected impl")
        };
        assert_eq!(i.params.params.len(), 1);
        // const, let, process, concurrent assignment.
        assert_eq!(i.items.len(), 4);
        assert!(matches!(i.items[0], ImplItem::Const(_)));
        assert!(matches!(i.items[1], ImplItem::Let(_)));
        let ImplItem::Process(process) = &i.items[2] else {
            panic!("expected process")
        };
        assert_eq!(
            process.label.as_ref().map(|label| label.text.as_str()),
            Some("update")
        );
        assert!(matches!(process.body.stmts[0], Stmt::If(_)));
        assert!(matches!(i.items[3], ImplItem::Stmt(Stmt::Assign { .. })));
    }

    /// `process update { ... }` was the old spelling of a labelled process.
    /// One error naming the replacement, and the name still becomes the label
    /// so later stages see the same process.
    #[test]
    fn a_process_name_is_reported_as_a_label() {
        let src = "module m;\nimpl E {\n  process update { q = d; }\n}\n";
        let diags = diagnostics(src);
        assert_eq!(diags.len(), 1, "got {diags:#?}");
        assert!(diags[0].message.contains("goes in front, as a label"));
        assert!(diags[0]
            .help
            .as_ref()
            .is_some_and(|h| h.contains("update: process {")));
        let (m, _) = parse(src);
        let Item::Impl(i) = &m.items[0] else {
            panic!("expected impl")
        };
        let ImplItem::Process(process) = &i.items[0] else {
            panic!("expected process")
        };
        assert_eq!(
            process.label.as_ref().map(|l| l.text.as_str()),
            Some("update")
        );
    }

    /// A structural `for` or `if` takes a label, at the top of an impl or
    /// nested inside another generate; the label covers a whole `if`/`else`.
    #[test]
    fn structural_for_and_if_take_labels() {
        let m = parse_ok(
            "module m;\nimpl E {\n  stages: for k in 0..2 {\n    inner: if k == 0 { let s: S; }\n  }\n  tap: if DEBUG { let t: P; } else if X { let t: Q; } else { let t: R; }\n}\n",
        );
        let Item::Impl(i) = &m.items[0] else {
            panic!("expected impl")
        };
        let ImplItem::Stmt(Stmt::For { label, body, .. }) = &i.items[0] else {
            panic!("expected a labelled for")
        };
        assert_eq!(label.as_ref().map(|l| l.text.as_str()), Some("stages"));
        assert!(
            matches!(&body.stmts[0], Stmt::If(iff) if iff.label.as_ref().is_some_and(|l| l.text == "inner"))
        );
        let ImplItem::Stmt(Stmt::If(iff)) = &i.items[1] else {
            panic!("expected a labelled if")
        };
        assert_eq!(iff.label.as_ref().map(|l| l.text.as_str()), Some("tap"));
        let Some(ElseBranch::If(chained)) = iff.else_.as_deref() else {
            panic!("expected an else-if")
        };
        assert!(chained.label.is_none(), "one label covers the whole chain");
        assert_eq!(
            crate::syntax::pretty::print_module(&m),
            "module m;\n\nimpl E {\n    stages: for k in 0..2 {\n        inner: if k == 0 {\n            let s: S;\n        }\n    }\n    tap: if DEBUG {\n        let t: P;\n    } else if X {\n        let t: Q;\n    } else {\n        let t: R;\n    }\n}\n",
        );
    }

    /// Any assignment takes a label, concurrent or inside a process, compound
    /// and delayed forms included; the printer keeps it.
    #[test]
    fn assignments_take_labels() {
        let src = "module m;\n\nimpl E {\n    sum: y = a + b;\n    count: process {\n        step: n = n + 1;\n        bump: n += 1;\n        late: clk = not clk after 5ns;\n        if rst == '1' {\n            clear: n = 0;\n        }\n    }\n}\n";
        let m = parse_ok(src);
        let Item::Impl(i) = &m.items[0] else {
            panic!("expected impl")
        };
        assert!(
            matches!(&i.items[0], ImplItem::Stmt(Stmt::Assign { label: Some(l), .. }) if l.text == "sum")
        );
        let ImplItem::Process(process) = &i.items[1] else {
            panic!("expected process")
        };
        let labels: Vec<_> = process
            .body
            .stmts
            .iter()
            .filter_map(|s| match s {
                Stmt::Assign { label, .. } => label.as_ref().map(|l| l.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["step", "bump", "late"]);
        let printed = crate::syntax::pretty::print_module(&m);
        for line in [
            "sum: y = a + b;",
            "step: n = n + 1;",
            "clear: n = 0;",
            "late: clk = not clk after 5ns;",
        ] {
            assert!(printed.contains(line), "missing `{line}` in:\n{printed}");
        }
    }

    /// Inside a process or function, `for` and `if` are control flow, not
    /// structure, so they take no label.
    #[test]
    fn sequential_for_and_if_take_no_label() {
        for src in [
            "module m;\nimpl E {\n  process { steps: for k in 0..2 { q = d; } }\n}\n",
            "module m;\nimpl E {\n  p: process { check: if a { q = d; } }\n}\n",
            "module m;\nfn f() -> Bit { pick: if a { return '1'; } return '0'; }\n",
        ] {
            let diags = diagnostics(src);
            assert_eq!(diags.len(), 1, "for:\n{src}\ngot {diags:#?}");
            assert!(diags[0].message.contains("takes no label"));
        }
    }

    /// Labels are optional, and a `let` takes none: it is named already.
    #[test]
    fn labels_are_optional_and_only_on_processes() {
        let m = parse_ok("module m;\nimpl E {\n  process { q = d; }\n  y = a;\n}\n");
        let Item::Impl(i) = &m.items[0] else {
            panic!("expected impl")
        };
        assert!(matches!(&i.items[0], ImplItem::Process(p) if p.label.is_none()));
        let diags = diagnostics("module m;\nimpl E {\n  tap: let t: Bit;\n}\n");
        assert!(
            diags.iter().any(|d| d.message.contains("can be labelled")),
            "got {diags:#?}"
        );
    }

    #[test]
    /// Visibility is retained on functions, fields and methods alike.
    fn visibility_is_retained_on_functions_fields_and_methods() {
        let m = parse_ok(
            "module m;\npub fn exported() {}\nfn hidden() {}\npub struct S { pub open: integer, closed: integer }\nimpl S { pub fn get() -> integer { return self.open; } fn secret() -> integer { return self.closed; } }\n",
        );
        assert!(matches!(&m.items[0], Item::Fn(function) if function.is_pub));
        assert!(matches!(&m.items[1], Item::Fn(function) if !function.is_pub));
        let Item::Struct(struct_) = &m.items[2] else {
            panic!("expected struct")
        };
        assert!(struct_.fields[0].is_pub);
        assert!(!struct_.fields[1].is_pub);
        let Item::Impl(impl_) = &m.items[3] else {
            panic!("expected impl")
        };
        assert!(matches!(&impl_.items[0], ImplItem::Fn(function) if function.is_pub));
        assert!(matches!(&impl_.items[1], ImplItem::Fn(function) if !function.is_pub));
    }

    #[test]
    /// Interface members have no independent visibility, so writing `pub` on one
    /// is reported.
    fn interface_members_reject_redundant_visibility() {
        let mut sink = DiagnosticSink::new();
        crate::syntax::parse_module(
            FileId(0),
            "module m;\nentity E { pub value: integer out }\ntrait T { pub fn value() -> integer; }\n",
            &mut sink,
        );
        let messages: Vec<&str> = sink
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        assert!(messages
            .iter()
            .any(|message| message.contains("ports are already")));
        assert!(messages
            .iter()
            .any(|message| message.contains("inherit the trait")));
    }

    #[test]
    /// The generic binder precedes the trait, as in
    /// `impl<T: Resolve> Resolve for [T]`.
    fn generic_trait_impl_parameters_precede_the_trait() {
        let m = parse_ok(
            "module m;\n\
             impl<T: Resolve> Resolve for [T] {\n\
               fn resolve(rhs: [T]) -> [T] { return self; }\n\
             }\n",
        );
        let Item::Impl(im) = &m.items[0] else {
            panic!("expected impl")
        };
        assert_eq!(im.params.params.len(), 1);
        assert_eq!(im.params.params[0].name.text, "T");
        assert_eq!(
            im.trait_
                .as_ref()
                .and_then(|path| path.segments.last())
                .map(|name| name.text.as_str()),
            Some("Resolve")
        );
        assert!(matches!(im.target, Type::Indexed { index: None, .. }));
    }

    /// `!x` is the reflex from C/Verilog/Rust, but `!` here only marks a macro
    /// call — it used to cascade four "expected an expression" errors through
    /// Diagnostics name syntax the way a user types it. These used to render
    /// the Rust variant ("expected Semi after a port"), which is meaningless
    /// to a reader of siox source.
    #[test]
    fn expected_token_is_named_in_source_spelling() {
        let mut sink = DiagnosticSink::new();
        crate::syntax::parse_module(
            FileId(0),
            "module m;\nentity E { a: Bit in\nb: Bit in,\n}\n",
            &mut sink,
        );
        let msgs: Vec<_> = sink
            .diagnostics()
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert!(
            msgs.iter().any(|m| m.contains("`,`")),
            "want a `,` spelling, got {msgs:?}"
        );
        assert!(
            !msgs.iter().any(|m| m.contains("Semi")),
            "leaked a variant name: {msgs:?}"
        );
    }

    /// the rest of the statement.
    #[test]
    fn unary_bang_suggests_not() {
        let mut sink = DiagnosticSink::new();
        let src = "module m;\nimpl M {\n  clk = !clk after 5ns;\n}\n";
        crate::syntax::parse_module(FileId(0), src, &mut sink);
        let msgs: Vec<_> = sink
            .diagnostics()
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert_eq!(msgs.len(), 1, "one clear error, not a cascade: {msgs:?}");
        assert!(msgs[0].contains("use `not`"), "{msgs:?}");
        // The macro form is untouched.
        let (_, errors) =
            parse("module m;\n#[test] entity T {}\nimpl T { assert!(1 == 1, \"ok\"); }\n");
        assert_eq!(errors, 0, "`assert!` still parses");
    }

    #[test]
    /// A real literal with an exponent is read as its plain decimal digits.
    fn an_exponent_is_written_out() {
        for (written, plain) in [
            ("1.5e3", "1500.0"),
            ("2.5e-1", "0.25"),
            ("1e3", "1000.0"),
            ("1E+0", "1.0"),
            ("12.5e1", "125.0"),
            ("12.5e-4", "0.00125"),
            ("1_0.0_1e1_0", "100100000000.0"),
            ("0.0015e6", "1500.0"),
            ("0.5e0", "0.5"),
            ("0e0", "0.0"),
        ] {
            assert_eq!(plain_decimal(written).as_deref(), Some(plain), "{written}");
            let (written, plain): (f64, f64) = (
                written.replace('_', "").parse().unwrap(),
                plain.parse().unwrap(),
            );
            assert_eq!(written, plain);
        }
        assert_eq!(plain_decimal("1500.0"), None);
    }

    #[test]
    /// Simple attribute and namespace paths remain neutral until resolution.
    fn sysattr_vs_path_in_expressions() {
        let m = parse_ok(
            "module m;\nimpl M {\n  if state::old == State::Idle {\n    started = '1';\n  }\n}\n",
        );
        let Item::Impl(i) = &m.items[0] else { panic!() };
        let ImplItem::Stmt(Stmt::If(iff)) = &i.items[0] else {
            panic!("expected if")
        };
        // Both qualified paths remain neutral until name resolution classifies them.
        let Expr::Binary { lhs, rhs, op, .. } = &iff.cond else {
            panic!("expected binary")
        };
        assert_eq!(op, &BinOp::Eq);
        assert!(matches!(**lhs, Expr::Path(_)));
        let Expr::Path(p) = &**rhs else {
            panic!("expected path")
        };
        assert_eq!(p.segments.len(), 2);
    }

    #[test]
    fn retired_attribute_accessor_offers_an_exact_fix_without_changing_characters() {
        let source =
            "module m; fn inspect(x: integer) -> integer { let c: Char = 'a'; return x'length; }";
        let mut sink = DiagnosticSink::new();
        crate::syntax::parse_module(FileId(0), source, &mut sink);
        assert_eq!(sink.error_count(), 1, "{:?}", sink.diagnostics());
        let diagnostic = &sink.diagnostics()[0];
        assert_eq!(
            diagnostic.code,
            Some(crate::diag::codes::RETIRED_ATTRIBUTE_ACCESS)
        );
        let span = diagnostic.primary.unwrap();
        assert_eq!(&source[span.start as usize..span.end as usize], "'");
        let edit = &diagnostic.suggestions[0].edits[0];
        assert_eq!(edit.span, span);
        assert_eq!(edit.replacement, "::");
        let mut fixed = source.to_string();
        fixed.replace_range(span.start as usize..span.end as usize, &edit.replacement);
        assert!(fixed.contains("'a'"));
        assert_eq!(parse(&fixed).1, 0);
    }

    #[test]
    fn retired_array_suffix_preserves_packed_width_in_one_edit() {
        for (old, expected, applicability) in [
            (
                "unsigned[8][4]",
                "[unsigned<8>; 4]",
                Applicability::MachineApplicable,
            ),
            (
                "unsigned[8]",
                "unsigned<8>",
                Applicability::MachineApplicable,
            ),
            (
                "integer[4]",
                "[integer; 4]",
                Applicability::MachineApplicable,
            ),
            (
                "wire::Word[4]",
                "[wire::Word; 4]",
                Applicability::MaybeIncorrect,
            ),
        ] {
            let source = format!("module sample; fn probe(data: {old}) {{}}");
            let mut sink = DiagnosticSink::new();
            crate::syntax::parse_module(FileId(0), &source, &mut sink);
            assert_eq!(sink.error_count(), 1, "{:?}", sink.diagnostics());
            let diagnostic = &sink.diagnostics()[0];
            assert_eq!(
                diagnostic.code,
                Some(crate::diag::codes::RETIRED_ARRAY_SUFFIX)
            );
            let [suggestion] = diagnostic.suggestions.as_slice() else {
                panic!("expected one atomic suggestion: {diagnostic:?}");
            };
            assert_eq!(suggestion.applicability, applicability);
            let [edit] = suggestion.edits.as_slice() else {
                panic!("expected one source replacement");
            };
            let range = edit.span.start as usize..edit.span.end as usize;
            assert_eq!(&source[range.clone()], old);
            assert_eq!(edit.replacement, expected);
            let mut fixed = source.clone();
            fixed.replace_range(range, &edit.replacement);
            assert_eq!(parse(&fixed).1, 0, "{fixed}");
        }
    }

    #[test]
    fn retired_array_fix_does_not_remove_comments() {
        let source = "module sample; fn probe(data: unsigned[8] /* lane count */ [4]) {}";
        let mut sink = DiagnosticSink::new();
        crate::syntax::parse_module(FileId(0), source, &mut sink);
        assert_eq!(sink.error_count(), 1, "{:?}", sink.diagnostics());
        let diagnostic = &sink.diagnostics()[0];
        assert_eq!(
            diagnostic.code,
            Some(crate::diag::codes::RETIRED_ARRAY_SUFFIX)
        );
        assert!(diagnostic.suggestions.is_empty());
    }

    #[test]
    /// A trait and an impl of it parse together.
    fn trait_and_clocklike_impl() {
        let m = parse_ok(
            "module m;\ntrait ClockLike {\n  fn rising();\n  fn edge();\n}\nimpl ClockLike for Logic {\n  fn rising() {\n    return self::event and self::old == '0' and self == '1';\n  }\n  fn edge() {\n    return self::event;\n  }\n}\n",
        );
        let Item::Trait(t) = &m.items[0] else {
            panic!("expected trait")
        };
        assert_eq!(t.items.len(), 2);
        assert!(t.items[0].body.is_none());
        let Item::Impl(i) = &m.items[1] else {
            panic!("expected impl")
        };
        assert_eq!(i.trait_.as_ref().unwrap().segments[0].text, "ClockLike");
        assert!(matches!(i.items[0], ImplItem::Fn(_)));
    }

    #[test]
    /// A view after an array type applies to each element and prints back as
    /// written.
    fn a_view_on_an_array_applies_per_element() {
        let m = parse_ok("module m;\nentity Hub {\n  down: [Bus<8>; 4] Source,\n}\n");
        let Item::Entity(e) = &m.items[0] else {
            panic!("expected entity")
        };
        let Type::Indexed { base, .. } = &e.ports[0].ty else {
            panic!("expected an array of views, got {:?}", e.ports[0].ty)
        };
        assert!(matches!(base.as_ref(), Type::View { .. }));
        assert_eq!(
            crate::syntax::pretty::type_str(&e.ports[0].ty),
            "[Bus<8>; 4] Source"
        );
    }

    #[test]
    /// Bus modes and construction expressions parse.
    fn bus_modes_and_construction() {
        let m = parse_ok(
            "module m;\nstruct Stream<T> { clk: Bit, valid: Bit, ready: Bit, data: T }\nview Source<T> for Stream<T> {\n  clk in,\n  valid out,\n  ready in,\n  data out,\n}\nimpl Stream<T> Source { fn ready() -> Bit { return self.ready; } }\nentity Producer {\n  bus: Stream<unsigned<32>> Source,\n}\n",
        );
        let Item::View(v) = &m.items[1] else {
            panic!("expected view")
        };
        assert_eq!(v.name.text, "Source");
        assert_eq!(v.fields.len(), 4);
        let Item::Entity(e) = &m.items[3] else {
            panic!("expected entity")
        };
        assert_eq!(e.ports[0].dir, None); // direction lives in the view fields
        assert!(matches!(&e.ports[0].ty, Type::View { .. }));
    }

    #[test]
    /// Direction keywords cannot be used as view names.
    fn direction_keywords_cannot_be_view_names() {
        for name in ["in", "out", "inout"] {
            let src = format!(
                "module m;\nstruct Bus {{ bit: Bit }}\nview {name} for Bus {{ bit in, }}\n"
            );
            let (_, errors) = parse(&src);
            assert!(
                errors > 0,
                "`{name}` must stay reserved for default port directions"
            );
        }
    }

    #[test]
    /// Partial ranges parse, while an inclusive `..=` is rejected: siox ranges
    /// are already inclusive.
    fn partial_ranges_parse_and_inclusive_equals_is_rejected() {
        let m = parse_ok("module m;\nimpl T { a = v[..4]; b = v[1..]; c = v[..]; }\n");
        let Item::Impl(im) = &m.items[0] else {
            panic!()
        };
        for item in &im.items {
            let ImplItem::Stmt(Stmt::Assign {
                value: Expr::Index { index, .. },
                ..
            }) = item
            else {
                panic!("expected indexed assignment value")
            };
            assert!(matches!(index.as_ref(), Expr::PartialRange { .. }));
        }
        let (_, errors) = parse("module m;\nimpl T { a = v[..=2]; }\n");
        assert!(
            errors > 0,
            "`..=` is redundant because Siox ranges are inclusive"
        );
    }

    #[test]
    /// A `>>` closing two nested generic levels splits into two closers rather
    /// than lexing as a shift.
    fn nested_generic_close_splits_shr() {
        // A `>>` closing two angle levels (a nested generic bound) parses: the
        // `>>` token is split so one `>` closes `Bar<Bit>` and the other the
        // param list. A plain shift expression still parses as a shift.
        parse_ok("module m;\nfn f<T: Bar<Bit>>(x: T) -> Bit { return x.b(); }\n");
        parse_ok("module m;\ntrait Foo<U> { fn g() -> Bar<U>; }\n");
        let m = parse_ok("module m;\nimpl M {\n  y = a >> b;\n}\n");
        let Item::Impl(i) = &m.items[0] else { panic!() };
        let ImplItem::Stmt(Stmt::Assign { value, .. }) = &i.items[0] else {
            panic!()
        };
        assert!(
            matches!(value, Expr::Binary { op: BinOp::Shr, .. }),
            "`a >> b` stays a shift"
        );
    }

    #[test]
    /// An explicit construction type argument survives parsing.
    fn typed_construct_calls_keep_their_type_argument() {
        let module = parse_ok(
            "module m;\nimpl E { let rom: [unsigned<16>; 2] = read<unsigned<16>>(\"rom.bin\"); }\n",
        );
        let Item::Impl(implementation) = &module.items[0] else {
            panic!("expected impl")
        };
        let ImplItem::Let(declaration) = &implementation.items[0] else {
            panic!("expected let")
        };
        let Some(Expr::Call {
            type_args, args, ..
        }) = &declaration.value
        else {
            panic!("expected typed call")
        };
        assert_eq!(type_args.len(), 1);
        assert_eq!(args.len(), 1);
        assert_eq!(
            crate::syntax::pretty::type_str(type_args[0].type_ref().unwrap()),
            "unsigned<16>"
        );
    }

    #[test]
    /// Instance construction parses in both explicit and positional forms.
    fn instance_construction_explicit_and_positional() {
        // Explicit form: every `.field` carries a value.
        let m = parse_ok(
            "module m;\nimpl Test {\n  let c: Counter<W = 8> = {\n    .clk = clk,\n    .rst = rst,\n    .count = count8,\n  };\n}\n",
        );
        let Item::Impl(i) = &m.items[0] else { panic!() };
        let ImplItem::Let(l) = &i.items[0] else {
            panic!("expected let")
        };
        let Some(Expr::Construct { args, .. }) = &l.value else {
            panic!("expected construct")
        };
        assert_eq!(args.len(), 3);
        assert!(args.iter().all(|a| a.field.is_some() && a.value.is_some()));

        // Positional form: bare expressions, no dots — lexes as a brace concat
        // whose parts elaboration binds to ports by order.
        let m = parse_ok("module m;\nimpl Test {\n  let c: Counter = { clk, rst, count8 };\n}\n");
        let Item::Impl(i) = &m.items[0] else { panic!() };
        let ImplItem::Let(l) = &i.items[0] else {
            panic!("expected let")
        };
        assert!(matches!(&l.value, Some(Expr::Concat { parts, .. }) if parts.len() == 3));
    }

    #[test]
    /// The old bare `.field` name-shorthand is no longer a form and is
    /// rejected.
    fn bare_field_shorthand_is_rejected() {
        // The old name-shorthand `.clk` (dot, no value) is no longer a form.
        let (_, errors) =
            parse("module m;\nimpl Test {\n  let c: Counter = { .clk, .rst = rst };\n}\n");
        assert!(errors > 0, "`.clk` without a value should be a parse error");
    }

    #[test]
    /// `a and b or c` parses as `(a and b) or c`, since `and` binds tighter.
    fn textual_logical_operators_and_precedence() {
        // `a and b or c` must parse as `(a and b) or c` (and binds tighter).
        let m = parse_ok("module m;\nimpl M {\n  y = a and b or c;\n}\n");
        let Item::Impl(i) = &m.items[0] else { panic!() };
        let ImplItem::Stmt(Stmt::Assign { value, .. }) = &i.items[0] else {
            panic!()
        };
        let Expr::Binary { op, lhs, .. } = value else {
            panic!("expected binary")
        };
        assert_eq!(op, &BinOp::Or); // top-level is `or`
        assert!(matches!(**lhs, Expr::Binary { op: BinOp::And, .. }));
    }

    #[test]
    /// Enum and wildcard match arms parse.
    fn match_enum_and_wildcard() {
        let m = parse_ok(
            "module m;\nimpl M {\n  match state {\n    State::Idle => { next = State::Start; }\n    _ => next = State::Idle,\n  }\n}\n",
        );
        let Item::Impl(i) = &m.items[0] else { panic!() };
        let ImplItem::Stmt(Stmt::Match(mt)) = &i.items[0] else {
            panic!("expected match")
        };
        assert_eq!(mt.arms.len(), 2);
        assert!(matches!(mt.arms[0].pattern, Pattern::Path(_)));
        assert!(matches!(mt.arms[1].pattern, Pattern::Wildcard));
    }

    #[test]
    /// An integer pattern too large for `i64` is reported rather than silently
    /// wrapping to zero.
    fn overflowing_integer_pattern_is_not_silently_zero() {
        // Wider than i64, it is an expression bound, compared at the
        // scrutinee's own width (an `unsigned<128>` can hold it).
        let module = parse_ok(
            "module m;\nimpl M {\n\
             match value { 18446744073709551616 => y = 1, _ => y = 0 }\n\
             }\n",
        );
        let Item::Impl(im) = &module.items[0] else {
            panic!("expected impl")
        };
        let ImplItem::Stmt(Stmt::Match(statement)) = &im.items[0] else {
            panic!("expected match")
        };
        let Pattern::Bounds {
            lo: Some(lo),
            hi: Some(hi),
            ..
        } = &statement.arms[0].pattern
        else {
            panic!("expected an expression bound")
        };
        assert!(matches!(lo.as_ref(), Expr::Int { text, .. } if text == "18446744073709551616"));
        assert!(matches!(hi.as_ref(), Expr::Int { text, .. } if text == "18446744073709551616"));
    }

    #[test]
    /// `let a, b: T = v;` declares each name with the type and initializer,
    /// in an implementation and in a block.
    fn group_declaration_declares_each_name() {
        let module = parse_ok(
            "module m;\nimpl M {\n  let a, b, c: Bit = '0';\n  \
             tick: process { let x, y: integer = 5; }\n}\n",
        );
        let Item::Impl(im) = &module.items[0] else {
            panic!("expected impl")
        };
        let names: Vec<&str> = im
            .items
            .iter()
            .filter_map(|item| match item {
                ImplItem::Let(declaration) => {
                    assert!(declaration.ty.is_some() && declaration.value.is_some());
                    Some(declaration.name.text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(names, ["a", "b", "c"]);
        let Some(ImplItem::Process(process)) = im.items.last() else {
            panic!("expected process")
        };
        let locals: Vec<&str> = process
            .body
            .stmts
            .iter()
            .filter_map(|statement| match statement {
                Stmt::Let(declaration) => Some(declaration.name.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(locals, ["x", "y"]);
    }

    #[test]
    /// `i64::MIN` is a valid pattern bound and must not overflow while being
    /// negated.
    fn minimum_i64_pattern_is_accepted() {
        let module = parse_ok(
            "module m;\nimpl M {\n\
             match value { -9223372036854775808 => y = 1, _ => y = 0 }\n\
             }\n",
        );
        let Item::Impl(im) = &module.items[0] else {
            panic!("expected impl")
        };
        let ImplItem::Stmt(Stmt::Match(statement)) = &im.items[0] else {
            panic!("expected match")
        };
        assert!(matches!(
            statement.arms[0].pattern,
            Pattern::Range {
                lo: i64::MIN,
                hi: i64::MIN,
                ..
            }
        ));
    }

    #[test]
    /// Attribute declarations, applications and `extern entity` parse together.
    fn attr_decl_application_and_extern_entity() {
        let m = parse_ok(
            "module m;\npub attr top: Bool for entity;\nattr keep: Bool for let, port;\n#[test]\nentity Top {\n  y: Bit out,\n}\nextern entity BlackBox<W: integer> {\n  a: unsigned<W> in,\n  b: unsigned<W> out,\n}\n",
        );
        let Item::AttrDecl(a) = &m.items[0] else {
            panic!("expected attr decl")
        };
        assert!(a.is_pub);
        assert_eq!(a.targets.len(), 1);
        let Item::AttrDecl(a2) = &m.items[1] else {
            panic!()
        };
        assert_eq!(a2.targets.len(), 2);
        let Item::Entity(top) = &m.items[2] else {
            panic!("expected entity")
        };
        assert_eq!(top.attrs.len(), 1);
        assert_eq!(top.attrs[0].name.segments[0].text, "test");
        let Item::Entity(bb) = &m.items[3] else {
            panic!()
        };
        assert!(bb.is_extern);
    }

    #[test]
    /// A `#[test]` entity and its stimulus body parse.
    fn test_entity_with_stimulus() {
        let m = parse_ok(
            "module m;\n#[test]\nentity CounterTest {\n}\nimpl CounterTest {\n  let clk: Bit = '0';\n  let dut = Counter<W = 8> {\n    .clk = clk,\n    .count = count,\n  };\n  await 10ns;\n  rst = '0';\n  for i in 0..10 {\n    await clk.rising();\n  }\n  assert!(count == 10, \"counter should increment 10 times\");\n}\n",
        );
        let Item::Impl(i) = &m.items[1] else {
            panic!("expected impl")
        };
        // clk, dut, await, rst=, for, assert.
        assert_eq!(i.items.len(), 6);
        assert!(matches!(
            i.items[2],
            ImplItem::Stmt(Stmt::Expr(Expr::Call { .. }))
        ));
        assert!(matches!(i.items[4], ImplItem::Stmt(Stmt::For { .. })));
        let ImplItem::Stmt(Stmt::Expr(Expr::Call { bang, .. })) = &i.items[5] else {
            panic!("expected assert call")
        };
        assert!(*bang);
    }

    #[test]
    /// After junk, the parser reports once and still parses the following item,
    /// so one error does not hide the rest of the file.
    fn recovers_after_a_bad_item() {
        let (m, errors) = parse("module m;\n@@@ junk\nentity Good { y: Bit out, }\n");
        assert!(errors > 0);
        // The good entity after the junk still parses.
        assert!(m
            .items
            .iter()
            .any(|it| matches!(it, Item::Entity(e) if e.name.text == "Good")));
    }

    /// `attr` is a declaration when it has `: Type` (optionally with a
    /// default), and a binding otherwise — named with `for`, or objectless.
    #[test]
    fn attr_items_are_declarations_or_bindings() {
        let m = parse_ok(
            "module m;\nattr speed: integer for entity, let = 3;\nattr speed for Top = 4;\nimpl Top { attr speed for probe = 5; attr speed = 6; }\n",
        );
        let Item::AttrDecl(declaration) = &m.items[0] else {
            panic!("expected a declaration")
        };
        assert!(matches!(declaration.default, Some(Expr::Int { ref text, .. }) if text == "3"));
        assert!(
            matches!(&m.items[1], Item::AttrBinding(b) if b.object.as_ref().is_some_and(|o| o.text == "Top"))
        );
        let Item::Impl(im) = &m.items[2] else {
            panic!("expected impl")
        };
        assert!(
            matches!(&im.items[0], ImplItem::AttrBinding(b) if b.object.as_ref().is_some_and(|o| o.text == "probe"))
        );
        assert!(matches!(&im.items[1], ImplItem::AttrBinding(b) if b.object.is_none()));
        assert_eq!(
            crate::syntax::pretty::print_module(&m),
            "module m;\n\nattr speed: integer for entity, let = 3;\n\nattr speed for Top = 4;\n\nimpl Top {\n    attr speed for probe = 5;\n    attr speed = 6;\n}\n",
        );
        for (src, message) in [
            (
                "module m;\nimpl T { attr x: Bool for let; }\n",
                "declared at module level",
            ),
            ("module m;\npub attr x for T = true;\n", "has no visibility"),
        ] {
            let diags = diagnostics(src);
            assert!(
                diags.iter().any(|d| d.message.contains(message)),
                "{src}: {diags:#?}"
            );
        }
    }

    /// The operator table is built before parsing, so it must also find a
    /// precedence bound inside the impl body, not only `#[precedence = N]`.
    #[test]
    fn precedence_is_discovered_from_a_body_binding() {
        let src = "module m;\nimpl BinaryOperator<\"^^\", Bit, Bit> for Bit {\n  fn apply(rhs: Bit) -> Bit { return self; }\n  attr precedence = 45;\n}\nimpl BinaryOperator<\"~~\", Bit, Bit> for Bit {}\n";
        let mut sink = DiagnosticSink::new();
        let tokens = crate::syntax::lexer::Lexer::new(FileId(0), src).tokenize(&mut sink);
        let operators = discover_custom_operators(src, &tokens);
        assert_eq!(operators.get("^^"), Some(&45));
        assert_eq!(operators.get("~~"), None, "no precedence, no entry");
    }

    /// `#[...]` is for directives; `#[test]` is the only one. Metadata in it
    /// is reported once, with the binding that replaces it for its position,
    /// and stays in the tree so later stages still see it.
    #[test]
    fn metadata_in_brackets_names_its_binding() {
        let src = "module m;\n#[test]\nentity T {}\n#[top]\nentity Chip {}\n#[precedence = 40]\nimpl BinaryOperator<\"^^\", Bit, Bit> for Bit {}\nimpl Chip {\n  #[vendor::keep = false]\n  let probe: Bit;\n}\n";
        let diags = diagnostics(src);
        let helps: Vec<_> = diags
            .iter()
            .map(|d| {
                assert_eq!(d.code, Some(crate::diag::codes::METADATA_IN_DIRECTIVE));
                d.help.clone().unwrap_or_default()
            })
            .collect();
        assert_eq!(
            helps,
            [
                "after the entity, write `attr top for Chip = true;`",
                "inside the impl, write `attr precedence = 40;`",
                "write `attr vendor::keep for probe = false;`",
            ]
        );
        let (m, _) = parse(src);
        assert!(matches!(&m.items[1], Item::Entity(e) if e.attrs.len() == 1));
    }

    #[test]
    fn migration_edits_reparse_and_preserve_process_comments_and_attribute_values() {
        for source in [
            "module m; entity E {} impl E { process /* clock domain */ update {} }",
            "module m; #[one = 1_000] #[two = 2 + 3] entity E {}",
            "module m; #[one = (1_000 + 1) * 2] entity E {}",
            "module m; entity E {} #[one = 1_000] #[two = 2 + 3] impl E {}",
            "module m; entity E {} impl E { #[one = 1_000] let x: integer; }",
        ] {
            let diags = diagnostics(source);
            assert!(!diags.is_empty());
            let mut edits = Vec::new();
            for diagnostic in &diags {
                assert_eq!(diagnostic.suggestions.len(), 1, "{diagnostic:?}");
                let suggestion = &diagnostic.suggestions[0];
                assert_eq!(suggestion.applicability, Applicability::MachineApplicable);
                edits.extend(suggestion.edits.iter());
            }
            // Apply against original offsets; reverse ties preserve insertion order.
            let mut indexed: Vec<_> = edits.into_iter().enumerate().collect();
            indexed.sort_by_key(|(index, edit)| (edit.span.start, *index));
            let mut fixed = source.to_string();
            for (_, edit) in indexed.into_iter().rev() {
                fixed.replace_range(
                    edit.span.start as usize..edit.span.end as usize,
                    &edit.replacement,
                );
            }
            assert!(diagnostics(&fixed).is_empty(), "{fixed}");
            if source.contains("clock domain") {
                assert!(fixed.contains("/* clock domain */"));
            }
            if source.contains("1_000") {
                assert!(fixed.contains("1_000"));
            }
        }
    }

    #[test]
    fn recovered_or_commented_metadata_is_not_an_automatic_fix() {
        for source in [
            "module m; #[keep /* explanation */] entity E {}",
            "module m; #[keep] entity E { broken }",
        ] {
            let diagnostics = diagnostics(source);
            let diagnostic = diagnostics
                .iter()
                .find(|diagnostic| {
                    diagnostic.code == Some(crate::diag::codes::METADATA_IN_DIRECTIVE)
                })
                .unwrap();
            assert!(
                diagnostic.suggestions.iter().all(|suggestion| {
                    suggestion.applicability != Applicability::MachineApplicable
                }),
                "{diagnostic:?}"
            );
        }
    }

    /// Lint directives govern the item, member or statement they precede;
    /// `#![...]` after the module path governs the module. Each is kept on
    /// the module with that extent, and the printer writes it back in place.
    #[test]
    fn lint_directives_record_their_extent() {
        let src = "module m;\n#![deny(warnings)]\n\n#[allow(unused_signal, dead_assignment)]\nimpl E {\n    #[warn(unused_signal)]\n    let probe: Bit;\n    process {\n        #[forbid(possible_latch)]\n        q = d;\n    }\n}\n";
        let m = parse_ok(src);
        let scoped: Vec<(String, &str)> = m
            .lints
            .iter()
            .map(|d| {
                let names = d
                    .names
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                (
                    format!("{}({names})", d.level.word()),
                    &src[d.scope.start as usize..d.scope.end as usize],
                )
            })
            .collect();
        assert_eq!(scoped[0].0, "warn(unused_signal)");
        assert_eq!(scoped[0].1, "#[warn(unused_signal)]\n    let probe: Bit;");
        assert_eq!(scoped[1].0, "forbid(possible_latch)");
        assert_eq!(scoped[1].1, "#[forbid(possible_latch)]\n        q = d;");
        assert_eq!(scoped[2].0, "allow(unused_signal,dead_assignment)");
        assert!(scoped[2].1.starts_with("#[allow") && scoped[2].1.ends_with("}\n}"));
        assert_eq!(scoped[3].0, "deny(warnings)");
        assert_eq!(
            scoped[3].1,
            src.trim_end(),
            "an inner directive governs the module"
        );
        assert_eq!(crate::syntax::pretty::print_module(&m), src);
    }

    /// A bare `#[allow]` names no lint; an inner directive after an item, or
    /// anything but a lint directive on a statement, is reported.
    #[test]
    fn malformed_lint_directives_are_reported() {
        for (src, message) in [
            (
                "module m;\n#[allow]\nentity E {}\n",
                "malformed lint directive",
            ),
            (
                "module m;\nentity E {}\n#![allow(warnings)]\nentity F {}\n",
                "goes right after the module path",
            ),
            ("module m;\n#![test]\n", "can be an inner"),
            (
                "module m;\nimpl E { process { #[test] q = d; } }\n",
                "can be applied to a statement",
            ),
        ] {
            let diags = diagnostics(src);
            assert!(
                diags.iter().any(|d| d.message.contains(message)),
                "{src}: {diags:#?}"
            );
        }
    }

    /// `use` imports (single, grouped, renamed with `=`, re-exported) and
    /// `type` aliases parse, and print back as written.
    #[test]
    fn use_and_type_parse_and_print() {
        let src = "module m;\n\nuse std::logic::Logic;\n\nuse std::logic::{Bit, Flag = Bool};\n\nuse Master = bus::axi::Master;\n\npub use std::bits::{unsigned, signed};\n\ntype Word = unsigned<32>;\n\npub type Byte = integer<0..255>;\n";
        let m = parse_ok(src);
        let imports: Vec<(String, Vec<String>)> = m
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Using(Using {
                    kind: UsingKind::Import { base, names },
                    ..
                }) => Some((
                    base.segments
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join("::"),
                    names
                        .iter()
                        .map(|n| format!("{}<-{}", n.binding().text, n.name.text))
                        .collect(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(imports[1].1, ["Bit<-Bit", "Flag<-Bool"]);
        assert_eq!(
            imports[2],
            ("bus::axi".to_string(), vec!["Master<-Master".to_string()])
        );
        assert!(
            matches!(&m.items[4], Item::Using(Using { kind: UsingKind::Alias { name, .. }, .. }) if name.text == "Word")
        );
        assert_eq!(crate::syntax::pretty::print_module(&m), src);
    }

    /// The removed `using` still parses, so later stages see the import, but
    /// it is an error whose help is the exact replacement line.
    #[test]
    fn using_names_its_replacement() {
        for (src, help) in [
            (
                "module m;\nusing std::logic::{Bit, Logic};\n",
                "write `use std::logic::{Bit, Logic};` (`use`)",
            ),
            (
                "module m;\npub using Word = unsigned<32>;\n",
                "write `pub type Word = unsigned<32>;` (`type`)",
            ),
        ] {
            let diags = diagnostics(src);
            assert_eq!(diags.len(), 1, "{diags:#?}");
            assert!(diags[0].message.contains("split into `use` and `type`"));
            assert_eq!(diags[0].help.as_deref(), Some(help));
        }
        // Nested groups are ordinary import syntax now.
        parse_ok("module m;\nuse a::{b::{c}};\n");
    }

    /// Every import form parses, flattens to leaves with their `via`
    /// segments, and prints back in grouped form.
    #[test]
    fn import_trees_parse_and_print() {
        let src = "module m;\n\nuse std::{logic::{Bit, Logic}, math::{self, PI}, numeric::{Word8 = Byte}};\n\nuse bus::axi::*;\n\nuse protocols::{wb = self};\n\nuse super::sibling::Item;\n\nuse self::State::{Idle, Busy};\n\ntype Pair<T> = Packet<T>;\n\nfn f() -> integer {\n    use std::math::max;\n    return max(1, 2);\n}\n";
        let m = parse_ok(src);
        let Item::Using(Using {
            kind: UsingKind::Import { names, .. },
            ..
        }) = &m.items[0]
        else {
            panic!("expected an import")
        };
        let leaves: Vec<String> = names
            .iter()
            .map(|n| {
                let via: Vec<&str> = n.via.iter().map(|v| v.text.as_str()).collect();
                format!("{}:{}<-{}", via.join("/"), n.binding().text, n.name.text)
            })
            .collect();
        assert_eq!(
            leaves,
            [
                "logic:Bit<-Bit",
                "logic:Logic<-Logic",
                "math:self<-self",
                "math:PI<-PI",
                "numeric:Word8<-Byte",
            ]
        );
        assert!(
            matches!(&m.items[1], Item::Using(Using { kind: UsingKind::Import { names, .. }, .. }) if names[0].glob)
        );
        assert_eq!(crate::syntax::pretty::print_module(&m), src);
    }
}
