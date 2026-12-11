//! Source-independent references for the checked type products.

use std::collections::HashMap;

use crate::resolve::{DefId, DefKind, PersistentDefId, Resolved};

use super::{Ty, Typed};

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
    /// type arguments it is applied to (empty for a non-generic type).
    Named(PersistentDefId, Vec<PersistentTy>),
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
    /// A folded value argument of a generic type (`3` of `Vector<real, 3>`).
    Value(i128),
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
}

/// Rebind portable concrete types to one consumer's checked definition tables.
/// Build once per batch; index keys borrow existing identities rather than
/// cloning full paths per type. This neither loads artifacts nor checks bodies.
#[derive(Debug)]
pub struct TypeImportContext<'a> {
    definitions: HashMap<&'a PersistentDefId, (DefId, DefKind)>,
    families: HashMap<DefId, &'a str>,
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
        for (key, id) in &typed.array_families {
            if resolved.kind_of(*id) != Some(DefKind::Struct)
                || resolved.qualified_name_str(*id) != Some(key.as_str())
                || resolved.persistent_id(*id).is_none()
                || families.insert(*id, key.as_str()).is_some()
            {
                return Err(TypeImportError::InvalidArrayFamily(key.clone()));
            }
        }
        Ok(Self {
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
                Ty::Named(
                    id,
                    arguments
                        .iter()
                        .map(|argument| self.restore(argument))
                        .collect::<Result<_, _>>()?,
                )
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
            PersistentTy::Value(value) => Ty::Value(*value),
        })
    }

    fn definition(&self, identity: &PersistentDefId) -> Result<(DefId, DefKind), TypeImportError> {
        self.definitions
            .get(identity)
            .copied()
            .ok_or_else(|| TypeImportError::MissingDefinition(Box::new(identity.clone())))
    }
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
        let definition = |id| {
            resolved
                .persistent_id(id)
                .cloned()
                .ok_or(TypeIdentityError::MissingDefinition(id))
        };
        Ok(match ty {
            Ty::Integer => PersistentTy::Integer,
            Ty::Natural => PersistentTy::Natural,
            Ty::Real => PersistentTy::Real,
            Ty::Char => PersistentTy::Char,
            Ty::Named(id, arguments) => PersistentTy::Named(
                definition(*id)?,
                arguments
                    .iter()
                    .map(|argument| self.persistent_type(argument, resolved))
                    .collect::<Result<_, _>>()?,
            ),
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
                        let id =
                            self.array_families.get(key).copied().ok_or_else(|| {
                                TypeIdentityError::UnknownArrayFamily(key.clone())
                            })?;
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
            Ty::Value(value) => PersistentTy::Value(*value),
            Ty::Error => return Err(TypeIdentityError::UncheckedType),
        })
    }
}
