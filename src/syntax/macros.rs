//! Macro expansion (siox-paper/docs/language.md §3.30).
//!
//! A pass over every parsed module, before imports are desugared and names
//! resolved. It finds each `name!(…)` that names a user `macro` — declared in
//! the module, imported with `use`, or written as a path — picks the form
//! whose parameters the arguments match, substitutes the argument tokens into
//! the body, and parses the result where the call stood: an expression,
//! statements, implementation members or items. The result is expanded
//! again, so macros may invoke macros, up to [`RECURSION_LIMIT`] deep.
//! Finally the `macro` declarations and the imports naming only macros are
//! removed, so later stages never see a macro.
//!
//! Hygiene follows Rust's macros 2.0, at the definition site:
//!
//! - A name the body *declares* (`let`, `for`, a label, an item) is renamed
//!   `name#n`, fresh per expansion, so it neither captures nor is captured
//!   by a caller's name. A trait implementation's members keep their
//!   names: they name the trait's members, not new bindings.
//! - A free name in the body means what it means in the macro's module: when
//!   the macro is invoked from another module, it is qualified with the
//!   path of the item it names there.
//! - Names in the arguments are the caller's and are left alone.
//!
//! Each expansion is recorded with the [`DiagnosticSink`], and the body's
//! tokens carry its number in [`Span::expansion`]: two expansions of one
//! macro share the body's byte ranges but never a span, so stages that key
//! facts by span keep them apart, and a diagnostic names the invocations
//! that produced it.
//!
//! `assert!`, `warn!`, `print!` and `error!` are ordinary macros declared in
//! `core::macros` over the primitive `builtin # name(…)`, which the parser
//! reads as the bang call the compiler lowers. A primitive has no argument
//! tokens; only `core`'s macro bodies may write one, and it takes the
//! outermost invocation's span so a failure names the call site.

use crate::syntax::cfg::CfgSet;
use std::collections::{HashMap, HashSet};

use crate::diag::{codes, Applicability, Diagnostic, DiagnosticSink, Span};
use crate::syntax::ast::*;
use crate::syntax::item_names::{absolute, ItemNames};
use crate::syntax::lang_names::LangNames;
use crate::syntax::order;
use crate::syntax::parser::{FileOperators, Parser};
use crate::syntax::token::TokenKind;

/// How deep expansions may nest: rustc's default `recursion_limit`.
pub const RECURSION_LIMIT: usize = 128;

/// One macro call as it was expanded, for an editor's expansion view:
/// which macro, where it was called, and what the call became. A call
/// written inside a macro body is expanded too, and names the expansion it
/// came from, so a view can show expansion output apart from handwritten
/// source and walk nested expansions back to the call a user wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroExpansion {
    /// The macro, qualified by its module (`demo::twice`).
    pub name: String,
    /// The invoked form's name in its `macro` declaration.
    pub definition: Span,
    /// The whole `name!(..)` call. For a nested expansion this lies inside
    /// the parent macro's body.
    pub call: Span,
    /// The expansion this call was written in, as an index into the same
    /// list; `None` for a call in handwritten source.
    pub parent: Option<usize>,
    /// How many expansions enclose this one; 0 for handwritten source.
    pub depth: usize,
    /// The expansion as source, before any macro call it contains is itself
    /// expanded.
    pub text: String,
}

/// Expand every user macro in `modules`. Warnings that lint levels govern
/// (an unused macro import) are returned rather than emitted, because the
/// expansion's own `#[allow(..)]` directives are not in force yet.
pub fn expand(
    modules: &mut [Module],
    operators: &FileOperators,
    sink: &mut DiagnosticSink,
) -> Vec<Diagnostic> {
    let cfg = |_: &Module| CfgSet::default();
    let sources = crate::diag::SourceMap::default();
    expand_logged(modules, operators, &cfg, &sources, sink, &mut Vec::new())
}

/// [`expand`], also adding every expansion to `expansions`, in the order they are made.
pub fn expand_logged(
    modules: &mut [Module],
    operators: &FileOperators,
    cfg_of: &dyn Fn(&Module) -> CfgSet,
    sources: &crate::diag::SourceMap,
    sink: &mut DiagnosticSink,
    expansions: &mut Vec<MacroExpansion>,
) -> Vec<Diagnostic> {
    let mut open = Vec::new();
    let index = Index::new(modules);
    // Every diagnostic inside a body says which macro it belongs to.
    let mut bodies = Vec::new();
    for forms in index.macros.values() {
        for form in forms {
            if let (Some(first), Some(last)) = (form.body.first(), form.body.last()) {
                let body = first.span.to(last.span);
                sink.note_inside(body, format!("in an expansion of `{}!`", form.name.text));
                bodies.push((body, form_home(&index, form)));
            }
        }
    }
    let mut used = HashSet::new();
    let mut counter = 0;
    for module in modules.iter_mut() {
        let name = path_text(&module.path);
        let mut expander = Expander {
            index: &index,
            operators,
            cfg: std::rc::Rc::new(cfg_of(module)),
            sink: &mut *sink,
            source: sources.get(module.span.file).map_or("", |it| &it.text),
            item: module.span,
            reported: HashSet::new(),
            module: name,
            args: std::mem::take(&mut module.macro_args),
            lints: Vec::new(),
            counter: &mut counter,
            used: &mut used,
            trusted: HashSet::new(),
            site: None,
            bodies: &bodies,
            expansions: &mut *expansions,
            open: &mut open,
        };
        let items = std::mem::take(&mut module.items);
        module.items = expander.items(items, 0);
        module.macro_args = std::mem::take(&mut expander.args);
        module.lints.extend(std::mem::take(&mut expander.lints));
    }
    // The declarations, and imports that name nothing but macros.
    let mut warnings = Vec::new();
    for module in modules.iter_mut() {
        let here = path_text(&module.path);
        module.items.retain(|item| !matches!(item, Item::Macro(_)));
        let had_names: Vec<bool> = module
            .items
            .iter()
            .map(|item| {
                matches!(item, Item::Using(Using { kind: UsingKind::Import { names, .. }, .. })
                    if !names.is_empty())
            })
            .collect();
        for item in &mut module.items {
            let Item::Using(Using {
                is_pub,
                kind: UsingKind::Import { base, names },
                ..
            }) = item
            else {
                continue;
            };
            let base = absolute(&segments(base), &here);
            names.retain(|leaf| {
                if leaf.glob || leaf.name.text == "self" {
                    return true;
                }
                let mut full = base.clone();
                full.extend(leaf.via.iter().map(|v| v.text.clone()));
                full.push(leaf.name.text.clone());
                let (owner, name) = full.split_at(full.len() - 1);
                let owner = owner.join("::");
                let is_macro = index.export(&owner, &name[0], 0).is_some();
                if !is_macro || index.is_item(&owner, &name[0]) {
                    return true;
                }
                let binding = leaf.binding().text.clone();
                // As for any import, a `pub use` re-export is not linted.
                if !*is_pub && !used.contains(&(here.clone(), binding.clone())) {
                    warnings.push(
                        Diagnostic::warning(format!("unused import: `{binding}`"))
                            .with_code(codes::UNUSED_IMPORT)
                            .at(leaf.name.span)
                            .help("remove it"),
                    );
                }
                false
            });
        }
        // An import left with no names imported only macros.
        let mut had = had_names.into_iter();
        module.items.retain(|item| {
            let had = had.next().unwrap_or(false);
            !(had
                && matches!(item, Item::Using(Using { kind: UsingKind::Import { names, .. }, .. })
                    if names.is_empty()))
        });
    }
    crate::syntax::imports::name_patterns(modules, sink);
    crate::syntax::locals::resolve(modules, sources, sink);
    warnings
}

/// What every module declares and imports, for finding macros and for
/// resolving a macro body's free names where the macro is declared.
#[derive(Default)]
struct Index {
    /// Every loaded module's path.
    modules: HashSet<String>,
    /// `(module, name)` -> the macro's forms, in declaration order.
    macros: HashMap<(String, String), Vec<MacroDecl>>,
    /// Module -> names of its other items.
    items: HashMap<String, HashSet<String>>,
    /// Module -> its imports.
    imports: HashMap<String, Imports>,
}

/// One module's imports.
#[derive(Default)]
struct Imports {
    /// Binding -> (full path, `pub`) for each imported item.
    leaves: HashMap<String, (Vec<String>, bool)>,
    /// Binding -> module path for each imported module.
    modules: HashMap<String, Vec<String>>,
    /// Each glob's module, and whether it is `pub`.
    globs: Vec<(String, bool)>,
    /// Where each binding, or glob's module with `::*`, is written: the name
    /// and the whole `use`.
    sites: HashMap<String, (Span, Span)>,
}

impl Index {
    fn new(modules: &[Module]) -> Self {
        let mut index = Index {
            modules: modules.iter().map(|m| path_text(&m.path)).collect(),
            ..Index::default()
        };
        for module in modules {
            let here = path_text(&module.path);
            let mut imports = Imports::default();
            for item in &module.items {
                match item {
                    Item::Macro(m) => index
                        .macros
                        .entry((here.clone(), m.name.text.clone()))
                        .or_default()
                        .push(m.clone()),
                    Item::Using(Using {
                        is_pub,
                        kind: UsingKind::Import { base, names },
                        span,
                    }) => {
                        let base = absolute(&segments(base), &here);
                        for leaf in names {
                            let mut full = base.clone();
                            full.extend(leaf.via.iter().map(|v| v.text.clone()));
                            let binding = match leaf.glob {
                                true => format!("{}::*", full.join("::")),
                                false => leaf.binding().text.clone(),
                            };
                            let site = (leaf.binding().span, *span);
                            imports.sites.entry(binding).or_insert(site);
                            if leaf.glob {
                                imports.globs.push((full.join("::"), *is_pub));
                                continue;
                            }
                            if leaf.name.text == "self" {
                                let binding = leaf.local.as_ref().map_or_else(
                                    || full.last().cloned().unwrap_or_default(),
                                    |l| l.text.clone(),
                                );
                                imports.modules.insert(binding, full);
                                continue;
                            }
                            full.push(leaf.name.text.clone());
                            let binding = leaf.binding().text.clone();
                            if index.modules.contains(&full.join("::")) {
                                imports.modules.insert(binding.clone(), full.clone());
                            }
                            imports.leaves.insert(binding, (full, *is_pub));
                        }
                    }
                    Item::ExternBlock { fns, .. } => {
                        let names = fns.iter().map(|function| function.name.text.clone());
                        let items = index.items.entry(here.clone()).or_default();
                        items.extend(names);
                    }
                    other => {
                        if let Some(name) = item_name(other) {
                            index.items.entry(here.clone()).or_default().insert(name);
                        }
                    }
                }
            }
            index.imports.insert(here, imports);
        }
        index
    }

