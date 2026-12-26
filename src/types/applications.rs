//! Canonical nominal arguments and scoped contracts, keyed by declaration identity.

use super::*;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

mod methods;

/// A type application binds each original parameter, including value parameters.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeArgument {
    /// A fully checked type, retaining nested applications and array shape.
    Type(Ty),
    /// Unknown values remain incomplete rather than acquiring a fabricated zero.
    Value(Option<ConstantArgument>),
}

/// A checked constant value with reflexive, deterministic type-key equality.
#[derive(Clone, Debug)]
pub struct ConstantArgument(pub(super) consteval::Value);

impl ConstantArgument {
    pub(crate) fn from_value(value: consteval::Value) -> Self {
        Self(value)
    }

    pub(crate) fn value(&self) -> &consteval::Value {
        &self.0
    }
}

fn real_key(value: f64) -> u64 {
    if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

fn equal_value(left: &consteval::Value, right: &consteval::Value) -> bool {
    use consteval::Value;
    let equal_values = |left: &[Value], right: &[Value]| {
        left.len() == right.len() && left.iter().zip(right).all(|(a, b)| equal_value(a, b))
    };
    match (left, right) {
        (Value::Real(a), Value::Real(b)) => real_key(*a) == real_key(*b),
        (Value::Tuple(a), Value::Tuple(b)) => equal_values(a, b),
        (
            Value::Record {
                owner: a,
                fields: av,
            },
            Value::Record {
                owner: b,
                fields: bv,
            },
        ) => a == b && equal_values(av, bv),
        (
            Value::Array {
                element: a,
                values: av,
                left: al,
                descending: ad,
            },
            Value::Array {
                element: b,
                values: bv,
                left: bl,
                descending: bd,
            },
        ) => a == b && al == bl && ad == bd && equal_values(av, bv),
        _ => left == right,
    }
}

fn hash_value<H: Hasher>(value: &consteval::Value, state: &mut H) {
    use consteval::Value;
    std::mem::discriminant(value).hash(state);
    match value {
        Value::Integer(v) => v.hash(state),
        Value::Wide(v) => v.hash(state),
        Value::Natural(v) => v.hash(state),
        Value::Real(v) => real_key(*v).hash(state),
        Value::Character(v) => v.hash(state),
        Value::Enum {
            owner,
            discriminant,
        } => {
            owner.hash(state);
            discriminant.hash(state);
        }
        Value::Variant { owner, variant } => {
            owner.hash(state);
            variant.hash(state);
        }
        Value::Array {
            element,
            values,
            left,
            descending,
        } => {
            element.hash(state);
            left.hash(state);
            descending.hash(state);
            values.len().hash(state);
            for value in values.iter() {
                hash_value(value, state);
            }
        }
        Value::Record { owner, fields } => {
            owner.hash(state);
            fields.len().hash(state);
            for value in fields.iter() {
                hash_value(value, state);
            }
        }
        Value::Tuple(values) => {
            values.len().hash(state);
            for value in values.iter() {
                hash_value(value, state);
            }
        }
    }
}

impl PartialEq for ConstantArgument {
    fn eq(&self, other: &Self) -> bool {
        equal_value(&self.0, &other.0)
    }
}
impl Eq for ConstantArgument {}
impl Hash for ConstantArgument {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_value(&self.0, state);
    }
}

impl TypeArgument {
    pub(super) fn contains_error(&self) -> bool {
        match self {
            Self::Type(ty) => ty.contains_error(),
            Self::Value(value) => value.is_none(),
        }
    }

    pub(super) fn same_known_argument(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Type(a), Self::Type(b)) => a.same_known_type(b),
            (Self::Value(None), Self::Value(_)) | (Self::Value(_), Self::Value(None)) => true,
            _ => self == other,
        }
    }
}

struct BoundConstants<'c, 'a> {
    checker: &'c Checker<'a>,
    domain: consteval::IntegerDomain,
}

pub(super) struct ArgumentBindings {
    types: Vec<(DefId, Option<Ty>)>,
    values: Vec<(DefId, Option<ConstantArgument>)>,
}

impl consteval::Environment for BoundConstants<'_, '_> {
    fn domain(&self) -> consteval::IntegerDomain {
        self.domain
    }

    fn source(&self) -> Option<consteval::Source<'_, '_>> {
        Some(
            consteval::Source::new(&self.checker.declarations)
                .with_enums(&self.checker.enum_values),
        )
    }

    fn binding(&self, path: &Path) -> Option<consteval::Binding<'_>> {
        if let Some(value) = self
            .checker
            .resolved
            .resolved(path.span)
            .and_then(|id| self.checker.value_bindings.borrow().get(&id).cloned())
        {
            return Some(consteval::Binding::Value(value.0));
        }
        self.source()?.binding(path)
    }
}

