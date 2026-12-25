//! Entity methods (owner-approved design, 2026-11-03): a `pub fn` with a
//! receiver on an entity is called on a direct child instance,
//! `fifo.push(x)` or `fifo.is_full()`. Before resolution, each one becomes
//! ports and a process on the child, and wiring in the parent, so every later
//! stage sees only ordinary hardware:
//!
//! - the child gains `m#called: Bit in`, one `m#p: T in` per parameter and,
//!   for a result, `m#ret: R out`. The body becomes a process `m#call` that
//!   gives every signal it writes a default and then, while `m#called` is
//!   `'1'`, runs the body with `return e;` as `m#ret = e;`. A method's writes
//!   are therefore combinational strobes, active only while it is called (a
//!   SystemVerilog interface function, as `push(v) { wr_en = '1'; din = v; }`
//!   drives an `xpm_fifo_sync`); the state lives in the child.
//! - the parent gains hidden signals `x#m#called`, `x#m#p`, `x#m#ret`, wired
//!   into the instance's connections. A call site sets `called` and the
//!   arguments just before its statement and reads `ret` in its place; the
//!   enclosing process defaults them, so no call means no strobe.
//!
//! An element of an instance array is called the same way, through its
//! ports: `cells[k].m(x)` sets `cells[k].m#called` and `cells[k].m#x` and
//! reads `cells[k].m#ret`, and a runtime index strobes the element it
//! selects, the process defaulting every element's strobe.
//!
//! In hardware, one call site per method per instance (more would need
//! arbitration) and a direct child only: each is reported. A testbench
//! process calls in sequence, any number of times: a call strobes until the
//! process next waits (`fifo.push(v); await clk.rising();` pushes once), and
//! a result is read once the call has settled. Names
//! the pass generates take spans in a source file of their own, so no two
//! generated names can share a span with each other or with written code.

use std::collections::{HashMap, HashSet};

use crate::diag::{Diagnostic, DiagnosticSink, FileId, SourceMap, Span};
use crate::syntax::ast::*;
use crate::syntax::item_names::{import, module_name, ItemNames};
use crate::syntax::lang_names::LangNames;

/// One public method of an entity: its signature, as the ports carry it.
#[derive(Clone)]
struct Method {
    name: String,
    params: Vec<(String, Type)>,
    ret: Option<Type>,
}

/// Allocates spans in the generated file, each covering its own name.
struct Spans {
    file: FileId,
    text: String,
}

impl Spans {
    fn at(&mut self, label: &str) -> Span {
        let start = self.text.len() as u32;
        self.text.push_str(label);
        let end = self.text.len() as u32;
        self.text.push('\n');
        Span::new(self.file, start..end)
    }

    fn ident(&mut self, text: &str) -> Ident {
        Ident {
            text: text.to_string(),
            span: self.at(text),
        }
    }

    fn path(&mut self, text: &str) -> Expr {
        let ident = self.ident(text);
        Expr::Path(Path {
            span: ident.span,
            segments: vec![ident],
        })
    }

    fn assign(&mut self, target: &str, value: Expr) -> Stmt {
        let target = self.path(target);
        let span = crate::syntax::ast::expr_span(&target);
        Stmt::Assign {
            label: None,
            target,
            value,
            after: None,
            span,
        }
    }

    /// `array[index].port`: a port of one element of an instance array.
    fn element_port(&mut self, array: &str, index: &Expr, port: &str) -> Expr {
        let base = self.path(array);
        let index_span = self.at(&format!("{array}[..]"));
        let field = self.ident(port);
        let span = field.span;
        Expr::Field {
            base: Box::new(Expr::Index {
                base: Box::new(base),
                index: Box::new(index.clone()),
                span: index_span,
            }),
            field,
            span,
        }
    }

    fn assign_to(&mut self, target: Expr, value: Expr) -> Stmt {
        let span = crate::syntax::ast::expr_span(&target);
        Stmt::Assign {
            label: None,
            target,
            value,
            after: None,
            span,
        }
    }

    fn bit(&mut self, value: char) -> Expr {
        Expr::CharLit {
            ch: value,
            span: self.at(&format!("'{value}'")),
        }
    }

    fn let_decl(&mut self, name: &str, ty: &Type) -> LetDecl {
        let name = self.ident(name);
        LetDecl {
            attrs: Vec::new(),
            span: name.span,
            name,
            ty: Some(ty.clone()),
            value: None,
            is_static: false,
        }
    }
}

/// `impl Doubler for Pt` where `type Pt = Point;` implements `Point`: an
/// alias is transparent, but the impl was filed under the alias's name, so
/// `p.double()`, `Pt::double(p)` and a `T: Doubler` bound on a `Point` all
/// failed (#490). A non-generic alias of a named type is replaced by that
/// type, through chains of aliases: declared in the impl's module,
/// imported (`use types_mod::Pt;`), or named by path (`types_mod::Pt`),
/// which were left as written (#616).
// ponytail: a generic alias is left as written.
pub fn impl_aliases(modules: &mut [Module]) {
    fn joined(segments: &[Ident]) -> String {
        segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::")
    }
    // Every alias by its qualified name, its target qualified by its module
    // when it names a type declared there, so it reads the same elsewhere.
    let mut qualified: HashMap<String, Type> = HashMap::new();
    for module in modules.iter() {
        let declared: HashSet<&str> = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Struct(declaration) => Some(declaration.name.text.as_str()),
                Item::Enum(declaration) => Some(declaration.name.text.as_str()),
                Item::Entity(declaration) => Some(declaration.name.text.as_str()),
                // `pub type Pt2 = Pt1;` names this module's `Pt1`, so the
                // chain reads the same from another module (#713).
                Item::Using(Using {
                    kind: UsingKind::Alias { name, .. },
                    ..
                }) => Some(name.text.as_str()),
                _ => None,
            })
            .collect();
        for item in &module.items {
            let Item::Using(Using {
                kind:
                    UsingKind::Alias {
                        name,
                        params,
                        ty: Type::Path(path),
                    },
                ..
            }) = item
            else {
                continue;
            };
            if !params.params.is_empty() {
                continue;
            }
            let mut target = path.clone();
            if let [only] = path.segments.as_slice() {
                if declared.contains(only.text.as_str()) {
                    target.segments = module
                        .path
                        .segments
                        .iter()
                        .cloned()
                        .chain(std::iter::once(only.clone()))
                        .collect();
                }
            }
            qualified.insert(
                format!("{}::{}", joined(&module.path.segments), name.text),
                Type::Path(target),
            );
        }
    }
    for module in modules {
        let mut aliases: HashMap<String, Type> = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Using(Using {
                    kind: UsingKind::Alias { name, params, ty },
                    ..
                }) if params.params.is_empty() && matches!(ty, Type::Path(_)) => {
                    Some((name.text.clone(), ty.clone()))
                }
                _ => None,
            })
            .collect();
        for item in &module.items {
            let Item::Using(Using {
                kind: UsingKind::Import { base, names },
                ..
            }) = item
            else {
                continue;
            };
            for imported in names {
                // `use types_mod::*;` brings every alias of that module
                // (#713).
                if imported.glob {
                    let module: Vec<Ident> =
                        base.segments.iter().chain(&imported.via).cloned().collect();
                    let prefix = format!("{}::", joined(&module));
                    for (name, target) in &qualified {
                        if let Some(local) = name.strip_prefix(&prefix) {
                            if !local.contains("::") {
                                aliases
                                    .entry(local.to_string())
                                    .or_insert_with(|| target.clone());
                            }
                        }
                    }
                    continue;
                }
                let full: Vec<Ident> = base
                    .segments
                    .iter()
                    .chain(&imported.via)
                    .chain(std::iter::once(&imported.name))
                    .cloned()
                    .collect();
                if let Some(target) = qualified.get(&joined(&full)) {
                    let local = imported.local.as_ref().unwrap_or(&imported.name);
                    aliases.insert(local.text.clone(), target.clone());
                }
            }
        }
        if aliases.is_empty() && qualified.is_empty() {
            continue;
        }
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            for _ in 0..=aliases.len() + qualified.len() {
                let Type::Path(path) = &implementation.target else {
                    break;
                };
                let target = match path.segments.as_slice() {
                    [segment] => aliases.get(&segment.text),
                    segments => qualified.get(&joined(segments)),
                };
                let Some(target) = target else {
                    break;
                };
                implementation.target = target.clone();
            }
        }
    }
}

