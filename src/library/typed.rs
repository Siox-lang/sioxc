//! What a compiled library holds of [`Typed`]. A child of `types`, whose tables
//! are private to it.

use super::consteval::{Value, Wide};
use super::enum_values::EnumValues;
use super::*;
use crate::library::wire::{wire, Reader, Wire, Writer};
use crate::library::Damage;

wire! {
    tables Typed {
        array_families, enum_values, expr_types, literal_elements, type_attr_reads,
        metadata_constants, promotions, conversions, array_from_calls, specialized_calls,
        covered_tuple_matches, stored_numbers, constructor_formats, partial_ranges, change_reads,
        shared_calls, slice_constants, packed_slices, outside,
    }
    tables Outside {
        expr_types, literal_elements, type_attr_reads, metadata_constants, promotions,
        conversions, array_from_calls, specialized_calls, covered_tuple_matches,
        stored_numbers, constructor_formats, partial_ranges, change_reads, slice_constants, packed_slices,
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
