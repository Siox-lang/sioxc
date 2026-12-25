//! Computed enum values, shared by analysis and downstream phase products.

use super::*;
use crate::diag::FastMap;

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
pub(crate) struct EnumValues {
    pub(super) values: FastMap<DefId, Vec<(DefId, Option<i128>)>>,
}

impl EnumValues {
    pub(crate) fn collect(declarations: &DeclarationIndex<'_>) -> Self {
        Self::collect_with_functions(declarations, None)
    }

    pub(crate) fn collect_with_functions(
        declarations: &DeclarationIndex<'_>,
        functions: Option<&DeclarationIndex<'_>>,
    ) -> Self {
        let mut result = Self::default();
        result.refine(declarations, functions);
        result
    }

    fn refine(
        &mut self,
        declarations: &DeclarationIndex<'_>,
        functions: Option<&DeclarationIndex<'_>>,
    ) {
        let sources: Vec<_> = declarations
            .enumerations()
            .filter_map(|(owner, _)| {
                declarations
                    .enum_variants(owner)
                    .map(|members| (owner, members))
            })
            .collect();
        for (owner, members) in &sources {
            self.values
                .entry(*owner)
                .or_insert_with(|| members.iter().map(|(id, _)| (*id, None)).collect());
        }
        // Only resolved facts advance the fixed point; an unknown explicit value
        // makes following implicit values unknown, not zero-based guesses.
        loop {
            let mut changed = false;
            for (owner, members) in &sources {
                let mut next = Some(0i128);
                for (position, (_, member)) in members.iter().enumerate() {
                    if let Some(value) = self.values[owner][position].1 {
                        next = value.checked_add(1);
                        continue;
                    }
                    let value = match &member.value {
                        Some(expression) => {
                            let source = consteval::Source::new(declarations)
                                .with_enums(self)
                                .with_functions(functions);
                            consteval::evaluate(expression, &source, 0).ok()
                        }
                        None => next,
                    };
                    next = value.and_then(|value| value.checked_add(1));
                    if let Some(value) = value {
                        let entry = &mut self.values.get_mut(owner).unwrap()[position].1;
                        if entry.is_none() {
                            *entry = Some(value);
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn has_unknown(&self) -> bool {
        self.values
            .values()
            .flatten()
            .any(|(_, value)| value.is_none())
    }

    pub(crate) fn check_declaration(
        &self,
        declaration: &EnumDecl,
        resolved: &Resolved,
        sink: &mut DiagnosticSink,
        previously_known: Option<&HashSet<(DefId, DefId)>>,
    ) {
        let Some(owner) = resolved.declared(declaration.name.span) else {
            return;
        };
        let mut seen: HashMap<i128, (&str, DefId)> = HashMap::new();
        let mut lowest: Option<(i128, &str, DefId)> = None;
        let mut highest = lowest;
        let mut clashed = false;
        for variant in &declaration.variants {
            let Some(id) = resolved.enum_variant(owner, &variant.name.text) else {
                continue;
            };
            let Some(value) = self.number(owner, id) else {
                continue;
            };
            let newly_known =
                |id| previously_known.is_none_or(|known| !known.contains(&(owner, id)));
            let at = variant
                .value
                .as_ref()
                .map(expr_span)
                .unwrap_or(variant.name.span);
            // Discriminants are read in `i128`, so one from `2^63` to
            // `u64::MAX` counts on like any other (#421); past it is an error.
            if value > i128::from(u64::MAX) {
                if newly_known(id) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "`{}::{}` has the discriminant {value}, past the 64 bits a \
                             discriminant holds",
                            declaration.name.text, variant.name.text,
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(at),
                    );
                }
                continue;
            }
            // One 64-bit number per variant, signed or not: no reader could
            // tell -1 from `u64::MAX` in an enum that has both.
            if lowest.is_none_or(|(low, ..)| value < low) {
                lowest = Some((value, &variant.name.text, id));
            }
            if highest.is_none_or(|(high, ..)| value > high) {
                highest = Some((value, &variant.name.text, id));
            }
            let clash = lowest.zip(highest).filter(|((low, ..), (high, ..))| {
                *low < i128::from(i64::MIN) || *low < 0 && *high > i128::from(i64::MAX)
            });
            if let Some(((low, low_name, low_id), (high, high_name, high_id))) = clash {
                if !clashed && (newly_known(low_id) || newly_known(high_id)) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "`{}` has discriminants from {low} (`{low_name}`) to {high} \
                             (`{high_name}`), which no 64-bit number holds together",
                            declaration.name.text,
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(at),
                    );
                }
                clashed = true;
                continue;
            }
            if let Some((previous, previous_id)) = seen.insert(value, (&variant.name.text, id)) {
                if newly_known(id) || newly_known(previous_id) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "`{}::{}` and `{}::{previous}` both have the value {value}",
                            declaration.name.text, variant.name.text, declaration.name.text,
                        ))
                        .with_code(codes::DUPLICATE_ITEM)
                        .at(variant.name.span),
                    );
                }
            }
        }
    }

    /// After the last refinement, an explicit discriminant still unknown is
    /// not a constant integer (a string, a real, an array, a runtime call);
    /// it was skipped and numbering counted on past it (#480).
    fn check_unknown(
        &self,
        declaration: &EnumDecl,
        resolved: &Resolved,
        sink: &mut DiagnosticSink,
    ) {
        let Some(owner) = resolved.declared(declaration.name.span) else {
            return;
        };
        for variant in &declaration.variants {
            let Some(value) = &variant.value else {
                continue;
            };
            let Some(id) = resolved.enum_variant(owner, &variant.name.text) else {
                continue;
            };
            if self.number(owner, id).is_some() {
                continue;
            }
            let shown = crate::syntax::pretty::expr_string(value);
            // An integer literal past `i128` is past a discriminant's range,
            // not unknown (#475).
            let diagnostic = if matches!(value, Expr::Int { text, .. } if !text.contains('.')) {
                Diagnostic::error(format!(
                    "`{}::{}` has the discriminant {shown}, past the 64 bits a discriminant holds",
                    declaration.name.text, variant.name.text,
                ))
            } else {
                Diagnostic::error(format!(
                    "`{}::{}` has the discriminant `{shown}`, which is not a constant integer",
                    declaration.name.text, variant.name.text,
                ))
                .help("a discriminant is an integer literal or a constant integer expression")
            };
            sink.emit(
                diagnostic
                    .with_code(codes::TYPE_MISMATCH)
                    .at(expr_span(value)),
            );
        }
    }

    pub(crate) fn members(&self, owner: DefId) -> Option<&[(DefId, Option<i128>)]> {
        self.values.get(&owner).map(Vec::as_slice)
    }

    pub(crate) fn owners(&self) -> impl Iterator<Item = DefId> + '_ {
        self.values.keys().copied()
    }

    pub(crate) fn number(&self, owner: DefId, variant: DefId) -> Option<i128> {
        self.members(owner)?
            .iter()
            .find(|(id, _)| *id == variant)?
            .1
    }

    /// The 64-bit pattern of a variant's number ([`Self::word`]).
    pub(crate) fn value(&self, owner: DefId, variant: DefId) -> Option<u64> {
        Self::word(self.number(owner, variant)?)
    }

    /// A number as the 64 bits it is kept in, a negative one as its two's
    /// complement; `None` past them.
    pub(crate) fn word(number: i128) -> Option<u64> {
        let signed = || i64::try_from(number).ok().map(|number| number as u64);
        u64::try_from(number).ok().or_else(signed)
    }

    /// The bits a variant is stored in: a field that holds a code for each
    /// (`ir::storage`), whatever their numbers are. `None` while one of the
    /// numbers is unknown.
    pub(crate) fn width(&self, owner: DefId) -> Option<u32> {
        let members = self.members(owner)?;
        if members.iter().any(|(_, value)| value.is_none()) {
            return None;
        }
        let highest = members.len().saturating_sub(1);
        let bits = usize::BITS - highest.leading_zeros();
        Some(bits.max(1).next_power_of_two())
    }
}

/// Refine facts after semantic-preserving attribute/length normalization.
pub fn refresh_enum_values(
    modules: &[Module],
    resolved: &Resolved,
    typed: &mut Typed,
    sink: &mut DiagnosticSink,
) {
    if !typed.enum_values.has_unknown() {
        return;
    }
    // ponytail: reported only here, after the last refinement; a caller that
    // stops at `check` (no refresh) does not see non-constant discriminants.
    let known: HashSet<_> = typed
        .enum_values
        .values
        .iter()
        .flat_map(|(&owner, members)| {
            members
                .iter()
                .filter_map(move |(variant, value)| value.map(|_| (owner, *variant)))
        })
        .collect();
    let declarations = DeclarationIndex::collect(resolved, modules);
    let values = std::sync::Arc::make_mut(&mut typed.enum_values);
    values.refine(&declarations, None);
    // Diagnostics retain source order, independent of the fact table's hashing.
    for item in modules.iter().flat_map(|module| &module.items) {
        if let Item::Enum(declaration) = item {
            values.check_declaration(declaration, resolved, sink, Some(&known));
            values.check_unknown(declaration, resolved, sink);
        }
    }
}
