//! Resolved heads for coarse conversion route checks. Applied dimensions
//! and exact body selection belong to the checked conversion contract.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConversionHead {
    Definition(DefId),
    Array(Box<ConversionHead>),
    /// An implementation's bare source type parameter.
    Any,
}

impl ConversionHead {
    pub(crate) fn written(declarations: &DeclarationIndex<'_>, ty: &Type) -> Option<Self> {
        let normalized = declarations.normalize_type(ty)?;
        let resolved = declarations.resolved();
        match normalized.as_ref() {
            Type::Path(path) => {
                let id = resolved
                    .resolved(path.span)
                    .or_else(|| resolved.declared(path.span))?;
                Some(
                    if resolved.parameter_kind(id) == Some(crate::resolve::ParameterKind::Type) {
                        ConversionHead::Any
                    } else {
                        ConversionHead::Definition(id)
                    },
                )
            }
            Type::Generic { base, .. }
            | Type::Indexed {
                base, vector: true, ..
            } => Self::written(declarations, base),
            Type::Indexed {
                base,
                vector: false,
                ..
            } => Some(ConversionHead::Array(Box::new(Self::written(
                declarations,
                base,
            )?))),
            _ => None,
        }
    }

    pub(crate) fn checked(
        resolved: &Resolved,
        ty: &Ty,
        family_owner: &impl Fn(&str) -> Option<DefId>,
    ) -> Option<Self> {
        let owner = match ty {
            Ty::Integer => resolved.builtin("integer"),
            Ty::Natural => resolved.builtin("natural"),
            Ty::Real => resolved.builtin("real"),
            Ty::Char => resolved.builtin("Char"),
            Ty::Named(id, _) => Some(*id),
            Ty::Array {
                family: Some(family),
                ..
            } => family_owner(family),
            Ty::Array {
                elem, family: None, ..
            } => {
                return Some(Self::Array(Box::new(Self::checked(
                    resolved,
                    elem,
                    family_owner,
                )?)));
            }
            _ => None,
        }?;
        Some(Self::Definition(owner))
    }
}

impl Checker<'_> {
    pub(super) fn written_conversion_head(&self, ty: &Type) -> Option<ConversionHead> {
        ConversionHead::written(&self.declarations, ty)
    }

    pub(super) fn checked_conversion_head(&self, ty: &Ty) -> Option<ConversionHead> {
        ConversionHead::checked(self.resolved, ty, &|family| {
            self.array_families.get(family).copied()
        })
    }

    pub(super) fn has_explicit_conversion(&self, target: &Ty, source: &Ty, generic: bool) -> bool {
        self.checked_conversion_head(target)
            .zip(self.checked_conversion_head(source))
            .is_some_and(|(target, source)| {
                self.conversion_sigs.contains(&(target.clone(), source))
                    || generic
                        && self
                            .conversion_sigs
                            .contains(&(target, ConversionHead::Any))
            })
    }
}