/// Each `let` of a statement list, nested blocks included.
fn lets(statements: &mut [Stmt], f: &mut impl FnMut(&mut LetDecl)) {
    for statement in statements {
        match statement {
            Stmt::Let(declaration) => f(declaration),
            Stmt::Process(process) => lets(&mut process.body.stmts, f),
            Stmt::If(chain) => {
                let mut chain = Some(chain);
                while let Some(current) = chain.take() {
                    lets(&mut current.then.stmts, f);
                    match current.else_.as_deref_mut() {
                        Some(ElseBranch::Block(block)) => lets(&mut block.stmts, f),
                        Some(ElseBranch::If(nested)) => chain = Some(nested),
                        None => {}
                    }
                }
            }
            Stmt::Match(nested) => {
                for arm in &mut nested.arms {
                    lets(&mut arm.body.stmts, f);
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => lets(&mut body.stmts, f),
            _ => {}
        }
    }
}
/// Each `let` of an impl member, a function's or a process's included.
fn member_lets(member: &mut ImplItem, f: &mut impl FnMut(&mut LetDecl)) {
    match member {
        ImplItem::Let(declaration) => f(declaration),
        ImplItem::Fn(function) => {
            if let Some(body) = &mut function.body {
                lets(&mut body.stmts, f);
            }
        }
        ImplItem::Process(process) => lets(&mut process.body.stmts, f),
        ImplItem::Stmt(statement) => lets(std::slice::from_mut(statement), f),
        ImplItem::Block(block) => {
            for item in &mut block.items {
                member_lets(item, f);
            }
        }
        _ => {}
    }
}

/// A struct's own `impl Default` is its default everywhere (spec 3.29):
/// `let p: Pt;` and `Pt()` are written `Pt::default()`, which both lowering
/// paths call. They built the structural all-zero default instead (#569).
/// Matched by name: `T::default()` on a same-named struct without the impl
/// is its structural default, so a collision changes nothing.
pub fn struct_defaults(modules: &mut [Module]) {
    // Names mean a module's own struct, else its import (#916).
    let names = ItemNames::new(modules, |item| match item {
        Item::Struct(declaration) => Some(&declaration.name),
        _ => None,
    });
    let lang = LangNames::new(modules);
    let declarations: HashMap<(String, String), StructDecl> = modules
        .iter()
        .flat_map(|module| {
            let at = module_name(module);
            module.items.iter().filter_map(move |item| match item {
                Item::Struct(declaration) => Some((
                    (at.clone(), declaration.name.text.clone()),
                    declaration.clone(),
                )),
                _ => None,
            })
        })
        .collect();
    let defaulted: HashSet<(String, String)> = modules
        .iter()
        .flat_map(|module| {
            let at = module_name(module);
            let (names, lang) = (&names, &lang);
            let declarations = &declarations;
            module.items.iter().filter_map(move |item| match item {
                Item::Impl(implementation)
                    if implementation
                        .trait_
                        .as_ref()
                        .is_some_and(|path| lang.is(&at, path, "default")) =>
                {
                    let target = match &implementation.target {
                        Type::Path(target) => target,
                        Type::Generic { base, .. } => match base.as_ref() {
                            Type::Path(target) => target,
                            _ => return None,
                        },
                        _ => return None,
                    };
                    names
                        .resolve_path(&at, &target.segments)
                        .filter(|key| declarations.get(key).is_some_and(|d| !d.fields.is_empty()))
                }
                _ => None,
            })
        })
        .collect();
    if defaulted.is_empty() {
        return;
    }
    // A struct without its own default whose fields have one, directly or
    // through another such struct (`struct Outer { p: Pt }`), defaults to its
    // structural value with those fields defaulted (#708). A generic one too
    // (`GenOuter<T> { m: Magic }`, #916).
    fn field_path(ty: &Type) -> Option<&Path> {
        match ty {
            Type::Path(path) => Some(path),
            Type::Generic { base, .. } | Type::Indexed { base, .. } => field_path(base),
            _ => None,
        }
    }
    let mut containing: HashSet<(String, String)> = HashSet::new();
    loop {
        let before = containing.len();
        for (key, declaration) in &declarations {
            if !defaulted.contains(key)
                && declaration.fields.iter().any(|field| {
                    field_path(&field.ty)
                        .and_then(|path| names.resolve_path(&key.0, &path.segments))
                        .is_some_and(|ty| defaulted.contains(&ty) || containing.contains(&ty))
                })
            {
                containing.insert(key.clone());
            }
        }
        if containing.len() == before {
            break;
        }
    }
    let defaults = Defaults {
        names: &names,
        declarations: &declarations,
        defaulted: &defaulted,
        containing: &containing,
    };
    for module in modules.iter_mut() {
        let at = module_name(module);
        let mut give_default = |declaration: &mut LetDecl| {
            if declaration.value.is_some() {
                return;
            }
            declaration.value = declaration
                .ty
                .as_ref()
                .and_then(|ty| defaults.value(ty, &at, 0));
            // A generated default spans its whole `let`, as no written
            // initializer does: lowering tells it apart for the undriven-signal
            // lint, which a written value silences (#708).
            if let Some(
                Expr::Call { span, .. } | Expr::Array { span, .. } | Expr::Construct { span, .. },
            ) = declaration.value.as_mut()
            {
                *span = declaration.span;
            }
        };
        for item in &mut module.items {
            match item {
                Item::Fn(function) => {
                    if let Some(body) = &mut function.body {
                        lets(&mut body.stmts, &mut give_default);
                    }
                }
                // The default itself builds its value; `let p: Pt;` there
                // would call itself.
                Item::Impl(implementation)
                    if implementation
                        .trait_
                        .as_ref()
                        .is_some_and(|path| lang.is(&at, path, "default")) => {}
                Item::Impl(implementation) => {
                    for member in &mut implementation.items {
                        member_lets(member, &mut give_default);
                    }
                }
                _ => {}
            }
            crate::syntax::walk::walk_item(item, &mut |e| {
                let mut replacement = None;
                if let Expr::Call {
                    callee,
                    type_args,
                    args,
                    bang: false,
                    ..
                } = e
                {
                    if let Expr::Path(path) = callee.as_mut() {
                        if args.is_empty() && type_args.is_empty() {
                            match names.resolve_path(&at, &path.segments) {
                                Some(key) if defaulted.contains(&key) => {
                                    *path = default_path(path);
                                }
                                Some(key) if containing.contains(&key) => {
                                    replacement = defaults.value(&Type::Path(path.clone()), &at, 0);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                // `Outer()` built here holds `Outer::default()` and defaults
                // already: not walked again.
                match replacement {
                    Some(value) => {
                        *e = value;
                        false
                    }
                    None => true,
                }
            });
        }
    }
}

/// `path::default`.
fn default_path(path: &Path) -> Path {
    let mut path = path.clone();
    path.segments.push(Ident {
        text: "default".to_string(),
        span: path.span,
    });
    path
}

/// `Type::default()`, qualified by the type when it is generic
/// (`GenOuter<integer>::default()`).
fn default_call(path: &Path, qualifier: Option<&Type>, span: Span) -> Expr {
    Expr::Call {
        callee: Box::new(Expr::Path(default_path(path))),
        type_args: Vec::new(),
        qualifier: qualifier.map(|ty| Box::new(ty.clone())),
        args: Vec::new(),
        bang: false,
        span,
    }
}

/// The structs [`struct_defaults`] gives a default value.
struct Defaults<'a> {
    names: &'a ItemNames,
    declarations: &'a HashMap<(String, String), StructDecl>,
    defaulted: &'a HashSet<(String, String)>,
    containing: &'a HashSet<(String, String)>,
}

impl Defaults<'_> {
    /// The default value of `ty` as module `from` writes it, if it has one
    /// other than zero (#708, #850).
    fn value(&self, ty: &Type, from: &str, depth: usize) -> Option<Expr> {
        if depth > 16 {
            return None;
        }
        let (path, qualifier) = match ty {
            Type::Path(path) => (path, None),
            Type::Generic { base, .. } => match base.as_ref() {
                Type::Path(path) => (path, Some(ty)),
                _ => return None,
            },
            // `let ps: [Pt; 2];` or `pts: [Pt; 2]`: each element its default.
            Type::Indexed {
                base,
                index: Some(index),
                ..
            } => {
                let Expr::Int { text, span } = index.as_ref() else {
                    return None;
                };
                if text.contains('.') || text.contains('\'') {
                    return None;
                }
                let count = text
                    .replace('_', "")
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n <= 256)?;
                let element = self.value(base, from, depth + 1)?;
                return Some(Expr::Array {
                    elems: vec![element; count],
                    span: *span,
                });
            }
            _ => return None,
        };
        let key = self.names.resolve_path(from, &path.segments)?;
        let span = match ty {
            Type::Generic { span, .. } => *span,
            _ => path.span,
        };
        if self.defaulted.contains(&key) {
            return Some(default_call(path, qualifier, span));
        }
        if !self.containing.contains(&key) {
            return None;
        }
        let declaration = self.declarations.get(&key)?;
        let args = declaration
            .fields
            .iter()
            .filter_map(|field| {
                let value = self.value(&field.ty, &key.0, depth + 1)?;
                Some(ConnectArg {
                    field: Some(field.name.clone()),
                    value: Some(value),
                    span: field.span,
                })
            })
            .collect();
        Some(Expr::Construct {
            ty: Some(ty.clone()),
            args,
            // `T::default()` of a type with no `impl Default` is its
            // structural value, a path this pass leaves be.
            spread: Some(Box::new(default_call(path, qualifier, span))),
            span,
        })
    }
}

/// `Self::make(42)` in `impl Foo` is `Foo::make(42)`: `Self` resolved as a
/// local, so a static call through it found no function and did not lower
/// (#659). Written out once, before resolution. In a generic impl
/// (`impl<T> Boxed<T>`) the call is qualified by the target as written,
/// `Boxed<T>::make(v)`, the form that lowers (#686); and a constructor
/// through `Self` (`Self(v)`, `Self()`) is the target's own (#713).
pub fn self_paths(modules: &mut [Module]) {
    for module in modules {
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let (target, generic) = match &implementation.target {
                Type::Path(path) => (path.segments.clone(), None),
                Type::Generic { base, args, .. } => match base.as_ref() {
                    Type::Path(path) => (path.segments.clone(), Some(args.clone())),
                    _ => continue,
                },
                _ => continue,
            };
            let qualifier = generic
                .as_ref()
                .map(|_| Box::new(implementation.target.clone()));
            let starts_with_self = |path: &Path| {
                path.segments
                    .first()
                    .is_some_and(|first| first.text == "Self")
            };
            let mut rewrite = |e: &mut Expr| {
                match e {
                    Expr::Call {
                        callee,
                        type_args,
                        qualifier: written,
                        ..
                    } => {
                        if let Expr::Path(path) = callee.as_mut() {
                            if starts_with_self(path) {
                                let constructor = path.segments.len() == 1;
                                replace_self_prefix(path, &target);
                                if constructor {
                                    if let (Some(args), true) = (&generic, type_args.is_empty()) {
                                        *type_args = args.clone();
                                    }
                                } else if written.is_none() {
                                    *written = qualifier.clone();
                                }
                            }
                        }
                    }
                    Expr::Match { arms, .. } => {
                        for arm in arms {
                            rewrite_self_pattern(&mut arm.pattern, &target);
                        }
                    }
                    // Non-call Self::name may be an applied type attribute.
                    // Resolution classifies it before rewriting namespace members.
                    _ => {}
                }
                true
            };
            for member in &mut implementation.items {
                rewrite_self_patterns_in_impl_item(member, &target);
                crate::syntax::walk::walk_impl_item(member, &mut rewrite);
            }
        }
    }
}

fn replace_self_prefix(path: &mut Path, target: &[Ident]) {
    let self_span = path.segments[0].span;
    let rest = path.segments.split_off(1);
    path.segments = target
        .iter()
        .map(|seg| Ident {
            text: seg.text.clone(),
            span: self_span,
        })
        .chain(rest)
        .collect();
}

fn rewrite_self_pattern(pattern: &mut Pattern, target: &[Ident]) {
    match pattern {
        Pattern::Path(path) if path.segments.len() >= 2 && path.segments[0].text == "Self" => {
            replace_self_prefix(path, target);
        }
        Pattern::Variant { path, fields, .. } => {
            if path.segments.len() >= 2 && path.segments[0].text == "Self" {
                replace_self_prefix(path, target);
            }
            match fields {
                VariantPatterns::Tuple(pats) => {
                    for pat in pats {
                        rewrite_self_pattern(pat, target);
                    }
                }
                VariantPatterns::Struct { fields, .. } => {
                    for (_, pat) in fields {
                        rewrite_self_pattern(pat, target);
                    }
                }
            }
        }
        Pattern::Or { alts, .. } => {
            for alt in alts {
                rewrite_self_pattern(alt, target);
            }
        }
        Pattern::Tuple { elems, .. } => {
            for elem in elems {
                rewrite_self_pattern(elem, target);
            }
        }
        _ => {}
    }
}

fn rewrite_self_patterns_in_impl_item(item: &mut ImplItem, target: &[Ident]) {
    match item {
        ImplItem::Fn(function) => {
            if let Some(body) = &mut function.body {
                rewrite_self_patterns_in_block(body, target);
            }
        }
        ImplItem::Process(process) => rewrite_self_patterns_in_block(&mut process.body, target),
        ImplItem::Stmt(stmt) => rewrite_self_patterns_in_stmt(stmt, target),
        ImplItem::Block(block) => {
            for member in &mut block.items {
                rewrite_self_patterns_in_impl_item(member, target);
            }
        }
        _ => {}
    }
}

fn rewrite_self_patterns_in_block(block: &mut Block, target: &[Ident]) {
    for stmt in &mut block.stmts {
        rewrite_self_patterns_in_stmt(stmt, target);
    }
}

fn rewrite_self_patterns_in_stmt(stmt: &mut Stmt, target: &[Ident]) {
    match stmt {
        Stmt::Match(m) => {
            for arm in &mut m.arms {
                rewrite_self_pattern(&mut arm.pattern, target);
                rewrite_self_patterns_in_block(&mut arm.body, target);
            }
        }
        Stmt::If(chain) => {
            rewrite_self_patterns_in_block(&mut chain.then, target);
            let mut link = chain.else_.as_deref_mut();
            while let Some(branch) = link {
                match branch {
                    ElseBranch::Block(block) => {
                        rewrite_self_patterns_in_block(block, target);
                        link = None;
                    }
                    ElseBranch::If(next) => {
                        rewrite_self_patterns_in_block(&mut next.then, target);
                        link = next.else_.as_deref_mut();
                    }
                }
            }
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } => {
            rewrite_self_patterns_in_block(body, target);
        }
        Stmt::Process(process) => rewrite_self_patterns_in_block(&mut process.body, target),
        _ => {}
    }
}

/// `let a: ufixed<8, 4> = ufixed(42);` builds its declared format, as the
/// written `ufixed<8, 4>(42)` does: the unsized constructor is given the
/// declared range here, after desugaring (`ufixed[3..-4]`) and before
/// checking, so every stage sees the sized constructor. Rewritten after
/// checking, a testbench still built it from the unsized call's types and
/// did not lower (#638, after #532).
pub fn format_constructors(modules: &mut [Module]) {
    // `ufixed(42)` of a declared `ufixed[3..-4]`: the sized constructor.
    fn sized(declared: &Type, value: &mut Expr) {
        let Type::Indexed {
            base,
            index: Some(index),
            ..
        } = declared
        else {
            return;
        };
        // Only a range, as a format is by here: `let bits: unsigned<N> =
        // unsigned(value)` reads raw bits and stays as written.
        if !matches!(index.as_ref(), Expr::Range { .. }) {
            return;
        }
        let Type::Path(family) = base.as_ref() else {
            return;
        };
        let Expr::Call {
            callee,
            type_args,
            args,
            qualifier: None,
            ..
        } = value
        else {
            return;
        };
        let Expr::Path(called) = callee.as_ref() else {
            return;
        };
        let same = matches!(
            (family.segments.last(), called.segments.as_slice()),
            (Some(declared), [name]) if declared.text == name.text
        );
        if !same || !type_args.is_empty() || args.len() != 1 {
            return;
        }
        let at = called.span;
        let base = Expr::Path(called.clone());
        **callee = Expr::Index {
            base: Box::new(base),
            index: index.clone(),
            span: at,
        };
    }
    /// Rewrite each constructor under `statements`: `let` initializers and
    /// assignments, `scope` holding the declared type of every name visible
    /// there (ports, signals, parameters, locals). Nested blocks see a copy.
    fn walk(statements: &mut [Stmt], scope: &mut HashMap<String, Type>) {
        for statement in statements {
            match statement {
                Stmt::Let(declaration) => match &declaration.ty {
                    Some(ty) => {
                        if let Some(value) = &mut declaration.value {
                            sized(ty, value);
                        }
                        scope.insert(declaration.name.text.clone(), ty.clone());
                    }
                    None => {
                        scope.remove(&declaration.name.text);
                    }
                },
                Stmt::Assign {
                    target: Expr::Path(path),
                    value,
                    ..
                } => {
                    if let [name] = path.segments.as_slice() {
                        if let Some(ty) = scope.get(&name.text) {
                            sized(ty, value);
                        }
                    }
                }
                Stmt::Process(process) => walk(&mut process.body.stmts, &mut scope.clone()),
                Stmt::If(chain) => {
                    let mut chain = Some(chain);
                    while let Some(current) = chain.take() {
                        walk(&mut current.then.stmts, &mut scope.clone());
                        match current.else_.as_deref_mut() {
                            Some(ElseBranch::Block(block)) => {
                                walk(&mut block.stmts, &mut scope.clone())
                            }
                            Some(ElseBranch::If(nested)) => chain = Some(nested),
                            None => {}
                        }
                    }
                }
                Stmt::Match(nested) => {
                    for arm in &mut nested.arms {
                        walk(&mut arm.body.stmts, &mut scope.clone());
                    }
                }
                Stmt::For { body, .. } | Stmt::While { body, .. } => {
                    walk(&mut body.stmts, &mut scope.clone())
                }
                _ => {}
            }
        }
    }
    /// A function's body, its typed parameters in scope.
    fn function(declaration: &mut FnDecl, outer: &HashMap<String, Type>) {
        let Some(body) = &mut declaration.body else {
            return;
        };
        let mut scope = outer.clone();
        for parameter in &declaration.params {
            if let (Some(name), Some(ty)) = (&parameter.name, &parameter.ty) {
                scope.insert(name.text.clone(), ty.clone());
            }
        }
        walk(&mut body.stmts, &mut scope);
    }
    /// One impl member, `scope` holding the entity's ports and signals.
    fn member(item: &mut ImplItem, scope: &HashMap<String, Type>) {
        match item {
            ImplItem::Let(declaration) => {
                if let (Some(ty), Some(value)) = (&declaration.ty, &mut declaration.value) {
                    sized(ty, value);
                }
            }
            ImplItem::Const(constant) => sized(&constant.ty, &mut constant.value),
            ImplItem::Fn(declaration) => function(declaration, scope),
            ImplItem::Process(process) => walk(&mut process.body.stmts, &mut scope.clone()),
            ImplItem::Stmt(statement) => walk(std::slice::from_mut(statement), &mut scope.clone()),
            ImplItem::Block(block) => {
                for item in &mut block.items {
                    member(item, scope);
                }
            }
            _ => {}
        }
    }
    /// `GenTop` of `GenTop<N>` as of `Top`.
    fn target_name(ty: &Type) -> Option<&str> {
        match ty {
            Type::Path(path) => path.segments.last().map(|name| name.text.as_str()),
            Type::Generic { base, .. } => target_name(base),
            _ => None,
        }
    }
    // Each entity's ports by name, for the statements of its impls.
    let ports: HashMap<String, HashMap<String, Type>> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            Item::Entity(entity) => Some((
                entity.name.text.clone(),
                entity
                    .ports
                    .iter()
                    .map(|port| (port.name.text.clone(), port.ty.clone()))
                    .collect(),
            )),
            _ => None,
        })
        .collect();
    // Constants, generic impls, and locals assigned after their `let` were
    // missed by a walk of top-level forms only (#706).
    for module in modules.iter_mut() {
        for item in &mut module.items {
            match item {
                Item::Const(constant) => sized(&constant.ty, &mut constant.value),
                Item::Fn(declaration) => function(declaration, &HashMap::new()),
                Item::Impl(implementation) => {
                    let mut scope: HashMap<String, Type> = target_name(&implementation.target)
                        .and_then(|name| ports.get(name))
                        .cloned()
                        .unwrap_or_default();
                    fn signals(items: &[ImplItem], scope: &mut HashMap<String, Type>) {
                        for item in items {
                            match item {
                                ImplItem::Let(LetDecl {
                                    name, ty: Some(ty), ..
                                }) => {
                                    scope.insert(name.text.clone(), ty.clone());
                                }
                                ImplItem::Block(block) => signals(&block.items, scope),
                                _ => {}
                            }
                        }
                    }
                    signals(&implementation.items, &mut scope);
                    for item in &mut implementation.items {
                        member(item, &scope);
                    }
                }
                _ => {}
            }
        }
    }
}

/// `std::bits::resize`, `bits::resize`, `std::primitive::integer`,
/// `rand::randint`: a builtin named through the std module that provides it
/// is the builtin itself, but lowering recognized only the bare one-segment
/// name, so a qualified call passed the checker and crashed hardware or
/// testbench lowering (#546, also #524, #499). Each is written bare here,
/// once, before resolution, where `bits` means std's there: a module may
/// import one of the program's own by that name, and its `fs::read` names
/// that module's function, not the builtin (#620).
pub fn builtin_paths(modules: &mut [Module]) {
    struct Builtins<'a> {
        names: &'a ItemNames,
        functions: &'a ItemNames,
        /// The module being rewritten.
        at: String,
        /// What the item's block-level `use`s bind, a loaded module or not.
        /// ponytail: to the end of the item, not of the block.
        block: HashMap<String, Option<String>>,
    }
    fn builtin_module(name: &str) -> Option<&'static str> {
        match name {
            "resize" => Some("bits"),
            "integer" | "natural" | "real" | "Char" => Some("primitive"),
            "rand" | "randint" | "uniform" | "seed" => Some("rand"),
            "read" | "exists" => Some("fs"),
            _ => None,
        }
    }
    impl Builtins<'_> {
        /// Whether a path names a builtin through its std module.
        fn qualified(&self, path: &Path) -> bool {
            match path.segments.as_slice() {
                [module, name] => {
                    builtin_module(&name.text) == Some(module.text.as_str()) && {
                        let block = self.block.get(&module.text).cloned();
                        block
                            .unwrap_or_else(|| self.names.module(&self.at, &module.text))
                            .is_none_or(|module| module.starts_with("std::"))
                    }
                }
                [root, module, name] => {
                    root.text == "std" && builtin_module(&name.text) == Some(module.text.as_str())
                }
                _ => false,
            }
        }
    }
    impl crate::syntax::walk::Visit for Builtins<'_> {
        fn block_use(&mut self, using: &Using) {
            if let UsingKind::Import { base, names } = &using.kind {
                for name in names {
                    let (from, item, local) = import(base, name, &self.at);
                    let module = self.names.member_module(&from, &item, 16);
                    self.block.insert(local, module);
                }
            }
        }
        fn expr(&mut self, e: &mut Expr) -> bool {
            // Where the bare name is a function of the program, the call is
            // written as the compiler's own operation, as `print!`'s is.
            if let Expr::Call { callee, bang, .. } = e {
                if let Expr::Path(path) = callee.as_ref() {
                    *bang |= self.qualified(path)
                        && (path.segments.last())
                            .is_some_and(|name| self.functions.visible(&self.at, &name.text));
                }
            }
            if let Expr::Path(path) = e {
                if self.qualified(path) {
                    path.segments.drain(..path.segments.len() - 1);
                }
            }
            true
        }
    }
    let names = ItemNames::new(modules, |_| None);
    let functions = ItemNames::new(modules, |item| match item {
        Item::Fn(function) => Some(&function.name),
        _ => None,
    });
    let mut builtins = Builtins {
        names: &names,
        functions: &functions,
        at: String::new(),
        block: HashMap::new(),
    };
    for module in modules {
        builtins.at = module_name(module);
        for item in &mut module.items {
            builtins.block.clear();
            crate::syntax::walk::visit_item(item, &mut builtins);
        }
    }
}