    /// Whether `module` declares an item (not a macro) called `name`.
    fn is_item(&self, module: &str, name: &str) -> bool {
        self.items
            .get(module)
            .is_some_and(|names| names.contains(name))
    }

    /// The macro `module::name` is, following `pub use` re-exports and
    /// globs: its declaring module and name. Private macros are found too;
    /// the caller checks visibility.
    fn export(&self, module: &str, name: &str, depth: usize) -> Option<(String, String)> {
        if depth > 16 {
            return None;
        }
        let key = (module.to_string(), name.to_string());
        if self.macros.contains_key(&key) {
            return Some(key);
        }
        let imports = self.imports.get(module)?;
        if let Some((full, _)) = imports.leaves.get(name) {
            let (owner, leaf) = full.split_at(full.len() - 1);
            if let Some(found) = self.export(&owner.join("::"), &leaf[0], depth + 1) {
                return Some(found);
            }
        }
        imports
            .globs
            .iter()
            .find_map(|(glob, _)| self.export(glob, name, depth + 1))
    }

    /// Whether every form of the macro is private.
    fn is_private(&self, key: &(String, String)) -> bool {
        self.macros
            .get(key)
            .is_some_and(|forms| forms.iter().all(|m| !m.is_pub))
    }
}

/// Where an invocation stands, which decides what its expansion must be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    /// One expression.
    Expr,
    /// Statements; `true` inside a process or function body.
    Stmts(bool),
    /// Implementation members.
    Members,
    /// Module items.
    Items,
}

/// The expansion of one invocation, parsed.
enum Expansion {
    Expr(Expr),
    Stmts(Vec<Stmt>),
    Members(Vec<ImplItem>),
    Items(Vec<Item>),
}

/// Expands the macros of one module.
struct Expander<'a> {
    index: &'a Index,
    operators: &'a FileOperators,
    /// The `#[cfg]`/`cfg!` options expansions are parsed under.
    cfg: std::rc::Rc<CfgSet>,
    sink: &'a mut DiagnosticSink,
    /// The module being expanded, and its source.
    module: String,
    source: &'a str,
    /// Its item being expanded.
    item: Span,
    /// The macros and imports reported to stand below their use.
    reported: HashSet<Span>,
    /// Its macro calls' argument tokens, including the expansions' own.
    args: MacroArgTable,
    /// Lint directives the expansions wrote.
    lints: Vec<crate::diag::lints::LintDirective>,
    /// Fresh hygiene marks, shared by every module.
    counter: &'a mut usize,
    /// `(module, binding)` of each macro import some call went through.
    used: &'a mut HashSet<(String, String)>,
    /// Macro names a body wrote and this pass qualified: they may name a
    /// private macro of the body's own module.
    trusted: HashSet<Span>,
    /// The outermost invocation being expanded, where a built-in macro
    /// written in a body reports its location.
    site: Option<Span>,
    /// Every macro body's extent.
    bodies: &'a [(Span, bool)],
    /// The expansions made so far, for [`expand_logged`].
    expansions: &'a mut Vec<MacroExpansion>,
    /// The expansions enclosing the current one, innermost last.
    open: &'a mut Vec<usize>,
}

