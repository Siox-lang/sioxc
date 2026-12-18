//! Source-independent references for the checked type products.

use std::collections::HashMap;

use crate::resolve::{DefId, DefKind, ParameterKind, PersistentDefId, Resolved};

use super::{consteval::Value, ConstantArgument, Ty, TypeArgument, Typed};

/// A checked type expressed without compilation-local definition indices.
/// This is a semantic product, not a serialized artifact or generic body format.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PersistentTy {
    /// Kernel integer type.
    Integer,
    /// Kernel unsigned mathematical number.
    Natural,
    /// Kernel real type.
    Real,
    /// Kernel Unicode character type.
    Char,
    /// Nominal declaration, including its defining crate identity, with the
    /// arguments attached to their original parameter identities.
    Named(
        PersistentDefId,
        Vec<(PersistentDefId, PersistentTypeArgument)>,
    ),
    /// Indexed collection retaining both shape and nominal family identity.
    Array {
        /// Element type.
        elem: Box<PersistentTy>,
        /// Checked element count; zero retains the existing parametric shape.
        len: u32,
        /// Defining nominal family, or none for an ordinary array.
        family: Option<PersistentDefId>,
        /// Lowest index, preserving fixed-point format distinctions.
        low: i64,
    },
    /// Anonymous positional product.
    Tuple(Vec<PersistentTy>),
    /// Function without a returned value.
    Void,
}

/// One bound generic argument, preserving the distinction between type and value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PersistentTypeArgument {
    /// An applied type argument.
    Type(PersistentTy),
    /// A checked constant argument.
    Value(PersistentConstant),
}

/// Portable form of a checked constant, independent of session indices.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PersistentConstant {
    /// A kernel integer.
    Integer(i128),
    /// A kernel natural.
    Natural(u64),
    /// Canonical IEEE-754 bits.
    RealBits(u64),
    /// One Unicode scalar.
    Character(char),
    /// An encoded enum value and its nominal enum declaration.
    Enum(PersistentDefId, u64),
    /// A symbolic enum value by nominal owner and selected member.
    Variant(PersistentDefId, PersistentDefId),
    /// A typed array with its written index orientation.
    Array {
        /// Checked element type.
        element: Box<PersistentTy>,
        /// Elements in source order.
        values: Vec<PersistentConstant>,
        /// First index as written.
        left: i64,
        /// Whether subsequent indices decrease.
        descending: bool,
    },
    /// Nominal record fields in declaration order.
    Record(PersistentDefId, Vec<PersistentConstant>),
    /// An ordered anonymous product.
    Tuple(Vec<PersistentConstant>),
}

/// A type cannot be exported by guessing a missing declaration or treating an
/// unchecked placeholder as a valid interface type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeIdentityError {
    /// The definition has no persistent identity in this resolution.
    MissingDefinition(DefId),
    /// The family key is not a nominal array declaration checked by this `Typed`.
    UnknownArrayFamily(String),
    /// An error or deferred generic placeholder needs further checking first.
    UncheckedType,
}

/// A portable type cannot be rebound by guessing an absent or ambiguous identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeImportError {
    /// No declaration with this exact crate/version/path is registered locally.
    MissingDefinition(Box<PersistentDefId>),
    /// Several local declarations claim the same exact persistent identity.
    AmbiguousDefinition(Box<PersistentDefId>),
    /// A value, attribute or generic parameter was supplied as a concrete type.
    NotAType(Box<PersistentDefId>),
    /// The declaration exists, but is not a checked local nominal array family.
    UnknownArrayFamily(Box<PersistentDefId>),
    /// The local family registry does not belong to the supplied resolution.
    InvalidArrayFamily(String),
    /// The application does not bind exactly the nominal owner's parameters.
    InvalidArguments(Box<PersistentDefId>),
    /// An embedded constant refers to a declaration of the wrong kind.
    InvalidConstantOwner(Box<PersistentDefId>),
}

/// Rebind portable concrete types to one consumer's checked definition tables.
/// Build once per batch; index keys borrow existing identities rather than
/// cloning full paths per type. This neither loads artifacts nor checks bodies.
pub struct TypeImportContext<'a> {
    resolved: &'a Resolved,
    definitions: HashMap<&'a PersistentDefId, (DefId, DefKind)>,
    families: HashMap<DefId, &'a str>,
}

impl std::fmt::Debug for TypeImportContext<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TypeImportContext")
            .field("definition_count", &self.definitions.len())
            .field("family_count", &self.families.len())
            .finish()
    }
}

