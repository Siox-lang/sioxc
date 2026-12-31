//! Borrowed scalar semantics shared by constant-evaluation consumers.

use std::borrow::Cow;
use std::collections::HashSet;

use super::{Binding, Environment, LocalKey, Reason, SelectedFunction, Value};
use crate::resolve::declarations::{AppliedArguments, DeclarationIndex};
use crate::resolve::{DefId, DefKind, Resolved};
use crate::syntax::ast::{
    BinOp, ConstDecl, Expr, FnDecl, FnParam, GenericArg, Ident, ImplDecl, ImplItem, Path,
    StructDecl, Type, UnOp,
};
use crate::types::enum_values::EnumValues;

#[derive(Clone, Copy)]
pub(crate) struct Source<'i, 'a> {
    declarations: &'i DeclarationIndex<'a>,
    functions: Option<&'i DeclarationIndex<'a>>,
    enums: Option<&'i EnumValues>,
    /// Whether an `integer` may take all 64 bits: [`Source::on_timeline`].
    timeline: bool,
}

impl<'i, 'a> Source<'i, 'a> {
    pub(crate) fn new(declarations: &'i DeclarationIndex<'a>) -> Self {
        Self {
            declarations,
            functions: None,
            enums: None,
            timeline: false,
        }
    }

    pub(crate) fn with_enums(mut self, enums: &'i EnumValues) -> Self {
        self.enums = Some(enums);
        self
    }

    /// Simulation time counts femtoseconds in all 64 bits of its word, so a
    /// `time` literal is a number up to `u64::MAX` where an `integer` ends at
    /// `i64::MAX`.
    pub(crate) fn on_timeline(mut self) -> Self {
        self.timeline = true;
        self
    }

