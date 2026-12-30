//! Imports beyond a plain name (language §3.4).
//!
//! The resolver binds plain imports: `use a::b::C;`, groups of them, renamed
//! ones, and `pub use` re-exports. Everything else Rust's import model allows
//! is rewritten here, once, over every loaded module and before resolution,
//! into paths and plain imports the later stages already understand:
//!
//! - `self::X` and `super::X` become absolute paths.
//! - A module import (`use std::math;`, `use a::{self}`, `use m = a::b;`)
//!   is a module alias: `math::PI` becomes `std::math::PI`. A `pub` one is
//!   followed through by importers (`facade::math::PI`).
//! - An enum variant import (`use self::State::{Idle, Busy};`) rewrites
//!   `Idle` to `State::Idle` where it is used: patterns and the later stages
//!   expect exactly `Enum::Variant`. When `State` is not otherwise visible it
//!   is imported unseen; when the name means something else, the full path
//!   is used. `use m::State::{self}` imports the enum itself.
//! - A glob (`use a::*;`) expands into plain imports of every public name of
//!   `a`, or every variant of an enum. A local declaration or an explicit
//!   import shadows a glob name silently; a name two globs both provide is an
//!   error only where it is used.
//! - A `use` inside a block binds for the rest of that block only; a `let`,
//!   parameter or loop variable of the same name shadows it.
//!
//! Ordinary type aliases remain declarations for resolution. Format-struct
//! sugar is still rewritten here; generic aliases are instantiated by identity
//! after resolution rather than capturing names in their callers' scopes.
//!
//! Spans are kept: a rewritten path points at what was written, its added
//! qualifiers at an empty span just before it, so diagnostics still point at
//! the source and later stages, which resolve by span, tell them apart.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::diag::{codes, Diagnostic, DiagnosticSink, Span};
use crate::syntax::ast::*;
use crate::syntax::item_names::ItemNames;
use crate::syntax::walk;

/// What kind of declaration a name is, as far as imports care.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Enum,
    Const,
    Alias,
    Other,
}

/// One declaration in the index.
#[derive(Clone)]
struct Decl {
    kind: Kind,
    variants: Vec<String>,
}

/// Format-struct syntax sugar; ordinary aliases belong to resolution.
#[derive(Clone)]
struct FormatAlias {
    params: Vec<String>,
    ty: Type,
}

/// A struct whose integer parameters only shape its base's index *range* —
/// `struct float<W: integer, M: integer>([Logic; W - M - 1 .. 0 - M]);` — is
/// that family over the range: `float<32, 23>` stands for `float[8..-23]`,
/// and the struct itself is the plain family `float([Logic])`. A base sized
/// by a width (`Word<N>([Logic; N])`) keeps its ordinary generic meaning.
fn format_struct_alias(s: &StructDecl) -> Option<FormatAlias> {
    if s.params.params.is_empty() || !s.fields.is_empty() {
        return None;
    }
    let integer_bound = |param: &Param| {
        matches!(&param.bound, Some(Type::Path(path))
            if path.segments.last().is_some_and(|last| last.text == "integer"))
    };
    if !s.params.params.iter().all(integer_bound) {
        return None;
    }
    let Some(Type::Indexed {
        index: Some(index),
        span,
        ..
    }) = &s.base
    else {
        return None;
    };
    if !matches!(index.as_ref(), Expr::Range { .. }) {
        return None;
    }
    Some(FormatAlias {
        params: s
            .params
            .params
            .iter()
            .map(|p| p.name.text.clone())
            .collect(),
        ty: Type::Indexed {
            base: Box::new(Type::Path(Path {
                segments: vec![s.name.clone()],
                span: s.name.span,
            })),
            index: Some(index.clone()),
            vector: true,
            span: *span,
        },
    })
}

/// Every loaded module's declarations, public names and format sugar.
#[derive(Default)]
struct Index {
    modules: HashSet<String>,
    decls: HashMap<(String, String), Decl>,
    public: HashMap<String, Vec<String>>,
    formats: HashMap<(String, String), FormatAlias>,
    /// `pub use a::b;` where `a::b` is a module: `(module, local) -> a::b`.
    module_exports: HashMap<(String, String), Vec<String>>,
}

/// Names of one kind in one scope: what the scope itself binds or removes,
/// over the scope around it. Opening a scope copies nothing, so a module's
/// functions and blocks do not each pay for all of its names.
struct Names<'p, V> {
    outer: Option<&'p Names<'p, V>>,
    /// `None` hides the outer scope's.
    own: HashMap<String, Option<V>>,
}

impl<V> Default for Names<'_, V> {
    fn default() -> Self {
        Self {
            outer: None,
            own: HashMap::new(),
        }
    }
}

impl<V> Names<'_, V> {
    fn inner(&self) -> Names<'_, V> {
        Names {
            outer: Some(self),
            own: HashMap::new(),
        }
    }

    fn get(&self, name: &str) -> Option<&V> {
        let mut scope = self;
        loop {
            if let Some(own) = scope.own.get(name) {
                return own.as_ref();
            }
            scope = scope.outer?;
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    fn insert(&mut self, name: String, value: V) {
        self.own.insert(name, Some(value));
    }

    fn remove(&mut self, name: &str) {
        if self.contains(name) {
            self.own.insert(name.to_string(), None);
        }
    }
}

/// What a name rewrites to in one scope.
#[derive(Default)]
struct Env<'p> {
    /// Module aliases: `math` -> `std::math`.
    aliases: Names<'p, Vec<String>>,
    /// Names that rewrite to a full path: variant imports, block imports.
    names: Names<'p, Vec<String>>,
    /// Format structs by local name: `float` -> `(module, float)`.
    formats: Names<'p, (String, String)>,
    /// Names two globs both provide: each glob's module.
    ambiguous: Names<'p, Vec<String>>,
    /// Names a local declaration, parameter or `let` shadows.
    shadow: Names<'p, ()>,
    /// Item names visible at module level, and what they name:
    /// `Color` -> `shapes::colors::Color`.
    items: Names<'p, String>,
    /// Constants of an implementation and value parameters.
    values: Names<'p, ()>,
}

impl Env<'_> {
    /// A scope inside this one.
    fn inner(&self) -> Env<'_> {
        Env {
            aliases: self.aliases.inner(),
            names: self.names.inner(),
            formats: self.formats.inner(),
            ambiguous: self.ambiguous.inner(),
            shadow: self.shadow.inner(),
            items: self.items.inner(),
            values: self.values.inner(),
        }
    }
}

/// Rewrite every import form beyond a plain name; see the module docs.
pub fn desugar(modules: &mut [Module], sink: &mut DiagnosticSink) {
    let mut index = index(modules);
    let mut envs = Vec::with_capacity(modules.len());
    for module in modules.iter_mut() {
        envs.push(plan_module(module, &mut index, sink));
    }
    for (module, env) in modules.iter_mut().zip(envs) {
        let here = path_segments(&module.path);
        let expanding = RefCell::new(HashSet::new());
        let rewriter = Rewriter {
            generated: false,
            index: &index,
            module: here,
            hidden: RefCell::default(),
            expanding: &expanding,
            patterns: None,
        };
        rewriter.items(&mut module.items, &env, sink);
        let mut hidden: Vec<_> = rewriter.hidden.into_inner().into_iter().collect();
        hidden.sort();
        for (enum_name, module_path) in hidden {
            let span = module.path.span;
            module.items.push(plain_import(
                &module_path,
                ident(&enum_name, span),
                None,
                false,
                true,
                span,
            ));
        }
    }
}

