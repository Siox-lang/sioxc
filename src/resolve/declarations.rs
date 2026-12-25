//! Borrowed source declarations, selected only by resolver identity.
//!
//! Rebuild this index at immutable phase boundaries after AST rewrites; keeping
//! references in a long-lived typed product would prevent those rewrites.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use super::{DefId, DefKind, Resolved};
use crate::diag::FastMap;
use crate::syntax::ast::{
    ConstDecl, EntityDecl, EnumDecl, EnumVariant, Field, FnDecl, GenericArg, ImplDecl, ImplItem,
    Item, Module, Params, Path, Port, StructDecl, TraitDecl, Type, Using, UsingKind, ViewDecl,
};

pub(crate) mod expand;
mod substitute;

pub(super) use substitute::parameter_kind;
pub(crate) use substitute::ArgumentError;

enum Declaration<'a> {
    Struct(&'a StructDecl),
    Entity(&'a EntityDecl),
    Port(&'a Port),
    Value(&'a Type),
    Enum(&'a EnumDecl),
    Trait(&'a TraitDecl),
    View(&'a ViewDecl),
    Function(&'a FnDecl),
    ModuleFunction(&'a FnDecl),
    ImplMethod(&'a FnDecl, &'a ImplDecl),
    Constant(&'a ConstDecl),
    Alias(&'a Params, &'a Type),
}

pub(crate) struct DeclarationIndex<'a> {
    resolved: &'a Resolved,
    declarations: FastMap<DefId, Declaration<'a>>,
    implementations: FastMap<DefId, Vec<&'a ImplDecl>>,
    /// `implementations_for`, built once: every call used to normalize every
    /// impl's target, and constant evaluation calls it per operator use
    /// (building a 9-value truth table spent most of a compile there).
    /// Reset by `insert_item`. Positions, not references, so the index
    /// stays covariant in `'a` (a cell of `&'a` would make it invariant).
    by_owner: std::sync::OnceLock<ImplsByOwner>,
}

/// Impls keyed by the owner each selects (its entity, or its struct or
/// scalar type) as positions `(key, index)` in `implementations`, in the
/// order it yields them.
#[derive(Default)]
struct ImplsByOwner {
    entity: FastMap<DefId, Vec<(DefId, usize)>>,
    other: FastMap<DefId, Vec<(DefId, usize)>>,
}

/// One checked application; reuse its parameter identities for bounds and methods.
pub(crate) struct AppliedArguments<'a> {
    bindings: HashMap<DefId, substitute::Argument<'a>>,
}

impl<'a> AppliedArguments<'a> {
    pub(crate) fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    pub(crate) fn type_argument(&self, parameter: DefId) -> Option<&Type> {
        match self.bindings.get(&parameter)? {
            substitute::Argument::Type(ty) => Some(ty),
            substitute::Argument::Value(_) => None,
        }
    }

    /// The same, holding its own copy of each value.
    pub(crate) fn into_owned(self) -> AppliedArguments<'static> {
        let own = |argument| match argument {
            substitute::Argument::Type(ty) => substitute::Argument::Type(ty),
            substitute::Argument::Value(value) => {
                substitute::Argument::Value(Cow::Owned(value.into_owned()))
            }
        };
        AppliedArguments {
            bindings: (self.bindings.into_iter())
                .map(|(parameter, argument)| (parameter, own(argument)))
                .collect(),
        }
    }

    pub(crate) fn value(&self, parameter: DefId) -> Option<&crate::syntax::ast::Expr> {
        match self.bindings.get(&parameter)? {
            substitute::Argument::Value(value) => Some(value),
            substitute::Argument::Type(_) => None,
        }
    }
}

#[derive(Default)]
struct Expansion {
    active: HashSet<DefId>,
    cycle: Option<DefId>,
}

impl Expansion {
    fn enter(&mut self, id: DefId) -> bool {
        if self.active.insert(id) {
            true
        } else {
            self.cycle.get_or_insert(id);
            false
        }
    }
}

impl<'a> DeclarationIndex<'a> {
    pub(crate) fn resolved(&self) -> &'a Resolved {
        self.resolved
    }

    /// Static representation, never the runtime contents of a value declaration.
    pub(crate) fn value_type(&self, owner: DefId) -> Option<&'a Type> {
        match self.declarations.get(&owner)? {
            Declaration::Port(port) => Some(&port.ty),
            Declaration::Value(ty) => Some(*ty),
            Declaration::Constant(constant) => Some(&constant.ty),
            _ => None,
        }
    }

    /// Privacy and source spans belong to the original field, including inherited fields.
    pub(crate) fn field_declaration(&self, owner: DefId, name: &str) -> Option<(DefId, &'a Field)> {
        self.field_contract(owner, None, name, &mut HashSet::new(), false)
            .map(|(owner, field, _)| (owner, field))
    }

    /// Instantiate only the selected field, keeping lexical parameter identities.
    pub(crate) fn field_type(&self, ty: &Type, name: &str) -> Option<Cow<'a, Type>> {
        self.field_contract_for_type(ty, name, &mut HashSet::new(), true)
            .map(|(_, _, ty)| ty)
    }

    fn field_contract_for_type(
        &self,
        ty: &Type,
        name: &str,
        seen: &mut HashSet<DefId>,
        applied: bool,
    ) -> Option<(DefId, &'a Field, Cow<'a, Type>)> {
        let normalized = self.normalize_type(ty)?;
        let (path, arguments) = match normalized.as_ref() {
            Type::Path(path) => (path, None),
            Type::Generic { base, args, .. } => {
                let Type::Path(path) = base.as_ref() else {
                    return None;
                };
                (path, Some(args.as_slice()))
            }
            Type::View { target, .. } => {
                return self.field_contract_for_type(target, name, seen, applied);
            }
            _ => return None,
        };
        self.field_contract(self.type_path_id(path)?, arguments, name, seen, applied)
    }

    fn field_contract(
        &self,
        owner: DefId,
        arguments: Option<&[GenericArg]>,
        name: &str,
        seen: &mut HashSet<DefId>,
        applied: bool,
    ) -> Option<(DefId, &'a Field, Cow<'a, Type>)> {
        if !seen.insert(owner) {
            return None;
        }
        let structure = self.structure(owner)?;
        // Visibility needs original declarations, not cloned/substituted field types.
        let arguments = arguments
            .filter(|_| applied)
            .map(|arguments| self.arguments(&structure.params, arguments))
            .transpose()
            .ok()?;
        let instantiate = |ty: &'a Type| match &arguments {
            Some(arguments) => self.instantiate_type(arguments, ty),
            None => Some(Cow::Borrowed(ty)),
        };
        if let Some(field) = structure
            .fields
            .iter()
            .find(|field| field.name.text == name)
        {
            return Some((owner, field, instantiate(&field.ty)?));
        }
        let base = instantiate(structure.base.as_ref()?)?;
        self.field_contract_for_type(&base, name, seen, applied)
    }

    pub(crate) fn new(resolved: &'a Resolved) -> Self {
        Self {
            resolved,
            declarations: FastMap::default(),
            implementations: FastMap::default(),
            by_owner: std::sync::OnceLock::new(),
        }
    }

    pub(crate) fn collect(resolved: &'a Resolved, modules: &'a [Module]) -> Self {
        let mut index = Self::new(resolved);
        for item in modules.iter().flat_map(|module| &module.items) {
            index.insert_item(item);
        }
        index
    }

    pub(crate) fn insert_item(&mut self, item: &'a Item) {
        self.by_owner = std::sync::OnceLock::new();
        match item {
            Item::Struct(declaration) => {
                if let Some(id) = self.resolved.declared(declaration.name.span) {
                    self.declarations
                        .insert(id, Declaration::Struct(declaration));
                }
            }
            Item::Entity(declaration) => {
                if let Some(id) = self.resolved.declared(declaration.name.span) {
                    self.declarations
                        .insert(id, Declaration::Entity(declaration));
                    for port in &declaration.ports {
                        if let Some(port_id) = self.resolved.port(id, &port.name.text) {
                            self.declarations.insert(port_id, Declaration::Port(port));
                        }
                    }
                }
            }
            Item::Enum(declaration) => {
                if let Some(id) = self.resolved.declared(declaration.name.span) {
                    self.declarations.insert(id, Declaration::Enum(declaration));
                }
            }
            Item::Impl(implementation) => {
                for item in &implementation.items {
                    if let ImplItem::Fn(function) = item {
                        if let Some(id) = self.resolved.declared(function.name.span) {
                            self.declarations
                                .insert(id, Declaration::ImplMethod(function, implementation));
                        }
                    }
                    if let ImplItem::Const(constant) = item {
                        self.insert_constant(constant);
                    }
                    if let ImplItem::Let(declaration) = item {
                        if let Some((id, ty)) = self
                            .resolved
                            .declared(declaration.name.span)
                            .zip(declaration.ty.as_ref())
                        {
                            self.declarations.insert(id, Declaration::Value(ty));
                        }
                    }
                }
                let mut target = &implementation.target;
                loop {
                    match target {
                        Type::Path(path) => {
                            if let Some(id) = self.resolved.resolved(path.span) {
                                self.implementations
                                    .entry(id)
                                    .or_default()
                                    .push(implementation);
                            }
                            break;
                        }
                        Type::Generic { base, .. } | Type::Indexed { base, .. } => target = base,
                        Type::View { target: base, .. } => target = base,
                        Type::Tuple { .. } => break,
                    }
                }
            }
            Item::Const(declaration) => self.insert_constant(declaration),
            Item::Trait(declaration) => {
                if let Some(id) = self.resolved.declared(declaration.name.span) {
                    self.declarations
                        .insert(id, Declaration::Trait(declaration));
                }
            }
            Item::View(declaration) => {
                if let Some(id) = self.resolved.declared(declaration.name.span) {
                    self.declarations.insert(id, Declaration::View(declaration));
                }
            }
            Item::Fn(declaration) => {
                if let Some(id) = self
                    .resolved
                    .declared(declaration.name.span)
                    .filter(|id| self.resolved.kind_of(*id) == Some(DefKind::Fn))
                {
                    self.declarations
                        .insert(id, Declaration::ModuleFunction(declaration));
                }
            }
            Item::ExternBlock { fns, .. } => {
                for declaration in fns {
                    self.insert_function(declaration);
                }
            }
            Item::Using(Using {
                kind: UsingKind::Alias { name, params, ty },
                ..
            }) => {
                if let Some(id) = self.resolved.declared(name.span) {
                    self.declarations.insert(id, Declaration::Alias(params, ty));
                }
            }
            _ => {}
        }
    }

    /// A bare function carries no source-container fact; retain one already indexed.
    pub(crate) fn insert_function(&mut self, declaration: &'a FnDecl) {
        if let Some(id) = self
            .resolved
            .declared(declaration.name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(DefKind::Fn))
        {
            let declaration = if matches!(
                self.declarations.get(&id),
                Some(Declaration::ModuleFunction(_))
            ) {
                Declaration::ModuleFunction(declaration)
            } else {
                Declaration::Function(declaration)
            };
            self.declarations.insert(id, declaration);
        }
    }

    pub(crate) fn insert_constant(&mut self, declaration: &'a ConstDecl) {
        if let Some(id) = self
            .resolved
            .declared(declaration.name.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(DefKind::Const))
        {
            self.declarations
                .insert(id, Declaration::Constant(declaration));
        }
    }

    pub(crate) fn entity(&self, id: DefId) -> Option<&'a EntityDecl> {
        match self.declarations.get(&id)? {
            Declaration::Entity(declaration) => Some(declaration),
            _ => None,
        }
    }

    pub(crate) fn enumeration(&self, id: DefId) -> Option<&'a EnumDecl> {
        match self.declarations.get(&id)? {
            Declaration::Enum(declaration) => Some(declaration),
            _ => None,
        }
    }

    pub(crate) fn structure(&self, id: DefId) -> Option<&'a StructDecl> {
        match self.declarations.get(&id)? {
            Declaration::Struct(declaration) => Some(declaration),
            _ => None,
        }
    }

    /// Whether `id` is a vector family: a struct declared `#[vector]` over an
    /// array, or a newtype over another family (`struct Byte(unsigned<8>)`).
    /// Without the directive a struct over an array is an ordinary struct.
    pub(crate) fn vector_family(&self, id: DefId) -> bool {
        let mut current = id;
        let mut seen = HashSet::new();
        while seen.insert(current) {
            let Some(declaration) = self.structure(current) else {
                return false;
            };
            let Some(base) = declaration
                .base
                .as_ref()
                .filter(|_| declaration.fields.is_empty())
            else {
                return false;
            };
            if declaration.vector {
                return self.array_representation(base).is_some();
            }
            let Some(base) = self.normalize_type(base) else {
                return false;
            };
            let mut head = base.as_ref();
            while let Type::Indexed {
                base, vector: true, ..
            }
            | Type::Generic { base, .. } = head
            {
                head = base;
            }
            let Some(next) = (match head {
                Type::Path(path) => self.type_path_id(path),
                _ => None,
            }) else {
                return false;
            };
            current = next;
        }
        false
    }

    /// Every free and foreign function.
    pub(crate) fn functions(&self) -> impl Iterator<Item = &'a FnDecl> + '_ {
        self.declarations
            .values()
            .filter_map(|declaration| match declaration {
                Declaration::Function(function) | Declaration::ModuleFunction(function) => {
                    Some(*function)
                }
                _ => None,
            })
    }

    pub(crate) fn structures(&self) -> impl Iterator<Item = (DefId, &'a StructDecl)> + '_ {
        self.declarations
            .iter()
            .filter_map(|(&id, declaration)| match declaration {
                Declaration::Struct(declaration) => Some((id, *declaration)),
                _ => None,
            })
    }

    pub(crate) fn view(&self, id: DefId) -> Option<&'a ViewDecl> {
        match self.declarations.get(&id)? {
            Declaration::View(declaration) => Some(declaration),
            _ => None,
        }
    }

    pub(crate) fn views(&self) -> impl Iterator<Item = (DefId, &'a ViewDecl)> + '_ {
        self.declarations
            .iter()
            .filter_map(|(&id, declaration)| match declaration {
                Declaration::View(declaration) => Some((id, *declaration)),
                _ => None,
            })
    }

    /// A normalized nominal shape borrows its declaration by original owner.
    pub(crate) fn structure_for_type(&self, target: &Type) -> Option<(DefId, &'a StructDecl)> {
        let normalized = self.normalize_type(target)?;
        let mut head = normalized.as_ref();
        while let Type::Generic { base, .. } | Type::Indexed { base, .. } = head {
            head = base;
        }
        let owner = self.scalar_type_id(head)?;
        self.structure(owner)
            .map(|declaration| (owner, declaration))
    }

    pub(crate) fn view_target_id(&self, target: &Type) -> Option<DefId> {
        self.structure_for_type(target).map(|(owner, _)| owner)
    }

    /// Select an overload by its resolved group and normalized backing owner.
    pub(crate) fn applied_view(&self, ty: &Type) -> Option<(DefId, &'a ViewDecl)> {
        let normalized = self.normalize_type(ty)?;
        let mut element = normalized.as_ref();
        while let Type::Indexed { base, .. } = element {
            element = base;
        }
        let Type::View { view, target, .. } = element else {
            return None;
        };
        let view = self.resolved.resolved(view.span)?;
        let owner = self.view_target_id(target)?;
        self.view_for(view, owner)
    }

    pub(crate) fn view_for(&self, view: DefId, owner: DefId) -> Option<(DefId, &'a ViewDecl)> {
        let group = self.resolved.view_group(view)?;
        self.views()
            .filter(|(id, declaration)| {
                self.resolved.view_group(*id) == Some(group)
                    && self.view_target_id(&declaration.target) == Some(owner)
            })
            .min_by_key(|(id, _)| id.0)
    }

    /// A bare view carries no backing argument; do not guess among overloads.
    pub(crate) fn unique_view_target(&self, view: DefId) -> Option<&'a Type> {
        let group = self.resolved.view_group(view)?;
        let mut views = self
            .views()
            .filter(|(id, _)| self.resolved.view_group(*id) == Some(group));
        let (_, first) = views.next()?;
        let owner = self.view_target_id(&first.target)?;
        views
            .all(|(_, view)| self.view_target_id(&view.target) == Some(owner))
            .then_some(&first.target)
    }

    pub(crate) fn enumerations(&self) -> impl Iterator<Item = (DefId, &'a EnumDecl)> + '_ {
        self.declarations
            .iter()
            .filter_map(|(&id, declaration)| match declaration {
                Declaration::Enum(declaration) => Some((id, *declaration)),
                _ => None,
            })
    }

    pub(crate) fn enum_base(&self, owner: DefId) -> Option<DefId> {
        let declaration = self.enumeration(owner)?;
        let base = self.normalize_type(declaration.repr.as_ref()?)?;
        let Type::Path(path) = base.as_ref() else {
            return None;
        };
        let id = self.resolved.resolved(path.span)?;
        self.enumeration(id).map(|_| id)
    }

    pub(crate) fn scalar_type_id(&self, ty: &Type) -> Option<DefId> {
        let normalized = self.normalize_type(ty)?;
        let Type::Path(path) = normalized.as_ref() else {
            return None;
        };
        self.type_path_id(path)
    }

    fn type_path_id(&self, path: &Path) -> Option<DefId> {
        // Internal layout types may carry the declaration span, not a source use.
        self.resolved
            .resolved(path.span)
            .or_else(|| self.resolved.declared(path.span))
    }

    /// Keep the selected nominal enum, while transparent aliases name its domain.
    pub(crate) fn enum_owner(&self, path: &Path) -> Option<DefId> {
        self.enum_variant(path).map(|(owner, _)| owner)
    }

    pub(crate) fn enum_variant(&self, path: &Path) -> Option<(DefId, DefId)> {
        let owner = self.resolved.enum_owner(path).or_else(|| {
            let qualifier = path.segments.get(path.segments.len().checked_sub(2)?)?;
            self.resolved.resolved(qualifier.span)
        })?;
        let owner = self.lexical_owner(owner)?;
        let owner = match self.declarations.get(&owner) {
            Some(Declaration::Alias(_, target)) => self.scalar_type_id(target)?,
            _ => owner,
        };
        if self.resolved.kind_of(owner) != Some(DefKind::Enum) {
            return None;
        }
        Some((
            owner,
            self.resolved
                .enum_variant(owner, &path.segments.last()?.text)?,
        ))
    }

    /// A lexical associated qualifier, with transparent aliases and impl `Self`.
    pub(crate) fn associated_owner(&self, path: &Path) -> Option<DefId> {
        let qualifier = path.segments.get(path.segments.len().checked_sub(2)?)?;
        self.nominal_owner(self.resolved.resolved(qualifier.span)?)
    }

    fn lexical_owner(&self, owner: DefId) -> Option<DefId> {
        let definition = self.resolved.def(owner)?;
        if definition.kind == DefKind::Local
            && definition.span.is_none()
            && definition.name == "Self"
        {
            definition.parent
        } else {
            Some(owner)
        }
    }

    pub(crate) fn nominal_owner(&self, owner: DefId) -> Option<DefId> {
        let owner = self.lexical_owner(owner)?;
        let Some(Declaration::Alias(_, target)) = self.declarations.get(&owner) else {
            return Some(owner);
        };
        let normalized = self.normalize_type(target)?;
        let mut target = normalized.as_ref();
        while let Type::Generic { base, .. } | Type::Indexed { base, .. } = target {
            target = base;
        }
        let Type::Path(path) = target else {
            return None;
        };
        self.resolved.resolved(path.span)
    }

    /// Every implementation, in no particular order.
    pub(crate) fn implementations(&self) -> impl Iterator<Item = &'a ImplDecl> + '_ {
        self.implementations.values().flatten().copied()
    }

    pub(crate) fn implementations_for(
        &self,
        owner: DefId,
    ) -> impl Iterator<Item = &'a ImplDecl> + '_ {
        let index = self.by_owner.get_or_init(|| {
            let mut index = ImplsByOwner::default();
            for (key, implementations) in &self.implementations {
                for (position, implementation) in implementations.iter().enumerate() {
                    if let Some(owner) = self.entity_type_id(&implementation.target) {
                        index
                            .entity
                            .entry(owner)
                            .or_default()
                            .push((*key, position));
                    }
                    if let Some(owner) = self
                        .structure_for_type(&implementation.target)
                        .map(|(owner, _)| owner)
                        .or_else(|| self.scalar_type_id(&implementation.target))
                    {
                        index.other.entry(owner).or_default().push((*key, position));
                    }
                }
            }
            index
        });
        let table = if self.entity(owner).is_some() {
            &index.entity
        } else {
            &index.other
        };
        table
            .get(&owner)
            .into_iter()
            .flatten()
            .map(|(key, position)| self.implementations[key][*position])
    }

    /// Inherited members borrow the base declaration; the selected enum keeps its own ID.
    pub(crate) fn enum_variants(&self, owner: DefId) -> Option<Vec<(DefId, &'a EnumVariant)>> {
        let mut chain = Vec::new();
        let mut current = owner;
        loop {
            if chain.contains(&current) {
                return None;
            }
            let declaration = self.enumeration(current)?;
            chain.push(current);
            if declaration.repr.is_none() {
                break;
            }
            current = self.enum_base(current)?;
        }
        let mut variants = Vec::new();
        for owner in chain.into_iter().rev() {
            // Expanded members can share spans; their resolved owner disambiguates them.
            for variant in &self.enumeration(owner)?.variants {
                let id = self.resolved.enum_variant(owner, &variant.name.text)?;
                if self.resolved.kind_of(id) != Some(DefKind::EnumVariant) {
                    return None;
                }
                variants.push((id, variant));
            }
        }
        Some(variants)
    }

    pub(crate) fn layout_params(&self, id: DefId) -> Option<&'a Params> {
        match self.declarations.get(&id)? {
            Declaration::Struct(declaration) => Some(&declaration.params),
            Declaration::Entity(declaration) => Some(&declaration.params),
            Declaration::Alias(params, _) => Some(params),
            _ => None,
        }
    }

    pub(crate) fn layout_types(&self, id: DefId) -> impl Iterator<Item = &'a Type> + '_ {
        self.declarations
            .get(&id)
            .into_iter()
            .flat_map(|declaration| {
                let (structure, entity, alias) = match declaration {
                    Declaration::Struct(structure) => (Some(*structure), None, None),
                    Declaration::Entity(entity) => (None, Some(*entity), None),
                    Declaration::Alias(_, target) => (None, None, Some(*target)),
                    _ => (None, None, None),
                };
                structure
                    .into_iter()
                    .flat_map(|structure| {
                        structure
                            .base
                            .iter()
                            .chain(structure.fields.iter().map(|field| &field.ty))
                    })
                    .chain(
                        entity
                            .into_iter()
                            .flat_map(|entity| entity.ports.iter().map(|port| &port.ty)),
                    )
                    .chain(alias)
            })
    }

    pub(crate) fn generic_alias(&self, id: DefId) -> bool {
        matches!(self.declarations.get(&id), Some(Declaration::Alias(params, _)) if !params.params.is_empty())
    }

    pub(crate) fn trait_decl(&self, id: DefId) -> Option<&'a TraitDecl> {
        match self.declarations.get(&id)? {
            Declaration::Trait(declaration) => Some(declaration),
            _ => None,
        }
    }

    /// The type `owner`'s impl of a trait names for the associated type
    /// `item`, which `syntax::assoc` declares beside the impl as the hidden
    /// alias `app.IntSrc$app.Source$Item` (#901, #947).
    pub(crate) fn projection(&self, owner: DefId, item: &str) -> Option<&'a Type> {
        let owner = self.resolved.qualified_name_str(owner)?;
        let key = format!("{}${item}", owner.replace("::", "."));
        let alias = self
            .resolved
            .defs()
            .iter()
            .position(|def| def.kind == DefKind::TypeAlias && def.name == key)?;
        self.alias_target(DefId(u32::try_from(alias).ok()?))
    }

    pub(crate) fn alias_target(&self, id: DefId) -> Option<&'a Type> {
        match self.declarations.get(&id)? {
            Declaration::Alias(_, target) => Some(*target),
            _ => None,
        }
    }

    pub(crate) fn alias_arity(&self, id: DefId) -> Option<usize> {
        match self.declarations.get(&id)? {
            Declaration::Alias(params, _) => Some(params.params.len()),
            _ => None,
        }
    }

    pub(crate) fn valid_alias_arguments(&self, ty: &Type) -> bool {
        let Type::Generic { base, args, .. } = ty else {
            return false;
        };
        let Type::Path(path) = base.as_ref() else {
            return false;
        };
        let Some(Declaration::Alias(params, _)) = self
            .resolved
            .resolved(path.span)
            .and_then(|id| self.declarations.get(&id))
        else {
            return false;
        };
        substitute::bind(params, args, self.resolved).is_ok()
    }

    pub(crate) fn arguments<'args>(
        &self,
        parameters: &Params,
        arguments: &'args [crate::syntax::ast::GenericArg],
    ) -> Result<AppliedArguments<'args>, ArgumentError> {
        substitute::bind(parameters, arguments, self.resolved)
            .map(|bindings| AppliedArguments { bindings })
    }

    /// Normalize type-head aliases without losing applied parameters or array shape.
    pub(crate) fn normalize_type<'t>(&self, ty: &'t Type) -> Option<Cow<'t, Type>>
    where
        'a: 't,
    {
        self.normalize_type_inner(ty, &mut Expansion::default())
    }

    /// The first array representation reached through fieldless nominal bases.
    pub(crate) fn array_representation<'t>(&self, ty: &'t Type) -> Option<Cow<'t, Type>>
    where
        'a: 't,
    {
        let mut representation = self.normalize_type(ty)?;
        let mut seen = HashSet::new();
        loop {
            let (owner, arguments) = match representation.as_ref() {
                Type::Indexed { .. } => return Some(representation),
                Type::Path(path) => (self.type_path_id(path)?, None),
                Type::Generic { base, args, .. } => {
                    let Type::Path(path) = base.as_ref() else {
                        return None;
                    };
                    (self.type_path_id(path)?, Some(args.as_slice()))
                }
                _ => return None,
            };
            if !seen.insert(owner) {
                return None;
            }
            let declaration = self.structure(owner)?;
            if !declaration.fields.is_empty() {
                return None;
            }
            let base = declaration.base.as_ref()?;
            representation = match arguments {
                Some(arguments) => {
                    let arguments = self.arguments(&declaration.params, arguments).ok()?;
                    self.instantiate_type(&arguments, base)?
                }
                None => self.normalize_type(base)?,
            };
        }
    }

    /// Report only a cycle actually encountered during shared normalization.
    pub(crate) fn alias_cycle(&self, target: &Type) -> Option<DefId> {
        let mut expansion = Expansion::default();
        let _ = self.normalize_type_inner(target, &mut expansion);
        expansion.cycle
    }

    /// Instantiate a source type without rebinding its lexical names.
    pub(crate) fn instantiate_type<'t>(
        &self,
        arguments: &AppliedArguments<'_>,
        ty: &'t Type,
    ) -> Option<Cow<'t, Type>>
    where
        'a: 't,
    {
        if arguments.bindings.is_empty() {
            return self.normalize_type(ty);
        }
        let mut instantiated = ty.clone();
        substitute::ty(&mut instantiated, &arguments.bindings, self.resolved)?;
        let normalized = match self.normalize_type(&instantiated)? {
            Cow::Borrowed(_) => instantiated,
            Cow::Owned(normalized) => normalized,
        };
        Some(Cow::Owned(normalized))
    }

    fn normalize_type_inner<'t>(&self, ty: &'t Type, seen: &mut Expansion) -> Option<Cow<'t, Type>>
    where
        'a: 't,
    {
        match ty {
            // `S::Item` of a parameter stays as written until `S` is bound.
            Type::Path(path)
                if matches!(path.segments.as_slice(), [parameter, _]
                    if self.resolved.resolved(parameter.span)
                        .is_some_and(|id| self.resolved.parameter_kind(id).is_some())) =>
            {
                Some(Cow::Borrowed(ty))
            }
            Type::Path(path) => {
                let id = self.type_path_id(path)?;
                let Some(Declaration::Alias(params, target)) = self.declarations.get(&id) else {
                    return Some(Cow::Borrowed(ty));
                };
                if !params.params.is_empty() || !seen.enter(id) {
                    return None;
                }
                let normalized = self.normalize_type_inner(target, seen);
                seen.active.remove(&id);
                normalized
            }
            Type::Generic { base, args, span } => {
                let mut rewritten = None;
                for (position, arg) in args.iter().enumerate() {
                    let Some(actual) = arg.type_ref() else {
                        continue;
                    };
                    let normalized = self.normalize_type_inner(actual, seen)?;
                    if std::ptr::eq(normalized.as_ref(), actual) {
                        continue;
                    }
                    let replacements = rewritten.get_or_insert_with(|| args.clone());
                    replacements[position] = match arg {
                        crate::syntax::ast::GenericArg::NamedType { name, .. } => {
                            crate::syntax::ast::GenericArg::NamedType {
                                name: name.clone(),
                                ty: normalized.into_owned(),
                            }
                        }
                        _ => {
                            crate::syntax::ast::GenericArg::PositionalType(normalized.into_owned())
                        }
                    };
                }
                let args = rewritten.as_ref().unwrap_or(args);
                if let Type::Path(path) = base.as_ref() {
                    let id = self.type_path_id(path)?;
                    if self.resolved.def(id).is_some_and(|d| {
                        d.kind == DefKind::Builtin && d.name == crate::syntax::ast::TUPLE_POSITION
                    }) {
                        let [whole, crate::syntax::ast::GenericArg::Positional(
                            crate::syntax::ast::Expr::Int { text, .. },
                        )] = args.as_slice()
                        else {
                            return None;
                        };
                        let whole = whole.as_type()?;
                        let normalized = self.normalize_type_inner(&whole, seen)?;
                        let Type::Tuple { elems, .. } = normalized.as_ref() else {
                            return None;
                        };
                        return Some(Cow::Owned(elems.get(text.parse::<usize>().ok()?)?.clone()));
                    }
                    if let Some(Declaration::Alias(params, target)) = self.declarations.get(&id) {
                        if !seen.enter(id) {
                            return None;
                        }
                        let bindings = substitute::bind(params, args, self.resolved).ok()?;
                        let mut instantiated = (*target).clone();
                        substitute::ty(&mut instantiated, &bindings, self.resolved)?;
                        let normalized =
                            self.normalize_type_inner(&instantiated, seen)?.into_owned();
                        seen.active.remove(&id);
                        return Some(Cow::Owned(normalized));
                    }
                }
                let normalized = self.normalize_type_inner(base, seen)?;
                if std::ptr::eq(normalized.as_ref(), base.as_ref()) && rewritten.is_none() {
                    Some(Cow::Borrowed(ty))
                } else {
                    Some(Cow::Owned(Type::Generic {
                        base: Box::new(normalized.into_owned()),
                        args: args.clone(),
                        span: *span,
                    }))
                }
            }
            Type::Indexed {
                base,
                index,
                vector,
                span,
            } => {
                let normalized = self.normalize_type_inner(base, seen)?;
                // Brackets always add a level; an alias to [T] remains the
                // element of [Alias; N] rather than acquiring Alias's width.
                if std::ptr::eq(normalized.as_ref(), base.as_ref()) {
                    Some(Cow::Borrowed(ty))
                } else {
                    Some(Cow::Owned(Type::Indexed {
                        base: Box::new(normalized.into_owned()),
                        index: index.clone(),
                        vector: *vector,
                        span: *span,
                    }))
                }
            }
            Type::View { view, target, span } => {
                let normalized = self.normalize_type_inner(target, seen)?;
                if std::ptr::eq(normalized.as_ref(), target.as_ref()) {
                    Some(Cow::Borrowed(ty))
                } else {
                    Some(Cow::Owned(Type::View {
                        view: view.clone(),
                        target: Box::new(normalized.into_owned()),
                        span: *span,
                    }))
                }
            }
            Type::Tuple { elems, span } => {
                let mut rewritten = None;
                for (position, elem) in elems.iter().enumerate() {
                    let normalized = self.normalize_type_inner(elem, seen)?;
                    if !std::ptr::eq(normalized.as_ref(), elem) {
                        rewritten.get_or_insert_with(|| elems.clone())[position] =
                            normalized.into_owned();
                    }
                }
                match rewritten {
                    Some(elems) => Some(Cow::Owned(Type::Tuple { elems, span: *span })),
                    None => Some(Cow::Borrowed(ty)),
                }
            }
        }
    }

    /// Entity identity through normalized application/index wrappers.
    pub(crate) fn entity_type_id(&self, ty: &Type) -> Option<DefId> {
        let normalized = self.normalize_type(ty)?;
        let mut head = normalized.as_ref();
        loop {
            match head {
                Type::Path(path) => {
                    let id = self.resolved.resolved(path.span)?;
                    return self.entity(id).map(|_| id);
                }
                Type::Generic { base, .. } | Type::Indexed { base, .. } => head = base,
                Type::View { .. } | Type::Tuple { .. } => return None,
            }
        }
    }

    /// An owned resolution fact; it keeps no borrow of the mutable module tree.
    pub(crate) fn entity_aliases(&self) -> HashMap<DefId, DefId> {
        self.declarations
            .iter()
            .filter_map(|(&id, declaration)| {
                let Declaration::Alias(_, target) = declaration else {
                    return None;
                };
                self.entity_type_id(target).map(|entity| (id, entity))
            })
            .collect()
    }

    pub(crate) fn function(&self, id: DefId) -> Option<&'a FnDecl> {
        match self.declarations.get(&id)? {
            Declaration::Function(declaration) | Declaration::ModuleFunction(declaration) => {
                Some(declaration)
            }
            _ => None,
        }
    }

    /// Borrow the exact impl method and the owner of its signature and body.
    pub(crate) fn impl_method(&self, id: DefId) -> Option<(&'a FnDecl, &'a ImplDecl)> {
        match self.declarations.get(&id)? {
            Declaration::ImplMethod(function, owner) => Some((function, owner)),
            _ => None,
        }
    }

    /// Module contracts, including forward declarations, but not foreign ABIs.
    pub(crate) fn module_function(&self, id: DefId) -> Option<&'a FnDecl> {
        match self.declarations.get(&id)? {
            Declaration::ModuleFunction(declaration) => Some(declaration),
            _ => None,
        }
    }

    pub(crate) fn constant(&self, id: DefId) -> Option<&'a ConstDecl> {
        match self.declarations.get(&id)? {
            Declaration::Constant(declaration) => Some(declaration),
            _ => None,
        }
    }

    pub(crate) fn function_path(&self, path: &Path) -> Option<&'a FnDecl> {
        self.function(self.resolved.resolved(path.span)?)
    }

    pub(crate) fn constant_path(&self, path: &Path) -> Option<&'a ConstDecl> {
        self.constant(self.resolved.resolved(path.span)?)
    }

    /// A bare constant use still denotes its declaration, never a caller's
    /// same-named parameter. Locals and impl-only bindings keep their spelling.
    pub(crate) fn local_name<'p>(&self, path: &'p Path) -> Option<&'p str> {
        if self
            .resolved
            .resolved(path.span)
            .is_some_and(|id| self.resolved.kind_of(id) == Some(DefKind::Const))
        {
            return None;
        }
        match path.segments.as_slice() {
            [name] => Some(&name.text),
            _ => None,
        }
    }

    pub(crate) fn local_id(&self, path: &Path) -> Option<DefId> {
        self.resolved.resolved(path.span).filter(|id| {
            matches!(
                self.resolved.kind_of(*id),
                Some(DefKind::Local | DefKind::Param)
            )
        })
    }

    pub(crate) fn parameter_id(&self, parameter: &crate::syntax::ast::FnParam) -> Option<DefId> {
        self.resolved.declared(
            parameter
                .name
                .as_ref()
                .map_or(parameter.span, |name| name.span),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::{DiagnosticSink, FileId};
    use crate::syntax::parse_module;

    #[test]
    fn impl_methods_borrow_distinct_owners_without_entering_free_function_lookup() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [
            parse_module(FileId(0), "module left; struct Device {} impl Device { pub fn read() -> integer { return 1; } } fn read() -> integer { return 3; }", &mut sink),
            parse_module(FileId(1), "module right; struct Device {} impl Device { pub fn read() -> integer { return 2; } }", &mut sink),
        ];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        let methods: Vec<_> = modules
            .iter()
            .flat_map(|module| &module.items)
            .filter_map(|item| match item {
                Item::Impl(owner) => match &owner.items[0] {
                    ImplItem::Fn(function) => Some((owner, function)),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let ids = methods
            .iter()
            .map(|(_, function)| resolved.declared(function.name.span).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        for ((owner, expected), id) in methods.into_iter().zip(ids) {
            let (function, implementation) = declarations.impl_method(id).unwrap();
            assert!(std::ptr::eq(function, expected));
            assert!(std::ptr::eq(implementation, owner));
            assert!(declarations.function(id).is_none());
        }
        let Some(Item::Fn(free)) = modules[0].items.last() else {
            panic!("missing free function")
        };
        let free_id = resolved.declared(free.name.span).unwrap();
        assert!(std::ptr::eq(declarations.function(free_id).unwrap(), free));
        assert!(declarations.impl_method(free_id).is_none());
    }
}