    pub(super) fn declared_type(&self, expression: &Expr) -> Option<&'a Type> {
        let Expr::Path(path) = expression else {
            return None;
        };
        let owner = self.resolved().resolved(path.span)?;
        self.declarations
            .value_type(owner)
            .or_else(|| self.functions?.value_type(owner))
    }

    pub(super) fn array_representation<'t>(&self, ty: &'t Type) -> Option<Cow<'t, Type>>
    where
        'a: 't,
    {
        self.declarations.array_representation(ty)
    }

    pub(super) fn field_type(&self, ty: &Type, name: &str) -> Option<Cow<'a, Type>> {
        self.declarations
            .field_type(ty, name)
            .or_else(|| self.functions?.field_type(ty, name))
    }

    /// Project a typed scalar only where a consumer requires its stored word.
    pub(crate) fn word(&self, value: Value) -> Option<i64> {
        match value {
            Value::Integer(value) => i64::try_from(value).ok(),
            Value::Wide(_) | Value::Natural(_) | Value::Real(_) => None,
            Value::Character(ch) => Some(i64::from(u32::from(ch))),
            Value::Enum { discriminant, .. } => Some(discriminant as i64),
            Value::Variant { owner, variant } => Some(self.enums?.value(owner, variant)? as i64),
            Value::Array { .. } | Value::Record { .. } | Value::Tuple(_) => None,
        }
    }

    pub(super) fn range_value(&self, left: Value, right: Value) -> Option<Value> {
        let owner = self.resolved().lang("range")?;
        let declaration = self.structure(owner)?;
        if declaration.base.is_some()
            || !declaration.params.params.is_empty()
            || declaration.fields.len() != 2
            || declaration
                .fields
                .iter()
                .any(|field| self.type_id(&field.ty, None) != self.resolved().builtin("integer"))
            || left.integer().is_none()
            || right.integer().is_none()
        {
            return None;
        }
        Some(Value::Record {
            owner,
            fields: [left, right].into(),
        })
    }

    /// Range syntax uses the registered nominal declaration, not a lookalike record.
    pub(crate) fn range_bounds(&self, value: &Value) -> Option<(i128, i128)> {
        let Value::Record { owner, fields } = value else {
            return None;
        };
        if Some(*owner) != self.resolved().lang("range") {
            return None;
        }
        let [left, right] = fields.as_ref() else {
            return None;
        };
        Some((left.integer()?, right.integer()?))
    }

    fn enum_number(&self, value: &Value) -> Option<i128> {
        match value {
            // Its 64 bits may be a negative number's.
            Value::Enum {
                owner,
                discriminant,
            } => {
                let members = self.enums.and_then(|enums| enums.members(*owner));
                let mut numbers = members
                    .into_iter()
                    .flatten()
                    .filter_map(|(_, number)| *number);
                let number = numbers.find(|number| {
                    super::super::enum_values::EnumValues::word(*number) == Some(*discriminant)
                });
                Some(number.unwrap_or(i128::from(*discriminant)))
            }
            Value::Variant { owner, variant } => self.enums?.number(*owner, *variant),
            _ => None,
        }
    }

    pub(super) fn equivalent(&self, left: &Value, right: &Value) -> Option<bool> {
        match (left, right) {
            (Value::Variant { .. }, Value::Variant { .. }) => Some(left == right),
            _ if left.enum_owner().is_some() && left.enum_owner() == right.enum_owner() => {
                Some(self.enum_number(left)? == self.enum_number(right)?)
            }
            _ if matches!(
                left,
                Value::Array { .. } | Value::Record { .. } | Value::Tuple(_)
            ) || matches!(
                right,
                Value::Array { .. } | Value::Record { .. } | Value::Tuple(_)
            ) =>
            {
                None
            }
            _ => Some(left == right),
        }
    }

    pub(crate) fn with_functions(mut self, functions: Option<&'i DeclarationIndex<'a>>) -> Self {
        self.functions = functions;
        self
    }

    pub(super) fn resolved(&self) -> &'a Resolved {
        self.declarations.resolved()
    }

    fn named(&self, owner: DefId, name: &str) -> Option<Value> {
        Some(Value::Variant {
            owner,
            variant: self.resolved().enum_variant(owner, name)?,
        })
    }

    pub(super) fn boolean(&self, value: bool) -> Option<Value> {
        self.named(
            self.resolved().lang("bool")?,
            if value { "true" } else { "false" },
        )
    }

    pub(super) fn type_id(&self, ty: &Type, receiver: Option<DefId>) -> Option<DefId> {
        let id = self.declarations.scalar_type_id(ty)?;
        if Some(id) == self.resolved().builtin("range") {
            return self.resolved().lang("range");
        }
        if self.resolved().def(id).is_some_and(|definition| {
            definition.kind == DefKind::Local
                && definition.name == "Self"
                && definition.span.is_none()
        }) {
            receiver
        } else {
            Some(id)
        }
    }

    pub(super) fn supported(&self, ty: &Type, receiver: Option<DefId>) -> bool {
        self.supported_type(ty, receiver, &mut HashSet::new())
    }

    fn supported_type(
        &self,
        ty: &Type,
        receiver: Option<DefId>,
        active: &mut HashSet<DefId>,
    ) -> bool {
        let Some(normalized) = self.declarations.normalize_type(ty) else {
            return false;
        };
        match normalized.as_ref() {
            Type::Indexed { base, .. } => return self.supported_type(base, receiver, active),
            Type::Tuple { elems, .. } => {
                return elems
                    .iter()
                    .all(|ty| self.supported_type(ty, receiver, active))
            }
            _ => {}
        }
        self.type_id(ty, receiver)
            .is_some_and(|id| self.supported_scalar_at(id, active))
            || self.structure_fields(ty, receiver).is_some()
    }

    fn supported_scalar(&self, id: DefId) -> bool {
        self.supported_scalar_at(id, &mut HashSet::new())
    }

    fn supported_scalar_at(&self, id: DefId, active: &mut HashSet<DefId>) -> bool {
        self.is_enum(id)
            || ["integer", "natural", "real", "Char"]
                .iter()
                .any(|name| Some(id) == self.resolved().builtin(name))
            || self.derived_base(id).is_some_and(|base| {
                if !active.insert(id) {
                    return false;
                }
                let supported = self.supported_type(base, None, active);
                active.remove(&id);
                supported
            })
    }

    fn is_enum(&self, owner: DefId) -> bool {
        self.resolved().kind_of(owner) == Some(DefKind::Enum)
    }

    /// A plain struct type's owner and field types: a generic one's
    /// (`Duo<unsigned<8>>`, a tuple's `(,)<A, B>`) with its type arguments
    /// bound. `None` for a newtype or an unapplied generic.
    pub(super) fn structure_fields(
        &self,
        ty: &Type,
        receiver: Option<DefId>,
    ) -> Option<(DefId, Vec<Type>)> {
        let normalized = self.declarations.normalize_type(ty)?;
        let (owner, args) = match normalized.as_ref() {
            Type::Generic { base, args, .. } => (self.type_id(base, receiver)?, Some(args)),
            _ => (self.type_id(ty, receiver)?, None),
        };
        let structure = self.structure(owner).filter(|s| s.base.is_none())?;
        let types = match args {
            None if structure.params.params.is_empty() => {
                structure.fields.iter().map(|f| f.ty.clone()).collect()
            }
            Some(args) if !structure.params.params.is_empty() => {
                let applied = self.declarations.arguments(&structure.params, args).ok()?;
                structure
                    .fields
                    .iter()
                    .map(|field| Some(self.instantiated_type(&applied, &field.ty)?.into_owned()))
                    .collect::<Option<_>>()?
            }
            _ => return None,
        };
        Some((owner, types))
    }

    /// The static function `callee` of a generic type, called for a value of
    /// the applied type `ty`: `Pair::of(5)` for a `Pair<integer>`, as a
    /// variant with a payload is built (`Some(5)`). The impl is for every
    /// `Pair<A>`; one for some of them the checker selects.
    pub(super) fn applied_static(&self, callee: &Expr, ty: &Type) -> Option<SelectedFunction<'a>> {
        let normalized = self.declarations.normalize_type(ty)?;
        let Type::Generic { base, args, .. } = normalized.as_ref() else {
            return None;
        };
        let Expr::Path(path) = callee else {
            return None;
        };
        let [.., owner, name] = path.segments.as_slice() else {
            return None;
        };
        let owner = self.resolved().resolved(owner.span)?;
        if self.type_id(base, None)? != owner {
            return None;
        }
        let (function, implementation) = self
            .declarations
            .implementations_for(owner)
            .chain(
                self.functions
                    .into_iter()
                    .flat_map(|index| index.implementations_for(owner)),
            )
            .filter(|implementation| {
                implementation.trait_.is_none() && !implementation.has_specialized_receiver()
            })
            .find_map(|implementation| {
                let function = implementation.items.iter().find_map(|item| match item {
                    ImplItem::Fn(function) if function.name.text == name.text => Some(function),
                    _ => None,
                })?;
                Some((function, implementation))
            })?;
        if !function.generics.params.is_empty() || function.params.iter().any(|p| p.is_self) {
            return None;
        }
        let applied = self
            .declarations
            .arguments(&implementation.params, args)
            .ok()?
            .into_owned();
        Some(SelectedFunction {
            function,
            implementation: Some(implementation),
            applied: Some(applied),
        })
    }

    pub(super) fn derived_base(&self, owner: DefId) -> Option<&'a Type> {
        let structure = self.structure(owner)?;
        if !structure.params.params.is_empty() || !structure.fields.is_empty() {
            return None;
        }
        let base = structure.base.as_ref()?;
        let named = self.declarations.scalar_type_id(base).is_some();
        (named || self.vector_family_index(base).is_some()).then_some(base)
    }

    /// The newtype `ty` is of an array, and that array's type with its
    /// arguments bound: `[[unsigned<8>; 2]; 3]` for a `Matrix<unsigned<8>, 3, 2>`.
    pub(super) fn array_newtype(
        &self,
        ty: &Type,
        receiver: Option<DefId>,
    ) -> Option<(DefId, Type)> {
        let normalized = self.declarations.normalize_type(ty)?;
        let (owner, args) = match normalized.as_ref() {
            Type::Generic { base, args, .. } => (self.type_id(base, receiver)?, args.as_slice()),
            Type::Path(_) => (self.type_id(&normalized, receiver)?, &[][..]),
            _ => return None,
        };
        let structure = self.structure(owner).filter(|s| s.base.is_none())?;
        // Its position `0` is the array.
        let base = match structure.fields.as_slice() {
            [field] if field.name.text == "0" => &field.ty,
            _ => return None,
        };
        let applied = self.declarations.arguments(&structure.params, args).ok()?;
        let base = self.instantiated_type(&applied, base)?.into_owned();
        let array = matches!(
            self.normalized_type(&base)?.as_ref(),
            Type::Indexed { vector: false, .. }
        );
        array.then_some((owner, base))
    }

    /// The argument of a construction of the newtype `owner`, `P([2, 3])` or
    /// `Matrix<unsigned<8>, 2, 2>([[1, 2], [3, 4]])`.
    pub(super) fn constructor_argument<'e>(
        &self,
        expression: &'e Expr,
        owner: DefId,
    ) -> Option<&'e Expr> {
        let Expr::Call { callee, args, .. } = expression else {
            return None;
        };
        let mut head = callee.as_ref();
        while let Expr::Index { base, .. } = head {
            head = base;
        }
        let Expr::Path(path) = head else {
            return None;
        };
        let constructs = self.type_id(&Type::Path(path.clone()), None) == Some(owner);
        match args.as_slice() {
            [argument] if constructs => Some(argument),
            _ => None,
        }
    }

    pub(super) fn nominal_constructor(
        &self,
        callee: &Expr,
        receiver: Option<DefId>,
    ) -> Option<DefId> {
        let Expr::Path(path) = callee else {
            return None;
        };
        let owner = self.type_id(&Type::Path(path.clone()), receiver)?;
        if let Some(structure) = self.structure(owner) {
            structure.params.params.is_empty().then_some(owner)
        } else {
            (self.resolved().kind_of(owner) == Some(DefKind::Enum)).then_some(owner)
        }
    }

    pub(super) fn derives_from(&self, mut descendant: DefId, ancestor: DefId) -> bool {
        let mut seen = HashSet::new();
        while seen.insert(descendant) {
            if descendant == ancestor {
                return true;
            }
            let Some(parent) = self
                .derived_base(descendant)
                .and_then(|base| self.type_id(base, None))
                .or_else(|| self.declarations.enum_base(descendant))
                .or_else(|| self.functions.and_then(|index| index.enum_base(descendant)))
            else {
                return false;
            };
            descendant = parent;
        }
        false
    }

    fn enum_conversion(&self, target: DefId, value: &Value) -> Option<Value> {
        let owner = value.enum_owner()?;
        if !self.is_enum(target)
            || !(self.derives_from(target, owner) || self.derives_from(owner, target))
        {
            return None;
        }
        let variant = match value {
            Value::Variant { variant, .. } => *variant,
            Value::Enum { discriminant, .. } => {
                let enums = self.enums?;
                let mut matching = enums.members(owner)?.iter().filter_map(|(variant, _)| {
                    (enums.value(owner, *variant) == Some(*discriminant)).then_some(*variant)
                });
                let variant = matching.next()?;
                if matching.next().is_some() {
                    return None;
                }
                variant
            }
            _ => return None,
        };
        let name = &self.resolved().def(variant)?.name;
        if self.resolved().enum_variant(owner, name) != Some(variant) {
            return None;
        }
        let variant = self.resolved().enum_variant(target, name)?;
        match value {
            Value::Variant { .. } => Some(Value::Variant {
                owner: target,
                variant,
            }),
            Value::Enum { .. } => Some(Value::Enum {
                owner: target,
                discriminant: self.enums?.value(target, variant)?,
            }),
            _ => None,
        }
    }

    pub(crate) fn project_derived<'v>(
        &self,
        mut value: &'v Value,
        target: DefId,
    ) -> Option<Cow<'v, Value>> {
        let original = self.value_type(value)?;
        if original != target
            && !(self.derives_from(original, target) || self.derives_from(target, original))
        {
            return None;
        }
        loop {
            if self.value_type(value) == Some(target) {
                return Some(Cow::Borrowed(value));
            }
            if self.is_enum(target) && value.enum_owner().is_some() {
                return self.enum_conversion(target, value).map(Cow::Owned);
            }
            let Value::Record { owner, fields } = value else {
                return None;
            };
            let declared = self.type_id(self.derived_base(*owner)?, None)?;
            let [base] = fields.as_ref() else {
                return None;
            };
            if self.value_type(base) != Some(declared) {
                return None;
            }
            value = base;
        }
    }

    pub(super) fn bind_value(
        &self,
        ty: &Type,
        value: Value,
        receiver: Option<DefId>,
        literal: bool,
    ) -> Option<Value> {
        let id = self.type_id(ty, receiver)?;
        if Some(id) == self.resolved().builtin("integer") {
            let Value::Integer(value) = value else {
                return None;
            };
            let fits =
                i64::try_from(value).is_ok() || self.timeline && u64::try_from(value).is_ok();
            return fits.then_some(Value::Integer(value));
        }
        if self.value_type(&value) == Some(id) {
            return Some(value);
        }
        if literal {
            if let Value::Integer(value) = value {
                if Some(id) == self.resolved().builtin("natural") {
                    return u64::try_from(value).ok().map(Value::Natural);
                }
                if Some(id) == self.resolved().builtin("real") {
                    return Some(Value::Real(value as f64));
                }
            }
        }
        None
    }

    /// The number a ranged type holds: `integer` for `integer<1..10>`, whose
    /// range limits its values.
    pub(super) fn ranged_base(&self, ty: &Type) -> Option<Type> {
        let normalized = self.normalized_type(ty)?;
        let Type::Generic { base, .. } = normalized.as_ref() else {
            return None;
        };
        let id = self.type_id(base, None)?;
        (["integer", "natural", "real"].iter())
            .any(|name| self.primitive_id(name) == Some(id))
            .then(|| base.as_ref().clone())
    }

    pub(super) fn normalized_type<'t>(&self, ty: &'t Type) -> Option<std::borrow::Cow<'t, Type>>
    where
        'a: 't,
    {
        self.declarations.normalize_type(ty)
    }

    pub(super) fn instantiated_type<'t>(
        &self,
        arguments: &AppliedArguments<'_>,
        ty: &'t Type,
    ) -> Option<std::borrow::Cow<'t, Type>>
    where
        'a: 't,
    {
        self.declarations.instantiate_type(arguments, ty)
    }

    pub(super) fn selected_impl_function(
        &self,
        function: &'a FnDecl,
        implementation: &'a crate::syntax::ast::ImplDecl,
    ) -> Option<SelectedFunction<'a>> {
        let declaration = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved().resolved(path.span))
            .and_then(|owner| {
                self.declarations
                    .trait_decl(owner)
                    .or_else(|| self.functions?.trait_decl(owner))
            });
        let own = implementation.items.iter().any(
            |item| matches!(item, ImplItem::Fn(candidate) if std::ptr::eq(candidate, function)),
        );
        let default = declaration.is_some_and(|declaration| {
            declaration
                .items
                .iter()
                .any(|candidate| std::ptr::eq(candidate, function))
        });
        if !own && !default {
            return None;
        }
        let applied = declaration
            .map(|declaration| {
                self.declarations
                    .arguments(&declaration.params, &implementation.trait_args)
            })
            .transpose()
            .ok()?;
        Some(SelectedFunction {
            function,
            implementation: Some(implementation),
            applied,
        })
    }

    pub(super) fn structure(&self, owner: DefId) -> Option<&'a StructDecl> {
        self.declarations
            .structure(owner)
            .or_else(|| self.functions?.structure(owner))
    }

    pub(super) fn value_type(&self, value: &Value) -> Option<DefId> {
        match value {
            Value::Integer(_) | Value::Wide(_) => self.resolved().builtin("integer"),
            Value::Natural(_) => self.resolved().builtin("natural"),
            Value::Real(_) => self.resolved().builtin("real"),
            Value::Character(_) => self.resolved().builtin("Char"),
            Value::Enum { owner, .. }
            | Value::Variant { owner, .. }
            | Value::Record { owner, .. } => Some(*owner),
            Value::Array { .. } | Value::Tuple(_) => None,
        }
    }

    pub(super) fn primitive_id(&self, name: &str) -> Option<DefId> {
        self.resolved().builtin(name)
    }

    pub(crate) fn default_target(&self, callee: &Expr, type_args: &[GenericArg]) -> Option<Type> {
        if let Expr::Tuple { elems, span } = callee {
            if !type_args.is_empty() {
                return None;
            }
            return Some(Type::Tuple {
                elems: elems
                    .iter()
                    .map(|element| self.default_target(element, &[]))
                    .collect::<Option<_>>()?,
                span: *span,
            });
        }
        let mut root = callee;
        while let Expr::Index { base, .. } = root {
            root = base;
        }
        let Expr::Path(path) = root else {
            return None;
        };
        let explicit = matches!(callee, Expr::Path(_))
            && path.segments.last()?.text == "default"
            && path.segments.len() > 1;
        let function = explicit
            .then(|| {
                self.declarations
                    .function_path(path)
                    .or_else(|| self.functions?.function_path(path))
            })
            .flatten();
        let path = if explicit {
            let qualifier = &path.segments[path.segments.len() - 2];
            Path {
                segments: path.segments[..path.segments.len() - 1].to_vec(),
                span: qualifier.span,
            }
        } else {
            path.clone()
        };
        let owner = self.resolved().resolved(path.span)?;
        let definition = self.resolved().def(owner)?;
        let type_owner = matches!(
            definition.kind,
            DefKind::Builtin | DefKind::Struct | DefKind::Enum | DefKind::TypeAlias
        ) || (definition.kind == DefKind::Local
            && definition.span.is_none()
            && definition.name == "Self");
        if !type_owner {
            return None;
        }
        if let Some(function) = function {
            let target = self.type_id(&Type::Path(path.clone()), None)?;
            let selected = self.default_function(target).ok()??;
            if !std::ptr::eq(function, selected.function) {
                return None;
            }
        }
        let ty = if explicit {
            Type::Path(path)
        } else {
            crate::syntax::ast::type_from_expr(callee)?
        };
        Some(if type_args.is_empty() {
            ty
        } else {
            Type::Generic {
                base: Box::new(ty),
                args: type_args.to_vec(),
                span: crate::syntax::ast::expr_span(callee),
            }
        })
    }

    pub(super) fn first_variant(&self, owner: DefId) -> Option<Value> {
        let variant = self
            .declarations
            .enum_variants(owner)
            .or_else(|| self.functions?.enum_variants(owner))?
            .first()?
            .0;
        Some(Value::Variant { owner, variant })
    }

    pub(crate) fn default_function(
        &self,
        target: DefId,
    ) -> Result<Option<SelectedFunction<'a>>, Reason> {
        let mut selected: Option<SelectedFunction<'a>> = None;
        for implementation in self.declarations.implementations_for(target).chain(
            self.functions
                .into_iter()
                .flat_map(|index| index.implementations_for(target)),
        ) {
            if implementation
                .trait_
                .as_ref()
                .and_then(|path| self.resolved().resolved(path.span))
                .and_then(|owner| self.resolved().lang_of(owner))
                != Some("default")
            {
                continue;
            }
            if !implementation.params.params.is_empty() {
                return Err(Reason::Unsupported);
            }
            let function = implementation
                .items
                .iter()
                .find_map(|item| match item {
                    ImplItem::Fn(function) if function.name.text == "default" => Some(function),
                    _ => None,
                })
                .or_else(|| {
                    let owner = self
                        .resolved()
                        .resolved(implementation.trait_.as_ref()?.span)?;
                    self.declarations
                        .trait_decl(owner)
                        .or_else(|| self.functions?.trait_decl(owner))?
                        .items
                        .iter()
                        .find(|function| function.name.text == "default")
                })
                .ok_or(Reason::Unsupported)?;
            if function.body.is_none()
                || !function.params.is_empty()
                || !function.generics.params.is_empty()
                || function
                    .ret
                    .as_ref()
                    .and_then(|ty| self.type_id(ty, Some(target)))
                    != Some(target)
            {
                return Err(Reason::Unsupported);
            }
            let candidate = self
                .selected_impl_function(function, implementation)
                .ok_or(Reason::Unsupported)?;
            if selected.as_ref().is_some_and(|previous| {
                !std::ptr::eq(previous.function, function)
                    || previous
                        .implementation
                        .is_none_or(|previous| !std::ptr::eq(previous, implementation))
            }) {
                return Err(Reason::Unsupported);
            }
            selected = Some(candidate);
        }
        Ok(selected)
    }

    /// The `suffix` function of the one `impl Suffix<"symbol", _>`, by the
    /// trait's lang role: `10ns` is `time`'s. `None` when none or several
    /// declare the symbol.
    pub(super) fn suffix_function(&self, symbol: &str) -> Option<SelectedFunction<'a>> {
        let mut seen = HashSet::new();
        let mut found = None;
        for implementation in self.declarations.implementations().chain(
            self.functions
                .into_iter()
                .flat_map(|functions| functions.implementations()),
        ) {
            if !seen.insert(std::ptr::from_ref(implementation))
                || implementation
                    .trait_
                    .as_ref()
                    .and_then(|path| self.resolved().resolved(path.span))
                    .and_then(|id| self.resolved().lang_of(id))
                    != Some("suffix")
                || !matches!(implementation.trait_args.first(),
                    Some(GenericArg::Positional(Expr::StrLit { text, .. })) if text == symbol)
            {
                continue;
            }
            let function = implementation.items.iter().find_map(|item| match item {
                ImplItem::Fn(function) if function.name.text == "suffix" => Some(function),
                _ => None,
            })?;
            if found.is_some() {
                return None;
            }
            found = Some(self.selected_impl_function(function, implementation)?);
        }
        found
    }

    pub(crate) fn binding(&self, path: &Path) -> Option<Binding<'a>> {
        if let Some(constant) = self.declarations.constant_path(path).or_else(|| {
            self.functions
                .and_then(|functions| functions.constant_path(path))
        }) {
            // A packed word (`MASK: unsigned<64> = 1 << 63`) is evaluated at
            // its declared width by the interpreter, like any typed constant.
            // So is a vector family's bit pattern (`Word<4> = "10XZ"`), and a
            // table of them (`[Word<4>; 2] = ["1010", "X01Z"]`).
            let folds = self.supported_constant(&constant.ty)
                || (self.packed_word_index(&constant.ty).is_some()
                    && self.closed_word(&constant.value, true, &mut HashSet::new()))
                || (self.family_elements(&constant.ty)
                    && self.written_bits(&constant.ty, &constant.value));
            if !folds {
                return None;
            }
            return Some(Binding::TypedExpression {
                value: &constant.value,
                ty: &constant.ty,
            });
        }
        let (owner, variant) = self.declarations.enum_variant(path)?;
        Some(Binding::Value(Value::Variant { owner, variant }))
    }

    /// Whether `ty` is a sized vector family or a table of them, at any depth.
    fn family_elements(&self, ty: &Type) -> bool {
        self.vector_family_index(ty).is_some()
            || self
                .declarations
                .normalize_type(ty)
                .is_some_and(|normalized| match normalized.as_ref() {
                    Type::Indexed {
                        base,
                        vector: false,
                        ..
                    } => self.family_elements(base),
                    _ => false,
                })
    }

    /// A constant's type the interpreter folds: a supported type, or an
    /// array or tuple holding sized packed words (`[unsigned<8>; 4]`). A
    /// packed scalar itself folds only from a closed initializer.
    fn supported_constant(&self, ty: &Type) -> bool {
        let Some(normalized) = self.declarations.normalize_type(ty) else {
            return false;
        };
        match normalized.as_ref() {
            Type::Indexed { base, .. } if self.packed_word_index(ty).is_none() => {
                self.packed_word_index(base)
                    .is_some_and(|(index, _)| index.is_some())
                    || self.supported_constant(base)
            }
            Type::Tuple { elems, .. } => elems.iter().all(|ty| {
                self.packed_word_index(ty)
                    .is_some_and(|(index, _)| index.is_some())
                    || self.supported_constant(ty)
            }),
            _ => self.supported(ty, None),
        }
    }

    /// The width index of a registered integer word and whether it is two's
    /// complement: `unsigned<8>` stores the low bits of an unsigned number,
    /// `signed<8>` of a signed one, by their lang roles. `(None, _)` is
    /// unsized.
    pub(super) fn packed_word_index(&self, ty: &Type) -> Option<(Option<Expr>, bool)> {
        let normalized = self.declarations.normalize_type(ty)?;
        let Type::Indexed {
            base,
            index,
            vector: true,
            ..
        } = normalized.as_ref()
        else {
            return None;
        };
        let family = self.declarations.scalar_type_id(base)?;
        let (rung, signed) = crate::types::numeric_rung(self.resolved(), family)?;
        (rung == 1).then(|| (index.as_deref().cloned(), signed))
    }

    /// A sized vector family type, any `DeclarationIndex::vector_family`
    /// (`Word<4>` of `#[vector] struct Word([Logic])`, `unsigned<8>`): the
    /// family and its width index. Its value is a bit pattern of the
    /// family's element enum (`Interpreter::family_bits`).
    pub(super) fn vector_family_index(&self, ty: &Type) -> Option<(DefId, Expr)> {
        let normalized = self.declarations.normalize_type(ty)?;
        let Type::Indexed {
            base,
            index: Some(index),
            vector: true,
            ..
        } = normalized.as_ref()
        else {
            return None;
        };
        let family = self.declarations.scalar_type_id(base)?;
        self.declarations
            .vector_family(family)
            .then(|| (family, index.as_ref().clone()))
    }

    /// A vector family of a fixed size and its index: `States` of `#[vector]
    /// struct States([State; 3])`, whose own array fixes its labels (`true`),
    /// or a sized `Loose<3>`.
    pub(super) fn sized_family(&self, ty: &Type) -> Option<(DefId, Expr, bool)> {
        if let Some((family, index)) = self.vector_family_index(ty) {
            return Some((family, index, false));
        }
        let normalized = self.declarations.normalize_type(ty)?;
        let family = self.declarations.scalar_type_id(&normalized)?;
        let Some(Type::Indexed {
            index: Some(index), ..
        }) = self.structure(family)?.base.as_ref()
        else {
            return None;
        };
        self.is_vector_family(family)
            .then(|| (family, index.as_ref().clone(), true))
    }

    /// The type of a vector family's elements, as its base writes it.
    pub(super) fn family_element_type(&self, family: DefId) -> Option<Type> {
        let base = self.structure(family)?.base.as_ref()?;
        match self.declarations.array_representation(base)?.as_ref() {
            Type::Indexed { base, .. } => Some(base.as_ref().clone()),
            _ => None,
        }
    }

    /// The element enum of a vector family: `Logic` of `struct Word([Logic])`.
    pub(super) fn family_element(&self, family: DefId) -> Option<DefId> {
        let base = self.structure(family)?.base.as_ref()?;
        let representation = self.declarations.array_representation(base)?;
        let Type::Indexed { base: element, .. } = representation.as_ref() else {
            return None;
        };
        self.enum_type(element, None)
    }

    /// Whether `family` is a vector family, whose `==` without an `Eq` impl
    /// is the kernel's element-wise equality.
    pub(super) fn is_vector_family(&self, family: DefId) -> bool {
        self.declarations.vector_family(family)
    }

    /// An element of a bit pattern as its character: `'X'` of `Logic`.
    pub(crate) fn element_character(&self, value: &Value) -> Option<char> {
        let Value::Variant { variant, .. } = value else {
            return None;
        };
        let name = &self.resolved().def(*variant)?.name;
        let mut characters = name.strip_prefix('\'')?.strip_suffix('\'')?.chars();
        let character = characters.next()?;
        characters.next().is_none().then_some(character)
    }

    /// Whether a vector family's initializer is a bit pattern the
    /// interpreter builds: a string or bit-string literal, a family
    /// constructor on a literal (`Word<4>(10)`, `Word<8>("10XZ")`), or
    /// another such constant.
    pub(super) fn bits_literal(&self, expression: &Expr, active: &mut HashSet<DefId>) -> bool {
        match expression {
            Expr::StrLit { .. } | Expr::BitStrLit { .. } => true,
            // Of one character, or a constant bit.
            Expr::Repeat { .. } => true,
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                let Some(family) = self
                    .family_constructor(callee, type_args)
                    .and_then(|ty| self.vector_family_index(&ty))
                    .map(|(family, _)| family)
                else {
                    return false;
                };
                // A number is the family's raw bits only without a `From`
                // impl for it: `ufixed<8, 4>(3)` is 3.0, not 3 steps (#706).
                matches!(args.as_slice(), [argument] if bits_argument(argument))
                    && (matches!(
                        args.as_slice(),
                        [Expr::StrLit { .. } | Expr::BitStrLit { .. }]
                    ) || matches!(
                        self.conversion_function(family, &Value::Integer(0)),
                        Ok(None)
                    ))
            }
            Expr::Path(path) => {
                let Some(owner) = self.resolved().resolved(path.span) else {
                    return false;
                };
                let Some(constant) = self
                    .declarations
                    .constant(owner)
                    .or_else(|| self.functions?.constant(owner))
                else {
                    return false;
                };
                if self.vector_family_index(&constant.ty).is_none() || !active.insert(owner) {
                    return false;
                }
                let closed = self.written_bits_in(&constant.ty, &constant.value, active);
                active.remove(&owner);
                closed
            }
            // A concatenation of such patterns and of packed words' numbers
            // (`{ U, "1X" }`), each part at its own width.
            Expr::Concat { parts, .. } => parts.iter().all(|part| {
                let mut part = part;
                let declared = |value: &Expr| self.declared_type(value).cloned();
                while let Some(bits) = self.reread_bits(part, &declared) {
                    part = bits;
                }
                let mut root = part;
                while let Expr::Index { base, .. } = root {
                    root = base;
                }
                // The elements of a plain array are values already.
                let plain = (declared(root))
                    .and_then(|ty| self.normalized_type(&ty).map(Cow::into_owned))
                    .is_some_and(|ty| matches!(ty, Type::Indexed { vector: false, .. }));
                plain
                    || matches!(part, Expr::CharLit { .. })
                    || matches!(part, Expr::StrLit { .. } | Expr::BitStrLit { .. })
                    || self.bits_literal(part, active)
                    || self.closed_word(part, true, active)
                    || matches!(part, Expr::Call { callee, type_args, .. }
                        if (self.family_constructor(callee, type_args))
                            .is_some_and(|ty| self.written_bits_in(&ty, part, active)))
            }),
            // A part of a constant whose patterns are all written: `T[1]`
            // of a table, `W[2..1]`, `T[1][2..1]`, a struct's field at any
            // depth (`P.a`, `P.a[2..1]`, `T[1].inner.a[0]`).
            Expr::Index { .. } | Expr::Field { .. } => {
                let mut root = expression;
                while let Expr::Index { base, .. } | Expr::Field { base, .. } = root {
                    root = base;
                }
                let Expr::Path(path) = root else {
                    return false;
                };
                let Some((owner, constant)) =
                    self.resolved().resolved(path.span).and_then(|owner| {
                        let constant = self
                            .declarations
                            .constant(owner)
                            .or_else(|| self.functions?.constant(owner))?;
                        Some((owner, constant))
                    })
                else {
                    return false;
                };
                if !active.insert(owner) {
                    return false;
                }
                let written = self.written_bits_in(&constant.ty, &constant.value, active);
                active.remove(&owner);
                written
            }
            _ => false,
        }
    }

    /// Whether a constant's vector family values are all written bit
    /// patterns, whose evaluated values its consumers read as such.
    pub(crate) fn bits_constant(&self, constant: &ConstDecl) -> bool {
        self.written_bits(&constant.ty, &constant.value)
    }

    /// Whether every vector family value an initializer of type `ty` holds
    /// is a written bit pattern (`bits_literal`), at any depth of struct
    /// and array literals, `if` branches and the constants they name:
    /// `Pair { .a = "10XZ" }` and `["1010", "X01Z"]`. A builtin or enum leaf holds none; any other
    /// leaf (a call building a struct) may hold a converted one (#706).
    pub(crate) fn written_bits(&self, ty: &Type, expression: &Expr) -> bool {
        self.written_bits_in(ty, expression, &mut HashSet::new())
    }

    fn written_bits_in(&self, ty: &Type, expression: &Expr, active: &mut HashSet<DefId>) -> bool {
        // Either branch is the value: `if K > 0 { W } else { V }`.
        if let Expr::IfExpr { then, els, .. } = expression {
            return self.written_bits_in(ty, then, active) && self.written_bits_in(ty, els, active);
        }
        // Its elements, one by one: `States([State::Idle, State::Run])`.
        if let Some((family, ..)) = self.sized_family(ty) {
            if let Some(Expr::Array { .. }) = self.constructor_argument(expression, family) {
                return true;
            }
        }
        if self.vector_family_index(ty).is_some() {
            // A packed word's exact number stays its number, no pattern.
            let mut reread = || {
                let (family, _) = self.vector_family_index(ty)?;
                let argument = self.constructor_argument(expression, family)?;
                // `ufixed<4, 1>([Logic]({ a, b }))`: joined bits.
                if self.array_bits(argument).is_some() {
                    return Some(true);
                }
                let from = self.declared_type(argument)?;
                // The elements of a plain array are values already.
                let written = self.vector_family_index(from).is_none()
                    || self.written_bits_in(from, argument, active);
                Some(self.keeps_bits(ty, from) && written)
            };
            if reread() == Some(true) {
                return true;
            }
            return self.bits_literal(expression, active)
                || (self.packed_word_index(ty).is_some()
                    && self.closed_word(expression, true, active));
        }
        if let Expr::Path(path) = expression {
            let constant = self.resolved().resolved(path.span).and_then(|owner| {
                let constant = self
                    .declarations
                    .constant(owner)
                    .or_else(|| self.functions?.constant(owner))?;
                Some((owner, constant))
            });
            if let Some((owner, constant)) = constant {
                if !active.insert(owner) {
                    return false;
                }
                let written = self.written_bits_in(&constant.ty, &constant.value, active);
                active.remove(&owner);
                return written;
            }
        }
        let Some(normalized) = self.declarations.normalize_type(ty) else {
            return false;
        };
        match (normalized.as_ref(), expression) {
            // A character for each element: `[Logic; 4] = "1X0Z"`.
            (
                Type::Indexed { vector: false, .. },
                Expr::StrLit { .. } | Expr::BitStrLit { .. } | Expr::Concat { .. },
            ) => true,
            (
                Type::Indexed {
                    base,
                    vector: false,
                    ..
                },
                Expr::Array { elems, .. },
            ) => elems
                .iter()
                .all(|element| self.written_bits_in(base, element, active)),
            (
                Type::Indexed {
                    base,
                    vector: false,
                    ..
                },
                Expr::Repeat { value, .. },
            ) => self.written_bits_in(base, value, active),
            (
                _,
                Expr::Construct {
                    args, spread: None, ..
                },
            ) => {
                let Some(structure) = self
                    .declarations
                    .scalar_type_id(&normalized)
                    .and_then(|owner| self.structure(owner))
                else {
                    return false;
                };
                args.iter().enumerate().all(|(position, argument)| {
                    let field = match &argument.field {
                        Some(name) => structure.fields.iter().find(|f| f.name.text == name.text),
                        None => structure.fields.get(position),
                    };
                    match (field, &argument.value) {
                        (Some(field), Some(value)) => {
                            self.written_bits_in(&field.ty, value, active)
                        }
                        _ => false,
                    }
                })
            }
            (Type::Path(path), _) => matches!(
                self.resolved()
                    .resolved(path.span)
                    .and_then(|owner| self.resolved().kind_of(owner)),
                Some(DefKind::Builtin | DefKind::Enum)
            ),
            _ => false,
        }
    }

    /// Whether a packed word's initializer folds to its number.
    pub(super) fn exact_word(&self, expression: &Expr) -> bool {
        self.closed_word(expression, true, &mut HashSet::new())
    }

    /// The sized vector family a constructor builds: `Word<4>(x)` (the
    /// parser's `Word[4]` callee) or `T<4>(x)` with type arguments.
    pub(super) fn family_constructor(
        &self,
        callee: &Expr,
        type_args: &[GenericArg],
    ) -> Option<Type> {
        let ty = match callee {
            Expr::Index { .. } if type_args.is_empty() => {
                crate::syntax::ast::type_from_expr(callee)?
            }
            Expr::Path(path) if !type_args.is_empty() => Type::Generic {
                base: Box::new(Type::Path(path.clone())),
                args: type_args.to_vec(),
                span: path.span,
            },
            _ => return None,
        };
        self.vector_family_index(&ty).map(|_| ty)
    }

    /// The sized packed word a family constructor builds: `unsigned<8>(x)`
    /// (the parser's `unsigned[8]` callee) or `T<8>(x)` with type arguments.
    pub(super) fn word_constructor(&self, callee: &Expr, type_args: &[GenericArg]) -> Option<Type> {
        let ty = self.family_constructor(callee, type_args)?;
        self.packed_word_index(&ty)?.0.is_some().then_some(ty)
    }

    /// Whether the interpreter alone folds this constant: a sized packed
    /// word whose initializer is closed. No stage may fold it another way.
    pub(crate) fn owns_word(&self, constant: &ConstDecl) -> bool {
        self.packed_word_index(&constant.ty)
            .is_some_and(|(index, _)| index.is_some())
            && self.closed_word(&constant.value, false, &mut HashSet::new())
    }

    /// A sized packed word the interpreter reads but does not own: one
    /// built by a call it runs. A stage that folded it, with the
    /// interpreter first, reads its own folded value.
    pub(crate) fn shares_word(&self, constant: &ConstDecl) -> bool {
        self.packed_word_index(&constant.ty)
            .is_some_and(|(index, _)| index.is_some())
            && !self.owns_word(constant)
    }

    /// Whether a packed word's initializer folds at a width: literals,
    /// binary bit strings, operators, parameters and other such words. One
    /// built by a call or holding a metavalue keeps its stage's own fallback.
    /// With `calls`, a call to a function the interpreter runs is closed
    /// too, at its declared result format.
    fn closed_word(&self, expression: &Expr, calls: bool, active: &mut HashSet<DefId>) -> bool {
        match expression {
            Expr::Int { text, .. } => !text.contains('.'),
            Expr::BitStrLit { .. } | Expr::StrLit { .. } => {
                super::aggregates::bit_string_number(expression).is_some()
            }
            Expr::Path(path) => {
                let Some(owner) = self.resolved().resolved(path.span) else {
                    return true;
                };
                let Some(constant) = self
                    .declarations
                    .constant(owner)
                    .or_else(|| self.functions?.constant(owner))
                else {
                    return true;
                };
                if self.packed_word_index(&constant.ty).is_none() {
                    return true;
                }
                if !active.insert(owner) {
                    return false;
                }
                let closed = self.closed_word(&constant.value, calls, active);
                active.remove(&owner);
                closed
            }
            Expr::Unary {
                op: UnOp::Neg | UnOp::Not,
                rhs,
                ..
            } => self.closed_word(rhs, calls, active),
            Expr::Binary { op, lhs, rhs, .. } => {
                !matches!(op, BinOp::Custom { .. })
                    && self.closed_word(lhs, calls, active)
                    && self.closed_word(rhs, calls, active)
            }
            Expr::IfExpr {
                cond, then, els, ..
            } => [cond, then, els]
                .into_iter()
                .all(|part| self.closed_word(part, calls, active)),
            // A family constructor on a literal: the literal's number at the
            // word's format (`unsigned<8>("1010")`, `signed<4>(x"A")`).
            Expr::Call {
                callee,
                type_args,
                args,
                ..
            } if self.word_constructor(callee, type_args).is_some() => {
                matches!(args.as_slice(), [argument] if word_literal(argument))
            }
            Expr::Call { callee, args, .. } if calls && self.function(callee).is_some() => args
                .iter()
                .all(|argument| self.closed_word(argument, calls, active)),
            // An element or field of a constant (`TABLE[1]`, `PAIR.b`).
            Expr::Index { base, index, .. } => {
                self.closed_word(base, calls, active) && self.closed_word(index, calls, active)
            }
            Expr::Field { base, .. } => self.closed_word(base, calls, active),
            _ => false,
        }
    }

    pub(super) fn local_key<'p>(&self, path: &'p Path) -> Option<LocalKey<'p>> {
        self.declarations.local_id(path).map(LocalKey::Definition)
    }

    pub(super) fn parameter_key<'p>(&self, parameter: &'p FnParam) -> Option<LocalKey<'p>> {
        self.declarations
            .parameter_id(parameter)
            .map(LocalKey::Definition)
    }

    pub(super) fn declaration_key<'p>(&self, name: &'p Ident) -> Option<LocalKey<'p>> {
        self.resolved()
            .declared(name.span)
            .filter(|&id| self.resolved().kind_of(id) == Some(DefKind::Local))
            .map(LocalKey::Definition)
    }

    pub(super) fn enum_type(&self, ty: &Type, receiver: Option<DefId>) -> Option<DefId> {
        let id = self.type_id(ty, receiver)?;
        (self.resolved().kind_of(id) == Some(DefKind::Enum)).then_some(id)
    }

    pub(super) fn enum_literal(&self, ch: char, owner: DefId) -> Option<Value> {
        self.named(owner, &format!("'{ch}'"))
    }

    pub(super) fn function(&self, callee: &Expr) -> Option<&'a FnDecl> {
        (self.any_function(callee)).filter(|function| self.supports_function(function))
    }

    /// The function `callee` names, with whatever parameters it has.
    pub(super) fn any_function(&self, callee: &Expr) -> Option<&'a FnDecl> {
        let Expr::Path(path) = callee else {
            return None;
        };
        let function = self.declarations.function_path(path).or_else(|| {
            self.functions
                .and_then(|functions| functions.function_path(path))
        })?;
        // `Tag<integer, 3>::id`: the path names a member several specialized
        // impls share, and only the applied type says which (#949). Not
        // folded here; lowering reads the checker's selection.
        let specialized = self
            .resolved()
            .declared(function.name.span)
            .and_then(|id| self.declarations.impl_method(id))
            .is_some_and(|(_, implementation)| implementation.has_specialized_receiver());
        (!specialized).then_some(function)
    }

    /// The impls for `owner`.
    pub(super) fn implementations(&self, owner: DefId) -> impl Iterator<Item = &'a ImplDecl> + 'i {
        let (declarations, functions) = (self.declarations, self.functions);
        (declarations.implementations_for(owner)).chain(
            functions
                .into_iter()
                .flat_map(move |functions| functions.implementations_for(owner)),
        )
    }

    /// A function the interpreter runs: no generics, and supported or sized
    /// packed-word parameters and result (a packed value keeps its declared
    /// format through every operator), or tables of them, as a constant's.
    pub(crate) fn supports_function(&self, function: &FnDecl) -> bool {
        let supported = |ty: &Type| {
            self.supported_constant(ty)
                || self
                    .packed_word_index(ty)
                    .is_some_and(|(index, _)| index.is_some())
        };
        function.generics.params.is_empty()
            && function.ret.as_ref().is_some_and(supported)
            && function
                .params
                .iter()
                .all(|parameter| !parameter.is_self && parameter.ty.as_ref().is_some_and(supported))
    }

    pub(super) fn method_function(
        &self,
        method: &Ident,
        receiver: &Value,
    ) -> Option<SelectedFunction<'a>> {
        let owner = self.value_type(receiver)?;
        let supported = |selected: &SelectedFunction<'_>| {
            let function = selected.function;
            let supported_type = |ty: &Type| {
                let ty = match &selected.applied {
                    Some(applied) => self.instantiated_type(applied, ty),
                    None => Some(Cow::Borrowed(ty)),
                };
                ty.is_some_and(|ty| self.supported(&ty, Some(owner)))
            };
            function.name.text == method.text
                && function.body.is_some()
                && function.generics.params.is_empty()
                && function
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.is_self)
                && function.ret.as_ref().is_some_and(supported_type)
                && function.params.iter().skip(1).all(|parameter| {
                    !parameter.is_self && parameter.ty.as_ref().is_some_and(supported_type)
                })
        };
        // Inherent methods take priority; distinct matching trait bodies are ambiguous.
        for inherent in [true, false] {
            let mut selected: Option<SelectedFunction<'a>> = None;
            for implementation in self.declarations.implementations_for(owner).chain(
                self.functions
                    .into_iter()
                    .flat_map(|functions| functions.implementations_for(owner)),
            ) {
                if implementation.trait_.is_none() != inherent {
                    continue;
                }
                let explicit = implementation.items.iter().find_map(|item| match item {
                    ImplItem::Fn(function) if function.name.text == method.text => Some(function),
                    _ => None,
                });
                let candidate = explicit
                    .or_else(|| {
                        let trait_id = self
                            .resolved()
                            .resolved(implementation.trait_.as_ref()?.span)?;
                        let declaration = self.declarations.trait_decl(trait_id).or_else(|| {
                            self.functions
                                .and_then(|functions| functions.trait_decl(trait_id))
                        })?;
                        declaration
                            .items
                            .iter()
                            .find(|function| function.name.text == method.text)
                    })
                    .and_then(|function| self.selected_impl_function(function, implementation))
                    .filter(supported);
                if let Some(candidate) = candidate {
                    if selected.as_ref().is_some_and(|previous| {
                        !std::ptr::eq(previous.function, candidate.function)
                            || previous
                                .implementation
                                .zip(candidate.implementation)
                                .is_none_or(|(previous, candidate)| {
                                    !std::ptr::eq(previous, candidate)
                                })
                    }) {
                        return None;
                    }
                    selected = Some(candidate);
                }
            }
            if selected.is_some() {
                return selected;
            }
        }
        None
    }

    fn constructor(&self, callee: &Expr) -> Option<&'static str> {
        let Expr::Path(path) = callee else {
            return None;
        };
        let id = self
            .declarations
            .scalar_type_id(&Type::Path(path.clone()))?;
        if Some(id) == self.resolved().builtin("integer") {
            Some("integer")
        } else if Some(id) == self.resolved().builtin("natural") {
            Some("natural")
        } else if Some(id) == self.resolved().builtin("real") {
            Some("real")
        } else if Some(id) == self.resolved().builtin("Char") {
            Some("Char")
        } else {
            None
        }
    }

    pub(super) fn transparent_conversion(&self, callee: &Expr) -> bool {
        self.constructor(callee).is_some()
    }

    pub(super) fn convert_value(&self, callee: &Expr, value: Value) -> Option<Value> {
        let value = if matches!(value, Value::Record { .. }) {
            let target = self.resolved().builtin(self.constructor(callee)?)?;
            self.project_derived(&value, target)?.into_owned()
        } else {
            value
        };
        match (self.constructor(callee)?, value) {
            ("integer", Value::Integer(value)) => i64::try_from(value)
                .ok()
                .map(|value| Value::Integer(i128::from(value))),
            ("integer", Value::Natural(value)) => i64::try_from(value)
                .ok()
                .map(|value| Value::Integer(i128::from(value))),
            // The nearest integer, a half away from zero, as VHDL's
            // `integer(r)` and as the compiled conversion.
            ("integer", Value::Real(value))
                if (i64::MIN as f64..-(i64::MIN as f64)).contains(&value.round()) =>
            {
                Some(Value::Integer(i128::from(value.round() as i64)))
            }
            ("integer", Value::Character(ch)) => Some(Value::Integer(i128::from(ch as u32))),
            ("integer", Value::Enum { discriminant, .. }) => {
                Some(Value::Integer(i128::from(discriminant as i64)))
            }
            ("integer", Value::Variant { owner, variant }) => Some(Value::Integer(i128::from(
                self.enums?.value(owner, variant)? as i64,
            ))),
            ("Char", value @ Value::Character(_)) => Some(value),
            ("Char", Value::Integer(value)) => {
                char::from_u32(u32::try_from(value).ok()?).map(Value::Character)
            }
            ("natural", value @ Value::Natural(_)) | ("real", value @ Value::Real(_)) => {
                Some(value)
            }
            ("natural", Value::Integer(value)) => i64::try_from(value)
                .ok()
                .and_then(|value| u64::try_from(value).ok())
                .map(Value::Natural),
            ("natural", Value::Real(value)) if (0.0..u64::MAX as f64).contains(&value.round()) => {
                Some(Value::Natural(value.round() as u64))
            }
            ("real", Value::Integer(value)) => i64::try_from(value)
                .ok()
                .map(|value| Value::Real(value as f64)),
            ("real", Value::Natural(value)) => Some(Value::Real(value as f64)),
            _ => None,
        }
    }

    fn signature_matches(
        &self,
        function: &FnDecl,
        owner: DefId,
        values: &[&Value],
        arguments: Option<&AppliedArguments<'_>>,
    ) -> bool {
        let type_id = |ty: &Type| {
            let ty = match arguments {
                Some(arguments) => self.declarations.instantiate_type(arguments, ty)?,
                None => std::borrow::Cow::Borrowed(ty),
            };
            self.type_id(&ty, Some(owner))
        };
        function.generics.params.is_empty()
            && function.body.is_some()
            && function.params.len() == values.len()
            && function
                .params
                .first()
                .is_some_and(|parameter| parameter.is_self)
            && function
                .ret
                .as_ref()
                .and_then(type_id)
                .is_some_and(|id| self.supported_scalar(id))
            && function
                .params
                .iter()
                .zip(values)
                .all(|(parameter, value)| {
                    parameter.is_self
                        || parameter.ty.as_ref().and_then(type_id) == self.value_type(value)
                })
    }

    /// Whether the conversion of a `from` to a `ty`, two vector types, keeps
    /// its bits: it converts no number and runs no `From` of the program's own.
    /// A fixed-point format is taken to have no fraction beside a whole number.
    pub(super) fn keeps_bits(&self, ty: &Type, from: &Type) -> bool {
        let family = |ty: &Type| self.vector_family_index(ty).map(|(family, _)| family);
        let numeric = |family| crate::types::numeric_rung(self.resolved(), family);
        match (family(ty), family(from)) {
            (Some(to), Some(from)) => match (numeric(to), numeric(from)) {
                (Some((1, _)), Some((1, _))) => true,
                (Some((to, one)), Some((from, other))) => to + from == 3 && one == other,
                _ => to != from && !self.converts_family(to, from),
            },
            (Some(to), None) => numeric(to).is_some(),
            (None, _) => false,
        }
    }

    /// The bits that `[Logic]({ a, b })` or `[Logic]("0Z")` makes an array of.
    pub(super) fn array_bits<'e>(&self, expression: &'e Expr) -> Option<&'e Expr> {
        match expression {
            Expr::Call { callee, args, .. } => match (callee.as_ref(), args.as_slice()) {
                (Expr::Array { .. }, [bits @ (Expr::Concat { .. } | Expr::StrLit { .. })]) => {
                    Some(bits)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The vector a conversion without a length keeps the bits of:
    /// `unsigned(v)`, `unsigned("01")`, `[Logic](b)`. `declared` gives the type
    /// a value is declared with.
    pub(super) fn reread_bits<'e>(
        &self,
        expression: &'e Expr,
        declared: &dyn Fn(&Expr) -> Option<Type>,
    ) -> Option<&'e Expr> {
        let Expr::Call {
            callee,
            args,
            type_args,
            ..
        } = expression
        else {
            return None;
        };
        let [argument] = args.as_slice() else {
            return None;
        };
        let to_array = match callee.as_ref() {
            Expr::Array { .. } => true,
            Expr::Index { .. } => matches!(
                crate::syntax::ast::type_from_expr(callee)?,
                Type::Indexed { vector: false, .. }
            )
            .then_some(true)?,
            Expr::Path(path) if type_args.is_empty() => {
                let family = self.type_id(&Type::Path(path.clone()), None)?;
                crate::types::numeric_rung(self.resolved(), family)
                    .filter(|(rung, _)| *rung == 1)?;
                false
            }
            _ => return None,
        };
        if matches!(
            argument,
            Expr::StrLit { .. } | Expr::BitStrLit { .. } | Expr::Concat { .. }
        ) || self.reread_bits(argument, declared).is_some()
        {
            return Some(argument);
        }
        let mut root = argument;
        while let Expr::Index { base, index, .. } = root {
            if !matches!(
                index.as_ref(),
                Expr::Range { .. } | Expr::PartialRange { .. }
            ) {
                return None;
            }
            root = base;
        }
        let from = &declared(root)?;
        let whole = match self.vector_family_index(from) {
            Some((family, _)) => {
                to_array
                    || crate::types::numeric_rung(self.resolved(), family)
                        .is_some_and(|(rung, _)| rung == 1)
            }
            None => matches!(
                self.normalized_type(from)?.as_ref(),
                Type::Indexed { vector: false, .. }
            ),
        };
        whole.then_some(argument)
    }

    /// Whether a `From` makes a `target` of a value of the family `from`.
    fn converts_family(&self, target: DefId, from: DefId) -> bool {
        let functions = self.functions.into_iter();
        (self.declarations.implementations_for(target))
            .chain(functions.flat_map(|index| index.implementations_for(target)))
            .any(|implementation| {
                let conversion = (implementation.trait_.as_ref())
                    .and_then(|path| self.resolved().resolved(path.span))
                    .and_then(|id| self.resolved().lang_of(id));
                conversion == Some("from")
                    && (implementation.trait_args.first())
                        .and_then(|argument| argument.as_type())
                        .is_some_and(|ty| self.type_id(&ty, Some(target)) == Some(from))
            })
    }

    pub(super) fn conversion_function(
        &self,
        target: DefId,
        value: &Value,
    ) -> Result<Option<SelectedFunction<'a>>, Reason> {
        let Some(trait_id) = self.resolved().lang("from") else {
            return Ok(None);
        };
        let input = self.value_type(value).ok_or(Reason::Unsupported)?;
        let mut selected: Option<SelectedFunction<'a>> = None;
        for implementation in self.declarations.implementations_for(target).chain(
            self.functions
                .into_iter()
                .flat_map(|index| index.implementations_for(target)),
        ) {
            if implementation
                .trait_
                .as_ref()
                .and_then(|path| self.resolved().resolved(path.span))
                .and_then(|id| self.resolved().lang_of(id))
                != Some("from")
            {
                continue;
            }
            let argument = implementation
                .trait_args
                .first()
                .and_then(|arg| arg.as_type())
                .ok_or(Reason::Unsupported)?;
            let source = self
                .type_id(&argument, Some(target))
                .ok_or(Reason::Unsupported)?;
            if !matches!(
                self.resolved().kind_of(source),
                Some(DefKind::Builtin | DefKind::Enum | DefKind::Struct)
            ) {
                return Err(Reason::Unsupported);
            }
            if source != input {
                continue;
            }
            if !implementation.params.params.is_empty() {
                return Err(Reason::Unsupported);
            }
            let declaration = self
                .declarations
                .trait_decl(trait_id)
                .or_else(|| self.functions.and_then(|index| index.trait_decl(trait_id)))
                .ok_or(Reason::Unsupported)?;
            let arguments = self
                .declarations
                .arguments(&declaration.params, &implementation.trait_args)
                .map_err(|_| Reason::Unsupported)?;
            let function = implementation
                .items
                .iter()
                .find_map(|item| match item {
                    ImplItem::Fn(function) if function.name.text == "from" => Some(function),
                    _ => None,
                })
                .or_else(|| {
                    declaration
                        .items
                        .iter()
                        .find(|function| function.name.text == "from")
                })
                .ok_or(Reason::Unsupported)?;
            let type_id = |ty: &Type| {
                let ty = self.instantiated_type(&arguments, ty)?;
                self.type_id(&ty, Some(target))
            };
            if !function.generics.params.is_empty()
                || function.params.len() != 1
                || function.params[0].is_self
                || function.params[0].ty.as_ref().and_then(type_id) != Some(input)
                || function.ret.as_ref().and_then(type_id) != Some(target)
            {
                return Err(Reason::Unsupported);
            }
            if selected.as_ref().is_some_and(|previous| {
                !std::ptr::eq(previous.function, function)
                    || previous
                        .implementation
                        .is_none_or(|previous| !std::ptr::eq(previous, implementation))
            }) {
                return Err(Reason::Unsupported);
            }
            selected = Some(SelectedFunction {
                function,
                implementation: Some(implementation),
                applied: Some(arguments),
            });
        }
        Ok(selected)
    }

    fn hook(
        &self,
        role: &str,
        method: &str,
        values: &[&Value],
        symbol: Option<&str>,
    ) -> Option<SelectedFunction<'a>> {
        let owner = self.value_type(values.first()?)?;
        let trait_id = self.resolved().lang(role)?;
        let mut selected: Option<SelectedFunction<'a>> = None;
        for implementation in self.declarations.implementations_for(owner).chain(
            self.functions
                .into_iter()
                .flat_map(|functions| functions.implementations_for(owner)),
        ) {
            if implementation
                .trait_
                .as_ref()
                .and_then(|path| self.resolved().resolved(path.span))
                .and_then(|id| self.resolved().lang_of(id))
                != Some(role)
            {
                continue;
            }
            if let Some(symbol) = symbol {
                if !matches!(implementation.trait_args.first(),
                    Some(crate::syntax::ast::GenericArg::Positional(Expr::StrLit { text, .. })) if text == symbol)
                {
                    continue;
                }
            }
            let explicit = implementation.items.iter().find_map(|item| match item {
                ImplItem::Fn(function) if function.name.text == method => Some(function),
                _ => None,
            });
            let candidate = if let Some(function) = explicit {
                self.signature_matches(function, owner, values, None)
                    .then_some(SelectedFunction {
                        function,
                        implementation: Some(implementation),
                        applied: None,
                    })
            } else {
                let declaration = self.declarations.trait_decl(trait_id).or_else(|| {
                    self.functions
                        .and_then(|functions| functions.trait_decl(trait_id))
                })?;
                let arguments = self
                    .declarations
                    .arguments(&declaration.params, &implementation.trait_args)
                    .ok()?;
                declaration
                    .items
                    .iter()
                    .find(|function| {
                        function.name.text == method
                            && self.signature_matches(function, owner, values, Some(&arguments))
                    })
                    .map(|function| SelectedFunction {
                        function,
                        implementation: Some(implementation),
                        applied: Some(arguments),
                    })
            };
            if let Some(function) = candidate {
                if selected.as_ref().is_some_and(|previous| {
                    !std::ptr::eq(previous.function, function.function)
                        || previous
                            .implementation
                            .is_none_or(|previous| !std::ptr::eq(previous, implementation))
                }) {
                    return None;
                }
                selected = Some(function);
            }
        }
        selected
    }

    pub(super) fn operator_function(
        &self,
        expression: &Expr,
        left: &Value,
        right: Option<&Value>,
    ) -> Option<SelectedFunction<'a>> {
        let (role, method, symbol) = match expression {
            Expr::Unary { op: UnOp::Not, .. } => ("not", "not", None),
            Expr::Unary { op: UnOp::Neg, .. } => ("neg", "neg", None),
            Expr::Unary {
                op: UnOp::Custom { symbol, .. },
                ..
            } => ("unary_operator", "apply", Some(symbol.as_str())),
            Expr::Binary { op, .. } => return self.binary_function(op, left, right?),
            _ => return None,
        };
        self.hook(role, method, &[left], symbol)
    }

    /// Whether `ty`, a newtype over a packed word, has an operator `op` of
    /// its own, which is then not the word's.
    pub(super) fn defines_operator(&self, ty: &Type, op: &BinOp) -> bool {
        let (role, _, symbol) = binary_hook(op);
        self.defines_hook(ty, role, symbol)
    }

    /// [`Self::defines_operator`] of a unary one, by its trait's role.
    pub(super) fn defines_hook(&self, ty: &Type, role: &str, symbol: Option<&str>) -> bool {
        let Some(owner) = self.type_id(ty, None) else {
            return false;
        };
        crate::types::numeric_rung(self.resolved(), owner).is_none()
            && self.packed_word_index(ty).is_some()
            && self
                .declarations
                .implementations_for(owner)
                .chain(
                    self.functions
                        .into_iter()
                        .flat_map(|functions| functions.implementations_for(owner)),
                )
                .any(|implementation| {
                    let hook = (implementation.trait_.as_ref())
                        .and_then(|path| self.resolved().resolved(path.span))
                        .and_then(|id| self.resolved().lang_of(id));
                    hook == Some(role)
                        && symbol.is_none_or(|symbol| {
                            matches!(implementation.trait_args.first(),
                                Some(GenericArg::Positional(Expr::StrLit { text, .. }))
                                    if text == symbol)
                        })
                })
    }

    pub(super) fn binary_function(
        &self,
        op: &BinOp,
        left: &Value,
        right: &Value,
    ) -> Option<SelectedFunction<'a>> {
        let (role, method, symbol) = binary_hook(op);
        self.hook(role, method, &[left, right], symbol)
    }

    pub(super) fn condition_function(&self, value: &Value) -> Option<SelectedFunction<'a>> {
        self.hook("boolean", "as_bool", &[value], None)
    }

    pub(super) fn condition_value(&self, value: &Value) -> Option<bool> {
        let owner = self.resolved().lang("bool")?;
        if Some(value) == self.named(owner, "true").as_ref() {
            Some(true)
        } else if Some(value) == self.named(owner, "false").as_ref() {
            Some(false)
        } else if let Value::Enum {
            owner: actual,
            discriminant,
        } = value
        {
            if *actual != owner {
                return None;
            }
            let encoded = |name| {
                self.enums?
                    .value(owner, self.resolved().enum_variant(owner, name)?)
            };
            if encoded("true") == Some(*discriminant) {
                Some(true)
            } else if encoded("false") == Some(*discriminant) {
                Some(false)
            } else {
                None
            }
        } else {
            None
        }
    }

    pub(super) fn binary_value(
        &self,
        expression: &Expr,
        left: &Value,
        right: &Value,
        intrinsic: bool,
    ) -> Option<Value> {
        let Expr::Binary { op, .. } = expression else {
            return None;
        };
        self.binary_values(op, left, right, intrinsic)
    }

    pub(super) fn binary_values(
        &self,
        op: &BinOp,
        mut left: &Value,
        mut right: &Value,
        intrinsic: bool,
    ) -> Option<Value> {
        if intrinsic {
            while let (
                Value::Record {
                    owner: a,
                    fields: af,
                },
                Value::Record {
                    owner: b,
                    fields: bf,
                },
            ) = (left, right)
            {
                if a != b || self.derived_base(*a).is_none() {
                    return None;
                }
                let ([a], [b]) = (af.as_ref(), bf.as_ref()) else {
                    return None;
                };
                left = a;
                right = b;
            }
        }
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            if let Some(same) = self.kernel_equal(left, right) {
                return self.boolean(same == matches!(op, BinOp::Eq));
            }
        }
        let order = match (left, right) {
            (Value::Integer(left), Value::Integer(right)) => match op {
                BinOp::And => return Some(Value::Integer(left & right)),
                BinOp::Or => return Some(Value::Integer(left | right)),
                _ => left.cmp(right),
            },
            (Value::Integer(_) | Value::Wide(_), Value::Integer(_) | Value::Wide(_)) => {
                let (left, right) = (left.exact()?, right.exact()?);
                match op {
                    BinOp::And => return Some(Value::from_exact(left.and(&right))),
                    BinOp::Or => return Some(Value::from_exact(left.or(&right))),
                    _ => left.cmp(&right),
                }
            }
            (Value::Natural(left), Value::Natural(right)) => match op {
                BinOp::And => return Some(Value::Natural(left & right)),
                BinOp::Or => return Some(Value::Natural(left | right)),
                _ => left.cmp(right),
            },
            (Value::Real(left), Value::Real(right)) => {
                return self.boolean(match op {
                    BinOp::Eq => left == right,
                    BinOp::Ne => left != right,
                    BinOp::Lt => left < right,
                    BinOp::Le => left <= right,
                    BinOp::Gt => left > right,
                    BinOp::Ge => left >= right,
                    _ => return None,
                });
            }
            (Value::Character(left), Value::Character(right)) => left.cmp(right),
            (
                Value::Variant {
                    owner: a,
                    variant: left,
                },
                Value::Variant {
                    owner: b,
                    variant: right,
                },
            ) if a == b => match op {
                BinOp::Eq => return self.boolean(left == right),
                BinOp::Ne => return self.boolean(left != right),
                _ if intrinsic => self
                    .enums?
                    .number(*a, *left)?
                    .cmp(&self.enums?.number(*b, *right)?),
                _ => return None,
            },
            (left, right)
                if left.enum_owner().is_some()
                    && left.enum_owner() == right.enum_owner()
                    && (intrinsic || matches!(op, BinOp::Eq | BinOp::Ne)) =>
            {
                if matches!(op, BinOp::Eq | BinOp::Ne) {
                    let same = self.equivalent(left, right)?;
                    return self.boolean(if matches!(op, BinOp::Eq) { same } else { !same });
                }
                self.enum_number(left)?.cmp(&self.enum_number(right)?)
            }
            _ => return None,
        };
        self.boolean(match op {
            BinOp::Eq => order.is_eq(),
            BinOp::Ne => !order.is_eq(),
            BinOp::Lt => order.is_lt(),
            BinOp::Le => !order.is_gt(),
            BinOp::Gt => order.is_gt(),
            BinOp::Ge => !order.is_lt(),
            _ => return None,
        })
    }
}