/// Have each pattern that names an imported variant or a constant in scope say
/// so, before a pass reads a bare name as one that it binds: `Some(Idle)` after
/// `use self::State::Idle` is `Some(m::State::Idle)`, and `Some(LIMIT)` is
/// `Some((LIMIT))`. [`desugar`] comes later, as it needs the declarations that
/// the passes in between write.
pub(crate) fn name_patterns(modules: &mut [Module], sink: &mut DiagnosticSink) {
    let mut names = Vec::new();
    for module in modules.iter_mut() {
        let mut found = PatternNames::default();
        if !sink.is_silenced(module.span.file) {
            for item in &mut module.items {
                walk::visit_item(item, &mut found);
            }
        }
        names.push(found.0);
    }
    // Most patterns name what nothing declares: they need no imports read.
    let mut declared = HashSet::new();
    if names.iter().any(|names| !names.is_empty()) {
        for module in modules.iter() {
            declared_values(module, &mut declared);
        }
    }
    let has_names: Vec<bool> = (names.iter())
        .map(|names| names.iter().any(|name| declared.contains(name.as_str())))
        .collect();
    if !has_names.contains(&true) {
        return;
    }
    let mut index = index(modules);
    let constants = ItemNames::new(modules, |item| match item {
        Item::Const(constant) => Some(&constant.name),
        _ => None,
    });
    // The imports alone, as the plan rewrites them. What is wrong with one is
    // for `desugar` to say.
    let mut unsaid = DiagnosticSink::new();
    let mut plans = Vec::new();
    for (at, module) in modules.iter().enumerate() {
        let imports: Vec<Item> = (module.items.iter())
            .filter(|item| {
                matches!(item, Item::Using(Using { is_pub, kind: UsingKind::Import { .. }, .. })
                    if *is_pub || has_names[at])
            })
            .cloned()
            .collect();
        if imports.is_empty() && !has_names[at] {
            continue;
        }
        let mut plan = Module {
            path: module.path.clone(),
            items: imports,
            lints: Vec::new(),
            span: module.span,
            macro_args: MacroArgTable::new(),
            derived_files: Vec::new(),
            block_uses: Vec::new(),
        };
        if has_names[at] {
            plans.push((at, plan_module(&mut plan, &mut index, &mut unsaid)));
        } else {
            plan_aliases(&mut plan, &mut index, &mut unsaid);
        }
    }
    for (at, env) in plans {
        let module = &mut modules[at];
        let ports = (module.items.iter())
            .filter_map(|item| match item {
                Item::Entity(entity) => Some((
                    entity.name.text.clone(),
                    entity
                        .ports
                        .iter()
                        .map(|port| port.name.text.clone())
                        .collect(),
                )),
                _ => None,
            })
            .collect();
        let rewriter = Rewriter {
            generated: false,
            index: &index,
            module: path_segments(&module.path),
            hidden: RefCell::default(),
            expanding: &RefCell::default(),
            patterns: Some(Patterns {
                file: module.span.file,
                constants: &constants,
                ports: &ports,
            }),
        };
        let mut said = DiagnosticSink::new();
        rewriter.items(&mut module.items, &env, &mut said);
        for diagnostic in said.diagnostics() {
            if diagnostic.code == Some(codes::DUPLICATE_ITEM) {
                sink.emit(diagnostic.clone());
            }
        }
    }
}

/// `a::b` as segment strings.
fn path_segments(path: &Path) -> Vec<String> {
    path.segments.iter().map(|s| s.text.clone()).collect()
}

fn ident(text: &str, span: Span) -> Ident {
    Ident {
        text: text.to_string(),
        span,
    }
}

/// Build the index of every loaded module.
fn index(modules: &[Module]) -> Index {
    let mut index = Index::default();
    for module in modules {
        let here = path_segments(&module.path).join("::");
        index.modules.insert(here.clone());
        let add =
            |name: &Ident, kind: Kind, is_pub: bool, variants: Vec<String>, index: &mut Index| {
                index
                    .decls
                    .insert((here.clone(), name.text.clone()), Decl { kind, variants });
                if is_pub {
                    index
                        .public
                        .entry(here.clone())
                        .or_default()
                        .push(name.text.clone());
                }
            };
        for item in &module.items {
            match item {
                Item::Enum(e) => {
                    let variants = e.variants.iter().map(|v| v.name.text.clone()).collect();
                    add(&e.name, Kind::Enum, e.is_pub, variants, &mut index);
                }
                Item::Struct(s) => {
                    add(&s.name, Kind::Other, s.is_pub, Vec::new(), &mut index);
                    if let Some(alias) = format_struct_alias(s) {
                        index
                            .formats
                            .insert((here.clone(), s.name.text.clone()), alias);
                    }
                }
                Item::View(v) => add(&v.name, Kind::Other, v.is_pub, Vec::new(), &mut index),
                Item::Entity(e) => add(&e.name, Kind::Other, e.is_pub, Vec::new(), &mut index),
                Item::Trait(t) => add(&t.name, Kind::Other, t.is_pub, Vec::new(), &mut index),
                Item::Fn(f) => add(&f.name, Kind::Other, f.is_pub, Vec::new(), &mut index),
                Item::Const(c) => add(&c.name, Kind::Const, c.is_pub, Vec::new(), &mut index),
                Item::AttrDecl(a) => add(&a.name, Kind::Other, a.is_pub, Vec::new(), &mut index),
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        add(&f.name, Kind::Other, f.is_pub, Vec::new(), &mut index);
                    }
                }
                Item::Using(u) => match &u.kind {
                    UsingKind::Alias { name, .. } => {
                        add(name, Kind::Alias, u.is_pub, Vec::new(), &mut index);
                    }
                    UsingKind::Import { names, .. } if u.is_pub => {
                        for n in names.iter().filter(|n| !n.glob && n.name.text != "self") {
                            index
                                .public
                                .entry(here.clone())
                                .or_default()
                                .push(n.binding().text.clone());
                        }
                    }
                    UsingKind::Import { .. } => {}
                },
                Item::Impl(_) | Item::AttrBinding(_) | Item::Macro(_) | Item::MacroCall { .. } => {}
            }
        }
    }
    index
}

/// Make `self::`/`super::` paths absolute against `module`. `None` with a
/// diagnostic when `super` climbs above the root.
fn absolute_head(
    segments: &[Ident],
    module: &[String],
    sink: &mut DiagnosticSink,
) -> Option<Vec<Ident>> {
    let mut base: Vec<String> = Vec::new();
    let mut rest = segments;
    let mut relative = false;
    if let Some(first) = segments.first() {
        if first.text == "self" && segments.len() > 1 {
            base = module.to_vec();
            rest = &segments[1..];
            relative = true;
        } else if first.text == "super" {
            base = module.to_vec();
            relative = true;
            while rest.first().is_some_and(|s| s.text == "super") {
                if base.pop().is_none() {
                    sink.emit(
                        Diagnostic::error("`super` goes above the root module")
                            .with_code(codes::UNRESOLVED_IMPORT)
                            .at(rest[0].span),
                    );
                    return None;
                }
                rest = &rest[1..];
            }
        }
    }
    if !relative {
        return Some(segments.to_vec());
    }
    let span = segments[0].span;
    let mut out: Vec<Ident> = base.iter().map(|s| ident(s, span)).collect();
    out.extend(rest.iter().cloned());
    Some(out)
}

