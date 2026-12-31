//! Name resolution and module system for siox Phase 1 (spec Stage 3).
//!
//! Resolves identifiers to declarations: top-level item names, `use`
//! imports/aliases, `::` path resolution, associated items (`State::Idle`),
//! impl/instance type names, and attribute names. Each declaration gets a
//! compilation-local [`DefId`]; every resolved use-site is recorded by span so later
//! stages (types, elaboration) can look up what a name refers to.
//!
//! Acceptance (spec Stage 3):
//! - unknown names reported ([`crate::diag::codes::UNKNOWN_NAME`])
//! - duplicate items reported ([`crate::diag::codes::DUPLICATE_ITEM`])
//! - attribute usage fails if the attribute was not declared/imported
//! - associated paths like `State::Idle` resolve correctly
//!
//! Phase-1 scope notes:
//! - The kernel base types (`integer`, `real`, `Char`) are seeded as builtins.
//!   Digital scalars such as `Bit`, `Logic`, and `Bool` resolve from std like
//!   any user enum.
//! - Type references, enum-variant paths, and attribute names are resolved
//!   strictly (an unknown one is an error). Plain value identifiers (signals,
//!   ports, locals) are resolved best-effort and never produce a false
//!   "unknown name" — full value/port/field scoping lands with type checking.
//! - Lookup is module-aware: loaded modules do not leak declarations into one
//!   another, imports bind the exact named module, and qualified paths select
//!   that module. Declarations retain that identity through their downstream
//!   semantic tables. Several source files may belong to the same module and
//!   therefore share its private declarations.

use std::collections::{HashMap, HashSet};

use crate::diag::{codes, Diagnostic, DiagnosticSink, FastMap, Span};
use crate::syntax::ast::*;
use crate::syntax::Module;

pub mod attributes;
pub(crate) mod declarations;
mod families;
#[path = "library/resolved.rs"]
mod library;

/// Materialize alias applications/constructors after resolution and before metadata
/// attachment/type checking. Copied paths retain their definition-site IDs;
/// this pass never resolves generated names in the caller's scope.
pub fn normalize_aliases(modules: &mut [Module], resolved: &Resolved, sink: &mut DiagnosticSink) {
    declarations::expand::normalize_aliases(modules, resolved, sink);
}

/// Trait names the compiler itself provides: the hooks expression syntax
/// dispatches to, including the named operator traits (`Add`, … `Not`, spec
/// 3.25) and `BinaryOperator` for user symbols. They stay reachable as
/// builtins even when std declares a trait with the same spelling, so a
/// user module never has to import them to write an `impl`.
const COMPILER_TRAITS: &[&str] = &[
    "Add",
    "Sub",
    "Mul",
    "Div",
    "Rem",
    "Shl",
    "Shr",
    "And",
    "Or",
    "Not",
    "Neg",
    "BinaryOperator",
    "UnaryOperator",
    "Prefix",
    "Suffix",
    "Index",
    "IndexAssign",
    "Boolean",
    "Resolve",
    "Default",
    "From",
    "Assign",
    "LogicEncoding",
    "Eq",
    "Ord",
];

/// The lang role of each compiler hook trait, by its builtin fallback's name.
fn trait_role(name: &str) -> Option<&'static str> {
    Some(match name {
        "Add" => "add",
        "Sub" => "sub",
        "Mul" => "mul",
        "Div" => "div",
        "Rem" => "rem",
        "Shl" => "shl",
        "Shr" => "shr",
        "And" => "and",
        "Or" => "or",
        "Not" => "not",
        "Neg" => "neg",
        "BinaryOperator" => "binary_operator",
        "UnaryOperator" => "unary_operator",
        "Prefix" => "prefix",
        "Suffix" => "suffix",
        "Index" => "index",
        "IndexAssign" => "index_assign",
        "Boolean" => "boolean",
        "Resolve" => "resolve",
        "Default" => "default",
        "From" => "from",
        "Assign" => "assign",
        "LogicEncoding" => "logic_encoding",
        "Eq" => "eq",
        "Ord" => "ord",
        _ => return None,
    })
}

/// Whether `module` is part of the language's own library, `core` or `std`:
/// not linted, and allowed to shadow nothing a user declares.
pub(crate) fn is_library_module(module: &str) -> bool {
    ["core", "std"].iter().any(|root| {
        module == *root
            || module
                .strip_prefix(root)
                .is_some_and(|rest| rest.starts_with("::"))
    })
}

/// The preludes every module sees, in lookup order.
const PRELUDES: [&str; 2] = ["core::prelude", "std::prelude"];

/// Whether one resolved declaration is the language's canonical hook trait:
/// the lang item (or builtin fallback) for one of the compiler's traits. A
/// matching leaf in a user module is an ordinary namespaced trait, just as it
/// would be in Rust; spelling alone must not grant compiler semantics.
pub(crate) fn compiler_trait_key(resolved: &Resolved, id: DefId) -> Option<&'static str> {
    let role = resolved.lang_of(id)?;
    COMPILER_TRAITS
        .iter()
        .copied()
        .find(|name| trait_role(name) == Some(role))
}

pub(crate) fn is_compiler_trait(resolved: &Resolved, id: DefId) -> bool {
    compiler_trait_key(resolved, id).is_some()
}

/// Whether an applied attribute is the `#[test]` directive. Directives are
/// built in, as rustc's are: `#[test]` resolves to the compiler's own `test`
/// (the `test` lang item), never to an `attr` in scope, and takes no value. A
/// user's `attr test for X = …;` is metadata and never makes a test. Keeping
/// this check here gives type checking, elaboration, digital IR and test
/// planning one rule.
pub(crate) fn is_enabled_std_test_attribute(resolved: &Resolved, attr: &Attr) -> bool {
    is_directive(resolved, attr, "test")
}

/// Whether an applied attribute is the built-in directive `name`.
fn is_directive(resolved: &Resolved, attr: &Attr, name: &str) -> bool {
    attr.directive
        && attr.value.is_none()
        && resolved
            .resolved(attr.name.span)
            .is_some_and(|id| resolved.lang_of(id) == Some(name))
}

/// What the directives beside `#[test]` ask of the test runner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TestDirectives {
    /// `#[should_fail]`: the test passes exactly when it fails.
    pub should_fail: bool,
    /// `#[ignore]`: the test is counted, and runs only when asked for.
    pub ignore: bool,
}

impl TestDirectives {
    /// The directives in an entity's attributes.
    pub(crate) fn of(resolved: &Resolved, attrs: &[Attr]) -> Self {
        let has = |name| attrs.iter().any(|attr| is_directive(resolved, attr, name));
        Self {
            should_fail: has("should_fail"),
            ignore: has("ignore"),
        }
    }
}

mod identity;
mod orphans;
pub use identity::{
    CrateIdentity, DefinitionNamespace, DefinitionPath, PersistentDefId, PersistentReference,
};

/// Compilation-local index for a resolved declaration, not a persistent identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DefId(pub u32);

/// What kind of thing a [`DefId`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefKind {
    /// Compiler-provided type, operator hook, or attribute (`integer`,
    /// `Add`, `top`, ...).
    Builtin,
    /// A `struct` declaration.
    Struct,
    /// A `view` declaration.
    View,
    /// An `enum` declaration.
    Enum,
    /// One variant of an enum, owned by it via [`DefInfo::parent`].
    EnumVariant,
    /// An `entity` declaration.
    Entity,
    /// A `trait` declaration.
    Trait,
    /// A `const` declaration, at module scope or in an impl.
    Const,
    /// A module-level function (inlined at lowering; const-evaluable).
    Fn,
    /// A `type Name = Type;` alias, transparent rather than nominal.
    TypeAlias,
    /// Declared metadata attribute (`attr top: Bool for entity;`).
    Attr,
    /// Generic/elaboration parameter (`<W: integer>`).
    Param,
    /// `let`/`const`/method/mode-field name local to an impl or block.
    Local,
}

/// Whether an explicit generic binder denotes a type or an elaboration value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParameterKind {
    Type,
    Value,
}

/// Metadata for one declaration.
#[derive(Clone, Debug)]
pub struct DefInfo {
    /// The declared name, unqualified.
    pub name: String,
    /// Declaring module path. `None` only for compiler builtins.
    pub module: Option<String>,
    /// What kind of declaration this is.
    pub kind: DefKind,
    /// Whether it is visible outside its declaring module.
    pub is_pub: bool,
    /// Declaration site, or `None` for builtins.
    pub span: Option<Span>,
    /// Owning definition, e.g. the enum a variant belongs to.
    pub parent: Option<DefId>,
}

/// One `use` import, recorded so the unused-import lint can run after
/// every reference has been resolved.
#[derive(Clone)]
struct ImportSite {
    /// Span of the imported name.
    span: Span,
    /// Definition the import names.
    id: DefId,
    /// Whether the import passed its visibility check. An inaccessible
    /// import is already an error, so it must not also be reported unused.
    accessible: bool,
    /// Brought in by a glob, which is not reported unused name by name, or
    /// re-exported with `pub use`, which other modules may use: as in Rust,
    /// neither is linted.
    exempt: bool,
}

/// The result of resolving a set of modules: the definition table plus a map
/// from every resolved name-use site (keyed by its span) to its [`DefId`].
#[derive(Default)]
pub struct Resolved {
    /// Portable item keys. Body locals use owner-local indices in future typed metadata.
    persistent: Vec<Option<PersistentDefId>>,
    /// Impl/process scopes keyed locally by span, persistently by declaration path.
    scope_ids: HashMap<Span, PersistentDefId>,
    /// Local definition -> (owning body, owner-local binding index).
    body_bindings: HashMap<DefId, (BindingOwner, usize)>,
    /// Every definition, indexed by [`DefId`].
    defs: Vec<DefInfo>,
    /// Each definition's [`Resolved::qualified_name`], built once with it so
    /// lookups can lend it instead of formatting a new string every time.
    qualified: Vec<String>,
    /// Name-use site, keyed by span, to the definition it resolves to.
    uses: FastMap<Span, DefId>,
    /// Selected enum owners that differ from the inherited variant's parent.
    /// Ordinary variants need no entry: their declaration already owns the fact.
    variant_owner_overrides: FastMap<Span, DefId>,
    /// Resolved members, including inheritance; identity needs no numeric encoding.
    enum_variants: FastMap<DefId, FastMap<String, DefId>>,
    /// Kernel declarations retain their resolver identities after library loading.
    builtins: FastMap<String, DefId>,
    /// Declaration site, keyed by span, to the definition it introduces.
    declarations: FastMap<Span, DefId>,
    /// Known kinds of explicit generic binders; absent recovery bindings stay unknown.
    parameter_kinds: HashMap<DefId, ParameterKind>,
    /// Signature binders in declaration order, used by portable type applications.
    definition_parameters: HashMap<DefId, Vec<DefId>>,
    /// Views with one module-local name share an overload-group identity.
    view_groups: HashMap<DefId, DefId>,
    /// Entity interface members, distinct even when modules/types share names.
    ports: HashMap<(DefId, String), DefId>,
    /// Lang items: the role name `core`/`std` gave a declaration with
    /// `attr lang for X = "role";`, to that declaration.
    lang: FastMap<String, DefId>,
    /// The reverse of `lang`, including the builtin fallbacks.
    lang_of: FastMap<DefId, String>,
    /// Compiler-provided attribute fallbacks, distinct from source declarations.
    builtin_attrs: HashMap<String, DefId>,
    /// Transparent aliases whose normalized head denotes an entity.
    entity_aliases: HashMap<DefId, DefId>,
    /// Bare receiver fields retained by source span until AST rewriting.
    implicit_fields: HashMap<Span, String>,
    /// Qualified accesses selected as attributes rather than namespace members.
    attribute_accesses: HashSet<Span>,
    /// The generated struct each tuple arity lowers to.
    tuple_structs: HashMap<usize, DefId>,
    /// The files of modules that were compiled before this unit.
    imported: ImportedFiles,
}

/// Files whose modules are resolved and checked already. A fact of one build, which
/// a compiled library does not hold.
#[derive(Clone, Default)]
struct ImportedFiles(HashSet<crate::diag::FileId>);

impl Resolved {
    pub(crate) fn parameter_kind(&self, parameter: DefId) -> Option<ParameterKind> {
        self.parameter_kinds.get(&parameter).copied()
    }

    pub(crate) fn definition_parameters(&self, owner: DefId) -> &[DefId] {
        self.definition_parameters
            .get(&owner)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn port(&self, owner: DefId, name: &str) -> Option<DefId> {
        self.ports.get(&(owner, name.to_owned())).copied()
    }

    pub(crate) fn view_group(&self, view: DefId) -> Option<DefId> {
        self.view_groups.get(&view).copied()
    }

    /// Take everything so far, `modules`, as done: a unit resolved on top of this
    /// refers to it and changes none of it.
    pub(crate) fn import(&mut self, modules: &[Module]) {
        self.imported.0 = file_modules(modules).into_keys().collect();
        // Rewrites that were made.
        self.implicit_fields.clear();
        self.attribute_accesses.clear();
    }

    /// Whether `module` was resolved and checked before this unit.
    pub(crate) fn is_imported(&self, module: &Module) -> bool {
        self.imported.0.contains(&module.span.file)
    }

    fn insert_definition(&mut self, definition: DefInfo) -> DefId {
        let id = DefId(self.defs.len() as u32);
        if definition.kind == DefKind::View {
            self.view_groups.insert(id, id);
        }
        if let Some(span) = definition.span {
            self.declarations.insert(span, id);
        }
        self.qualified.push(match &definition.module {
            Some(module) => format!("{module}::{}", definition.name),
            None => definition.name.clone(),
        });
        self.defs.push(definition);
        id
    }

    /// Extend phase facts for compiler-generated declarations without renumbering source IDs.
    pub(crate) fn register_generated_definition(
        &mut self,
        definition: DefInfo,
        parameter_kind: Option<ParameterKind>,
    ) -> DefId {
        debug_assert_eq!(definition.kind == DefKind::Param, parameter_kind.is_some());
        let id = self.insert_definition(definition);
        if let Some(kind) = parameter_kind {
            self.parameter_kinds.insert(id, kind);
        }
        id
    }

    /// Record the generated struct a tuple of `arity` elements lowers to.
    pub(crate) fn register_tuple_struct(&mut self, arity: usize, id: DefId) {
        self.tuple_structs.insert(arity, id);
    }

    /// The generated struct a tuple of `arity` elements lowers to.
    pub(crate) fn tuple_struct(&self, arity: usize) -> Option<DefId> {
        self.tuple_structs.get(&arity).copied()
    }

    /// Generated references have their own source spans, distinct from checked user uses.
    pub(crate) fn register_generated_use(&mut self, span: Span, id: DefId) {
        debug_assert!(self.def(id).is_some());
        let previous = self.uses.insert(span, id);
        debug_assert!(previous.is_none() || previous == Some(id));
    }

    pub(crate) fn entity_id(&self, id: DefId) -> Option<DefId> {
        if self.kind_of(id) == Some(DefKind::Entity) {
            Some(id)
        } else {
            self.entity_aliases.get(&id).copied()
        }
    }
    pub(crate) fn builtin_attribute(&self, name: &str) -> Option<DefId> {
        self.builtin_attrs.get(name).copied()
    }
    /// The receiver field a bare name at `span` stands for, if it is one:
    /// `value` inside a method of a struct with a `value` field.
    pub fn implicit_field(&self, span: Span) -> Option<&str> {
        self.implicit_fields.get(&span).map(String::as_str)
    }

    /// Persistent item/generic-parameter identity, independent of source paths and
    /// definition allocation order. Body locals return None; they must not be
    /// serialized as global item IDs.
    pub fn persistent_id(&self, id: DefId) -> Option<&PersistentDefId> {
        self.persistent.get(id.0 as usize)?.as_ref()
    }

    /// Reference an item or a function/process value binding without persisting
    /// session DefIds/spans. Unknown and unowned local scopes return None.
    pub fn persistent_reference(&self, id: DefId) -> Option<PersistentReference<'_>> {
        if let Some(item) = self.persistent_id(id) {
            return Some(PersistentReference::Item(item));
        }
        let (owner, index) = self.body_bindings.get(&id)?;
        Some(PersistentReference::Local {
            owner: match owner {
                BindingOwner::Function(owner) => self.persistent_id(*owner)?,
                BindingOwner::Process(span) => self.process_id(*span)?,
            },
            index: *index,
        })
    }

    /// Persistent owner for an impl block, without allocating a fake global name.
    pub fn implementation_id(&self, span: Span) -> Option<&PersistentDefId> {
        self.scope_ids
            .get(&span)
            .filter(|id| matches!(id.path, DefinitionPath::Implementation { .. }))
    }

    /// Source process owner, separate from elaborated runtime process/instance IDs.
    pub fn process_id(&self, span: Span) -> Option<&PersistentDefId> {
        self.scope_ids
            .get(&span)
            .filter(|id| !matches!(id.path, DefinitionPath::Implementation { .. }))
    }

    /// The declaration that plays `role` for the compiler (`"operator"`,
    /// `"bool"`, `"test"`, …): a lang item, or its builtin fallback when no
    /// library declares one.
    pub fn lang(&self, role: &str) -> Option<DefId> {
        self.lang.get(role).copied()
    }

    /// Bind a lang role in a unit-test fixture that declares its library
    /// types in a user module, where `attr lang` is reserved.
    #[cfg(test)]
    pub(crate) fn bind_lang(&mut self, role: &str, id: DefId) {
        self.lang.insert(role.to_string(), id);
        self.lang_of.insert(id, role.to_string());
    }

    /// The compiler role `id` plays, if it is a lang item.
    pub fn lang_of(&self, id: DefId) -> Option<&str> {
        self.lang_of.get(&id).map(String::as_str)
    }

    /// A compiler fallback and the declaration that registered its role
    /// share a semantic hook. Ordinary declarations keep their own IDs.
    pub(crate) fn canonical_lang_item(&self, id: DefId) -> DefId {
        self.lang_of(id)
            .and_then(|role| self.lang(role))
            .unwrap_or(id)
    }

    /// Metadata for `id`, or `None` if it is not from this resolution.
    pub fn def(&self, id: DefId) -> Option<&DefInfo> {
        self.defs.get(id.0 as usize)
    }

    /// Every definition, indexed by [`DefId`].
    pub fn defs(&self) -> &[DefInfo] {
        &self.defs
    }

    /// The declaration a use-site (identified by its span) resolved to.
    pub fn resolved(&self, span: Span) -> Option<DefId> {
        self.uses.get(&span).copied()
    }

    /// The definition declared at an AST declaration span. Unlike
    /// [`Self::resolved`], this addresses the declaration itself rather than a
    /// reference to it, so downstream phases never need to rediscover an item
    /// by its leaf spelling.
    pub fn declared(&self, span: Span) -> Option<DefId> {
        self.declarations.get(&span).copied()
    }

    /// Stable namespaced spelling for a definition. Diagnostics generally use
    /// the shorter [`DefInfo::name`]; semantic registries use this key until
    /// they can store [`DefId`] directly.
    pub fn qualified_name(&self, id: DefId) -> Option<String> {
        self.qualified_name_str(id).map(str::to_owned)
    }

    /// [`Resolved::qualified_name`], borrowed.
    pub fn qualified_name_str(&self, id: DefId) -> Option<&str> {
        self.qualified.get(id.0 as usize).map(String::as_str)
    }

    /// What kind of thing `id` names, or `None` if it is unknown here.
    pub fn kind_of(&self, id: DefId) -> Option<DefKind> {
        self.def(id).map(|d| d.kind)
    }

    /// The enum selected by a variant path, including inherited variants and
    /// Boolean literals whose compiler role is independent of lexical scope.
    pub(crate) fn enum_owner(&self, path: &Path) -> Option<DefId> {
        let variant = self.def(self.resolved(path.span)?)?;
        if variant.kind != DefKind::EnumVariant {
            return None;
        }
        self.variant_owner_overrides
            .get(&path.span)
            .copied()
            .or(variant.parent)
    }

    pub(crate) fn enum_variant(&self, owner: DefId, name: &str) -> Option<DefId> {
        self.enum_variants.get(&owner)?.get(name).copied()
    }

    pub(crate) fn builtin(&self, name: &str) -> Option<DefId> {
        self.builtins.get(name).copied()
    }

    /// The kernel name `id` declares, when it is a kernel builtin: a user
    /// declaration spelled like one is not.
    pub(crate) fn builtin_name(&self, id: DefId) -> Option<&str> {
        let name = self.def(id)?.name.as_str();
        (self.builtin(name) == Some(id)).then_some(name)
    }
}

/// Resolve a crate's worth of parsed modules.
pub fn resolve(modules: &mut [Module], sink: &mut DiagnosticSink) -> Resolved {
    let name = modules
        .first()
        .and_then(|module| module.path.segments.first())
        .map_or("siox", |name| name.text.as_str())
        .to_string();
    resolve_with_crate(modules, sink, &CrateIdentity::new(&name, ""))
}

/// Resolve with an explicit compilation-unit identity for future external metadata.
pub fn resolve_with_crate(
    modules: &mut [Module],
    sink: &mut DiagnosticSink,
    crate_identity: &CrateIdentity,
) -> Resolved {
    resolve_with_module_crates(modules, sink, crate_identity, &HashMap::new())
}

/// Resolve source modules with explicit owners, separate from their import paths.
pub fn resolve_with_module_crates(
    modules: &mut [Module],
    sink: &mut DiagnosticSink,
    crate_identity: &CrateIdentity,
    module_crates: &HashMap<String, CrateIdentity>,
) -> Resolved {
    resolve_mounted_modules(
        modules,
        sink,
        crate_identity,
        module_crates,
        &HashMap::new(),
        Resolved::default(),
    )
}

/// Mounts participate in lookup; the original path participates in identity.
pub(crate) fn resolve_mounted_modules(
    modules: &mut [Module],
    sink: &mut DiagnosticSink,
    crate_identity: &CrateIdentity,
    module_crates: &HashMap<String, CrateIdentity>,
    source_module_names: &HashMap<String, String>,
    base: Resolved,
) -> Resolved {
    let (resolved, vector_families) = resolve_names(
        modules,
        sink,
        crate_identity,
        module_crates,
        source_module_names,
        base,
    );
    families::normalize(modules, &resolved, &vector_families, sink);
    rewrite_attribute_accesses(modules, &resolved);
    resolved
}
fn rewrite_attribute_accesses(modules: &mut [Module], resolved: &Resolved) {
    for module in modules {
        if resolved.is_imported(module) {
            continue;
        }
        for item in &mut module.items {
            crate::syntax::walk::walk_item(item, &mut |expression| {
                if let Expr::Call { type_args, .. } = expression {
                    for argument in type_args {
                        if let GenericArg::PositionalType(Type::Path(path)) = argument {
                            if resolved.attribute_accesses.contains(&path.span) {
                                *argument = GenericArg::Positional(Expr::Path(path.clone()));
                            }
                        }
                    }
                } else if let Expr::Path(path) = expression {
                    if resolved.attribute_accesses.contains(&path.span) {
                        let span = path.span;
                        let mut prefix = path.clone();
                        let attribute = prefix.segments.pop().expect("qualified attribute");
                        prefix.span =
                            prefix.segments[0]
                                .span
                                .to(prefix.segments.last().unwrap().span);
                        *expression = Expr::SysAttr {
                            base: Box::new(Expr::Path(prefix)),
                            attr: attribute,
                            span,
                        };
                    } else if path.segments.len() >= 2 && path.segments[0].text == "Self" {
                        let at = path.segments[0].span;
                        if let Some(owner) = resolved.resolved(at).filter(|id| {
                            !matches!(resolved.kind_of(*id), Some(DefKind::Local | DefKind::Param))
                        }) {
                            if let Some(name) = resolved.qualified_name_str(owner) {
                                let mut segments: Vec<_> = name
                                    .split("::")
                                    .map(|text| Ident {
                                        text: text.to_string(),
                                        span: at,
                                    })
                                    .collect();
                                segments.extend(path.segments.drain(1..));
                                path.segments = segments;
                            }
                        }
                    }
                }
                true
            });
        }
    }
}

/// The declared module of every source file, a `#[derive]`d impl's file
/// included: it belongs to the module it was written for, so what is private
/// there is not foreign to it.
pub(crate) fn file_modules(modules: &[Module]) -> HashMap<crate::diag::FileId, String> {
    modules
        .iter()
        .flat_map(|module| {
            let path = crate::syntax::item_names::module_name(module);
            std::iter::once(module.span.file)
                .chain(module.derived_files.iter().copied())
                .map(move |file| (file, path.clone()))
        })
        .collect()
}