/// Rewrite every entity method and every call to one.
pub fn entity_methods(modules: &mut [Module], sources: &mut SourceMap, sink: &mut DiagnosticSink) {
    let methods = collect(modules);
    if methods.is_empty() {
        return;
    }
    let entities = entity_names(modules);
    let params = entity_params(modules);
    let tests = test_entities(modules);
    let signals = entity_signals(modules, &entities);
    for module in modules.iter_mut() {
        // What each entity name means here (#959).
        let at = module_name(module);
        let entity_of = |ty: &Type| entities.resolve_path(&at, &head_path(ty)?.segments);
        // Each module's generated names live in a file of its own, counted
        // as that module's, so privacy treats them as written there.
        let file = sources.add("<entity methods>", "");
        module.derived_files.push(file);
        let mut spans = Spans {
            file,
            text: String::new(),
        };
        let own = own_types(module);
        for item in &mut module.items {
            match item {
                Item::Entity(entity) => {
                    let key = (at.clone(), entity.name.text.clone());
                    if let Some(methods) = methods.get(&key) {
                        for method in methods {
                            add_ports(entity, method, &mut spans);
                        }
                    }
                }
                Item::Impl(implementation) => {
                    let Some(name) = head_name(&implementation.target) else {
                        continue;
                    };
                    let target = entity_of(&implementation.target).filter(|_| !own.contains(&name));
                    let entity = target.as_ref().and_then(|target| methods.get(target));
                    if let (Some(target), Some(entity)) = (&target, entity) {
                        let declared = signals.get(target).cloned().unwrap_or_default();
                        rewrite_child(implementation, entity, &declared, &mut spans, sink);
                    }
                    rewrite_callers(
                        implementation,
                        &methods,
                        &params,
                        &entity_of,
                        target.is_some_and(|target| tests.contains(&target)),
                        &mut spans,
                        sink,
                    );
                }
                _ => {}
            }
        }
        sources.replace_text(file, spans.text);
    }
}