impl Expander<'_> {
    // --- finding the macro ---------------------------------------------------

    /// The macro a call's callee names, if it is a user macro.
    fn find(&mut self, path: &Path) -> Option<(String, String)> {
        let index = self.index;
        let written = segments(path);
        let abs = absolute(&written, &self.module);
        let imports = index.imports.get(&self.module);
        if let [name] = &abs[..] {
            if self
                .index
                .macros
                .contains_key(&(self.module.clone(), name.clone()))
            {
                return Some((self.module.clone(), name.clone()));
            }
            if let Some((full, _)) = imports.and_then(|i| i.leaves.get(name)) {
                let (owner, leaf) = full.split_at(full.len() - 1);
                let found = self.index.export(&owner.join("::"), &leaf[0], 0)?;
                self.used.insert((self.module.clone(), name.clone()));
                self.check_import(name, name, path.span);
                self.check_visible(&found, &owner.join("::"), path.span);
                return Some(found);
            }
            let glob = imports.and_then(|imports| {
                imports
                    .globs
                    .iter()
                    .find_map(|(glob, _)| Some((index.export(glob, name, 0)?, glob)))
            });
            if let Some((found, glob)) = glob {
                self.check_import(name, &format!("{glob}::*"), path.span);
                return Some(found);
            }
            // Beneath everything, the preludes: `assert!` and the other
            // built-in macros are `core`'s.
            return ["core::prelude", "std::prelude"]
                .iter()
                .find_map(|prelude| index.export(prelude, name, 0));
        }
        let (owner, name) = abs.split_at(abs.len() - 1);
        let mut owner = owner.to_vec();
        if let Some(module) = imports.and_then(|i| i.modules.get(&owner[0])) {
            owner.splice(..1, module.iter().cloned());
        }
        let owner = owner.join("::");
        let found = self.index.export(&owner, &name[0], 0)?;
        let last = path.segments.last().map_or(path.span, |s| s.span);
        self.check_visible(&found, &owner, last);
        Some(found)
    }

    /// Report a macro `name` used above the import at `site`.
    fn check_import(&mut self, name: &str, site: &str, at: Span) {
        let sites = self.index.imports.get(&self.module).map(|it| &it.sites);
        if let Some(&(declared, whole)) = sites.and_then(|it| it.get(site)) {
            self.check_order(name, at, declared, whole);
        }
    }

    /// Report a macro used at `at`, in this module's source, above its
    /// declaration there. What a macro expands to stands where it was called.
    fn check_order(&mut self, name: &str, at: Span, declared: Span, whole: Span) {
        let is_above = whole.start <= self.item.start;
        if at.file != whole.file || is_above || !self.reported.insert(declared) {
            return;
        }
        let edits = order::move_above(self.source, &[whole], self.item);
        self.sink.emit(
            order::unknown("macro", name, at, declared)
                .help(order::DECLARE_ABOVE)
                .suggest_edits(edits.unwrap_or_default(), Applicability::MachineApplicable),
        );
    }

    /// Report a private macro used from another module, unless the use was
    /// written inside a macro of the macro's own module.
    fn check_visible(&mut self, found: &(String, String), via: &str, span: Span) {
        if found.0 != self.module
            && via != self.module
            && !self.trusted.contains(&span)
            && self.index.is_private(found)
        {
            self.sink.emit(
                Diagnostic::error(format!("macro `{}` is private", found.1))
                    .with_code(codes::PRIVATE_IMPORT)
                    .at(span)
                    .help("mark it `pub macro` to use it from another module"),
            );
        }
    }

    // --- expanding one call --------------------------------------------------

    /// Expand the call at `span` to macro `key`, parsed for `position`.
    /// `None` after an error was reported.
    fn expand(
        &mut self,
        key: &(String, String),
        span: Span,
        position: Position,
        depth: usize,
    ) -> Option<Expansion> {
        let name = &key.1;
        if depth >= RECURSION_LIMIT {
            self.sink.emit(
                Diagnostic::error(format!(
                    "macro expansion limit exceeded while expanding `{name}!`"
                ))
                .with_code(codes::MACRO_EXPANSION)
                .at(span)
                .note(format!("expansions nest at most {RECURSION_LIMIT} deep")),
            );
            return None;
        }
        let call = self.take_args(span)?;
        let args = split_args(&call.tokens);
        let index = self.index;
        let forms = &index.macros[key];
        let form = forms.iter().find(|form| {
            let variadic = form.params.last().is_some_and(|p| p.variadic);
            let fixed = form.params.len() - usize::from(variadic);
            let count_fits = if variadic {
                args.len() >= fixed
            } else {
                args.len() == fixed
            };
            count_fits
                && args.iter().enumerate().all(|(i, arg)| {
                    let param = &form.params[i.min(form.params.len() - 1)];
                    let mut scratch = DiagnosticSink::new();
                    let mut parser = Parser::from_macro_tokens(
                        arg,
                        &mut scratch,
                        Some(self.operators),
                        false,
                        span,
                    );
                    parser.share_cfg(&self.cfg);
                    parser.is_fragment(param.kind)
                })
        });
        let Some(form) = form.cloned() else {
            let shapes = forms
                .iter()
                .map(|form| {
                    let params = form
                        .params
                        .iter()
                        .map(|p| {
                            let many = if p.variadic { "..." } else { "" };
                            format!("${}: {}{many}", p.name.text, p.kind.name())
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("`{name}!({params})`")
                })
                .collect::<Vec<_>>()
                .join(", ");
            self.sink.emit(
                Diagnostic::error(format!("no form of `{name}!` accepts these arguments"))
                    .with_code(codes::MACRO_EXPANSION)
                    .at(span)
                    .help(format!("it takes {shapes}")),
            );
            return None;
        };
        if key.0 == self.module {
            self.check_order(name, span, form.name.span, form.span);
        }
        let tokens = self.substitute(&form, &args, &key.0, span)?;

        let mut scratch = DiagnosticSink::new();
        let mut parser = Parser::from_macro_tokens(
            &tokens,
            &mut scratch,
            Some(self.operators),
            matches!(position, Position::Stmts(true)),
            span,
        );
        parser.share_cfg(&self.cfg);
        let expansion = match position {
            Position::Expr => Expansion::Expr(parser.expansion_expr()),
            Position::Stmts(_) => Expansion::Stmts(parser.expansion_stmts()),
            Position::Members => Expansion::Members(parser.expansion_impl_items()),
            Position::Items => Expansion::Items(parser.expansion_items()),
        };
        merge_macro_args(&mut self.args, parser.take_macro_args());
        self.lints.extend(parser.take_lints());
        // Expansion is depth-first, so the enclosing expansion is the last
        // one opened at a lesser depth.
        self.open.truncate(depth);
        let text = crate::syntax::pretty::with_macro_args(&self.args, || match &expansion {
            Expansion::Expr(expression) => crate::syntax::pretty::expr_string(expression),
            Expansion::Stmts(stmts) => crate::syntax::pretty::print_stmts(stmts),
            Expansion::Members(members) => crate::syntax::pretty::print_impl_items(members),
            Expansion::Items(items) => crate::syntax::pretty::print_items(items),
        });
        self.expansions.push(MacroExpansion {
            name: format!("{}::{}", key.0, key.1),
            definition: form.name.span,
            call: span,
            parent: self.open.last().copied(),
            depth,
            text,
        });
        self.open.push(self.expansions.len() - 1);
        for diagnostic in scratch.diagnostics() {
            self.sink.emit(
                diagnostic
                    .clone()
                    .note(format!("in an expansion of `{name}!`")),
            );
        }
        Some(expansion)
    }

    /// The body with arguments substituted, repetitions unrolled, hygiene
    /// applied, and free names qualified for the declaring module.
    fn substitute(
        &mut self,
        form: &MacroDecl,
        args: &[Vec<MacroToken>],
        home: &str,
        call: Span,
    ) -> Option<Vec<MacroToken>> {
        let variadic = form.params.last().is_some_and(|p| p.variadic);
        let fixed = form.params.len() - usize::from(variadic);
        let mut bindings = HashMap::new();
        for (i, param) in form.params.iter().enumerate() {
            let values: Vec<&[MacroToken]> = if param.variadic {
                args[fixed..].iter().map(Vec::as_slice).collect()
            } else {
                vec![args[i].as_slice()]
            };
            bindings.insert(
                param.name.text.clone(),
                Binding {
                    kind: param.kind,
                    values,
                },
            );
        }
        // Tokens with whether they come from the body.
        let mut out: Vec<(MacroToken, bool)> = Vec::new();
        if !self.unroll(&form.body, &bindings, &form.name.text, call, &mut out) {
            return None;
        }
        // The body's tokens are this expansion's: what they become is told
        // apart from every other expansion of the macro, though the spans'
        // byte ranges coincide. Arguments keep their caller's.
        let id = self.sink.record_expansion(call, &form.name.text);
        debug_assert_eq!(id as usize, self.expansions.len() + 1);
        for (token, from_body) in &mut out {
            if *from_body {
                token.span.expansion = id;
            }
        }
        self.hygiene(&mut out);
        Some(self.qualify(out, home))
    }

    /// Substitute `body` into `out`: `$x`, `$xs::length`, and
    /// `for macro $x in $xs [join T] { … }`. `false` after an error.
    fn unroll(
        &mut self,
        body: &[MacroToken],
        bindings: &HashMap<String, Binding<'_>>,
        macro_name: &str,
        call: Span,
        out: &mut Vec<(MacroToken, bool)>,
    ) -> bool {
        use TokenKind as K;
        let mut ok = true;
        let mut i = 0;
        while i < body.len() {
            let token = &body[i];
            if token.kind == K::For && body.get(i + 1).is_some_and(|t| t.kind == K::Macro) {
                match self.repetition(body, i, bindings, macro_name, call, out) {
                    Some(next) => i = next,
                    None => return false,
                }
                continue;
            }
            if token.kind != K::Dollar {
                out.push((token.clone(), true));
                i += 1;
                continue;
            }
            let Some(name) = body.get(i + 1).filter(|t| t.kind == K::Ident) else {
                self.sink.emit(
                    Diagnostic::error("expected a parameter name after `$`")
                        .with_code(codes::MACRO_EXPANSION)
                        .at(token.span),
                );
                ok = false;
                i += 1;
                continue;
            };
            i += 2;
            let Some(binding) = bindings.get(&name.text) else {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "`${}` is not a parameter of `{macro_name}!`",
                        name.text
                    ))
                    .with_code(codes::MACRO_EXPANSION)
                    .at(name.span),
                );
                ok = false;
                continue;
            };
            // `$xs::length`: how many arguments.
            if body
                .get(i)
                .is_some_and(|t| matches!(t.kind, K::ColonColon | K::Tick))
                && body.get(i + 1).is_some_and(|t| t.text == "length")
            {
                if body[i].kind == K::Tick {
                    crate::syntax::parser::report_retired_attribute(self.sink, body[i].span);
                }
                // Body tokens: the count is this expansion's own.
                out.push((
                    punct(K::Int, &binding.values.len().to_string(), name.span),
                    true,
                ));
                i += 2;
                continue;
            }
            for (n, value) in binding.values.iter().enumerate() {
                if n > 0 {
                    out.push((punct(K::Comma, ",", name.span), true));
                }
                push_argument(binding.kind, value, call, out);
            }
        }
        ok
    }

    /// Unroll the `for macro` at `body[at]`; the index after it.
    fn repetition(
        &mut self,
        body: &[MacroToken],
        at: usize,
        bindings: &HashMap<String, Binding<'_>>,
        macro_name: &str,
        call: Span,
        out: &mut Vec<(MacroToken, bool)>,
    ) -> Option<usize> {
        use TokenKind as K;
        let kind = |i: usize| body.get(at + i).map(|t| &t.kind);
        let text = |i: usize| body.get(at + i).map_or("", |t| t.text.as_str());
        let shaped = kind(2) == Some(&K::Dollar)
            && kind(3) == Some(&K::Ident)
            && kind(4) == Some(&K::In)
            && kind(5) == Some(&K::Dollar)
            && kind(6) == Some(&K::Ident);
        let joined = shaped && text(7) == "join" && kind(8).is_some();
        let open = if joined { at + 9 } else { at + 7 };
        let close = shaped
            .then(|| body.get(open).filter(|t| t.kind == K::LBrace))
            .flatten()
            .and_then(|_| matching_close(body, open));
        let Some(close) = close else {
            self.sink.emit(
                Diagnostic::error("expected `for macro $x in $xs { … }`")
                    .with_code(codes::MACRO_EXPANSION)
                    .at(body[at].span)
                    .help(
                        "a separator goes before the braces: `for macro $x in $xs join + { $x }`",
                    ),
            );
            return None;
        };
        let item = text(3).to_string();
        let list = text(6);
        let Some(source) = bindings.get(list) else {
            self.sink.emit(
                Diagnostic::error(format!("`${list}` is not a parameter of `{macro_name}!`"))
                    .with_code(codes::MACRO_EXPANSION)
                    .at(body[at + 6].span),
            );
            return None;
        };
        let separator = joined.then(|| body[at + 8].clone());
        let inner = &body[open + 1..close];
        for (n, value) in source.values.iter().enumerate() {
            if n > 0 {
                if let Some(separator) = &separator {
                    out.push((separator.clone(), true));
                }
            }
            let mut scope = bindings.clone();
            scope.insert(
                item.clone(),
                Binding {
                    kind: source.kind,
                    values: vec![value],
                },
            );
            if !self.unroll(inner, &scope, macro_name, call, out) {
                return None;
            }
        }
        Some(close + 1)
    }

    /// Rename every name the body declares, everywhere the body uses it.
    fn hygiene(&mut self, tokens: &mut [(MacroToken, bool)]) {
        use TokenKind as K;
        let implemented = trait_member_names(tokens);
        let mut declared = HashSet::new();
        for i in 0..tokens.len() {
            let (token, from_body) = &tokens[i];
            if !from_body || token.kind != K::Ident || implemented.contains(&i) {
                continue;
            }
            let after_keyword = i > 0
                && matches!(
                    tokens[i - 1].0.kind,
                    K::Let
                        | K::For
                        | K::Fn
                        | K::Struct
                        | K::Enum
                        | K::Entity
                        | K::Const
                        | K::Type
                        | K::Trait
                        | K::View
                );
            let label = tokens.get(i + 1).is_some_and(|t| t.0.kind == K::Colon)
                && tokens
                    .get(i + 2)
                    .is_some_and(|t| matches!(t.0.kind, K::Process | K::For | K::If));
            if after_keyword || label {
                declared.insert(token.text.clone());
            }
        }
        if declared.is_empty() {
            return;
        }
        *self.counter += 1;
        let mark = *self.counter;
        for i in 0..tokens.len() {
            let member = i > 0 && matches!(tokens[i - 1].0.kind, K::Dot | K::ColonColon | K::Tick);
            // `Cell<W = 8>`: a named generic argument's key names the
            // declaration's parameter, never the macro's own `W` (#428).
            let argument_key = i > 0
                && matches!(tokens[i - 1].0.kind, K::Lt | K::Comma)
                && tokens.get(i + 1).is_some_and(|t| t.0.kind == K::Eq);
            let member = member || argument_key || implemented.contains(&i);
            let (token, from_body) = &mut tokens[i];
            if *from_body && token.kind == K::Ident && !member && declared.contains(&token.text) {
                token.text = format!("{}#{mark}", token.text);
            }
        }
    }

    /// Qualify the body's free names with what they name in `home`, the
    /// declaring module, when the call is in another module.
    fn qualify(&mut self, tokens: Vec<(MacroToken, bool)>, home: &str) -> Vec<MacroToken> {
        use TokenKind as K;
        if home == self.module {
            return tokens.into_iter().map(|(t, _)| t).collect();
        }
        let index = self.index;
        let imports = index.imports.get(home);
        let mut out = Vec::with_capacity(tokens.len());
        for i in 0..tokens.len() {
            let (token, from_body) = &tokens[i];
            let head = *from_body
                && token.kind == K::Ident
                && !token.text.contains('#')
                && (i == 0
                    || !matches!(
                        tokens[i - 1].0.kind,
                        K::Dot | K::ColonColon | K::Tick | K::Dollar
                    ));
            let next = tokens.get(i + 1).map(|t| &t.0.kind);
            let target: Option<Vec<String>> = if !head {
                None
            } else if next == Some(&K::ColonColon) {
                // A module alias of the declaring module.
                imports.and_then(|i| i.modules.get(&token.text)).cloned()
            } else if next == Some(&K::Bang) {
                // A macro: found from the declaring module, which may use
                // its own private macros.
                let found = index.export(home, &token.text, 0);
                if found.is_some() {
                    self.trusted.insert(token.span);
                }
                found.map(|(module, name)| path_of(&module, &name))
            } else if self.index.is_item(home, &token.text) {
                Some(path_of(home, &token.text))
            } else {
                imports
                    .and_then(|i| i.leaves.get(&token.text))
                    .map(|(full, _)| full.clone())
            };
            let Some(target) = target else {
                out.push(token.clone());
                continue;
            };
            let at = Span {
                end: token.span.start,
                ..token.span
            };
            let (last, qualifiers) = target.split_last().expect("a path has a segment");
            for segment in qualifiers {
                out.push(ident_token(segment, at));
                out.push(punct(K::ColonColon, "::", at));
            }
            out.push(MacroToken {
                text: last.clone(),
                ..token.clone()
            });
        }
        out
    }

    // --- walking -------------------------------------------------------------

    /// The user macro a bang call names.
    /// `cfg!(predicate)` becomes the predicate's `Bool`, as rustc expands it.
    /// Out of line and in place, so the recursive [`Self::expr`] frame,
    /// which nested expansions stack, does not grow.
    #[inline(never)]
    fn expand_cfg(&mut self, expression: &mut Expr) -> bool {
        let Expr::Call {
            callee,
            bang: true,
            span,
            ..
        } = expression
        else {
            return false;
        };
        let span = *span;
        let is_cfg = matches!(callee.as_ref(), Expr::Path(path)
            if path.segments.len() == 1 && path.segments[0].text == "cfg");
        if !is_cfg {
            return false;
        }
        let Some(args) = self.take_args(span) else {
            return false;
        };
        let mut parser = Parser::from_macro_tokens(
            &args.tokens,
            &mut *self.sink,
            Some(self.operators),
            false,
            span,
        );
        parser.share_cfg(&self.cfg);
        let value = parser.cfg_predicate_value();
        // Use the ordinary literal marker so neither a visible `Bool` nor
        // the name of the registered provider can affect cfg expansion.
        *expression = Expr::Path(Path::boolean_literal(
            if value { "true" } else { "false" }.to_owned(),
            span,
        ));
        true
    }

    fn user_call(&mut self, expr: &Expr) -> Option<((String, String), Span)> {
        let Expr::Call {
            callee,
            bang: true,
            span,
            ..
        } = expr
        else {
            return None;
        };
        let Expr::Path(path) = callee.as_ref() else {
            return None;
        };
        // A bang call without argument tokens is a `builtin #` primitive,
        // never a macro invocation.
        if !self.has_args(*span) {
            return None;
        }
        self.find(path).map(|key| (key, *span))
    }

    fn items(&mut self, items: Vec<Item>, depth: usize) -> Vec<Item> {
        let mut out = Vec::with_capacity(items.len());
        for mut item in items {
            if depth == 0 {
                self.item = crate::syntax::pretty::item_span(&item);
            }
            match &mut item {
                Item::MacroCall { path, span } => {
                    let span = *span;
                    match self.find(path) {
                        Some(key) => {
                            if let Some(Expansion::Items(expanded)) =
                                self.expand(&key, span, Position::Items, depth)
                            {
                                for generated in &expanded {
                                    if let Item::Macro(m) = generated {
                                        self.sink.emit(
                                            Diagnostic::error(
                                                "a macro expansion cannot declare a macro",
                                            )
                                            .with_code(codes::MACRO_EXPANSION)
                                            .at(m.name.span)
                                            .note(format!("while expanding `{}!`", key.1)),
                                        );
                                    }
                                }
                                let expanded = expanded
                                    .into_iter()
                                    .filter(|item| !matches!(item, Item::Macro(_)))
                                    .collect();
                                let outer = self.enter(span);
                                out.extend(self.items(expanded, depth + 1));
                                self.site = outer;
                            }
                        }
                        None => self.unknown(path),
                    }
                    continue;
                }
                Item::Fn(f) => self.fn_body(f, depth),
                Item::Const(c) => self.expr(&mut c.value, depth),
                Item::Impl(implementation) => {
                    let members = std::mem::take(&mut implementation.items);
                    implementation.items = self.members(members, depth);
                }
                Item::AttrBinding(b) => self.expr(&mut b.value, depth),
                _ => {}
            }
            out.push(item);
        }
        out
    }

    fn members(&mut self, members: Vec<ImplItem>, depth: usize) -> Vec<ImplItem> {
        let mut out = Vec::with_capacity(members.len());
        for mut member in members {
            if let ImplItem::Stmt(Stmt::Expr(call)) = &member {
                if let Some((key, span)) = self.user_call(call) {
                    if let Some(Expansion::Members(expanded)) =
                        self.expand(&key, span, Position::Members, depth)
                    {
                        let outer = self.enter(span);
                        out.extend(self.members(expanded, depth + 1));
                        self.site = outer;
                    }
                    continue;
                }
            }
            match &mut member {
                ImplItem::Type { .. } => {}
                ImplItem::Const(c) => self.expr(&mut c.value, depth),
                ImplItem::Let(l) => {
                    if let Some(value) = &mut l.value {
                        self.expr(value, depth);
                    }
                }
                ImplItem::Fn(f) => self.fn_body(f, depth),
                ImplItem::Process(p) => self.block(&mut p.body, true, depth),
                ImplItem::Stmt(s) => self.stmt(s, false, depth),
                ImplItem::AttrBinding(b) => self.expr(&mut b.value, depth),
                ImplItem::Attr(a) => {
                    if let Some(value) = &mut a.default {
                        self.expr(value, depth);
                    }
                }
                ImplItem::ModeField { .. } => {}
                // A scoped block's members expand like the root's.
                ImplItem::Block(block) => {
                    let items = std::mem::take(&mut block.items);
                    block.items = self.members(items, depth);
                }
            }
            out.push(member);
        }
        out
    }

    fn fn_body(&mut self, f: &mut FnDecl, depth: usize) {
        if let Some(body) = &mut f.body {
            self.block(body, true, depth);
        }
    }

    fn block(&mut self, block: &mut Block, sequential: bool, depth: usize) {
        let stmts = std::mem::take(&mut block.stmts);
        block.stmts = self.stmts(stmts, sequential, depth);
    }

    fn stmts(&mut self, stmts: Vec<Stmt>, sequential: bool, depth: usize) -> Vec<Stmt> {
        let mut out = Vec::with_capacity(stmts.len());
        for mut statement in stmts {
            if let Stmt::Expr(call) = &statement {
                if let Some((key, span)) = self.user_call(call) {
                    if let Some(Expansion::Stmts(expanded)) =
                        self.expand(&key, span, Position::Stmts(sequential), depth)
                    {
                        let outer = self.enter(span);
                        out.extend(self.stmts(expanded, sequential, depth + 1));
                        self.site = outer;
                    }
                    continue;
                }
            }
            self.stmt(&mut statement, sequential, depth);
            out.push(statement);
        }
        out
    }

    fn stmt(&mut self, statement: &mut Stmt, sequential: bool, depth: usize) {
        match statement {
            Stmt::Process(p) => self.block(&mut p.body, true, depth),
            Stmt::Let(l) => {
                if let Some(value) = &mut l.value {
                    self.expr(value, depth);
                }
            }
            Stmt::Use(_) => {}
            Stmt::Assign {
                target,
                value,
                after,
                ..
            } => {
                self.expr(target, depth);
                self.expr(value, depth);
                if let Some(after) = after {
                    self.expr(after, depth);
                }
            }
            Stmt::If(iff) => self.if_stmt(iff, sequential, depth),
            Stmt::Match(m) => {
                self.expr(&mut m.scrutinee, depth);
                for arm in &mut m.arms {
                    self.block(&mut arm.body, sequential, depth);
                }
            }
            Stmt::For {
                range: cond, body, ..
            }
            | Stmt::While { cond, body, .. } => {
                self.expr(cond, depth);
                self.block(body, sequential, depth);
            }
            Stmt::Expr(e) => self.expr(e, depth),
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.expr(value, depth);
                }
            }
        }
    }

    fn if_stmt(&mut self, iff: &mut IfStmt, sequential: bool, depth: usize) {
        self.expr(&mut iff.cond, depth);
        self.block(&mut iff.then, sequential, depth);
        match iff.else_.as_deref_mut() {
            Some(ElseBranch::Block(b)) => self.block(b, sequential, depth),
            Some(ElseBranch::If(inner)) => self.if_stmt(inner, sequential, depth),
            None => {}
        }
    }

    fn expr(&mut self, expression: &mut Expr, depth: usize) {
        if self.expand_cfg(expression) {
            return;
        }
        if let Some((key, span)) = self.user_call(expression) {
            if let Some(Expansion::Expr(mut expanded)) =
                self.expand(&key, span, Position::Expr, depth)
            {
                let outer = self.enter(span);
                self.expr(&mut expanded, depth + 1);
                self.site = outer;
                *expression = expanded;
            }
            return;
        }
        match expression {
            Expr::Int { .. }
            | Expr::SuffixLit { .. }
            | Expr::BitStrLit { .. }
            | Expr::CharLit { .. }
            | Expr::StrLit { .. }
            | Expr::Path(_) => {}
            Expr::Field { base, .. } | Expr::SysAttr { base, .. } => self.expr(base, depth),
            Expr::Index { base, index, .. } => {
                self.expr(base, depth);
                self.expr(index, depth);
            }
            Expr::Range { lo, hi, .. } => {
                self.expr(lo, depth);
                self.expr(hi, depth);
            }
            Expr::PartialRange { lo, hi, .. } => {
                for bound in [lo, hi].into_iter().flatten() {
                    self.expr(bound, depth);
                }
            }
            Expr::Unary { rhs, .. } => self.expr(rhs, depth),
            Expr::Binary { lhs, rhs, .. } => {
                self.expr(lhs, depth);
                self.expr(rhs, depth);
            }
            Expr::IfExpr {
                cond, then, els, ..
            } => {
                self.expr(cond, depth);
                self.expr(then, depth);
                self.expr(els, depth);
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.expr(scrutinee, depth);
                for arm in arms {
                    self.block(&mut arm.body, true, depth);
                }
            }
            Expr::Call {
                callee,
                args,
                bang,
                span,
                ..
            } => {
                if *bang {
                    let builtin = is_builtin_macro(callee);
                    match self.take_args(*span) {
                        // `builtin # …`: a bang call with no argument tokens.
                        // Only `core`'s macro bodies may write it, and it
                        // reports where the outermost invocation is, as
                        // Rust's `line!()` does.
                        None => {
                            if self.body_of(*span) != Some(true) {
                                self.sink.emit(
                                    Diagnostic::error("`builtin #` is reserved to `core`'s macros")
                                        .with_code(codes::MACRO_EXPANSION)
                                        .at(*span)
                                        .help("call the macro `core` declares over it, such as `assert!`"),
                                );
                            }
                            if let Some(site) = self.site {
                                if builtin {
                                    *span = site;
                                }
                            }
                        }
                        // A `name!` no macro claims.
                        Some(call) => {
                            if let Expr::Path(path) = callee.as_ref() {
                                if !builtin || !call.parsed {
                                    let path = path.clone();
                                    self.unknown(&path);
                                }
                            }
                        }
                    }
                }
                self.expr(callee, depth);
                for arg in args.iter_mut() {
                    self.expr(arg, depth);
                }
                // `builtin # concat("text: ", $message)`: one literal, where
                // the message is written. Anything but a literal is left as
                // it is, for the check of the macro it is given to.
                let joined =
                    *bang && matches!(callee.as_ref(), Expr::Path(p) if p.is_name("concat"));
                if let (true, [Expr::StrLit { text: lead, .. }, message]) =
                    (joined, args.as_mut_slice())
                {
                    if let Expr::StrLit { text, .. } = message {
                        text.insert_str(0, lead);
                    }
                    *expression = message.clone();
                }
            }
            Expr::Construct { args, spread, .. } => {
                for arg in args {
                    if let Some(value) = &mut arg.value {
                        self.expr(value, depth);
                    }
                }
                if let Some(spread) = spread {
                    self.expr(spread, depth);
                }
            }
            Expr::Repeat { value, count, .. } => {
                self.expr(value, depth);
                self.expr(count, depth);
            }
            Expr::Concat { parts: items, .. }
            | Expr::Array { elems: items, .. }
            | Expr::Tuple { elems: items, .. } => {
                for item in items {
                    self.expr(item, depth);
                }
            }
        }
    }

    /// The next call's arguments at `span`, consumed.
    fn take_args(&mut self, span: Span) -> Option<MacroArgs> {
        let calls = self.args.get_mut(&span)?;
        (!calls.is_empty()).then(|| calls.remove(0))
    }

    /// Whether a call at `span` still has arguments waiting: a macro call
    /// rather than a `builtin #` primitive.
    fn has_args(&self, span: Span) -> bool {
        self.args.get(&span).is_some_and(|calls| !calls.is_empty())
    }

    /// Start walking an expansion of the call at `span`; the site to
    /// restore afterwards.
    fn enter(&mut self, span: Span) -> Option<Span> {
        let outer = self.site;
        self.site.get_or_insert(span);
        outer
    }

    /// Whether `span` lies in a macro body, and if so whether that macro is
    /// `core`'s.
    fn body_of(&self, span: Span) -> Option<bool> {
        self.bodies
            .iter()
            .find(|(b, _)| b.file == span.file && b.start <= span.start && span.end <= b.end)
            .map(|(_, core)| *core)
    }

    /// A call to a macro nobody declared.
    fn unknown(&mut self, path: &Path) {
        self.sink.emit(
            Diagnostic::error(format!("cannot find macro `{}!`", path_text(path)))
                .with_code(codes::UNKNOWN_NAME)
                .at(path.span)
                .help("declare it with `macro`, or import it with `use`"),
        );
    }
}