fn resolve_names(
    modules: &[Module],
    sink: &mut DiagnosticSink,
    crate_identity: &CrateIdentity,
    module_crates: &HashMap<String, CrateIdentity>,
    source_module_names: &HashMap<String, String>,
    base: Resolved,
) -> (Resolved, HashSet<DefId>) {
    let mut r = Resolver::new(sink);
    r.imported_definitions = base.defs.len();
    r.decl_param_order = base.definition_parameters.clone();
    r.out = base;
    r.seed_builtins();
    r.type_attribute_names = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| {
            if let Item::Impl(implementation) = item {
                Some(implementation)
            } else {
                None
            }
        })
        .flat_map(|implementation| &implementation.items)
        .filter_map(|item| {
            if let ImplItem::Attr(attribute) = item {
                Some(attribute.name.text.clone())
            } else {
                None
            }
        })
        .collect();
    r.loaded_modules = modules
        .iter()
        .map(|m| {
            m.path
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("::")
        })
        .collect();
    r.file_modules = file_modules(modules);
    for m in modules {
        r.set_current_module(m);
        for item in &m.items {
            r.collect_item(item);
        }
    }
    // Resolve direct imports first, then public re-export chains. Collection
    // has already seen every declaration, so source order is irrelevant; the
    // bounded fixed point is only for `module facade; pub use base::{T}`.
    for _ in 0..=modules.len() {
        let mut progress = false;
        for m in modules {
            r.set_current_module(m);
            for item in &m.items {
                progress |= r.resolve_imports(item, false);
            }
        }
        if !progress {
            break;
        }
    }
    r.collect_lang_items(modules);
    for m in modules {
        r.set_current_module(m);
        for item in &m.items {
            r.resolve_imports(item, true);
        }
    }
    // Concrete aliases can name an enum's base. Resolve their heads before
    // inherited variant paths in bodies, without emitting duplicate diagnostics.
    for m in modules {
        r.set_current_module(m);
        for item in &m.items {
            let head = match item {
                Item::Enum(enumeration) => enumeration.repr.as_ref(),
                Item::Using(Using {
                    kind: UsingKind::Alias { params, ty, .. },
                    ..
                }) if params.params.is_empty() => Some(ty),
                _ => None,
            };
            if let Some(path) = head.and_then(type_head_path) {
                r.pre_resolve_type_path(path);
            }
        }
    }
    r.inherit_enum_variants(modules);
    for module in modules {
        r.set_current_module(module);
        for item in &module.items {
            if let Item::Impl(implementation) = item {
                if let Some(head) = type_head_path(&implementation.target) {
                    if head.segments.len() == 1
                        && implementation
                            .params
                            .params
                            .iter()
                            .any(|parameter| parameter.name.text == head.segments[0].text)
                    {
                        continue;
                    }
                    let owner = match head.segments.as_slice() {
                        [name] => r.lookup_beyond_fields(&name.text),
                        [prefix @ .., name] => {
                            let module = prefix
                                .iter()
                                .map(|name| name.text.as_str())
                                .collect::<Vec<_>>()
                                .join("::");
                            r.lookup_module_export(&module, &name.text, false)
                        }
                        [] => None,
                    };
                    if let Some(owner) = owner {
                        for member in &implementation.items {
                            let name = match member {
                                ImplItem::Const(constant) => &constant.name,
                                ImplItem::Fn(function) => &function.name,
                                _ => continue,
                            };
                            r.associated_values.insert((owner, name.text.clone()));
                        }
                    }
                }
            }
        }
    }
    for m in modules {
        for item in &m.items {
            if let Item::Struct(structure) = item {
                if let Some(id) = r.out.declared(structure.name.span) {
                    let names = structure
                        .fields
                        .iter()
                        .map(|f| f.name.text.clone())
                        .collect();
                    r.struct_fields.insert(id, (names, structure.base.clone()));
                }
            }
            if let Item::Entity(entity) = item {
                if let Some(id) = r.out.declared(entity.name.span) {
                    let names = entity.ports.iter().map(|p| p.name.text.clone()).collect();
                    r.entity_ports.insert(id, names);
                }
            }
        }
    }
    for m in modules {
        r.set_current_module(m);
        // A lint directive's word (`allow`) names a built-in directive.
        if r.out.is_imported(m) {
            continue;
        }
        for directive in &m.lints {
            r.resolve_directive_word(directive);
        }
        for item in &m.items {
            r.resolve_item(item);
        }
    }
    r.resolve_entity_ports(modules);
    r.check_declaration_cycles(modules);
    r.check_constant_cycles();
    let (vector_families, plain_arrays) = families::collect(&r.out, modules);
    r.check_generic_arity(&vector_families, &plain_arrays);
    r.check_trait_impls(modules);
    r.check_public_interfaces(modules);
    // The std library is not linted (its imports serve the whole library, not
    // this compilation); only warn about unused imports in the user's files.
    let std_files: std::collections::HashSet<crate::diag::FileId> = modules
        .iter()
        .filter(|m| {
            m.path
                .segments
                .first()
                .is_some_and(|s| s.text == "std" || s.text == "core")
        })
        .map(|m| m.span.file)
        .collect();
    r.lint_private_imports(&std_files);
    r.lint_unused_imports(&std_files);
    r.lint_unused_params(&std_files);
    r.out.enum_variants = r.enum_variants;
    r.out.builtins = r.builtins;
    let imported = std::mem::take(&mut r.out.persistent);
    let imported_scopes = std::mem::take(&mut r.out.scope_ids);
    (r.out.persistent, r.out.scope_ids) = identity::index(
        &r.out,
        modules,
        crate_identity,
        module_crates,
        source_module_names,
        &r.decl_param_order,
    );
    // What was compiled before keeps the identity it had.
    for (now, before) in r.out.persistent.iter_mut().zip(imported) {
        *now = before;
    }
    r.out.scope_ids.extend(imported_scopes);
    r.out.definition_parameters = r.decl_param_order;
    orphans::check(&r.out, modules, crate_identity, r.sink);
    (r.out, vector_families)
}

/// The path at the head of a type expression, looking through generic
/// application and indexing.
fn type_head_path(t: &Type) -> Option<&Path> {
    match t {
        Type::Path(path) => Some(path),
        Type::Generic { base, .. } | Type::Indexed { base, .. } => type_head_path(base),
        Type::View { view, .. } => Some(view),
        Type::Tuple { .. } => None,
    }
}

/// Render a path as its `::`-joined segments.
fn path_text(path: &Path) -> String {
    path.segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join("::")
}

/// The names an impl member introduces into the implementation's namespace,
/// for duplicate reporting: its own, and the labels of processes an
/// unlabelled generate block builds (a labelled one scopes them).
fn impl_members(item: &ImplItem) -> Vec<(&String, Span, &'static str)> {
    let mut names: Vec<_> = impl_member(item).into_iter().collect();
    if let ImplItem::Stmt(statement) = item {
        generate_process_labels(statement, &mut names);
    }
    names
}

/// Process labels inside unlabelled generate `for`/`if` bodies.
fn generate_process_labels<'s>(
    statement: &'s Stmt,
    out: &mut Vec<(&'s String, Span, &'static str)>,
) {
    let bodies: Vec<&Block> = match statement {
        Stmt::For {
            label: None, body, ..
        } => vec![body],
        Stmt::If(chain) if chain.label.is_none() => {
            let mut bodies = vec![&chain.then];
            let mut link = chain.else_.as_deref();
            while let Some(branch) = link {
                match branch {
                    ElseBranch::Block(block) => {
                        bodies.push(block);
                        link = None;
                    }
                    ElseBranch::If(next) => {
                        bodies.push(&next.then);
                        link = next.else_.as_deref();
                    }
                }
            }
            bodies
        }
        _ => return,
    };
    for body in bodies {
        for inner in &body.stmts {
            if let Stmt::Process(ProcessDecl {
                label: Some(label), ..
            }) = inner
            {
                out.push((&label.text, label.span, "process"));
            }
            generate_process_labels(inner, out);
        }
    }
}

/// The name, span and kind-word of an impl member, for duplicate reporting.
/// `None` for members that introduce no name.
fn impl_member(item: &ImplItem) -> Option<(&String, Span, &'static str)> {
    Some(match item {
        // A labelled generate's record (`syntax::generate`) shares its
        // label's name: the generate is the member.
        ImplItem::Let(declaration) if declaration.ty.as_ref().is_some_and(generate_record) => {
            return None
        }
        ImplItem::Let(declaration) => (&declaration.name.text, declaration.name.span, "state"),
        ImplItem::Type { name, .. } => (&name.text, name.span, "associated type"),
        ImplItem::Const(constant) => (&constant.name.text, constant.name.span, "constant"),
        ImplItem::Fn(function) => (&function.name.text, function.name.span, "method"),
        ImplItem::Attr(attribute) => (&attribute.name.text, attribute.name.span, "attribute"),
        ImplItem::AttrBinding(_) | ImplItem::Block(_) => return None,
        ImplItem::ModeField { name, .. } => (&name.text, name.span, "mode field"),
        ImplItem::Process(process) => {
            let label = process.label.as_ref()?;
            (&label.text, label.span, "process")
        }
        ImplItem::Stmt(Stmt::For {
            label: Some(label), ..
        }) => (&label.text, label.span, "generate"),
        ImplItem::Stmt(Stmt::If(IfStmt {
            label: Some(label), ..
        })) => (&label.text, label.span, "generate"),
        ImplItem::Stmt(Stmt::Assign {
            label: Some(label), ..
        }) => (&label.text, label.span, "assignment"),
        ImplItem::Stmt(_) => return None,
    })
}

/// Whether a type is a labelled generate's record (`Entity#label`, a name no
/// source can spell), or an array of them.
fn generate_record(ty: &Type) -> bool {
    match ty {
        Type::Path(path) => path
            .segments
            .last()
            .is_some_and(|segment| segment.text.contains('#')),
        Type::Indexed { base, .. } | Type::Generic { base, .. } => generate_record(base),
        _ => false,
    }
}

/// Every assignment label in `block`, nested blocks included, in source order.
fn assignment_labels<'b>(block: &'b Block, out: &mut Vec<&'b Ident>) {
    for statement in &block.stmts {
        match statement {
            Stmt::Assign {
                label: Some(label), ..
            } => out.push(label),
            Stmt::If(iff) => assignment_labels_in_if(iff, out),
            Stmt::For { body, .. } => assignment_labels(body, out),
            Stmt::Match(m) => {
                for arm in &m.arms {
                    assignment_labels(&arm.body, out);
                }
            }
            _ => {}
        }
    }
}

/// [`assignment_labels`] over every branch of an `if` chain.
fn assignment_labels_in_if<'b>(iff: &'b IfStmt, out: &mut Vec<&'b Ident>) {
    assignment_labels(&iff.then, out);
    match iff.else_.as_deref() {
        Some(ElseBranch::Block(block)) => assignment_labels(block, out),
        Some(ElseBranch::If(inner)) => assignment_labels_in_if(inner, out),
        None => {}
    }
}

/// An inherent member's declaring-impl constant arguments (`impl<T>
/// Vector<T, 3>` is `[None, Some(3)]`), span, and kind.
type InherentMember = (Vec<Option<u64>>, Span, &'static str);

/// Semantic owner of an inherent impl. Applied views are overloaded by their
/// backing type, so both declarations participate in the identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ImplOwner {
    /// The named type, view or trait the impl is written against.
    nominal: DefId,
    /// For an applied view, the type it is applied to. Two views with the
    /// same name over different backing types are distinct owners.
    backing: Option<DefId>,
}

/// Compilation-local lookup key for a body; never serialized as a portable ID.
#[derive(Clone, Copy)]
enum BindingOwner {
    Function(DefId),
    Process(Span),
}

/// Walks the modules binding every name to a [`DefId`], reporting into
/// `sink` and accumulating the result in `out`.
struct Resolver<'a> {
    /// Original owners of associated constants/functions, which remain namespace accesses.
    associated_values: HashSet<(DefId, String)>,
    /// How many definitions there were before this unit.
    imported_definitions: usize,
    /// Builtins seen while they are declared again over those.
    seeding: Option<u32>,
    /// Candidate type-attribute spellings; ownership is still checked on the receiver.
    type_attribute_names: HashSet<String>,
    /// Where resolution diagnostics are emitted.
    sink: &'a mut DiagnosticSink,
    /// Each struct's field names and derivation base, for bare field names.
    struct_fields: HashMap<DefId, (Vec<String>, Option<Type>)>,
    /// The field names of the struct whose implementation is being resolved.
    impl_fields: Vec<String>,
    /// Each entity's port names. Its ports are bound after the bodies
    /// (`resolve_entity_ports`), and a read `port::event` must know one before.
    entity_ports: HashMap<DefId, HashSet<String>>,
    /// The associated types of the trait being resolved: `Self::Item` in
    /// its signatures stands for whatever an impl names.
    trait_types: Vec<String>,
    /// The synthetic local bound for each bare field name, to its field.
    field_defs: HashMap<DefId, String>,
    /// The resolution being built; returned once the walk completes.
    out: Resolved,
    /// Current body owner and next binding index (after function value parameters).
    current_body: Option<(BindingOwner, usize)>,
    /// Module-level + builtin type/value namespace.
    globals: HashMap<String, DefId>,
    /// Compiler-provided names remain available even when std declares the
    /// source-level trait/type with the same spelling.
    builtins: FastMap<String, DefId>,
    /// The library's own names of the compiler's hook traits, in scope
    /// everywhere as the fallbacks in `builtins` are.
    hooks: HashMap<String, DefId>,
    /// Exact `(module path, leaf)` ownership for imports and qualified paths.
    module_defs: HashMap<(String, String), DefId>,
    /// Exact `(module path, leaf)` ownership for attribute declarations,
    /// kept apart from `module_defs` so an attribute and a type may share
    /// a leaf name.
    module_attrs: HashMap<(String, String), DefId>,
    /// Names explicitly imported into each source module. Re-exports retain
    /// their public flag here instead of mutating the target declaration.
    module_imports: HashMap<(String, String), (DefId, bool, Span)>,
    /// Enum `DefId` -> (variant name -> variant `DefId`).
    enum_variants: FastMap<DefId, FastMap<String, DefId>>,
    /// Lexical scopes for params/locals, innermost last.
    scopes: Vec<HashMap<String, DefId>>,
    /// `use` import sites `(name span, imported DefId)`, for the unused-import
    /// lint after all references are resolved.
    import_sites: Vec<ImportSite>,
    /// The names in [`Self::import_sites`] that import a definition.
    imported_at: FastMap<DefId, Vec<Span>>,
    /// Generic-parameter declaration sites (`<W>`, `<T>` on an entity/struct/
    /// trait/fn), for the unused-parameter lint. Impl params are excluded — a
    /// type parameter used only in the impl target reads as used.
    param_sites: Vec<(Span, DefId)>,
    /// Declaration generic `(owner, name)` -> its definition, used to merge
    /// uses from a separate `impl Owner<T>` parameter scope.
    decl_params: HashMap<(DefId, String), DefId>,
    /// Owner -> its declared parameters in order, so an impl binder that
    /// *renames* (`impl<M> Counter<M>` for `entity Counter<W>`) can be matched
    /// to the declaration by position, the way Rust matches it.
    decl_param_order: HashMap<DefId, Vec<DefId>>,
    /// Each `G<..>` as (head span, argument count, application span), checked
    /// once every declaration is known. Evaluated widths belong to `types`.
    generic_uses: Vec<(Span, usize, Span)>,
    /// `(callee path span, explicit argument count, call span)` of a call with
    /// generic arguments, `Word<8>(x)`; checked only for family syntax.
    generic_calls: Vec<(Span, usize, Span)>,
    /// The constant whose value is being resolved, and the constants each
    /// such value reads, for the cycle check.
    resolving_const: Option<DefId>,
    const_edges: Vec<(DefId, DefId, Span)>,
    /// Inside the current impl: its binder's names mapped to the declaration
    /// parameters they stand for.
    current_impl_renames: HashMap<String, DefId>,
    /// Declaration parameters reached through the current impl's binder.
    /// A parameter used only under its renamed spelling is still used.
    impl_used_decl_params: HashSet<DefId>,
    /// Parameters used since the items of the implementation being resolved
    /// began.
    used_params: HashSet<DefId>,
    /// Semantic owner of the impl currently being walked.
    current_impl_owner: Option<DefId>,
    /// Named members contributed by every inherent impl of one semantic owner.
    /// Split impl blocks share a scope, so duplicates must be rejected before
    /// type checking/lowering can silently overwrite a registry entry.
    /// Inherent members per owner and name, with the constant arguments of the
    /// impl declaring them (`impl<T> Vector<T, 3>` is `[None, Some(3)]`).
    inherent_members: HashMap<(ImplOwner, String), Vec<InherentMember>>,
    /// The `module` path of every source that was actually loaded. A `use`
    /// naming a path absent from this set imports from a file the compiler
    /// never read, which is a different mistake from importing a name the
    /// module does not have — and used to be reported as the latter.
    loaded_modules: HashSet<String>,
    /// Source file -> declared module path. Privacy belongs to the module,
    /// never to the physical file that happened to contain a declaration.
    file_modules: HashMap<crate::diag::FileId, String>,
    /// Declared `module` path of the source currently being resolved.
    current_module: Option<String>,
}

impl<'a> Resolver<'a> {
    /// Complete interface value identities after alias heads and lexical scopes.
    fn resolve_entity_ports(&mut self, modules: &[Module]) {
        let implementations = {
            let index = declarations::DeclarationIndex::collect(&self.out, modules);
            modules
                .iter()
                .flat_map(|module| &module.items)
                .filter_map(|item| {
                    let Item::Impl(implementation) = item else {
                        return None;
                    };
                    Some((
                        implementation,
                        index.entity_type_id(&implementation.target)?,
                    ))
                })
                .collect::<Vec<_>>()
        };
        self.out.entity_aliases =
            declarations::DeclarationIndex::collect(&self.out, modules).entity_aliases();
        for module in modules {
            self.set_current_module(module);
            for item in &module.items {
                let Item::Entity(entity) = item else {
                    continue;
                };
                let Some(owner) = self.out.declared(entity.name.span) else {
                    continue;
                };
                for port in &entity.ports {
                    let id = self.add_def(
                        port.name.text.clone(),
                        DefKind::Local,
                        false,
                        Some(port.name.span),
                        Some(owner),
                    );
                    self.out
                        .ports
                        .entry((owner, port.name.text.clone()))
                        .or_insert(id);
                }
            }
        }
        for (implementation, owner) in implementations {
            let explicit = implementation
                .items
                .iter()
                .filter_map(|item| match item {
                    ImplItem::Let(declaration) => self.out.declared(declaration.name.span),
                    ImplItem::Const(declaration) => self.out.declared(declaration.name.span),
                    ImplItem::Fn(declaration) => self.out.declared(declaration.name.span),
                    _ => None,
                })
                .collect::<HashSet<_>>();
            let mut uses = Vec::new();
            let mut visit = |expression: &Expr| {
                let Expr::Path(path) = expression else {
                    return;
                };
                let (name, receiver_span) = match path.segments.as_slice() {
                    [name] => (name, path.span),
                    // This pass runs before qualified attributes are rewritten.
                    // Bind the span the new base will carry, not the whole read.
                    [name, _] if self.out.attribute_accesses.contains(&path.span) => {
                        (name, name.span)
                    }
                    _ => return,
                };
                let Some(port) = self.out.port(owner, &name.text) else {
                    return;
                };
                if self.out.resolved(receiver_span).is_some_and(|id| {
                    matches!(self.out.kind_of(id), Some(DefKind::Local | DefKind::Param))
                        || explicit.contains(&id)
                }) {
                    return;
                }
                uses.push((receiver_span, port));
            };
            for member in &implementation.items {
                if matches!(member, ImplItem::Fn(function) if function.is_static) {
                    continue;
                }
                crate::syntax::visit::read::impl_item(member, &mut |_| {}, &mut visit);
            }
            for (span, port) in uses {
                self.out.uses.insert(span, port);
            }
        }
        // Port shadowing must not retain dependencies on the former global constant.
        self.const_edges
            .retain(|(_, read, span)| self.out.resolved(*span) == Some(*read));
    }

    /// A resolver with empty scopes, reporting into `sink`.
    fn new(sink: &'a mut DiagnosticSink) -> Self {
        Resolver {
            associated_values: HashSet::new(),
            imported_definitions: 0,
            seeding: None,
            type_attribute_names: HashSet::new(),
            sink,
            struct_fields: HashMap::new(),
            impl_fields: Vec::new(),
            entity_ports: HashMap::new(),
            trait_types: Vec::new(),
            field_defs: HashMap::new(),
            out: Resolved::default(),
            current_body: None,
            globals: HashMap::new(),
            builtins: FastMap::default(),
            hooks: HashMap::new(),
            module_defs: HashMap::new(),
            module_attrs: HashMap::new(),
            module_imports: HashMap::new(),
            enum_variants: FastMap::default(),
            scopes: Vec::new(),
            import_sites: Vec::new(),
            imported_at: FastMap::default(),
            param_sites: Vec::new(),
            decl_params: HashMap::new(),
            decl_param_order: HashMap::new(),
            generic_uses: Vec::new(),
            generic_calls: Vec::new(),
            resolving_const: None,
            const_edges: Vec::new(),
            current_impl_renames: HashMap::new(),
            impl_used_decl_params: HashSet::new(),
            used_params: HashSet::new(),
            current_impl_owner: None,
            inherent_members: HashMap::new(),
            loaded_modules: HashSet::new(),
            file_modules: HashMap::new(),
            current_module: None,
        }
    }

    /// Declare the compiler-provided names: the numeric and character kernels,
    /// the operator hooks, and the builtin attributes. These have no source span.
    fn seed_builtins(&mut self) {
        // The first unit declared them; they are the first definitions there are.
        self.seeding = (self.imported_definitions > 0).then_some(0);
        // The numeric and character kernels are intrinsic. Digital scalar
        // enums and indexed families come from std declarations.
        for name in [
            "integer",
            "natural",
            "real",
            "Char",
            "range",
            TUPLE_POSITION,
        ] {
            let id = self.add_def(name.to_string(), DefKind::Builtin, true, None, None);
            self.globals.insert(name.to_string(), id);
            self.builtins.insert(name.to_string(), id);
        }
        // Compiler hooks have builtin fallback identities for self-contained
        // API/test compilations without std. Normal compiler invocations load
        // `std::prelude`, whose reexports resolve to the exact `std::ops`
        // declarations and therefore supply the public contracts.
        for &name in COMPILER_TRAITS {
            let id = self.add_def(name.to_string(), DefKind::Builtin, true, None, None);
            self.globals.insert(name.to_string(), id);
            self.builtins.insert(name.to_string(), id);
            if let Some(role) = trait_role(name) {
                self.seed_lang(role, id);
            }
        }
        // std::attrs metadata attributes (spec 3.5).
        for name in [
            "test",
            "should_fail",
            "ignore",
            "keep",
            "library",
            "name",
            "precedence",
            "short_circuit",
            "allow",
            "warn",
            "deny",
            "forbid",
        ] {
            let id = self.add_def(name.to_string(), DefKind::Builtin, true, None, None);
            self.out.builtin_attrs.insert(name.to_string(), id);
            if matches!(
                name,
                "keep" | "library" | "name" | "precedence" | "short_circuit"
            ) {
                self.seed_lang(&format!("metadata_{name}"), id);
            }
            if is_test_directive(name) {
                self.seed_lang(name, id);
            }
        }
        self.seeding = None;
    }

    /// A builtin fallback for a lang role. A library declaration of the role
    /// replaces it in the forward table; both keep the role.
    fn seed_lang(&mut self, role: &str, id: DefId) {
        if self.seeding.is_some() {
            return;
        }
        self.out.lang.insert(role.to_string(), id);
        self.out.lang_of.insert(id, role.to_string());
    }

    /// Read every `attr lang for X = "role";` binding. Only `core` and `std`
    /// may bind `lang`, and a role names one declaration.
    fn collect_lang_items(&mut self, modules: &[Module]) {
        let mut declared: HashMap<String, Span> = HashMap::new();
        for module in modules {
            self.set_current_module(module);
            let here = self.current_module.clone().unwrap_or_default();
            for item in &module.items {
                let Item::AttrBinding(binding) = item else {
                    continue;
                };
                if binding.name.segments.len() != 1 || binding.name.segments[0].text != "lang" {
                    continue;
                }
                if !is_library_module(&here) {
                    // A user's own `attr lang` is ordinary metadata; the
                    // core one is not visible outside `core` and `std`.
                    let own = self
                        .lookup_attr("lang")
                        .and_then(|id| self.out.def(id))
                        .is_some_and(|d| d.module.as_deref() != Some("core::attrs"));
                    if own {
                        continue;
                    }
                    self.error(
                        codes::LANG_ITEM,
                        binding.span,
                        "`lang` is reserved to `core` and `std`".to_string(),
                    );
                    continue;
                }
                let (Some(object), Expr::StrLit { text: role, .. }) =
                    (&binding.object, &binding.value)
                else {
                    self.error(
                        codes::LANG_ITEM,
                        binding.span,
                        "a lang item is bound as `attr lang for <declaration> = \"role\";`"
                            .to_string(),
                    );
                    continue;
                };
                let role = role.trim_matches('"').to_string();
                let key = (here.clone(), object.text.clone());
                let Some(id) = self
                    .module_defs
                    .get(&key)
                    .or_else(|| self.module_attrs.get(&key))
                    .copied()
                else {
                    self.error(
                        codes::LANG_ITEM,
                        object.span,
                        format!("`{}` is not declared in `{here}`", object.text),
                    );
                    continue;
                };
                if let Some(first) = declared.insert(role.clone(), binding.span) {
                    self.sink.emit(
                        Diagnostic::error(format!("lang item `{role}` is bound twice"))
                            .with_code(codes::LANG_ITEM)
                            .at(binding.span)
                            .label(first, "first bound here"),
                    );
                    continue;
                }
                if COMPILER_TRAITS
                    .iter()
                    .any(|name| trait_role(name) == Some(&role))
                {
                    self.hooks.insert(object.text.clone(), id);
                }
                self.out.lang.insert(role.clone(), id);
                self.out.lang_of.insert(id, role);
            }
        }
        self.current_module = None;
    }