/// Replace a leading module alias, then follow `pub use` module re-exports
/// along the path (`facade::math::PI` -> `std::math::PI`).
fn expand_aliases(segments: Vec<Ident>, env: &Env, index: &Index) -> Vec<Ident> {
    let mut segments = segments;
    if segments.len() >= 2 && !env.shadow.contains(&segments[0].text) {
        if let Some(target) = env
            .aliases
            .get(&segments[0].text)
            .or_else(|| env.names.get(&segments[0].text))
        {
            let span = segments[0].span;
            let mut out: Vec<Ident> = target.iter().map(|s| ident(s, span)).collect();
            out.extend(segments.drain(1..));
            segments = out;
        }
    }
    // Follow re-exported module aliases, at most a few hops.
    for _ in 0..8 {
        let mut changed = false;
        for split in 1..segments.len() {
            let module = segments[..split]
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            if let Some(target) = index
                .module_exports
                .get(&(module, segments[split].text.clone()))
            {
                let span = segments[split].span;
                let mut out: Vec<Ident> = target.iter().map(|s| ident(s, span)).collect();
                out.extend(segments.drain(split + 1..));
                segments = out;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    segments
}

/// Make the bases of a module's imports absolute and collect the modules it
/// imports, recording the ones it exports.
fn plan_aliases(module: &mut Module, index: &mut Index, sink: &mut DiagnosticSink) -> Env<'static> {
    let here = path_segments(&module.path);
    let here_str = here.join("::");
    let mut env = Env::default();
    for item in module.items.iter_mut() {
        let Item::Using(u) = item else { continue };
        let UsingKind::Import { base, names } = &mut u.kind else {
            continue;
        };
        if let Some(abs) = absolute_head(&base.segments, &here, sink) {
            base.segments = abs;
        }
        for n in names.iter() {
            let target = full_path(base, n);
            let owner_is_module = index
                .modules
                .contains(&target[..target.len() - 1].join("::"));
            let is_module = (n.name.text == "self" && owner_is_module)
                || (n.name.text != "self" && index.modules.contains(&target.join("::")));
            if is_module && !n.glob {
                let module_path = if n.name.text == "self" {
                    target[..target.len() - 1].to_vec()
                } else {
                    target.clone()
                };
                let local = n
                    .local
                    .as_ref()
                    .map(|l| l.text.clone())
                    .unwrap_or_else(|| module_path.last().cloned().unwrap_or_default());
                if !index.modules.contains(&module_path.join("::")) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "`self` in an import names a module, and `{}` is not a loaded module",
                            module_path.join("::")
                        ))
                        .with_code(codes::UNRESOLVED_IMPORT)
                        .at(n.name.span),
                    );
                    continue;
                }
                if u.is_pub {
                    index
                        .module_exports
                        .insert((here_str.clone(), local.clone()), module_path.clone());
                }
                env.aliases.insert(local, module_path);
            }
        }
    }
    env
}

/// Classify one module's top-level imports, rewrite their bases to absolute
/// paths, expand its globs, and return the rewrites its bodies need.
fn plan_module(module: &mut Module, index: &mut Index, sink: &mut DiagnosticSink) -> Env<'static> {
    // Pass 1: absolute bases, and the module aliases (which later bases may use).
    let mut env = plan_aliases(module, index, sink);
    let here_str = path_segments(&module.path).join("::");
    let locals: HashSet<String> = index
        .decls
        .keys()
        .filter(|(m, _)| *m == here_str)
        .map(|(_, n)| n.clone())
        .collect();

    // Pass 2: everything else, with aliases applied to the remaining bases.
    let mut globs: Vec<(Vec<String>, bool, Span)> = Vec::new();
    let mut explicit: HashSet<String> = locals.clone();
    explicit.extend(env.aliases.own.keys().cloned());
    for local in &locals {
        env.items
            .insert(local.clone(), format!("{here_str}::{local}"));
    }
    // `(local, owner module, enum, variant)` for every imported variant.
    let mut imported: Vec<(String, String, String, String, Span)> = Vec::new();
    // `use m::E::{self}`: the enum itself, as a plain import.
    let mut enum_imports: Vec<(Vec<String>, Ident, Option<Ident>, bool)> = Vec::new();
    for item in module.items.iter_mut() {
        let Item::Using(u) = item else { continue };
        let is_pub = u.is_pub;
        let UsingKind::Import { base, names } = &mut u.kind else {
            continue;
        };
        let expanded = expand_aliases(std::mem::take(&mut base.segments), &env, index);
        base.segments = expanded;
        names.retain(|n| {
            let target = full_path(base, n);
            if n.glob {
                globs.push((target[..target.len() - 1].to_vec(), is_pub, n.name.span));
                return false;
            }
            if n.name.text == "self" {
                // `self` names the module (an alias, recorded in pass 1) or,
                // as in Rust, an enum the group's other leaves come from.
                let owner = &target[..target.len() - 1];
                if let Some((enum_name, module_path)) = owner.split_last() {
                    if index.decls.get(&(module_path.join("::"), enum_name.clone())).map(|d| d.kind)
                        == Some(Kind::Enum)
                    {
                        let local = n.local.as_ref().map_or(enum_name.clone(), |l| l.text.clone());
                        explicit.insert(local.clone());
                        env.items.insert(local, owner.join("::"));
                        enum_imports.push((
                            module_path.to_vec(),
                            ident(enum_name, n.name.span),
                            n.local.clone(),
                            is_pub,
                        ));
                    } else if !index.modules.contains(&owner.join("::")) {
                        sink.emit(
                            Diagnostic::error(format!(
                                "`self` in an import names a module or an enum, and `{}` is neither",
                                owner.join("::")
                            ))
                            .with_code(codes::UNRESOLVED_IMPORT)
                            .at(n.name.span),
                        );
                    }
                }
                return false;
            }
            if index.modules.contains(&target.join("::")) {
                return false; // a module alias, recorded in pass 1
            }
            let local = n.binding().text.clone();
            let owner = target[..target.len() - 1].to_vec();
            if let Some((module_path, enum_name)) =
                owner.split_last().map(|(l, m)| (m.join("::"), l.clone()))
            {
                match index
                    .decls
                    .get(&(module_path.clone(), enum_name.clone()))
                    .map(|d| d.kind)
                {
                    Some(Kind::Enum) => {
                        let known = &index.decls[&(module_path.clone(), enum_name.clone())].variants;
                        if !known.contains(&n.name.text) {
                            sink.emit(
                                Diagnostic::error(format!(
                                    "`{}` is not a variant of enum `{enum_name}`",
                                    n.name.text
                                ))
                                .with_code(codes::UNRESOLVED_IMPORT)
                                .at(n.name.span),
                            );
                        } else {
                            explicit.insert(local.clone());
                            imported.push((local, module_path, enum_name.clone(), n.name.text.clone(), n.name.span));
                        }
                        return false;
                    }
                    Some(Kind::Alias) => {
                        sink.emit(
                            Diagnostic::error(format!(
                                "an import cannot pass through the type alias `{enum_name}`"
                            ))
                            .with_code(codes::UNRESOLVED_IMPORT)
                            .at(n.name.span)
                            .help("import from the type the alias names"),
                        );
                        return false;
                    }
                    _ => {}
                }
            }
            let owner_str = owner.join("::");
            if index.formats.contains_key(&(owner_str.clone(), n.name.text.clone())) {
                explicit.insert(local.clone());
                env.formats
                    .insert(local.clone(), (owner_str, n.name.text.clone()));
            }
            explicit.insert(local.clone());
            env.items.insert(local, target.join("::"));
            true
        });
    }

    // Globs: expand into plain imports, shadowed by anything explicit.
    let mut candidates: HashMap<String, Vec<(Vec<String>, bool, Span)>> = HashMap::new();
    for (target, is_pub, span) in &globs {
        let target_str = target.join("::");
        let names: Vec<String> = if index.modules.contains(&target_str) {
            index.public.get(&target_str).cloned().unwrap_or_default()
        } else if let Some((name, module_path)) = target.split_last() {
            match index.decls.get(&(module_path.join("::"), name.clone())) {
                Some(d) if d.kind == Kind::Enum => d.variants.clone(),
                _ => {
                    sink.emit(
                        Diagnostic::error(format!("`{target_str}::*` names no module or enum"))
                            .with_code(codes::UNRESOLVED_IMPORT)
                            .at(*span),
                    );
                    continue;
                }
            }
        } else {
            continue;
        };
        for name in names {
            if explicit.contains(&name) {
                continue;
            }
            let entry = candidates.entry(name).or_default();
            if !entry.iter().any(|(t, _, _)| t == target) {
                entry.push((target.clone(), *is_pub, *span));
            }
        }
    }
    let mut synthesized: Vec<Item> = Vec::new();
    let mut sorted: Vec<_> = candidates.into_iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, sources) in sorted {
        if sources.len() > 1 {
            env.ambiguous
                .insert(name, sources.iter().map(|(t, _, _)| t.join("::")).collect());
            continue;
        }
        let (target, is_pub, span) = &sources[0];
        let target_str = target.join("::");
        if !index.modules.contains(&target_str) {
            // An enum glob: its variants rewrite like variant imports.
            if let Some((enum_name, module_path)) = target.split_last() {
                imported.push((
                    name.clone(),
                    module_path.join("::"),
                    enum_name.clone(),
                    name,
                    *span,
                ));
            }
            continue;
        }
        if let Some(module_path) = index
            .module_exports
            .get(&(target_str.clone(), name.clone()))
        {
            env.aliases.insert(name, module_path.clone());
            continue;
        }
        if index
            .formats
            .contains_key(&(target_str.clone(), name.clone()))
        {
            env.formats
                .insert(name.clone(), (target_str.clone(), name.clone()));
        }
        env.items
            .insert(name.clone(), format!("{target_str}::{name}"));
        synthesized.push(plain_import(
            &target_str,
            ident(&name, *span),
            None,
            *is_pub,
            true,
            *span,
        ));
    }
    for (module_path, enum_name, local, is_pub) in enum_imports {
        let span = enum_name.span;
        synthesized.push(plain_import(
            &module_path.join("::"),
            enum_name,
            local,
            is_pub,
            false,
            span,
        ));
    }
    for (local, module_path, enum_name, variant, span) in imported {
        let (target, hide) = variant_target(&module_path, &enum_name, &variant, &mut env.items);
        if hide {
            synthesized.push(plain_import(
                &module_path,
                ident(&enum_name, span),
                None,
                false,
                true,
                span,
            ));
        }
        env.names.insert(local, target);
    }
    module.items.extend(synthesized);
    env
}