/// A call's arguments, split at top-level commas. A trailing comma is
/// allowed; no tokens are no arguments. A generic argument list in call or
/// construction position (`float<32, 23>(x)`, `ufixed<6, 2>::resize(x)`)
/// nests like a bracket, by the parser's own rule: a `<` after a name whose
/// matching `>` is followed by `(`, `{` or `::`. Any other `<` is a
/// comparison.
fn split_args(tokens: &[MacroToken]) -> Vec<Vec<MacroToken>> {
    use TokenKind as K;
    let mut generic_close = HashSet::new();
    let mut generic_open = HashSet::new();
    for open in 1..tokens.len() {
        if tokens[open].kind != K::Lt || tokens[open - 1].kind != K::Ident {
            continue;
        }
        let mut level = 0usize;
        for (close, token) in tokens.iter().enumerate().skip(open) {
            match token.kind {
                K::Lt => level += 1,
                K::Shl => level += 2,
                K::Gt | K::Shr => {
                    level = level.saturating_sub(if token.kind == K::Gt { 1 } else { 2 });
                    if level == 0 {
                        if tokens.get(close + 1).is_some_and(|next| {
                            matches!(next.kind, K::LParen | K::LBrace | K::ColonColon)
                        }) {
                            generic_open.insert(open);
                            generic_close.insert(close);
                        }
                        break;
                    }
                }
                K::Semi | K::LBrace | K::RBrace => break,
                _ => {}
            }
        }
    }
    let mut args = vec![Vec::new()];
    let mut depth = 0usize;
    for (position, token) in tokens.iter().enumerate() {
        if generic_open.contains(&position) {
            depth += 1;
        } else if generic_close.contains(&position) {
            depth = depth.saturating_sub(1);
        }
        match token.kind {
            K::LParen | K::LBracket | K::LBrace => depth += 1,
            K::RParen | K::RBracket | K::RBrace => depth = depth.saturating_sub(1),
            K::Comma if depth == 0 => {
                args.push(Vec::new());
                continue;
            }
            _ => {}
        }
        args.last_mut().expect("never empty").push(token.clone());
    }
    if args.last().is_some_and(Vec::is_empty) {
        args.pop();
    }
    args
}