    /// Record which module the following items belong to, so declarations
    /// register under the right qualified path.
    fn set_current_module(&mut self, module: &Module) {
        self.current_module = Some(
            module
                .path
                .segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join("::"),
        );
    }

    /// Nominal enum derivation: a derived enum's associated-variant paths
    /// (`Child::InheritedVariant`) resolve to the base's variants. Merge
    /// base-chain variant entries into each derived enum's table.
    fn inherit_enum_variants(&mut self, modules: &[Module]) {
        let declarations = declarations::DeclarationIndex::collect(&self.out, modules);
        let derives: HashMap<DefId, DefId> = modules
            .iter()
            .flat_map(|module| module.items.iter())
            .filter_map(|item| {
                let Item::Enum(enumeration) = item else {
                    return None;
                };
                let owner = self.out.declared(enumeration.name.span)?;
                Some((owner, declarations.enum_base(owner)?))
            })
            .collect();
        let ids: Vec<DefId> = self.enum_variants.keys().copied().collect();
        for id in ids {
            // Walk the derivation chain (nearest base first) collecting the
            // variant maps of every ancestor enum.
            let mut inherited: Vec<FastMap<String, DefId>> = Vec::new();
            let mut cur = id;
            let mut seen = HashSet::new();
            while let Some(&base) = derives.get(&cur) {
                if !seen.insert(cur) {
                    break;
                }
                if let Some(m) = self.enum_variants.get(&base) {
                    inherited.push(m.clone());
                }
                cur = base;
            }
            if inherited.is_empty() {
                continue;
            }
            let own = self.enum_variants.entry(id).or_default();
            // Ancestors furthest-first, without overwriting nearer/own entries.
            for m in inherited.into_iter().rev() {
                for (v, vid) in m {
                    own.entry(v).or_insert(vid);
                }
            }
        }
    }

    // --- collection (declarations) -----------------------------------------

    /// Declare one top-level item's name, before any body is resolved, so items
    /// can refer to each other regardless of source order.
    fn collect_item(&mut self, item: &Item) {
        match item {
            Item::Fn(f) => {
                self.declare(&f.name.text, DefKind::Fn, f.is_pub, f.name.span);
            }
            Item::ExternBlock { fns, .. } => {
                for f in fns {
                    self.declare(&f.name.text, DefKind::Fn, f.is_pub, f.name.span);
                }
            }
            Item::Using(u) => match &u.kind {
                UsingKind::Alias { name, .. } => {
                    self.declare(&name.text, DefKind::TypeAlias, u.is_pub, name.span);
                }
                // Imports bind to declarations from other loaded modules, so
                // they are validated after every module has been collected
                // (see `resolve_imports`).
                UsingKind::Import { .. } => {}
            },
            Item::Const(c) => {
                self.declare(&c.name.text, DefKind::Const, c.is_pub, c.name.span);
            }
            Item::Struct(s) => {
                self.declare(&s.name.text, DefKind::Struct, s.is_pub, s.name.span);
                // Two fields of one name give the struct two same-named leaf
                // signals; every later reference silently picks one.
                self.check_duplicate_names(
                    s.fields.iter().map(|f| (&f.name.text, f.name.span)),
                    "field",
                    &s.name.text,
                );
            }
            Item::View(v) => {
                // Views overload by backing struct (`Source Stream`,
                // `Source Queue`). Keep one name-resolution representative;
                // type checking selects the declaration from the applied pair.
                let id = self.add_def(
                    v.name.text.clone(),
                    DefKind::View,
                    v.is_pub,
                    Some(v.name.span),
                    None,
                );
                let global = *self.globals.entry(v.name.text.clone()).or_insert(id);
                let representative = if let Some(module) = &self.current_module {
                    *self
                        .module_defs
                        .entry((module.clone(), v.name.text.clone()))
                        .or_insert(id)
                } else {
                    global
                };
                if let Some(group) = self.out.view_group(representative) {
                    self.out.view_groups.insert(id, group);
                }
            }
            Item::Enum(e) => {
                let id = self.declare(&e.name.text, DefKind::Enum, e.is_pub, e.name.span);
                self.check_duplicate_names(
                    e.variants.iter().map(|v| (&v.name.text, v.name.span)),
                    "variant",
                    &e.name.text,
                );
                let mut vars = FastMap::default();
                for v in &e.variants {
                    let vid = self.add_def(
                        v.name.text.clone(),
                        DefKind::EnumVariant,
                        e.is_pub,
                        Some(v.name.span),
                        Some(id),
                    );
                    vars.insert(v.name.text.clone(), vid);
                }
                self.enum_variants.insert(id, vars);
            }
            Item::Entity(e) => {
                self.declare(&e.name.text, DefKind::Entity, e.is_pub, e.name.span);
                // Two ports of one name leave the second unreachable and make
                // a connection by name ambiguous.
                self.check_duplicate_names(
                    e.ports.iter().map(|p| (&p.name.text, p.name.span)),
                    "port",
                    &e.name.text,
                );
            }
            Item::Trait(t) => {
                self.declare(&t.name.text, DefKind::Trait, t.is_pub, t.name.span);
            }
            Item::AttrDecl(a) => {
                let id = self.add_def(
                    a.name.text.clone(),
                    DefKind::Attr,
                    a.is_pub,
                    Some(a.name.span),
                    None,
                );
                self.register_attr(&a.name.text, id, a.name.span);
            }
            // A binding names an existing declaration and introduces nothing.
            Item::AttrBinding(_) | Item::Macro(_) | Item::MacroCall { .. } => {}
            // Impls declare no top-level name.
            Item::Impl(_) => {}
        }
    }

