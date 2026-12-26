//! Stable registry keys and type-head lookups shared by the other checks.

use super::*;

impl<'a> Checker<'a> {
    /// Borrow the effective enum domain from the shared member identities.
    pub(super) fn enum_member_names(&self, owner: DefId) -> Option<impl Iterator<Item = &str>> {
        Some(
            self.enum_values
                .members(owner)?
                .iter()
                .filter_map(|(member, _)| self.resolved.def(*member))
                .map(|member| member.name.as_str()),
        )
    }

    pub(super) fn is_enum_ty(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Named(owner, _) if self.enum_values.members(*owner).is_some())
    }

    pub(super) fn is_struct_ty(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Named(owner, _) => self.declarations.structure(*owner).is_some(),
            Ty::Array {
                family: Some(family),
                ..
            } => self.is_array_family(*family),
            _ => false,
        }
    }

    /// A checked entity type already carries its resolver-selected identity.
    pub(super) fn entity_id(&self, ty: &Ty) -> Option<DefId> {
        match ty {
            Ty::Named(id, _) => self.declarations.entity(*id).map(|_| *id),
            _ => None,
        }
    }

    /// The visibility of a field, following nominal derivation to wherever it
    /// was declared.
    pub(super) fn field_visibility_for(
        &self,
        owner: DefId,
        field: &str,
    ) -> Option<MemberVisibility> {
        let (owner, field) = self.field_declaration(owner, field)?;
        Some(MemberVisibility {
            is_pub: field.is_pub,
            type_private: true,
            owner: Some((owner, None)),
            module: self.module_of(field.span),
            span: field.name.span,
        })
    }

    /// The module a span belongs to. Files are not modules: several files may
    /// declare one.
    pub(super) fn module_of(&self, span: Span) -> String {
        self.file_modules
            .get(&span.file)
            .cloned()
            .unwrap_or_else(|| format!("<file:{}>", span.file.0))
    }

    /// The stable module-qualified key for a definition, used everywhere a type
    /// is compared by identity rather than spelling.
    pub(super) fn definition_key(&self, id: DefId) -> Option<String> {
        self.definition_key_str(id).map(str::to_owned)
    }

    /// [`Checker::definition_key`], borrowed.
    pub(super) fn definition_key_str(&self, id: DefId) -> Option<&str> {
        let definition = self.resolved.def(id)?;
        if matches!(
            definition.kind,
            DefKind::Builtin | DefKind::Param | DefKind::Local
        ) {
            Some(&definition.name)
        } else {
            self.resolved.qualified_name_str(id)
        }
    }

    /// The key for whatever a path resolves to.
    pub(super) fn path_key(&self, path: &Path) -> Option<String> {
        self.resolved
            .resolved(path.span)
            .and_then(|id| self.definition_key(id))
    }

    /// The key for whatever an identifier resolves to.
    pub(super) fn ident_key(&self, ident: &Ident) -> Option<String> {
        self.resolved
            .resolved(ident.span)
            .and_then(|id| self.definition_key(id))
    }

    /// Prefer an explicitly registered alias method, otherwise its checked owner.
    pub(super) fn associated_owner_key(&self, path: &Path) -> Option<MethodOwner> {
        let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
        let member = &path.segments.last()?.text;
        let source = self.resolved.resolved(owner.span).map(|id| (id, None));
        if source.is_some_and(|source| self.has_method(source, member)) {
            return source;
        }
        self.associated_owner_ty(path)
            .and_then(|ty| self.checked_nominal_owner(&ty))
            .map(|id| (id, None))
            .or(source)
    }

    /// The collected contract of `owner`'s member `name`.
    pub(super) fn method(&self, owner: MethodOwner, name: &str) -> Option<MethodContract<'a>> {
        self.methods.get(&(Some(owner), name.to_owned())).copied()
    }

    pub(super) fn has_method(&self, owner: MethodOwner, name: &str) -> bool {
        self.method(owner, name).is_some()
    }

    /// Whether any method is collected for `owner`.
    pub(super) fn owns_methods(&self, owner: MethodOwner) -> bool {
        self.methods.keys().any(|(key, _)| *key == Some(owner))
    }

    /// A blanket impl's member, which every type has unless it declares its own.
    pub(super) fn blanket_method(&self, name: &str) -> Option<MethodContract<'a>> {
        self.methods.get(&(None, name.to_owned())).copied()
    }

    /// The module-qualified display name of a method owner (`a::Foo`,
    /// `a::View@b::Bus`, `*` for a blanket impl), for diagnostics only.
    pub(super) fn method_owner_name(&self, owner: Option<MethodOwner>) -> String {
        let Some((owner, backing)) = owner else {
            return "*".to_string();
        };
        let name = self.definition_key(owner).unwrap_or_default();
        match backing.and_then(|backing| self.definition_key(backing)) {
            Some(backing) => format!("{name}@{backing}"),
            None => name,
        }
    }

    /// The resolved method owner a written impl target names.
    pub(super) fn type_owner(&self, ty: &Type) -> Option<MethodOwner> {
        match ty {
            Type::Path(path) => self.resolved.resolved(path.span).map(|id| (id, None)),
            Type::Generic { base, .. } | Type::Indexed { base, .. } => self.type_owner(base),
            Type::View { view, target, .. } => Some((
                self.resolved.resolved(view.span)?,
                Some(self.type_owner(target)?.0),
            )),
            Type::Tuple { .. } => None,
        }
    }

    /// Interpret a qualifier using its resolver span, including aliases and `Self`.
    pub(super) fn associated_owner_ty(&self, path: &Path) -> Option<Ty> {
        let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
        Some(self.path_ty(&Path {
            segments: vec![owner.clone()],
            span: owner.span,
        }))
    }

    /// The key for a type expression.
    pub(super) fn type_key(&self, ty: &Type) -> Option<String> {
        match ty {
            Type::Path(path) => self.path_key(path),
            Type::Generic { base, .. } | Type::Indexed { base, .. } => self.type_key(base),
            Type::View { view, target, .. } => Some(format!(
                "{}@{}",
                self.path_key(view)?,
                self.type_key(target)?
            )),
            Type::Tuple { .. } => None,
        }
    }

    /// The declaration a (possibly applied or indexed) type expression's
    /// head resolves to.
    pub(super) fn type_head_id(&self, ty: &Type) -> Option<DefId> {
        match ty {
            Type::Path(path) => self.resolved.resolved(path.span),
            Type::Generic { base, .. } | Type::Indexed { base, .. } => self.type_head_id(base),
            Type::View { .. } | Type::Tuple { .. } => None,
        }
    }

    /// Whether a path resolves to a nominal array family.
    pub(super) fn is_array_family_path(&self, path: &Path) -> bool {
        self.resolved
            .resolved(path.span)
            .is_some_and(|owner| self.is_array_family(owner))
    }

    /// The key for a trait path.
    pub(super) fn trait_key(&self, path: &Path) -> Option<String> {
        let id = self.resolved.resolved(path.span)?;
        self.trait_definition_key(id)
    }

    /// The trait head selected by resolution, independent of its spelling.
    pub(super) fn trait_type_id(&self, ty: &Type) -> Option<DefId> {
        match ty {
            Type::Path(path) => self.resolved.resolved(path.span),
            Type::Generic { base, .. } => self.trait_type_id(base),
            Type::Indexed { .. } | Type::View { .. } | Type::Tuple { .. } => None,
        }
    }

    /// The key for a trait definition, or `None` if the id is not a trait.
    pub(super) fn trait_definition_key(&self, id: DefId) -> Option<String> {
        let definition = self.resolved.def(id)?;
        if let Some(key) = crate::resolve::compiler_trait_key(self.resolved, id) {
            Some(key.to_owned())
        } else if definition.kind == DefKind::Builtin {
            Some(definition.name.clone())
        } else {
            self.definition_key(id)
        }
    }

    /// A compiler fallback and its source declaration share a registered role.
    /// Ordinary user traits have no role and keep their original identity.
    pub(super) fn trait_capability_id(&self, trait_id: DefId) -> DefId {
        self.resolved.canonical_lang_item(trait_id)
    }

    fn directly_implements(&self, owner: DefId, capability: DefId) -> bool {
        self.trait_impls
            .get(&capability)
            .is_some_and(|owners| owners.contains(&owner))
    }

    pub(super) fn implements_trait(&self, ty: &Ty, capability: DefId) -> bool {
        let capability = self.trait_capability_id(capability);
        let Some(owner) = self.checked_nominal_owner(ty) else {
            return false;
        };
        if self.directly_implements(owner, capability) {
            return true;
        }
        let Some(key) = crate::resolve::compiler_trait_key(self.resolved, capability) else {
            return false;
        };
        let key = crate::syntax::ast::operator_trait_symbol(key).unwrap_or(key);
        self.blanket_array_impls.get(key) == Some(&capability) && self.array_forwards(owner, key)
    }

    pub(super) fn implements_role(&self, ty: &Ty, role: &str) -> bool {
        self.resolved
            .lang(role)
            .is_some_and(|capability| self.implements_trait(ty, capability))
    }

    pub(super) fn array_forwards(&self, owner: DefId, key: &str) -> bool {
        let Some(element) = self.array_elements.get(&owner).copied() else {
            return false;
        };
        // A newtype has the operators it defines or derives, none of its base.
        if self.is_newtype(owner) && operator_derive(key).is_some() {
            return false;
        }
        let Some(capability) = self.blanket_array_impls.get(key).copied() else {
            return false;
        };
        if matches!(
            self.resolved.lang_of(capability),
            Some("binary_operator" | "unary_operator")
        ) {
            // Custom operator traits can represent several unrelated symbols.
            !self.operator_contracts(key, &Ty::named(element)).is_empty()
        } else {
            self.directly_implements(element, capability)
        }
    }

    pub(super) fn has_operator_capability(&self, key: &str, ty: &Ty) -> bool {
        !self.operator_contracts(key, ty).is_empty()
            || self
                .checked_nominal_owner(ty)
                .is_some_and(|owner| self.array_forwards(owner, key))
    }

    /// The trait a blanket array impl requires of its element type, as in
    /// `impl<T: Resolve> Resolve for [T]`.
    pub(super) fn blanket_requirement(&self, im: &ImplDecl) -> Option<(DefId, String)> {
        let Type::Indexed { base, .. } = &im.target else {
            return None;
        };
        let Type::Path(path) = base.as_ref() else {
            return None;
        };
        let parameter = self.resolved.resolved(path.span)?;
        let bound = im
            .params
            .params
            .iter()
            .find(|candidate| self.resolved.declared(candidate.name.span) == Some(parameter))?
            .bound
            .as_ref()?;
        let trait_id = self.trait_type_id(bound)?;
        let trait_key = self.trait_definition_key(trait_id)?;
        if let Some(symbol) = crate::syntax::ast::operator_trait_symbol(&trait_key) {
            return Some((trait_id, symbol.to_string()));
        }
        if trait_key == "BinaryOperator" || trait_key == "UnaryOperator" {
            let Type::Generic { args, .. } = bound else {
                return Some((trait_id, trait_key));
            };
            args.first().and_then(|argument| match argument {
                GenericArg::Positional(Expr::StrLit { text, .. }) => {
                    let symbol = if trait_key == "UnaryOperator" {
                        crate::syntax::ast::unary_operator_key(text)
                    } else {
                        text.clone()
                    };
                    Some((trait_id, symbol))
                }
                _ => None,
            })
        } else {
            Some((trait_id, trait_key))
        }
    }

    /// The leaf name of a module-qualified key.
    pub(super) fn key_leaf<'k>(&self, key: &'k str) -> &'k str {
        key.rsplit("::").next().unwrap_or(key)
    }

    /// Compiler-created packed words use the library's designated owner.
    pub(super) fn default_packed_word(&self) -> (Option<DefId>, Ty) {
        let family = self
            .resolved
            .lang("packed_word")
            .filter(|owner| self.is_array_family(*owner));
        (
            family,
            family.map_or(Ty::Error, |owner| self.array_element_ty(owner)),
        )
    }

    /// The element type head of a *plain* array operand (`[Logic; 3]` ->
    /// `Logic`). A nominal array family has its own head and is handled by
    /// the ordinary lookup.
    pub(super) fn array_operand_element<'t>(&self, t: &'t Ty) -> Option<&'t Ty> {
        match t {
            Ty::Array {
                elem, family: None, ..
            } => Some(elem),
            _ => None,
        }
    }

    /// Whether `owner` implements the operator `symbol` on itself.
    pub(super) fn has_operator_impl(&self, symbol: &str, owner: &Ty) -> bool {
        self.operator_contracts(symbol, owner)
            .iter()
            .any(|implementation| {
                let owner = self.ast_ty(&implementation.target);
                self.operator_signature(implementation, &owner)
                    .0
                    .is_some_and(|input| {
                        super::trait_contracts::signature_types_match(&input, &owner)
                    })
            })
    }

    /// A converted value's layout name. Selection uses checked contracts and
    /// declaration IDs; retain qualifiers here for source-layout construction.
    pub(super) fn conversion_key(&self, t: &Ty) -> Option<String> {
        match t {
            Ty::Array {
                family: None, elem, ..
            } => Some(format!("{}[]", self.conversion_key(elem)?)),
            other => self.ty_head(other),
        }
    }

    /// Whether `t` is std's `String` (the `String` lang item): growable text
    /// (alloc proposal).
    pub(super) fn is_string(&self, t: &Ty) -> bool {
        matches!(t, Ty::Named(id, _) if self.resolved.lang("String") == Some(*id))
    }

    /// The method owner of std's `Vec` (the `vec` lang item), when it is loaded.
    pub(super) fn vec_owner(&self) -> Option<MethodOwner> {
        self.resolved.lang("vec").map(|id| (id, None))
    }

    /// The method owner of fixed arrays (the `array` lang item), when it is
    /// loaded: `[T; N]` takes its methods as a runtime array takes `Vec`'s.
    pub(super) fn array_owner(&self) -> Option<MethodOwner> {
        self.resolved.lang("array").map(|id| (id, None))
    }

    /// Methods on a view retain the uniquely selected original backing owner.
    pub(super) fn method_head(&self, t: &Ty) -> Option<MethodOwner> {
        // A runtime store of elements (`Vec<T>`, `[T]`) takes `Vec`'s methods,
        // `Vec<Char>` too: a `String` is its own type while checking (#773).
        if matches!(
            t,
            Ty::Array {
                len: 0,
                family: None,
                ..
            }
        ) {
            if let Some(owner) = self.vec_owner() {
                return Some(owner);
            }
        }
        if matches!(t, Ty::Array { family: None, .. }) {
            return self.array_owner();
        }
        let head = self.checked_nominal_owner(t)?;
        if let Some((backing, _)) = self
            .view_backing_type(t)
            .and_then(|target| self.type_owner(target))
        {
            let view = (head, Some(backing));
            if self.owns_methods(view) {
                return Some(view);
            }
        }
        Some((head, None))
    }

    /// The lexical view on `self` affects method dispatch, not field storage.
    fn self_view_method_head(&self, base: &Expr) -> Option<MethodOwner> {
        if !is_self_value(base) {
            return None;
        }
        let target = self.current_impl_target.borrow();
        let Ty::Named(view, _) = target.as_ref()? else {
            return None;
        };
        (self.resolved.kind_of(*view) == Some(DefKind::View))
            .then(|| *self.current_impl_owner.borrow())
            .flatten()
    }

    pub(super) fn receiver_method_head(&self, base: &Expr, ty: &Ty) -> Option<MethodOwner> {
        self.self_view_method_head(base)
            .or_else(|| self.method_head(ty))
    }

    pub(super) fn is_view_method_receiver(&self, base: &Expr, ty: &Ty) -> bool {
        matches!(ty, Ty::Named(view, _) if self.resolved.kind_of(*view) == Some(DefKind::View))
            || self.self_view_method_head(base).is_some()
    }

    /// Inherent backing methods remain available when the view has no match.
    pub(super) fn receiver_method_backing(
        &self,
        base: &Expr,
        ty: &Ty,
    ) -> Option<(Ty, MethodOwner)> {
        if let Some(target) = self.view_backing_type(ty) {
            return Some((self.ast_ty(target), self.type_owner(target)?));
        }
        if self.self_view_method_head(base).is_some() {
            return Some((ty.clone(), self.method_head(ty)?));
        }
        None
    }

    /// The head name of a checked type, for diagnostics and impl lookup.
    pub(super) fn ty_head(&self, t: &Ty) -> Option<String> {
        Some(match t {
            Ty::Named(id, _) => self.definition_key(*id)?,
            Ty::Real => "real".to_string(),
            Ty::Integer => "integer".to_string(),
            Ty::Natural => "natural".to_string(),
            Ty::Char => "Char".to_string(),
            Ty::Array {
                family: Some(family),
                ..
            } => self.definition_key(*family)?,
            _ => return None,
        })
    }

    /// The original declaration of a nominal receiver, after transparent aliases.
    pub(super) fn written_nominal_owner(&self, ty: &Type) -> Option<DefId> {
        let normalized = self.declarations.normalize_type(ty)?;
        let mut head = normalized.as_ref();
        while let Type::Generic { base, .. }
        | Type::Indexed {
            base, vector: true, ..
        } = head
        {
            head = base;
        }
        if matches!(head, Type::View { .. }) {
            return self.declarations.applied_view(head).map(|(owner, _)| owner);
        }
        self.declarations.scalar_type_id(head)
    }

    /// Primitive and packed types keep the same owner across applied widths.
    pub(super) fn checked_nominal_owner(&self, ty: &Ty) -> Option<DefId> {
        match ty {
            Ty::Integer => self.resolved.builtin("integer"),
            Ty::Natural => self.resolved.builtin("natural"),
            Ty::Real => self.resolved.builtin("real"),
            Ty::Char => self.resolved.builtin("Char"),
            Ty::Named(owner, _) => Some(*owner),
            Ty::Array {
                family: Some(family),
                ..
            } => Some(*family),
            _ => None,
        }
    }

    /// Compiler-produced Boolean values use the registered declaration only.
    pub(super) fn bool_ty(&self) -> Ty {
        self.resolved.lang("bool").map_or(Ty::Error, Ty::named)
    }

    /// Interpret only resolver-owned primitive declarations here. User types
    /// with the same spelling must keep their selected identity.
    pub(super) fn primitive_scalar_ty(&self, id: DefId) -> Ty {
        let Some(definition) = self.resolved.def(id) else {
            return Ty::Error;
        };
        if definition.kind != DefKind::Builtin {
            return Ty::Error;
        }
        match definition.name.as_str() {
            "integer" => Ty::Integer,
            "natural" => Ty::Natural,
            "real" => Ty::Real,
            "Char" => Ty::Char,
            _ => Ty::Error,
        }
    }

    /// The element type of an array family.
    pub(super) fn array_element_ty(&self, family: DefId) -> Ty {
        let Some(id) = self.array_element_id(family) else {
            return Ty::Error;
        };
        match self.resolved.def(id) {
            Some(def) if def.kind == DefKind::Builtin => self.primitive_scalar_ty(id),
            Some(def) if def.kind == DefKind::Param => self
                .type_bindings
                .borrow()
                .get(&id)
                .cloned()
                .unwrap_or(Ty::Error),
            Some(_) => Ty::named(id),
            None => Ty::Error,
        }
    }

    fn array_element_id(&self, family: DefId) -> Option<DefId> {
        self.array_elements.get(&family).copied()
    }

    /// The declared name of an operand's type when it is a user struct/enum
    /// (the types operator-trait impls target). `None` for intrinsics and
    /// unknowns, which keep built-in operator semantics.
    pub(super) fn named_operand_name(&self, e: &Expr, sym: &HashMap<String, Ty>) -> Option<String> {
        match self.type_of(e, sym) {
            Ty::Named(id, _) => {
                let d = self.resolved.def(id)?;
                matches!(d.kind, DefKind::Struct | DefKind::Enum)
                    .then(|| self.definition_key(id))?
            }
            Ty::Array {
                family: Some(family),
                ..
            } => self.definition_key(family),
            _ => None,
        }
    }

    /// Whether `owner` is a `struct` newtype (`struct Celsius(signed<8>);`), and
    /// no `#[vector]` family, which is declared with its operators.
    pub(super) fn is_newtype(&self, owner: DefId) -> bool {
        self.declarations
            .structure(owner)
            .is_some_and(|structure| !structure.vector && newtype_base(structure).is_some())
    }

    /// The declaration of a value's newtype.
    pub(super) fn newtype_of(&self, ty: &Ty) -> Option<DefId> {
        self.checked_nominal_owner(ty)
            .filter(|owner| self.is_newtype(*owner) && !self.is_string(ty))
    }

    /// Whether a nominal array family is represented by one packed word
    /// sequence rather than flattened aggregate fields. These newtypes retain
    /// the backend's intrinsic arithmetic fallback.
    pub(super) fn is_packed_array_newtype(&self, ty: &Ty) -> bool {
        self.checked_nominal_owner(ty)
            .is_some_and(|owner| self.is_array_family(owner))
    }

    /// A family's declared name, as diagnostics spell it (`unsigned`).
    pub(super) fn family_name(&self, family: DefId) -> &str {
        self.resolved.def(family).map_or("", |d| d.name.as_str())
    }

    /// A constant initializer must lie inside a value-range-constrained
    /// numeric type (`let b: integer<0..255> = 300;` is an error). Literal
    /// bounds only; named ranges and dynamic values are runtime checks later.
    /// The declared bounds of a ranged numeric (`integer<left..right>`),
    /// resolving any alias chain (`type Byte = integer<0..255>; type Octet =
    /// Byte`). `None` for every other type.
    pub(super) fn declared_range(&self, decl_ty: &Type) -> Option<(i64, i64)> {
        let resolved = self.declarations.normalize_type(decl_ty)?;
        let t = resolved.as_ref();
        let Type::Generic { base, args, .. } = t else {
            return None;
        };
        let Type::Path(p) = base.as_ref() else {
            return None;
        };
        let kernel = self.resolved.resolved(p.span)?;
        if !["integer", "natural"]
            .map(|name| self.resolved.builtin(name))
            .contains(&Some(kernel))
        {
            return None;
        }
        let [GenericArg::Positional(Expr::Range { lo, hi, .. })] = args.as_slice() else {
            return None;
        };
        Some((self.constant_value(lo)?, self.constant_value(hi)?))
    }
}

