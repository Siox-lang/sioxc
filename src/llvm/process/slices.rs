//! Layout slices and packed-bit extraction.

use super::*;

/// One recursively selected region within a packed process-frame value.
/// Aggregate children are laid out in source order from least-significant to
/// most-significant bits; this convention is internal to the design object.
#[derive(Clone, Copy)]
pub(super) struct LayoutSlice<'a> {
    pub(super) layout: &'a SourceLayout,
    pub(super) offset: u32,
    pub(super) width: u32,
}

pub(super) fn field_slice<'a>(layout: &'a SourceLayout, field: &str) -> Option<LayoutSlice<'a>> {
    let LayoutKind::Struct { fields, .. } = &layout.kind else {
        return None;
    };
    // A payload enum's variants all start right after its tag.
    let overlay = layout.is_overlay();
    let mut offset = 0u32;
    for (index, candidate) in fields.iter().enumerate() {
        let width = layout_width(&candidate.layout)?;
        if candidate.name == field {
            return Some(LayoutSlice {
                layout: &candidate.layout,
                offset,
                width,
            });
        }
        if !overlay || index == 0 {
            offset = offset.checked_add(width)?;
        }
    }
    None
}

pub(super) fn array_slice(layout: &SourceLayout, index: i64) -> Option<LayoutSlice<'_>> {
    let LayoutKind::Array {
        range: Some(range),
        element,
    } = &layout.kind
    else {
        return None;
    };
    let length = u32::try_from(range.len()?).ok()?;
    let position = if range.ascending() {
        index.checked_sub(range.left)?
    } else {
        range.left.checked_sub(index)?
    };
    let position = u32::try_from(position).ok()?;
    if position >= length {
        return None;
    }
    let width = layout_width(element)?;
    Some(LayoutSlice {
        layout: element,
        offset: position.checked_mul(width)?,
        width,
    })
}

pub(super) fn packed_label_position(range: LayoutRange, label: i64) -> Option<u32> {
    range.bit_position(label)
}

/// The elements a packed value keeps from label `left` to `right`.
pub(super) fn packed_span(layout: &SourceLayout, left: i64, right: i64) -> Option<ElementSpan> {
    let LayoutKind::Packed {
        field,
        range: Some(range),
        ..
    } = &layout.kind
    else {
        return None;
    };
    Some(ElementSpan {
        left: range.bit_position(left)?,
        right: range.bit_position(right)?,
        field: *field,
    })
}

/// `value` with its elements of `field` bits in the opposite order.
pub(super) fn reverse_elements<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    field: u32,
) -> Option<IntValue<'ctx>> {
    let width = value.get_type().get_bit_width();
    if !width.is_multiple_of(field) {
        return None;
    }
    let mut reversed = value.get_type().const_zero();
    for source in (0..width).step_by(field as usize) {
        let element = extract_region(builder, value, source, field)?;
        reversed = insert_region(builder, reversed, element, width - field - source, field)?;
    }
    Some(reversed)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn packed_slice_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    base: ProcessValueId,
    left: i64,
    right: i64,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let layout = process_value_layout(design, base)?;
    let span = packed_span(layout, left, right)?;
    let base_width = layout_width(layout)?;
    let source = process_value_at(
        context,
        module,
        builder,
        design,
        base,
        base_width,
        false,
        active,
        index_sites,
        cache,
    )?;
    let (_, low) = span.bits();
    let part = extract_region(builder, source, low, span.width())?;
    if span.reversed() {
        reverse_elements(builder, part, span.field)
    } else {
        Some(part)
    }
}

/// The code of the variant of `element` that a character names.
pub(super) fn character_code(design: &Design, element: &str, character: char) -> Option<u64> {
    let quoted = format!("'{character}'");
    let mut symbols = design.enum_syms.get(element)?.iter();
    symbols.find_map(|(code, symbol)| {
        (symbol == &quoted || symbol == &character.to_string()).then_some(*code)
    })
}

pub(super) fn packed_string_meta<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    text: &str,
    width: u32,
    element: &str,
    encoding: &siox::ir::LogicEncoding,
) -> Option<IntValue<'ctx>> {
    let characters = text.chars().collect::<Vec<_>>();
    if u32::try_from(characters.len()).ok()? != width {
        return None;
    }
    let meta_width = width.checked_mul(4)?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(meta_width)?)
        .ok()?;
    let nibble = context
        .custom_width_int_type(std::num::NonZeroU32::new(4)?)
        .ok()?;
    let mut result = ty.const_zero();
    for (position, character) in characters.into_iter().enumerate() {
        let discriminant = character_code(design, element, character)?;
        if encoding.binary.contains(&discriminant) {
            continue;
        }
        let source_position = u32::try_from(position).ok()?;
        let element_position = width.checked_sub(source_position.checked_add(1)?)?;
        result = insert_region(
            builder,
            result,
            nibble.const_int(discriminant, false),
            element_position.checked_mul(4)?,
            4,
        )?;
    }
    Some(result)
}

pub(super) fn packed_unknown_meta<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    elements: u32,
    encoding: &siox::ir::LogicEncoding,
) -> Option<IntValue<'ctx>> {
    let width = elements.checked_mul(4)?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let nibble = context
        .custom_width_int_type(std::num::NonZeroU32::new(4)?)
        .ok()?;
    let unknown = encoding.canonical_unknown()?;
    let mut result = ty.const_zero();
    for position in 0..elements {
        result = insert_region(
            builder,
            result,
            nibble.const_int(unknown, false),
            position.checked_mul(4)?,
            4,
        )?;
    }
    Some(result)
}