/// A type's head path.
fn head_path(ty: &Type) -> Option<&Path> {
    match ty {
        Type::Path(path) => Some(path),
        Type::Generic { base, .. } => head_path(base),
        _ => None,
    }
}

/// The last segment of a type's head path.
fn head_name(ty: &Type) -> Option<String> {
    head_path(ty)?.segments.last().map(|s| s.text.clone())
}

/// An entity by its module and name: two modules may each declare a `Cell`,
/// and by name alone one's signals and methods were the other's (#959).
type EntityKey = (String, String);

/// What each module's entity names mean. A module's own struct is no other
/// module's entity of the name, so structs and enums are names here too.
fn entity_names(modules: &[Module]) -> ItemNames {
    ItemNames::new(modules, |item| match item {
        Item::Entity(entity) => Some(&entity.name),
        Item::Struct(declaration) => Some(&declaration.name),
        Item::Enum(declaration) => Some(&declaration.name),
        _ => None,
    })
}

/// Every entity, with its key.
fn entities_of(modules: &[Module]) -> impl Iterator<Item = (EntityKey, &EntityDecl)> {
    modules.iter().flat_map(|module| {
        let at = module_name(module);
        module.items.iter().filter_map(move |item| match item {
            Item::Entity(entity) => Some(((at.clone(), entity.name.text.clone()), entity)),
            _ => None,
        })
    })
}

/// Entities marked `#[test]`.
fn test_entities(modules: &[Module]) -> HashSet<EntityKey> {
    entities_of(modules)
        .filter(|(_, entity)| {
            entity
                .attrs
                .iter()
                .any(|attr| attr.name.segments.len() == 1 && attr.name.segments[0].text == "test")
        })
        .map(|(key, _)| key)
        .collect()
}

/// Each entity's generic parameter names, in order.
fn entity_params(modules: &[Module]) -> HashMap<EntityKey, Vec<String>> {
    entities_of(modules)
        .map(|(key, entity)| {
            let params = entity.params.params.iter();
            (key, params.map(|p| p.name.text.clone()).collect())
        })
        .collect()
}

/// Every entity's public members with a receiver.
/// The struct, enum and alias names a module declares itself: an impl of
/// one is that type's, even where another module has an entity of the name
/// (#916).
fn own_types(module: &Module) -> HashSet<String> {
    module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(declaration) => Some(declaration.name.text.clone()),
            Item::Enum(declaration) => Some(declaration.name.text.clone()),
            Item::Using(Using {
                kind: UsingKind::Alias { name, .. },
                ..
            }) => Some(name.text.clone()),
            _ => None,
        })
        .collect()
}

fn collect(modules: &[Module]) -> HashMap<EntityKey, Vec<Method>> {
    let entities = entity_names(modules);
    let declared: HashSet<EntityKey> = entities_of(modules).map(|(key, _)| key).collect();
    let mut methods: HashMap<EntityKey, Vec<Method>> = HashMap::new();
    for module in modules {
        let at = module_name(module);
        let own = own_types(module);
        for item in &module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            if implementation.trait_.is_some() {
                continue;
            }
            let Some(target) = head_path(&implementation.target)
                .filter(|path| !path.segments.last().is_some_and(|s| own.contains(&s.text)))
                .and_then(|path| entities.resolve_path(&at, &path.segments))
                .filter(|target| declared.contains(target))
            else {
                continue;
            };
            for member in &implementation.items {
                let ImplItem::Fn(function) = member else {
                    continue;
                };
                if !is_method(function) {
                    continue;
                }
                methods.entry(target.clone()).or_default().push(Method {
                    name: function.name.text.clone(),
                    params: function
                        .params
                        .iter()
                        .filter(|p| !p.is_self)
                        .filter_map(|p| Some((p.name.as_ref()?.text.clone(), p.ty.clone()?)))
                        .collect(),
                    ret: function.ret.clone(),
                });
            }
        }
    }
    methods
}

/// A public member with a receiver.
fn is_method(function: &FnDecl) -> bool {
    function.is_pub && !function.is_static && function.params.iter().any(|p| p.is_self)
}

/// The ports a method's calls cross on.
fn add_ports(entity: &mut EntityDecl, method: &Method, spans: &mut Spans) {
    let port = |spans: &mut Spans, name: String, ty: Type, dir: Direction| {
        let name = spans.ident(&name);
        Port {
            dir: Some(dir),
            span: name.span,
            name,
            ty,
            attrs: Vec::new(),
        }
    };
    let bit = bit_type(spans);
    entity.ports.push(port(
        spans,
        format!("{}#called", method.name),
        bit,
        Direction::In,
    ));
    for (name, ty) in &method.params {
        entity.ports.push(port(
            spans,
            format!("{}#{name}", method.name),
            ty.clone(),
            Direction::In,
        ));
    }
    if let Some(ret) = &method.ret {
        entity.ports.push(port(
            spans,
            format!("{}#ret", method.name),
            ret.clone(),
            Direction::Out,
        ));
    }
}

fn bit_type(spans: &mut Spans) -> Type {
    let ident = spans.ident("Bit");
    Type::Path(Path {
        span: ident.span,
        segments: vec![ident],
    })
}

