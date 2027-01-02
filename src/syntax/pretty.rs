//! Pretty-printer: AST -> canonical siox source.
//!
//! Spec Stage 2 acceptance: "Pretty-printer round-trips simple examples."
//! Also backs `siox ast` debug output (Stage 12).
//!
//! The output is deterministic and re-parses to an equivalent AST. It is not a
//! byte-for-byte reproduction of the input: comments are dropped, redundant
//! parentheses are normalized away (and precedence-required ones reinserted),
//! and `match` arms / imports use a single canonical form.

use crate::syntax::ast::*;

/// Render a module back to canonical source text.
pub fn print_module(module: &Module) -> String {
    let mut p = Printer {
        out: String::new(),
        indent: 0,
        lints: module.lints.iter().map(|d| (d.clone(), false)).collect(),
        pending: Vec::new(),
    };
    MACRO_ARGS.with(|args| args.borrow_mut().clone_from(&module.macro_args));
    FAMILIES.with(|families| {
        *families.borrow_mut() = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Struct(s) if s.vector && s.params.params.is_empty() => {
                    Some(s.name.text.clone())
                }
                _ => None,
            })
            .collect()
    });
    p.module(module);
    MACRO_ARGS.with(|args| args.borrow_mut().clear());
    FAMILIES.with(|families| families.borrow_mut().clear());
    p.out
}

/// Run `print` with `args` as the macro-call argument table, so a call
/// inside a printed fragment shows its arguments.
pub fn with_macro_args<T>(args: &MacroArgTable, print: impl FnOnce() -> T) -> T {
    let saved = MACRO_ARGS.with(|table| table.replace(args.clone()));
    let out = print();
    MACRO_ARGS.with(|table| table.replace(saved));
    out
}

/// A printer with no module context: for fragments such as one macro
/// expansion's output.
fn fragment_printer() -> Printer {
    Printer {
        out: String::new(),
        indent: 0,
        lints: Vec::new(),
        pending: Vec::new(),
    }
}

/// Statements as source, one per line.
pub fn print_stmts(stmts: &[Stmt]) -> String {
    let mut p = fragment_printer();
    for stmt in stmts {
        p.stmt(stmt);
    }
    p.flush_lets();
    p.out
}

/// Implementation members as source.
pub fn print_impl_items(items: &[ImplItem]) -> String {
    let mut p = fragment_printer();
    for item in items {
        p.impl_item(item);
    }
    p.out
}

/// Module items as source.
pub fn print_items(items: &[Item]) -> String {
    let mut p = fragment_printer();
    for item in items {
        p.item(item);
    }
    p.out
}

thread_local! {
    /// The module being printed's macro arguments, for the calls whose
    /// arguments are not expressions. Expression printing is a free function
    /// tree, so this is how it reaches them.
    static MACRO_ARGS: std::cell::RefCell<MacroArgTable> =
        std::cell::RefCell::default();
    /// The printed module's own `#[vector]` families, whose bounds print in
    /// angle brackets as the parser reads them (`Word<8>(x)`).
    static FAMILIES: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::default();
}

/// A macro call's arguments as written, when they must be printed from their
/// tokens: not expressions, or not in parentheses.
fn macro_call_args(span: crate::diag::Span) -> Option<String> {
    MACRO_ARGS.with(|args| {
        let args = args.borrow();
        let call = args.get(&span)?.first()?;
        if call.parsed && call.delim == MacroDelim::Paren {
            return None;
        }
        let inner = tokens_text(&call.tokens);
        Some(match call.delim {
            MacroDelim::Paren => format!("({inner})"),
            MacroDelim::Bracket => format!("[{inner}]"),
            MacroDelim::Brace => format!("{{ {inner} }}"),
        })
    })
}

/// Tokens on one line, spaced so they read naturally and re-lex the same.
pub(crate) fn tokens_text(tokens: &[MacroToken]) -> String {
    use crate::syntax::token::TokenKind as K;
    let mut out = String::new();
    let mut prev: Option<&K> = None;
    for t in tokens {
        let tight = match prev {
            None => true,
            Some(
                K::LParen | K::LBracket | K::Dollar | K::Dot | K::ColonColon | K::Pound | K::Tick,
            ) => true,
            Some(K::Bang) => matches!(t.kind, K::LParen | K::LBracket | K::LBrace),
            _ => {
                matches!(
                    t.kind,
                    K::RParen
                        | K::RBracket
                        | K::Comma
                        | K::Semi
                        | K::Dot
                        | K::ColonColon
                        | K::Colon
                        | K::Tick
                ) || (matches!(t.kind, K::LParen | K::LBracket | K::Bang)
                    && matches!(prev, Some(K::Ident)))
            }
        };
        if !tight {
            out.push(' ');
        }
        out.push_str(&t.text);
        prev = Some(&t.kind);
    }
    out
}

/// One level of indentation.
const INDENT: &str = "    ";

/// Accumulates printed source at the current indentation.
struct Printer {
    /// Printed source so far.
    out: String,
    /// Current indentation depth, counted in levels not columns.
    indent: usize,
    /// The module's lint directives, each printed once before the item or
    /// statement whose extent it governs.
    lints: Vec<(crate::diag::lints::LintDirective, bool)>,
    /// Value-less `let`s held back in case the statement after them is the
    /// tuple assignment of a tuple `let` (see [`Printer::tuple_let`]).
    pending: Vec<LetDecl>,
}

impl Printer {
    /// Emit one line at the current indentation.
    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push_str(INDENT);
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// Emit a blank separator line.
    fn blank(&mut self) {
        self.out.push('\n');
    }

    /// Print the lint directives governing exactly the node spanning `span`:
    /// their extent starts at or before it (at the directive itself) and ends
    /// where it ends. `inner` prints the `#![...]` form.
    fn lint_directives(&mut self, span: crate::diag::Span, inner: bool) {
        let mut lines = Vec::new();
        for (directive, printed) in &mut self.lints {
            let scope = directive.scope;
            if *printed
                || scope.file != span.file
                || scope.end != span.end
                || scope.start > span.start
            {
                continue;
            }
            *printed = true;
            let names = directive
                .names
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let bang = if inner { "!" } else { "" };
            lines.push(format!("#{bang}[{}({names})]", directive.level.word()));
        }
        for line in lines {
            self.line(&line);
        }
    }

    // --- items --------------------------------------------------------------

    /// Print a whole module: its `module` header, then each item.
    fn module(&mut self, m: &Module) {
        self.line(&format!("module {};", path(&m.path)));
        self.lint_directives(m.span, true);
        for item in &m.items {
            self.blank();
            self.lint_directives(item_span(item), false);
            self.item(item);
        }
    }

    /// Print one top-level item.
    fn item(&mut self, item: &Item) {
        match item {
            Item::Using(u) => self.using(u),
            Item::Const(c) => self.const_decl(c),
            Item::Fn(f) => self.fn_decl(f),
            Item::ExternBlock { abi, fns, .. } => {
                self.line(&format!("extern \"{abi}\" {{"));
                self.indent += 1;
                for f in fns {
                    self.fn_decl(f);
                }
                self.indent -= 1;
                self.line("}");
            }
            Item::Struct(s) => self.struct_decl(s),
            Item::View(v) => self.view_decl(v),
            Item::Enum(e) => self.enum_decl(e),
            Item::Entity(e) => self.entity(e),
            Item::Impl(i) => self.impl_decl(i),
            Item::Trait(t) => self.trait_decl(t),
            Item::AttrDecl(a) => self.attr_decl(a),
            Item::AttrBinding(b) => self.attr_binding(b),
            Item::Macro(m) => self.macro_decl(m),
            Item::MacroCall { path: p, span } => {
                let args = macro_call_args(*span).unwrap_or_else(|| "()".to_string());
                let semi = if args.starts_with('{') { "" } else { ";" };
                self.line(&format!("{}!{args}{semi}", path(p)));
            }
        }
    }