impl<'a> TypeImportContext<'a> {
    /// Use a matching pair of the consumer's checked types and resolution.
    /// Duplicate identities and inconsistent family registries are errors,
    /// including when the normal diagnostic pipeline retained invalid input.
    pub fn new(typed: &'a Typed, resolved: &'a Resolved) -> Result<Self, TypeImportError> {
        let mut definitions = HashMap::new();
        for (index, definition) in resolved.defs().iter().enumerate() {
            let id = DefId(index as u32);
            let Some(identity) = resolved.persistent_id(id) else {
                continue;
            };
            if definitions
                .insert(identity, (id, definition.kind))
                .is_some()
            {
                return Err(TypeImportError::AmbiguousDefinition(Box::new(
                    identity.clone(),
                )));
            }
        }
        let mut families = HashMap::new();
        for (id, identity) in &typed.array_families {
            let key = resolved
                .qualified_name_str(*id)
                .ok_or_else(|| TypeImportError::InvalidArrayFamily(format!("{id:?}")))?;
            if resolved.kind_of(*id) != Some(DefKind::Struct)
                || resolved.persistent_id(*id) != Some(identity)
                || families.insert(*id, key).is_some()
            {
                return Err(TypeImportError::InvalidArrayFamily(key.to_owned()));
            }
        }
        Ok(Self {
            resolved,
            definitions,
            families,
        })
    }

    /// Restore local definition IDs and canonical family keys while preserving
    /// shapes/bounds. Exact crate identities are required; aliases and producer
    /// allocation order are irrelevant. No name-only fallback is attempted.
    pub fn restore(&self, ty: &PersistentTy) -> Result<Ty, TypeImportError> {
        Ok(match ty {
            PersistentTy::Integer => Ty::Integer,
            PersistentTy::Natural => Ty::Natural,
            PersistentTy::Real => Ty::Real,
            PersistentTy::Char => Ty::Char,
            PersistentTy::Named(identity, arguments) => {
                let (id, kind) = self.definition(identity)?;
                if !super::keys::is_type_kind(kind) {
                    return Err(TypeImportError::NotAType(Box::new(identity.clone())));
                }
                let expected = self.resolved.definition_parameters(id);
                let invalid = || TypeImportError::InvalidArguments(Box::new(identity.clone()));
                if arguments.len() != expected.len() {
                    return Err(invalid());
                }
                let mut restored = Vec::with_capacity(arguments.len());
                for ((parameter, argument), expected) in arguments.iter().zip(expected) {
                    let (parameter, _) = self.definition(parameter)?;
                    if parameter != *expected {
                        return Err(invalid());
                    }
                    let argument = match (self.resolved.parameter_kind(parameter), argument) {
                        (Some(ParameterKind::Type), PersistentTypeArgument::Type(ty)) => {
                            TypeArgument::Type(self.restore(ty)?)
                        }
                        (Some(ParameterKind::Value), PersistentTypeArgument::Value(value)) => {
                            TypeArgument::Value(Some(ConstantArgument::from_value(
                                self.restore_constant(value)?,
                            )))
                        }
                        _ => return Err(invalid()),
                    };
                    restored.push((parameter, argument));
                }
                Ty::Named(id, (!restored.is_empty()).then(|| restored.into()))
            }
            PersistentTy::Array {
                elem,
                len,
                family,
                low,
            } => Ty::Array {
                elem: Box::new(self.restore(elem)?),
                len: *len,
                family: family
                    .as_ref()
                    .map(|identity| {
                        let (id, _) = self.definition(identity)?;
                        self.families
                            .get(&id)
                            .map(|key| (*key).to_owned())
                            .ok_or_else(|| {
                                TypeImportError::UnknownArrayFamily(Box::new(identity.clone()))
                            })
                    })
                    .transpose()?,
                low: *low,
            },
            PersistentTy::Tuple(elements) => Ty::Tuple(
                elements
                    .iter()
                    .map(|element| self.restore(element))
                    .collect::<Result<_, _>>()?,
            ),
            PersistentTy::Void => Ty::Void,
        })
    }

    fn definition(&self, identity: &PersistentDefId) -> Result<(DefId, DefKind), TypeImportError> {
        self.definitions
            .get(identity)
            .copied()
            .ok_or_else(|| TypeImportError::MissingDefinition(Box::new(identity.clone())))
    }

    fn constant_owner(
        &self,
        identity: &PersistentDefId,
        expected: DefKind,
    ) -> Result<DefId, TypeImportError> {
        let (id, kind) = self.definition(identity)?;
        (kind == expected)
            .then_some(id)
            .ok_or_else(|| TypeImportError::InvalidConstantOwner(Box::new(identity.clone())))
    }