/// Replace each method of the child with its process.
/// Every signal an entity's methods may write, with its declared type, for
/// the defaults: its ports and the `let`s of all its implementations.
fn entity_signals(
    modules: &[Module],
    entities: &ItemNames,
) -> HashMap<EntityKey, HashMap<String, Type>> {
    let mut signals: HashMap<EntityKey, HashMap<String, Type>> = HashMap::new();
    for (key, entity) in entities_of(modules) {
        let own = signals.entry(key).or_default();
        for port in &entity.ports {
            own.insert(port.name.text.clone(), port.ty.clone());
        }
    }
    for module in modules {
        let at = module_name(module);
        for item in &module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let Some(own) = head_path(&implementation.target)
                .and_then(|path| entities.resolve_path(&at, &path.segments))
                .and_then(|target| signals.get_mut(&target))
            else {
                continue;
            };
            for member in &implementation.items {
                if let ImplItem::Let(declaration) = member {
                    if let Some(ty) = &declaration.ty {
                        own.insert(declaration.name.text.clone(), ty.clone());
                    }
                }
            }
        }
    }
    signals
}

fn rewrite_child(
    implementation: &mut ImplDecl,
    methods: &[Method],
    declared: &HashMap<String, Type>,
    spans: &mut Spans,
    sink: &mut DiagnosticSink,
) {
    let names: HashSet<&str> = methods.iter().map(|m| m.name.as_str()).collect();
    let mut generated = Vec::new();
    implementation.items.retain_mut(|item| {
        let ImplItem::Fn(function) = item else {
            return true;
        };
        if !is_method(function) || !names.contains(function.name.text.as_str()) {
            return true;
        }
        if let Some(body) = function.body.take() {
            generated.extend(method_process(function, body, declared, spans, sink));
        }
        false
    });
    implementation.items.extend(generated);
}

/// `m#call: process { defaults; if m#called == '1' { body } }` and the
/// never-written signals the defaults read.
fn method_process(
    function: &FnDecl,
    body: Block,
    declared: &HashMap<String, Type>,
    spans: &mut Spans,
    sink: &mut DiagnosticSink,
) -> Vec<ImplItem> {
    let name = function.name.text.clone();
    let params: HashSet<String> = function
        .params
        .iter()
        .filter_map(|p| p.name.as_ref().map(|n| n.text.clone()))
        .collect();
    let mut stmts = body.stmts;
    // `return e;` is the result; it ends the body.
    let ret = match stmts.last() {
        Some(Stmt::Return { value: Some(_), .. }) => match stmts.pop() {
            Some(Stmt::Return { value, .. }) => value,
            _ => None,
        },
        _ => None,
    };
    if function.ret.is_some() && ret.is_none() {
        sink.emit(
            Diagnostic::error(format!(
                "entity method `{name}` must end with `return` of its result"
            ))
            .at(function.name.span),
        );
    }
    let mut early = false;
    for statement in &stmts {
        early |= contains_return(statement);
    }
    if early {
        sink.emit(
            Diagnostic::error(format!(
                "entity method `{name}` returns only at the end of its body"
            ))
            .at(function.name.span)
            .help("compute the result into a local and return it last"),
        );
    }
    // Parameters are the call's ports; `self.x` is the entity's own `x`.
    let mut rename = |e: &mut Expr| {
        match e {
            Expr::Path(path)
                // `p::length` too, still a path here (#959).
                if path.segments.len() <= 2 && params.contains(&path.segments[0].text) =>
            {
                path.segments[0].text = format!("{name}#{}", path.segments[0].text);
            }
            Expr::Field { base, field, span } if matches!(base.as_ref(), Expr::Path(p) if p.segments.len() == 1 && p.segments[0].text == "self") =>
            {
                *e = Expr::Path(Path {
                    segments: vec![field.clone()],
                    span: *span,
                });
            }
            _ => {}
        }
        true
    };
    for statement in &mut stmts {
        crate::syntax::walk::walk_stmt(statement, &mut rename);
    }
    let ret = ret.map(|mut value| {
        crate::syntax::walk::walk_expr(&mut value, &mut rename);
        value
    });
    // Every signal the body writes falls back to its default when the
    // method is not called; locals the body declares are its own. One it
    // writes only on a clock edge is state, which holds between them.
    let mut locals = HashSet::new();
    let (mut written, mut unclocked) = (Vec::new(), Vec::new());
    for statement in &stmts {
        written_roots(statement, &mut locals, &mut written, true);
        written_roots(statement, &mut HashSet::new(), &mut unclocked, false);
    }
    let mut items = Vec::new();
    let mut process_body = Vec::new();
    for target in (written.iter()).filter(|w| !locals.contains(*w) && unclocked.contains(*w)) {
        let Some(ty) = declared.get(target) else {
            continue;
        };
        let none = format!("{name}#none#{target}");
        items.push(ImplItem::Let(spans.let_decl(&none, ty)));
        let value = spans.path(&none);
        process_body.push(spans.assign(target, value));
    }
    if let (Some(ty), true) = (&function.ret, ret.is_some()) {
        let none = format!("{name}#none#ret");
        items.push(ImplItem::Let(spans.let_decl(&none, ty)));
        let value = spans.path(&none);
        process_body.push(spans.assign(&format!("{name}#ret"), value));
    }
    if let Some(value) = ret {
        stmts.push(spans.assign(&format!("{name}#ret"), value));
    }
    let called = spans.path(&format!("{name}#called"));
    let one = spans.bit('1');
    let cond_span = crate::syntax::ast::expr_span(&called);
    process_body.push(Stmt::If(IfStmt {
        label: None,
        cond: Expr::Binary {
            op: BinOp::Eq,
            lhs: Box::new(called),
            rhs: Box::new(one),
            span: cond_span,
        },
        then: Block {
            stmts,
            span: body.span,
        },
        else_: None,
        span: body.span,
    }));
    items.push(ImplItem::Process(ProcessDecl {
        label: Some(spans.ident(&format!("{name}#call"))),
        span: function.span,
        body: Block {
            stmts: process_body,
            span: body.span,
        },
    }));
    items
}

fn contains_return(statement: &Stmt) -> bool {
    match statement {
        Stmt::Return { .. } => true,
        Stmt::If(chain) => {
            chain.then.stmts.iter().any(contains_return)
                || match chain.else_.as_deref() {
                    Some(ElseBranch::Block(block)) => block.stmts.iter().any(contains_return),
                    Some(ElseBranch::If(next)) => contains_return(&Stmt::If(next.clone())),
                    None => false,
                }
        }
        Stmt::Match(m) => m
            .arms
            .iter()
            .any(|arm| arm.body.stmts.iter().any(contains_return)),
        Stmt::For { body, .. } | Stmt::While { body, .. } => body.stmts.iter().any(contains_return),
        _ => false,
    }
}

/// The root names a statement assigns, and the locals it declares.
/// The signals `statement` writes, by root name, and in `locals` the locals
/// it declares; with `clocked` false, not those written in clocked logic.
fn written_roots(
    statement: &Stmt,
    locals: &mut HashSet<String>,
    out: &mut Vec<String>,
    clocked: bool,
) {
    match statement {
        Stmt::Let(declaration) => {
            locals.insert(declaration.name.text.clone());
        }
        Stmt::Assign { target, .. } => {
            let mut root = target;
            while let Expr::Index { base, .. } | Expr::Field { base, .. } = root {
                root = base;
            }
            if let Expr::Path(path) = root {
                if let [segment] = path.segments.as_slice() {
                    if !out.contains(&segment.text) {
                        out.push(segment.text.clone());
                    }
                }
            }
        }
        Stmt::If(chain) if !clocked && chain_has_edge(chain) => {}
        Stmt::If(chain) => {
            let mut link = Some(chain);
            while let Some(current) = link {
                for inner in &current.then.stmts {
                    written_roots(inner, locals, out, clocked);
                }
                link = match current.else_.as_deref() {
                    Some(ElseBranch::If(next)) => Some(next),
                    Some(ElseBranch::Block(block)) => {
                        for inner in &block.stmts {
                            written_roots(inner, locals, out, clocked);
                        }
                        None
                    }
                    None => None,
                };
            }
        }
        Stmt::Match(m) => {
            for arm in &m.arms {
                for inner in &arm.body.stmts {
                    written_roots(inner, locals, out, clocked);
                }
            }
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } => {
            for inner in &body.stmts {
                written_roots(inner, locals, out, clocked);
            }
        }
        _ => {}
    }
}

/// One instance of an entity with methods, declared in the parent.
struct Instance {
    entity: EntityKey,
    /// The instance type's generic arguments, by parameter name.
    args: HashMap<String, GenericArg>,
}

/// An instance array, `let cells: [Cell; 2];`: its element entity and that
/// entity's generic arguments, and its length or range as written.
struct ArrayInstance {
    entity: EntityKey,
    args: HashMap<String, GenericArg>,
    length: Expr,
}

/// One call on an element of an instance array, for its process's
/// defaults: the array, the element index as written, and the method.
struct ArrayCall {
    array: String,
    index: Expr,
    method: String,
    /// Made at a process body's top level: it always strobes.
    unconditional: bool,
}

/// An instance type's generic arguments, by parameter name.
fn instance_args(
    ty: &Type,
    entity: &EntityKey,
    entity_params: &HashMap<EntityKey, Vec<String>>,
) -> HashMap<String, GenericArg> {
    let mut args = HashMap::new();
    if let Type::Generic { args: given, .. } = ty {
        let names = entity_params.get(entity).cloned().unwrap_or_default();
        for (index, arg) in given.iter().enumerate() {
            match arg {
                GenericArg::Named { name, .. } | GenericArg::NamedType { name, .. } => {
                    args.insert(name.text.clone(), arg.clone());
                }
                GenericArg::Positional(_) | GenericArg::PositionalType(_) => {
                    if let Some(name) = names.get(index) {
                        args.insert(name.clone(), arg.clone());
                    }
                }
            }
        }
    }
    args
}

