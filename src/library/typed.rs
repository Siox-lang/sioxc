//! What a compiled library holds of [`Typed`]. A child of `types`, whose tables
//! are private to it.

use super::assignments::same_read;
use super::consteval::{Value, Wide};
use super::enum_values::EnumValues;
use super::*;
use crate::library::wire::{wire, Numbers, Reader, Wire, Writer};
use crate::library::Damage;

wire! {
    tables Typed {
        array_families, enum_values, expr_types, literal_elements, type_attr_reads,
        metadata_constants, promotions, conversions, array_from_calls, specialized_calls,
        covered_tuple_matches, stored_numbers, constructor_formats, partial_ranges, change_reads,
        shared_calls, slice_constants, packed_slices, fn_callees,
        instantiated_callees, testbench_only_fns, outside,
    }
    tables Outside {
        expr_types, literal_elements, type_attr_reads, metadata_constants, promotions,
        conversions, array_from_calls, specialized_calls, covered_tuple_matches,
        stored_numbers, constructor_formats, partial_ranges, change_reads, slice_constants, packed_slices,
    }
    struct Elsewhere {
        expr_types, literal_elements, type_attr_reads, metadata_constants, conversions,
        array_from_calls, specialized_calls, covered_tuple_matches, stored_numbers,
        constructor_formats, partial_ranges, change_reads, slice_constants, packed_slices, callees,
    }
    tables EnumValues { values }
    struct Conversion { source, target, function, target_key, source_key }
    struct ArrayFromCall { source, target, function }

    shared enum Ty {
        Integer, Natural, Real, Char, Named(definition, arguments),
        Array { elem, len, family, low }, Tuple(elements), Void, Error,
    }
    enum TypeArgument { Type(ty), Value(value) }
    enum Value {
        Integer(value), Wide(value), Natural(value), Real(value), Character(value),
        Enum { owner, discriminant }, Variant { owner, variant },
        Array { element, values, left, descending }, Record { owner, fields }, Tuple(values),
    }
}

/// What the instantiations a library makes of the generic bodies in *other*
/// libraries recorded there: the other half of what [`Typed::outside`] sets apart. A
/// program that uses the library lowers those bodies for it too, and does not check
/// what the library instantiates.
#[derive(Default)]
pub(crate) struct Elsewhere {
    expr_types: HashMap<Span, Option<Ty>>,
    literal_elements: HashMap<Span, Option<DefId>>,
    type_attr_reads: HashMap<Span, Option<Expr>>,
    metadata_constants: HashMap<Span, Option<i64>>,
    conversions: HashMap<Span, Option<Conversion>>,
    array_from_calls: HashMap<Span, Option<ArrayFromCall>>,
    specialized_calls: HashMap<Span, Option<DefId>>,
    covered_tuple_matches: HashMap<Span, Option<()>>,
    stored_numbers: HashMap<Span, Option<()>>,
    constructor_formats: HashMap<Span, Option<Expr>>,
    partial_ranges: HashMap<Span, Option<(i64, i64)>>,
    change_reads: HashMap<Span, Option<()>>,
    slice_constants: HashMap<Span, Option<i64>>,
    packed_slices: HashMap<Span, Option<()>>,
    callees: HashMap<DefId, Vec<DefId>>,
}

/// What a table holds now at the places outside the library that instantiations
/// changed.
fn changed<V, T>(
    before: &HashMap<Span, Option<V>>,
    numbers: &Numbers<'_>,
    now: impl Fn(&Span) -> Option<T>,
) -> HashMap<Span, Option<T>> {
    (before.keys())
        .filter(|span| span.is_own(numbers) == Some(false))
        .map(|span| (*span, now(span)))
        .collect()
}