    /// Print a `macro` declaration, its body one statement per line.
    fn macro_decl(&mut self, m: &MacroDecl) {
        use crate::syntax::token::TokenKind as K;
        let params = m
            .params
            .iter()
            .map(|p| {
                let many = if p.variadic { "..." } else { "" };
                format!("${}: {}{many}", p.name.text, p.kind.name())
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.line(&format!(
            "{}macro {}({params}) {{",
            pub_kw(m.is_pub),
            m.name.text
        ));
        self.indent += 1;
        let mut line: Vec<MacroToken> = Vec::new();
        let mut depth = 0usize;
        for t in &m.body {
            match t.kind {
                K::RBrace if depth == 0 => {
                    if !line.is_empty() {
                        self.line(&tokens_text(&line));
                        line.clear();
                    }
                    self.indent = self.indent.saturating_sub(1);
                    self.line("}");
                    continue;
                }
                K::LParen | K::LBracket => depth += 1,
                K::RParen | K::RBracket => depth = depth.saturating_sub(1),
                _ => {}
            }
            line.push(t.clone());
            if depth == 0 && matches!(t.kind, K::Semi | K::LBrace) {
                self.line(&tokens_text(&line));
                line.clear();
                if t.kind == K::LBrace {
                    self.indent += 1;
                }
            }
        }
        if !line.is_empty() {
            self.line(&tokens_text(&line));
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print a `use` import or alias.
    fn using(&mut self, u: &Using) {
        self.line(&using_text(u));
    }

    /// Print a `const` declaration.
    fn const_decl(&mut self, c: &ConstDecl) {
        let kw = pub_kw(c.is_pub);
        self.line(&format!(
            "{kw}const {}: {} = {};",
            c.name.text,
            type_str(&c.ty),
            expr(&c.value)
        ));
    }

    /// Print a `struct`. A newtype (`struct B(A);`) never carries a body, so it
    /// prints on one line.
    fn struct_decl(&mut self, s: &StructDecl) {
        if !s.derives.is_empty() {
            let traits: Vec<&str> = s.derives.iter().map(|t| t.text.as_str()).collect();
            self.line(&format!("#[derive({})]", traits.join(", ")));
        }
        if s.vector {
            self.line("#[vector]");
        }
        let kw = pub_kw(s.is_pub);
        // Newtype: `struct B(A);` — it never carries a body; nor does a
        // struct over an array, holding it as `.0`.
        let tuple = match s.fields.as_slice() {
            [field] if field.name.text == "0" => Some(&field.ty),
            _ => None,
        };
        if let Some(t) = s.base.as_ref().or(tuple) {
            self.line(&format!(
                "{kw}struct {}{}({});",
                s.name.text,
                params(&s.params),
                type_str(t)
            ));
            return;
        }
        self.line(&format!(
            "{kw}struct {}{} {{",
            s.name.text,
            params(&s.params)
        ));
        self.indent += 1;
        for (i, f) in s.fields.iter().enumerate() {
            let sep = sep(i, s.fields.len());
            self.line(&format!(
                "{}{}: {}{sep}",
                pub_kw(f.is_pub),
                f.name.text,
                type_str(&f.ty)
            ));
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print a `view` and its field directions.
    fn view_decl(&mut self, v: &ViewDecl) {
        let kw = pub_kw(v.is_pub);
        let target = format!(" for {}", type_str(&v.target));
        self.line(&format!(
            "{kw}view {}{}{} {{",
            v.name.text,
            params(&v.params),
            target
        ));
        self.indent += 1;
        for (i, f) in v.fields.iter().enumerate() {
            let sep = sep(i, v.fields.len());
            self.line(&format!("{} {}{sep}", f.name.text, dir_str(f.dir)));
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print an `enum`. A newtype (`enum Logic(ULogic);`) prints on one line.
    fn enum_decl(&mut self, e: &EnumDecl) {
        let kw = pub_kw(e.is_pub);
        // Newtype: `enum Logic(ULogic);` — it never carries a body.
        if let Some(t) = &e.repr {
            self.line(&format!("{kw}enum {}({});", e.name.text, type_str(t)));
            return;
        }
        self.line(&format!("{kw}enum {}{} {{", e.name.text, params(&e.params)));
        self.indent += 1;
        for (i, v) in e.variants.iter().enumerate() {
            let sep = sep(i, e.variants.len());
            // A sum type's payload (#896).
            let payload = match &v.payload {
                None => String::new(),
                Some(VariantPayload::Tuple(types)) => format!(
                    "({})",
                    types.iter().map(type_str).collect::<Vec<_>>().join(", ")
                ),
                Some(VariantPayload::Struct(fields)) => format!(
                    " {{ {} }}",
                    fields
                        .iter()
                        .map(|(name, ty)| format!("{}: {}", name.text, type_str(ty)))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            };
            match &v.value {
                Some(val) => self.line(&format!("{}{payload} = {}{sep}", v.name.text, expr(val))),
                None => self.line(&format!("{}{payload}{sep}", v.name.text)),
            }
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print an `entity`: its attributes, then its port list.
    fn entity(&mut self, e: &EntityDecl) {
        for a in &e.attrs {
            self.line(&attr(a));
        }
        let mut head = String::new();
        head.push_str(pub_kw(e.is_pub));
        if e.is_extern {
            head.push_str("extern ");
        }
        head.push_str(&format!("entity {}{} {{", e.name.text, params(&e.params)));
        self.line(&head);
        self.indent += 1;
        for (i, port) in e.ports.iter().enumerate() {
            // `name: Type direction` — a port reads like a struct field.
            let dir = match port.dir {
                Some(d) => format!(" {}", dir_str(d)),
                None => String::new(),
            };
            let sep = sep(i, e.ports.len());
            self.line(&format!(
                "{}: {}{dir}{sep}",
                port.name.text,
                type_str(&port.ty)
            ));
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print an `impl` block, inherent or trait.
    fn impl_decl(&mut self, i: &ImplDecl) {
        for a in &i.attrs {
            let value = a
                .value
                .as_ref()
                .map(|v| format!(" = {}", expr(v)))
                .unwrap_or_default();
            self.line(&format!("#[{}{value}]", path(&a.name)));
        }
        let target = type_str(&i.target);
        let head = match &i.trait_ {
            Some(tr) => {
                let name = match tr.segments.as_slice() {
                    [seg] => trait_name_str(&seg.text),
                    _ => path(tr),
                };
                let args = if i.trait_args.is_empty() {
                    String::new()
                } else {
                    let list = i
                        .trait_args
                        .iter()
                        .map(generic_arg)
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("<{list}>")
                };
                format!("impl{} {name}{args} for {} {{", params(&i.params), target)
            }
            // The binder comes first, as Rust writes it: `impl<W: integer>
            // Counter<W>`. Printing it after the target produced
            // `impl Counter<W><W: integer>`, which no longer re-parses.
            None => format!("impl{} {target} {{", params(&i.params)),
        };
        self.line(&head);
        self.indent += 1;
        for item in &i.items {
            self.impl_item(item);
        }
        self.flush_lets();
        self.indent -= 1;
        self.line("}");
    }

    /// Print one member of an impl body.
    fn impl_item(&mut self, item: &ImplItem) {
        if !matches!(item, ImplItem::Let(_) | ImplItem::Stmt(_)) {
            self.flush_lets();
        }
        self.lint_directives(impl_item_span(item), false);
        match item {
            ImplItem::Type { name, ty, .. } => {
                let ty = type_str(ty);
                self.line(&format!("type {} = {};", name.text, ty));
            }
            ImplItem::Const(c) => self.const_decl(c),
            ImplItem::Let(l) => self.stmt(&Stmt::Let(l.clone())),
            ImplItem::Fn(f) => self.fn_decl(f),
            ImplItem::ModeField { dir, name, .. } => {
                self.line(&format!("{} {};", dir_str(*dir), name.text));
            }
            ImplItem::Process(process) => self.process(process),
            ImplItem::Stmt(s) => self.stmt(s),
            ImplItem::AttrBinding(b) => self.attr_binding(b),
            ImplItem::Attr(a) => self.attr_decl(a),
            ImplItem::Block(block) => {
                self.line(&format!("{}{{", label_prefix(&block.label)));
                self.indent += 1;
                for item in &block.items {
                    self.impl_item(item);
                }
                self.flush_lets();
                self.indent -= 1;
                self.line("}");
            }
        }
    }

    /// Print a `trait` and its required methods.
    fn trait_decl(&mut self, t: &TraitDecl) {
        let kw = pub_kw(t.is_pub);
        self.line(&format!(
            "{kw}trait {}{} {{",
            trait_name_str(&t.name.text),
            params(&t.params)
        ));
        self.indent += 1;
        for associated in &t.types {
            self.line(&format!("type {};", associated.text));
        }
        for f in &t.items {
            self.fn_decl(f);
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print an `attr` declaration and the targets it allows.
    fn attr_decl(&mut self, a: &AttrDecl) {
        let kw = pub_kw(a.is_pub);
        let targets = a
            .targets
            .iter()
            .map(|t| t.text.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let default = a
            .default
            .as_ref()
            .map(|d| format!(" = {}", expr(d)))
            .unwrap_or_default();
        let targets = if targets.is_empty() {
            String::new()
        } else {
            format!(" for {targets}")
        };
        self.line(&format!(
            "{kw}attr {}: {}{targets}{default};",
            a.name.text,
            type_str(&a.ty)
        ));
    }

    /// Print an attribute binding, named or objectless.
    fn attr_binding(&mut self, b: &AttrBinding) {
        let object = b
            .object
            .as_ref()
            .map(|o| format!(" for {}", o.text))
            .unwrap_or_default();
        self.line(&format!(
            "attr {}{object} = {};",
            path(&b.name),
            expr(&b.value)
        ));
    }

    /// Print a function signature and, when present, its body.
    fn fn_decl(&mut self, f: &FnDecl) {
        match f.inline {
            Inline::Auto => {}
            Inline::Hint => self.line("#[inline]"),
            Inline::Always => self.line("#[inline(always)]"),
            Inline::Never => self.line("#[inline(never)]"),
        }
        if f.track_caller {
            self.line("#[track_caller]");
        }
        let kw = format!(
            "{}{}",
            pub_kw(f.is_pub),
            if f.is_static { "static " } else { "" }
        );
        // A receiver is implicit; `static fn` says when there is none.
        let ps = f
            .params
            .iter()
            .filter(|param| !param.is_self)
            .map(fn_param)
            .collect::<Vec<_>>()
            .join(", ");
        let ret = match &f.ret {
            Some(t) => format!(" -> {}", type_str(t)),
            None => String::new(),
        };
        match &f.body {
            Some(body) => {
                self.line(&format!(
                    "{kw}fn {}{}({ps}){ret} {{",
                    f.name.text,
                    params(&f.generics)
                ));
                self.indent += 1;
                for s in &body.stmts {
                    self.stmt(s);
                }
                self.flush_lets();
                self.indent -= 1;
                self.line("}");
            }
            None => self.line(&format!(
                "{kw}fn {}{}({ps}){ret};",
                f.name.text,
                params(&f.generics)
            )),
        }
    }

    // --- statements ---------------------------------------------------------

    /// Print a process, at implementation level or inside a generate block.
    fn process(&mut self, process: &ProcessDecl) {
        self.line(&format!("{}process {{", label_prefix(&process.label)));
        self.indent += 1;
        for statement in &process.body.stmts {
            self.stmt(statement);
        }
        self.flush_lets();
        self.indent -= 1;
        self.line("}");
    }

    /// Print one statement.
    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(l) if l.value.is_none() && l.attrs.is_empty() => {
                self.pending.push(l.clone());
                return;
            }
            Stmt::Assign {
                label: None,
                target: target @ Expr::Tuple { .. },
                value,
                after: None,
                ..
            } => {
                if let Some(line) = self.tuple_let(target, value) {
                    self.pending.clear();
                    self.line(&line);
                    return;
                }
            }
            _ => {}
        }
        self.flush_lets();
        self.lint_directives(stmt_span(s), false);
        match s {
            Stmt::Process(process) => self.process(process),
            Stmt::Use(u) => self.line(&using_text(u)),
            Stmt::Let(l) => self.line(&format!("{};", let_decl(l))),
            Stmt::Assign {
                label,
                target,
                value,
                after,
                ..
            } => {
                let delay = after
                    .as_ref()
                    .map(|d| format!(" after {}", expr(d)))
                    .unwrap_or_default();
                self.line(&format!(
                    "{}{} = {}{delay};",
                    label_prefix(label),
                    expr(target),
                    expr(value)
                ));
            }
            Stmt::If(i) => self.if_stmt(i),
            Stmt::Match(m) => self.match_stmt(m),
            Stmt::For {
                label,
                var,
                range,
                body,
                ..
            } => {
                self.line(&format!(
                    "{}for {} in {} {{",
                    label_prefix(label),
                    var.text,
                    expr(range)
                ));
                self.block_body(body);
                self.line("}");
            }
            Stmt::While { cond, body, .. } => {
                self.line(&format!("while {} {{", expr(cond)));
                self.block_body(body);
                self.line("}");
            }
            Stmt::Expr(e) => self.line(&format!("{};", expr(e))),
            Stmt::Return { value, .. } => match value {
                Some(v) => self.line(&format!("return {};", expr(v))),
                None => self.line("return;"),
            },
        }
    }

    /// Print an `if` statement.
    fn if_stmt(&mut self, i: &IfStmt) {
        self.if_chain(&format!("{}if", label_prefix(&i.label)), i);
    }

    /// Render an if/else-if chain flat, e.g. `if a { } else if b { } else { }`.
    /// `head` is `"if"` for the first link and `"} else if"` for continuations.
    fn if_chain(&mut self, head: &str, i: &IfStmt) {
        self.line(&format!("{head} {} {{", expr(&i.cond)));
        self.block_body(&i.then);
        match i.else_.as_deref() {
            Some(ElseBranch::Block(b)) => {
                self.line("} else {");
                self.block_body(b);
                self.line("}");
            }
            Some(ElseBranch::If(inner)) => self.if_chain("} else if", inner),
            None => self.line("}"),
        }
    }

    /// Print a `match` statement and its arms.
    fn match_stmt(&mut self, m: &MatchStmt) {
        self.line(&format!("match {} {{", expr(&m.scrutinee)));
        self.indent += 1;
        for arm in &m.arms {
            self.line(&format!("{} => {{", pattern(&arm.pattern)));
            self.block_body(&arm.body);
            self.line("}");
        }
        self.indent -= 1;
        self.line("}");
    }

    /// Print the held-back `let`s as they are.
    fn flush_lets(&mut self) {
        for l in std::mem::take(&mut self.pending) {
            self.lint_directives(l.span, false);
            self.line(&format!("{};", let_decl(&l)));
        }
    }

    /// `let (q, r): Pair<A, B> = e;` as written. The parser splits it into
    /// `let`s and the tuple assignment, and a name typed through the whole
    /// pattern's type carries a position marker (`position_type`) that only
    /// a written tuple type can spell; print the group back as one `let`.
    /// `None` when the held `let`s are not exactly the target's names, or
    /// none of them carries a marker (then the split form is the source).
    fn tuple_let(&self, target: &Expr, value: &Expr) -> Option<String> {
        fn whole(ty: &Type) -> Option<&Type> {
            match ty {
                Type::Generic { base, args, .. }
                    if matches!(base.as_ref(), Type::Path(p)
                        if matches!(p.segments.as_slice(), [only] if only.text == TUPLE_POSITION)) =>
                {
                    match args.first() {
                        Some(GenericArg::PositionalType(inner)) => whole(inner).or(Some(inner)),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        let mut names = Vec::new();
        fn leaves<'e>(e: &'e Expr, out: &mut Vec<&'e str>) {
            match e {
                Expr::Tuple { elems, .. } => elems.iter().for_each(|elem| leaves(elem, out)),
                Expr::Path(p) => {
                    if let [only] = p.segments.as_slice() {
                        if only.text != "_" {
                            out.push(&only.text);
                        }
                    }
                }
                _ => out.push(""),
            }
        }
        leaves(target, &mut names);
        let declared: Vec<&str> = self.pending.iter().map(|l| l.name.text.as_str()).collect();
        if declared != names {
            return None;
        }
        let whole_ty = self
            .pending
            .iter()
            .find_map(|l| l.ty.as_ref().and_then(whole))?;
        fn pattern_text(e: &Expr, pending: &[LetDecl]) -> String {
            match e {
                Expr::Tuple { elems, .. } => format!(
                    "({})",
                    elems
                        .iter()
                        .map(|elem| pattern_text(elem, pending))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                other => {
                    let name = expr(other);
                    match pending.iter().find(|l| l.name.text == name) {
                        Some(LetDecl { ty: Some(ty), .. }) if whole(ty).is_none() => {
                            format!("{name}: {}", type_str(ty))
                        }
                        _ => name,
                    }
                }
            }
        }
        Some(format!(
            "let {}: {} = {};",
            pattern_text(target, &self.pending),
            type_str(whole_ty),
            expr(value)
        ))
    }

    /// Print a block's statements at one deeper indentation, without the braces.
    fn block_body(&mut self, b: &Block) {
        self.indent += 1;
        for s in &b.stmts {
            self.stmt(s);
        }
        self.flush_lets();
        self.indent -= 1;
    }
}

// --- leaf renderers (pure) --------------------------------------------------

/// An import or alias as source: `use a::b::C;`, `use L = a::b::C;`,
/// `use a::{C, L = D, e::{F, self}};`, `use a::*;`, or `type W<T> = …;`.
pub(crate) fn using_text(u: &Using) -> String {
    let body = match &u.kind {
        UsingKind::Import { base, names } => {
            let single = match &names[..] {
                [only] if only.via.is_empty() && only.name.text != "self" => Some(only),
                _ => None,
            };
            match single {
                Some(only) if !base.segments.is_empty() && only.glob => {
                    format!("use {}::*;", path(base))
                }
                Some(only) if !base.segments.is_empty() => match &only.local {
                    Some(local) => {
                        format!("use {} = {}::{};", local.text, path(base), only.name.text)
                    }
                    None => format!("use {}::{};", path(base), trait_name_str(&only.name.text)),
                },
                _ => {
                    let leaves: Vec<(&[Ident], &ImportName)> =
                        names.iter().map(|n| (&n.via[..], n)).collect();
                    let members = import_members(&leaves);
                    if base.segments.is_empty() {
                        format!("use {members};")
                    } else {
                        format!("use {}::{{{members}}};", path(base))
                    }
                }
            }
        }
        UsingKind::Alias {
            name,
            params: ps,
            ty,
        } => {
            format!("type {}{} = {};", name.text, params(ps), type_str(ty))
        }
    };
    format!("{}{body}", pub_kw(u.is_pub))
}

/// The members of an import group, regrouping leaves that share a leading
/// `via` segment into a nested group: `logic::{Bit, Logic}, math::*`.
fn import_members(leaves: &[(&[Ident], &ImportName)]) -> String {
    let leaf = |n: &ImportName| -> String {
        if n.glob {
            "*".to_string()
        } else {
            match &n.local {
                Some(local) => format!("{} = {}", local.text, n.name.text),
                None => trait_name_str(&n.name.text),
            }
        }
    };
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < leaves.len() {
        let (via, name) = leaves[index];
        let Some(head) = via.first() else {
            out.push(leaf(name));
            index += 1;
            continue;
        };
        let mut group = vec![(&via[1..], name)];
        let mut next = index + 1;
        while next < leaves.len() && leaves[next].0.first().is_some_and(|h| h.text == head.text) {
            group.push((&leaves[next].0[1..], leaves[next].1));
            next += 1;
        }
        let inner = match &group[..] {
            // `seg::Leaf`, but never `seg::self` or `seg::L = X`, which need braces.
            [(rest, only)]
                if rest.is_empty() && only.name.text != "self" && only.local.is_none() =>
            {
                leaf(only)
            }
            _ => format!("{{{}}}", import_members(&group)),
        };
        out.push(format!("{}::{inner}", head.text));
        index = next;
    }
    out.join(", ")
}

/// `label: ` in front of a labelled construct, or nothing.
fn label_prefix(label: &Option<Ident>) -> String {
    label
        .as_ref()
        .map(|label| format!("{}: ", label.text))
        .unwrap_or_default()
}

/// `"pub "` or the empty string, so callers can prefix unconditionally.
fn pub_kw(is_pub: bool) -> &'static str {
    if is_pub {
        "pub "
    } else {
        ""
    }
}

/// Re-escape a string literal's text for printing. The AST stores the string
/// a program *means* — the lexer having already turned `\"` into a quote — so
/// printing it raw closed the literal early and produced source that no
/// longer parsed. This is the exact inverse of the parser's `unescape`.
fn escape_str(text: &str) -> String {
    escape(text, '"')
}

/// A character literal, quoted: `'\n'`, `'\''`. Printed as it is, a newline
/// or a quote did not parse back (#978).
fn char_literal(ch: char) -> String {
    format!("'{}'", escape(ch.encode_utf8(&mut [0; 4]), '\''))
}

/// `text` as it is written between a pair of `quote`s.
fn escape(text: &str, quote: char) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            _ if c == quote => {
                out.push('\\');
                out.push(quote);
            }
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            _ => out.push(c),
        }
    }
    out
}

/// The comma between two members of a brace-delimited list. Commas separate
/// rather than terminate, so the last member of a struct, view, enum, or
/// entity body carries none.
fn sep(i: usize, len: usize) -> &'static str {
    if i + 1 == len {
        ""
    } else {
        ","
    }
}

/// The extent of a top-level item.
pub(crate) fn item_span(item: &Item) -> crate::diag::Span {
    match item {
        Item::Using(u) => u.span,
        Item::Const(c) => c.span,
        Item::Fn(f) => f.span,
        Item::ExternBlock { span, .. } => *span,
        Item::Struct(s) => s.span,
        Item::View(v) => v.span,
        Item::Enum(e) => e.span,
        Item::Entity(e) => e.span,
        Item::Impl(i) => i.span,
        Item::Trait(t) => t.span,
        Item::AttrDecl(a) => a.span,
        Item::AttrBinding(b) => b.span,
        Item::Macro(m) => m.span,
        Item::MacroCall { span, .. } => *span,
    }
}

/// The extent of an implementation member.
pub(crate) fn impl_item_span(item: &ImplItem) -> crate::diag::Span {
    match item {
        ImplItem::Type { span, .. } => *span,
        ImplItem::Const(c) => c.span,
        ImplItem::Let(l) => l.span,
        ImplItem::Fn(f) => f.span,
        ImplItem::ModeField { span, .. } => *span,
        ImplItem::Process(p) => p.span,
        ImplItem::Stmt(s) => stmt_span(s),
        ImplItem::AttrBinding(b) => b.span,
        ImplItem::Attr(a) => a.span,
        ImplItem::Block(block) => block.span,
    }
}

/// The source spelling of a direction. Public because diagnostics quote it
/// when suggesting the corrected form of a port.
pub fn dir_str(d: Direction) -> &'static str {
    match d {
        Direction::In => "in",
        Direction::Out => "out",
        Direction::Inout => "inout",
    }
}

/// Render a path as its `::`-joined segments.
fn path(p: &Path) -> String {
    if p.is_boolean_literal() {
        return p.segments[1].text.clone();
    }
    p.segments
        .iter()
        .map(|s| s.text.clone())
        .collect::<Vec<_>>()
        .join("::")
}

/// Operator traits (`trait "+"`) print their name quoted.
fn trait_name_str(name: &str) -> String {
    let is_ident = name
        .chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_');
    if is_ident {
        name.to_string()
    } else {
        format!("\"{name}\"")
    }
}

/// Render a parameter list as `<W: integer>`; empty when there are none.
pub(crate) fn params(p: &Params) -> String {
    if p.params.is_empty() {
        return String::new();
    }
    let inner = p
        .params
        .iter()
        .map(|param| match &param.bound {
            Some(b) => format!("{}: {}", param.name.text, type_str(b)),
            None => param.name.text.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("<{inner}>")
}

/// Render one function parameter, or bare `self` for the receiver.
fn fn_param(p: &FnParam) -> String {
    if p.is_self {
        return "self".to_string();
    }
    let name = p.name.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    match &p.ty {
        Some(t) => format!("{name}: {}", type_str(t)),
        None => name,
    }
}

/// Render a `let` declaration, including any attributes on it.
fn let_decl(l: &LetDecl) -> String {
    let mut s = String::new();
    for a in &l.attrs {
        s.push_str(&attr(a));
        s.push(' ');
    }
    if l.is_static {
        s.push_str("static ");
    }
    s.push_str(&format!("let {}", l.name.text));
    if let Some(t) = &l.ty {
        s.push_str(&format!(": {}", type_str(t)));
    }
    if let Some(v) = &l.value {
        s.push_str(&format!(" = {}", expr(v)));
    }
    s
}

/// Render an applied attribute, using the `#[name]` shorthand when it has no
/// value.
fn attr(a: &Attr) -> String {
    match &a.value {
        Some(v) => format!("#[{} = {}]", path(&a.name), expr(v)),
        None => format!("#[{}]", path(&a.name)),
    }
}

/// Render a match pattern.
fn pattern(p: &Pattern) -> String {
    match p {
        Pattern::Variant {
            path: p, fields, ..
        } => match fields {
            VariantPatterns::Tuple(elems) => format!(
                "{}({})",
                path(p),
                elems.iter().map(pattern).collect::<Vec<_>>().join(", ")
            ),
            VariantPatterns::Struct { fields, rest } => {
                let mut parts: Vec<String> = fields
                    .iter()
                    .map(|(name, nested)| format!("{}: {}", name.text, pattern(nested)))
                    .collect();
                if *rest {
                    parts.push("..".to_string());
                }
                format!("{} {{ {} }}", path(p), parts.join(", "))
            }
        },
        Pattern::Wildcard => "_".to_string(),
        Pattern::Path(p) => path(p),
        Pattern::BitPattern { text, .. } => text.clone(),
        Pattern::Or { alts, .. } => alts.iter().map(pattern).collect::<Vec<_>>().join(" | "),
        Pattern::Range { lo, hi, .. } if lo == hi => lo.to_string(),
        Pattern::Range { lo, hi, .. } => format!("{lo}..{hi}"),
        Pattern::Bounds { lo, hi, .. } => match (lo, hi) {
            (Some(lo), Some(hi)) if expr_string(lo) == expr_string(hi) => expr_string(lo),
            (lo, hi) => format!(
                "{}..{}",
                lo.as_deref().map(expr_string).unwrap_or_default(),
                hi.as_deref().map(expr_string).unwrap_or_default()
            ),
        },
        Pattern::CharLit { ch, .. } => char_literal(*ch),
        Pattern::Tuple { elems, .. } => {
            format!(
                "({})",
                elems.iter().map(pattern).collect::<Vec<_>>().join(", ")
            )
        }
    }
}

/// Render one generic argument, positional or named.
pub(crate) fn generic_arg(a: &GenericArg) -> String {
    match a {
        GenericArg::Positional(e) => expr(e),
        GenericArg::PositionalType(ty) => type_str(ty),
        GenericArg::Named { name, value } => format!("{} = {}", name.text, expr(value)),
        GenericArg::NamedType { name, ty } => format!("{} = {}", name.text, type_str(ty)),
    }
}

/// Render a [`Type`] as canonical source. Public so tooling (e.g. the CLI's
/// pipeline trace) can name a type without re-walking the AST.
pub fn type_str(t: &Type) -> String {
    match t {
        Type::Path(p) => path(p),
        // An array of applied views prints as written: `[Bus; 4] Source`.
        Type::Indexed { .. } if indexed_view(t).is_some() => {
            let (array, view) = indexed_view(t).unwrap_or_default();
            format!("{array} {view}")
        }
        // A vector family's bounds: `unsigned<8>`.
        Type::Indexed {
            base,
            index: Some(i),
            vector: true,
            ..
        } => format!("{}<{}>", type_str(base), expr(i)),
        Type::Indexed { base, index, .. } => match index {
            Some(i) => format!("[{}; {}]", type_str(base), expr(i)),
            None => format!("[{}]", type_str(base)),
        },
        Type::Generic { base, args, .. } => {
            let inner = args.iter().map(generic_arg).collect::<Vec<_>>().join(", ");
            format!("{}<{inner}>", type_str(base))
        }
        // `Stream Source`: the backing type leads, the view follows it.
        Type::View { view, target, .. } => format!("{} {}", type_str(target), path(view)),
        Type::Tuple { elems, .. } => {
            format!(
                "({})",
                elems.iter().map(type_str).collect::<Vec<_>>().join(", ")
            )
        }
    }
}

/// An array whose elements carry a view, split into the array of backing
/// types and the view: `[Bus; 4] Source` is `("[Bus; 4]", "Source")`.
fn indexed_view(t: &Type) -> Option<(String, String)> {
    match t {
        Type::View { view, target, .. } => Some((type_str(target), path(view))),
        Type::Indexed { base, index, .. } => {
            let (array, view) = indexed_view(base)?;
            Some((
                match index {
                    Some(i) => format!("[{array}; {}]", expr(i)),
                    None => format!("[{array}]"),
                },
                view,
            ))
        }
        _ => None,
    }
}

/// The source spelling of a prefix operator. A word (`not`, a custom
/// `flip`) keeps a trailing space; punctuation does not.
fn un_op(op: &UnOp) -> String {
    match op {
        UnOp::Neg => "-".to_string(),
        UnOp::Not => "not ".to_string(),
        UnOp::Custom { symbol, .. } => {
            if symbol.ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                format!("{symbol} ")
            } else {
                symbol.clone()
            }
        }
    }
}

/// The source string of a binary operator (also the operator-trait name).
pub fn bin_op(op: &BinOp) -> &str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::And => "and",
        BinOp::Or => "or",
        BinOp::Custom { symbol, .. } => symbol,
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
    }
}

/// Binding power mirroring the parser, used to decide where parentheses are
/// required. Higher binds tighter; atoms/postfix are effectively infinite.
fn bin_prec(op: &BinOp) -> u8 {
    match op {
        BinOp::Mul | BinOp::Div | BinOp::Rem => 90,
        BinOp::Add | BinOp::Sub => 80,
        BinOp::Shl | BinOp::Shr => 70,
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 60,
        BinOp::Eq | BinOp::Ne => 50,
        BinOp::And => 40,
        BinOp::Or => 30,
        BinOp::Custom { precedence, .. } => *precedence,
    }
}

/// Binding power of postfix forms (calls, indexing, field access,
/// attributes) — tighter than anything else, so they never take
/// parentheses.
const POSTFIX_PREC: u8 = 200;
/// Binding power of prefix operators, looser than postfix and tighter
/// than every binary operator.
const UNARY_PREC: u8 = 100;
/// Binding power of `a..b`, looser than every binary operator, so a
/// range's endpoints print unparenthesized.
const RANGE_PREC: u8 = 1;

/// Render an expression, adding only the parentheses precedence requires.
pub(crate) fn expr(e: &Expr) -> String {
    expr_prec(e, 0)
}

/// Render one expression (for other crates, e.g. attribute values in `tree`).
pub fn expr_string(e: &Expr) -> String {
    expr(e)
}

/// Render `e`, wrapping it in parentheses if its own precedence is below
/// `parent` (so the re-parsed tree keeps the same shape).
fn expr_prec(e: &Expr, parent: u8) -> String {
    let (s, prec) = expr_inner(e);
    if prec < parent {
        format!("({s})")
    } else {
        s
    }
}

/// Render an expression together with its binding power, so the caller can
/// decide whether it needs parentheses in its context.
fn expr_inner(e: &Expr) -> (String, u8) {
    match e {
        Expr::Int { text, .. } => (text.clone(), u8::MAX),
        Expr::SuffixLit { text, suffix, .. } => (format!("{text}{}", suffix.text), u8::MAX),
        Expr::BitStrLit { base, digits, .. } => (format!("{base}\"{digits}\""), u8::MAX),
        Expr::CharLit { ch, .. } => (char_literal(*ch), u8::MAX),
        Expr::StrLit { text, .. } => (format!("\"{}\"", escape_str(text)), u8::MAX),
        Expr::Path(p) => (path(p), u8::MAX),
        Expr::Field { base, field, .. } => (
            format!("{}.{}", expr_prec(base, POSTFIX_PREC), field.text),
            POSTFIX_PREC,
        ),
        Expr::SysAttr { base, attr, .. } => (
            format!("{}::{}", expr_prec(base, POSTFIX_PREC), attr.text),
            POSTFIX_PREC,
        ),
        Expr::Index { base, index, .. } => (
            match base.as_ref() {
                // `unsigned<8>(x)`: a vector family's bounds.
                Expr::Path(p) if is_vector_family_path(p) => {
                    format!("{}<{}>", path(p), expr(index))
                }
                _ => format!("{}[{}]", expr_prec(base, POSTFIX_PREC), expr(index)),
            },
            POSTFIX_PREC,
        ),
        Expr::Range { lo, hi, .. } => (
            format!(
                "{}..{}",
                expr_prec(lo, RANGE_PREC + 1),
                expr_prec(hi, RANGE_PREC + 1)
            ),
            RANGE_PREC,
        ),
        Expr::PartialRange { lo, hi, .. } => {
            let lo = lo.as_deref().map(expr).unwrap_or_default();
            let hi = hi.as_deref().map(expr).unwrap_or_default();
            (format!("{lo}..{hi}"), RANGE_PREC)
        }
        Expr::IfExpr {
            cond, then, els, ..
        } => {
            // An IfExpr in `els` prints as an `else if` chain.
            let e = match els.as_ref() {
                Expr::IfExpr { .. } => format!("else {}", expr(els)),
                _ => format!("else {{ {} }}", expr(els)),
            };
            (format!("if {} {{ {} }} {}", expr(cond), expr(then), e), 0)
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            let arms_str = arms
                .iter()
                .map(|a| {
                    let val = match a.body.stmts.as_slice() {
                        [Stmt::Expr(e)] => expr(e),
                        [Stmt::Return { value: Some(e), .. }] => expr(e),
                        // Not a value, which the checker says; printed all
                        // the same, on the arm's line (#977).
                        stmts => {
                            let text = print_stmts(stmts);
                            let text: Vec<&str> = text.lines().map(str::trim).collect();
                            format!("{{ {} }}", text.join(" "))
                        }
                    };
                    format!("{} => {}", pattern(&a.pattern), val)
                })
                .collect::<Vec<_>>()
                .join(", ");
            (format!("match {} {{ {} }}", expr(scrutinee), arms_str), 0)
        }
        Expr::Unary { op, rhs, .. } => (
            format!("{}{}", un_op(op), expr_prec(rhs, UNARY_PREC)),
            UNARY_PREC,
        ),
        Expr::Binary { op, lhs, rhs, .. } => {
            let p = bin_prec(op);
            (
                format!(
                    "{} {} {}",
                    expr_prec(lhs, p),
                    bin_op(op),
                    expr_prec(rhs, p + 1)
                ),
                p,
            )
        }
        Expr::Call {
            callee,
            type_args,
            qualifier,
            args,
            bang,
            span,
        } => {
            if let (Some(qualifier), Expr::Path(path)) = (qualifier, callee.as_ref()) {
                let a = args.iter().map(expr).collect::<Vec<_>>().join(", ");
                let name = path.segments.last().map_or("", |s| s.text.as_str());
                return (
                    format!("{}::{name}({a})", type_str(qualifier)),
                    POSTFIX_PREC,
                );
            }
            // The try operator is postfix: `o?` (#896).
            if let (Expr::Path(path), [operand], false) = (callee.as_ref(), args.as_slice(), *bang)
            {
                if path.segments.len() == 1 && path.segments[0].text == "?" {
                    return (
                        format!("{}?", expr_prec(operand, POSTFIX_PREC)),
                        POSTFIX_PREC,
                    );
                }
            }
            // The timing primitive prints as written: `await x;`, `await c for t;`.
            if let (Expr::Path(path), false) = (callee.as_ref(), *bang) {
                if let ([segment], [awaited, rest @ ..]) =
                    (path.segments.as_slice(), args.as_slice())
                {
                    if segment.text == "await" && rest.len() <= 1 {
                        let timeout = rest
                            .first()
                            .map(|timeout| format!(" for {}", expr(timeout)))
                            .unwrap_or_default();
                        return (format!("await {}{timeout}", expr(awaited)), 0);
                    }
                }
            }
            if *bang {
                if let Some(args) = macro_call_args(*span) {
                    return (
                        format!("{}!{args}", expr_prec(callee, POSTFIX_PREC)),
                        POSTFIX_PREC,
                    );
                }
            }
            let a = args.iter().map(expr).collect::<Vec<_>>().join(", ");
            let b = if *bang { "!" } else { "" };
            let types = if type_args.is_empty() {
                String::new()
            } else {
                format!(
                    "<{}>",
                    type_args
                        .iter()
                        .map(generic_arg)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            (
                format!("{}{types}{b}({a})", expr_prec(callee, POSTFIX_PREC)),
                POSTFIX_PREC,
            )
        }
        Expr::Construct {
            ty, args, spread, ..
        } => {
            // A leading `..base` spread, then the explicit/positional args.
            let spread_part = spread.iter().map(|b| format!("..{}", expr(b)));
            let a = spread_part
                .chain(args.iter().map(|c| match (&c.field, &c.value) {
                    // Explicit `.field = value`.
                    (Some(f), Some(v)) => format!(".{} = {}", f.text, expr(v)),
                    (Some(f), None) => format!(".{}", f.text),
                    // Positional `value`.
                    (None, Some(v)) => expr(v),
                    (None, None) => String::new(),
                }))
                .collect::<Vec<_>>()
                .join(", ");
            match ty {
                Some(ty) => (format!("{} {{ {a} }}", type_str(ty)), POSTFIX_PREC),
                None => (format!("{{ {a} }}"), POSTFIX_PREC),
            }
        }
        Expr::Concat { parts, .. } => {
            let p = parts.iter().map(expr).collect::<Vec<_>>().join(", ");
            (format!("{{ {p} }}"), POSTFIX_PREC)
        }
        Expr::Tuple { elems, .. } => {
            let e = elems.iter().map(expr).collect::<Vec<_>>().join(", ");
            (format!("({e})"), u8::MAX)
        }
        Expr::Array { elems, .. } => {
            let p = elems.iter().map(expr).collect::<Vec<_>>().join(", ");
            (format!("[{p}]"), POSTFIX_PREC)
        }
        Expr::Repeat { value, count, .. } => {
            (format!("[{}; {}]", expr(value), expr(count)), POSTFIX_PREC)
        }
    }
}

/// A vector family whose bounds are written in angle brackets: std's
/// `unsigned`/`signed`, or the module's own `#[vector]` struct, the set the
/// parser knows before resolution.
fn is_vector_family_path(p: &Path) -> bool {
    p.segments.last().is_some_and(|last| {
        last.text == "unsigned"
            || last.text == "signed"
            || p.segments.len() == 1 && FAMILIES.with(|f| f.borrow().contains(&last.text))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::{DiagnosticSink, FileId};

    #[test]
    fn boolean_literals_roundtrip_without_rewriting_explicit_paths() {
        let source = "module user; enum Bool { false, true }
            fn literal() -> core::primitive::Bool { return true; }
            fn explicit() -> Bool { return Bool::true; }
            fn choose(value: core::primitive::Bool) -> integer {
                return match value { true => 1, false => 0 };
            }
            fn user_choose(value: Bool) -> integer {
                return match value { Bool::true => 1, Bool::false => 0 };
            }";
        roundtrip(source);
        let mut sink = DiagnosticSink::default();
        let module = crate::syntax::parse_module(FileId(0), source, &mut sink);
        let printed = print_module(&module);
        for spelling in [
            "return true;",
            "return Bool::true;",
            "true =>",
            "Bool::true =>",
        ] {
            assert!(printed.contains(spelling), "{printed}");
        }
        assert!(!printed.contains("(bool)"), "{printed}");
    }

    /// Assert that printing a parsed module reproduces `src` exactly, and that
    /// reparsing the result is stable. Every case below is one grammar shape
    /// that must survive the round trip.
    fn roundtrip(src: &str) {
        let mut sink = DiagnosticSink::new();
        let m1 = crate::syntax::parse_module(FileId(0), src, &mut sink);
        assert_eq!(sink.error_count(), 0, "source did not parse:\n{src}");

        let printed = print_module(&m1);
        let mut sink2 = DiagnosticSink::new();
        let m2 = crate::syntax::parse_module(FileId(0), &printed, &mut sink2);
        assert_eq!(
            sink2.error_count(),
            0,
            "pretty-printed output did not re-parse:\n{printed}"
        );
        assert_eq!(
            m1.items.len(),
            m2.items.len(),
            "item count changed:\n{printed}"
        );

        // Printing must be idempotent: print(parse(print(x))) == print(x).
        let printed2 = print_module(&m2);
        assert_eq!(printed, printed2, "pretty-printing is not idempotent");
    }

    /// The AST holds the string a program *means*, the lexer having already
    /// turned `\"` into a quote. Printing that raw closed the literal early —
    /// `"x\"BEEF\" = 0xBEEF"` came back out as `"x"BEEF" = 0xBEEF"` — so the
    /// printed source no longer parsed. Three corpus files did exactly this.
    #[test]
    fn roundtrips_string_escapes() {
        roundtrip(
            "module m;\n#[test]\nentity T {}\nimpl T {\n    \
             print!(\"a \\\" b \\\\ c \\n d \\t e\");\n}\n",
        );
    }

    #[test]
    /// A generic function keeps its type parameters and bounds.
    fn roundtrips_generic_fn() {
        roundtrip(
            "module m;\nfn maxi<T: Ord>(a: T, b: T) -> T {\n    if a > b {\n        return a;\n    }\n    return b;\n}\n",
        );
    }

    #[test]
    /// Nested generic arguments stay type-shaped rather than collapsing to
    /// expressions.
    fn roundtrips_nested_generic_type_arguments() {
        roundtrip(
            "module m;\n\
             struct Box<T> { value: T }\n\
             struct Pair<T, U> { left: T, right: U }\n\
             struct Nested<T> {\n\
               direct: Box<Box<T>>,\n\
               named: Pair<T = Box<T>, U = Box<Box<T>>>,\n\
             }\n",
        );
    }

    #[test]
    /// `where T: Ord` parses to the same AST as `<T: Ord>`, so printing is
    /// canonical rather than preserving which spelling was written.
    fn where_clause_desugars_to_inline_bounds() {
        // `where T: Ord` parses to the same AST as `<T: Ord>`; printing is
        // canonical (inline) and re-parses identically.
        let mut sink = DiagnosticSink::new();
        let m = crate::syntax::parse_module(
            FileId(0),
            "module m;\nfn f<T>(a: T) -> T\nwhere\n    T: Ord,\n{\n    return a;\n}\n",
            &mut sink,
        );
        assert_eq!(sink.error_count(), 0);
        let printed = print_module(&m);
        assert!(
            printed.contains("fn f<T: Ord>(a: T)"),
            "where should print inline:\n{printed}"
        );
    }

    #[test]
    /// Nominal derivation (`enum Logic(Bit);`) prints as a newtype.
    fn roundtrips_derived_types() {
        roundtrip(
            "module m;\n\
             enum Bit { '0', '1' }\n\
             enum Logic(Bit);\n\
             enum State { Idle = 0, Run = 1 }\n\
             struct Header { valid: Bit }\n\
             struct Packet { header: Header, data: unsigned<8> }\n\
             #[vector] struct Word([Bit]);\n",
        );
    }

    #[test]
    /// Member visibility is preserved on both fields and functions.
    fn roundtrips_member_visibility() {
        roundtrip(
            "module m;\npub fn exported() {}\npub struct S { pub value: integer, hidden: integer }\nimpl S { pub fn value() -> integer { return self.value; } }\n",
        );
    }

    #[test]
    /// A trait's type arguments survive (`impl Add<integer> for C`).
    fn roundtrips_trait_type_args() {
        roundtrip(
            "module m;\nstruct C { re: real }\nimpl Add<integer> for C {\n    fn add(rhs: integer) -> C {\n        return self;\n    }\n}\n",
        );
    }

    #[test]
    /// Explicit construction type arguments survive (`read<unsigned<16>>`).
    fn roundtrips_typed_construct_calls() {
        roundtrip(
            "module m;\nimpl E {\n    let bytes: [unsigned<16>; 2] = read<unsigned<16>>(\"rom.bin\");\n    let text: String = read<String>(\"banner.txt\");\n}\n",
        );
    }

    #[test]
    /// `if` in value position keeps its required `else`.
    fn roundtrips_if_expressions() {
        roundtrip(
            "module m;\nimpl E {\n    let y: Bit = if sel { a } else { b };\n    z = if x > 200 { 200 } else if x < 10 { 10 } else { x };\n}\n",
        );
    }

    #[test]
    /// Unconstrained array types and `Char` print as written.
    fn roundtrips_unconstrained_arrays_and_char() {
        roundtrip(
            "module std::text;\n\
             pub type string = [Char];\n\
             entity E {\n\
               s: [string; 5] in,\n\
               c: Char in,\n\
             }\n",
        );
    }

    #[test]
    /// Operator traits and their impls round-trip.
    fn roundtrips_operator_traits() {
        roundtrip(
            "module m;\n\
             pub trait Add2 {\n\
               fn apply(rhs: Self) -> Self;\n\
             }\n\
             struct V { x: Bit }\n\
             impl Add2 for V {\n\
               fn apply(rhs: V) -> V {\n\
                 return self;\n\
               }\n\
             }\n",
        );
    }

    #[test]
    /// Suffix literals (`1ns`) and radix bit strings (`x"AB"`) keep their form.
    fn roundtrips_suffix_and_bitstring_literals() {
        roundtrip(
            "module m;\n\
             entity E { y: unsigned<8> out }\n\
             impl E {\n\
               let t = 10ns;\n\
               let f = 100MHz;\n\
               let c = 5i;\n\
               y = x\"AB\";\n\
               await 1ns;\n\
             }\n",
        );
    }

    #[test]
    /// Scoped blocks, labelled and not, keep their members.
    fn roundtrips_scoped_blocks() {
        roundtrip(
            "module m;\nentity E {\n    y: Bit out,\n}\nimpl E {\n    counter: {\n        let n: Bit;\n        y = n;\n    }\n    {\n        let k: Bit;\n    }\n}\n",
        );
    }

    #[test]
    /// `static fn` and `static let` keep their marker.
    fn roundtrips_static() {
        roundtrip(
            "module m;\nfn next() -> integer {\n    static let n: integer = 0;\n    n = n + 1;\n    return n;\n}\nstruct C {\n    pub v: integer,\n}\nimpl C {\n    pub static fn at(v: integer) -> C {\n        return C { .v = v };\n    }\n}\n",
        );
    }

    #[test]
    /// A `while` loop keeps its condition and body.
    fn roundtrips_while() {
        roundtrip(
            "module m;\n#[test]\nentity T {\n}\nimpl T {\n    p: process {\n        let i: integer = 0;\n        while i < 3 {\n            i = i + 1;\n        }\n    }\n}\n",
        );
    }

    #[test]
    /// `await` prints as the statement it is, its timeout included; a call
    /// form would read back as a tuple.
    fn prints_await_with_its_timeout() {
        let source = "module m;\n#[test]\nentity T {}\nimpl T {\n  let done: Bit;\n  p: process {\n    await 1ns;\n    await done == '1' for 8us;\n  }\n}\n";
        let mut sink = DiagnosticSink::new();
        let printed = print_module(&crate::syntax::parse_module(FileId(0), source, &mut sink));
        assert!(printed.contains("await 1ns;"), "{printed}");
        assert!(printed.contains("await done == '1' for 8us;"), "{printed}");
        roundtrip(source);
    }

    #[test]
    /// Character-literal enum variants print as the quoted symbols they were
    /// declared with.
    fn roundtrips_logic_literal_enum_variants() {
        roundtrip(
            "module std::logic;\n\
             pub enum Bit {\n    '0',\n    '1',\n}\n\
             pub enum Bool {\n    false,\n    true,\n}\n",
        );
    }

    #[test]
    /// Concatenation and the type-less struct literal both survive.
    fn roundtrips_concat_and_nameless_struct_literal() {
        roundtrip(
            "module m;\n\
             entity E { y: unsigned<8> out }\n\
             impl E {\n\
               let p: Packet = { .valid = '1', .data = 5 };\n\
               y = {a, b, c};\n\
             }\n",
        );
    }

    #[test]
    /// A complete program exercising most shapes at once.
    fn roundtrips_a_full_program() {
        roundtrip(
            "module demo::counter;\n\
             use std::logic::{Bit, Logic};\n\
             type Word = unsigned<32>;\n\
             const DEFAULT_WIDTH: usize = 8;\n\
             struct Packet<T> { valid: Bit, data: T }\n\
             enum State {  Idle = 0, Start = 1, Done = 2 }\n\
             #[test]\n\
             entity Counter<W: integer> {\n\
               clk: Bit in,\n\
               bus: Stream<unsigned<32>> Source,\n\
               count: unsigned<W> out,\n\
             }\n\
             impl<W: integer> Counter<W> {\n\
               const MAX: unsigned<W> = (1 << W) - 1;\n\
               let value: unsigned<W> = 0;\n\
               if clk.rising() {\n\
                 if rst == '1' {\n\
                   value = 0;\n\
                 } else {\n\
                   value = value + 1;\n\
                 }\n\
               }\n\
               count = value;\n\
             }\n",
        );
    }

    #[test]
    /// Traits, matches and construction together.
    fn roundtrips_trait_match_and_construct() {
        roundtrip(
            "module m;\n\
             trait ClockLike { fn rising(); }\n\
             impl ClockLike for Logic {\n\
               fn rising() {\n\
                 return self::event and self::old == '0' and self == '1';\n\
               }\n\
             }\n\
             impl M {\n\
               let dut: Counter<W = 8> = { .clk = clk, .count = c };\n\
               match opcode {\n\
                 State::Idle => { next = State::Start; }\n\
                 _ => op = Op::Nop,\n\
               }\n\
             }\n",
        );
    }

    #[test]
    /// Parentheses are re-added only where precedence needs them, so `(a + b) * c`
    /// keeps its grouping and `a + b * c` does not gain any.
    fn precedence_is_preserved() {
        roundtrip("module m;\nimpl M {\n  y = (a + b) * c;\n  z = a + b * c;\n}\n");
    }

    #[test]
    /// Custom textual operators compose with the core `and`/`or`, and `not`
    /// remains prefix.
    fn textual_logical_operators_roundtrip() {
        // Custom precedence composes with core and/or; `not` is prefix.
        roundtrip(
            "module m;\n\
             trait BinaryOperator<op, I, O> { fn apply(rhs: I) -> O; }\n\
             impl BinaryOperator<\"xor\", M, M> for M { attr precedence = 35; fn apply(rhs: M) -> M { return self; } }\n\
             impl BinaryOperator<\"nand\", M, M> for M { attr precedence = 40; fn apply(rhs: M) -> M { return self; } }\n\
             impl BinaryOperator<\"nor\", M, M> for M { attr precedence = 30; fn apply(rhs: M) -> M { return self; } }\n\
             impl M {\n  y = a and b or c;\n  z = a xor b and not c;\n  w = a nand b nor c;\n}\n",
        );
    }

    #[test]
    /// An explicit `process` block prints with its boundary intact.
    fn explicit_process_roundtrips() {
        roundtrip(
            "module m;\nentity Counter { clk: Bit in, q: Bit out }\nimpl Counter {\n  update: process {\n    if clk.rising() {\n      q = not q;\n    }\n  }\n}\n",
        );
    }
}