/// Rewrite the calls an implementation makes on its children's methods.
fn rewrite_callers(
    implementation: &mut ImplDecl,
    methods: &HashMap<EntityKey, Vec<Method>>,
    entity_params: &HashMap<EntityKey, Vec<String>>,
    entity_of: &dyn Fn(&Type) -> Option<EntityKey>,
    testbench: bool,
    spans: &mut Spans,
    sink: &mut DiagnosticSink,
) {
    let mut instances: HashMap<String, Instance> = HashMap::new();
    let mut arrays: HashMap<String, ArrayInstance> = HashMap::new();
    for item in &implementation.items {
        let ImplItem::Let(declaration) = item else {
            continue;
        };
        let Some(ty) = &declaration.ty else {
            continue;
        };
        if let Type::Indexed { base, index, .. } = ty {
            // `[[Cell; 2]; 2]` nests: its element entity is the innermost base.
            let mut base = base.as_ref();
            while let Type::Indexed { base: inner, .. } = base {
                base = inner;
            }
            if let (Some(entity), Some(length)) = (
                entity_of(base).filter(|entity| methods.contains_key(entity)),
                index.as_deref(),
            ) {
                let args = instance_args(base, &entity, entity_params);
                arrays.insert(
                    declaration.name.text.clone(),
                    ArrayInstance {
                        entity,
                        args,
                        length: length.clone(),
                    },
                );
            }
            continue;
        }
        let Some(entity) = entity_of(ty).filter(|entity| methods.contains_key(entity)) else {
            continue;
        };
        let args = instance_args(ty, &entity, entity_params);
        instances.insert(declaration.name.text.clone(), Instance { entity, args });
    }
    if instances.is_empty() && arrays.is_empty() {
        return;
    }
    let mut context = Callers {
        instances: &instances,
        arrays: &arrays,
        methods,
        testbench,
        sites: HashMap::new(),
        used: Vec::new(),
        array_calls: Vec::new(),
        unconditional: HashSet::new(),
        depth: 0,
        clocked: 0,
        generated: Vec::new(),
        settles: HashSet::new(),
        spans,
        sink,
    };
    for item in &mut implementation.items {
        match item {
            ImplItem::Process(process) => context.process(&mut process.body),
            ImplItem::Stmt(statement) => {
                let before = context.array_calls.len();
                let mut pre = Vec::new();
                context.statement(statement, &mut pre);
                // `o = cells[sel].get();` at the root: the element it selects
                // is strobed and the others are not, which needs defaults, and
                // only a process has them. It becomes a combinational one.
                let runtime = context.array_calls[before..]
                    .iter()
                    .any(|call| !matches!(call.index, Expr::Int { .. }));
                if runtime {
                    let mut stmts = Vec::new();
                    for call in before..context.array_calls.len() {
                        stmts.extend(context.array_defaults(call));
                    }
                    stmts.extend(pre);
                    if !matches!(statement, Stmt::Expr(Expr::Path(path)) if path.segments.is_empty())
                    {
                        stmts.push(statement.clone());
                    }
                    let span = context.spans.at("process { .. }");
                    *item = ImplItem::Process(ProcessDecl {
                        label: None,
                        span,
                        body: Block { stmts, span },
                    });
                    continue;
                }
                context
                    .generated
                    .extend(pre.into_iter().map(ImplItem::Stmt));
            }
            _ => {}
        }
    }
    // A call statement at the implementation's root (`fifo.push(x);`)
    // leaves only the strobes it set: drop its emptied statement.
    implementation.items.retain(|item| {
        !matches!(item, ImplItem::Stmt(Stmt::Expr(Expr::Path(path))) if path.segments.is_empty())
    });
    let mut generated = std::mem::take(&mut context.generated);
    // Hidden signals and their wiring into each instance's connections.
    for (instance, method) in context.used.clone() {
        let found = &instances[&instance];
        let Some(signature) = methods[&found.entity].iter().find(|m| m.name == method) else {
            continue;
        };
        let mut connections = Vec::new();
        let called = format!("{instance}#{method}#called");
        let bit = bit_type(context.spans);
        generated.push(ImplItem::Let(context.spans.let_decl(&called, &bit)));
        connections.push((format!("{method}#called"), called));
        for (name, ty) in &signature.params {
            let hidden = format!("{instance}#{method}#{name}");
            let ty = substitute(ty, &found.args);
            generated.push(ImplItem::Let(context.spans.let_decl(&hidden, &ty)));
            connections.push((format!("{method}#{name}"), hidden));
        }
        if let Some(ret) = &signature.ret {
            let hidden = format!("{instance}#{method}#ret");
            let ty = substitute(ret, &found.args);
            generated.push(ImplItem::Let(context.spans.let_decl(&hidden, &ty)));
            connections.push((format!("{method}#ret"), hidden));
        }
        for item in &mut implementation.items {
            let ImplItem::Let(declaration) = item else {
                continue;
            };
            if declaration.name.text != instance {
                continue;
            }
            // `= {}` parses as an empty concatenation; it is an empty
            // connection list here.
            if let Some(Expr::Concat { parts, span }) = &declaration.value {
                if parts.is_empty() {
                    declaration.value = Some(Expr::Construct {
                        ty: None,
                        args: Vec::new(),
                        spread: None,
                        span: *span,
                    });
                }
            }
            let value = declaration.value.get_or_insert_with(|| Expr::Construct {
                ty: None,
                args: Vec::new(),
                spread: None,
                span: declaration.span,
            });
            if let Expr::Construct { args, .. } = value {
                for (port, signal) in &connections {
                    let field = context.spans.ident(port);
                    let value = context.spans.path(signal);
                    args.push(ConnectArg {
                        span: field.span,
                        field: Some(field),
                        value: Some(value),
                    });
                }
            }
        }
    }
    implementation.items.splice(0..0, generated);
}

/// Replace the instance's generic parameters in a method's port type.
/// A type parameter (`T`) becomes the argument read as a type; a value
/// parameter (`W`) inside a width becomes the argument's expression.
fn substitute(ty: &Type, args: &HashMap<String, GenericArg>) -> Type {
    if let Type::Path(path) = ty {
        if let [segment] = path.segments.as_slice() {
            if let Some(replaced) = args.get(&segment.text).and_then(GenericArg::as_type) {
                return replaced;
            }
        }
    }
    let mut ty = match ty {
        Type::Indexed {
            base,
            index,
            vector,
            span,
        } => Type::Indexed {
            base: Box::new(substitute(base, args)),
            index: index.clone(),
            vector: *vector,
            span: *span,
        },
        Type::Generic {
            base,
            args: inner,
            span,
        } => Type::Generic {
            base: Box::new(substitute(base, args)),
            args: inner
                .iter()
                .map(|arg| match arg {
                    GenericArg::PositionalType(t) => {
                        GenericArg::PositionalType(substitute(t, args))
                    }
                    GenericArg::NamedType { name, ty } => GenericArg::NamedType {
                        name: name.clone(),
                        ty: substitute(ty, args),
                    },
                    other => other.clone(),
                })
                .collect(),
            span: *span,
        },
        other => other.clone(),
    };
    crate::syntax::walk::walk_type(&mut ty, &mut |e| {
        if let Expr::Path(path) = e {
            if let [segment] = path.segments.as_slice() {
                if let Some(GenericArg::Positional(value) | GenericArg::Named { value, .. }) =
                    args.get(&segment.text)
                {
                    *e = value.clone();
                    return false;
                }
            }
        }
        true
    });
    ty
}

struct Callers<'a, 'b> {
    instances: &'a HashMap<String, Instance>,
    /// Instance arrays (`let cells: [Cell; 2];`) by name.
    arrays: &'a HashMap<String, ArrayInstance>,
    methods: &'a HashMap<EntityKey, Vec<Method>>,
    testbench: bool,
    /// Where each `(instance, method)` is called, for the one-site rule.
    sites: HashMap<(String, String), Span>,
    /// Each `(instance, method)` called, in first-call order.
    used: Vec<(String, String)>,
    /// Each call on an instance-array element, in call order.
    array_calls: Vec<ArrayCall>,
    /// Calls made at a process body's top level: they always strobe, so
    /// they need no default.
    unconditional: HashSet<(String, String)>,
    /// How deep inside a process body's blocks the walk is.
    depth: usize,
    /// How many clock-edge branches enclose the walk.
    clocked: usize,
    /// Hidden signals and concurrent strobes the rewrite adds to the parent.
    generated: Vec<ImplItem>,
    spans: &'b mut Spans,
    sink: &'b mut DiagnosticSink,
    /// The `await true;` settles testbench result reads add, which are no
    /// waits of the source's: the strobe does not drop after them.
    settles: HashSet<Span>,
}

impl Callers<'_, '_> {
    /// A process, at the implementation root or built by a generate block:
    /// its top-level statements always run, and it defaults the strobes it
    /// drives, so no call means no strobe.
    fn process(&mut self, body: &mut Block) {
        let before = self.used.len();
        let before_arrays = self.array_calls.len();
        let depth = std::mem::replace(&mut self.depth, 0);
        let clocked = std::mem::replace(&mut self.clocked, 0);
        self.walk(body);
        self.depth = depth;
        self.clocked = clocked;
        let mut defaults = Vec::new();
        for index in before..self.used.len() {
            let (instance, method) = self.used[index].clone();
            defaults.extend(self.defaults(&instance, &method));
        }
        for index in before_arrays..self.array_calls.len() {
            defaults.extend(self.array_defaults(index));
        }
        // A testbench call holds its strobe until the process waits; when
        // the wait ends, the strobe drops (`fifo.push(v); await
        // clk.rising();` pushes once).
        if self.testbench && !defaults.is_empty() {
            drop_after_awaits(body, &defaults, &self.settles);
        }
        body.stmts.splice(0..0, defaults);
    }

    /// A nested block: the statements in it run under a condition.
    fn block(&mut self, block: &mut Block) {
        self.depth += 1;
        self.walk(block);
        self.depth -= 1;
    }

    /// Rewrite the calls in a block, statement by statement.
    fn walk(&mut self, block: &mut Block) {
        let mut index = 0;
        while index < block.stmts.len() {
            let mut pre = Vec::new();
            self.statement(&mut block.stmts[index], &mut pre);
            let count = pre.len();
            if count > 0 {
                block.stmts.splice(index..index, pre);
            }
            // A procedure call statement leaves nothing of its own.
            if matches!(&block.stmts[index + count], Stmt::Expr(Expr::Path(p)) if p.segments.is_empty())
            {
                block.stmts.remove(index + count);
                index += count;
                continue;
            }
            index += count + 1;
        }
    }

