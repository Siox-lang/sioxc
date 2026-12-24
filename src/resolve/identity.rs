//! Persistent declaration keys, separate from compilation-local table indices.

use std::collections::{HashMap, HashSet};

use super::{type_head_path, DefId, DefKind, Resolved};
use crate::diag::Span;
use crate::syntax::ast::{Expr, GenericArg, ImplItem, Item, Module, Type};

/// Compilation-unit identity supplied by a build tool, not a package manifest.
/// `metadata` distinguishes independently built versions with the same name.
/// Artifact compatibility/content hashes are separate from this semantic key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CrateIdentity {
    /// Semantic compilation-unit name, independent of an extern alias.
    pub name: String,
    /// Build-tool disambiguator for versions/targets sharing that name.
    pub metadata: String,
}

/// A portable reference into an item or a function/process binding table.
/// Borrowed owners avoid copying a full item path at every reference site.
/// Local indices are deterministic for a body, not stable across body edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PersistentReference<'a> {
    /// An item, builtin or generic parameter with its own declaration key.
    Item(&'a PersistentDefId),
    /// A value parameter, receiver or local binding owned by one body.
    Local {
        /// Persistent identity of the defining function, method or process.
        owner: &'a PersistentDefId,
        /// Parameters follow signature order; locals follow resolver order.
        index: usize,
    },
}

impl CrateIdentity {
    /// Construct an exact identity; the compiler API validates its name on input.
    pub fn new(name: impl Into<String>, metadata: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            metadata: metadata.into(),
        }
    }
}

/// Names that coexist in the language occupy different identity namespaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefinitionNamespace {
    /// Types, traits, entities and views.
    Type,
    /// Functions, constants and enumeration variants.
    Value,
    /// Declared metadata attributes, independent of type/value names.
    Attribute,
    /// Compiler-provided fallback hooks and primitive declarations.
    Builtin,
}

/// Semantic declaration path; contains no file, span or session table index.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DefinitionPath {
    /// Anonymous impl scope. Adding named items does not change its ordinal.
    Implementation {
        /// Declaring module, independent of source filename.
        module: String,
        /// Position among impl blocks in this module; reordering impls may change it.
        disambiguator: usize,
    },
    /// An unnamed process, indexed among anonymous processes in its impl only.
    AnonymousProcess {
        /// Owning impl's exact declaration path.
        implementation: Box<DefinitionPath>,
        /// Reordering/adding anonymous processes may change this index.
        index: usize,
    },
    /// A module item or an enum-owned variant.
    Named {
        /// Declared module path, not the source's location.
        module: String,
        /// The name's semantic namespace.
        namespace: DefinitionNamespace,
        /// Declaration spelling, unaffected by import aliases.
        name: String,
        /// Owner path for an associated variant.
        parent: Option<Box<DefinitionPath>>,
        /// Views overload on the nominal backing declaration, not its spelling.
        backing: Option<Box<PersistentDefId>>,
    },
    /// An item's template parameter, identified by position rather than spelling.
    GenericParameter {
        /// Owning item path.
        owner: Box<DefinitionPath>,
        /// Zero-based position in the owner's template signature.
        index: usize,
    },
}

/// Exact structured identity. A wire format may compact it, but must retain
/// these distinctions instead of persisting allocation-order `DefId`s.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PersistentDefId {
    /// Semantic owner crate; not a compilation-local crate slot.
    pub crate_identity: CrateIdentity,
    /// Exact declaration path within that crate.
    pub path: DefinitionPath,
}