/// The path an imported variant rewrites to. Patterns and the later stages
/// expect `Enum::Variant`, so that is the form whenever `Enum` names this
/// enum; when the name is free, the second result asks for an unseen,
/// lint-free import of the enum. A name taken by something else leaves the
/// full path.
fn variant_target(
    module_path: &str,
    enum_name: &str,
    variant: &str,
    items: &mut Names<String>,
) -> (Vec<String>, bool) {
    let full = format!("{module_path}::{enum_name}");
    let short = vec![enum_name.to_string(), variant.to_string()];
    match items.get(enum_name) {
        Some(existing) if *existing == full => (short, false),
        Some(_) => {
            let mut path: Vec<String> = module_path.split("::").map(str::to_string).collect();
            path.extend(short);
            (path, false)
        }
        None => {
            items.insert(enum_name.to_string(), full);
            (short, true)
        }
    }
}

/// A plain `use module::name;` item.
fn plain_import(
    module_path: &str,
    name: Ident,
    local: Option<Ident>,
    is_pub: bool,
    expanded: bool,
    span: Span,
) -> Item {
    Item::Using(Using {
        is_pub,
        kind: UsingKind::Import {
            base: Path {
                segments: module_path.split("::").map(|s| ident(s, span)).collect(),
                span,
            },
            names: vec![ImportName {
                via: Vec::new(),
                name,
                local,
                glob: false,
                expanded,
            }],
        },
        span,
    })
}

/// `base::via::name` as segment strings.
fn full_path(base: &Path, n: &ImportName) -> Vec<String> {
    base.segments
        .iter()
        .chain(n.via.iter())
        .map(|s| s.text.clone())
        .chain(std::iter::once(n.name.text.clone()))
        .collect()
}

/// The names that patterns end in.
#[derive(Default)]
struct PatternNames(Vec<String>);

impl walk::Visit for PatternNames {
    fn expr(&mut self, _: &mut Expr) -> bool {
        true
    }

    fn pattern(&mut self, pattern: &mut Pattern) {
        if let Pattern::Path(path) = pattern {
            if let Some(name) = path.segments.last() {
                self.0.push(name.text.clone());
            }
        }
    }
}

/// The names in a module that a pattern may name: constants, variants, value
/// parameters and what an import renames.
fn declared_values<'m>(module: &'m Module, out: &mut HashSet<&'m str>) {
    fn params<'m>(params: &'m Params, out: &mut HashSet<&'m str>) {
        let values = params.params.iter().filter(|param| param.is_value());
        out.extend(values.map(|param| param.name.text.as_str()));
    }
    fn members<'m>(items: &'m [ImplItem], out: &mut HashSet<&'m str>) {
        for member in items {
            match member {
                ImplItem::Const(constant) => {
                    out.insert(&constant.name.text);
                }
                ImplItem::Fn(function) => params(&function.generics, out),
                ImplItem::Block(block) => members(&block.items, out),
                _ => {}
            }
        }
    }
    let imports = module
        .block_uses
        .iter()
        .chain(module.items.iter().filter_map(|item| match item {
            Item::Using(using) => Some(using),
            _ => None,
        }));
    for using in imports {
        if let UsingKind::Import { names, .. } = &using.kind {
            let renamed = names.iter().filter_map(|name| name.local.as_ref());
            out.extend(renamed.map(|local| local.text.as_str()));
        }
    }
    for item in &module.items {
        match item {
            Item::Const(constant) => {
                out.insert(&constant.name.text);
            }
            Item::Enum(declaration) => {
                let variants = declaration.variants.iter();
                out.extend(variants.map(|variant| variant.name.text.as_str()));
            }
            Item::Fn(function) => params(&function.generics, out),
            Item::Trait(declaration) => {
                params(&declaration.params, out);
                for function in &declaration.items {
                    params(&function.generics, out);
                }
            }
            Item::Impl(implementation) => {
                params(&implementation.params, out);
                members(&implementation.items, out);
            }
            _ => {}
        }
    }
}

/// Record the constants that bodies in a scope name bare, and the names there
/// that hide a module's.
fn declare_members(members: &[ImplItem], env: &mut Env) {
    for member in members {
        match member {
            ImplItem::Let(l) => env.shadow.insert(l.name.text.clone(), ()),
            ImplItem::Fn(f) => env.shadow.insert(f.name.text.clone(), ()),
            ImplItem::Const(c) => env.values.insert(c.name.text.clone(), ()),
            _ => {}
        }
    }
}

/// Record the value parameters among `params`.
fn values(params: &Params, env: &mut Env) {
    for param in params.params.iter().filter(|param| param.is_value()) {
        env.values.insert(param.name.text.clone(), ());
    }
}

/// Rewrites the paths of one module.
struct Rewriter<'a> {
    index: &'a Index,
    /// Every module's scope, by module path.
    module: Vec<String>,
    /// Rewriting a substituted alias body: its `float[8..-23]` is the
    /// expansion of `float<32, 23>`, not a range the user wrote.
    generated: bool,
    /// Enums a block-level variant import needs visible: name -> module.
    hidden: RefCell<HashMap<String, String>>,
    /// Alias identities, not arguments: transformed recursion also has no finite type.
    expanding: &'a RefCell<HashSet<(String, String)>>,
    /// Only what patterns name is looked up; see [`name_patterns`].
    patterns: Option<Patterns<'a>>,
}

/// What [`name_patterns`] knows beside the imports.
#[derive(Clone, Copy)]
struct Patterns<'a> {
    file: crate::diag::FileId,
    constants: &'a ItemNames,
    /// The ports of the module's entities, which its implementations read.
    ports: &'a HashMap<String, Vec<String>>,
}