impl Source<'_, '_> {
    /// Whether `owner` implements the trait with this lang role.
    fn implements_role(&self, owner: DefId, role: &str) -> bool {
        self.declarations
            .implementations_for(owner)
            .chain(
                self.functions
                    .into_iter()
                    .flat_map(|functions| functions.implementations_for(owner)),
            )
            .any(|implementation| {
                implementation
                    .trait_
                    .as_ref()
                    .and_then(|path| self.resolved().resolved(path.span))
                    .and_then(|id| self.resolved().lang_of(id))
                    == Some(role)
            })
    }

    /// The kernel's equality of two vector family bit patterns: equal
    /// element by element, `'1'` is not `'H'`. `None` for anything else,
    /// and for a family with its own `Eq` impl, which means that impl: the
    /// interpreter runs it where it can (selected before this), and
    /// otherwise the comparison is not constant.
    fn kernel_equal(&self, left: &Value, right: &Value) -> Option<bool> {
        let (
            Value::Record {
                owner: a,
                fields: af,
            },
            Value::Record {
                owner: b,
                fields: bf,
            },
        ) = (left, right)
        else {
            return None;
        };
        let ([Value::Array { values: av, .. }], [Value::Array { values: bv, .. }]) =
            (af.as_ref(), bf.as_ref())
        else {
            return None;
        };
        if a != b
            || !self.is_vector_family(*a)
            || av.len() != bv.len()
            || self.implements_role(*a, "eq")
        {
            return None;
        }
        av.iter()
            .zip(bv.iter())
            .try_fold(true, |same, (x, y)| Some(same && self.equivalent(x, y)?))
    }
}