/// Whether a definition of this kind names a type.
pub(super) fn is_type_kind(kind: DefKind) -> bool {
    matches!(
        kind,
        DefKind::Builtin
            | DefKind::Struct
            | DefKind::View
            | DefKind::Enum
            | DefKind::Entity
            | DefKind::Trait
            | DefKind::TypeAlias
    )
}

/// The type a newtype is declared over. One over an array holds it as its
/// position `.0`.
pub(super) fn newtype_base(structure: &StructDecl) -> Option<&Type> {
    match &structure.fields[..] {
        [] => structure.base.as_ref(),
        // One of no length lacks its `#[vector]`, reported as that.
        [only] if only.name.text == "0" => {
            (!matches!(only.ty, Type::Indexed { index: None, .. })).then_some(&only.ty)
        }
        _ => None,
    }
}

/// What `#[derive(..)]` calls the trait of an operator, by its symbol: `Eq`
/// and `Ord` for the comparisons, whose key is `==` or `<`.
pub(super) fn operator_derive(symbol: &str) -> Option<&'static str> {
    match symbol {
        "==" => Some("Eq"),
        "<" => Some("Ord"),
        "xor" => Some("Xor"),
        // A unary `-`: the symbol alone is the binary one.
        "neg" => Some("Neg"),
        symbol => crate::syntax::ast::operator_symbol_trait(symbol),
    }
}