impl Rewriter<'_> {
    fn items(&self, items: &mut [Item], env: &Env, sink: &mut DiagnosticSink) {
        for item in items.iter_mut() {
            let bodies = matches!(
                item,
                Item::Fn(_) | Item::Impl(_) | Item::Trait(_) | Item::Const(_)
            );
            if self.patterns.is_some() && !bodies {
                continue;
            }
            match item {
                Item::Using(u) => {
                    if let UsingKind::Alias { ty, params, .. } = &mut u.kind {
                        let mut inner = env.inner();
                        for param in &params.params {
                            inner.shadow.insert(param.name.text.clone(), ());
                            inner.names.remove(&param.name.text);
                        }
                        self.params(params, &inner, sink);
                        self.ty(ty, &inner, sink);
                    }
                }
                Item::Const(c) => {
                    self.ty(&mut c.ty, env, sink);
                    self.expr(&mut c.value, env, sink);
                }
                Item::Fn(f) => self.function(f, env, sink),
                Item::ExternBlock { fns, .. } => {
                    for f in fns {
                        self.function(f, env, sink);
                    }
                }
                Item::Struct(s) => {
                    // A format struct is the plain family; its parameters
                    // live on as the alias `float<W, M>` (`format_struct_alias`).
                    if format_struct_alias(s).is_some() {
                        s.params.params.clear();
                        if let Some(Type::Indexed { index, .. }) = &mut s.base {
                            *index = None;
                        }
                    }
                    self.params(&mut s.params, env, sink);
                    if let Some(base) = &mut s.base {
                        self.ty(base, env, sink);
                    }
                    for field in &mut s.fields {
                        self.ty(&mut field.ty, env, sink);
                    }
                }
                Item::View(v) => {
                    self.params(&mut v.params, env, sink);
                    self.ty(&mut v.target, env, sink);
                }
                Item::Enum(e) => {
                    if let Some(repr) = &mut e.repr {
                        self.ty(repr, env, sink);
                    }
                    for variant in &mut e.variants {
                        if let Some(value) = &mut variant.value {
                            self.expr(value, env, sink);
                        }
                    }
                }
                Item::Entity(e) => {
                    self.params(&mut e.params, env, sink);
                    for port in &mut e.ports {
                        self.ty(&mut port.ty, env, sink);
                    }
                }
                Item::Impl(im) => {
                    let mut env = env.inner();
                    if let (Some(patterns), Type::Path(target)) = (self.patterns, &im.target) {
                        let entity = target.segments.last().map(|name| &name.text);
                        for port in entity
                            .and_then(|name| patterns.ports.get(name))
                            .into_iter()
                            .flatten()
                        {
                            env.shadow.insert(port.clone(), ());
                        }
                    }
                    values(&im.params, &mut env);
                    declare_members(&im.items, &mut env);
                    self.params(&mut im.params, &env, sink);
                    if let Some(trait_) = &mut im.trait_ {
                        self.path(trait_, &env, sink);
                    }
                    for arg in &mut im.trait_args {
                        self.generic_arg(arg, &env, sink);
                    }
                    self.ty(&mut im.target, &env, sink);
                    self.members(&mut im.items, &env, sink);
                }
                Item::Trait(t) => {
                    self.params(&mut t.params, env, sink);
                    for f in &mut t.items {
                        self.function(f, env, sink);
                    }
                }
                Item::AttrDecl(a) => {
                    self.ty(&mut a.ty, env, sink);
                    if let Some(default) = &mut a.default {
                        self.expr(default, env, sink);
                    }
                }
                Item::AttrBinding(b) => self.expr(&mut b.value, env, sink),
                Item::Macro(_) | Item::MacroCall { .. } => {}
            }
        }
    }

    fn members(&self, members: &mut [ImplItem], env: &Env, sink: &mut DiagnosticSink) {
        for member in members {
            match member {
                ImplItem::Type { .. } => {}
                ImplItem::Const(c) => {
                    self.ty(&mut c.ty, env, sink);
                    self.expr(&mut c.value, env, sink);
                }
                ImplItem::Let(l) => {
                    if let Some(ty) = &mut l.ty {
                        self.ty(ty, env, sink);
                    }
                    if let Some(value) = &mut l.value {
                        self.expr(value, env, sink);
                    }
                }
                ImplItem::Fn(f) => self.function(f, env, sink),
                ImplItem::Process(p) => self.block(&mut p.body, env, sink),
                ImplItem::Stmt(s) => {
                    let mut scope = env.inner();
                    self.stmt(s, &mut scope, sink);
                }
                ImplItem::AttrBinding(b) => self.expr(&mut b.value, env, sink),
                ImplItem::Attr(a) => {
                    self.ty(&mut a.ty, env, sink);
                    if let Some(value) = &mut a.default {
                        let mut scope = env.inner();
                        scope.shadow.insert("self".to_string(), ());
                        self.expr(value, &scope, sink);
                    }
                }
                ImplItem::Block(b) => {
                    let mut scope = env.inner();
                    declare_members(&b.items, &mut scope);
                    self.members(&mut b.items, &scope, sink);
                }
                ImplItem::ModeField { .. } => {}
            }
        }
    }

    fn function(&self, f: &mut FnDecl, env: &Env, sink: &mut DiagnosticSink) {
        let mut env = env.inner();
        values(&f.generics, &mut env);
        self.params(&mut f.generics, &env, sink);
        for p in &mut f.params {
            if p.is_self {
                env.shadow.insert("self".to_string(), ());
            }
            if let Some(ty) = &mut p.ty {
                self.ty(ty, &env, sink);
            }
            if let Some(name) = &p.name {
                env.shadow.insert(name.text.clone(), ());
            }
        }
        if let Some(ret) = &mut f.ret {
            self.ty(ret, &env, sink);
        }
        if let Some(body) = &mut f.body {
            self.block(body, &env, sink);
        }
    }

    fn params(&self, params: &mut Params, env: &Env, sink: &mut DiagnosticSink) {
        for p in &mut params.params {
            if let Some(bound) = &mut p.bound {
                self.ty(bound, env, sink);
            }
        }
    }

    fn block(&self, block: &mut Block, env: &Env, sink: &mut DiagnosticSink) {
        let mut scope = env.inner();
        for statement in &mut block.stmts {
            self.stmt(statement, &mut scope, sink);
        }
    }

    /// One statement. A `let` or a `use` changes the scope for the
    /// statements after it, which is why `env` is mutable here.
    fn stmt(&self, statement: &mut Stmt, env: &mut Env, sink: &mut DiagnosticSink) {
        match statement {
            // Left for the pass that rewrites the names it binds.
            Stmt::Use(u) if self.patterns.is_some() => self.block_use(&mut u.clone(), env, sink),
            Stmt::Use(u) => self.block_use(u, env, sink),
            Stmt::Process(p) => self.block(&mut p.body, env, sink),
            Stmt::Let(l) => {
                if let Some(ty) = &mut l.ty {
                    self.ty(ty, env, sink);
                }
                if let Some(value) = &mut l.value {
                    self.expr(value, env, sink);
                }
                env.shadow.insert(l.name.text.clone(), ());
                env.names.remove(&l.name.text);
            }
            Stmt::Assign {
                target,
                value,
                after,
                ..
            } => {
                self.expr(target, env, sink);
                self.expr(value, env, sink);
                if let Some(after) = after {
                    self.expr(after, env, sink);
                }
            }
            Stmt::If(iff) => self.if_stmt(iff, env, sink),
            Stmt::Match(m) => {
                self.expr(&mut m.scrutinee, env, sink);
                for arm in &mut m.arms {
                    self.pattern(&mut arm.pattern, env, sink);
                    self.block(&mut arm.body, env, sink);
                }
            }
            Stmt::For {
                var, range, body, ..
            } => {
                self.expr(range, env, sink);
                let mut inner = env.inner();
                inner.shadow.insert(var.text.clone(), ());
                inner.names.remove(&var.text);
                self.block(body, &inner, sink);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond, env, sink);
                self.block(body, env, sink);
            }
            Stmt::Expr(e) => self.expr(e, env, sink),
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.expr(value, env, sink);
                }
            }
        }
    }

    fn if_stmt(&self, iff: &mut IfStmt, env: &Env, sink: &mut DiagnosticSink) {
        self.expr(&mut iff.cond, env, sink);
        self.block(&mut iff.then, env, sink);
        match iff.else_.as_deref_mut() {
            Some(ElseBranch::Block(b)) => self.block(b, env, sink),
            Some(ElseBranch::If(inner)) => self.if_stmt(inner, env, sink),
            None => {}
        }
    }

    /// A `use` inside a block: every name it binds rewrites to its full path
    /// for the rest of the block.
    fn block_use(&self, u: &mut Using, env: &mut Env, sink: &mut DiagnosticSink) {
        let UsingKind::Import { base, names } = &mut u.kind else {
            return;
        };
        let Some(abs) = absolute_head(&base.segments, &self.module, sink) else {
            return;
        };
        base.segments = expand_aliases(abs, env, self.index);
        for n in names.iter() {
            let target = full_path(base, n);
            let target_str = target.join("::");
            if n.glob {
                let owner = target[..target.len() - 1].to_vec();
                let owner_str = owner.join("::");
                let glob_names = if self.index.modules.contains(&owner_str) {
                    self.index
                        .public
                        .get(&owner_str)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    owner
                        .split_last()
                        .and_then(|(l, m)| self.index.decls.get(&(m.join("::"), l.clone())))
                        .map(|d| d.variants.clone())
                        .unwrap_or_default()
                };
                let is_enum = !self.index.modules.contains(&owner_str);
                for name in glob_names {
                    if env.shadow.contains(&name) || env.names.contains(&name) {
                        continue;
                    }
                    let full = match owner.split_last() {
                        Some((enum_name, module_path)) if is_enum => {
                            self.variant(&module_path.join("::"), enum_name, &name, env)
                        }
                        _ => [owner.clone(), vec![name.clone()]].concat(),
                    };
                    env.names.insert(name, full);
                }
                continue;
            }
            let local = n.binding().text.clone();
            let owner = &target[..target.len() - 1];
            if let Some((enum_name, module_path)) = owner.split_last() {
                let module_str = module_path.join("::");
                if self
                    .index
                    .decls
                    .get(&(module_str.clone(), enum_name.clone()))
                    .map(|d| d.kind)
                    == Some(Kind::Enum)
                {
                    if n.name.text == "self" {
                        // The enum itself: `Local::X` reads as `Enum::X`.
                        let local = n
                            .local
                            .as_ref()
                            .map_or(enum_name.clone(), |l| l.text.clone());
                        let short = self.variant(&module_str, enum_name, "", env);
                        env.shadow.remove(&local);
                        env.aliases.insert(local, short[..short.len() - 1].to_vec());
                    } else {
                        let path = self.variant(&module_str, enum_name, &n.name.text, env);
                        env.shadow.remove(&local);
                        env.names.insert(local, path);
                    }
                    continue;
                }
            }
            if n.name.text == "self" || self.index.modules.contains(&target_str) {
                let module_path = if n.name.text == "self" {
                    target[..target.len() - 1].to_vec()
                } else {
                    target
                };
                let local = n
                    .local
                    .as_ref()
                    .map(|l| l.text.clone())
                    .unwrap_or_else(|| module_path.last().cloned().unwrap_or_default());
                env.aliases.insert(local, module_path);
                continue;
            }
            let owner = target[..target.len() - 1].join("::");
            if self
                .index
                .formats
                .contains_key(&(owner.clone(), n.name.text.clone()))
            {
                env.formats
                    .insert(local.clone(), (owner, n.name.text.clone()));
            }
            env.shadow.remove(&local);
            env.names.insert(local, target);
        }
    }

    /// A variant imported inside a block, as [`variant_target`] spells it;
    /// the enum, when it must become visible, is imported at module level.
    fn variant(
        &self,
        module_path: &str,
        enum_name: &str,
        variant: &str,
        env: &mut Env,
    ) -> Vec<String> {
        let mut hidden = self.hidden.borrow_mut();
        if let Some(full) = hidden.get(enum_name) {
            env.items
                .insert(enum_name.to_string(), format!("{full}::{enum_name}"));
        }
        if env.shadow.contains(enum_name) {
            return [module_path, enum_name, variant]
                .iter()
                .map(|s| s.to_string())
                .collect();
        }
        let (path, hide) = variant_target(module_path, enum_name, variant, &mut env.items);
        if hide {
            hidden.insert(enum_name.to_string(), module_path.to_string());
        }
        path
    }

    fn pattern(&self, pattern: &mut Pattern, env: &Env, sink: &mut DiagnosticSink) {
        match pattern {
            Pattern::Variant { path, fields, .. } => {
                self.path(path, env, sink);
                let nested: Vec<&mut Pattern> = match fields {
                    VariantPatterns::Tuple(elems) => elems.iter_mut().collect(),
                    VariantPatterns::Struct { fields, .. } => {
                        fields.iter_mut().map(|(_, pattern)| pattern).collect()
                    }
                };
                for pattern in nested {
                    self.pattern(pattern, env, sink);
                }
            }
            Pattern::Path(p) => match self.patterns {
                Some(patterns) => {
                    if let Some(named) = self.named(p, env, patterns, sink) {
                        *pattern = named;
                    }
                }
                None => self.path(p, env, sink),
            },
            Pattern::Or { alts, .. } => {
                for alt in alts {
                    self.pattern(alt, env, sink);
                }
            }
            Pattern::Bounds { lo, hi, .. } => {
                for bound in [lo, hi].into_iter().flatten() {
                    self.expr(bound, env, sink);
                }
            }
            Pattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern(elem, env, sink);
                }
            }
            Pattern::Wildcard
            | Pattern::BitPattern { .. }
            | Pattern::Range { .. }
            | Pattern::CharLit { .. } => {}
        }
    }

    fn generic_arg(&self, arg: &mut GenericArg, env: &Env, sink: &mut DiagnosticSink) {
        match arg {
            GenericArg::Positional(e) | GenericArg::Named { value: e, .. } => {
                self.expr(e, env, sink)
            }
            // `Word<self::length>(v)` reads the receiver, unless the module
            // declares a type of that name.
            GenericArg::PositionalType(Type::Path(p))
                if matches!(p.segments.as_slice(), [first, last]
                if first.text == "self"
                    && env.shadow.contains(&first.text)
                    && !self.index.decls.contains_key(&(
                        self.module.join("::"),
                        last.text.clone(),
                    ))) => {}
            GenericArg::PositionalType(t) | GenericArg::NamedType { ty: t, .. } => {
                self.ty(t, env, sink)
            }
        }
    }

    fn expr(&self, expression: &mut Expr, env: &Env, sink: &mut DiagnosticSink) {
        match expression {
            Expr::Int { .. }
            | Expr::SuffixLit { .. }
            | Expr::BitStrLit { .. }
            | Expr::CharLit { .. }
            | Expr::StrLit { .. } => {}
            Expr::Path(p) => {
                if let Some(first) = p.segments.first() {
                    if p.segments.len() > 1 && env.shadow.contains(&first.text) {
                        // Values, including the receiver, shadow module qualifiers.
                        return;
                    }
                }
                self.path(p, env, sink);
            }
            Expr::Field { base, .. } | Expr::SysAttr { base, .. } => self.expr(base, env, sink),
            Expr::Index { base, index, .. } => {
                self.expr(base, env, sink);
                self.expr(index, env, sink);
            }
            Expr::Range { lo, hi, .. } => {
                self.expr(lo, env, sink);
                self.expr(hi, env, sink);
            }
            Expr::PartialRange { lo, hi, .. } => {
                for bound in [lo, hi].into_iter().flatten() {
                    self.expr(bound, env, sink);
                }
            }
            Expr::Unary { rhs, .. } => self.expr(rhs, env, sink),
            Expr::Binary { lhs, rhs, .. } => {
                self.expr(lhs, env, sink);
                self.expr(rhs, env, sink);
            }
            Expr::IfExpr {
                cond, then, els, ..
            } => {
                self.expr(cond, env, sink);
                self.expr(then, env, sink);
                self.expr(els, env, sink);
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.expr(scrutinee, env, sink);
                for arm in arms {
                    self.pattern(&mut arm.pattern, env, sink);
                    self.block(&mut arm.body, env, sink);
                }
            }
            Expr::Call {
                callee,
                type_args,
                qualifier,
                args,
                span,
                ..
            } => {
                if let Some(qualifier) = qualifier {
                    self.ty(qualifier, env, sink);
                }
                if let Expr::Index { base, .. } = callee.as_ref() {
                    if let Expr::Path(p) = base.as_ref() {
                        self.reject_format_range(p, env, sink);
                    }
                }
                for arg in type_args.iter_mut() {
                    self.generic_arg(arg, env, sink);
                }
                // `float<32, 23>(x)`: the applied alias's constructor, as
                // `float[8..-23](x)`.
                let alias = match callee.as_ref() {
                    Expr::Path(p) if !type_args.is_empty() => {
                        self.format_alias(p, env).map(|alias| (p.clone(), alias))
                    }
                    _ => None,
                };
                if let Some((site, (key, alias))) = alias {
                    if let Some(body) =
                        self.expand_format(&site, &key, alias, type_args, *span, sink)
                    {
                        if let Some(constructor) = type_constructor(body) {
                            **callee = constructor;
                            type_args.clear();
                        }
                    }
                } else {
                    self.expr(callee, env, sink);
                }
                for arg in args {
                    self.expr(arg, env, sink);
                }
            }
            Expr::Construct {
                ty, args, spread, ..
            } => {
                if let Some(ty) = ty {
                    self.ty(ty, env, sink);
                }
                for arg in args {
                    if let Some(value) = &mut arg.value {
                        self.expr(value, env, sink);
                    }
                }
                if let Some(spread) = spread {
                    self.expr(spread, env, sink);
                }
            }
            Expr::Repeat { value, count, .. } => {
                self.expr(value, env, sink);
                self.expr(count, env, sink);
            }
            Expr::Concat { parts: items, .. }
            | Expr::Array { elems: items, .. }
            | Expr::Tuple { elems: items, .. } => {
                for item in items {
                    self.expr(item, env, sink);
                }
            }
        }
    }

    /// The variant or the constant a pattern's path names, as the pattern
    /// later passes read: the variant's whole path, or the one value of a
    /// constant (`(LIMIT)`). A local of the name hides either, as in Rust.
    fn named(
        &self,
        path: &Path,
        env: &Env,
        patterns: Patterns,
        sink: &mut DiagnosticSink,
    ) -> Option<Pattern> {
        let value = |path: &Path| {
            let value = Box::new(Expr::Path(path.clone()));
            Pattern::Bounds {
                lo: Some(value.clone()),
                hi: Some(value),
                span: path.span,
            }
        };
        let constant = || value(path);
        // The same name, at its span, under the item's whole path.
        let whole = |target: &[String]| {
            let span = path.segments[0].span;
            let head = Span {
                end: span.start,
                ..span
            };
            let mut segments: Vec<Ident> = target.iter().map(|name| ident(name, head)).collect();
            if let Some(name) = segments.last_mut() {
                name.span = span;
            }
            Path {
                segments,
                span: path.span,
            }
        };
        let target = match path.segments.as_slice() {
            // Another module's macro has named its own items by their paths.
            [_] if path.span.file != patterns.file => return None,
            [name] => {
                let name = &name.text;
                if env.shadow.contains(name) || crate::syntax::sum::is_bare_variant(name) {
                    return None;
                }
                if env.values.contains(name) {
                    return Some(constant());
                }
                if let Some(target) = env.names.get(name) {
                    // An imported variant's enum may be spelled as the
                    // module sees it.
                    match (target.as_slice(), env.items.get(&target[0])) {
                        ([_, variant], Some(owner)) => owner
                            .split("::")
                            .chain([variant.as_str()])
                            .map(str::to_string)
                            .collect(),
                        _ => target.clone(),
                    }
                } else if let Some(sources) = env.ambiguous.get(name) {
                    let names: Vec<String> = (sources[0].split("::"))
                        .chain([name.as_str()])
                        .map(str::to_string)
                        .collect();
                    let is_constant = self.is_constant(&names, patterns);
                    if is_constant || self.is_variant(&names) {
                        self.ambiguous(&path.segments[0], sources, sink);
                    }
                    if is_constant {
                        // As the first, so that it is reported once.
                        return Some(value(&whole(&names)));
                    }
                    names
                } else {
                    let item = env.items.get(name)?;
                    item.split("::").map(str::to_string).collect()
                }
            }
            [owner, name] if owner.text == "Self" => {
                return env.values.contains(&name.text).then(constant);
            }
            _ => {
                let path = absolute_head(&path.segments, &self.module, sink)?;
                let path = expand_aliases(path, env, self.index);
                let names: Vec<String> = path.into_iter().map(|name| name.text).collect();
                return self.is_constant(&names, patterns).then(constant);
            }
        };
        if self.is_constant(&target, patterns) {
            return Some(constant());
        }
        self.is_variant(&target)
            .then(|| Pattern::Path(whole(&target)))
    }

    fn is_constant(&self, path: &[String], patterns: Patterns) -> bool {
        path.split_last()
            .is_some_and(|(name, module)| patterns.constants.visible(&module.join("::"), name))
    }

    fn is_variant(&self, path: &[String]) -> bool {
        let [module @ .., owner, name] = path else {
            return false;
        };
        let owner = (module.join("::"), owner.clone());
        (self.index.decls.get(&owner)).is_some_and(|declared| declared.variants.contains(name))
    }

    /// Report a name that two globs bring.
    fn ambiguous(&self, name: &Ident, sources: &[String], sink: &mut DiagnosticSink) {
        sink.emit(
            Diagnostic::error(format!(
                "`{}` is ambiguous: both `{}::*` and `{}::*` import it",
                name.text, sources[0], sources[1]
            ))
            .with_code(codes::DUPLICATE_ITEM)
            .at(name.span)
            .help(format!(
                "import it explicitly: `use {}::{};`",
                sources[0], name.text
            )),
        );
    }

    /// Rewrite one path: absolute `self::`/`super::`, module aliases, and
    /// single names bound by variant, glob or block imports.
    fn path(&self, path: &mut Path, env: &Env, sink: &mut DiagnosticSink) {
        if self.patterns.is_some() {
            return;
        }
        let Some(abs) = absolute_head(&path.segments, &self.module, sink) else {
            return;
        };
        let mut segments = expand_aliases(abs, env, self.index);
        if let [only] = &segments[..] {
            if !env.shadow.contains(&only.text) {
                if let Some(target) = env.names.get(&only.text) {
                    // Later stages resolve by span, so the qualifiers get
                    // an empty span of their own and the name keeps its.
                    let span = only.span;
                    let head = Span {
                        end: span.start,
                        ..span
                    };
                    segments = target.iter().map(|s| ident(s, head)).collect();
                    if let Some(last) = segments.last_mut() {
                        last.span = span;
                    }
                } else if let Some(sources) = env.ambiguous.get(&only.text) {
                    self.ambiguous(only, sources, sink);
                    // Read it as the first, so the error does not cascade.
                    let span = only.span;
                    segments = sources[0]
                        .split("::")
                        .chain([only.text.as_str()])
                        .map(|s| {
                            ident(
                                s,
                                Span {
                                    end: span.start,
                                    ..span
                                },
                            )
                        })
                        .collect();
                    if let Some(last) = segments.last_mut() {
                        last.span = span;
                    }
                }
            }
        }
        path.segments = segments;
    }

    /// Rewrite type paths and format-struct applications.
    fn ty(&self, ty: &mut Type, env: &Env, sink: &mut DiagnosticSink) {
        if self.patterns.is_some() {
            return;
        }
        match ty {
            Type::Path(p) => self.path(p, env, sink),
            Type::Generic { base, args, span } => {
                for arg in args.iter_mut() {
                    self.generic_arg(arg, env, sink);
                }
                if let Type::Path(p) = base.as_mut() {
                    if let Some((key, alias)) = self.format_alias(p, env) {
                        let site = p.clone();
                        if let Some(body) =
                            self.expand_format(&site, &key, alias, args, *span, sink)
                        {
                            *ty = body;
                        }
                        return;
                    }
                }
                self.ty(base, env, sink);
            }
            Type::Indexed { base, index, .. } => {
                if let Type::Path(p) = base.as_ref() {
                    self.reject_format_range(p, env, sink);
                }
                self.ty(base, env, sink);
                if let Some(index) = index {
                    self.expr(index, env, sink);
                }
            }
            Type::View { view, target, .. } => {
                self.path(view, env, sink);
                self.ty(target, env, sink);
            }
            Type::Tuple { elems, .. } => {
                for elem in elems {
                    self.ty(elem, env, sink);
                }
            }
        }
    }

    /// A format applied to `args`: `float<32, 23>` is `float[8..-23]`.
    /// `None` after an
    /// arity error or recursive expansion.
    fn expand_format(
        &self,
        site: &Path,
        key: &(String, String),
        alias: &FormatAlias,
        args: &[GenericArg],
        span: Span,
        sink: &mut DiagnosticSink,
    ) -> Option<Type> {
        if args.len() != alias.params.len() {
            sink.emit(
                Diagnostic::error(format!(
                    "the generic type `{}` takes {} argument(s), not {}",
                    key.1,
                    alias.params.len(),
                    args.len()
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(span),
            );
            return None;
        }
        if !self.expanding.borrow_mut().insert(key.clone()) {
            sink.emit(
                Diagnostic::error(format!("alias `{}` is defined in terms of itself", key.1))
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(span)
                    .help("break the cycle: an alias cannot expand to itself"),
            );
            return None;
        }
        let mut bindings: HashMap<String, GenericArg> = HashMap::new();
        for (position, arg) in args.iter().enumerate() {
            match arg {
                GenericArg::Named { name, .. } | GenericArg::NamedType { name, .. } => {
                    bindings.insert(name.text.clone(), arg.clone());
                }
                _ => {
                    bindings.insert(alias.params[position].clone(), arg.clone());
                }
            }
        }
        let body = self.expand_format_body(site, key, alias, &bindings, sink);
        self.expanding.borrow_mut().remove(key);
        Some(body)
    }

    fn expand_format_body(
        &self,
        site: &Path,
        key: &(String, String),
        alias: &FormatAlias,
        bindings: &HashMap<String, GenericArg>,
        sink: &mut DiagnosticSink,
    ) -> Type {
        let mut body = alias.ty.clone();
        // The alias body is written in its own module.
        let alias_module: Vec<String> = key.0.split("::").map(str::to_string).collect();
        let home = Rewriter {
            generated: true,
            index: self.index,
            module: alias_module,
            hidden: RefCell::default(),
            expanding: self.expanding,
            patterns: None,
        };
        qualify_home(&mut body, &key.0, &alias.params, self.index);
        substitute_type(&mut body, bindings);
        // A format struct is named as the use site names it (`float`, or a
        // renamed import), so that import is the one in use.
        if let Type::Indexed { base, .. } = &mut body {
            **base = Type::Path(site.clone());
        }
        home.ty(&mut body, &Env::default(), sink);
        body
    }

    /// A format struct's range written by hand (`float[8..-23]`): its
    /// parameters are the format, so `[...]` keeps meaning an array's size or
    /// range.
    fn reject_format_range(&self, path: &Path, env: &Env, sink: &mut DiagnosticSink) {
        if self.generated {
            return;
        }
        if let Some((key, alias)) = self.format_alias(path, env) {
            sink.emit(
                Diagnostic::error(format!(
                    "`{}` takes its format as parameters, not an index range",
                    key.1
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(path.span)
                .help(format!("write `{}<{}>`", key.1, alias.params.join(", "))),
            );
        }
    }

    /// The format struct `path` names, if any.
    fn format_alias(&self, path: &Path, env: &Env) -> Option<((String, String), &FormatAlias)> {
        // Formats are for the pass that rewrites everything.
        if self.patterns.is_some() {
            return None;
        }
        let key = match &path.segments[..] {
            [only] if !env.shadow.contains(&only.text) => match env.formats.get(&only.text) {
                Some(key) => key.clone(),
                None => (self.module.join("::"), only.text.clone()),
            },
            [prefix @ .., last] if !prefix.is_empty() => {
                let abs = expand_aliases(prefix.to_vec(), env, self.index);
                (
                    abs.iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join("::"),
                    last.text.clone(),
                )
            }
            _ => return None,
        };
        self.index.formats.get(&key).map(|alias| (key, alias))
    }
}

/// Qualify the names a generic alias's body declares in its own module, so
/// the body means the same once substituted into another module:
/// `Packet<T>` in module `net` becomes `net::Packet<T>`.
fn qualify_home(ty: &mut Type, home: &str, params: &[String], index: &Index) {
    let qualify = |p: &mut Path| {
        if let [only] = &p.segments[..] {
            if !params.contains(&only.text)
                && index
                    .decls
                    .contains_key(&(home.to_string(), only.text.clone()))
            {
                let span = only.span;
                let mut segments: Vec<Ident> = home.split("::").map(|s| ident(s, span)).collect();
                segments.push(only.clone());
                p.segments = segments;
            }
        }
    };
    match ty {
        Type::Path(p) => qualify(p),
        Type::Generic { base, args, .. } => {
            qualify_home(base, home, params, index);
            for arg in args {
                if let GenericArg::PositionalType(t) | GenericArg::NamedType { ty: t, .. } = arg {
                    qualify_home(t, home, params, index);
                }
            }
        }
        Type::Indexed { base, .. } => qualify_home(base, home, params, index),
        Type::View { view, target, .. } => {
            qualify(view);
            qualify_home(target, home, params, index);
        }
        Type::Tuple { elems, .. } => {
            for elem in elems {
                qualify_home(elem, home, params, index);
            }
        }
    }
}

/// The constructor expression of a type: `float[8..-23]` as the callee
/// `float[8..-23](x)` is written with.
fn type_constructor(ty: Type) -> Option<Expr> {
    match ty {
        Type::Path(path) => Some(Expr::Path(path)),
        Type::Indexed {
            base,
            index: Some(index),
            span,
            ..
        } => Some(Expr::Index {
            base: Box::new(type_constructor(*base)?),
            index,
            span,
        }),
        _ => None,
    }
}

/// Replace a generic alias's parameters in its body with the arguments.
pub(crate) fn substitute_type(ty: &mut Type, bindings: &HashMap<String, GenericArg>) {
    match ty {
        Type::Path(p) => {
            if let [only] = &p.segments[..] {
                // A type argument, also one spelled as an expression
                // (`unsigned<8>`), takes the parameter's place.
                if let Some(argument) = bindings.get(&only.text).and_then(GenericArg::as_type) {
                    *ty = argument;
                }
            }
        }
        Type::Generic { base, args, .. } => {
            substitute_type(base, bindings);
            for arg in args {
                match arg {
                    GenericArg::Positional(e) | GenericArg::Named { value: e, .. } => {
                        substitute_expr(e, bindings)
                    }
                    GenericArg::PositionalType(t) | GenericArg::NamedType { ty: t, .. } => {
                        substitute_type(t, bindings)
                    }
                }
            }
        }
        Type::Indexed { base, index, .. } => {
            substitute_type(base, bindings);
            if let Some(index) = index {
                substitute_expr(index, bindings);
            }
        }
        Type::View { target, .. } => substitute_type(target, bindings),
        Type::Tuple { elems, .. } => {
            for elem in elems {
                substitute_type(elem, bindings);
            }
        }
    }
}

/// Replace value parameters (`W` in `unsigned<W>`) with the arguments.
fn substitute_expr(expression: &mut Expr, bindings: &HashMap<String, GenericArg>) {
    match expression {
        Expr::Path(p) => {
            if let [only] = &p.segments[..] {
                match bindings.get(&only.text) {
                    Some(GenericArg::Positional(e)) | Some(GenericArg::Named { value: e, .. }) => {
                        *expression = e.clone();
                    }
                    // A call's name argument (`float<W, M>(x)`) parses as a type.
                    Some(GenericArg::PositionalType(Type::Path(path))) => {
                        *expression = Expr::Path(path.clone());
                    }
                    // `unsigned<8>` parses as a type too; in an expression
                    // position it is the indexed form, `unsigned` at `8`.
                    Some(GenericArg::PositionalType(Type::Indexed {
                        base,
                        index: Some(index),
                        span,
                        ..
                    })) => {
                        if let Type::Path(path) = base.as_ref() {
                            *expression = Expr::Index {
                                base: Box::new(Expr::Path(path.clone())),
                                index: index.clone(),
                                span: *span,
                            };
                        }
                    }
                    _ => {}
                }
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            substitute_expr(lhs, bindings);
            substitute_expr(rhs, bindings);
        }
        Expr::Unary { rhs, .. } => substitute_expr(rhs, bindings),
        Expr::Range { lo, hi, .. } => {
            substitute_expr(lo, bindings);
            substitute_expr(hi, bindings);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                substitute_expr(arg, bindings);
            }
        }
        Expr::IfExpr {
            cond, then, els, ..
        } => {
            substitute_expr(cond, bindings);
            substitute_expr(then, bindings);
            substitute_expr(els, bindings);
        }
        _ => {}
    }
}