fn canonical_argument_value(
    value: consteval::Value,
    enums: &enum_values::EnumValues,
) -> Option<consteval::Value> {
    use consteval::Value;
    let canonical_values = |values: Arc<[Value]>| {
        values
            .iter()
            .cloned()
            .map(|value| canonical_argument_value(value, enums))
            .collect::<Option<Arc<[_]>>>()
    };
    Some(match value {
        Value::Variant { owner, variant } => Value::Enum {
            owner,
            discriminant: enums.value(owner, variant)?,
        },
        Value::Array {
            element,
            values,
            left,
            descending,
        } => {
            if element.contains_error() {
                return None;
            }
            Value::Array {
                element,
                values: canonical_values(values)?,
                left,
                descending,
            }
        }
        Value::Record { owner, fields } => Value::Record {
            owner,
            fields: canonical_values(fields)?,
        },
        Value::Tuple(values) => Value::Tuple(canonical_values(values)?),
        value => value,
    })
}

/// Bind a nominal application once, using the caller's existing type/value queries.
pub(crate) fn nominal_application(
    owner: DefId,
    args: Option<&[GenericArg]>,
    declarations: &DeclarationIndex<'_>,
    enums: &enum_values::EnumValues,
    type_of: impl Fn(&Type) -> Ty,
    value_of: impl Fn(&Expr, &Type) -> Option<consteval::Value>,
) -> Ty {
    let Some(params) = declarations.layout_params(owner) else {
        return Ty::named(owner);
    };
    if params.params.is_empty() {
        return Ty::named(owner);
    }
    match application_arguments(params, args, declarations, enums, type_of, value_of) {
        Some(arguments) => Ty::Named(owner, Some(arguments)),
        None => Ty::Error,
    }
}

/// Canonical arguments for any original parameter list, including trait contracts.
pub(super) fn application_arguments(
    params: &Params,
    args: Option<&[GenericArg]>,
    declarations: &DeclarationIndex<'_>,
    enums: &enum_values::EnumValues,
    type_of: impl Fn(&Type) -> Ty,
    value_of: impl Fn(&Expr, &Type) -> Option<consteval::Value>,
) -> Option<Arc<[(DefId, TypeArgument)]>> {
    let resolved = declarations.resolved();
    let applied = match args {
        Some(args) => match declarations.arguments(params, args) {
            Ok(applied) => Some(applied),
            Err(_) => return None,
        },
        None => None,
    };
    params
        .params
        .iter()
        .map(|parameter| {
            let id = resolved.declared(parameter.name.span)?;
            let argument = match resolved.parameter_kind(id)? {
                crate::resolve::ParameterKind::Type => TypeArgument::Type(
                    applied
                        .as_ref()
                        .and_then(|applied| applied.type_argument(id))
                        .map(&type_of)
                        .unwrap_or(Ty::Error),
                ),
                crate::resolve::ParameterKind::Value => {
                    let value = applied
                        .as_ref()
                        .and_then(|applied| applied.value(id))
                        .zip(parameter.bound.as_ref())
                        .and_then(|(value, ty)| value_of(value, ty))
                        .and_then(|value| canonical_argument_value(value, enums))
                        .map(ConstantArgument);
                    TypeArgument::Value(value)
                }
            };
            Some((id, argument))
        })
        .collect()
}

impl<'a> Checker<'a> {
    pub(super) fn type_argument_display(&self, argument: &TypeArgument) -> String {
        use consteval::Value;
        match argument {
            TypeArgument::Type(ty) => self.ty_display(ty),
            TypeArgument::Value(None) => "_".to_string(),
            TypeArgument::Value(Some(ConstantArgument(value))) => match value {
                Value::Integer(value) => value.to_string(),
                Value::Natural(value) => value.to_string(),
                Value::Real(value) => value.to_string(),
                Value::Character(value) => format!("{value:?}"),
                Value::Enum {
                    owner,
                    discriminant,
                } => format!("{}({discriminant})", self.ty_display(&Ty::named(*owner))),
                value => format!("{value:?}"),
            },
        }
    }