/// The name an item declares, for the items a macro body may name.
fn item_name(item: &Item) -> Option<String> {
    Some(match item {
        Item::Const(c) => c.name.text.clone(),
        Item::Fn(f) => f.name.text.clone(),
        Item::Struct(s) => s.name.text.clone(),
        Item::View(v) => v.name.text.clone(),
        Item::Enum(e) => e.name.text.clone(),
        Item::Entity(e) => e.name.text.clone(),
        Item::Trait(t) => t.name.text.clone(),
        Item::AttrDecl(a) => a.name.text.clone(),
        Item::Using(Using {
            kind: UsingKind::Alias { name, .. },
            ..
        }) => name.text.clone(),
        _ => return None,
    })
}

/// A path's segments as text.
fn segments(path: &Path) -> Vec<String> {
    path.segments.iter().map(|s| s.text.clone()).collect()
}

/// `a::b` as text.
fn path_text(path: &Path) -> String {
    segments(path).join("::")
}

/// `module::name` as segments.
fn path_of(module: &str, name: &str) -> Vec<String> {
    module
        .split("::")
        .map(str::to_string)
        .chain([name.to_string()])
        .collect()
}

fn punct(kind: TokenKind, text: &str, span: Span) -> MacroToken {
    MacroToken {
        kind,
        span,
        text: text.to_string(),
    }
}

fn ident_token(text: &str, span: Span) -> MacroToken {
    punct(TokenKind::Ident, text, span)
}

/// What a macro parameter is bound to while its body is substituted.
#[derive(Clone)]
struct Binding<'t> {
    /// The parameter's fragment kind.
    kind: FragmentKind,
    /// The arguments: one, or for a `...` parameter any number.
    values: Vec<&'t [MacroToken]>,
}

/// Push one argument: an `expr` as one parenthesized operand.
fn push_argument(
    kind: FragmentKind,
    tokens: &[MacroToken],
    call: Span,
    out: &mut Vec<(MacroToken, bool)>,
) {
    if kind != FragmentKind::Expr {
        out.extend(tokens.iter().map(|t| (t.clone(), false)));
        return;
    }
    let first = tokens.first().map_or(call, |t| t.span);
    let last = tokens.last().map_or(call, |t| t.span);
    out.push((
        punct(
            TokenKind::LParen,
            "(",
            Span {
                end: first.start,
                ..first
            },
        ),
        false,
    ));
    out.extend(tokens.iter().map(|t| (t.clone(), false)));
    out.push((
        punct(
            TokenKind::RParen,
            ")",
            Span {
                start: last.end,
                ..last
            },
        ),
        false,
    ));
}

/// The indices of the names a trait implementation's members declare
/// (`impl Add<..> for T { fn add(..) }`): they name the trait's members, not
/// new bindings, so hygiene leaves them as written.
fn trait_member_names(tokens: &[(MacroToken, bool)]) -> HashSet<usize> {
    use TokenKind as K;
    let mut names = HashSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].0.kind != K::Impl {
            i += 1;
            continue;
        }
        let Some(open) = (i..tokens.len()).find(|&j| tokens[j].0.kind == K::LBrace) else {
            break;
        };
        let is_trait = tokens[i..open].iter().any(|t| t.0.kind == K::For);
        let mut depth = 0usize;
        i = open;
        while i < tokens.len() {
            match tokens[i].0.kind {
                K::LBrace => depth += 1,
                K::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                K::Fn | K::Type | K::Const
                    if is_trait
                        && depth == 1
                        && tokens.get(i + 1).is_some_and(|t| t.0.kind == K::Ident) =>
                {
                    names.insert(i + 1);
                }
                _ => {}
            }
            i += 1;
        }
    }
    names
}

