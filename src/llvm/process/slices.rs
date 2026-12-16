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

pub(super) fn reverse_bits<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let width = value.get_type().get_bit_width();
    let mut reversed = value.get_type().const_zero();
    for source in 0..width {
        let bit = extract_region(builder, value, source, 1)?;
        reversed = insert_region(builder, reversed, bit, width.checked_sub(source + 1)?, 1)?;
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
    let LayoutKind::Packed {
        width: base_width,
        range: Some(range),
        ..
    } = layout.kind
    else {
        return None;
    };
    let width = u32::try_from(left.abs_diff(right).checked_add(1)?).ok()?;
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
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let mut result = ty.const_zero();
    let step = if left <= right { 1i64 } else { -1i64 };
    let mut label = left;
    for position in 0..width {
        let source_position = packed_label_position(range, label)?;
        let destination = width.checked_sub(position + 1)?;
        let bit = extract_region(builder, source, source_position, 1)?;
        result = insert_region(builder, result, bit, destination, 1)?;
        if position + 1 != width {
            label = label.checked_add(step)?;
        }
    }
    Some(result)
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
    let symbols = design.enum_syms.get(element)?;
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
        let quoted = format!("'{character}'");
        let discriminant = symbols.iter().find_map(|(discriminant, symbol)| {
            (symbol == &quoted || symbol == &character.to_string()).then_some(*discriminant)
        })?;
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

/// `value` in each of the low `elements` nibbles of `ty`.
fn nibbles<'ctx>(ty: inkwell::types::IntType<'ctx>, elements: u32, value: u64) -> IntValue<'ctx> {
    let mut words = vec![0u64; ty.get_bit_width().div_ceil(64) as usize];
    for element in 0..elements {
        let bit = element * 4;
        words[(bit / 64) as usize] |= (value & 0xF) << (bit % 64);
    }
    ty.const_int_arbitrary_precision(&words)
}

/// Whether any of the low `elements` nibbles of `metadata` is an unknown
/// code. From four elements up this tests whole words: a nibble equals `u`
/// where `metadata ^ splat(u)` has a zero nibble, and `(y - 0x11..) & !y &
/// 0x88..` is nonzero exactly when `y` has one. Element by element, the
/// metavalue companion of every `unsigned<32>` addition in a debug testbench
/// built 160 compares and 160 `or`s.
pub(super) fn packed_meta_unknown<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    metadata: IntValue<'ctx>,
    elements: u32,
    encoding: &siox::ir::LogicEncoding,
) -> Option<IntValue<'ctx>> {
    let ty = metadata.get_type();
    if elements >= 4 && ty.get_bit_width() >= elements.checked_mul(4)? {
        let ones = nibbles(ty, elements, 1);
        let highs = nibbles(ty, elements, 8);
        let mut zeros = ty.const_zero();
        for unknown in &encoding.unknown {
            let y = builder
                .build_xor(
                    metadata,
                    nibbles(ty, elements, *unknown),
                    "pv.meta.unknown.diff",
                )
                .ok()?;
            let borrow = builder
                .build_int_sub(y, ones, "pv.meta.unknown.borrow")
                .ok()?;
            let flags = builder.build_not(y, "pv.meta.unknown.clear").ok()?;
            let flags = builder
                .build_and(borrow, flags, "pv.meta.unknown.flags")
                .ok()?;
            zeros = builder.build_or(zeros, flags, "pv.meta.unknown.any").ok()?;
        }
        let zeros = builder
            .build_and(zeros, highs, "pv.meta.unknown.high")
            .ok()?;
        return builder
            .build_int_compare(IntPredicate::NE, zeros, ty.const_zero(), "pv.meta.unknown")
            .ok();
    }
    let mut any = context.bool_type().const_zero();
    for position in 0..elements {
        let discriminant = extract_region(builder, metadata, position.checked_mul(4)?, 4)?;
        for unknown in &encoding.unknown {
            let equal = builder
                .build_int_compare(
                    IntPredicate::EQ,
                    discriminant,
                    discriminant.get_type().const_int(*unknown, false),
                    "pv.meta.unknown.member",
                )
                .ok()?;
            any = builder.build_or(any, equal, "pv.meta.unknown.any").ok()?;
        }
    }
    Some(any)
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