    pub(super) fn constant_environment(&self) -> impl consteval::Environment + '_ {
        BoundConstants {
            checker: self,
            domain: consteval::IntegerDomain::Analysis,
        }
    }

    /// The same in the kernel's 64 bits, as lowering evaluates a constant.
    pub(super) fn native_environment(&self) -> impl consteval::Environment + '_ {
        BoundConstants {
            checker: self,
            domain: consteval::IntegerDomain::NativeWord,
        }
    }

    pub(super) fn nominal_type(&self, owner: DefId, args: Option<&[GenericArg]>) -> Ty {
        nominal_application(
            owner,
            args,
            &self.declarations,
            &self.enum_values,
            |ty| self.ast_ty(ty),
            |value, ty| consteval::evaluate_typed(value, ty, &self.constant_environment(), 0).ok(),
        )
    }

    pub(super) fn with_arguments<R>(
        &self,
        arguments: Option<&[(DefId, TypeArgument)]>,
        query: impl FnOnce() -> R,
    ) -> R {
        let saved = self.bind_arguments(arguments);
        let result = query();
        self.restore_arguments(saved);
        result
    }

    pub(super) fn bind_arguments(
        &self,
        arguments: Option<&[(DefId, TypeArgument)]>,
    ) -> ArgumentBindings {
        let mut types = Vec::new();
        let mut values = Vec::new();
        for (id, argument) in arguments.into_iter().flatten() {
            match argument {
                TypeArgument::Type(ty) => {
                    types.push((*id, self.type_bindings.borrow_mut().insert(*id, ty.clone())))
                }
                TypeArgument::Value(value) => {
                    let old = self.value_bindings.borrow_mut().remove(id);
                    if let Some(value) = value {
                        self.value_bindings.borrow_mut().insert(*id, value.clone());
                    }
                    values.push((*id, old));
                }
            }
        }
        ArgumentBindings { types, values }
    }

    pub(super) fn restore_arguments(&self, saved: ArgumentBindings) {
        for (id, old) in saved.types {
            match old {
                Some(old) => {
                    self.type_bindings.borrow_mut().insert(id, old);
                }
                None => {
                    self.type_bindings.borrow_mut().remove(&id);
                }
            }
        }
        for (id, old) in saved.values {
            match old {
                Some(old) => {
                    self.value_bindings.borrow_mut().insert(id, old);
                }
                None => {
                    self.value_bindings.borrow_mut().remove(&id);
                }
            }
        }
    }

    pub(super) fn applied_field_type(&self, receiver: &Ty, name: &str) -> Option<Ty> {
        if let (Ty::Named(owner, arguments), Ok(position)) = (receiver, name.parse::<usize>()) {
            // Without a base, `0` is the field that holds an array.
            if let Some(base) = &self.declarations.structure(*owner)?.base {
                let representation =
                    self.with_arguments(arguments.as_deref(), || self.ast_ty(base));
                if let Ty::Tuple(elements) = representation {
                    return elements.get(position).cloned();
                }
            }
        }
        let (owner, field) = self.applied_field_contract(receiver, name)?;
        let Ty::Named(_, arguments) = &owner else {
            return None;
        };
        let ty = self.with_arguments(arguments.as_deref(), || self.ast_ty(&field.ty));
        // An open `[T; N]` is a runtime array's type, which a position is not.
        let open = name == "0"
            && matches!(
                ty,
                Ty::Array {
                    len: 0,
                    family: None,
                    ..
                }
            );
        (!open).then_some(ty)
    }

    pub(super) fn applied_field_contract(
        &self,
        receiver: &Ty,
        name: &str,
    ) -> Option<(Ty, &'a Field)> {
        let Ty::Named(owner, _) = receiver else {
            return None;
        };
        let (field_owner, field) = self.declarations.field_declaration(*owner, name)?;
        Some((
            self.applied_owner_type(receiver, field_owner, &mut HashSet::new())?,
            field,
        ))
    }

    fn applied_owner_type(
        &self,
        receiver: &Ty,
        target: DefId,
        seen: &mut HashSet<DefId>,
    ) -> Option<Ty> {
        let Ty::Named(owner, arguments) = receiver else {
            return None;
        };
        if !seen.insert(*owner) {
            return None;
        }
        if *owner == target {
            return Some(receiver.clone());
        }
        self.with_arguments(arguments.as_deref(), || {
            let base = self.declarations.structure(*owner)?.base.as_ref()?;
            self.applied_owner_type(&self.ast_ty(base), target, seen)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use consteval::Value;
    use std::collections::hash_map::DefaultHasher;

    fn hash(value: &ConstantArgument) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn constant_keys_are_reflexive_and_keep_typed_values_and_labels() {
        let zero = ConstantArgument(Value::Real(0.0));
        let negative_zero = ConstantArgument(Value::Real(-0.0));
        assert_eq!(zero, negative_zero);
        assert_eq!(hash(&zero), hash(&negative_zero));
        let nan = ConstantArgument(Value::Real(f64::NAN));
        assert_eq!(nan, nan.clone());
        assert_eq!(hash(&nan), hash(&nan.clone()));
        assert_ne!(
            ConstantArgument(Value::Integer(1)),
            ConstantArgument(Value::Natural(1))
        );
        let array = |left, descending| {
            ConstantArgument(Value::Array {
                element: Arc::new(Ty::Integer),
                values: [Value::Integer(0), Value::Integer(0)].into(),
                left,
                descending,
            })
        };
        assert_eq!(array(0, false), array(0, false));
        assert_eq!(hash(&array(0, false)), hash(&array(0, false)));
        assert_ne!(array(0, false), array(1, true));
        assert_ne!(array(0, false), array(1, false));
        let record = |owner| {
            ConstantArgument(Value::Record {
                owner: DefId(owner),
                fields: [Value::Real(-0.0)].into(),
            })
        };
        assert_ne!(record(1), record(2));
        assert_eq!(hash(&record(1)), hash(&record(1)));
    }
}