pub(super) fn index(
    resolved: &Resolved,
    modules: &[Module],
    crate_identity: &CrateIdentity,
    module_crates: &HashMap<String, CrateIdentity>,
    source_module_names: &HashMap<String, String>,
    parameters: &HashMap<DefId, Vec<DefId>>,
) -> (Vec<Option<PersistentDefId>>, HashMap<Span, PersistentDefId>) {
    let backings: HashMap<_, _> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| {
            let Item::View(view) = item else {
                return None;
            };
            Some((
                resolved.declared(view.name.span)?,
                resolved.resolved(type_head_path(&view.target)?.span)?,
            ))
        })
        .collect();
    let mut parameter_owners: HashMap<_, _> = parameters
        .iter()
        .flat_map(|(owner, parameters)| {
            parameters
                .iter()
                .enumerate()
                .map(move |(index, parameter)| (*parameter, (Owner::Item(*owner), index)))
        })
        .collect();
    let mut associated = HashMap::new();
    let mut scopes = HashMap::new();
    let mut impl_counts = HashMap::<String, usize>::new();
    for module in modules {
        let name = module
            .path
            .segments
            .iter()
            .map(|part| part.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        for item in &module.items {
            match item {
                Item::Trait(trait_) => {
                    if let Some(owner) = resolved.declared(trait_.name.span) {
                        for method in &trait_.items {
                            if let Some(id) = resolved.declared(method.name.span) {
                                associated.insert(id, Owner::Item(owner));
                            }
                        }
                    }
                }
                Item::Impl(implementation) => {
                    let ordinal = impl_counts.entry(name.clone()).or_default();
                    let source_name = source_module_names.get(&name).unwrap_or(&name);
                    let identity = PersistentDefId {
                        crate_identity: crate_for_module(&name, crate_identity, module_crates),
                        path: DefinitionPath::Implementation {
                            module: source_name.clone(),
                            disambiguator: *ordinal,
                        },
                    };
                    *ordinal += 1;
                    scopes.insert(implementation.span, identity.clone());
                    let owner = Owner::Implementation(identity.clone());
                    let mut anonymous_process = 0;
                    for member in &implementation.items {
                        if let ImplItem::Process(process) = member {
                            let path = match &process.label {
                                Some(label) => DefinitionPath::Named {
                                    module: source_name.clone(),
                                    namespace: DefinitionNamespace::Value,
                                    name: label.text.clone(),
                                    parent: Some(Box::new(identity.path.clone())),
                                    backing: None,
                                },
                                None => {
                                    let index = anonymous_process;
                                    anonymous_process += 1;
                                    DefinitionPath::AnonymousProcess {
                                        implementation: Box::new(identity.path.clone()),
                                        index,
                                    }
                                }
                            };
                            scopes.insert(
                                process.span,
                                PersistentDefId {
                                    crate_identity: identity.crate_identity.clone(),
                                    path,
                                },
                            );
                        }
                        let span = match member {
                            ImplItem::Fn(method) => Some(method.name.span),
                            ImplItem::Const(constant) => Some(constant.name.span),
                            ImplItem::Let(local) => Some(local.name.span),
                            ImplItem::ModeField { name, .. } => Some(name.span),
                            _ => None,
                        };
                        if let Some(id) = span.and_then(|span| resolved.declared(span)) {
                            associated.insert(id, owner.clone());
                        }
                    }
                    let mut index = 0;
                    for parameter in &implementation.params.params {
                        if let Some(id) = resolved.declared(parameter.name.span) {
                            parameter_owners.insert(id, (owner.clone(), index));
                            index += 1;
                        }
                    }
                    // Legacy implicit binders remain supported for trait/view impls.
                    for argument in target_arguments(&implementation.target) {
                        if let GenericArg::Positional(Expr::Path(path)) = argument {
                            if path.segments.len() == 1 {
                                if let Some(id) = resolved
                                    .declared(path.segments[0].span)
                                    .filter(|id| resolved.kind_of(*id) == Some(DefKind::Param))
                                {
                                    if let std::collections::hash_map::Entry::Vacant(entry) =
                                        parameter_owners.entry(id)
                                    {
                                        entry.insert((owner.clone(), index));
                                        index += 1;
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut builder = Builder {
        resolved,
        crate_identity,
        module_crates,
        source_module_names,
        backings,
        parameter_owners,
        associated,
        identities: vec![None; resolved.defs().len()],
        visiting: HashSet::new(),
    };
    for index in 0..resolved.defs().len() {
        builder.build(DefId(index as u32));
    }
    (builder.identities, scopes)
}

fn crate_for_module(
    module: &str,
    identity: &CrateIdentity,
    module_crates: &HashMap<String, CrateIdentity>,
) -> CrateIdentity {
    if let Some(owner) = module_crates.get(module) {
        return owner.clone();
    }
    match module.split("::").next() {
        Some(root @ ("core" | "std")) if root != identity.name => CrateIdentity::new(root, ""),
        _ => identity.clone(),
    }
}

fn target_arguments(target: &Type) -> &[GenericArg] {
    match target {
        Type::Generic { args, .. } => args,
        Type::View { target, .. } => target_arguments(target),
        _ => &[],
    }
}

#[derive(Clone)]
enum Owner {
    Item(DefId),
    Implementation(PersistentDefId),
}

struct Builder<'a> {
    resolved: &'a Resolved,
    crate_identity: &'a CrateIdentity,
    module_crates: &'a HashMap<String, CrateIdentity>,
    source_module_names: &'a HashMap<String, String>,
    backings: HashMap<DefId, DefId>,
    parameter_owners: HashMap<DefId, (Owner, usize)>,
    associated: HashMap<DefId, Owner>,
    identities: Vec<Option<PersistentDefId>>,
    visiting: HashSet<DefId>,
}

impl Builder<'_> {
    fn owner(&mut self, owner: Owner) -> Option<PersistentDefId> {
        match owner {
            Owner::Item(id) => self.build(id),
            Owner::Implementation(identity) => Some(identity),
        }
    }
    fn build(&mut self, id: DefId) -> Option<PersistentDefId> {
        let definition = self.resolved.def(id)?;
        if let Some(identity) = &self.identities[id.0 as usize] {
            return Some(identity.clone());
        }
        if !self.visiting.insert(id) {
            return None;
        }
        let result = (|| {
            if definition.kind == DefKind::Param {
                let (owner, index) = self.parameter_owners.get(&id)?.clone();
                let owner = self.owner(owner)?;
                return Some(PersistentDefId {
                    crate_identity: owner.crate_identity,
                    path: DefinitionPath::GenericParameter {
                        owner: Box::new(owner.path),
                        index,
                    },
                });
            }
            let namespace = match definition.kind {
                DefKind::Builtin => DefinitionNamespace::Builtin,
                DefKind::Struct
                | DefKind::View
                | DefKind::Enum
                | DefKind::Entity
                | DefKind::Trait
                | DefKind::TypeAlias => DefinitionNamespace::Type,
                DefKind::EnumVariant | DefKind::Const | DefKind::Fn => DefinitionNamespace::Value,
                DefKind::Attr => DefinitionNamespace::Attribute,
                // Body locals need owner-local indices in typed bodies, not global item keys.
                DefKind::Local if self.associated.contains_key(&id) => DefinitionNamespace::Value,
                DefKind::Local | DefKind::Param => return None,
            };
            let module = definition.module.clone().unwrap_or_default();
            let crate_identity = if definition.kind == DefKind::Builtin {
                CrateIdentity::new("<compiler>", "")
            } else {
                crate_for_module(&module, self.crate_identity, self.module_crates)
            };
            let module = self
                .source_module_names
                .get(&module)
                .cloned()
                .unwrap_or(module);
            let parent = match self.associated.get(&id).cloned() {
                Some(owner) => Some(Box::new(self.owner(owner)?.path)),
                None => match definition.parent {
                    Some(parent) => Some(Box::new(self.build(parent)?.path)),
                    None => None,
                },
            };
            let backing = if definition.kind == DefKind::View {
                Some(Box::new(self.build(*self.backings.get(&id)?)?))
            } else {
                None
            };
            Some(PersistentDefId {
                crate_identity,
                path: DefinitionPath::Named {
                    module,
                    namespace,
                    name: definition.name.clone(),
                    parent,
                    backing,
                },
            })
        })();
        self.visiting.remove(&id);
        self.identities[id.0 as usize] = result.clone();
        result
    }
}