impl Environment for Source<'_, '_> {
    fn source(&self) -> Option<Source<'_, '_>> {
        Some(*self)
    }

    fn local_name<'p>(&self, path: &'p Path) -> Option<&'p str> {
        self.declarations.local_name(path)
    }
}

/// A literal a family constructor reads as a bit pattern: a whole number
/// (negated too), or a string or bit-string literal, metavalues included.
fn bits_argument(expression: &Expr) -> bool {
    match expression {
        Expr::Int { text, .. } => !text.contains('.'),
        Expr::Unary {
            op: UnOp::Neg, rhs, ..
        } => matches!(rhs.as_ref(), Expr::Int { text, .. } if !text.contains('.')),
        Expr::BitStrLit { .. } | Expr::StrLit { .. } => true,
        _ => false,
    }
}

/// A literal a family constructor reads as its number: a whole number
/// (negated too) or a binary bit string. A packed operand would convert
/// through its family's `From` impl, which the evaluator does not run here.
pub(super) fn word_literal(expression: &Expr) -> bool {
    match expression {
        Expr::Int { text, .. } => !text.contains('.'),
        Expr::Unary {
            op: UnOp::Neg, rhs, ..
        } => matches!(rhs.as_ref(), Expr::Int { text, .. } if !text.contains('.')),
        Expr::BitStrLit { .. } | Expr::StrLit { .. } => {
            super::aggregates::bit_string_number(expression).is_some()
        }
        _ => false,
    }
}

/// The role, method and symbol of a binary operator's trait.
fn binary_hook(op: &BinOp) -> (&'static str, &'static str, Option<&str>) {
    match op {
        BinOp::Eq => ("eq", "eq", None),
        BinOp::Ne => ("eq", "ne", None),
        BinOp::Lt => ("ord", "lt", None),
        BinOp::Le => ("ord", "le", None),
        BinOp::Gt => ("ord", "gt", None),
        BinOp::Ge => ("ord", "ge", None),
        BinOp::And => ("and", "and", None),
        BinOp::Or => ("or", "or", None),
        BinOp::Add => ("add", "add", None),
        BinOp::Sub => ("sub", "sub", None),
        BinOp::Mul => ("mul", "mul", None),
        BinOp::Div => ("div", "div", None),
        BinOp::Rem => ("rem", "rem", None),
        BinOp::Shl => ("shl", "shl", None),
        BinOp::Shr => ("shr", "shr", None),
        BinOp::Custom { symbol, .. } => ("binary_operator", "apply", Some(symbol.as_str())),
    }
}