/// The index of the delimiter closing the one at `open`.
fn matching_close(tokens: &[MacroToken], open: usize) -> Option<usize> {
    use TokenKind as K;
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            K::LParen | K::LBracket | K::LBrace => depth += 1,
            K::RParen | K::RBracket | K::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `form` is declared in `core`.
fn form_home(index: &Index, form: &MacroDecl) -> bool {
    index
        .macros
        .iter()
        .find(|(_, forms)| forms.iter().any(|f| f.span == form.span))
        .is_some_and(|((module, _), _)| module == "core" || module.starts_with("core::"))
}

/// `#[derive(Eq)]` / `#[derive(Ord)]` on a struct: the comparison impls a
/// user would write, field by field in declared order (`Ord`
/// lexicographically), appended to the struct's module (derive proposal).
/// Each is a source file of its own in `sources` (`<derive Eq for P>`), so
/// its spans are distinct and a diagnostic in it shows the generated code.
/// `gt`/`ge` and `ne` keep their trait defaults.
pub fn derive(
    modules: &mut [Module],
    operators: &FileOperators,
    sources: &mut crate::diag::SourceMap,
    sink: &mut DiagnosticSink,
) {
    let derives = |item: &Item| matches!(item, Item::Struct(s) if !s.derives.is_empty());
    if !(modules.iter().flat_map(|module| &module.items)).any(derives) {
        return;
    }
    let names = Names::new(modules);
    for module in modules.iter_mut() {
        let mut generated = Vec::new();
        let at = path_text(&module.path);
        for item in &module.items {
            let Item::Struct(declaration) = item else {
                continue;
            };
            for derive in &declaration.derives {
                let Some(text) = derive_text(declaration, derive, &at, &names, sink) else {
                    continue;
                };
                let name = format!("<derive {} for {}>", derive.text, declaration.name.text);
                let text = format!("module {};\n{text}\n", path_text(&module.path));
                let file = sources.add(name, text.clone());
                module.derived_files.push(file);
                let whole = Span::new(file, 0..u32::try_from(text.len()).unwrap_or(u32::MAX));
                sink.note_inside(
                    whole,
                    format!(
                        "in the `{}` impl that `#[derive({})]` writes for `{}`",
                        derive.text, derive.text, declaration.name.text
                    ),
                );
                generated.extend(
                    crate::syntax::parse_module_like(
                        file,
                        &text,
                        module.span.file,
                        operators,
                        sink,
                    )
                    .items,
                );
            }
        }
        module.items.extend(generated);
    }
}

/// What an array's bound or element may name, by module and name: another
/// module's constant, alias or enum of the same name is not meant.
struct Names {
    types: LangNames,
    /// What each module's constant names mean.
    values: ItemNames,
    /// An enum is never a packed family, so an array of one derives
    /// element-wise (#548), wherever the enum is declared: one imported or
    /// named by path (`std::numeric::[Overflow; 4]`) kept the conversion,
    /// which a plain array does not have (#613).
    enums: HashSet<(String, String)>,
    /// The types with an ordering of their own.
    ordered: HashSet<(String, String)>,
    /// A module constant (`[Bit; N]`) (#771).
    consts: HashMap<(String, String), Expr>,
    /// An alias (`[MyBit; 4]` of `type MyBit = Bit`) (#771).
    aliases: HashMap<(String, String), Type>,
}

impl Names {
    fn new(modules: &[Module]) -> Self {
        let mut names = Names {
            types: LangNames::new(modules),
            values: ItemNames::new(modules, |item| match item {
                Item::Const(constant) => Some(&constant.name),
                _ => None,
            }),
            enums: HashSet::new(),
            ordered: HashSet::new(),
            consts: HashMap::new(),
            aliases: HashMap::new(),
        };
        for module in modules {
            let at = path_text(&module.path);
            let key = |name: &Ident| (at.clone(), name.text.clone());
            for item in &module.items {
                match item {
                    Item::Enum(declaration) => {
                        names.enums.insert(key(&declaration.name));
                    }
                    Item::Const(constant) => {
                        let value = constant.value.clone();
                        names.consts.insert(key(&constant.name), value);
                    }
                    Item::Using(Using {
                        kind: UsingKind::Alias { name, ty, .. },
                        ..
                    }) => {
                        names.aliases.insert(key(name), ty.clone());
                    }
                    Item::Impl(implementation) => {
                        let trait_ = implementation.trait_.as_ref();
                        if let (true, Type::Path(target)) = (
                            trait_.is_some_and(|path| names.types.is(&at, path, "ord")),
                            &implementation.target,
                        ) {
                            (names.ordered).extend(names.types.declaration(&at, target));
                        }
                    }
                    _ => {}
                }
            }
        }
        names
    }

    /// A type module `at` writes, through any aliases of it, with the module
    /// the result is written in.
    fn resolve<'t>(&'t self, mut at: &'t str, mut ty: &'t Type) -> (&'t str, &'t Type) {
        for _ in 0..8 {
            let Type::Path(path) = ty else {
                break;
            };
            let found =
                (self.types.declaration(at, path)).and_then(|key| self.aliases.get_key_value(&key));
            let Some(((module, _), target)) = found else {
                break;
            };
            (at, ty) = (module, target);
        }
        (at, ty)
    }

    /// A compile-time array bound: a decimal or radix literal, a negation,
    /// `+ - *`, or a module constant (`[Bit; N]`, `[Bit; 0x4]`, `[Bit; -1..1]`).
    fn bound(&self, at: &str, e: &Expr, depth: u8) -> Option<i64> {
        if depth > 16 {
            return None;
        }
        match e {
            Expr::Int { text, .. } => {
                let text = text.replace('_', "");
                let (digits, radix) = match text.get(..2) {
                    Some("0x" | "0X") => (&text[2..], 16),
                    Some("0o" | "0O") => (&text[2..], 8),
                    Some("0b" | "0B") => (&text[2..], 2),
                    _ => (text.as_str(), 10),
                };
                i64::from_str_radix(digits, radix).ok()
            }
            Expr::Unary {
                op: UnOp::Neg, rhs, ..
            } => self.bound(at, rhs, depth + 1)?.checked_neg(),
            Expr::Binary { op, lhs, rhs, .. } => {
                let (a, b) = (
                    self.bound(at, lhs, depth + 1)?,
                    self.bound(at, rhs, depth + 1)?,
                );
                match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    _ => None,
                }
            }
            Expr::Path(path) => {
                let key = self.values.resolve_path(at, &path.segments)?;
                self.bound(&key.0, self.consts.get(&key)?, depth + 1)
            }
            _ => None,
        }
    }
}