/// Add an instantiation's facts as [`Recorded::merge`] does, `same` given, and
/// otherwise as [`Recorded::accept`] does: a body's own fact stays.
fn merge<V: Clone>(
    facts: &mut HashMap<Span, V>,
    outside: &mut HashMap<Span, Option<V>>,
    added: HashMap<Span, Option<V>>,
    same: Option<fn(&V, &V) -> bool>,
) {
    for (span, value) in added {
        let before = facts.get(&span);
        if before.is_some() && !outside.contains_key(&span) {
            continue;
        }
        let value = match (value, before, same) {
            (Some(value), Some(before), Some(same)) => match same(before, &value) {
                true => continue,
                false => None,
            },
            // Two instantiations disagreed here before.
            (Some(_), None, Some(_)) if outside.contains_key(&span) => continue,
            (value, _, _) => value,
        };
        outside.entry(span).or_insert(None);
        match value {
            Some(value) => facts.insert(span, value),
            None => facts.remove(&span),
        };
    }
}

fn merge_set(
    facts: &mut HashSet<Span>,
    outside: &mut HashMap<Span, Option<()>>,
    added: HashMap<Span, Option<()>>,
) {
    for (span, value) in added {
        if facts.contains(&span) && !outside.contains_key(&span) {
            continue;
        }
        outside.entry(span).or_insert(None);
        match value {
            Some(()) => facts.insert(span),
            None => facts.remove(&span),
        };
    }
}

impl Typed {
    pub(crate) fn elsewhere(&self, numbers: &Numbers<'_>) -> Elsewhere {
        macro_rules! table {
            ($name:ident) => {
                changed(&self.outside.$name, numbers, |span| {
                    self.$name.get(span).cloned()
                })
            };
        }
        macro_rules! set {
            ($name:ident) => {
                changed(&self.outside.$name, numbers, |span| {
                    self.$name.contains(span).then_some(())
                })
            };
        }
        Elsewhere {
            expr_types: table!(expr_types),
            literal_elements: table!(literal_elements),
            type_attr_reads: table!(type_attr_reads),
            metadata_constants: table!(metadata_constants),
            conversions: table!(conversions),
            array_from_calls: table!(array_from_calls),
            specialized_calls: table!(specialized_calls),
            covered_tuple_matches: set!(covered_tuple_matches),
            stored_numbers: set!(stored_numbers),
            constructor_formats: table!(constructor_formats),
            partial_ranges: table!(partial_ranges),
            change_reads: set!(change_reads),
            slice_constants: table!(slice_constants),
            packed_slices: set!(packed_slices),
            callees: (self.instantiated_callees.iter())
                .filter(|(function, _)| function.is_own(numbers) == Some(false))
                .map(|(function, callees)| (*function, callees.clone()))
                .collect(),
        }
    }

    /// Add what a library recorded elsewhere, once all of it is there.
    pub(crate) fn merge(&mut self, added: Elsewhere) {
        let outside = &mut *self.outside;
        macro_rules! merge {
            ($name:ident, $same:expr) => {
                merge(&mut self.$name, &mut outside.$name, added.$name, $same)
            };
        }
        macro_rules! merge_set {
            ($name:ident) => {
                merge_set(&mut self.$name, &mut outside.$name, added.$name)
            };
        }
        merge!(expr_types, Some(Ty::eq));
        merge!(literal_elements, None);
        merge!(type_attr_reads, Some(same_read));
        merge!(metadata_constants, None);
        merge!(conversions, None);
        merge!(array_from_calls, None);
        merge!(specialized_calls, Some(DefId::eq));
        merge_set!(covered_tuple_matches);
        merge_set!(stored_numbers);
        merge!(constructor_formats, None);
        merge!(partial_ranges, None);
        merge_set!(change_reads);
        merge!(slice_constants, None);
        merge_set!(packed_slices);
        for (function, callees) in added.callees {
            let known = self.instantiated_callees.entry(function).or_default();
            for callee in callees {
                if !known.contains(&callee) {
                    known.push(callee);
                }
            }
        }
    }
}

impl Wire for ConstantArgument {
    fn write(&self, w: &mut Writer<'_>) {
        self.value().write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Value::read(r).map(Self::from_value)
    }
}

impl Wire for Wide {
    fn write(&self, w: &mut Writer<'_>) {
        self.limbs().to_vec().write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Vec::read(r).map(|words| Self::from_words(&words))
    }
}