    /// Rewrite the calls in one statement's own expressions, gathering the
    /// strobes they need set just before it; nested blocks are handled as
    /// blocks.
    fn statement(&mut self, statement: &mut Stmt, pre: &mut Vec<Stmt>) {
        match statement {
            Stmt::Expr(Expr::Call { .. }) => {
                if let Stmt::Expr(expression) = statement {
                    if self.call(expression, pre, true) {
                        // Mark for removal by the block walker.
                        *expression = Expr::Path(Path {
                            segments: Vec::new(),
                            span: crate::syntax::ast::expr_span(expression),
                        });
                        return;
                    }
                    self.expression(expression, pre);
                }
            }
            Stmt::Expr(expression) => self.expression(expression, pre),
            Stmt::Assign { target, value, .. } => {
                self.expression(target, pre);
                self.expression(value, pre);
            }
            Stmt::Let(declaration) => {
                if let Some(value) = &mut declaration.value {
                    self.expression(value, pre);
                }
            }
            Stmt::If(chain) => {
                self.expression(&mut chain.cond, pre);
                // A branch under a clock edge, or an asynchronous reset ahead
                // of one, is clocked logic.
                let clocked = chain_has_edge(chain);
                self.clocked += usize::from(clocked);
                self.block(&mut chain.then);
                self.clocked -= usize::from(clocked);
                let mut link = chain.else_.as_deref_mut();
                while let Some(branch) = link {
                    match branch {
                        ElseBranch::Block(block) => {
                            self.block(block);
                            link = None;
                        }
                        ElseBranch::If(next) => {
                            self.expression(&mut next.cond, pre);
                            let clocked = chain_has_edge(next);
                            self.clocked += usize::from(clocked);
                            self.block(&mut next.then);
                            self.clocked -= usize::from(clocked);
                            link = next.else_.as_deref_mut();
                        }
                    }
                }
            }
            // A process a generate block builds is a process like any other.
            Stmt::Process(process) => self.process(&mut process.body),
            Stmt::Match(m) => {
                self.expression(&mut m.scrutinee, pre);
                for arm in &mut m.arms {
                    self.block(&mut arm.body);
                }
            }
            // A testbench loop runs its calls one after another, each a
            // strobe of its own; a hardware one would be several drivers.
            Stmt::For { range, body, .. } => {
                self.expression(range, pre);
                if self.testbench {
                    self.block(body);
                } else {
                    self.in_loop(body);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.expression(cond, pre);
                if self.testbench {
                    self.block(body);
                } else {
                    self.in_loop(body);
                }
            }
            Stmt::Return {
                value: Some(value), ..
            } => self.expression(value, pre),
            _ => {}
        }
    }

    /// A loop body runs more than once: a call in it is several call sites.
    fn in_loop(&mut self, body: &mut Block) {
        let mut probe = body.clone();
        let mut found = Vec::new();
        for statement in &mut probe.stmts {
            crate::syntax::walk::walk_stmt(statement, &mut |e| {
                if let Some((instance, method, span)) = self.method_call(e) {
                    found.push((instance, method, span));
                }
                true
            });
        }
        for (instance, method, span) in found {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{instance}.{method}` is called inside a loop, which calls it more than once"
                ))
                .at(span)
                .help("an entity method has one call site per instance; call it outside the loop"),
            );
        }
    }

    /// Replace every method call inside an expression by its result. A
    /// call in a branch of an `if` expression or a `match` would be hoisted
    /// out of its condition, so it is reported instead.
    fn expression(&mut self, expression: &mut Expr, pre: &mut Vec<Stmt>) {
        let mut conditional = Vec::new();
        crate::syntax::walk::walk_expr(&mut expression.clone(), &mut |e| {
            let branches: Vec<&mut Expr> = match e {
                Expr::IfExpr { then, els, .. } => vec![then.as_mut(), els.as_mut()],
                Expr::Match { arms, .. } => arms
                    .iter_mut()
                    .flat_map(|arm| arm.body.stmts.iter_mut())
                    .filter_map(|statement| match statement {
                        Stmt::Expr(value) => Some(value),
                        _ => None,
                    })
                    .collect(),
                _ => return true,
            };
            for branch in branches {
                crate::syntax::walk::walk_expr(branch, &mut |inner| {
                    if let Some(found) = self.method_call(inner) {
                        conditional.push(found);
                    }
                    true
                });
            }
            true
        });
        if !conditional.is_empty() {
            for (instance, method, span) in conditional {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "`{instance}.{method}` is called in a branch of a conditional expression"
                    ))
                    .at(span)
                    .help(
                        "a method call strobes whenever its statement runs: call it in an `if` \
                         statement instead, `if c { x = fifo.pop(); } else { x = 0; }`",
                    ),
                );
            }
            return;
        }
        crate::syntax::walk::walk_expr(expression, &mut |e| {
            if self.call(e, pre, false) {
                return false;
            }
            true
        });
    }

    /// `instance.method(args)` on a direct child, with its span.
    /// `cells[i].method(..)` of an instance array whose entity has `method`.
    /// The element index is `None` for a nested index (`grid[i][j]`), which
    /// is not supported.
    fn array_method_call(&self, e: &Expr) -> Option<(String, Option<Expr>, String, Span)> {
        let Expr::Call {
            callee,
            bang: false,
            span,
            ..
        } = e
        else {
            return None;
        };
        let Expr::Field { base, field, .. } = callee.as_ref() else {
            return None;
        };
        let mut root = base.as_ref();
        while let Expr::Index { base, .. } = root {
            root = base;
        }
        if std::ptr::eq(root, base.as_ref()) {
            return None;
        }
        let Expr::Path(path) = root else {
            return None;
        };
        let [array] = path.segments.as_slice() else {
            return None;
        };
        let element = self.arrays.get(&array.text)?;
        let index = match base.as_ref() {
            Expr::Index { base, index, .. } if matches!(base.as_ref(), Expr::Path(_)) => {
                Some(index.as_ref().clone())
            }
            _ => None,
        };
        self.methods[&element.entity]
            .iter()
            .any(|m| m.name == field.text)
            .then(|| (array.text.clone(), index, field.text.clone(), *span))
    }

    fn method_call(&self, e: &Expr) -> Option<(String, String, Span)> {
        let Expr::Call {
            callee,
            bang: false,
            span,
            ..
        } = e
        else {
            return None;
        };
        let Expr::Field { base, field, .. } = callee.as_ref() else {
            return None;
        };
        let Expr::Path(path) = base.as_ref() else {
            return None;
        };
        let [instance] = path.segments.as_slice() else {
            return None;
        };
        let found = self.instances.get(&instance.text)?;
        self.methods[&found.entity]
            .iter()
            .any(|m| m.name == field.text)
            .then(|| (instance.text.clone(), field.text.clone(), *span))
    }

    /// Rewrite one call: set its strobe and arguments in `pre`, and stand
    /// for its result. Returns whether `e` was a method call.
    fn call(&mut self, e: &mut Expr, pre: &mut Vec<Stmt>, statement: bool) -> bool {
        // `cells[1].get()`, `cells[sel].get()`: a call on an element of an
        // instance array drives that element's method ports directly.
        if let Some((array, index, method, span)) = self.array_method_call(e) {
            let Some(index) = index else {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "calling entity method `{method}` through a nested index of `{array}` \
                         is not supported yet"
                    ))
                    .at(span)
                    .help("index the instance array once: `cells[i].method(..)`"),
                );
                return true;
            };
            return self.array_call(e, pre, statement, &array, index, &method, span);
        }
        let Some((instance, method, span)) = self.method_call(e) else {
            return false;
        };
        if self.clocked > 0 {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{instance}.{method}` is called under a clock edge"
                ))
                .at(span)
                .help(
                    "an entity method is called from combinational logic and the child acts \
                     on its own clock: move the call out of `if clk.rising()`, under the same \
                     condition",
                ),
            );
            return true;
        }
        let key = (instance.clone(), method.clone());
        // A testbench calls in sequence, so any number of sites write the
        // strobe in turn; hardware sites would be parallel drivers.
        if let Some(first) = self.sites.get(&key).filter(|_| !self.testbench) {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{instance}.{method}` is already called; an entity method has one call site \
                     per instance"
                ))
                .at(span)
                .label(*first, "first call here")
                .help("merge the calls, choosing the argument by condition"),
            );
            return true;
        }
        self.sites.insert(key.clone(), span);
        // A testbench call strobes until the process next waits, then drops:
        // its defaults are written after every `await`, so none is ever
        // unconditional.
        if self.depth == 0 && !self.testbench {
            self.unconditional.insert(key.clone());
        }
        if !self.used.contains(&key) {
            self.used.push(key);
        }
        let entity = &self.instances[&instance].entity;
        let signature = self.methods[entity]
            .iter()
            .find(|m| m.name == method)
            .cloned()
            .expect("found by method_call");
        let Expr::Call { args, .. } = e else {
            unreachable!()
        };
        // A call in an argument (`snk.push(src.pop())`) strobes first.
        for arg in args.iter_mut() {
            self.expression(arg, pre);
        }
        if args.len() != signature.params.len() {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{instance}.{method}` takes {} argument(s) but {} were given",
                    signature.params.len(),
                    args.len()
                ))
                .at(span),
            );
            return true;
        }
        let one = self.spans.bit('1');
        pre.push(
            self.spans
                .assign(&format!("{instance}#{method}#called"), one),
        );
        for ((name, _), arg) in signature.params.iter().zip(args.iter()) {
            pre.push(
                self.spans
                    .assign(&format!("{instance}#{method}#{name}"), arg.clone()),
            );
        }
        if statement {
            return true;
        }
        if signature.ret.is_none() {
            self.sink.emit(
                Diagnostic::error(format!("`{instance}.{method}` returns no value")).at(span),
            );
        }
        self.settle(pre);
        *e = self.spans.path(&format!("{instance}#{method}#ret"));
        true
    }

    /// Rewrite a call on an element of an instance array (owner design,
    /// entity methods "Since this was written"): `cells[k].m(args)` sets
    /// `cells[k].m#called` and the argument ports before its statement and
    /// stands for `cells[k].m#ret`. A constant index calls that element; a
    /// runtime one (`cells[sel]`) strobes the element it selects and reads
    /// its result, each element still with one caller.
    #[allow(clippy::too_many_arguments)]
    fn array_call(
        &mut self,
        e: &mut Expr,
        pre: &mut Vec<Stmt>,
        statement: bool,
        array: &str,
        index: Expr,
        method: &str,
        span: Span,
    ) -> bool {
        let shown = format!("{array}[..].{method}");
        if self.clocked > 0 {
            self.sink.emit(
                Diagnostic::error(format!("`{shown}` is called under a clock edge"))
                    .at(span)
                    .help(
                        "an entity method is called from combinational logic and the child acts \
                         on its own clock: move the call out of `if clk.rising()`, under the same \
                         condition",
                    ),
            );
            return true;
        }
        // One call site per element: a constant index names one element, a
        // runtime index may reach any of them.
        let element = match &index {
            Expr::Int { text, .. } => format!("{array}[{text}]"),
            _ => format!("{array}[*]"),
        };
        let clash = self.sites.iter().find_map(|((instance, called), first)| {
            let same = called == method
                && (*instance == element
                    || instance.starts_with(&format!("{array}["))
                        && (element.ends_with("[*]") || instance.ends_with("[*]")));
            same.then_some(*first)
        });
        if let Some(first) = clash.filter(|_| !self.testbench) {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{shown}` is already called on this element; an entity method has one call \
                     site per instance"
                ))
                .at(span)
                .label(first, "first call here")
                .help("merge the calls, choosing the argument by condition"),
            );
            return true;
        }
        self.sites.insert((element, method.to_string()), span);
        let found = &self.arrays[array];
        let signature = self.methods[&found.entity]
            .iter()
            .find(|m| m.name == method)
            .cloned()
            .expect("found by array_method_call");
        let Expr::Call { args, .. } = e else {
            unreachable!()
        };
        for arg in args.iter_mut() {
            self.expression(arg, pre);
        }
        if args.len() != signature.params.len() {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{shown}` takes {} argument(s) but {} were given",
                    signature.params.len(),
                    args.len()
                ))
                .at(span),
            );
            return true;
        }
        self.array_calls.push(ArrayCall {
            array: array.to_string(),
            index: index.clone(),
            method: method.to_string(),
            unconditional: self.depth == 0 && !self.testbench,
        });
        let called = self
            .spans
            .element_port(array, &index, &format!("{method}#called"));
        let one = self.spans.bit('1');
        pre.push(self.spans.assign_to(called, one));
        for ((name, _), arg) in signature.params.iter().zip(args.iter()) {
            let port = self
                .spans
                .element_port(array, &index, &format!("{method}#{name}"));
            pre.push(self.spans.assign_to(port, arg.clone()));
        }
        if statement {
            return true;
        }
        if signature.ret.is_none() {
            self.sink
                .emit(Diagnostic::error(format!("`{shown}` returns no value")).at(span));
        }
        self.settle(pre);
        *e = self
            .spans
            .element_port(array, &index, &format!("{method}#ret"));
        true
    }

    /// The defaults a process gives the element ports one array call drives:
    /// `'0'` for the strobe and each argument's type default, on that
    /// element for a constant index and on every element for a runtime one.
    fn array_defaults(&mut self, call: usize) -> Vec<Stmt> {
        let ArrayCall {
            array,
            index,
            method,
            unconditional,
        } = &self.array_calls[call];
        if *unconditional && matches!(index, Expr::Int { .. }) {
            return Vec::new();
        }
        let (array, index, method) = (array.clone(), index.clone(), method.clone());
        let found = &self.arrays[&array];
        let Some(signature) = self.methods[&found.entity]
            .iter()
            .find(|m| m.name == method)
            .cloned()
        else {
            return Vec::new();
        };
        let (args, length) = (found.args.clone(), found.length.clone());
        let element = match &index {
            Expr::Int { .. } => index.clone(),
            _ => self.spans.path(&format!("{array}#{method}#element")),
        };
        let mut body = Vec::new();
        let called = self
            .spans
            .element_port(&array, &element, &format!("{method}#called"));
        let zero = self.spans.bit('0');
        body.push(self.spans.assign_to(called, zero));
        for (name, ty) in &signature.params {
            let none = format!("{array}#{method}#none#{name}");
            let ty = substitute(ty, &args);
            self.generated
                .push(ImplItem::Let(self.spans.let_decl(&none, &ty)));
            let value = self.spans.path(&none);
            let port = self
                .spans
                .element_port(&array, &element, &format!("{method}#{name}"));
            body.push(self.spans.assign_to(port, value));
        }
        if matches!(index, Expr::Int { .. }) {
            return body;
        }
        // Every element: `for k in 0..LEN-1 { .. }`, or over the declared
        // range (`[Cell; 1..4]`).
        let range = match &length {
            Expr::Range { .. } => length.clone(),
            _ => {
                let lo = Expr::Int {
                    text: "0".to_string(),
                    span: self.spans.at("0"),
                };
                let one = Expr::Int {
                    text: "1".to_string(),
                    span: self.spans.at("1"),
                };
                let last_span = self.spans.at("LEN - 1");
                let hi = Expr::Binary {
                    op: BinOp::Sub,
                    lhs: Box::new(length),
                    rhs: Box::new(one),
                    span: last_span,
                };
                let span = self.spans.at("0..LEN - 1");
                Expr::Range {
                    lo: Box::new(lo),
                    hi: Box::new(hi),
                    span,
                }
            }
        };
        let var = self.spans.ident(&format!("{array}#{method}#element"));
        let block_span = self.spans.at("{ .. }");
        let span = self.spans.at("for .. { .. }");
        vec![Stmt::For {
            label: None,
            var,
            range,
            body: Block {
                stmts: body,
                span: block_span,
            },
            span,
        }]
    }

    /// A testbench reads a method's result once the call has settled: its
    /// strobe and arguments are staged writes, which the child sees the next
    /// delta. `await true;` waits for the reactive delta cycles to settle
    /// (the strobe stays up: a drop follows only a written `await`).
    fn settle(&mut self, pre: &mut Vec<Stmt>) {
        if !self.testbench {
            return;
        }
        // Each node its own span: later stages key resolutions by span, and
        // a shared one read the `await` callee as `Bool::true`.
        let span = self.spans.at("await true");
        let callee = self.spans.at("await");
        let truth = self.spans.at("true");
        let segment = |text: &str, span: Span| Ident {
            text: text.to_string(),
            span,
        };
        let truth = Expr::Path(Path::boolean_literal("true".to_string(), truth));
        self.settles.insert(span);
        pre.push(Stmt::Expr(Expr::Call {
            callee: Box::new(Expr::Path(Path {
                segments: vec![segment("await", callee)],
                span: callee,
            })),
            type_args: Vec::new(),
            qualifier: None,
            args: vec![truth],
            bang: false,
            span,
        }));
    }

    /// The defaults a calling process gives what it drives: `'0'` for the
    /// strobe and each argument's type default.
    fn defaults(&mut self, instance: &str, method: &str) -> Vec<Stmt> {
        let found = &self.instances[instance];
        let Some(signature) = self.methods[&found.entity]
            .iter()
            .find(|m| m.name == method)
            .cloned()
        else {
            return Vec::new();
        };
        if self
            .unconditional
            .contains(&(instance.to_string(), method.to_string()))
        {
            return Vec::new();
        }
        let mut defaults = Vec::new();
        let zero = self.spans.bit('0');
        defaults.push(
            self.spans
                .assign(&format!("{instance}#{method}#called"), zero),
        );
        for (name, ty) in &signature.params {
            let none = format!("{instance}#{method}#none#{name}");
            let ty = substitute(ty, &found.args);
            self.generated
                .push(ImplItem::Let(self.spans.let_decl(&none, &ty)));
            let value = self.spans.path(&none);
            defaults.push(
                self.spans
                    .assign(&format!("{instance}#{method}#{name}"), value),
            );
        }
        defaults
    }
}