/// The source of one derived impl of a struct of module `at`, or `None`
/// after reporting why not.
fn derive_text(
    declaration: &StructDecl,
    derive: &Ident,
    at: &str,
    names: &Names,
    sink: &mut DiagnosticSink,
) -> Option<String> {
    let name = &declaration.name.text;
    // `derive(Eq)` names core's trait, also beside a trait `Eq` of the
    // module's own: a derive is not a name in scope, as in Rust.
    let written = Path {
        segments: vec![derive.clone()],
        span: derive.span,
    };
    let derives =
        |spelled: &str, role: &str| derive.text == spelled || names.types.is(at, &written, role);
    let ordering = derives("Ord", "ord");
    if !ordering && !derives("Eq", "eq") {
        let operator = (crate::syntax::ast::OPERATOR_TRAITS.iter())
            .find(|(spelled, _, method)| derives(spelled, method))
            .map(|(spelled, symbol, method)| (*spelled, *symbol, *method))
            // The one operator core has no trait of its own for.
            .or_else(|| (derive.text == "Xor").then_some(("Xor", "xor", "apply")));
        if let Some(operator) = operator {
            return derive_operator(declaration, derive, operator, at, names, sink);
        }
        sink.emit(
            Diagnostic::error(format!(
                "cannot derive `{}`: `Eq`, `Ord` and the operators (`Add`, `Neg`, ..) derive",
                derive.text
            ))
            .with_code(codes::INVALID_DERIVE)
            .at(derive.span)
            .help("write the impl by hand"),
        );
        return None;
    }
    // A library enum such as `Bit` or `Bool` has no ordering: a derived `Ord`
    // over one compared it with an operator it does not have, reported
    // inside the generated impl (#405). It is reported here, at the derive.
    if ordering {
        let unordered = |at: &str, ty: &crate::syntax::ast::Type| -> Option<String> {
            let (mut at, mut current) = names.resolve(at, ty);
            while let crate::syntax::ast::Type::Indexed { base, .. } = current {
                (at, current) = names.resolve(at, base);
            }
            let crate::syntax::ast::Type::Path(path) = current else {
                return None;
            };
            let item = names.types.declaration(at, path)?;
            (crate::resolve::is_library_module(&item.0)
                && names.enums.contains(&item)
                && !names.ordered.contains(&item))
            .then_some(item.1)
        };
        // A tuple or a plain array (`[integer; 2]`) has no `<` of its own: a
        // field of one, or a position of one in a newtype's tuple, wrote a
        // comparison the generated impl could not check or lower (#644,
        // #771). A newtype over a tuple derives by position (#383).
        let position = |at: &str, ty: &crate::syntax::ast::Type| -> Option<String> {
            let (at, ty) = names.resolve(at, ty);
            if matches!(ty, crate::syntax::ast::Type::Tuple { .. }) {
                return Some("tuple".to_string());
            }
            // Any plain array, of arrays or structs too (#962): only a
            // vector's bounds are written in angle brackets.
            if matches!(ty, crate::syntax::ast::Type::Indexed { vector: false, .. }) {
                return Some(crate::syntax::pretty::type_str(ty));
            }
            unordered(at, ty)
        };
        let base = declaration.base.as_ref();
        let element = match base.map(|base| names.resolve(at, base)) {
            Some((at, crate::syntax::ast::Type::Tuple { elems, .. })) => {
                elems.iter().find_map(|elem| position(at, elem))
            }
            Some((at, base)) => unordered(at, base),
            None => declaration
                .fields
                .iter()
                .find_map(|field| position(at, &field.ty)),
        };
        if let Some(element) = element {
            sink.emit(
                Diagnostic::error(format!(
                    "cannot derive `Ord` for `{name}`: `{element}` has no ordering"
                ))
                .with_code(codes::INVALID_DERIVE)
                .at(derive.span)
                .help("derive `Eq` alone, or order it as a number (`unsigned(...)`) in a hand-written impl"),
            );
            return None;
        }
    }
    // A generic struct derives for every instance whose parameters have the
    // trait: `impl<A: Eq, B: Eq> Eq<Pair<A, B>> for Pair<A, B>`, as Rust's
    // derive bounds each type parameter (#403). A bounded parameter (a value
    // `<W: integer>`, or a type with its own trait) keeps its bound.
    let path = |role: &str, spelled: &str| {
        (names.types.path(at, role)).unwrap_or_else(|| vec![spelled.to_string()])
    };
    let derived = if ordering {
        path("ord", "Ord")
    } else {
        path("eq", "Eq")
    };
    let mut bounded = declaration.params.clone();
    for parameter in &mut bounded.params {
        if parameter.bound.is_none() {
            parameter.bound = Some(crate::syntax::ast::Type::Path(Path {
                segments: derived
                    .iter()
                    .map(|segment| Ident {
                        text: segment.clone(),
                        span: derive.span,
                    })
                    .collect(),
                span: derive.span,
            }));
        }
    }
    let derived = derived.join("::");
    let truth = path("bool", "Bool").join("::");
    let binder = crate::syntax::pretty::params(&bounded);
    let arguments: Vec<&str> = declaration
        .params
        .params
        .iter()
        .map(|param| param.name.text.as_str())
        .collect();
    let applied = if arguments.is_empty() {
        name.clone()
    } else {
        format!("{name}<{}>", arguments.join(", "))
    };
    // What is compared, in order: each field, or a newtype's value read as
    // its base (`integer(self)` for `struct Count(integer)`), which a
    // newtype over a kernel type has no operator for of its own.
    let operands: Vec<(String, String)> = match &declaration.base {
        // A tuple struct compares position by position (`self.0`, then
        // `self.1`): a tuple type cannot be called as a conversion (#383).
        Some(crate::syntax::ast::Type::Tuple { elems, .. }) => (0..elems.len())
            .map(|position| (format!("self.{position}"), format!("rhs.{position}")))
            .collect(),
        // A newtype over a plain array (`struct Byte([Bit; 8])`) has no
        // conversion to its base: a plain array is no family. It compares
        // element by element in declared order, read on the newtype itself
        // (#405).
        Some(base) if plain_array_positions(at, base, names).is_some() => {
            plain_array_positions(at, base, names)
                .unwrap_or_default()
                .into_iter()
                .map(|index| (format!("self[{index}]"), format!("rhs[{index}]")))
                .collect()
        }
        Some(base) => {
            // A generic newtype (`struct Tagged<W: integer>(unsigned<W>)`)
            // reads its value as the bare family, `unsigned(self)`, which
            // keeps the operand's width: `W` is not bound inside the impl.
            let base = match base {
                crate::syntax::ast::Type::Indexed {
                    base, vector: true, ..
                }
                | crate::syntax::ast::Type::Generic { base, .. }
                    if !declaration.params.params.is_empty() =>
                {
                    base
                }
                base => base,
            };
            let base = crate::syntax::pretty::type_str(base);
            vec![(format!("{base}(self)"), format!("{base}(rhs)"))]
        }
        None => declaration
            .fields
            .iter()
            .map(|field| {
                (
                    format!("self.{}", field.name.text),
                    format!("rhs.{}", field.name.text),
                )
            })
            .collect(),
    };
    Some(match operands.len() {
        _ if !ordering => {
            let body = if operands.is_empty() {
                "true".to_string()
            } else {
                operands
                    .iter()
                    .map(|(left, right)| format!("({left} == {right})"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            };
            format!("impl{binder} {derived}<{applied}> for {applied} {{ fn eq(rhs: {applied}) -> {truth} {{ return {body}; }} }}")
        }
        // A long comparison is flat statements, the first difference
        // returning: as one expression each element nests two levels, and
        // 64 of them passed the parser's limit (#635).
        33.. => {
            let order = |tie: &str| {
                operands
                    .iter()
                    .map(|(left, right)| {
                        format!(
                            "if {left} < {right} {{ return true; }} \
                             if {right} < {left} {{ return false; }} "
                        )
                    })
                    .collect::<String>()
                    + &format!("return {tie};")
            };
            format!(
                "impl{binder} {derived}<{applied}> for {applied} {{ \
                 fn lt(rhs: {applied}) -> {truth} {{ {} }} \
                 fn le(rhs: {applied}) -> {truth} {{ {} }} }}",
                order("false"),
                order("true"),
            )
        }
        _ => format!(
            "impl{binder} {derived}<{applied}> for {applied} {{ \
             fn lt(rhs: {applied}) -> {truth} {{ return {}; }} \
             fn le(rhs: {applied}) -> {truth} {{ return {}; }} }}",
            lexicographic(&operands, "<"),
            lexicographic(&operands, "<="),
        ),
    })
}

/// The source of the operator impl a newtype derives: its base's operator on
/// the values, the result wrapped again. A shift's count is an `integer`.
fn derive_operator(
    declaration: &StructDecl,
    derive: &Ident,
    (spelled, symbol, method): (&str, &str, &str),
    at: &str,
    names: &Names,
    sink: &mut DiagnosticSink,
) -> Option<String> {
    let name = &declaration.name.text;
    // A `struct Mask([Bit; 8]);` holds its array as the position `.0`.
    let one = match &declaration.base {
        // A `#[vector]` family is declared with its operators.
        Some(base) => {
            !declaration.vector && !matches!(names.resolve(at, base).1, Type::Tuple { .. })
        }
        None => matches!(&declaration.fields[..], [only] if only.name.text == "0"),
    };
    if !one {
        sink.emit(
            Diagnostic::error(format!(
                "cannot derive `{spelled}` for `{name}`: it is no newtype"
            ))
            .with_code(codes::INVALID_DERIVE)
            .at(derive.span)
            .help(format!(
                "`{symbol}` derives from the one value of a `struct {name}(..);`; \
                 write the impl by hand"
            )),
        );
        return None;
    }
    let core = |role: &str, spelled: &str| {
        (names.types.path(at, role)).map_or_else(|| spelled.to_string(), |path| path.join("::"))
    };
    let unary = matches!(spelled, "Not" | "Neg");
    // The trait as `ty` implements it.
    let contract = |ty: &str| match spelled {
        "Xor" => format!(
            "{}<\"xor\", {ty}, {ty}>",
            core("binary_operator", "BinaryOperator")
        ),
        "Not" | "Neg" => format!("{}<{ty}>", core(method, spelled)),
        "Shl" | "Shr" => format!("{}<integer, {ty}>", core(method, spelled)),
        _ => format!("{}<{ty}, {ty}>", core(method, spelled)),
    };
    let params = &declaration.params.params;
    let list = |of: &dyn Fn(&Param) -> String| match params.as_slice() {
        [] => String::new(),
        params => format!("<{}>", params.iter().map(of).collect::<Vec<_>>().join(", ")),
    };
    let binder = list(&|param| {
        let name = &param.name.text;
        let bound =
            (param.bound.as_ref()).map_or_else(|| contract(name), crate::syntax::pretty::type_str);
        format!("{name}: {bound}")
    });
    let applied = format!("{name}{}", list(&|param| param.name.text.clone()));
    let read = |value: &str| match &declaration.base {
        Some(base) => format!("{}({value})", crate::syntax::pretty::type_str(base)),
        None => format!("{value}.0"),
    };
    let shift = matches!(spelled, "Shl" | "Shr");
    let rhs = if shift { "integer" } else { &applied };
    let (parameters, value) = match (unary, shift) {
        (true, _) => (String::new(), format!("{symbol} {}", read("self"))),
        (_, true) => (
            format!("rhs: {rhs}"),
            format!("{} {symbol} rhs", read("self")),
        ),
        _ => (
            format!("rhs: {rhs}"),
            format!("{} {symbol} {}", read("self"), read("rhs")),
        ),
    };
    let precedence = if spelled == "Xor" {
        "attr precedence = 35; "
    } else {
        ""
    };
    Some(format!(
        "impl{binder} {} for {applied} {{ {precedence}#[track_caller] \
         fn {method}({parameters}) -> {applied} {{ return {applied}({value}); }} }}",
        contract(&applied)
    ))
}

/// The indices of a plain array of a kernel or logic element with a literal
/// size (`[Bit; 8]`, `[Logic; 3..0]`), in declared order; `None` for anything
/// else, a vector family (`unsigned<8>`) among them.
fn plain_array_positions(at: &str, base: &Type, names: &Names) -> Option<Vec<i64>> {
    let (
        written,
        Type::Indexed {
            index: Some(index), ..
        },
    ) = names.resolve(at, base)
    else {
        return None;
    };
    if !plain_array_element(at, base, names) {
        return None;
    }
    let (left, right) = match index.as_ref() {
        Expr::Range { lo, hi, .. } => (names.bound(written, lo, 0)?, names.bound(written, hi, 0)?),
        size => (0, names.bound(written, size, 0)? - 1),
    };
    Some(if left <= right {
        (left..=right).collect()
    } else {
        (right..=left).rev().collect()
    })
}

/// Whether a type is a plain array of a kernel or enum element (`[Bit; 8]`,
/// `[MyBit; 4]` of an alias of `Bit`), which no family wraps.
fn plain_array_element(at: &str, ty: &Type, names: &Names) -> bool {
    let (at, Type::Indexed { base: element, .. }) = names.resolve(at, ty) else {
        return false;
    };
    let (at, Type::Path(path)) = names.resolve(at, element) else {
        return false;
    };
    // `std::logic::Bit` names `Bit` as much as `Bit` does (#548).
    match names.types.declaration(at, path) {
        Some(declared) => names.enums.contains(&declared),
        None => path.segments.last().is_some_and(|kernel| {
            matches!(
                kernel.text.as_str(),
                "integer" | "natural" | "real" | "Char"
            )
        }),
    }
}

/// `self < rhs` (or `<=`) over `operands` in order: the first pair that
/// differs decides, and the last compares with `last`.
fn lexicographic(operands: &[(String, String)], last: &str) -> String {
    match operands {
        [] => if last == "<=" { "true" } else { "false" }.to_string(),
        [(left, right)] => format!("({left} {last} {right})"),
        [(left, right), rest @ ..] => format!(
            "(({left} < {right}) or (({left} == {right}) and {}))",
            lexicographic(rest, last)
        ),
    }
}

/// Hardware `static let`: a register owned by its process. Before
/// resolution, each one in a hardware process becomes a hidden entity-body
/// signal named `label#name` (the register, at its constant initializer); the
/// process starts with an ordinary local read from it, so later statements
/// see every write at once; and each clock-edge branch ends by writing the
/// local back, so the register takes its final value at the edge. A write
/// anywhere but under a clock edge would be a feedback loop, and is an error.
pub fn hardware_statics(modules: &mut [Module], sink: &mut DiagnosticSink) {
    let writers = parameter_writers(modules);
    let functions = ItemNames::new(modules, |item| match item {
        Item::Fn(function) => Some(&function.name),
        _ => None,
    });
    for module in modules.iter_mut() {
        // The function a name means here: another module's of the same name
        // may write a parameter this one only reads.
        let at = path_text(&module.path);
        let writers = |name: &str| writers.get(&functions.resolve(&at, name)?);
        let tests: HashSet<String> = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Entity(entity)
                    if entity
                        .attrs
                        .iter()
                        .any(|attr| path_text(&attr.name) == "test") =>
                {
                    Some(entity.name.text.clone())
                }
                _ => None,
            })
            .collect();
        // Unlabelled processes are numbered per entity across all its
        // implementations, `process#0`, a spelling no label can take.
        let mut unlabelled: HashMap<String, usize> = HashMap::new();
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let target = match &implementation.target {
                Type::Path(path) => path.segments.last().map(|s| s.text.clone()),
                Type::Generic { base, .. } => match base.as_ref() {
                    Type::Path(path) => path.segments.last().map(|s| s.text.clone()),
                    _ => None,
                },
                _ => None,
            };
            let Some(target) = target.filter(|name| !tests.contains(name)) else {
                continue;
            };
            let mut registers = Vec::new();
            for member in implementation.items.iter_mut() {
                let ImplItem::Process(process) = member else {
                    continue;
                };
                let label = match &process.label {
                    Some(label) => label.text.clone(),
                    None => {
                        let count = unlabelled.entry(target.clone()).or_default();
                        *count += 1;
                        format!("process#{}", *count - 1)
                    }
                };
                registers.extend(process_registers(process, &label, &writers, sink));
            }
            implementation
                .items
                .splice(0..0, registers.into_iter().map(ImplItem::Let));
        }
    }
}

/// The parameters the function a name means assigns, by position.
type Writers<'a> = dyn Fn(&str) -> Option<&'a Vec<usize>> + 'a;