    fn restore_constant(&self, constant: &PersistentConstant) -> Result<Value, TypeImportError> {
        let values = |values: &[PersistentConstant]| {
            values
                .iter()
                .map(|value| self.restore_constant(value))
                .collect::<Result<_, _>>()
        };
        Ok(match constant {
            PersistentConstant::Integer(value) => Value::Integer(*value),
            PersistentConstant::Natural(value) => Value::Natural(*value),
            PersistentConstant::RealBits(value) => Value::Real(f64::from_bits(*value)),
            PersistentConstant::Character(value) => Value::Character(*value),
            PersistentConstant::Enum(owner, discriminant) => Value::Enum {
                owner: self.constant_owner(owner, DefKind::Enum)?,
                discriminant: *discriminant,
            },
            PersistentConstant::Variant(owner, variant) => Value::Variant {
                owner: self.constant_owner(owner, DefKind::Enum)?,
                variant: self.constant_owner(variant, DefKind::EnumVariant)?,
            },
            PersistentConstant::Array {
                element,
                values: elements,
                left,
                descending,
            } => Value::Array {
                element: self.restore(element)?.into(),
                values: values(elements)?,
                left: *left,
                descending: *descending,
            },
            PersistentConstant::Record(owner, fields) => Value::Record {
                owner: self.constant_owner(owner, DefKind::Struct)?,
                fields: values(fields)?,
            },
            PersistentConstant::Tuple(elements) => Value::Tuple(values(elements)?),
        })
    }
}

fn persistent_definition(
    resolved: &Resolved,
    id: DefId,
) -> Result<PersistentDefId, TypeIdentityError> {
    resolved
        .persistent_id(id)
        .cloned()
        .ok_or(TypeIdentityError::MissingDefinition(id))
}

impl Typed {
    /// Project a checked type using this checker's exact nominal-family registry.
    /// No source reconstruction, leaf-name fallback or session ID is persisted.
    /// `Ty::Error` is rejected, including generic placeholders that current
    /// checking deliberately defers until specialization.
    pub fn persistent_type(
        &self,
        ty: &Ty,
        resolved: &Resolved,
    ) -> Result<PersistentTy, TypeIdentityError> {
        let definition = |id| persistent_definition(resolved, id);
        Ok(match ty {
            Ty::Integer => PersistentTy::Integer,
            Ty::Natural => PersistentTy::Natural,
            Ty::Real => PersistentTy::Real,
            Ty::Char => PersistentTy::Char,
            Ty::Named(id, arguments) => {
                let owner = definition(*id)?;
                let expected = resolved.definition_parameters(*id);
                let arguments = arguments.as_deref().unwrap_or_default();
                if !resolved.kind_of(*id).is_some_and(super::keys::is_type_kind)
                    || arguments.len() != expected.len()
                {
                    return Err(TypeIdentityError::UncheckedType);
                }
                let mut portable = Vec::with_capacity(arguments.len());
                for ((parameter, argument), expected) in arguments.iter().zip(expected) {
                    if parameter != expected {
                        return Err(TypeIdentityError::UncheckedType);
                    }
                    let argument = match (resolved.parameter_kind(*parameter), argument) {
                        (Some(ParameterKind::Type), TypeArgument::Type(ty)) => {
                            PersistentTypeArgument::Type(self.persistent_type(ty, resolved)?)
                        }
                        (Some(ParameterKind::Value), TypeArgument::Value(Some(value))) => {
                            PersistentTypeArgument::Value(
                                self.persistent_constant(value.value(), resolved)?,
                            )
                        }
                        _ => return Err(TypeIdentityError::UncheckedType),
                    };
                    portable.push((definition(*parameter)?, argument));
                }
                PersistentTy::Named(owner, portable)
            }
            Ty::Array {
                elem,
                len,
                family,
                low,
            } => PersistentTy::Array {
                elem: Box::new(self.persistent_type(elem, resolved)?),
                len: *len,
                family: family
                    .as_ref()
                    .map(|key| {
                        let missing = || TypeIdentityError::UnknownArrayFamily(key.clone());
                        let mut matches =
                            self.array_families.iter().filter_map(|(id, identity)| {
                                (resolved.qualified_name_str(*id) == Some(key.as_str())
                                    && resolved.persistent_id(*id) == Some(identity))
                                .then_some(*id)
                            });
                        let id = matches.next().ok_or_else(&missing)?;
                        if matches.next().is_some() {
                            return Err(missing());
                        }
                        definition(id)
                    })
                    .transpose()?,
                low: *low,
            },
            Ty::Tuple(elements) => PersistentTy::Tuple(
                elements
                    .iter()
                    .map(|element| self.persistent_type(element, resolved))
                    .collect::<Result<_, _>>()?,
            ),
            Ty::Void => PersistentTy::Void,
            Ty::Error => return Err(TypeIdentityError::UncheckedType),
        })
    }