    /// Unused-import lint (W-P005): a `use base::{name}` whose imported
    /// declaration is never referenced elsewhere in the same module. The
    /// import's own
    /// name span is excluded so the binding doesn't count as a use of itself.
    /// Reject a `use` that imports a non-`pub` item from another module.
    fn lint_private_imports(
        &mut self,
        _std_files: &std::collections::HashSet<crate::diag::FileId>,
    ) {
        let sites = self.import_sites.clone();
        for site in sites {
            let imp_span = site.span;
            let id = site.id;
            let bad = self.out.def(id).map(|d| (d.name.clone(), !site.accessible));
            if let Some((name, true)) = bad {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "`{name}` is not `pub`; importing a private item from another module"
                    ))
                    .with_code(codes::PRIVATE_IMPORT)
                    .at(imp_span)
                    .help("mark it `pub` in its module to export it"),
                );
            }
        }
    }

    /// Where each of `definitions` is named.
    fn uses_of(&self, definitions: impl Iterator<Item = DefId>) -> FastMap<DefId, Vec<Span>> {
        let mut uses: FastMap<_, Vec<_>> = definitions.map(|id| (id, Vec::new())).collect();
        for (span, id) in &self.out.uses {
            if let Some(uses) = uses.get_mut(id) {
                uses.push(*span);
            }
        }
        uses
    }

    /// Report imports nothing referenced (W-P005), skipping standard-library
    /// files so a user is never linted for what std imports.
    fn lint_unused_imports(&mut self, std_files: &std::collections::HashSet<crate::diag::FileId>) {
        let sites = std::mem::take(&mut self.import_sites);
        let uses = self.uses_of(sites.iter().map(|site| site.id));
        for site in sites {
            let imp_span = site.span;
            let id = site.id;
            if std_files.contains(&imp_span.file) || site.exempt {
                continue;
            }
            let used = (uses[&id].iter()).any(|s| self.same_module(*s, imp_span) && *s != imp_span);
            if !used {
                let name = self.out.def(id).map(|d| d.name.clone()).unwrap_or_default();
                self.sink.emit(
                    Diagnostic::warning(format!("unused import: `{name}`"))
                        .with_code(codes::UNUSED_IMPORT)
                        .at(imp_span)
                        .help("remove it"),
                );
            }
        }
    }

    /// Warn about a generic parameter that is never referenced. Declaration
    /// parameters are unified with their separately scoped implementation
    /// parameters through `decl_params`/`impl_used_decl_params`.
    fn lint_unused_params(&mut self, std_files: &std::collections::HashSet<crate::diag::FileId>) {
        let sites = std::mem::take(&mut self.param_sites);
        let uses = self.uses_of(sites.iter().map(|(_, id)| *id));
        for (span, id) in sites {
            if std_files.contains(&span.file) {
                continue;
            }
            let used = self.impl_used_decl_params.contains(&id)
                || (uses[&id].iter()).any(|s| s.file == span.file && *s != span);
            if !used {
                let name = self.out.def(id).map(|d| d.name.clone()).unwrap_or_default();
                self.sink.emit(
                    Diagnostic::warning(format!("unused type parameter: `{name}`"))
                        .with_code(codes::UNUSED_PARAM)
                        .at(span)
                        .help("remove it or use it in the signature or body"),
                );
            }
        }
    }

    /// Bind each `use base::{names}` name to the declaration another loaded
    /// module provides. Runs after all modules are collected; an import that
    /// matches nothing is a hard error.
    fn resolve_imports(&mut self, item: &Item, report: bool) -> bool {
        let Item::Using(u) = item else { return false };
        let UsingKind::Import { base, names } = &u.kind else {
            return false;
        };
        let root_str = base
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        let importing_module = self.current_module.clone().unwrap_or_default();
        let mut progress = false;
        for import in names {
            // Globs, `self` and module imports were rewritten into plain
            // imports and paths by `syntax::imports` before resolution.
            if import.glob || import.name.text == "self" {
                continue;
            }
            let n = &import.name;
            let local = import.binding();
            // A nested group's leaf lives in `base::via`.
            let base_str = std::iter::once(root_str.as_str())
                .filter(|root| !root.is_empty())
                .chain(import.via.iter().map(|segment| segment.text.as_str()))
                .collect::<Vec<_>>()
                .join("::");
            let found = self
                .module_defs
                .get(&(base_str.clone(), n.text.clone()))
                .copied()
                .map(|id| {
                    let public = self.out.def(id).is_some_and(|definition| definition.is_pub);
                    (id, public || (base_str == importing_module && !u.is_pub))
                })
                .or_else(|| {
                    self.module_attrs
                        .get(&(base_str.clone(), n.text.clone()))
                        .copied()
                        .map(|id| {
                            let public =
                                self.out.def(id).is_some_and(|definition| definition.is_pub);
                            (id, public || (base_str == importing_module && !u.is_pub))
                        })
                })
                .or_else(|| {
                    self.module_imports
                        .get(&(base_str.clone(), n.text.clone()))
                        .map(|(id, is_pub, _)| {
                            (*id, *is_pub || (base_str == importing_module && !u.is_pub))
                        })
                });
            match found {
                Some((id, accessible)) => {
                    let key = (importing_module.clone(), local.text.clone());
                    if let Some(existing) = self.module_defs.get(&key).copied() {
                        if report {
                            self.report_import_collision(&local.text, local.span, existing);
                        }
                        continue;
                    }
                    match self.module_imports.entry(key) {
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert((id, u.is_pub, local.span));
                            self.import_sites.push(ImportSite {
                                span: local.span,
                                id,
                                accessible,
                                exempt: import.expanded || u.is_pub,
                            });
                            self.imported_at.entry(id).or_default().push(local.span);
                            self.out.uses.insert(n.span, id);
                            self.out.uses.insert(local.span, id);
                            progress = true;
                        }
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            if entry.get().0 == id {
                                // Several physical files may contribute to one
                                // declared module. Repeating the same binding
                                // is harmless; any public occurrence makes it
                                // a module re-export, independent of file order.
                                entry.get_mut().1 |= u.is_pub;
                            } else if report && entry.get().2 != local.span {
                                let existing = entry.get().0;
                                self.report_import_collision(&local.text, local.span, existing);
                            }
                        }
                    }
                }
                None if report => {
                    // A module that was never loaded is a different mistake
                    // from a module that lacks the name. Only `std::` paths
                    // are read from disk, so `use mylib::{Inc}` reported
                    // "no `Inc` in `mylib`" — blaming the import list for a
                    // file the compiler had never opened.
                    if !base_str.is_empty() && !self.loaded_modules.contains(&base_str) {
                        // Say which file the path maps to. The old help said only
                        // `std::` paths are read from disk, which stopped being
                        // true when imports began loading sibling files.
                        let names: Vec<&str> = base_str.split("::").collect();
                        let help = match names.split_first() {
                            Some((&"core", _)) => {
                                "`core` is built into the compiler; this module is not \
                                 part of it"
                                    .to_string()
                            }
                            Some((&"std", rest)) if !rest.is_empty() => format!(
                                "`std::` paths are read from the `--std` directory: \
                                 `{}.siox` there was not found, or declares a different \
                                 `module`",
                                rest.join("/")
                            ),
                            _ => format!(
                                "a module path is read from the file it names, beside the \
                                 entry file: `{}.siox` was not found, or declares a \
                                 different `module`",
                                names.join("/")
                            ),
                        };
                        self.sink.emit(
                            Diagnostic::error(format!("no module `{base_str}` was loaded"))
                                .with_code(codes::UNRESOLVED_IMPORT)
                                .at(base.span)
                                .help(help),
                        );
                        continue;
                    }
                    let mut diag = Diagnostic::error(format!(
                        "unresolved import: no `{}` in `{base_str}`",
                        n.text
                    ))
                    .with_code(codes::UNRESOLVED_IMPORT)
                    .at(n.span);
                    // std::rand / std::fs ship runtime-provided functions that
                    // are documented but not declared — callable bare.
                    let runtime: &[&str] = match base_str.as_str() {
                        "std::rand" => &["rand", "uniform", "randint", "seed"],
                        "std::fs" => &["read", "exists"],
                        _ => &[],
                    };
                    if runtime.contains(&n.text.as_str()) {
                        diag = diag.help(format!(
                            "`{base_str}` functions are runtime-provided: call \
                             `{}(..)` directly, no import needed",
                            n.text
                        ));
                    } else if !runtime.is_empty() {
                        // Only the real runtime functions are suggested (#902).
                        diag = diag.help(format!(
                            "`{base_str}` provides {}, called directly without an import",
                            runtime
                                .iter()
                                .map(|name| format!("`{name}(..)`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    } else if let Some(s) = self.suggest(&n.text) {
                        diag = diag.help(format!("did you mean `{s}`?"));
                    }
                    self.sink.emit(diag);
                }
                None => {}
            }
        }
        progress
    }

    /// Report an import whose name collides with an existing declaration,
    /// pointing at both.
    fn report_import_collision(&mut self, name: &str, span: Span, existing: DefId) {
        let mut diagnostic = Diagnostic::error(format!(
            "imported name `{name}` conflicts with an existing name in this module"
        ))
        .with_code(codes::DUPLICATE_ITEM)
        .at(span)
        .help("remove one import or rename the local declaration");
        if let Some(previous) = self
            .out
            .def(existing)
            .and_then(|definition| definition.span)
        {
            diagnostic = diagnostic.label(previous, format!("`{name}` first introduced here"));
        }
        self.sink.emit(diagnostic);
    }

    /// A type declaration that reaches itself (`type A = B; type B = A`, or
    /// `struct A : B` with `struct B : A`) made every later stage recurse
    /// until the stack overflowed — the compiler aborted with a core dump.
    /// Report it once, here, where the declarations are all in hand.
    /// A constant whose value reads itself, directly or through others, has
    /// no value: `const A = B + 1; const B = A + 1;` passed the checker, then
    /// failed late as "no value named `A`" or an unlowerable test (#156).
    fn check_constant_cycles(&mut self) {
        let mut reads: HashMap<DefId, Vec<(DefId, Span)>> = HashMap::new();
        for &(owner, read, span) in &self.const_edges {
            reads.entry(owner).or_default().push((read, span));
        }
        // Depth-first, reporting each cycle once at its first constant.
        let mut done: HashSet<DefId> = HashSet::new();
        let mut owners: Vec<DefId> = reads.keys().copied().collect();
        owners.sort_by_key(|id| {
            self.out
                .def(*id)
                .and_then(|d| d.span)
                .map(|s| (s.file.0, s.start))
        });
        for start in owners {
            let mut path: Vec<DefId> = Vec::new();
            let mut stack: Vec<(DefId, usize)> = vec![(start, 0)];
            while let Some((node, next)) = stack.last_mut() {
                let node = *node;
                if *next == 0 {
                    if done.contains(&node) {
                        stack.pop();
                        continue;
                    }
                    path.push(node);
                }
                let edges = reads.get(&node).map(Vec::as_slice).unwrap_or(&[]);
                if let Some(&(read, span)) = edges.get(*next) {
                    *next += 1;
                    if path.contains(&read) {
                        let name = self
                            .out
                            .def(read)
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| "<constant>".to_string());
                        self.sink.emit(
                            Diagnostic::error(format!(
                                "constant `{name}` is defined in terms of itself"
                            ))
                            .with_code(codes::DUPLICATE_ITEM)
                            .at(span)
                            .help("break the cycle: a constant's value cannot depend on itself"),
                        );
                        // Report once: everything on this path is now known.
                        done.extend(path.iter().copied());
                        continue;
                    }
                    if !done.contains(&read) {
                        stack.push((read, 0));
                    }
                } else {
                    done.insert(node);
                    path.pop();
                    stack.pop();
                }
            }
        }
    }

    /// Every method of `trait_` without a body must be in `implementation`.
    fn check_required_methods(
        trait_: &TraitDecl,
        implementation: &ImplDecl,
        sink: &mut DiagnosticSink,
    ) {
        let provided = |name: &str| {
            (implementation.items.iter())
                .any(|item| matches!(item, ImplItem::Fn(function) if function.name.text == name))
        };
        for declared in trait_.items.iter().filter(|d| d.body.is_none()) {
            if !provided(&declared.name.text) {
                sink.emit(
                    Diagnostic::error(format!(
                        "missing `{}`, which trait `{}` requires",
                        declared.name.text, trait_.name.text
                    ))
                    .with_code(codes::TYPE_MISMATCH)
                    .at(implementation.span)
                    .label(declared.name.span, "declared here"),
                );
            }
        }
    }

    /// An `impl Trait for T` must provide the trait's methods as declared: a
    /// method the trait lacks, a receiver or parameter count that differs, or
    /// a required method left out was accepted, and a generic call through
    /// the trait then failed to lower (#152).
    // Semantic parameter/result types are checked later, after substitution.
    fn check_trait_impls(&mut self, modules: &[Module]) {
        let declarations = declarations::DeclarationIndex::collect(&self.out, modules);
        let receiver = |f: &FnDecl| f.params.iter().any(|p| p.is_self);
        let arity = |f: &FnDecl| f.params.iter().filter(|p| !p.is_self).count();
        for m in modules {
            for item in &m.items {
                let Item::Impl(im) = item else { continue };
                let Some(id) = (im.trait_.as_ref()).and_then(|path| self.out.resolved(path.span))
                else {
                    continue;
                };
                let Some(trait_) = declarations.trait_decl(id) else {
                    // `And`, which no `use` names here, is the compiler's own
                    // name for `core`'s: what it requires must be there, or
                    // the operator is not. The rest is not checked.
                    let own = self.out.canonical_lang_item(id);
                    if let Some(trait_) = declarations.trait_decl(own) {
                        Self::check_required_methods(trait_, im, self.sink);
                    }
                    continue;
                };
                let name = &trait_.name.text;
                let role =
                    (self.out.declared(trait_.name.span)).and_then(|id| self.out.lang_of(id));
                if let Err(error) = declarations.arguments(&trait_.params, &im.trait_args) {
                    use declarations::ArgumentError;
                    let (message, span, parameter) = match error {
                        ArgumentError::Count { expected, actual } => (
                            format!("`{name}` takes {expected} generic argument(s), but {actual} were given"),
                            im.trait_.as_ref().unwrap().span,
                            None,
                        ),
                        ArgumentError::UnknownName { name: argument, span } => (
                            format!("trait `{name}` has no template parameter named `{argument}`"),
                            span,
                            None,
                        ),
                        ArgumentError::Duplicate { parameter, span } => (
                            format!("template parameter `{}` of trait `{name}` is supplied more than once", trait_.params.params[parameter].name.text),
                            span,
                            Some(parameter),
                        ),
                        ArgumentError::ExpectedType { parameter, span } => (
                            format!("template parameter `{}` of trait `{name}` requires a type argument", trait_.params.params[parameter].name.text),
                            span,
                            Some(parameter),
                        ),
                        ArgumentError::ExpectedValue { parameter, span } => (
                            format!("template parameter `{}` of trait `{name}` requires a value argument", trait_.params.params[parameter].name.text),
                            span,
                            Some(parameter),
                        ),
                        ArgumentError::Unresolved => continue,
                    };
                    let declaration = parameter
                        .map(|p| trait_.params.params[p].name.span)
                        .unwrap_or(trait_.name.span);
                    self.sink.emit(
                        Diagnostic::error(message)
                            .with_code(codes::TYPE_MISMATCH)
                            .at(span)
                            .label(declaration, "declared here"),
                    );
                    continue;
                }
                let provided: Vec<&FnDecl> = im
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        ImplItem::Fn(f) => Some(f),
                        _ => None,
                    })
                    .collect();
                for f in &provided {
                    let method = &f.name.text;
                    let Some(declared) = trait_.items.iter().find(|d| d.name.text == *method)
                    else {
                        let error = Diagnostic::error(format!(
                            "`{method}` is not a method of trait `{name}`"
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(f.name.span)
                        .label(trait_.name.span, "trait declared here");
                        // Until 2026-12-24 an iterator had `done()` as well.
                        let ends = method == "done" && role == Some("iterator");
                        self.sink.emit(match ends {
                            true => error.help(
                                "an iterator ends when `next()` returns `None`: write \
                                 `fn next() -> Option<..>` and leave `done()` out",
                            ),
                            false => error,
                        });
                        continue;
                    };
                    let problem = if receiver(declared) != receiver(f) {
                        Some(if receiver(declared) {
                            "has a receiver, and this impl's is `static`".to_string()
                        } else {
                            "is `static`, and this impl's has a receiver: write `static fn`"
                                .to_string()
                        })
                    } else if arity(declared) != arity(f) {
                        Some(format!(
                            "takes {} parameter(s), but this impl's takes {}",
                            arity(declared),
                            arity(f)
                        ))
                    } else {
                        None
                    };
                    if let Some(problem) = problem {
                        self.sink.emit(
                            Diagnostic::error(format!("`{name}::{method}` {problem}"))
                                .with_code(codes::TYPE_MISMATCH)
                                .at(f.name.span)
                                .label(declared.name.span, "declared here"),
                        );
                    }
                }
                Self::check_required_methods(trait_, im, self.sink);
            }
        }
    }

    /// `G<integer>` for `struct G<A, B>`, or `G<integer, integer>` for
    /// `struct G<A>`: an argument count that does not match the declaration
    /// passed silently, then failed in code generation (#151).
    fn check_generic_arity(
        &mut self,
        vector_families: &HashSet<DefId>,
        plain_arrays: &HashMap<DefId, Span>,
    ) {
        let calls = std::mem::take(&mut self.generic_calls);
        let uses = std::mem::take(&mut self.generic_uses);
        let types = uses.len();
        for (index, (head, args, span)) in uses.into_iter().chain(calls).enumerate() {
            let Some(owner) = self.out.resolved(head) else {
                continue;
            };
            // `Word<8>` supplies bounds, not a generic application.
            if vector_families.contains(&owner) && args == 1 {
                continue;
            }
            // `Word<8>` for `struct Word([Logic]);`: family syntax on an
            // ordinary struct over an array.
            if let (Some(declaration), 1) = (plain_arrays.get(&owner), args) {
                let name = self
                    .out
                    .def(owner)
                    .map(|d| d.name.as_str())
                    .unwrap_or("<type>");
                self.sink.emit(
                    Diagnostic::error(format!(
                        "`{name}` is not a vector family: sizing it as `{name}<..>` needs `#[vector]`"
                    ))
                    .with_code(codes::VECTOR_FAMILY)
                    .at(span)
                    .label(*declaration, "declared without `#[vector]` here")
                    .help(format!(
                        "declare it `#[vector] struct {name}(..);`; without the directive a struct \
                         over an array is an ordinary struct, holding the array as `.0`"
                    ))
                    .suggest(
                        Span {
                            end: declaration.start,
                            ..*declaration
                        },
                        "#[vector] ",
                        crate::diag::Applicability::MachineApplicable,
                    ),
                );
                continue;
            }
            // Explicit arguments on a call are checked by the call's callee.
            if index >= types {
                continue;
            }
            let declared = match self.decl_param_order.get(&owner) {
                Some(order) => order.len(),
                // A struct, enum or entity declaring no parameters takes
                // none: `Point<integer, Bool, 123>` passed (#576).
                None if matches!(
                    self.out.kind_of(owner),
                    Some(DefKind::Struct | DefKind::Enum | DefKind::Entity)
                ) =>
                {
                    0
                }
                // A compiler hook (`From<real>`, `Assign<S>`) takes its
                // argument without declaring it; any other trait takes none.
                None if self.out.kind_of(owner) == Some(DefKind::Trait)
                    && self.out.lang_of(owner).is_none() =>
                {
                    0
                }
                None => continue,
            };
            if args != declared {
                let name = self
                    .out
                    .def(owner)
                    .map(|d| d.name.as_str())
                    .unwrap_or("<type>");
                self.sink.emit(
                    Diagnostic::error(format!(
                        "`{name}` takes {declared} generic argument(s), but {args} were given"
                    ))
                    .with_code(codes::TYPE_MISMATCH)
                    .at(span),
                );
            }
        }
    }

    fn check_declaration_cycles(&mut self, modules: &[Module]) {
        // declaration identity -> (target identity, source site, diagnostic kind)
        let mut edges: HashMap<DefId, (DefId, Span, &'static str)> = HashMap::new();
        for m in modules {
            for item in &m.items {
                match item {
                    Item::Using(u) => {
                        if let UsingKind::Alias { name, ty, .. } = &u.kind {
                            if let (Some(owner), Some(target)) = (
                                self.out.declared(name.span),
                                type_head_path(ty).and_then(|path| self.out.resolved(path.span)),
                            ) {
                                edges.insert(owner, (target, name.span, "alias"));
                            }
                        }
                    }
                    Item::Struct(st) => {
                        if let (Some(owner), Some(target)) = (
                            self.out.declared(st.name.span),
                            st.base
                                .as_ref()
                                .and_then(type_head_path)
                                .and_then(|path| self.out.resolved(path.span)),
                        ) {
                            edges.insert(owner, (target, st.name.span, "type"));
                        }
                    }
                    // An enum derives its variants from its base the way a
                    // struct derives its fields, so a cycle is just as
                    // meaningless — and this arm was missing, so
                    // `enum A(B); enum B(A);` reported nothing at all while
                    // the struct spelling of it was caught here.
                    Item::Enum(en) => {
                        if let (Some(owner), Some(target)) = (
                            self.out.declared(en.name.span),
                            en.repr
                                .as_ref()
                                .and_then(type_head_path)
                                .and_then(|path| self.out.resolved(path.span)),
                        ) {
                            edges.insert(owner, (target, en.name.span, "enum"));
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut reported: HashSet<DefId> = HashSet::new();
        // In declaration order: by the map's, a cycle was reported at another
        // of its names from run to run.
        let mut starts: Vec<DefId> = edges.keys().copied().collect();
        starts.sort_unstable_by_key(|id| id.0);
        for start in starts {
            let mut seen: HashSet<DefId> = HashSet::new();
            let mut cur = start;
            while let Some(&(next, span, what)) = edges.get(&cur) {
                if !seen.insert(cur) {
                    // Only the first name of each cycle reports it.
                    if reported.insert(cur) {
                        let name = self
                            .out
                            .qualified_name(cur)
                            .or_else(|| self.out.def(cur).map(|definition| definition.name.clone()))
                            .unwrap_or_else(|| "<type>".to_string());
                        self.sink.emit(
                            Diagnostic::error(format!(
                                "{what} `{name}` is defined in terms of itself"
                            ))
                            .with_code(codes::DUPLICATE_ITEM)
                            .at(span)
                            .help("break the cycle: a type cannot derive from itself"),
                        );
                    }
                    break;
                }
                cur = next;
            }
        }
        // A tuple/view or a transformed generic argument can hide a recursive
        // alias from the simple derivation-head graph above.
        let index = declarations::DeclarationIndex::collect(&self.out, modules);
        for item in modules.iter().flat_map(|module| &module.items) {
            let Item::Using(Using {
                kind: UsingKind::Alias { ty, .. },
                ..
            }) = item
            else {
                continue;
            };
            let Some(id) = index.alias_cycle(ty) else {
                continue;
            };
            if !reported.insert(id) {
                continue;
            }
            let Some(definition) = self.out.def(id) else {
                continue;
            };
            let mut diagnostic = Diagnostic::error(format!(
                "alias `{}` is defined in terms of itself",
                definition.name
            ))
            .with_code(codes::DUPLICATE_ITEM)
            .help("break the cycle: an alias must expand to a finite type");
            if let Some(span) = definition.span {
                diagnostic = diagnostic.at(span);
            }
            self.sink.emit(diagnostic);
        }
    }

    /// Report a repeated member name within one declaration (a struct's fields
    /// or an enum's variants). Unlike a top-level clash these never reached
    /// [`Self::declare`], so they used to pass silently — leaving an ambiguous
    /// `S::A`, or a struct with two identically-named leaf signals.
    fn check_duplicate_names<'n>(
        &mut self,
        names: impl Iterator<Item = (&'n String, Span)>,
        what: &str,
        owner: &str,
    ) {
        let mut seen: HashMap<&'n str, Span> = HashMap::new();
        for (name, span) in names {
            if let Some(prev) = seen.insert(name.as_str(), span) {
                self.sink.emit(
                    Diagnostic::error(match owner {
                        "this list" => format!("duplicate {what} `{name}`"),
                        owner => format!("duplicate {what} `{name}` in `{owner}`"),
                    })
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(span)
                    .label(prev, format!("`{name}` first declared here"))
                    .help("rename or remove one of them"),
                );
            }
        }
    }

    /// Two parameters of one name: the first could not be read (rustc E0415,
    /// E0403). `_` names none.
    fn check_repeated_parameters<'n>(&mut self, names: impl Iterator<Item = (&'n String, Span)>) {
        let named = names.filter(|(name, _)| *name != "_");
        self.check_duplicate_names(named, "parameter", "this list");
    }

    /// Add a named global, reporting a duplicate when it collides with another
    /// user declaration (shadowing a builtin is allowed).
    fn declare(&mut self, name: &str, kind: DefKind, is_pub: bool, span: Span) -> DefId {
        let id = self.add_def(name.to_string(), kind, is_pub, Some(span), None);
        self.register_global(name, id, span);
        id
    }

    /// Register a name in the current module's export table, reporting a
    /// duplicate against the existing definition.
    fn register_global(&mut self, name: &str, id: DefId, span: Span) {
        let current_module = self.current_module.as_deref();
        if let Some(module) = &self.current_module {
            self.module_defs
                .entry((module.clone(), name.to_string()))
                .or_insert(id);
        }
        if let Some(prev) = self.globals.get(name).copied() {
            // A view's full identity includes its backing struct. The resolver
            // has only the declaration leaf here, so retain the first lookup
            // binding and let Stage 4 distinguish/reject `(view, backing)`
            // pairs. This admits `view Source for Stream` and `view Source for
            // Queue` in one module without admitting duplicate traits/types.
            let overloaded_view = matches!(
                (self.out.kind_of(prev), self.out.kind_of(id)),
                (Some(DefKind::View), Some(DefKind::View))
            );
            // Declarations in different modules are different items, whatever
            // their kinds: `enum Ascii` in a user module and `struct Ascii` in
            // `std::text` are `m::Ascii` and `std::text::Ascii`. Only a second
            // declaration in the same module is a duplicate.
            let separate_namespaced_values = self
                .out
                .def(prev)
                .and_then(|definition| definition.module.as_deref())
                != current_module;
            if self.out.kind_of(prev) != Some(DefKind::Builtin)
                && !overloaded_view
                && !separate_namespaced_values
            {
                let mut diag = Diagnostic::error(format!("duplicate item `{name}`"))
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(span)
                    .help("rename or remove one of them");
                if let Some(prev_span) = self.out.def(prev).and_then(|d| d.span) {
                    diag = diag.label(prev_span, format!("`{name}` first declared here"));
                }
                self.sink.emit(diag);
                return; // keep the first declaration as the resolution target
            }
        }
        self.globals.entry(name.to_string()).or_insert(id);
    }

    /// Register an `attr` declaration, which lives in a namespace of its own so
    /// an attribute and a type may share a name.
    fn register_attr(&mut self, name: &str, id: DefId, span: Span) {
        if let Some(module) = &self.current_module {
            let key = (module.clone(), name.to_string());
            if let Some(previous) = self.module_attrs.get(&key).copied() {
                let mut diagnostic = Diagnostic::error(format!("duplicate attribute `{name}`"))
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(span)
                    .help("rename or remove one of them");
                if let Some(previous_span) = self
                    .out
                    .def(previous)
                    .and_then(|definition| definition.span)
                {
                    diagnostic =
                        diagnostic.label(previous_span, format!("`{name}` first declared here"));
                }
                self.sink.emit(diagnostic);
                return;
            }
            self.module_attrs.insert(key, id);
        }
    }

    /// Create a definition and return its id, recording its span and owner.
    fn add_def(
        &mut self,
        name: String,
        kind: DefKind,
        is_pub: bool,
        span: Option<Span>,
        parent: Option<DefId>,
    ) -> DefId {
        if let Some(next) = &mut self.seeding {
            let id = DefId(*next);
            *next += 1;
            debug_assert_eq!(self.out.defs[id.0 as usize].name, name);
            return id;
        }
        // Declared by a unit that is done: the definition it made then.
        if let Some(id) = span
            .filter(|span| self.out.imported.0.contains(&span.file))
            .and_then(|span| self.out.declared(span))
        {
            return id;
        }
        self.out.insert_definition(DefInfo {
            name,
            module: self.current_module.clone(),
            kind,
            is_pub,
            span,
            parent,
        })
    }

    // --- resolution (uses) --------------------------------------------------

    /// Resolve the bodies and type references of one top-level item.
    fn resolve_item(&mut self, item: &Item) {
        match item {
            // An alias target is a type reference and must resolve — a
            // `type Word = NoSuchType;` used to pass silently, leaving every
            // signal typed through it at unknown width.
            Item::Using(u) => {
                if let UsingKind::Alias { name, params, ty } = &u.kind {
                    let owner = self.out.declared(name.span);
                    if let Some(owner) = owner {
                        self.decl_param_order.entry(owner).or_default();
                    }
                    self.enter();
                    self.bind_params(params, true, owner);
                    self.resolve_type(ty);
                    self.exit();
                }
            }
            // A free function uses the same resolver as a method. The old
            // special case resolved only its signature and skipped the body,
            // so unknown names and unresolved local types inside every
            // module-level function passed Stage 3 silently.
            Item::Fn(f) => self.resolve_fn(f),
            // Foreign declarations still have ordinary SIOX types in their
            // signatures. Resolve those names so ABI validation and call-site
            // checking see nominal/aliased types instead of `Ty::Error`.
            Item::ExternBlock { fns, .. } => {
                for f in fns {
                    self.resolve_fn(f);
                }
            }
            Item::Const(c) => {
                self.resolve_type(&c.ty);
                self.resolving_const = self.out.declared(c.name.span);
                self.resolve_expr(&c.value);
                self.resolving_const = None;
            }
            Item::Struct(s) => {
                self.enter();
                self.bind_params(&s.params, true, self.out.declared(s.name.span));
                // The derivation base is a type reference like any other —
                // it was the one spot that never got resolved, so
                // `struct B : NoSuchType` passed silently.
                if let Some(base) = &s.base {
                    self.resolve_type(base);
                }
                for f in &s.fields {
                    self.resolve_value_type(&f.ty, false);
                }
                self.exit();
            }
            Item::View(v) => {
                self.enter();
                self.bind_params(&v.params, true, self.out.declared(v.name.span));
                self.resolve_type(&v.target);
                self.exit();
            }
            Item::Enum(e) => {
                if let Some(repr) = &e.repr {
                    self.resolve_type(repr);
                }
                for v in &e.variants {
                    if let Some(val) = &v.value {
                        self.resolve_expr(val);
                    }
                }
            }
            Item::Entity(e) => {
                self.enter();
                self.bind_params(&e.params, true, self.out.declared(e.name.span));
                for a in &e.attrs {
                    self.resolve_attr(a);
                }
                for p in &e.ports {
                    self.resolve_value_type(&p.ty, false);
                    for a in &p.attrs {
                        self.resolve_attr(a);
                    }
                }
                self.exit();
            }
            Item::Impl(im) => {
                self.resolve_impl(im);
                self.impl_fields.clear();
            }
            Item::Trait(t) => {
                self.enter();
                self.bind_params(&t.params, true, self.out.declared(t.name.span));
                // `Self` refers to the implementing type inside a trait body.
                self.bind_synthetic_local("Self");
                self.trait_types = t.types.iter().map(|name| name.text.clone()).collect();
                for f in &t.items {
                    // Trait signatures are declarations too, but not bare local-call bindings.
                    self.add_def(
                        f.name.text.clone(),
                        DefKind::Local,
                        t.is_pub,
                        Some(f.name.span),
                        None,
                    );
                    self.resolve_fn(f);
                }
                self.trait_types.clear();
                self.exit();
            }
            Item::AttrDecl(a) => {
                self.resolve_type(&a.ty);
                for target in &a.targets {
                    if !attributes::is_target_kind(&target.text) {
                        self.resolve_type_path(&Path {
                            segments: vec![target.clone()],
                            span: target.span,
                        });
                    }
                }
                if let Some(default) = &a.default {
                    self.resolve_expr(default);
                }
            }
            Item::AttrBinding(binding) => self.resolve_attr_binding(binding),
            Item::Macro(_) | Item::MacroCall { .. } => {}
        }
    }

    /// Resolve an `impl` block: bind its generic parameters, resolve the target
    /// and trait, then each member.
    fn resolve_impl(&mut self, im: &ImplDecl) {
        self.enter();
        self.bind_params(&im.params, false, None);
        // `impl Reg<T>` declares the type parameter `T` for the body (like
        // Rust's `impl<T> Reg<T>`): a bare single-name generic argument on the
        // target that isn't already a known type is a type parameter.
        let generic_target = match &im.target {
            Type::Generic { args, .. } => Some(args),
            Type::View { target, .. } => match target.as_ref() {
                Type::Generic { args, .. } => Some(args),
                _ => None,
            },
            _ => None,
        };
        if let Some(args) = generic_target {
            for a in args {
                if let GenericArg::Positional(Expr::Path(p)) = a {
                    if p.segments.len() == 1 && self.lookup(&p.segments[0].text).is_none() {
                        let name = p.segments[0].text.clone();
                        let id = self.add_def(
                            name.clone(),
                            DefKind::Param,
                            false,
                            Some(p.segments[0].span),
                            None,
                        );
                        self.bind(&name, id);
                    }
                }
            }
        }
        // `Self` refers to the impl target type inside the body.
        let self_type = self.bind_synthetic_local("Self");
        // Impl-level names are visible to the whole body regardless of order.
        for it in &im.items {
            match it {
                ImplItem::Let(l) => self.bind_local(&l.name.text, l.name.span),
                ImplItem::Type { .. } => {}
                ImplItem::Const(c) => {
                    let id = self.add_def(
                        c.name.text.clone(),
                        DefKind::Const,
                        c.is_pub,
                        Some(c.name.span),
                        None,
                    );
                    self.bind(&c.name.text, id);
                }
                ImplItem::Fn(f) => self.bind_local(&f.name.text, f.name.span),
                ImplItem::ModeField { name, .. } => self.bind_local(&name.text, name.span),
                ImplItem::Process(_) => {}
                ImplItem::Stmt(_)
                | ImplItem::AttrBinding(_)
                | ImplItem::Attr(_)
                | ImplItem::Block(_) => {}
            }
        }
        self.resolve_type(&im.target);
        self.impl_fields = self.receiver_fields(&im.target);
        if im.trait_.is_none() {
            self.check_inherent_impl_coherence(im);
        } else {
            // Different traits may deliberately use the same method name, but
            // one trait impl block cannot declare one member twice.
            let owner = im
                .trait_
                .as_ref()
                .map(path_text)
                .unwrap_or_else(|| "trait impl".to_string());
            self.check_duplicate_names(
                im.items
                    .iter()
                    .flat_map(impl_members)
                    .map(|(name, span, _)| (name, span)),
                "implementation member",
                &owner,
            );
        }
        for attr in &im.attrs {
            self.resolve_attr(attr);
        }
        if let Some(tr) = &im.trait_ {
            self.resolve_type_path(tr);
        }
        for arg in &im.trait_args {
            match arg {
                // `impl OneParam<NonExistent> for T`: a bare name no value
                // answers to is a type, and an unknown one is reported (#577).
                GenericArg::Positional(Expr::Path(path))
                    if path.segments.len() == 1
                        && self.lookup(&path.segments[0].text).is_none() =>
                {
                    self.resolve_type_path(path);
                }
                GenericArg::Positional(value) | GenericArg::Named { value, .. } => {
                    self.resolve_expr(value);
                }
                GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => {
                    self.resolve_type(ty);
                }
            }
        }
        // `check_trait_impls` validates this application once, including named arguments.
        // The impl target necessarily mentions its parameters (`Owner<T>`);
        // that alone does not make the declaration's `T` meaningful. Forget
        // the uses so far, then only merge parameters referenced by an impl
        // item/body into the owning declaration's lint facts.
        let impl_params: Vec<(String, DefId)> = self
            .scopes
            .last()
            .into_iter()
            .flat_map(|scope| scope.iter())
            .filter(|(_, id)| self.out.kind_of(**id) == Some(DefKind::Param))
            .map(|(name, &id)| (name.clone(), id))
            .collect();
        self.used_params.clear();
        // `impl<M: integer> Counter<M>`: the binder names are the impl's own,
        // matched to the declaration by position. Without this the lint looked
        // the declaration's `W` up by the *name* `M` and found nothing, so a
        // renamed parameter counted as unused.
        let saved_renames = std::mem::take(&mut self.current_impl_renames);
        let impl_owner = type_head_path(&im.target).and_then(|path| self.out.resolved(path.span));
        self.out.defs[self_type.0 as usize].parent = impl_owner;
        if let Some(owner) = impl_owner {
            if let Some(order) = self.decl_param_order.get(&owner).cloned() {
                let args = match &im.target {
                    Type::Generic { args, .. } => args.as_slice(),
                    _ => &[],
                };
                for (i, arg) in args.iter().enumerate() {
                    let GenericArg::Positional(Expr::Path(path)) = arg else {
                        continue;
                    };
                    let ([seg], Some(&decl_id)) = (path.segments.as_slice(), order.get(i)) else {
                        continue;
                    };
                    self.current_impl_renames.insert(seg.text.clone(), decl_id);
                }
            }
        }
        self.check_impl_binder(im);
        let saved_impl_owner = std::mem::replace(&mut self.current_impl_owner, impl_owner);
        for it in &im.items {
            self.resolve_impl_item(it);
        }
        self.current_impl_owner = saved_impl_owner;
        self.current_impl_renames = saved_renames;
        if let Some(owner) = impl_owner {
            for (name, impl_id) in impl_params {
                if self.used_params.contains(&impl_id) {
                    if let Some(&decl_id) = self.decl_params.get(&(owner, name)) {
                        self.impl_used_decl_params.insert(decl_id);
                    }
                }
            }
        }
        self.exit();
    }

    /// Enforce inherent-impl coherence: only the module that defines a nominal
    /// type may add inherent members to it.
    fn check_inherent_impl_coherence(&mut self, im: &ImplDecl) {
        let Some(owner) = self.impl_owner(&im.target) else {
            // Unknown targets already receive the ordinary resolution error.
            return;
        };
        let Some(definition) = self.out.def(owner.nominal).cloned() else {
            return;
        };
        let display = self
            .impl_owner_display(owner)
            .unwrap_or_else(|| definition.name.clone());
        // The library is the kernel types' home, as it is `char`'s in Rust.
        let kernel = definition.kind == DefKind::Builtin
            && self
                .current_module
                .as_deref()
                .is_some_and(is_library_module);
        if kernel {
            return;
        }
        if !matches!(
            definition.kind,
            DefKind::Struct | DefKind::View | DefKind::Enum | DefKind::Entity
        ) {
            self.sink.emit(
                Diagnostic::error(format!(
                    "cannot define an inherent impl for non-owned type `{display}`"
                ))
                .with_code(codes::IMPL_COHERENCE)
                .at(im.span)
                .help("define a nominal wrapper type, or implement a trait instead"),
            );
            return;
        }
        let defining_module = definition.module.as_deref();
        if defining_module != self.current_module.as_deref() {
            let module = defining_module.unwrap_or("<compiler>");
            let mut diagnostic = Diagnostic::error(format!(
                "inherent impl for `{display}` must be declared in its defining module `{module}`"
            ))
            .with_code(codes::IMPL_COHERENCE)
            .at(im.span)
            .help("move this impl beside the type declaration, or express the extension as a trait impl");
            if let Some(span) = definition.span {
                diagnostic = diagnostic.label(span, "type defined here");
            }
            self.sink.emit(diagnostic);
            return;
        }

        // A specialized impl (`impl<T> Vector<T, 3>`) only covers instances
        // with its constants, so `cross` in `Vector<T, 3>` and `Vector<T, 7>`
        // coexist; a general impl overlaps every specialization (rustc E0592).
        let pattern: Vec<Option<u64>> = match &im.target {
            Type::Generic { args, .. } => args
                .iter()
                .map(|argument| match argument {
                    GenericArg::Positional(Expr::Int { text, .. }) => {
                        crate::syntax::unsigned_literal_value(text)
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let overlaps = |other: &[Option<u64>]| {
            pattern.len() != other.len()
                || pattern
                    .iter()
                    .zip(other)
                    .all(|(a, b)| a.is_none() || b.is_none() || a == b)
        };
        for (name, span, kind) in im.items.iter().flat_map(impl_members) {
            let declared = self
                .inherent_members
                .entry((owner, name.clone()))
                .or_default();
            if let Some(&(_, previous, previous_kind)) =
                declared.iter().find(|(other, ..)| overlaps(other))
            {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "duplicate inherent member `{name}` for `{display}`"
                    ))
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(span)
                    .label(previous, format!("first declared here as {previous_kind}"))
                    .help("rename or remove one of the members"),
                );
            } else {
                declared.push((pattern.clone(), span, kind));
            }
        }
    }

    /// The nominal type an impl targets, plus the backing type when the target
    /// is a view, since both own the members.
    fn impl_owner(&self, ty: &Type) -> Option<ImplOwner> {
        match ty {
            Type::Path(path) => Some(ImplOwner {
                nominal: self.out.resolved(path.span)?,
                backing: None,
            }),
            Type::Generic { base, .. } | Type::Indexed { base, .. } => self.impl_owner(base),
            Type::Tuple { .. } => None,
            Type::View { view, target, .. } => Some(ImplOwner {
                nominal: self.out.resolved(view.span)?,
                backing: Some(self.type_definition(target)?),
            }),
        }
    }

    /// The definition a type expression names, looking through generic
    /// application and indexing.
    fn type_definition(&self, ty: &Type) -> Option<DefId> {
        match ty {
            Type::Path(path) => self.out.resolved(path.span),
            Type::Generic { base, .. } | Type::Indexed { base, .. } => self.type_definition(base),
            Type::View { view, .. } => self.out.resolved(view.span),
            Type::Tuple { .. } => None,
        }
    }

    /// Render an impl owner for a diagnostic, naming the backing type too when
    /// the target is a view.
    fn impl_owner_display(&self, owner: ImplOwner) -> Option<String> {
        let nominal = self.out.qualified_name(owner.nominal)?;
        match owner.backing {
            Some(backing) => Some(format!("{} {}", self.out.qualified_name(backing)?, nominal)),
            None => Some(nominal),
        }
    }

    /// Resolve one member of an impl body.
    fn resolve_impl_item(&mut self, item: &ImplItem) {
        match item {
            ImplItem::Type { ty, .. } => self.resolve_type(ty),
            ImplItem::Const(c) => {
                self.resolve_type(&c.ty);
                self.resolving_const = self.out.declared(c.name.span);
                self.resolve_expr(&c.value);
                self.resolving_const = None;
            }
            ImplItem::Let(l) => {
                for attr in &l.attrs {
                    self.resolve_attr(attr);
                }
                if let Some(t) = &l.ty {
                    self.resolve_value_type(t, true);
                }
                if let Some(v) = &l.value {
                    self.resolve_expr(v);
                }
            }
            ImplItem::Fn(f) => self.resolve_fn(f),
            ImplItem::ModeField { .. } | ImplItem::Block(_) => {}
            ImplItem::Process(process) => {
                // Assignment labels inside a process share its namespace.
                let mut labels = Vec::new();
                assignment_labels(&process.body, &mut labels);
                let owner = process.label.as_ref().map_or_else(
                    || "process".to_string(),
                    |label| format!("process `{}`", label.text),
                );
                self.check_duplicate_names(
                    labels.into_iter().map(|label| (&label.text, label.span)),
                    "assignment label",
                    &owner,
                );
                let previous_body = self
                    .current_body
                    .replace((BindingOwner::Process(process.span), 0));
                self.resolve_block(&process.body);
                self.current_body = previous_body;
            }
            ImplItem::Stmt(s) => self.resolve_stmt(s),
            ImplItem::AttrBinding(binding) => self.resolve_attr_binding(binding),
            // A type attribute's value reads `self`'s shape, as a method
            // body reads its receiver.
            ImplItem::Attr(declaration) => {
                if let Some(id) = self.lookup_attr(&declaration.name.text) {
                    self.out.uses.insert(declaration.name.span, id);
                }
                self.resolve_type(&declaration.ty);
                self.enter();
                self.bind_synthetic_local("self");
                if let Some(value) = &declaration.default {
                    self.resolve_expr(value);
                }
                self.exit();
            }
        }
    }

    /// Resolve a function: its generic parameters scope over both the signature
    /// and the body.
    fn resolve_fn(&mut self, f: &FnDecl) {
        let previous_body = self.current_body.take();
        self.current_body = self
            .out
            .declared(f.name.span)
            .map(|owner| (BindingOwner::Function(owner), f.params.len()));
        self.enter();
        // Function parameters scope over both the signature and body. This is
        // needed here (rather than only in the module-level Item arm) for
        // generic methods and trait defaults as well.
        self.bind_params(&f.generics, true, self.out.declared(f.name.span));
        // A member with a receiver sees its struct's fields by name; its
        // parameters, bound next in this scope, and its locals shadow them.
        if f.params.iter().any(|p| p.is_self) {
            for name in self.impl_fields.clone() {
                let id = self.add_def(name.clone(), DefKind::Local, false, None, None);
                self.bind(&name, id);
                self.field_defs.insert(id, name);
            }
        }
        self.check_repeated_parameters(
            (f.params.iter()).filter_map(|p| p.name.as_ref().map(|name| (&name.text, name.span))),
        );
        for (index, p) in f.params.iter().enumerate() {
            if let Some(name) = &p.name {
                self.bind_value_parameter(&name.text, Some(name.span), index);
            }
            if let Some(t) = &p.ty {
                self.resolve_value_type(t, false);
            }
        }
        if let Some(index) = f.params.iter().position(|parameter| parameter.is_self) {
            let receiver = self.bind_value_parameter("self", None, index);
            for parameter in f.params.iter().filter(|parameter| parameter.is_self) {
                self.out.declarations.insert(parameter.span, receiver);
            }
        }
        if let Some(r) = &f.ret {
            self.resolve_value_type(r, false);
        }
        if let Some(body) = &f.body {
            self.resolve_block(body);
        }
        self.exit();
        self.current_body = previous_body;
    }

    /// Resolve a block in its own scope. Locals are bound before the statements
    /// run so a declaration is visible to what follows it.
    fn resolve_block(&mut self, b: &Block) {
        self.enter();
        for s in &b.stmts {
            if let Stmt::Let(l) = s {
                self.bind_local(&l.name.text, l.name.span);
            }
        }
        for s in &b.stmts {
            self.resolve_stmt(s);
        }
        self.exit();
    }

    /// Resolve one statement.
    fn resolve_stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Use(_) => {}
            Stmt::Process(process) => {
                // Assignment labels share the process's namespace, as at the
                // implementation root.
                let mut labels = Vec::new();
                assignment_labels(&process.body, &mut labels);
                let owner = process.label.as_ref().map_or_else(
                    || "process".to_string(),
                    |label| format!("process `{}`", label.text),
                );
                self.check_duplicate_names(
                    labels.into_iter().map(|label| (&label.text, label.span)),
                    "assignment label",
                    &owner,
                );
                self.resolve_block(&process.body)
            }
            Stmt::Let(l) => {
                if let Some(t) = &l.ty {
                    self.resolve_value_type(t, true);
                }
                if let Some(v) = &l.value {
                    self.resolve_expr(v);
                }
            }
            Stmt::Assign {
                target,
                value,
                after,
                ..
            } => {
                self.resolve_expr(target);
                self.resolve_expr(value);
                if let Some(delay) = after {
                    self.resolve_expr(delay);
                }
            }
            Stmt::If(i) => self.resolve_if(i),
            Stmt::Match(m) => {
                self.resolve_expr(&m.scrutinee);
                for arm in &m.arms {
                    self.resolve_pattern(&arm.pattern);
                    self.resolve_block(&arm.body);
                }
            }
            Stmt::For {
                var, range, body, ..
            } => {
                self.resolve_expr(range);
                self.enter();
                self.bind_local(&var.text, var.span);
                self.resolve_block(body);
                self.exit();
            }
            Stmt::While { cond, body, .. } => {
                self.resolve_expr(cond);
                self.enter();
                self.resolve_block(body);
                self.exit();
            }
            Stmt::Expr(e) => self.resolve_expr(e),
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.resolve_expr(v);
                }
            }
        }
    }

    /// Resolve an `if` and its `else` chain.
    fn resolve_if(&mut self, i: &IfStmt) {
        self.resolve_expr(&i.cond);
        self.resolve_block(&i.then);
        match i.else_.as_deref() {
            Some(ElseBranch::Block(b)) => self.resolve_block(b),
            Some(ElseBranch::If(inner)) => self.resolve_if(inner),
            None => {}
        }
    }

    /// Resolve a lint directive's level word to the compiler's built-in
    /// directive. Directives are declared nowhere, so no `attr` in scope can
    /// capture `#[allow(..)]`.
    fn resolve_directive_word(&mut self, directive: &crate::diag::lints::LintDirective) {
        let word = directive.level.word();
        match self.out.builtin_attrs.get(word).copied() {
            Some(id) => {
                self.out.uses.insert(directive.word, id);
            }
            None => self.error(
                codes::UNKNOWN_NAME,
                directive.word,
                format!("unknown directive `{word}`"),
            ),
        }
    }

    /// Resolve an applied attribute against the `attr` namespace, which is
    /// separate from ordinary names; `#[test]` is the built-in directive.
    fn resolve_attr(&mut self, a: &Attr) {
        let segs = &a.name.segments;
        let last = segs.last().map(|s| s.text.as_str()).unwrap_or("");
        // `#[test]` is a built-in directive, like rustc's: found by name,
        // never by an `attr` in scope.
        if a.directive && is_test_directive(last) {
            if segs.len() > 1 {
                self.error(
                    codes::UNKNOWN_NAME,
                    a.name.span,
                    format!("directives are built in and have no path; write `#[{last}]`"),
                );
            } else if let Some(&id) = self.out.builtin_attrs.get(last) {
                self.out.uses.insert(a.name.span, id);
            }
            return;
        }
        self.resolve_attr_name(&a.name);
        if let Some(v) = &a.value {
            self.resolve_expr(v);
        }
    }

    fn resolve_attr_binding(&mut self, binding: &AttrBinding) {
        if matches!(binding.name.segments.as_slice(), [name] if name.text == "lang")
            && (self
                .current_module
                .as_deref()
                .is_some_and(is_library_module)
                || self.lookup_attr("lang").is_none_or(|id| {
                    self.out
                        .def(id)
                        .is_none_or(|d| d.module.as_deref() == Some("core::attrs"))
                }))
        {
            return; // collect_lang_items owns compiler lang bindings/errors.
        }
        self.resolve_attr_name(&binding.name);
        self.resolve_expr(&binding.value);
    }

    fn resolve_attr_name(&mut self, name: &Path) {
        let segs = &name.segments;
        let last = segs.last().map(|s| s.text.as_str()).unwrap_or("");
        if segs.len() == 1 {
            if let Some(id) = self.lookup_attr(last) {
                self.record_qualified_use(name.span, id);
            } else {
                self.error(
                    codes::UNKNOWN_NAME,
                    name.span,
                    format!("unknown attribute `{last}` (declare it with `attr` before use)"),
                );
            }
        } else {
            let module = segs[..segs.len() - 1]
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            if let Some(id) = self.lookup_module_export(&module, last, true) {
                self.record_qualified_use(name.span, id);
            } else {
                self.error(
                    codes::UNKNOWN_NAME,
                    name.span,
                    format!("unknown attribute `{}`", path_text(name)),
                );
            }
        }
    }

    /// Resolve a type expression and everything nested inside it.
    fn resolve_type(&mut self, ty: &Type) {
        match ty {
            Type::Path(p) => {
                self.resolve_type_path(p);
                if self
                    .out
                    .resolved(p.span)
                    .is_some_and(|id| self.out.kind_of(id) == Some(DefKind::TypeAlias))
                {
                    self.generic_uses.push((p.span, 0, p.span));
                }
            }
            Type::Indexed { base, index, .. } => {
                self.resolve_type(base);
                if let Some(index) = index {
                    self.resolve_expr(index);
                }
            }
            Type::Generic { base, args, span } => {
                if let Type::Path(path) = base.as_ref() {
                    self.resolve_type_path(path);
                } else {
                    self.resolve_type(base);
                }
                if let Some(head) = type_head_path(base) {
                    self.generic_uses.push((head.span, args.len(), *span));
                }
                for a in args {
                    match a {
                        GenericArg::Positional(e) => self.resolve_expr(e),
                        GenericArg::Named { value, .. } => self.resolve_expr(value),
                        GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => {
                            self.resolve_type(ty)
                        }
                    }
                }
            }
            Type::View { view, target, .. } => {
                self.resolve_type_path(view);
                self.resolve_type(target);
            }
            Type::Tuple { elems, .. } => {
                for elem in elems {
                    self.resolve_type(elem);
                }
            }
        }
    }

    /// Resolve the type of a value, which is no trait, function or constant;
    /// an entity only where `instance` allows one.
    fn resolve_value_type(&mut self, ty: &Type, instance: bool) {
        self.resolve_type(ty);
        self.check_value_type(ty, instance, true);
    }

    /// `head` is false for a type argument, where a name may be a value's.
    fn check_value_type(&mut self, ty: &Type, instance: bool, head: bool) {
        let path = match ty {
            Type::Path(path) => path,
            Type::Indexed { base, .. } => return self.check_value_type(base, instance, head),
            Type::Tuple { elems, .. } => {
                return (elems.iter()).for_each(|elem| self.check_value_type(elem, false, head));
            }
            Type::Generic { base, args, .. } => {
                for argument in args {
                    if let GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } =
                        argument
                    {
                        self.check_value_type(ty, false, false);
                    }
                }
                return self.check_value_type(base, instance, head);
            }
            Type::View { .. } => return,
        };
        let kind = (self.out.resolved(path.span)).and_then(|id| self.out.kind_of(id));
        let (what, help) = match kind {
            Some(DefKind::Trait) => (
                "a trait",
                "a value has a type: take any that implements the trait with a parameter, \
                 `fn f<T: Trait>(value: T)`",
            ),
            Some(DefKind::Entity) if !instance => (
                "an entity",
                "an entity is hardware, not a value; `let` an instance in an implementation",
            ),
            Some(DefKind::Fn) if head => ("a function", "write the type the function returns"),
            Some(DefKind::Const) if head => ("a constant", "write the constant's type"),
            Some(DefKind::EnumVariant) if head => ("a variant", "write its enum"),
            _ => return,
        };
        self.sink.emit(
            Diagnostic::error(format!("`{}` is {what}, not a type", path_text(path)))
                .with_code(codes::TYPE_MISMATCH)
                .at(path.span)
                .help(help),
        );
    }

    /// Resolve a type path, reporting an unknown name with a close-spelling
    /// suggestion where one exists.
    fn resolve_type_path(&mut self, p: &Path) {
        if p.segments.is_empty() {
            return;
        }
        if p.segments.len() == 1 {
            let name = p.segments[0].text.clone();
            if let Some(id) = self.lookup_beyond_fields(&name) {
                self.record_qualified_use(p.span, id);
                self.mark_impl_param_use(id);
            } else {
                let help = match self.suggest(&name) {
                    // The retired single operator trait (spec 3.25).
                    _ if name == "Operator" => "`Operator` was split: a standard operator \
                        implements its named trait (`Add<Rhs, Out>`, `Sub`, `Mul`, `Div`, \
                        `Shl`, `Shr`, `And`, `Or`, `Not<Out>`) and a user symbol \
                        `BinaryOperator<\"sym\", Rhs, Out>`"
                        .to_string(),
                    // The retired text type (alloc proposal).
                    _ if name == "string" => "`string` was split: fixed text is `[Char; N]` \
                        (a literal `\"abc\"` is a `[Char; 3]`), and growable testbench text \
                        is `String`"
                        .to_string(),
                    // Replaced by the trait of the type that is stored into.
                    _ if name == "Into" => "`impl Into<T> for S` is written \
                        `impl Assign<S> for T { static fn assign(value: S) -> T { .. } }`"
                        .to_string(),
                    _ if name == "CustomOperator" => "`CustomOperator` was renamed \
                        `BinaryOperator<\"op\", Rhs, Out>`"
                        .to_string(),
                    Some(s) => format!("did you mean `{s}`?"),
                    None => "declare it, or import it with `use`".to_string(),
                };
                self.sink.emit(
                    Diagnostic::error(format!("unknown type `{name}`"))
                        .with_code(codes::UNKNOWN_NAME)
                        .at(p.span)
                        .help(help),
                );
            }
        } else if matches!(p.segments.as_slice(), [first, name]
            if first.text == "Self" && self.trait_types.contains(&name.text))
        {
            // `Self::Item` in a trait: the associated type each impl names.
        } else if let Some(param) = match p.segments.as_slice() {
            [first, _] => self
                .lookup_beyond_fields(&first.text)
                .filter(|id| self.out.def(*id).map(|d| d.kind) == Some(DefKind::Param)),
            _ => None,
        } {
            // `S::Item` of `fn pull<S: Source>`: the associated type of
            // whatever `S` is bound to, which the checker reads (#901).
            self.record_qualified_use(p.segments[0].span, param);
            self.mark_impl_param_use(param);
        } else {
            let last = p.segments.last().unwrap().text.clone();
            let module = p.segments[..p.segments.len() - 1]
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            if let Some(id) = self.lookup_module_export(&module, &last, false) {
                self.record_qualified_use(p.span, id);
            } else {
                self.error(
                    codes::UNKNOWN_NAME,
                    p.span,
                    format!("unknown type `{}`", path_text(p)),
                );
            }
        }
    }

    /// Resolve an enum's derivation head before inherited variant paths are
    /// visited, without diagnosing an unknown name twice. The ordinary item
    /// pass later calls `resolve_type_path` and owns any error.
    fn pre_resolve_type_path(&mut self, path: &Path) {
        let id = match path.segments.as_slice() {
            [name] => self.lookup(&name.text),
            segments if !segments.is_empty() => {
                let leaf = &segments[segments.len() - 1].text;
                let module = segments[..segments.len() - 1]
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                self.lookup_module_export(&module, leaf, false)
            }
            _ => None,
        };
        if let Some(id) = id {
            self.record_qualified_use(path.span, id);
        }
    }

    /// Resolve an expression and its operands. Literal leaves bind nothing; a
    /// suffix such as the `ns` in `1ns` is not a value path.
    fn resolve_expr(&mut self, e: &Expr) {
        match e {
            // Literal leaves; a suffix (`1ns`) is not a value path — it binds
            // to a suffix definition during type checking.
            Expr::Int { .. }
            | Expr::SuffixLit { .. }
            | Expr::BitStrLit { .. }
            | Expr::CharLit { .. }
            | Expr::StrLit { .. } => {}
            Expr::Path(p) => {
                if !self.resolve_attribute_path(p) {
                    self.resolve_value_path(p);
                }
            }
            Expr::IfExpr {
                cond, then, els, ..
            } => {
                self.resolve_expr(cond);
                self.resolve_expr(then);
                self.resolve_expr(els);
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.resolve_expr(scrutinee);
                for arm in arms {
                    self.resolve_pattern(&arm.pattern);
                    self.resolve_block(&arm.body);
                }
            }
            Expr::Field { base, .. } => self.resolve_expr(base),
            Expr::SysAttr { base, attr, .. } => {
                self.resolve_expr(base);
                self.resolve_attribute_use(attr);
            }
            Expr::Index { base, index, .. } => {
                self.resolve_expr(base);
                self.resolve_expr(index);
            }
            Expr::Range { lo, hi, .. } => {
                self.resolve_expr(lo);
                self.resolve_expr(hi);
            }
            Expr::PartialRange { lo, hi, .. } => {
                if let Some(lo) = lo {
                    self.resolve_expr(lo);
                }
                if let Some(hi) = hi {
                    self.resolve_expr(hi);
                }
            }
            Expr::Unary { rhs, .. } => self.resolve_expr(rhs),
            Expr::Binary { lhs, rhs, .. } => {
                self.resolve_expr(lhs);
                self.resolve_expr(rhs);
            }
            Expr::Call {
                callee,
                type_args,
                qualifier,
                args,
                bang,
                span,
            } => {
                // `builtin # print(..)` of `core`'s macros names the compiler's
                // own operation, whatever `print` is where the macro is used.
                if *bang && matches!(callee.as_ref(), Expr::Path(_)) {
                } else if let Expr::Path(path) = callee.as_ref() {
                    // Parentheses select a function, not an attribute read.
                    self.resolve_value_path(path);
                    if !type_args.is_empty() {
                        self.generic_calls.push((path.span, type_args.len(), *span));
                    }
                } else {
                    self.resolve_expr(callee);
                }
                if let Some(qualifier) = qualifier {
                    self.resolve_type(qualifier);
                }
                for arg in type_args {
                    match arg {
                        // `Word<x::length>(v)`: a width read from a value.
                        GenericArg::PositionalType(Type::Path(path))
                            if self.resolve_attribute_path(path) => {}
                        GenericArg::Positional(e) | GenericArg::Named { value: e, .. } => {
                            self.resolve_expr(e)
                        }
                        GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => {
                            self.resolve_type(ty)
                        }
                    }
                }
                for a in args {
                    self.resolve_expr(a);
                }
            }
            Expr::Construct {
                ty, args, spread, ..
            } => {
                if let Some(ty) = ty {
                    self.resolve_type(ty);
                }
                for c in args {
                    if let Some(v) = &c.value {
                        self.resolve_expr(v);
                    }
                }
                if let Some(spread) = spread {
                    self.resolve_expr(spread);
                }
            }
            Expr::Concat { parts, .. } | Expr::Tuple { elems: parts, .. } => {
                for p in parts {
                    self.resolve_expr(p);
                }
            }
            Expr::Array { elems, .. } => {
                for e in elems {
                    self.resolve_expr(e);
                }
            }
            Expr::Repeat { value, count, .. } => {
                self.resolve_expr(value);
                self.resolve_expr(count);
            }
        }
    }

    /// Resolve a value-position path. `Enum::Variant` is checked strictly;
    /// a plain identifier is recorded if known but never errors if not (signal
    /// / port / field scoping is completed by the type checker).
    /// Resolve a match pattern's names — an enum-variant path, or each
    /// alternative of an or-pattern (`A | B`).
    fn resolve_pattern(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Path(p) => self.resolve_value_path(p),
            Pattern::Or { alts, .. } | Pattern::Tuple { elems: alts, .. } => {
                for a in alts {
                    self.resolve_pattern(a);
                }
            }
            Pattern::Bounds { lo, hi, .. } => {
                for bound in [lo, hi].into_iter().flatten() {
                    self.resolve_expr(bound);
                }
            }
            _ => {}
        }
    }

    /// Select attributes only after checking namespace ownership, not by spelling alone.
    fn resolve_attribute_use(&mut self, attr: &Ident) {
        if !SYS_ATTRS.contains(&attr.text.as_str()) && !PHASE2_ATTRS.contains(&attr.text.as_str()) {
            if let Some(id) = self.lookup_attr(&attr.text) {
                if !TEST_DIRECTIVES
                    .iter()
                    .any(|name| self.out.builtin_attribute(name) == Some(id))
                {
                    self.record_qualified_use(attr.span, id);
                }
            }
        }
    }

    fn resolve_attribute_path(&mut self, path: &Path) -> bool {
        let Some((attribute, prefix)) = path.segments.split_last() else {
            return false;
        };
        if prefix.is_empty() {
            return false;
        }
        let module = prefix
            .iter()
            .map(|name| name.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        let owner = if prefix.len() == 1 && prefix[0].text == "Self" {
            self.current_impl_owner.or_else(|| self.lookup("Self"))
        } else if prefix.len() == 1 {
            self.lookup_beyond_fields(&prefix[0].text)
        } else {
            let module = prefix[..prefix.len() - 1]
                .iter()
                .map(|name| name.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            self.lookup_module_export(&module, &prefix[prefix.len() - 1].text, false)
        };
        if owner.is_some_and(|id| {
            self.out.kind_of(id) == Some(DefKind::Enum)
                && self.variant(id, &attribute.text).is_some()
                || self
                    .associated_values
                    .contains(&(id, attribute.text.clone()))
        }) {
            return false;
        }
        let value = owner.is_some_and(|id| {
            matches!(
                self.out.kind_of(id),
                Some(DefKind::Local | DefKind::Param | DefKind::Const)
            )
        });
        let known = SYS_ATTRS.contains(&attribute.text.as_str())
            || PHASE2_ATTRS.contains(&attribute.text.as_str())
            || self.type_attribute_names.contains(&attribute.text)
            || self.lookup_attr(&attribute.text).is_some();
        // `m::event` in `module m;`: a port or a field `m` is the nearer name,
        // as a local is, though this pass binds neither as a value here.
        if !value
            && self.loaded_modules.contains(&module)
            && !(known && self.names_port_or_field(prefix))
        {
            return false;
        }
        if !value && !known {
            return false;
        }
        let prefix = Path {
            segments: prefix.to_vec(),
            span: prefix[0].span.to(prefix[prefix.len() - 1].span),
        };
        self.out.attribute_accesses.insert(path.span);
        self.resolve_expr(&Expr::Path(prefix));
        self.resolve_attribute_use(attribute);
        true
    }

    /// Whether `prefix` is one name, and that a port of the entity being
    /// implemented or a field its method reads by name.
    fn names_port_or_field(&self, prefix: &[Ident]) -> bool {
        let [name] = prefix else {
            return false;
        };
        let port = self.current_impl_owner.is_some_and(|owner| {
            (self.entity_ports.get(&owner)).is_some_and(|ports| ports.contains(&name.text))
        });
        let field = (self.scopes.iter().rev())
            .find_map(|scope| scope.get(&name.text))
            .is_some_and(|id| self.field_defs.contains_key(id));
        port || field
    }

    /// Resolve a value path: a local, a constant, or an enum variant. A
    /// qualified path checks the exact module rather than any in scope.
    fn resolve_value_path(&mut self, p: &Path) {
        if p.is_boolean_literal() {
            let variant = &p.segments[1].text;
            let Some(owner) = self.out.lang("bool") else {
                self.error(
                    codes::LANG_ITEM,
                    p.span,
                    format!("Boolean literal `{variant}` requires the registered `bool` enum"),
                );
                return;
            };
            if self.out.kind_of(owner) != Some(DefKind::Enum) {
                self.error(
                    codes::LANG_ITEM,
                    p.span,
                    "Boolean literals require the `bool` lang role to name an enum".to_string(),
                );
            } else if let Some(id) = self.variant(owner, variant) {
                self.record_variant_use(p.span, owner, id);
            } else {
                self.error(
                    codes::LANG_ITEM,
                    p.span,
                    format!("the registered Boolean enum has no variant `{variant}`"),
                );
            }
            return;
        }
        // `self::helper()` beside a receiver: the import pass leaves a
        // receiver-shadowed `self::` alone (its attribute reads stay on the
        // value), but parentheses select a function, so the qualifier is
        // the current module.
        if let [first, last] = p.segments.as_slice() {
            let id = self
                .current_module
                .as_deref()
                .filter(|_| first.text == "self")
                .and_then(|module| self.lookup_module_export(module, &last.text, false));
            if let Some(id) = id {
                self.record_qualified_use(p.span, id);
                return;
            }
        }
        if p.segments.len() >= 2 {
            let enum_position = p.segments.len() - 2;
            let head = p.segments[enum_position].text.clone();
            let enum_id = if enum_position == 0 && head == "Self" {
                self.current_impl_owner
                    .or_else(|| self.lookup_beyond_fields(&head))
            } else if enum_position == 0 {
                self.lookup_beyond_fields(&head)
            } else {
                let module = p.segments[..enum_position]
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                self.lookup_module_export(&module, &head, false)
            };
            if let Some(id) = enum_id {
                if self.out.kind_of(id) == Some(DefKind::Enum) {
                    let var = p.segments.last().expect("two segments").text.clone();
                    // `Phase::default()` is the `Default` trait's constructor,
                    // not a variant — the same default `Phase()` builds.
                    // Resolving `Enum::x` as a variant first made the
                    // documented pair disagree.
                    // An associated function of the enum (`State::default_state()`)
                    // is a call, not a variant (#265).
                    if matches!(var.as_str(), "default" | "new")
                        || self.associated_values.contains(&(id, var.clone()))
                    {
                        self.record_qualified_use(p.segments[enum_position].span, id);
                        return;
                    }
                    match self.variant(id, &var) {
                        Some(vid) => {
                            self.record_variant_use(p.span, id, vid);
                            // Record the qualifier too. A derived enum shares
                            // its base's variant ids, so `Mid::B` and `Base::B`
                            // resolve to the same variant def. Its selected
                            // owner is retained separately; this qualifier use
                            // also marks the enum used for the import lint.
                            //
                            // Macro expansion can give all segments one span;
                            // keep the path's variant identity in that case.
                            if p.segments[enum_position].span != p.span {
                                self.record_qualified_use(p.segments[enum_position].span, id);
                            }
                        }
                        None => self.error(
                            codes::UNKNOWN_NAME,
                            p.span,
                            format!("`{var}` is not a variant of enum `{head}`"),
                        ),
                    }
                    return;
                }
                // An associated value/function path records the declaration
                // identity on its owning type, not on the first module
                // qualifier.  `a::record::Pair::new` must therefore attach
                // `Pair`'s DefId to the `Pair` segment; downstream lookup uses
                // that span to distinguish equal type leaves across modules.
                self.record_qualified_use(p.segments[enum_position].span, id);
                return;
            }
            // A module-qualified declaration (`pkg::VALUE`). Modules are not
            // definitions themselves yet, so resolve the exported leaf.
            if let Some(last) = p.segments.last() {
                let module = p.segments[..p.segments.len() - 1]
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                if let Some(id) = self.lookup_module_export(&module, &last.text, false) {
                    self.record_qualified_use(p.span, id);
                }
            }
        } else if let Some(name) = p.segments.first() {
            if let Some(id) = self.lookup(&name.text) {
                self.record_qualified_use(p.span, id);
                self.mark_impl_param_use(id);
                self.record_implicit_field(p, id);
            }
        }
    }

    /// A bare field name is `self.<field>`: record the field, and resolve a
    /// zero-width `self` at its start for the rewrite to use.
    fn record_implicit_field(&mut self, p: &Path, id: DefId) {
        let Some(field) = self.field_defs.get(&id).cloned() else {
            return;
        };
        let Some(receiver) = self.lookup("self") else {
            return;
        };
        let at = Span {
            end: p.span.start,
            ..p.span
        };
        self.out.uses.insert(at, receiver);
        self.out.implicit_fields.insert(p.span, field);
    }

    /// The field names a member of an implementation of `target` sees
    /// through its receiver: a struct's own and its derivation bases'.
    fn receiver_fields(&self, target: &Type) -> Vec<String> {
        // `impl Stream Sink`: the fields are the backing struct's (#960).
        if let Type::View { target, .. } = target {
            return self.receiver_fields(target);
        }
        let mut names = Vec::new();
        let mut current = type_head_path(target).and_then(|path| {
            self.out
                .uses
                .get(&path.span)
                .copied()
                .or_else(|| path.segments.last().and_then(|s| self.lookup(&s.text)))
        });
        let mut seen = HashSet::new();
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            let Some((fields, base)) = self.struct_fields.get(&id) else {
                break;
            };
            names.extend(fields.iter().cloned());
            current = base
                .as_ref()
                .and_then(type_head_path)
                .and_then(|path| path.segments.last())
                .and_then(|segment| self.lookup(&segment.text));
        }
        names
    }

    /// A generic entity's inherent impl must bind its parameters the way Rust
    /// does: `impl<W: integer> Counter<W>` introduces `W` and applies it to
    /// the target. Two shapes used to be accepted and are not equivalent —
    /// `impl<W: integer> Counter<W>` uses `W` without binding it, and bare
    /// `impl Counter` leaves the parameters implicit. Only view-applied
    /// targets (`impl Stream<T> StreamSource`) and trait impls are exempt.
    fn check_impl_binder(&mut self, im: &ImplDecl) {
        if im.trait_.is_some() || matches!(im.target, Type::View { .. }) {
            return;
        }
        let Some(owner_id) =
            type_head_path(&im.target).and_then(|path| self.out.resolved(path.span))
        else {
            return;
        };
        let Some(declared) = self.decl_param_order.get(&owner_id).map(Vec::len) else {
            return;
        };
        if declared == 0 {
            return;
        }
        let owner = self
            .out
            .qualified_name(owner_id)
            .or_else(|| {
                self.out
                    .def(owner_id)
                    .map(|definition| definition.name.clone())
            })
            .unwrap_or_else(|| "<type>".to_string());
        let span = im.span;
        let args = match &im.target {
            Type::Generic { args, .. } => args.len(),
            _ => 0,
        };
        if args == 0 {
            let message = if im.params.params.is_empty() {
                format!("missing generic arguments for `{owner}`")
            } else {
                format!("`{owner}` is written without its generic arguments here")
            };
            self.sink.emit(
                Diagnostic::error(message)
                    .with_code(codes::TYPE_MISMATCH)
                    .at(span)
                    .help(format!(
                        "bind the parameters and apply them: \
                         `impl<..> {owner}<..>`, as `impl<T> Vec<T>` does in Rust"
                    )),
            );
            return;
        }
        if args != declared {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{owner}` declares {declared} parameter(s) but {args} were applied here"
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(span),
            );
            return;
        }
        // Each argument is one of the bound names, or a constant that
        // specializes the impl to the instances with that value (`impl<T>
        // Vector<T, 3>`, owner 2026-12-10), as rustc's `impl Foo<3>`. Every
        // bound name is applied, or `W` would mean nothing the target says.
        let bound: HashSet<&str> = im
            .params
            .params
            .iter()
            .map(|p| p.name.text.as_str())
            .collect();
        let Type::Generic { args, .. } = &im.target else {
            return;
        };
        let mut applied: HashSet<&str> = HashSet::new();
        for arg in args {
            match arg {
                GenericArg::Positional(Expr::Path(path)) if matches!(path.segments.as_slice(), [seg] if bound.contains(seg.text.as_str())) =>
                {
                    applied.insert(path.segments[0].text.as_str());
                }
                GenericArg::Positional(Expr::Int { .. }) => {}
                _ => {
                    self.sink.emit(
                        Diagnostic::error(format!(
                            "`{owner}` must be applied to the parameters this `impl` binds"
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(span)
                        .help(
                            "apply a bound name, or an integer literal for an impl of \
                             the instances with that value: `impl<T> Vector<T, 3>`",
                        ),
                    );
                    return;
                }
            }
        }
        if let Some(unapplied) = im
            .params
            .params
            .iter()
            .find(|p| !applied.contains(p.name.text.as_str()))
        {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`impl` binds `{}` but does not apply it to `{owner}`",
                    unapplied.name.text
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(span)
                .help("every parameter the `impl` binds must be applied to the target"),
            );
        }
    }

    /// Record a use of an impl's generic parameter, so the unused-parameter lint
    /// sees uses that occur in impl members.
    fn mark_impl_param_use(&mut self, id: DefId) {
        if self.out.kind_of(id) != Some(DefKind::Param) {
            return;
        }
        let Some(owner) = self.current_impl_owner else {
            return;
        };
        let Some(name) = self.out.def(id).map(|def| def.name.clone()) else {
            return;
        };
        if let Some(&decl_id) = self.current_impl_renames.get(&name) {
            self.impl_used_decl_params.insert(decl_id);
            return;
        }
        if let Some(&decl_id) = self.decl_params.get(&(owner, name)) {
            self.impl_used_decl_params.insert(decl_id);
        }
    }

    /// Record a qualified use of a definition, so visibility can be checked
    /// against the module that owns it.
    fn record_qualified_use(&mut self, use_span: Span, id: DefId) {
        if let Some(owner) = self.resolving_const {
            if self.out.kind_of(id) == Some(DefKind::Const) {
                self.const_edges.push((owner, id, use_span));
            }
        }
        // A private import is diagnosed at the import itself. Keep resolving
        // uses through that binding so one mistake does not cascade onto every
        // later reference in the importing module.
        let imported = self.imported_at.get(&id).into_iter().flatten();
        if { imported }.any(|name| self.same_module(*name, use_span)) {
            self.record_use(use_span, id);
            return;
        }
        // A local has no visibility: another module's macro may read, in its own
        // file, one that is declared where it was called.
        let private = self.out.def(id).and_then(|d| {
            d.span
                .filter(|_| d.kind != DefKind::Local)
                .filter(|decl_span| !d.is_pub && !self.same_module(*decl_span, use_span))
                .map(|decl_span| (d.name.clone(), decl_span))
        });
        if let Some((name, decl_span)) = private {
            self.sink.emit(
                Diagnostic::error(format!(
                    "`{name}` is private and cannot be accessed from another module"
                ))
                .with_code(codes::PRIVATE_IMPORT)
                .at(use_span)
                .label(decl_span, "declared private here")
                .help("mark it `pub` in its module to export it"),
            );
        } else {
            self.record_use(use_span, id);
        }
    }

    fn record_use(&mut self, use_span: Span, id: DefId) {
        let new = self.out.uses.insert(use_span, id) != Some(id);
        if new && self.out.kind_of(id) == Some(DefKind::Param) {
            self.used_params.insert(id);
        }
    }

    /// Reject a public signature that names a private nominal type: such an API
    /// would be exported but impossible for its users to name (E-P025).
    fn check_public_interfaces(&mut self, modules: &[Module]) {
        let structs: HashMap<DefId, &StructDecl> = modules
            .iter()
            .flat_map(|module| module.items.iter())
            .filter_map(|item| match item {
                Item::Struct(structure) => self
                    .out
                    .declared(structure.name.span)
                    .map(|id| (id, structure)),
                _ => None,
            })
            .collect();
        let aliases: HashMap<DefId, &Type> = modules
            .iter()
            .flat_map(|module| module.items.iter())
            .filter_map(|item| match item {
                Item::Using(Using {
                    kind: UsingKind::Alias { name, ty, .. },
                    ..
                }) => self.out.declared(name.span).map(|id| (id, ty)),
                _ => None,
            })
            .collect();
        for module in modules {
            for item in &module.items {
                match item {
                    Item::Const(c) if c.is_pub => self.check_public_type(&c.ty, "public constant"),
                    Item::Fn(f) if f.is_pub => self.check_public_fn(f, "public function"),
                    Item::ExternBlock { fns, .. } => {
                        for f in fns.iter().filter(|f| f.is_pub) {
                            self.check_public_fn(f, "public extern function");
                        }
                    }
                    Item::Struct(s) if s.is_pub => {
                        self.check_public_params(&s.params, "public struct");
                        if let Some(base) = &s.base {
                            self.check_public_type(base, "public struct representation");
                        }
                        for field in s.fields.iter().filter(|field| field.is_pub) {
                            self.check_public_type(&field.ty, "public struct field");
                        }
                    }
                    Item::View(v) if v.is_pub => {
                        self.check_public_params(&v.params, "public view");
                        self.check_public_type(&v.target, "public view backing type");
                        for field in &v.fields {
                            if let Some(ty) = self.view_field_type(
                                &v.target,
                                &field.name.text,
                                &structs,
                                &aliases,
                            ) {
                                // A view deliberately exposes even a private
                                // backing field. Its type is consequently part
                                // of the exported structural interface and must
                                // be nameable independently of the field's raw
                                // representation visibility.
                                self.check_public_type(&ty, "public view field");
                            }
                        }
                    }
                    Item::Enum(e) if e.is_pub => {
                        if let Some(repr) = &e.repr {
                            self.check_public_type(repr, "public enum representation");
                        }
                    }
                    Item::Entity(e) if e.is_pub => {
                        self.check_public_params(&e.params, "public entity");
                        for port in &e.ports {
                            self.check_public_type(&port.ty, "public entity port");
                        }
                    }
                    Item::Trait(t) if t.is_pub => {
                        self.check_public_params(&t.params, "public trait");
                        for f in &t.items {
                            self.check_public_fn(f, "public trait method");
                        }
                    }
                    Item::AttrDecl(a) if a.is_pub => {
                        self.check_public_type(&a.ty, "public attribute")
                    }
                    Item::Using(u) if u.is_pub => {
                        // `$`: `syntax::assoc`'s record of an associated type,
                        // which no source names.
                        if let UsingKind::Alias { name, ty, .. } = &u.kind {
                            if !name.text.contains('$') {
                                self.check_public_type(ty, "public type alias");
                            }
                        }
                    }
                    Item::Impl(im)
                        if im.trait_.is_none() && self.public_impl_target(&im.target) =>
                    {
                        for f in im.items.iter().filter_map(|item| match item {
                            ImplItem::Fn(f) if f.is_pub => Some(f),
                            _ => None,
                        }) {
                            self.check_public_fn(f, "public inherent method");
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// The declared type of one field a view projects, following aliases and
    /// nominal derivation to the backing struct.
    fn view_field_type(
        &self,
        target: &Type,
        field: &str,
        structs: &HashMap<DefId, &StructDecl>,
        aliases: &HashMap<DefId, &Type>,
    ) -> Option<Type> {
        let mut current = self.struct_type_id(target, structs, aliases, &mut HashSet::new())?;
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(current) {
                return None;
            }
            let structure = structs.get(&current)?;
            if let Some(found) = structure.fields.iter().find(|item| item.name.text == field) {
                return Some(found.ty.clone());
            }
            current = self.struct_type_id(
                structure.base.as_ref()?,
                structs,
                aliases,
                &mut HashSet::new(),
            )?;
        }
    }

    /// The struct definition a type expression ultimately names, following
    /// aliases and derivation bases without looping.
    fn struct_type_id(
        &self,
        ty: &Type,
        structs: &HashMap<DefId, &StructDecl>,
        aliases: &HashMap<DefId, &Type>,
        seen_aliases: &mut HashSet<DefId>,
    ) -> Option<DefId> {
        let id = match ty {
            Type::Path(path) => self.out.resolved(path.span)?,
            Type::Generic { base, .. } | Type::Indexed { base, .. } => {
                return self.struct_type_id(base, structs, aliases, seen_aliases);
            }
            Type::View { target, .. } => {
                return self.struct_type_id(target, structs, aliases, seen_aliases);
            }
            Type::Tuple { .. } => return None,
        };
        if structs.contains_key(&id) {
            return Some(id);
        }
        let alias = aliases.get(&id)?;
        seen_aliases
            .insert(id)
            .then(|| self.struct_type_id(alias, structs, aliases, seen_aliases))?
    }

    /// An inherent method is externally reachable only when its owning type
    /// is externally nameable. `pub fn` on a private struct is still useful as
    /// an API within the module, but it cannot leak a signature outside that
    /// module because callers cannot name the receiver type there.
    fn public_impl_target(&self, ty: &Type) -> bool {
        let path = match ty {
            Type::Path(path) => path,
            Type::Generic { base, .. } | Type::Indexed { base, .. } => {
                return self.public_impl_target(base);
            }
            Type::View { view, .. } => view,
            Type::Tuple { .. } => return false,
        };
        self.out.resolved(path.span).is_some_and(|id| {
            self.out.def(id).is_some_and(|definition| {
                definition.is_pub
                    || matches!(
                        definition.kind,
                        DefKind::Builtin | DefKind::Param | DefKind::Local
                    )
            })
        })
    }

    /// Check that a public function's signature exposes no private type.
    fn check_public_fn(&mut self, function: &FnDecl, context: &str) {
        self.check_public_params(&function.generics, context);
        for parameter in &function.params {
            if let Some(ty) = &parameter.ty {
                self.check_public_type(ty, context);
            }
        }
        if let Some(ret) = &function.ret {
            self.check_public_type(ret, context);
        }
    }

    /// Check that public generic bounds expose no private type.
    fn check_public_params(&mut self, params: &Params, context: &str) {
        for param in &params.params {
            if let Some(bound) = &param.bound {
                self.check_public_type(bound, context);
            }
        }
    }

    /// Check one type in a public position, recursing through its arguments.
    fn check_public_type(&mut self, ty: &Type, context: &str) {
        match ty {
            Type::Path(path) => self.check_public_path(path, context),
            Type::Indexed { base, .. } => self.check_public_type(base, context),
            Type::Generic { base, args, .. } => {
                self.check_public_type(base, context);
                for arg in args {
                    match arg {
                        GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => {
                            self.check_public_type(ty, context)
                        }
                        GenericArg::Positional(_) | GenericArg::Named { .. } => {}
                    }
                }
            }
            Type::View { view, target, .. } => {
                self.check_public_path(view, context);
                self.check_public_type(target, context);
            }
            Type::Tuple { elems, .. } => {
                for elem in elems {
                    self.check_public_type(elem, context);
                }
            }
        }
    }

    /// Check one resolved path in a public position, reporting E-P025 when it
    /// names a private declaration from another module.
    fn check_public_path(&mut self, path: &Path, context: &str) {
        let Some(id) = self.out.resolved(path.span) else {
            return;
        };
        let Some(definition) = self.out.def(id).cloned() else {
            return;
        };
        if definition.is_pub
            || matches!(
                definition.kind,
                DefKind::Builtin | DefKind::Param | DefKind::Local
            )
        {
            return;
        }
        let mut diagnostic = Diagnostic::error(format!(
            "{context} exposes private type `{}`",
            definition.name
        ))
        .with_code(codes::PRIVATE_INTERFACE)
        .at(path.span)
        .help("make the referenced type public, or keep this declaration private");
        if let Some(span) = definition.span {
            diagnostic = diagnostic.label(span, "private type declared here");
        }
        self.sink.emit(diagnostic);
    }

    /// Whether two spans belong to the same module. Files are not modules: two
    /// files may declare the same one and share its private names.
    fn same_module(&self, a: Span, b: Span) -> bool {
        match (
            self.file_modules.get(&a.file),
            self.file_modules.get(&b.file),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => a.file == b.file,
        }
    }

    // --- scopes & lookup ----------------------------------------------------

    /// Push a new lexical scope.
    fn enter(&mut self) {
        self.scopes.push(HashMap::new());
    }

    /// Pop the innermost lexical scope.
    fn exit(&mut self) {
        self.scopes.pop();
    }

    /// `lint`: record each param for the unused-parameter lint (true for a
    /// declaration's generics, false for an impl's — an impl type param used
    /// only in the target would otherwise read as unused).
    fn bind_params(&mut self, params: &Params, lint: bool, owner: Option<DefId>) {
        self.check_repeated_parameters(params.params.iter().map(|p| (&p.name.text, p.name.span)));
        for p in &params.params {
            let id = self.add_def(
                p.name.text.clone(),
                DefKind::Param,
                false,
                Some(p.name.span),
                None,
            );
            self.bind(&p.name.text, id);
            if lint {
                self.param_sites.push((p.name.span, id));
                if let Some(owner) = owner {
                    self.decl_params.insert((owner, p.name.text.clone()), id);
                    self.decl_param_order.entry(owner).or_default().push(id);
                }
            }
            if let Some(bound) = &p.bound {
                self.resolve_type(bound);
            }
            if let Some(kind) = declarations::parameter_kind(p, &self.out) {
                self.out.parameter_kinds.insert(id, kind);
            }
        }
    }

    /// Bind a local name in the innermost scope.
    fn bind_local(&mut self, name: &str, span: Span) {
        let id = self.add_def(name.to_string(), DefKind::Local, false, Some(span), None);
        self.record_body_local(id);
        self.bind(name, id);
    }

    fn bind_value_parameter(&mut self, name: &str, span: Option<Span>, index: usize) -> DefId {
        let id = self.add_def(name.to_string(), DefKind::Local, false, span, None);
        if let Some((owner, _)) = self.current_body {
            self.out.body_bindings.insert(id, (owner, index));
        }
        self.bind(name, id);
        id
    }

    fn record_body_local(&mut self, id: DefId) {
        if let Some((owner, next)) = &mut self.current_body {
            self.out.body_bindings.insert(id, (*owner, *next));
            *next += 1;
        }
    }

    /// Bind a local the compiler introduced, which has no source span.
    fn bind_synthetic_local(&mut self, name: &str) -> DefId {
        let id = self.add_def(name.to_string(), DefKind::Local, false, None, None);
        self.record_body_local(id);
        self.bind(name, id);
        id
    }

    /// Insert `name` into the innermost scope.
    fn bind(&mut self, name: &str, id: DefId) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), id);
        }
    }

    /// `name` where a value is not possible: a type, or the head of a path
    /// (`state::Busy`). A bare field name binds only values, so a field
    /// spelled like a type never hides the type (#380).
    fn lookup_beyond_fields(&self, name: &str) -> Option<DefId> {
        for scope in self.scopes.iter().rev() {
            if let Some(id) = scope.get(name) {
                if !self.field_defs.contains_key(id) {
                    return Some(*id);
                }
            }
        }
        self.lookup_outside_scopes(name)
    }

    /// Find `name` in the nearest enclosing scope.
    fn lookup(&self, name: &str) -> Option<DefId> {
        for scope in self.scopes.iter().rev() {
            if let Some(id) = scope.get(name) {
                return Some(*id);
            }
        }
        self.lookup_outside_scopes(name)
    }

    /// The module-level and builtin part of [`Self::lookup`].
    fn lookup_outside_scopes(&self, name: &str) -> Option<DefId> {
        if let Some(module) = &self.current_module {
            if let Some(id) = self
                .module_defs
                .get(&(module.clone(), name.to_string()))
                .copied()
            {
                return Some(id);
            }
            // An imported attribute lives in the attribute namespace
            // (`lookup_attr`): the prelude's `warn` directive must not
            // capture the `warn!` macro or a value named `warn`.
            if let Some((id, _, _)) = self.module_imports.get(&(module.clone(), name.to_string())) {
                if self.out.kind_of(*id) != Some(DefKind::Attr) {
                    return Some(*id);
                }
            }
            for prelude in PRELUDES {
                if module == prelude {
                    continue;
                }
                if let Some((id, true, _)) = self
                    .module_imports
                    .get(&(prelude.to_string(), name.to_string()))
                {
                    if self.out.kind_of(*id) != Some(DefKind::Attr) {
                        return Some(*id);
                    }
                }
            }
        }
        self.builtins
            .get(name)
            .or_else(|| self.hooks.get(name))
            .copied()
    }

    /// Find an attribute by name, checking the current module before imports.
    fn lookup_attr(&self, name: &str) -> Option<DefId> {
        if let Some(module) = &self.current_module {
            if let Some(id) = self.module_attrs.get(&(module.clone(), name.to_string())) {
                return Some(*id);
            }
            if let Some((id, _, _)) = self.module_imports.get(&(module.clone(), name.to_string())) {
                if self.out.kind_of(*id) == Some(DefKind::Attr) {
                    return Some(*id);
                }
            }
            for prelude in PRELUDES {
                if let Some((id, true, _)) = self
                    .module_imports
                    .get(&(prelude.to_string(), name.to_string()))
                {
                    if self.out.kind_of(*id) == Some(DefKind::Attr) {
                        return Some(*id);
                    }
                }
            }
        }
        self.out.builtin_attrs.get(name).copied()
    }

    /// Find a name exported by `module`, honouring `pub use` re-exports. The
    /// `attr` flag selects the attribute namespace.
    fn lookup_module_export(&self, module: &str, name: &str, attr: bool) -> Option<DefId> {
        let direct = if attr {
            self.module_attrs
                .get(&(module.to_string(), name.to_string()))
        } else {
            self.module_defs
                .get(&(module.to_string(), name.to_string()))
        };
        direct.copied().or_else(|| {
            self.module_imports
                .get(&(module.to_string(), name.to_string()))
                .and_then(|(id, is_pub, _)| is_pub.then_some(*id))
        })
    }

    /// The closest in-scope name to `name` (edit distance <= 2), for a
    /// "did you mean?" suggestion.
    fn suggest(&self, name: &str) -> Option<String> {
        let candidates = self
            .scopes
            .iter()
            .flat_map(|s| s.keys())
            .chain(self.current_module.iter().flat_map(|module| {
                self.module_defs
                    .keys()
                    .filter(move |(owner, _)| owner == module)
                    .map(|(_, name)| name)
                    .chain(
                        self.module_imports
                            .keys()
                            .filter(move |(owner, _)| owner == module)
                            .map(|(_, name)| name),
                    )
            }))
            .chain(self.builtins.keys());
        // Of equally close names the first by spelling: the scopes are hash
        // maps, whose order named another one from run to run.
        candidates
            .map(|candidate| (levenshtein(name, candidate), candidate))
            .filter(|(distance, _)| (1..=2).contains(distance))
            .min()
            .map(|(_, candidate)| candidate.clone())
    }

    /// Retain the selected enum only when the variant's parent is insufficient.
    fn record_variant_use(&mut self, span: Span, owner: DefId, variant: DefId) {
        self.out.uses.insert(span, variant);
        if self
            .out
            .def(variant)
            .and_then(|definition| definition.parent)
            == Some(owner)
        {
            self.out.variant_owner_overrides.remove(&span);
        } else {
            self.out.variant_owner_overrides.insert(span, owner);
        }
    }

    /// The variant `name` of `enum_id`, or `None` when the enum has none.
    fn variant(&self, enum_id: DefId, name: &str) -> Option<DefId> {
        self.enum_variants
            .get(&enum_id)
            .and_then(|m| m.get(name))
            .copied()
    }

    /// Emit an error diagnostic with a stable code at `span`.
    fn error(&mut self, code: &'static str, span: Span, msg: String) {
        self.sink
            .emit(Diagnostic::error(msg).with_code(code).at(span));
    }
}

/// Levenshtein edit distance between two ASCII-ish identifiers.
fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Rewrite each bare field name resolution found (`value` inside a method
/// with a receiver) into the `self.value` every later stage already
/// understands. Its `self` resolves at a zero-width span of its own, recorded
/// during resolution, so the field access and its base never share a span.
pub fn rewrite_implicit_fields(modules: &mut [Module], resolved: &Resolved) {
    if resolved.implicit_fields.is_empty() {
        return;
    }
    for module in modules.iter_mut() {
        if resolved.is_imported(module) {
            continue;
        }
        for item in &mut module.items {
            crate::syntax::walk::walk_item(item, &mut |e| {
                if let Expr::Path(path) = e {
                    if let Some(field) = resolved.implicit_field(path.span) {
                        let span = path.span;
                        let at = Span {
                            end: span.start,
                            ..span
                        };
                        *e = Expr::Field {
                            base: Box::new(Expr::Path(Path {
                                segments: vec![Ident {
                                    text: "self".to_string(),
                                    span: at,
                                }],
                                span: at,
                            })),
                            field: Ident {
                                text: field.to_string(),
                                span,
                            },
                            span,
                        };
                        return false;
                    }
                }
                true
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::FileId;

    #[test]
    fn persistent_receiver_uses_its_formal_slot_across_module_order() {
        let api = "module api; struct Boxed<T> { value: T }
                   impl<T> Boxed<T> { fn inspect() -> T { return self.value; } }";
        let spare = "module spare; pub const LIMIT: integer = 8;";
        let crate_identity = CrateIdentity::new("probe", "v1");
        let mut previous = None;
        for sources in [[api, spare], [spare, api]] {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect();
            let resolved = resolve_with_crate(&mut modules, &mut sink, &crate_identity);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let method = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| match item {
                    Item::Impl(implementation) => {
                        implementation.items.iter().find_map(|item| match item {
                            ImplItem::Fn(function) => Some(function),
                            _ => None,
                        })
                    }
                    _ => None,
                })
                .unwrap();
            let (index, receiver) = method
                .params
                .iter()
                .enumerate()
                .find(|(_, parameter)| parameter.is_self)
                .unwrap();
            let id = resolved.declared(receiver.span).unwrap();
            let owner = resolved
                .persistent_id(resolved.declared(method.name.span).unwrap())
                .unwrap();
            assert_eq!(
                resolved.persistent_reference(id),
                Some(PersistentReference::Local { owner, index })
            );
            if let Some(previous) = &previous {
                assert_eq!(owner, previous);
            }
            previous = Some(owner.clone());
        }
    }

    #[test]
    fn variant_owner_facts_only_store_inherited_owner_differences() {
        let (ordinary, errors) = resolve_src(
            "module user; enum Base { A, B }
            fn base() -> Base { return Base::A; }
            fn flag() -> Bool { return true; }",
        );
        assert_eq!(errors, 0);
        assert!(ordinary.variant_owner_overrides.is_empty());
        let (inherited, errors) = resolve_src(
            "module user; enum Base { A, B }
            enum Derived(Base);
            fn base() -> Base { return Base::A; }
            fn derived() -> Derived { return Derived::A; }
            fn flag() -> Bool { return true; }",
        );
        assert_eq!(errors, 0);
        assert_eq!(inherited.variant_owner_overrides.len(), 1);
        let (&span, &owner) = inherited.variant_owner_overrides.iter().next().unwrap();
        assert_eq!(inherited.def(owner).unwrap().name, "Derived");
        let variant = inherited.def(inherited.resolved(span).unwrap()).unwrap();
        assert_ne!(variant.parent, Some(owner));
        assert_eq!(inherited.def(variant.parent.unwrap()).unwrap().name, "Base");
    }

    #[test]
    fn qualified_attributes_preserve_namespaces_static_members_self_and_shadowing() {
        let sources = [
            "module lookup;
             enum State { Idle, length }
             impl State { static fn choose() -> State { return Self::Idle; } }
             struct Owner { value: integer, State: State }
             impl Owner {
                 pub attr width: integer = 8;
                 const limit: integer = 3;
                 static fn make() -> integer { return Self::limit; }
                 fn inspect() -> integer { let selected: State = State::length; return Self::width + self.value; }
             }
             struct Other { value: integer }
             impl Other { const width: integer = 2; }
             const exported: integer = namespace::length;
             fn probe(signal: integer, namespace: integer) -> integer {
                 let a: integer = signal::old;
                 let b: integer = Owner::width;
                 let c: integer = Other::width;
                 let d: integer = namespace::length;
                 let e: State = State::length;
                 let f: integer = (signal + 1)::length;
                 return Owner::make();
             }",
            "module namespace; pub const length: integer = 12;",
        ];
        for reverse in [false, true] {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect();
            if reverse {
                modules.reverse();
            }
            crate::syntax::methods::self_paths(&mut modules);
            let resolved = resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut attributes = Vec::new();
            let mut paths = Vec::new();
            for item in modules.iter_mut().flat_map(|module| &mut module.items) {
                crate::syntax::walk::walk_item(item, &mut |expression| {
                    match expression {
                        Expr::SysAttr { span, .. } => attributes.push(
                            sources[span.file.0 as usize][span.start as usize..span.end as usize]
                                .to_string(),
                        ),
                        Expr::Path(path) => {
                            let span = path.span;
                            let written = &sources[span.file.0 as usize]
                                [span.start as usize..span.end as usize];
                            paths.push((written.to_string(), path_text(path)));
                            if written == "State::length" || written == "Self::Idle" {
                                assert_eq!(
                                    resolved.resolved(span).and_then(|id| resolved.kind_of(id)),
                                    Some(DefKind::EnumVariant)
                                );
                            }
                        }
                        _ => {}
                    }
                    true
                });
            }
            for expected in [
                "signal::old",
                "Owner::width",
                "Self::width",
                "namespace::length",
                "(signal + 1)::length",
            ] {
                assert!(
                    attributes.iter().any(|written| written == expected),
                    "missing {expected}: {attributes:?}"
                );
            }
            for expected in [
                "Other::width",
                "Self::limit",
                "State::length",
                "Self::Idle",
                "namespace::length",
            ] {
                assert!(
                    paths.iter().any(|(written, _)| written == expected),
                    "missing {expected}: {paths:?}"
                );
            }
            assert!(paths
                .iter()
                .any(|(written, normalized)| written == "Self::limit"
                    && normalized == "lookup::Owner::limit"));
            assert!(!attributes.iter().any(|written| written == "Other::width"));
            assert!(!attributes.iter().any(|written| written == "State::length"));
        }
    }

    #[test]
    fn attribute_rewrite_reaches_generic_bounds_and_impl_targets() {
        let mut sink = DiagnosticSink::new();
        let mut modules = vec![crate::syntax::parse_module(
            FileId(0),
            "module shapes; const seed: integer = 4;
             trait Shape<T> {}
             struct Buffer<T: Shape<[integer; seed::high]>> { data: T }
             impl Shape<[integer; seed::high]> for [integer; seed::high] {}
             fn check<T: Shape<[integer; seed::high]>>() {}",
            &mut sink,
        )];
        let resolved = resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        assert_eq!(resolved.attribute_accesses.len(), 4);
        let mut rewritten = 0;
        for item in &mut modules[0].items {
            crate::syntax::walk::walk_item(item, &mut |expression| {
                if matches!(expression, Expr::SysAttr { .. }) {
                    rewritten += 1;
                }
                true
            });
        }
        assert_eq!(rewritten, 4);
    }

    #[test]
    fn type_attributes_cannot_collide_with_static_members_in_another_impl() {
        let mut sink = DiagnosticSink::new();
        let mut modules = vec![crate::syntax::parse_module(
            FileId(0),
            "module m; struct Packet { value: integer }
             impl Packet { pub attr width: integer = 8; }
             impl Packet { const width: integer = 4; }",
            &mut sink,
        )];
        resolve(&mut modules, &mut sink);
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|d| d.code == Some(codes::DUPLICATE_ITEM))
            .collect();
        assert_eq!(errors.len(), 1, "{:?}", sink.diagnostics());
        assert!(errors[0]
            .message
            .contains("duplicate inherent member `width`"));
    }

    const DIGITAL_PRELUDE: &str = "\n\
        enum Bit { '0', '1' }\n\
        enum Logic { '0', '1', 'Z', 'X', 'U', 'W', 'L', 'H', '-' }\n\
        use core::primitive::Bool;\n";

    /// Resolve `src` with the digital prelude appended, returning the resolution
    /// and its error count.
    fn resolve_src(src: &str) -> (Resolved, usize) {
        let src = format!("{src}{DIGITAL_PRELUDE}");
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(FileId(0), &src, &mut sink);
        assert_eq!(sink.error_count(), 0, "source failed to parse:\n{src}");
        let core = crate::syntax::parse_module(
            FileId(1),
            include_str!("../core/primitive.siox"),
            &mut sink,
        );
        let mut modules = [module, core];
        let resolved = resolve(&mut modules, &mut sink);
        attributes::attach(&mut modules, &resolved, &mut sink);
        (resolved, sink.error_count())
    }

    /// Importing from a module that no loaded file declares names that
    /// module. Reporting it as "no `Inc` in `mylib`" blamed the import list
    /// for a file the compiler had not read. The help names the file the path
    /// maps to; it used to claim only `std::` paths are read from disk, which
    /// stopped being true when imports began loading sibling files.
    #[test]
    fn importing_from_an_unloaded_module_says_so() {
        let sink = diagnostics("module m;\nuse mylib::{Inc};\n");
        let d = sink
            .diagnostics()
            .iter()
            .find(|d| d.message.contains("mylib"))
            .expect("a diagnostic naming the module");
        assert!(
            d.message.contains("no module `mylib` was loaded"),
            "{:?}",
            d.message
        );
        let help = d.help.as_deref().unwrap_or("");
        assert!(help.contains("`mylib.siox`"), "{help}");
        assert!(!help.contains("only `std::` paths"), "{help}");
    }

    /// A module that *was* loaded and lacks the name keeps the message that
    /// describes that, so the two failures stay distinguishable.
    #[test]
    fn importing_a_missing_name_from_a_loaded_module_is_unchanged() {
        let sink = diagnostics("module m;\nuse m::{NoSuch};\n");
        let d = sink
            .diagnostics()
            .iter()
            .find(|d| d.message.contains("NoSuch"))
            .expect("a diagnostic naming the import");
        assert!(
            d.message.contains("unresolved import: no `NoSuch` in `m`"),
            "{:?}",
            d.message
        );
    }

    /// Resolve and return the raw diagnostics, for inspecting help/labels.
    fn diagnostics(src: &str) -> DiagnosticSink {
        let src = format!("{src}{DIGITAL_PRELUDE}");
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(FileId(0), &src, &mut sink);
        let core = crate::syntax::parse_module(
            FileId(1),
            include_str!("../core/primitive.siox"),
            &mut sink,
        );
        resolve(&mut [module, core], &mut sink);
        sink
    }

    /// Resolve several sources as one program and return the sink, for cases
    /// that need more than one module.
    fn module_diagnostics(sources: &[(&str, FileId)]) -> DiagnosticSink {
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<Module> = sources
            .iter()
            .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
            .collect();
        resolve(&mut modules, &mut sink);
        sink
    }

    #[test]
    /// Only the defining module may add inherent members to a nominal type
    /// (E-P026).
    fn foreign_modules_cannot_add_inherent_impls() {
        let sink = module_diagnostics(&[
            (
                "module owner;\npub struct Device { pub value: integer }\n",
                FileId(0),
            ),
            (
                "module user;\nuse owner::{Device};\nimpl Device { pub fn read() -> integer { return self.value; } }\n",
                FileId(1),
            ),
        ]);
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.code == Some(codes::IMPL_COHERENCE))
            .collect();
        assert_eq!(errors.len(), 1, "foreign impl must fail once: {errors:?}");
        assert!(errors[0].message.contains("defining module `owner`"));
        assert!(errors[0]
            .labels
            .iter()
            .any(|label| label.message == "type defined here"));
    }

    #[test]
    /// Coherence is per module, not per file: a second file of the same module
    /// may add inherent members.
    fn inherent_impl_ownership_is_the_module_not_the_source_file() {
        let sink = module_diagnostics(&[
            ("module owner;\npub struct Device(integer);\n", FileId(0)),
            (
                "module owner;\nimpl Device { pub fn read() -> integer { return 0; } }\n",
                FileId(1),
            ),
        ]);
        assert!(sink
            .diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.code != Some(codes::IMPL_COHERENCE)));
    }

    #[test]
    /// Compiler types and aliases are not nominal types of any module, so
    /// neither can gain inherent members.
    fn compiler_types_and_aliases_do_not_gain_inherent_impls() {
        let sink = diagnostics(
            "module m;\ntype Count = integer;\n\
             impl integer { fn raw() -> integer { return self; } }\n\
             impl Count { fn alias() -> integer { return self; } }\n",
        );
        assert_eq!(
            sink.diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.code == Some(codes::IMPL_COHERENCE))
                .count(),
            2
        );
    }

    #[test]
    /// Inherent impls split across blocks still share one member namespace, so a
    /// duplicate across them is reported.
    fn split_inherent_impls_share_one_member_namespace() {
        let sink = diagnostics(
            "module m;\nstruct Register(integer);\n\
             impl Register { fn read() -> integer { return 0; } }\n\
             impl Register { fn read() -> integer { return 1; } }\n",
        );
        let duplicates: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| {
                diagnostic.code == Some(codes::DUPLICATE_ITEM)
                    && diagnostic.message.contains("inherent member `read`")
            })
            .collect();
        assert_eq!(duplicates.len(), 1, "duplicate method must fail once");
        assert!(duplicates[0]
            .labels
            .iter()
            .any(|label| label.message.contains("first declared here as method")));
    }

    #[test]
    /// A named process occupies the entity's member namespace, so it cannot
    /// collide with a `let` or method of that name.
    fn named_processes_share_the_entity_member_namespace() {
        let sink = diagnostics(
            "module m;\nentity Device {}\n\
             impl Device { drive: process {} }\n\
             impl Device { drive: process {} }\n",
        );
        let duplicates: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| {
                diagnostic.code == Some(codes::DUPLICATE_ITEM)
                    && diagnostic.message.contains("inherent member `drive`")
            })
            .collect();
        assert_eq!(
            duplicates.len(),
            1,
            "a process label identifies one process"
        );
        assert!(duplicates[0]
            .labels
            .iter()
            .any(|label| label.message.contains("first declared here as process")));
    }

    #[test]
    /// A generate label is a member name too: it names a hierarchy scope, so
    /// it cannot share its name with a signal or a process.
    fn a_generate_label_shares_the_member_namespace() {
        for src in [
            "module m;\nentity Device {}\nimpl Device { let stages: Bit; stages: for k in 0..1 {} }\n",
            "module m;\nentity Device {}\nimpl Device { tap: process {} tap: if 1 == 1 {} }\n",
        ] {
            let sink = diagnostics(src);
            assert!(
                sink.diagnostics()
                    .iter()
                    .any(|d| d.code == Some(codes::DUPLICATE_ITEM)),
                "want a duplicate for:\n{src}"
            );
        }
    }

    #[test]
    /// Assignment labels inside one process share that process's namespace;
    /// the same label in two processes is fine.
    fn assignment_labels_are_unique_within_a_process() {
        let sink = diagnostics(
            "module m;\nentity Device {}\nimpl Device {\n\
             p: process { step: n = 1; if a { step: n = 2; } }\n\
             q: process { step: n = 3; }\n}\n",
        );
        let duplicates: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|d| d.code == Some(codes::DUPLICATE_ITEM))
            .collect();
        assert_eq!(duplicates.len(), 1, "got {duplicates:#?}");
        assert!(duplicates[0].message.contains("assignment label `step`"));
    }

    #[test]
    /// Two modules may declare the same name with different kinds: a user
    /// `enum Ascii` beside `std::text`'s `struct Ascii`. Each module still
    /// rejects its own duplicate.
    fn equal_names_of_different_kinds_in_different_modules_are_separate() {
        let resolve_sources = |sources: &[&str]| {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<Module> = sources
                .iter()
                .enumerate()
                .map(|(i, src)| crate::syntax::parse_module(FileId(i as u32), src, &mut sink))
                .collect();
            resolve(&mut modules, &mut sink);
            sink
        };
        let separate = resolve_sources(&[
            "module text; pub struct Ascii {}",
            "module user; enum Ascii { 'H', 'i' } fn Ascii2() {}",
        ]);
        assert_eq!(separate.error_count(), 0, "{:#?}", separate.diagnostics());
        let same = resolve_sources(&["module user; struct Ascii {} enum Ascii { 'H' }"]);
        assert!(same
            .diagnostics()
            .iter()
            .any(|d| d.code == Some(codes::DUPLICATE_ITEM)));
    }

    #[test]
    /// A renamed import binds the local name to the declaration itself; the
    /// original name is not bound, and the local name can collide.
    fn a_renamed_import_binds_its_local_name() {
        let resolve_sources = |sources: &[&str]| {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<Module> = sources
                .iter()
                .enumerate()
                .map(|(i, src)| crate::syntax::parse_module(FileId(i as u32), src, &mut sink))
                .collect();
            resolve(&mut modules, &mut sink);
            sink
        };
        let lib = "module lib; pub struct Thing { pub x: integer }";
        let ok = resolve_sources(&[
            lib,
            "module m; use Other = lib::Thing; const C: Other = Other { 1 };",
        ]);
        assert_eq!(ok.error_count(), 0, "{:#?}", ok.diagnostics());
        let missing = resolve_sources(&[
            lib,
            "module m; use Other = lib::Thing; const C: Thing = Thing { 1 };",
        ]);
        assert!(
            missing.error_count() > 0,
            "the original name is not imported"
        );
        let clash = resolve_sources(&[lib, "module m; use Thing = lib::Thing; struct Thing {}"]);
        assert!(
            clash
                .diagnostics()
                .iter()
                .any(|d| d.code == Some(codes::DUPLICATE_ITEM)),
            "{:#?}",
            clash.diagnostics()
        );
    }

    #[test]
    /// Members of different kinds still share one namespace, so a `let` in one
    /// impl block cannot be shadowed by a method of that name in another.
    fn different_inherent_member_kinds_cannot_shadow_across_blocks() {
        let sink = diagnostics(
            "module m;\nentity Device {}\n\
             impl Device { let state: integer = 0; }\n\
             impl Device { const state: integer = 1; }\n",
        );
        assert!(sink.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(codes::DUPLICATE_ITEM)
                && diagnostic.message.contains("inherent member `state`")
        }));
    }

    #[test]
    fn impl_constants_have_constant_ids_without_exporting_lexical_locals() {
        let source = "module constants;
            const VALUE: integer = 1;
            entity Device {}
            impl Device {
                const VALUE: integer = 2;
                process { let value: integer = VALUE; }
            }";
        let mut sink = DiagnosticSink::new();
        let mut module = crate::syntax::parse_module(FileId(0), source, &mut sink);
        let resolved = resolve(std::slice::from_mut(&mut module), &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let Item::Const(outer) = &module.items[0] else {
            panic!("module constant");
        };
        let Item::Impl(implementation) = &module.items[2] else {
            panic!("impl");
        };
        let ImplItem::Const(inner) = &implementation.items[0] else {
            panic!("impl constant");
        };
        let ImplItem::Process(process) = &implementation.items[1] else {
            panic!("process");
        };
        let Stmt::Let(local) = &process.body.stmts[0] else {
            panic!("process local");
        };
        let Some(Expr::Path(value)) = &local.value else {
            panic!("constant reference");
        };
        let outer = resolved.declared(outer.name.span).unwrap();
        let inner = resolved.declared(inner.name.span).unwrap();
        let local = resolved.declared(local.name.span).unwrap();
        assert_ne!(outer, inner);
        assert_eq!(resolved.kind_of(outer), Some(DefKind::Const));
        assert_eq!(resolved.kind_of(inner), Some(DefKind::Const));
        assert_eq!(resolved.kind_of(local), Some(DefKind::Local));
        assert_eq!(resolved.resolved(value.span), Some(inner));
    }

    #[test]
    /// An impl on an applied view is owned by the backing type as well, so both
    /// modules' coherence rules apply.
    fn applied_view_owners_include_the_backing_type() {
        let sink = diagnostics(
            "module m;\n\
             struct Stream { value: integer }\n\
             struct Queue { value: integer }\n\
             view Source for Stream { value out }\n\
             view Source for Queue { value out }\n\
             impl Stream Source { fn get() -> integer { return self.value; } }\n\
             impl Queue Source { fn get() -> integer { return self.value; } }\n",
        );
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        assert!(
            errors.is_empty(),
            "a view leaf overloads by backing type during resolution: {errors:?}"
        );
    }

    #[test]
    /// An import nothing references is linted (W-P005), and std's own imports
    /// never lint the user.
    fn unused_import_lint() {
        // A provider module (`std::lib`) and a user module that imports two of
        // its names but only uses one. The unused one warns; the used one and
        // the std module's own items do not.
        let mut sink = DiagnosticSink::new();
        let provider = crate::syntax::parse_module(
            FileId(0),
            "module std::lib;\npub enum Used { A, B }\npub enum Dead { C }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(1),
            "module m;\nuse std::lib::{Used, Dead};\nentity E { a: Used in, }\n",
            &mut sink,
        );
        resolve(&mut [provider, user], &mut sink);
        let unused: Vec<&str> = sink
            .diagnostics()
            .iter()
            .filter(|d| d.code == Some(codes::UNUSED_IMPORT))
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(unused.len(), 1, "one unused-import warning: {unused:?}");
        assert!(
            unused[0].contains("Dead"),
            "flags Dead, not Used: {unused:?}"
        );
    }

    #[test]
    /// Importing a private item from another module is an error (E-P016); the
    /// public one beside it still resolves.
    fn private_import_is_rejected() {
        // A provider with a private and a `pub` item; a user imports both. Only
        // importing the non-`pub` one is a cross-module visibility violation.
        let mut sink = DiagnosticSink::new();
        let provider = crate::syntax::parse_module(
            FileId(0),
            "module a;\nenum Secret { A }\npub enum Public { B }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(1),
            "module m;\nuse a::{Secret, Public};\nentity E { s: Secret in, p: Public in, }\n",
            &mut sink,
        );
        resolve(&mut [provider, user], &mut sink);
        let private_errors: Vec<&str> = sink
            .diagnostics()
            .iter()
            .filter(|d| d.code == Some(codes::PRIVATE_IMPORT))
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            private_errors.len(),
            1,
            "one private-import error: {private_errors:?}"
        );
        assert!(
            private_errors[0].contains("Secret"),
            "flags Secret, not Public: {private_errors:?}"
        );
    }

    #[test]
    /// Two files declaring the same module share its private names.
    fn private_items_are_shared_by_files_in_the_same_module() {
        let mut sink = DiagnosticSink::new();
        let declaration = crate::syntax::parse_module(
            FileId(0),
            "module a;\nstruct Secret { value: integer }\n",
            &mut sink,
        );
        let use_site = crate::syntax::parse_module(
            FileId(1),
            "module a;\nuse a::{Secret};\nfn keep(value: Secret) -> Secret { return value; }\n",
            &mut sink,
        );
        resolve(&mut [declaration, use_site], &mut sink);
        assert!(
            sink.diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.code != Some(codes::PRIVATE_IMPORT)),
            "a module's privacy boundary is not a physical source file: {:?}",
            sink.diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    /// A public signature naming a private type is rejected (E-P025).
    fn a_public_signature_cannot_expose_a_private_type() {
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(
            FileId(0),
            "module a;\nstruct Secret { value: integer }\npub fn leak(value: Secret) -> Secret { return value; }\n",
            &mut sink,
        );
        resolve(&mut [module], &mut sink);
        let leaks = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.code == Some(codes::PRIVATE_INTERFACE))
            .count();
        assert_eq!(leaks, 2, "both parameter and return type are unusable API");
    }

    #[test]
    /// A public view projecting a field of private type is rejected for the same
    /// reason.
    fn a_public_view_cannot_project_a_private_field_type() {
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(
            FileId(0),
            "module bus;\n\
             struct Hidden(integer);\n\
             pub struct Lines { secret: Hidden }\n\
             pub view Source for Lines { secret out }\n",
            &mut sink,
        );
        resolve(&mut [module], &mut sink);
        let leaks: Vec<&Diagnostic> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.code == Some(codes::PRIVATE_INTERFACE))
            .collect();
        assert_eq!(
            leaks.len(),
            1,
            "the private field itself may be projected, but its type must be public: {:?}",
            leaks
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
        );
        assert!(leaks[0].message.contains("public view field"));
    }

    #[test]
    /// A private *field* is fine when its type is public: it is the type that
    /// must be nameable, not the field.
    fn a_public_view_may_project_a_private_field_of_public_type() {
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(
            FileId(0),
            "module bus;\n\
             pub struct Payload(integer);\n\
             pub struct Lines { payload: Payload }\n\
             pub view Source for Lines { payload out }\n",
            &mut sink,
        );
        resolve(&mut [module], &mut sink);
        assert!(
            sink.diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.code != Some(codes::PRIVATE_INTERFACE)),
            "field privacy and projected type visibility are independent: {:?}",
            sink.diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    /// A public method on a private type is only reachable within the module, so
    /// it does not need to be rejected.
    fn a_public_method_on_a_private_type_has_only_module_visibility() {
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(
            FileId(0),
            "module a;\nstruct Secret(integer);\nstruct Owner(integer);\nimpl Owner { pub fn keep(value: Secret) -> Secret { return value; } }\n",
            &mut sink,
        );
        resolve(&mut [module], &mut sink);
        assert!(
            sink.diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.code != Some(codes::PRIVATE_INTERFACE)),
            "a member cannot be more visible than its private owner: {:?}",
            sink.diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    /// An import binds only the named module's declaration, not a same-named one
    /// elsewhere.
    fn an_import_only_binds_the_requested_modules_declaration() {
        let mut sink = DiagnosticSink::new();
        let a = crate::syntax::parse_module(
            FileId(0),
            "module a;\npub struct Actual { value: integer }\n",
            &mut sink,
        );
        let b = crate::syntax::parse_module(
            FileId(1),
            "module b;\npub struct Thing { value: integer }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(2),
            "module user;\nuse a::{Thing};\nfn take(value: Thing) -> Thing { return value; }\n",
            &mut sink,
        );
        resolve(&mut [a, b, user], &mut sink);
        assert!(sink.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(codes::UNRESOLVED_IMPORT)
                && diagnostic.message.contains("no `Thing` in `a`")
        }));
    }

    #[test]
    /// Loading a module does not put its names into unqualified scope; only an
    /// explicit `use` does.
    fn loaded_modules_do_not_leak_names_into_unqualified_scope() {
        let mut sink = DiagnosticSink::new();
        let library = crate::syntax::parse_module(
            FileId(0),
            "module library;\npub struct HiddenUnlessImported { value: integer }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(1),
            "module user;\nfn take(value: HiddenUnlessImported) -> integer { return 0; }\n",
            &mut sink,
        );
        resolve(&mut [library, user], &mut sink);
        assert!(sink.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(codes::UNKNOWN_NAME)
                && diagnostic.message.contains("HiddenUnlessImported")
        }));
    }

    #[test]
    /// A qualified path resolves against the exact module it names.
    fn qualified_paths_resolve_the_exact_module() {
        let mut sink = DiagnosticSink::new();
        let a = crate::syntax::parse_module(
            FileId(0),
            "module a;\npub struct Actual { value: integer }\n",
            &mut sink,
        );
        let b = crate::syntax::parse_module(
            FileId(1),
            "module b;\npub struct Thing { value: integer }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(2),
            "module user;\nfn wrong(value: a::Thing) -> integer { return 0; }\nfn right(value: b::Thing) -> integer { return 1; }\n",
            &mut sink,
        );
        resolve(&mut [a, b, user], &mut sink);
        let wrong = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| {
                diagnostic.code == Some(codes::UNKNOWN_NAME)
                    && diagnostic.message.contains("a::Thing")
            })
            .count();
        assert_eq!(wrong, 1, "only the wrong qualified path is rejected");
    }

    #[test]
    /// Constants with the same leaf name in different modules keep distinct
    /// identities.
    fn equal_constant_leaves_keep_their_module_identity() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [
            crate::syntax::parse_module(
                FileId(0),
                "module a; pub const VALUE: integer = 11;",
                &mut sink,
            ),
            crate::syntax::parse_module(
                FileId(1),
                "module b; pub const VALUE: integer = 22;",
                &mut sink,
            ),
            crate::syntax::parse_module(
                FileId(2),
                "module user; const SUM: integer = a::VALUE + b::VALUE;",
                &mut sink,
            ),
        ];
        let resolved = resolve(&mut modules, &mut sink);
        assert!(sink
            .diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.code != Some(codes::DUPLICATE_ITEM)));
        let Item::Const(sum) = &modules[2].items[0] else {
            panic!("expected SUM constant");
        };
        let Expr::Binary { lhs, rhs, .. } = &sum.value else {
            panic!("expected binary initializer");
        };
        let ids = [lhs.as_ref(), rhs.as_ref()].map(|expression| {
            let Expr::Path(path) = expression else {
                panic!("expected constant path");
            };
            resolved.resolved(path.span).expect("resolved constant")
        });
        assert_ne!(ids[0], ids[1]);
        assert_eq!(resolved.qualified_name(ids[0]).as_deref(), Some("a::VALUE"));
        assert_eq!(resolved.qualified_name(ids[1]).as_deref(), Some("b::VALUE"));
    }

    #[test]
    /// `pub use` re-exports its target, so importers of the re-exporting
    /// module see the name.
    fn public_imports_reexport_their_target() {
        let mut sink = DiagnosticSink::new();
        let base = crate::syntax::parse_module(
            FileId(0),
            "module base;\npub struct Thing { value: integer }\n",
            &mut sink,
        );
        let facade = crate::syntax::parse_module(
            FileId(1),
            "module facade;\npub use base::Thing;\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(2),
            "module user;\nuse facade::{Thing};\nfn take(value: Thing) -> Thing { return value; }\n",
            &mut sink,
        );
        resolve(&mut [user, facade, base], &mut sink);
        assert!(
            sink.diagnostics().iter().all(|diagnostic| {
                diagnostic.code != Some(codes::UNRESOLVED_IMPORT)
                    && diagnostic.code != Some(codes::PRIVATE_IMPORT)
            }),
            "public re-export should resolve regardless of module order: {:?}",
            sink.diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    /// An import may not silently shadow a local declaration; the collision is
    /// reported.
    fn an_import_cannot_silently_shadow_a_local_declaration() {
        let mut sink = DiagnosticSink::new();
        let library = crate::syntax::parse_module(
            FileId(0),
            "module library;\npub struct Thing { value: integer }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(1),
            "module user;\nstruct Thing { value: integer }\nuse library::{Thing};\n",
            &mut sink,
        );
        resolve(&mut [library, user], &mut sink);
        assert!(sink.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(codes::DUPLICATE_ITEM)
                && diagnostic.message.contains("imported name `Thing`")
        }));
    }

    #[test]
    /// Importing the same target twice from one module is redundant rather than
    /// ambiguous.
    fn repeated_same_module_imports_of_one_target_are_not_ambiguous() {
        let mut sink = DiagnosticSink::new();
        let library = crate::syntax::parse_module(
            FileId(0),
            "module library;\npub struct Thing { value: integer }\n",
            &mut sink,
        );
        let first = crate::syntax::parse_module(
            FileId(1),
            "module user;\nuse library::{Thing};\nfn first(value: Thing) -> Thing { return value; }\n",
            &mut sink,
        );
        let second = crate::syntax::parse_module(
            FileId(2),
            "module user;\nuse library::{Thing};\nfn second(value: Thing) -> Thing { return value; }\n",
            &mut sink,
        );
        resolve(&mut [library, first, second], &mut sink);
        assert!(sink.diagnostics().iter().all(|diagnostic| {
            diagnostic.code != Some(codes::DUPLICATE_ITEM)
                && diagnostic.code != Some(codes::UNRESOLVED_IMPORT)
        }));
    }

    #[test]
    /// A qualified path to a private item is rejected even without an import.
    fn qualified_private_access_is_rejected() {
        let mut sink = DiagnosticSink::new();
        let provider = crate::syntax::parse_module(
            FileId(0),
            "module a;\nenum Secret { A }\npub enum Public { B }\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(1),
            "module m;\nentity E { s: a::Secret in, p: a::Public in, }\n",
            &mut sink,
        );
        resolve(&mut [provider, user], &mut sink);
        assert_eq!(
            sink.diagnostics()
                .iter()
                .filter(|d| d.code == Some(codes::PRIVATE_IMPORT))
                .count(),
            1
        );
    }

    #[test]
    /// A `pub use` alias is exported like any other public name.
    fn pub_using_alias_is_exported() {
        let mut sink = DiagnosticSink::new();
        let provider =
            crate::syntax::parse_module(FileId(0), "module a;\npub type Word = Bit;\n", &mut sink);
        let user = crate::syntax::parse_module(
            FileId(1),
            "module m;\nuse a::Word;\nentity E { w: Word in, }\n",
            &mut sink,
        );
        resolve(&mut [provider, user], &mut sink);
        assert!(
            sink.diagnostics()
                .iter()
                .all(|d| d.code != Some(codes::PRIVATE_IMPORT)),
            "{:?}",
            sink.diagnostics()
        );
    }

    #[test]
    /// A generic parameter nothing references is linted (W-P004), while one used
    /// in the signature is not.
    fn unused_fn_type_parameter_lint() {
        // `dead`'s `<T>` is never referenced; `used`'s `<T>` is used in the
        // signature. Only the dead one warns.
        let sink = diagnostics(
            "module m;\n\
             fn used<T: Ord>(x: T) -> T { return x; }\n\
             fn dead<T>() -> integer { return 0; }\n",
        );
        let unused: Vec<&str> = sink
            .diagnostics()
            .iter()
            .filter(|d| d.code == Some(codes::UNUSED_PARAM))
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(unused.len(), 1, "one unused-param warning: {unused:?}");
        assert!(unused[0].contains("`T`"), "flags the dead T: {unused:?}");
    }

    /// A parameter used only as a *value* recorded no use, so the lint told
    /// the author to delete a parameter the design computes with. With a
    /// Rust-style binder the name is the implementation's own, so the lint
    /// also has to follow a *rename* back to the declaration by position.
    #[test]
    fn a_parameter_used_as_a_value_counts_as_used() {
        let unused = |src: &str| {
            diagnostics(src)
                .diagnostics()
                .iter()
                .filter(|d| d.code == Some(codes::UNUSED_PARAM))
                .count()
        };
        assert_eq!(
            unused(
                "module m;\n\
                 entity E<N: integer> { a: Bit in, y: Bit out }\n\
                 impl<N: integer> E<N> { y = if a == N { '1' } else { '0' }; }\n"
            ),
            0,
            "value use under the declaration's own name"
        );
        // The binder renames; the declaration's parameter is still used.
        assert_eq!(
            unused(
                "module m;\n\
                 entity E<N: integer> { a: Bit in, y: Bit out }\n\
                 impl<M: integer> E<M> { y = if a == M { '1' } else { '0' }; }\n"
            ),
            0,
            "value use under a renamed binder"
        );
        // A genuinely unused parameter is still reported.
        assert_eq!(
            unused(
                "module m;\n\
                 entity E<N: integer> { a: Bit in, y: Bit out }\n\
                 impl<N: integer> E<N> { y = a; }\n"
            ),
            1,
            "unused"
        );
    }

    /// Rust binds a generic implementation's parameters and applies them to
    /// the target; siox used to accept three spellings that are not
    /// equivalent, one of which left the parameters implicit entirely.
    #[test]
    fn a_generic_impl_must_bind_and_apply_its_parameters() {
        let errs = |src: &str| resolve_src(src).1;
        // `unsigned` is not in this helper's prelude, so the parameter is
        // exercised as a value rather than as a width.
        let entity = "module m;\nentity E<W: integer> { a: Bit in, y: Bit out }\n";
        let with = |head: &str, param: &str| {
            format!("{entity}impl {head} {{ y = if a == {param} {{ '1' }} else {{ '0' }}; }}\n")
        };
        // The canonical form, and the same implementation renamed.
        assert_eq!(errs(&with("<W: integer> E<W>", "W")), 0);
        assert_eq!(errs(&with("<M: integer> E<M>", "M")), 0);
        // Using a parameter without binding it, and leaving them implicit.
        assert!(errs(&with("E<W: integer>", "W")) >= 1);
        assert!(errs(&with("E", "W")) >= 1);
        // Arity has to agree with the declaration.
        assert!(errs(&with("<W: integer> E<W, W>", "W")) >= 1);
        // A non-generic entity is untouched.
        assert_eq!(
            errs("module m;\nentity F { y: Bit out }\nimpl F { y = '0'; }\n"),
            0
        );
    }

    #[test]
    /// Uses of a declaration's parameters inside its impls count toward the
    /// unused-parameter lint.
    fn declaration_params_merge_uses_from_impls() {
        let sink = diagnostics(
            "module m;\n\
             entity E<T, U> { value: T out }\n\
             impl E<T, U> { let cached: T; }\n\
             struct Pair<A, B> { first: A }\n\
             trait Convert<X, Y> { fn apply(value: X) -> X; }\n",
        );
        let unused: Vec<&str> = sink
            .diagnostics()
            .iter()
            .filter(|d| d.code == Some(codes::UNUSED_PARAM))
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            unused.len(),
            3,
            "U, Pair::B, and Convert::Y are unused: {unused:?}"
        );
        assert_eq!(unused.iter().filter(|m| m.contains("`U`")).count(), 1);
        assert_eq!(unused.iter().filter(|m| m.contains("`B`")).count(), 1);
        assert_eq!(unused.iter().filter(|m| m.contains("`Y`")).count(), 1);
    }

    #[test]
    /// Operator traits resolve, and an impl for an unknown operator symbol is
    /// reported.
    fn operator_traits_resolve_and_reject_unknown_operators() {
        // The operator trait and its impl resolve cleanly.
        let (_, errs) = resolve_src(
            "module m;\nstruct V { a: Bit }\nimpl Add<V, V> for V {\n  fn add(rhs: V) -> V {\n    return self;\n  }\n}\n",
        );
        assert_eq!(errs, 0);

        // Quoted operator traits were removed with the Rust-style pivot.
        let sink = diagnostics("module m;\npub trait \"+\" {\n  fn apply() -> Self;\n}\n");
        assert!(
            sink.diagnostics()
                .iter()
                .any(|d| d.message.contains("quoted operator traits")),
            "expected the removal error"
        );
    }

    /// A type defined in terms of itself made every later stage recurse until
    /// the stack overflowed — the compiler aborted with a core dump on
    /// perfectly ordinary bad input.
    #[test]
    fn declaration_cycles_are_reported_not_fatal() {
        let (_, errs) = resolve_src("module m;\ntype A = B;\ntype B = A;\n");
        assert!(errs >= 1, "alias cycle");

        let (_, errs) = resolve_src("module m;\nstruct A(B);\nstruct B(A);\n");
        assert!(errs >= 1, "derivation cycle");

        // A self-reference is the one-step case.
        let (_, errs) = resolve_src("module m;\ntype A = A;\n");
        assert!(errs >= 1, "self-alias");

        // An enum derives its variants from its base the way a struct derives
        // its fields, and this arm was missing: the enum spelling of the same
        // cycle reported nothing while the struct spelling was caught.
        let (_, errs) = resolve_src("module m;\nenum A(B);\nenum B(A);\n");
        assert!(errs >= 1, "enum derivation cycle");

        let (_, errs) = resolve_src("module m;\nenum E(E);\n");
        assert!(errs >= 1, "self-deriving enum");

        // A legitimate derivation chain stays legal — std derives `Logic`
        // from `ULogic` exactly this way.
        let (_, errs) = resolve_src("module m;\nenum P { A, B }\nenum Q(P);\nenum R(Q);\n");
        assert_eq!(errs, 0, "a derivation chain is not a cycle");

        // Legitimate chains are untouched.
        let (_, errs) = resolve_src("module m;\nstruct A { x: Bit }\nstruct B(A);\ntype C = B;\n");
        assert_eq!(errs, 0);
    }

    /// An alias target is a type reference and must resolve.
    #[test]
    fn unknown_alias_target_is_reported() {
        let (_, errs) = resolve_src("module m;\ntype Word = NoSuchType;\n");
        assert_eq!(errs, 1);
        let (_, errs) = resolve_src("module m;\ntype Word = Bit;\n");
        assert_eq!(errs, 0);
    }

    #[test]
    /// Free function bodies are resolved, so an unknown name inside one is
    /// reported.
    fn free_function_bodies_are_resolved() {
        let (_, errs) = resolve_src(
            "module m;\nfn bad(value: Bit) -> Bit { let local: Missing = value; return value; }\n",
        );
        assert_eq!(errs, 1, "an unknown block-local type");

        let (_, errs) = resolve_src(
            "module m;\nfn id<T>(value: T) -> T { let local: T = value; return local; }\n",
        );
        assert_eq!(
            errs, 0,
            "function generics, parameters, and locals share the body scope"
        );
    }

    /// A derivation base is a type reference like any other, but it was the
    /// one spot resolution skipped — `struct B(NoSuchType)` passed silently
    /// while the same name in a port was rejected.
    #[test]
    fn unknown_derivation_base_is_reported() {
        let (_, errs) = resolve_src("module m;\nstruct B(NoSuchType);\n");
        assert_eq!(errs, 1);
        let (_, errs) = resolve_src("module m;\nstruct A { x: Bit }\nstruct B(A);\n");
        assert_eq!(errs, 0);
    }

    /// A repeated member name inside one declaration never reached the
    /// top-level duplicate check: an enum got an ambiguous variant, and a
    /// struct got two identically-named leaf signals.
    #[test]
    fn duplicate_members_within_a_declaration_are_reported() {
        let (_, errs) = resolve_src("module m;\nenum S { A, B, A }\n");
        assert_eq!(errs, 1, "duplicate enum variant");

        let (_, errs) = resolve_src("module m;\nstruct P { x: Bit, x: Bit }\n");
        assert_eq!(errs, 1, "duplicate struct field");

        let (_, errs) = resolve_src("module m;\nentity E { a: Bit in, a: Bit in, y: Bit out, }\n");
        assert_eq!(errs, 1, "duplicate port");

        // Distinct members, and the same name in *different* declarations, are
        // both fine.
        let (_, errs) = resolve_src(
            "module m;\nenum S { A, B }\nenum T { A, B }\nstruct P { x: Bit, y: Bit }\n\
             entity E { a: Bit in, y: Bit out }\n",
        );
        assert_eq!(errs, 0);
    }

    #[test]
    /// An unknown type name suggests the closest declared spelling.
    fn unknown_type_suggests_a_close_name() {
        let sink = diagnostics("module m;\nstruct Packet { a: Bit }\nentity E { y: Packe out, }\n");
        let d = sink
            .diagnostics()
            .iter()
            .find(|d| d.code == Some(codes::UNKNOWN_NAME))
            .unwrap();
        assert_eq!(d.help.as_deref(), Some("did you mean `Packet`?"));
    }

    #[test]
    /// Edit distance underpins the did-you-mean suggestions.
    fn levenshtein_basics() {
        assert_eq!(levenshtein("Packe", "Packet"), 1);
        assert_eq!(levenshtein("signed", "singed"), 2);
        assert_eq!(levenshtein("abc", "abc"), 0);
    }

    #[test]
    /// A duplicate declaration points at the first one as a related location.
    fn duplicate_item_points_to_the_first() {
        let sink = diagnostics("module m;\nstruct P { a: Bit }\nstruct P { b: Bit }\n");
        let d = sink
            .diagnostics()
            .iter()
            .find(|d| d.code == Some(codes::DUPLICATE_ITEM))
            .unwrap();
        assert!(d.help.is_some());
        assert_eq!(d.labels.len(), 1); // "first declared here"
    }

    #[test]
    /// A representative counter resolves with no errors.
    fn counter_resolves_clean() {
        let (_, errors) = resolve_src(
            "module m;\n\
             #[vector] struct unsigned([Logic]);\n\
             entity Counter<W: integer> {\n\
               clk: Bit in,\n\
               rst: Logic in,\n\
               count: unsigned<W> out,\n\
             }\n\
             impl<W: integer> Counter<W> {\n\
               let value: unsigned<W> = 0;\n\
               if clk.rising() {\n\
                 value = value + 1;\n\
               }\n\
               count = value;\n\
             }\n",
        );
        assert_eq!(errors, 0);
    }

    #[test]
    /// An unknown type in a port is reported.
    fn unknown_type_is_reported() {
        let (_, errors) = resolve_src("module m;\nentity E { y: Bogus out, }\n");
        assert_eq!(errors, 1);
    }

    #[test]
    /// The obsolete `Vector` marker is not a compiler trait: array families are
    /// recognized structurally instead.
    fn obsolete_vector_marker_is_not_a_compiler_trait() {
        let (_, errors) =
            resolve_src("module m;\n#[vector] struct Word([Bit]);\nimpl Vector for Word {}\n");
        assert_eq!(errors, 1, "array representation follows the base type");
    }

    #[test]
    /// Two declarations of one name in a scope are reported.
    fn duplicate_item_is_reported() {
        let (_, errors) = resolve_src("module m;\nstruct P { a: Bit }\nstruct P { b: Bit }\n");
        assert_eq!(errors, 1);
    }

    #[test]
    /// A valid enum variant path resolves; an unknown variant errors.
    fn enum_variant_paths() {
        // Good variant resolves; bad variant errors.
        let (_, errors) = resolve_src(
            "module m;\nenum State { Idle, Run }\nentity M {}\nimpl M {\n  next = State::Idle;\n}\n",
        );
        assert_eq!(errors, 0);

        let (_, errors) = resolve_src(
            "module m;\nenum State { Idle, Run }\nentity M {}\nimpl M {\n  next = State::Bogus;\n}\n",
        );
        assert_eq!(errors, 1);
    }

    #[test]
    fn inherited_enum_variants_follow_concrete_aliases_by_declaration() {
        let mut sources = [
            "module left;
             pub enum Level { Low = 3, High = 9 }
             pub enum Derived(aliases::LevelAlias);
             pub type DerivedAlias = Derived;
             pub enum Nested(DerivedAlias);",
            "module right; pub enum Level { Low = 41, High = 91 }",
            "module aliases; pub type LevelAlias = left::Level;",
            "module client;
             fn inherited() -> left::Nested { return left::Nested::High; }
             fn unrelated() -> right::Level { return right::Level::High; }",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::default();
            let mut modules = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let enumeration = |module: &str, name: &str| {
                modules
                    .iter()
                    .filter(|item| path_text(&item.path) == module)
                    .flat_map(|module| &module.items)
                    .find_map(|item| match item {
                        Item::Enum(declaration) if declaration.name.text == name => {
                            resolved.declared(declaration.name.span)
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            let base = resolved
                .enum_variant(enumeration("left", "Level"), "High")
                .unwrap();
            for name in ["Derived", "Nested"] {
                assert_eq!(
                    resolved.enum_variant(enumeration("left", name), "High"),
                    Some(base)
                );
            }
            assert_ne!(
                resolved.enum_variant(enumeration("right", "Level"), "High"),
                Some(base)
            );
            sources.reverse();
        }
    }

    #[test]
    /// An impl on an undeclared target is reported.
    fn impl_on_undeclared_target_is_reported() {
        let (_, errors) = resolve_src("module m;\nimpl Nope {\n  x = 1;\n}\n");
        assert_eq!(errors, 1);
    }

    #[test]
    /// An undeclared attribute is reported, while a declared one resolves.
    fn undeclared_attribute_is_reported_but_declared_is_ok() {
        let (_, errors) =
            resolve_src("module m;\nentity E { y: Bit out, }\nattr bogus for E = true;\n");
        assert_eq!(errors, 1);

        let (_, errors) = resolve_src(
            "module m;\nattr fast: Bool for entity;\nentity E { y: Bit out, }\nattr fast for E = true;\n",
        );
        assert_eq!(errors, 0);
    }

    #[test]
    /// A qualified attribute resolves against the exact module named.
    fn a_qualified_attribute_uses_the_exact_module() {
        let mut sink = DiagnosticSink::new();
        let attrs = crate::syntax::parse_module(
            FileId(0),
            "module attrs;\npub attr known: integer for entity;\n",
            &mut sink,
        );
        let user = crate::syntax::parse_module(
            FileId(1),
            "module user;\nentity E {}\nattr attrs::missing for E = 1;\n",
            &mut sink,
        );
        let mut modules = [attrs, user];
        let resolved = resolve(&mut modules, &mut sink);
        attributes::attach(&mut modules, &resolved, &mut sink);
        assert!(sink.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(codes::UNKNOWN_NAME)
                && diagnostic.message.contains("attrs::missing")
        }));
    }

    #[test]
    /// Two `attr` declarations of one name are reported.
    fn duplicate_attribute_declarations_are_reported() {
        let mut sink = DiagnosticSink::new();
        let module = crate::syntax::parse_module(
            FileId(0),
            "module attrs;\nattr marker: integer for entity;\nattr marker: integer for struct;\n",
            &mut sink,
        );
        resolve(&mut [module], &mut sink);
        assert!(sink.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(codes::DUPLICATE_ITEM)
                && diagnostic.message.contains("duplicate attribute `marker`")
        }));
    }

    #[test]
    /// Use sites are recorded, so later stages can map a span back to the
    /// definition it referenced.
    fn use_sites_are_recorded() {
        let (r, _) = resolve_src(
            "module m;\nenum State { Idle }\nentity M {}\nimpl M {\n  s = State::Idle;\n}\n",
        );
        // There is exactly one enum and one variant; the variant use-site maps
        // to a DefId whose kind is EnumVariant.
        let variant_uses = r
            .uses
            .values()
            .filter(|id| r.kind_of(**id) == Some(DefKind::EnumVariant))
            .count();
        assert_eq!(variant_uses, 1);
    }

    #[test]
    /// A library binding gives a declaration its compiler role; the role
    /// replaces the builtin fallback, and one role bound twice is an error.
    fn lang_items_name_compiler_roles() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [
            "module core::a; pub trait Hook {} attr lang for Hook = \"add\";",
            "module core::b; pub trait Other {} attr lang for Other = \"add\";",
        ]
        .iter()
        .enumerate()
        .map(|(index, source)| crate::syntax::parse_module(FileId(index as u32), source, &mut sink))
        .collect::<Vec<_>>();
        let resolved = resolve(&mut modules, &mut sink);
        let hook = resolved.lang("add").and_then(|id| resolved.def(id));
        assert_eq!(hook.map(|d| d.name.as_str()), Some("Hook"));
        assert!(
            sink.diagnostics()
                .iter()
                .any(|d| d.code == Some(codes::LANG_ITEM) && d.message.contains("bound twice")),
            "{:#?}",
            sink.diagnostics()
        );
    }

    #[test]
    /// The retired single `Operator` trait points at what replaced it.
    fn the_old_operator_trait_names_its_replacements() {
        let mut sink = DiagnosticSink::new();
        let mut module = crate::syntax::parse_module(
            FileId(0),
            "module m; struct V { a: Bit } impl Operator<\"+\", V, V> for V {}",
            &mut sink,
        );
        resolve(std::slice::from_mut(&mut module), &mut sink);
        assert!(
            sink.diagnostics().iter().any(|d| d
                .help
                .as_deref()
                .is_some_and(|help| help.starts_with("`Operator` was split"))),
            "{:#?}",
            sink.diagnostics()
        );
    }
}