/// Rewrite one hardware process's `static let`s, returning their registers.
fn process_registers(
    process: &mut ProcessDecl,
    label: &str,
    writers: &Writers<'_>,
    sink: &mut DiagnosticSink,
) -> Vec<LetDecl> {
    let mut registers = Vec::new();
    let mut write_backs = Vec::new();
    for statement in &mut process.body.stmts {
        let Stmt::Let(declaration) = statement else {
            continue;
        };
        if !declaration.is_static {
            continue;
        }
        // Distinct zero-cost spans inside the `static` keyword: resolution
        // keys names by span, and none of these overlaps a real token.
        let at = |offset: u32| Span {
            start: declaration.span.start + offset,
            end: declaration.span.start + offset + 1,
            ..declaration.span
        };
        let register = Ident {
            text: format!("{label}#{}", declaration.name.text),
            span: at(0),
        };
        registers.push(LetDecl {
            attrs: Vec::new(),
            name: register.clone(),
            ty: declaration.ty.clone(),
            value: declaration.value.take(),
            span: declaration.span,
            is_static: false,
        });
        declaration.is_static = false;
        declaration.value = Some(Expr::Path(Path {
            segments: vec![Ident {
                span: at(1),
                ..register.clone()
            }],
            span: at(1),
        }));
        write_backs.push(Stmt::Assign {
            label: None,
            target: Expr::Path(Path {
                segments: vec![Ident {
                    span: at(2),
                    ..register
                }],
                span: at(2),
            }),
            value: Expr::Path(Path {
                segments: vec![Ident {
                    span: at(3),
                    ..declaration.name.clone()
                }],
                span: at(3),
            }),
            after: None,
            span: declaration.span,
        });
    }
    if write_backs.is_empty() {
        return registers;
    }
    let names: Vec<String> = write_backs
        .iter()
        .filter_map(|write| match write {
            Stmt::Assign {
                value: Expr::Path(path),
                ..
            } => path.segments.first().map(|s| s.text.clone()),
            _ => None,
        })
        .collect();
    for statement in &mut process.body.stmts {
        clock_write_backs(statement, &names, writers, &write_backs, false, sink);
    }
    registers
}

/// The parameters a free function's body assigns, by position: passing a static
/// there writes it (copy-in/copy-out), so `inc_free(c);` outside an edge is a static
/// written without one (#694).
pub(crate) fn assigned_parameters(function: &FnDecl) -> Vec<usize> {
    fn writes(statements: &[Stmt], name: &str) -> bool {
        statements.iter().any(|statement| match statement {
            Stmt::Assign { target, .. } => assigned_roots(target).contains(&name),
            Stmt::If(chain) => {
                let mut link = Some(chain);
                let mut found = false;
                while let Some(current) = link.take() {
                    found |= writes(&current.then.stmts, name);
                    match current.else_.as_deref() {
                        Some(ElseBranch::Block(block)) => found |= writes(&block.stmts, name),
                        Some(ElseBranch::If(nested)) => link = Some(nested),
                        None => {}
                    }
                }
                found
            }
            Stmt::Match(nested) => nested.arms.iter().any(|arm| writes(&arm.body.stmts, name)),
            Stmt::For { body, .. } | Stmt::While { body, .. } => writes(&body.stmts, name),
            _ => false,
        })
    }
    let Some(body) = &function.body else {
        return Vec::new();
    };
    (function.params.iter())
        .filter(|parameter| !parameter.is_self)
        .enumerate()
        .filter(|(_, parameter)| {
            (parameter.name.as_ref()).is_some_and(|name| writes(&body.stmts, &name.text))
        })
        .map(|(index, _)| index)
        .collect()
}

/// [`assigned_parameters`] of every free function that has some.
fn parameter_writers(modules: &[Module]) -> HashMap<(String, String), Vec<usize>> {
    let mut out = HashMap::new();
    for module in modules {
        for item in &module.items {
            let Item::Fn(function) = item else {
                continue;
            };
            let written = assigned_parameters(function);
            if !written.is_empty() {
                out.insert(
                    (path_text(&module.path), function.name.text.clone()),
                    written,
                );
            }
        }
    }
    out
}

/// The variables an assignment target writes: `x` of `x.f[i]`, each of
/// `(a, b)` and `{a, b}`.
fn assigned_roots(target: &Expr) -> Vec<&str> {
    match target {
        Expr::Tuple { elems: parts, .. } | Expr::Concat { parts, .. } => {
            parts.iter().flat_map(assigned_roots).collect()
        }
        _ => static_root(target).into_iter().collect(),
    }
}

/// `x` of `x`, `x.f`, `x[i]`, `x.f[i].g`.
fn static_root(expression: &Expr) -> Option<&str> {
    let mut root = expression;
    while let Expr::Index { base, .. } | Expr::Field { base, .. } = root {
        root = base;
    }
    match root {
        Expr::Path(path) => match path.segments.as_slice() {
            [segment] => Some(segment.text.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Append the write-backs to every clocked branch under `statement`, and
/// report a write to a static outside one. A branch is clocked when its own
/// condition is a clock edge, or when it precedes an edge in the same chain
/// (an asynchronous reset: `if rst == '1' { .. } else if clk.rising() { .. }`).
fn clock_write_backs(
    statement: &mut Stmt,
    names: &[String],
    writers: &Writers<'_>,
    write_backs: &[Stmt],
    clocked: bool,
    sink: &mut DiagnosticSink,
) {
    match statement {
        Stmt::If(chain) if !clocked && chain_has_edge(chain) => {
            let mut link = Some(chain);
            while let Some(current) = link {
                let clocked_link = chain_has_edge(current);
                for inner in &mut current.then.stmts {
                    clock_write_backs(inner, names, writers, write_backs, clocked_link, sink);
                }
                if is_edge(&current.cond) {
                    // A next-state update: the local's final value.
                    current.then.stmts.extend(write_backs.iter().cloned());
                } else if clocked_link {
                    // An asynchronous reset is level-sensitive: the branch
                    // reads and writes the register itself, as it would a
                    // plain signal, so no write reads the local's feedback.
                    // A method call on the static (`c.reset()`) then
                    // changes the register too.
                    to_registers(&mut current.then, names, write_backs);
                }
                link = match current.else_.as_deref_mut() {
                    Some(ElseBranch::If(next)) => Some(next),
                    Some(ElseBranch::Block(block)) => {
                        for inner in &mut block.stmts {
                            clock_write_backs(inner, names, writers, write_backs, false, sink);
                        }
                        None
                    }
                    None => None,
                };
            }
        }
        Stmt::If(chain) => {
            let mut link = Some(chain);
            while let Some(current) = link {
                for inner in &mut current.then.stmts {
                    clock_write_backs(inner, names, writers, write_backs, clocked, sink);
                }
                link = match current.else_.as_deref_mut() {
                    Some(ElseBranch::If(next)) => Some(next),
                    Some(ElseBranch::Block(block)) => {
                        for inner in &mut block.stmts {
                            clock_write_backs(inner, names, writers, write_backs, clocked, sink);
                        }
                        None
                    }
                    None => None,
                };
            }
        }
        Stmt::Match(m) => {
            for arm in &mut m.arms {
                for inner in &mut arm.body.stmts {
                    clock_write_backs(inner, names, writers, write_backs, clocked, sink);
                }
            }
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } => {
            for inner in &mut body.stmts {
                clock_write_backs(inner, names, writers, write_backs, clocked, sink);
            }
        }
        // `c.inc();`: a method call made for its effect writes its receiver,
        // as an assignment does; outside an edge it was a feedback loop the
        // check did not see (#633).
        // A call made for its effect writes what it is handed: the receiver
        // of `c.inc();` (#633) or `Counter::inc(c);`, and a free function's
        // argument in a position its body assigns (`inc_free(c);`, #694).
        Stmt::Expr(Expr::Call {
            callee, args, span, ..
        }) if !clocked => {
            let written: Vec<(&str, String)> = match callee.as_ref() {
                Expr::Field { base, field, .. } => static_root(base)
                    .map(|root| (root, format!("{root}.{}()", field.text)))
                    .into_iter()
                    .collect(),
                Expr::Path(path) if path.segments.len() > 1 => args
                    .first()
                    .and_then(static_root)
                    .map(|root| (root, format!("{}({root})", path_text(path))))
                    .into_iter()
                    .collect(),
                Expr::Path(path) => match path.segments.as_slice() {
                    [name] => writers(&name.text)
                        .into_iter()
                        .flatten()
                        .filter_map(|position| args.get(*position).and_then(static_root))
                        .map(|root| (root, format!("{}(..)", name.text)))
                        .collect(),
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            };
            for (root, call) in written {
                if names.iter().any(|name| name == root) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "a hardware `static let` is written only under a clock edge; \
                             `{call}` may write `{root}` here without one"
                        ))
                        .at(*span)
                        .help(
                            "a register changes at an edge: call it inside \
                             `if clk.rising() { ... }`",
                        ),
                    );
                }
            }
        }
        // `(a, b) = ..` and `{a, b} = ..` write each part (#694).
        Stmt::Assign { target, span, .. } if !clocked => {
            for root in assigned_roots(target) {
                if names.iter().any(|name| name == root) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "a hardware `static let` is written only under a clock edge; \
                             `{root}` is written here without one"
                        ))
                        .at(*span)
                        .help(
                            "a register changes at an edge: write it inside \
                             `if clk.rising() { ... }`, or use an ordinary `let` for a \
                             value computed fresh each time",
                        ),
                    );
                }
            }
        }
        _ => {}
    }
}

/// Rename every use of a static in `block` to its register.
fn to_registers(block: &mut Block, names: &[String], write_backs: &[Stmt]) {
    let registers: HashMap<&str, String> = names
        .iter()
        .zip(write_backs)
        .filter_map(|(name, write)| match write {
            Stmt::Assign {
                target: Expr::Path(register),
                ..
            } => Some((name.as_str(), register.segments.first()?.text.clone())),
            _ => None,
        })
        .collect();
    for statement in &mut block.stmts {
        crate::syntax::walk::walk_stmt(statement, &mut |e| {
            if let Expr::Path(path) = e {
                if let [segment] = path.segments.as_mut_slice() {
                    if let Some(register) = registers.get(segment.text.as_str()) {
                        segment.text = register.clone();
                    }
                }
            }
            true
        });
    }
}

/// Whether a condition is a clock edge: `.rising()`, `.falling()`, `.edge()`
/// or `::event`, possibly combined with other terms.
fn is_edge(cond: &Expr) -> bool {
    let text = crate::syntax::pretty::expr_string(cond);
    [".rising()", ".falling()", ".edge()", "::event"]
        .iter()
        .any(|edge| text.contains(edge))
}

/// Whether any condition of an `if` chain, from this link on, is an edge.
fn chain_has_edge(chain: &IfStmt) -> bool {
    is_edge(&chain.cond) || chain_has_edge_after(chain)
}

/// Whether a later link of the chain is an edge.
fn chain_has_edge_after(chain: &IfStmt) -> bool {
    match chain.else_.as_deref() {
        Some(ElseBranch::If(next)) => chain_has_edge(next),
        _ => false,
    }
}