/// Insert `drops` after every written `await` in a block, nested blocks
/// included; the settles a result read adds (`settles`) are not waits of
/// the source's.
fn drop_after_awaits(block: &mut Block, drops: &[Stmt], settles: &HashSet<Span>) {
    let mut index = 0;
    while index < block.stmts.len() {
        match &mut block.stmts[index] {
            Stmt::Expr(Expr::Call { callee, span, .. })
                if matches!(callee.as_ref(), Expr::Path(path)
                    if path.segments.len() == 1 && path.segments[0].text == "await")
                    && !settles.contains(span) =>
            {
                block
                    .stmts
                    .splice(index + 1..index + 1, drops.iter().cloned());
                index += drops.len();
            }
            Stmt::If(chain) => {
                drop_after_awaits(&mut chain.then, drops, settles);
                let mut link = chain.else_.as_deref_mut();
                while let Some(branch) = link {
                    link = match branch {
                        ElseBranch::Block(block) => {
                            drop_after_awaits(block, drops, settles);
                            None
                        }
                        ElseBranch::If(next) => {
                            drop_after_awaits(&mut next.then, drops, settles);
                            next.else_.as_deref_mut()
                        }
                    };
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => {
                drop_after_awaits(body, drops, settles);
            }
            Stmt::Match(chain) => {
                for arm in &mut chain.arms {
                    drop_after_awaits(&mut arm.body, drops, settles);
                }
            }
            _ => {}
        }
        index += 1;
    }
}

/// Whether a condition is a clock edge: `.rising()`, `.falling()`,
/// `.edge()` or `::event`, possibly combined with other terms.
fn is_edge(cond: &Expr) -> bool {
    let text = crate::syntax::pretty::expr_string(cond);
    [".rising()", ".falling()", ".edge()", "::event"]
        .iter()
        .any(|edge| text.contains(edge))
}

/// Whether this link of an `if` chain, or a later one, tests an edge: the
/// link is clocked logic, its own edge or an asynchronous reset ahead of one.
fn chain_has_edge(chain: &IfStmt) -> bool {
    is_edge(&chain.cond)
        || match chain.else_.as_deref() {
            Some(ElseBranch::If(next)) => chain_has_edge(next),
            _ => false,
        }
}