    fn persistent_constant(
        &self,
        value: &Value,
        resolved: &Resolved,
    ) -> Result<PersistentConstant, TypeIdentityError> {
        let values = |values: &[Value]| {
            values
                .iter()
                .map(|value| self.persistent_constant(value, resolved))
                .collect::<Result<Vec<_>, _>>()
        };
        let definition = |id| persistent_definition(resolved, id);
        Ok(match value {
            Value::Integer(value) => PersistentConstant::Integer(*value),
            Value::Natural(value) => PersistentConstant::Natural(*value),
            Value::Real(value) => {
                PersistentConstant::RealBits(if *value == 0.0 { 0 } else { value.to_bits() })
            }
            Value::Character(value) => PersistentConstant::Character(*value),
            Value::Enum {
                owner,
                discriminant,
            } => PersistentConstant::Enum(definition(*owner)?, *discriminant),
            Value::Variant { owner, variant } => {
                PersistentConstant::Variant(definition(*owner)?, definition(*variant)?)
            }
            Value::Array {
                element,
                values: elements,
                left,
                descending,
            } => PersistentConstant::Array {
                element: Box::new(self.persistent_type(element, resolved)?),
                values: values(elements)?,
                left: *left,
                descending: *descending,
            },
            Value::Record { owner, fields } => {
                PersistentConstant::Record(definition(*owner)?, values(fields)?)
            }
            Value::Tuple(elements) => PersistentConstant::Tuple(values(elements)?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::{DiagnosticSink, FileId};
    use crate::resolve::{resolve_with_crate, CrateIdentity};
    use crate::syntax::{ast::Item, parse_module};

    fn checked_application(reversed: bool) -> (Typed, Resolved, Ty) {
        let api = "module api;
            enum Digit { Low, High }
            struct Word([Digit]);
            struct Packet<T, N: natural, W: integer> { pub data: T }
            fn probe(x: Packet<W = -2, T = Word<6>, N = 18446744073709551615>) {}";
        let spare = "module spare; pub struct Packet { pub data: real }";
        let sources = if reversed { [spare, api] } else { [api, spare] };
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| parse_module(FileId(index as u32), source, &mut sink))
            .collect();
        let resolved =
            resolve_with_crate(&mut modules, &mut sink, &CrateIdentity::new("probe", "v1"));
        let mut checker = super::super::Checker::new(&mut sink, &resolved, &modules);
        checker.collect(&modules);
        let parameter = modules
            .iter()
            .flat_map(|module| &module.items)
            .find_map(|item| match item {
                Item::Fn(function) if function.name.text == "probe" => {
                    function.params[0].ty.as_ref()
                }
                _ => None,
            })
            .unwrap();
        let application = checker.ast_ty(parameter);
        assert!(
            !checker.sink.has_errors(),
            "{:?}",
            checker.sink.diagnostics()
        );
        (checker.finish(), resolved, application)
    }

    #[test]
    fn portable_type_round_trips_typed_arguments_across_resolution_order() {
        let (producer, first, ty) = checked_application(false);
        let (consumer, second, actual) = checked_application(true);
        assert_ne!(ty, actual, "session-local IDs must differ");
        assert!(matches!(
            TypeImportContext::new(&producer, &second),
            Err(TypeImportError::InvalidArrayFamily(_))
        ));
        let portable = producer.persistent_type(&ty, &first).unwrap();
        assert_eq!(
            consumer.persistent_type(&actual, &second).unwrap(),
            portable
        );
        let context = TypeImportContext::new(&consumer, &second).unwrap();
        assert_eq!(context.restore(&portable).unwrap(), actual);
        let PersistentTy::Named(owner, arguments) = portable else {
            panic!("nominal application")
        };
        assert_eq!(
            arguments[1].1,
            PersistentTypeArgument::Value(PersistentConstant::Natural(u64::MAX))
        );
        assert_eq!(
            arguments[2].1,
            PersistentTypeArgument::Value(PersistentConstant::Integer(-2))
        );
        let mut corrupt = arguments.clone();
        corrupt.swap(1, 2);
        assert_eq!(
            context.restore(&PersistentTy::Named(owner.clone(), corrupt)),
            Err(TypeImportError::InvalidArguments(Box::new(owner.clone())))
        );
        let mut invalid_kind = arguments;
        invalid_kind[1].1 = PersistentTypeArgument::Type(PersistentTy::Integer);
        assert_eq!(
            context.restore(&PersistentTy::Named(owner.clone(), invalid_kind)),
            Err(TypeImportError::InvalidArguments(Box::new(owner)))
        );
        let Ty::Named(local_owner, _) = ty else {
            panic!("checked nominal type")
        };
        assert_eq!(
            producer.persistent_type(&Ty::named(local_owner), &first),
            Err(TypeIdentityError::UncheckedType)
        );
    }
}
