//! State globals: declaration, region reads and writes, stores, and range
//! checks.

use super::*;

/// Reject oversized companion frames before constructing any LLVM type.
/// The limit belongs to LLVM, not the language or the simulation word ABI.
pub(in crate::llvm) fn validate_metadata_widths(design: &Design) -> Result<(), String> {
    let check = |name: String, width: Option<u32>| {
        if let Some(width) = width.filter(|width| *width > super::super::emit::LLVM_MAX_INT_BITS) {
            return Err(format!("{name} needs a {width}-bit metadata frame, but this LLVM backend supports integer values up to {} bits", super::super::emit::LLVM_MAX_INT_BITS));
        }
        Ok(())
    };
    for storage in &design.process_ir.storages {
        check(
            format!("process storage `{}`", storage.name),
            storage_meta_width(design, storage.id),
        )?;
    }
    for process in &design.process_ir.processes {
        for local in &process.locals {
            check(
                format!("process {} local `{}`", process.id.0, local.name),
                local_meta_width(design, process.id, local.id),
            )?;
        }
    }
    for (index, _) in design.process_ir.values.iter().enumerate() {
        check(
            format!("process value {index}"),
            process_value_layout(design, ProcessValueId(index as u32))
                .and_then(|layout| layout_meta_width(design, layout)),
        )?;
    }
    Ok(())
}

/// The type a state of `width` bits is kept in.
pub(super) fn state_type(context: &Context, width: u32) -> inkwell::types::IntType<'_> {
    context
        .custom_width_int_type(std::num::NonZeroU32::new(width).expect("nonzero state width"))
        .expect("validated process state width")
}

/// What `process` keeps of its own, by name and width: its locals with their
/// companions, and where each of its loops is.
pub(super) fn process_state(design: &Design, process: &ProcessCfg) -> Vec<(String, u32)> {
    let mut state = Vec::new();
    for local in &process.locals {
        if let Some(width) = local_width(design, process.id, local.id) {
            state.push((local_state_name(process.id, local.id), width));
        }
        if let Some(width) = local_meta_width(design, process.id, local.id) {
            state.push((local_meta_name(process.id, local.id), width));
        }
    }
    for block in &process.blocks {
        let ProcessTerminator::For { iterable, .. } = &block.terminator else {
            continue;
        };
        let dynamic_string = dynamic_string_value(design, *iterable);
        let array = array_loop_shape(design, *iterable);
        if range_loop_bounds(design, *iterable).is_none() && array.is_none() && !dynamic_string {
            continue;
        }
        state.push((loop_active_name(process.id, block.id), 1));
        state.push((loop_cursor_name(process.id, block.id), 64));
        state.push((loop_end_name(process.id, block.id), 64));
        if let Some(ArrayLoop { layout, .. }) = array {
            if let Some(width) = layout_width(layout) {
                state.push((loop_iterable_name(process.id, block.id), width));
            }
            if let Some(width) = layout_meta_width(design, layout) {
                state.push((loop_iterable_meta_name(process.id, block.id), width));
            }
        } else if dynamic_string {
            state.push((loop_iterable_name(process.id, block.id), 64));
        }
    }
    state
}

/// Declare exact-width process frames before the design ABI is emitted. The
/// design reset/commit functions call the two internal helpers whose bodies
/// are filled after all Process IR metadata is available.
pub(in crate::llvm) fn declare_state<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    bodies: &SharedBodies,
) {
    let add_state = |name: &str, width: u32| {
        let ty = state_type(context, width);
        let global = module.add_global(ty, None, name);
        global.set_initializer(&ty.const_zero());
        global.set_linkage(Linkage::Internal);
    };
    let observed = observed_storages(design);
    let signals = signal_storages(design);
    for storage in &design.process_ir.storages {
        let snapshot = observed[storage.id.0 as usize];
        let seen = signals[storage.id.0 as usize];
        if let Some(width) = storage_state_width(design, storage.id) {
            add_state(&storage_state_name(storage.id), width);
            if snapshot {
                add_state(&storage_old_name(storage.id), width);
            }
            if seen {
                add_state(&storage_seen_name(storage.id), width);
            }
        }
        if let Some(width) = storage_meta_width(design, storage.id) {
            add_state(&storage_meta_name(storage.id), width);
            if snapshot {
                add_state(&storage_meta_old_name(storage.id), width);
            }
            if seen {
                add_state(&storage_meta_seen_name(storage.id), width);
            }
        }
    }
    for process in &design.process_ir.processes {
        if !bodies.keeps_state(process) {
            for (name, width) in process_state(design, process) {
                add_state(&name, width);
            }
        }
    }
    let storage_count = u32::try_from(design.process_ir.storages.len())
        .expect("ProcessStorageId is a u32 ABI index");
    let changed = context.i8_type().array_type(storage_count.max(1));
    let global = module.add_global(changed, None, "sx.process.storage.changed");
    global.set_initializer(&changed.const_zero());
    global.set_linkage(Linkage::Internal);
    let dirty = context.i8_type().array_type(storage_count.max(1));
    let global = module.add_global(dirty, None, "sx.process.storage.dirty");
    global.set_initializer(&dirty.const_zero());
    global.set_linkage(Linkage::Internal);

    module.add_function(
        "sx.process.reset",
        context
            .void_type()
            .fn_type(&[context.i32_type().into()], false),
        Some(Linkage::Internal),
    );
    module.add_function(
        "sx.process.commit.storage",
        context.void_type().fn_type(&[], false),
        Some(Linkage::Internal),
    );
}

/// Convert an integer to another exact LLVM width without changing its
/// unsigned bit pattern.
pub(super) fn fit<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let ty = value
        .get_type()
        .get_context()
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    match value.get_type().get_bit_width().cmp(&width) {
        std::cmp::Ordering::Less => builder.build_int_z_extend(value, ty, "pv.zx").ok(),
        std::cmp::Ordering::Greater => builder.build_int_truncate(value, ty, "pv.tr").ok(),
        std::cmp::Ordering::Equal => Some(value),
    }
}

/// Signed counterpart of [`fit`].
pub(super) fn fit_signed<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let ty = value
        .get_type()
        .get_context()
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    match value.get_type().get_bit_width().cmp(&width) {
        std::cmp::Ordering::Less => builder.build_int_s_extend(value, ty, "pv.sx").ok(),
        std::cmp::Ordering::Greater => builder.build_int_truncate(value, ty, "pv.tr").ok(),
        std::cmp::Ordering::Equal => Some(value),
    }
}

/// Extract one packed aggregate region. Offsets count from the least
/// significant bit of the object-owned process frame.
pub(super) fn extract_region<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    offset: u32,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let total = value.get_type().get_bit_width();
    if width == 0 || offset.checked_add(width)? > total {
        return None;
    }
    let shifted = if offset == 0 {
        value
    } else {
        builder
            .build_right_shift(
                value,
                value.get_type().const_int(u64::from(offset), false),
                false,
                "pv.aggregate.extract",
            )
            .ok()?
    };
    fit(builder, shifted, width)
}

/// Replace one packed aggregate region without disturbing neighbouring
/// fields/elements.
pub(super) fn insert_region<'ctx>(
    builder: &Builder<'ctx>,
    base: IntValue<'ctx>,
    part: IntValue<'ctx>,
    offset: u32,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let total = base.get_type().get_bit_width();
    if width == 0 || offset.checked_add(width)? > total {
        return None;
    }
    if offset == 0 && width == total {
        return fit(builder, part, total);
    }
    let ty = base.get_type();
    let low_mask = builder
        .build_right_shift(
            ty.const_all_ones(),
            ty.const_int(u64::from(total - width), false),
            false,
            "pv.aggregate.low_mask",
        )
        .ok()?;
    let mask = if offset == 0 {
        low_mask
    } else {
        builder
            .build_left_shift(
                low_mask,
                ty.const_int(u64::from(offset), false),
                "pv.aggregate.mask",
            )
            .ok()?
    };
    let cleared = builder
        .build_and(
            base,
            builder.build_not(mask, "pv.aggregate.keep").ok()?,
            "pv.aggregate.clear",
        )
        .ok()?;
    let part = fit(builder, part, total)?;
    let part = if offset == 0 {
        part
    } else {
        builder
            .build_left_shift(
                part,
                ty.const_int(u64::from(offset), false),
                "pv.aggregate.place",
            )
            .ok()?
    };
    builder.build_or(cleared, part, "pv.aggregate.insert").ok()
}

/// Variable-offset counterpart of [`extract_region`], at an offset that is a
/// multiple of `2^aligned`. The caller derives a bounded offset from the
/// selected layout before extracting a region. Of a wide base it reads the
/// word that holds the region, and the next only when the region can reach
/// into it; a base only in registers keeps the shift then, which costs less
/// than two lanes.
pub(super) fn extract_dynamic_aligned<'ctx>(
    builder: &Builder<'ctx>,
    base: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    aligned: u32,
) -> Option<IntValue<'ctx>> {
    if base.get_type().get_bit_width() > NARROW_BITS && width <= super::super::ABI_WORD_BITS {
        let straddle = can_straddle(width, aligned);
        let loaded = base
            .as_instruction()
            .is_some_and(|base| base.get_opcode() == inkwell::values::InstructionOpcode::Load);
        if !straddle || loaded {
            let words = Words::of(builder, base)?;
            return read_window(builder, &words, offset, width, straddle, true);
        }
    }
    let offset = fit(builder, offset, base.get_type().get_bit_width())?;
    let shifted = builder
        .build_right_shift(base, offset, false, "pv.dynamic.extract")
        .ok()?;
    fit(builder, shifted, width)
}

/// Element `position` of the constant `table`, `width` bits each, read from
/// a constant array of its elements: one load whatever the table's size,
/// where a shift through its words grew with the words it has. The array is
/// named by what it holds, so each read of the same table shares it.
pub(super) fn constant_table_element<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    table: IntValue<'ctx>,
    position: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    use inkwell::values::BasicValue;
    use std::hash::{Hash, Hasher};
    let ty = table.get_type();
    let total = ty.get_bit_width();
    if !table.is_const()
        || width == 0
        || width > super::super::ABI_WORD_BITS
        || !total.is_multiple_of(width)
    {
        return None;
    }
    let storage = context
        .custom_width_int_type(std::num::NonZeroU32::new(width.next_power_of_two().max(8))?)
        .ok()?;
    let mask = u64::MAX >> (64 - width);
    // Constant operands fold: no instruction is built.
    let values = (0..total / width)
        .map(|element| {
            let shifted = builder
                .build_right_shift(
                    table,
                    ty.const_int(u64::from(element * width), false),
                    false,
                    "",
                )
                .ok()?;
            let word = builder
                .build_int_truncate_or_bit_cast(shifted, context.i64_type(), "")
                .ok()?;
            Some(word.get_zero_extended_constant()? & mask)
        })
        .collect::<Option<Vec<u64>>>()?;
    let elements: Vec<IntValue<'ctx>> = (values.iter())
        .map(|value| storage.const_int(*value, false))
        .collect();
    let array = storage.const_array(&elements);
    let mut hasher = std::hash::DefaultHasher::new();
    (width, &values).hash(&mut hasher);
    let name = format!("sx.table.{:016x}", hasher.finish());
    let global = match module.get_global(&name) {
        Some(global) => global
            .get_initializer()
            .filter(|held| *held == array.as_basic_value_enum())
            .map(|_| global)?,
        None => {
            let global = module.add_global(array.get_type(), None, &name);
            global.set_initializer(&array);
            global.set_constant(true);
            global.set_linkage(Linkage::Private);
            global.set_unnamed_addr(true);
            global
        }
    };
    let position = fit(builder, position, 64)?;
    let pointer = unsafe {
        builder
            .build_in_bounds_gep(
                array.get_type(),
                global.as_pointer_value(),
                &[context.i64_type().const_zero(), position],
                "pv.table.pointer",
            )
            .ok()?
    };
    let element = builder
        .build_load(storage, pointer, "pv.table.element")
        .ok()?
        .into_int_value();
    fit(builder, element, width)
}

/// Variable-offset counterpart of [`insert_region`]. `offset` is already
/// bounded by the place layout, so neither shift can reach the root width.
pub(super) fn insert_dynamic_region<'ctx>(
    builder: &Builder<'ctx>,
    base: IntValue<'ctx>,
    part: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    insert_dynamic_aligned(builder, base, part, offset, width, 0)
}

/// [`insert_dynamic_region`] at an offset that is a multiple of
/// `2^aligned`. Of a wide base it changes the word that holds the region,
/// and the next only when the region can reach into it.
pub(super) fn insert_dynamic_aligned<'ctx>(
    builder: &Builder<'ctx>,
    base: IntValue<'ctx>,
    part: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    aligned: u32,
) -> Option<IntValue<'ctx>> {
    let total = base.get_type().get_bit_width();
    if width == 0 || width > total || offset.get_type() != base.get_type() {
        return None;
    }
    if total > NARROW_BITS && width <= super::super::ABI_WORD_BITS {
        let straddle = can_straddle(width, aligned);
        return write_window(builder, base, part, offset, width, straddle);
    }
    let ty = base.get_type();
    let low_mask = builder
        .build_right_shift(
            ty.const_all_ones(),
            ty.const_int(u64::from(total - width), false),
            false,
            "pv.dynamic.low_mask",
        )
        .ok()?;
    // A part no wider than its region has no bits past it to clear.
    let narrow = part.get_type().get_bit_width() <= width;
    let part = fit(builder, part, total)?;
    let part = if narrow {
        part
    } else {
        builder
            .build_and(part, low_mask, "pv.dynamic.part.masked")
            .ok()?
    };
    let placed = builder
        .build_left_shift(part, offset, "pv.dynamic.place")
        .ok()?;
    // Nothing of a zero base is kept.
    if base.is_null() {
        return Some(placed);
    }
    let mask = builder
        .build_left_shift(low_mask, offset, "pv.dynamic.mask")
        .ok()?;
    let cleared = builder
        .build_and(
            base,
            builder.build_not(mask, "pv.dynamic.keep").ok()?,
            "pv.dynamic.clear",
        )
        .ok()?;
    builder.build_or(cleared, placed, "pv.dynamic.insert").ok()
}

/// The type of a companion of `elements`.
pub(super) fn companion_type(
    context: &Context,
    elements: u32,
) -> Option<inkwell::types::IntType<'_>> {
    let width = std::num::NonZeroU32::new(companion_width(elements)?)?;
    context.custom_width_int_type(width).ok()
}

/// How many elements `companion` is of.
fn companion_elements(companion: IntValue<'_>) -> Option<u32> {
    let (width, one) = (companion.get_type().get_bit_width(), companion_width(1)?);
    width.is_multiple_of(one).then_some(width / one)
}

/// The companion of `elements` that are all known, in the context of another.
fn known_beside<'ctx>(companion: IntValue<'ctx>, elements: u32) -> Option<IntValue<'ctx>> {
    let width = std::num::NonZeroU32::new(companion_width(elements)?)?;
    let context = companion.get_type().get_context();
    Some(context.custom_width_int_type(width).ok()?.const_zero())
}

/// [`companion_parts`] with the parts that lie side by side in both
/// companions joined: all of a companion is one part, whatever its layout.
fn joined_parts(total: u32, offset: u32, width: u32) -> Vec<CompanionPart> {
    let mut joined: Vec<CompanionPart> = Vec::new();
    for part in companion_parts(total, offset, width) {
        match joined.last_mut() {
            Some(last)
                if last.whole + last.width == part.whole
                    && last.alone + last.width == part.alone =>
            {
                last.width += part.width;
            }
            _ => joined.push(part),
        }
    }
    joined
}

/// Pieces of bits, each with the bit it starts at, side by side in one value
/// of `ty`. They do not overlap, and what none covers is zero.
fn gathered<'ctx>(
    builder: &Builder<'ctx>,
    ty: inkwell::types::IntType<'ctx>,
    pieces: impl IntoIterator<Item = Option<(IntValue<'ctx>, u32)>>,
) -> Option<IntValue<'ctx>> {
    let mut gathered: Option<IntValue<'ctx>> = None;
    for piece in pieces {
        let (bits, at) = piece?;
        let bits = fit(builder, bits, ty.get_bit_width())?;
        let bits = match at {
            0 => bits,
            _ => (builder.build_left_shift(
                bits,
                ty.const_int(u64::from(at), false),
                "pv.meta.place",
            ))
            .ok()?,
        };
        gathered = Some(match gathered {
            Some(gathered) => builder.build_or(gathered, bits, "pv.meta.join").ok()?,
            None => bits,
        });
    }
    Some(gathered.unwrap_or_else(|| ty.const_zero()))
}

/// The companion of the `width` elements from `offset` on.
pub(super) fn extract_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    offset: u32,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let total = companion_elements(companion)?;
    let ty = known_beside(companion, width)?.get_type();
    let pieces = joined_parts(total, offset, width).into_iter().map(|part| {
        let bits = extract_region(builder, companion, part.whole, part.width)?;
        Some((bits, part.alone))
    });
    gathered(builder, ty, pieces)
}

/// `companion` with `part` for its elements from `offset` on. One mask clears
/// every place the part goes to.
pub(super) fn insert_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    part: IntValue<'ctx>,
    offset: u32,
) -> Option<IntValue<'ctx>> {
    let (total, width) = (companion_elements(companion)?, companion_elements(part)?);
    if offset == 0 && width == total {
        return Some(part);
    }
    let ty = companion.get_type();
    let places = joined_parts(total, offset, width);
    let pieces = places.iter().map(|place| {
        let bits = extract_region(builder, part, place.alone, place.width)?;
        Some((bits, place.whole))
    });
    let placed = gathered(builder, ty, pieces)?;
    let mask = group_mask(GROUPS, total, offset, width);
    let keep = ty.const_int_arbitrary_precision(&mask).const_not();
    let cleared = builder.build_and(companion, keep, "pv.meta.clear").ok()?;
    builder.build_or(cleared, placed, "pv.meta.insert").ok()
}

/// Where a companion as wide as `position` has a part that starts at `whole`
/// when its elements are the first, for those from `position` on: a group
/// has one bit of each element.
fn companion_offset<'ctx>(
    builder: &Builder<'ctx>,
    position: IntValue<'ctx>,
    part: CompanionPart,
) -> Option<IntValue<'ctx>> {
    if part.whole == 0 {
        return Some(position);
    }
    let start = position.get_type().const_int(u64::from(part.whole), false);
    builder
        .build_int_add(position, start, "pv.meta.offset")
        .ok()
}

/// Variable-position counterpart of [`extract_companion`].
pub(super) fn extract_dynamic_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    position: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let total = companion_elements(companion)?;
    // Widened before scaling: position 1 of two is one bit wide.
    let position = fit(builder, position, companion.get_type().get_bit_width())?;
    let ty = known_beside(companion, width)?.get_type();
    let pieces = companion_parts(total, 0, width).map(|part| {
        let offset = companion_offset(builder, position, part)?;
        let bits = extract_dynamic_aligned(builder, companion, offset, part.width, 0)?;
        Some((bits, part.alone))
    });
    gathered(builder, ty, pieces)
}

/// [`extract_dynamic_companion`] of the companion of `total` elements that
/// `words` holds: only the words of the parts read are.
pub(super) fn extract_companion_words<'ctx>(
    builder: &Builder<'ctx>,
    words: &Words<'ctx>,
    total: u32,
    position: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let position = fit(builder, position, super::super::ABI_WORD_BITS)?;
    let ty = position
        .get_type()
        .get_context()
        .custom_width_int_type(std::num::NonZeroU32::new(companion_width(width)?)?)
        .ok()?;
    // Each part is read from the words of its own group, when one starts a
    // word: a group is a part of the companion that LLVM loads alone.
    let group = companion_width(total)? / GROUPS;
    let pieces = companion_parts(total, 0, width).map(|part| {
        let start = part.whole - part.whole % group;
        let (words, start) = match words.narrow(start, group) {
            Some(words) => (words, start),
            None => (*words, 0),
        };
        let within = CompanionPart {
            whole: part.whole - start,
            ..part
        };
        let offset = companion_offset(builder, position, within)?;
        let straddle = can_straddle(part.width, 0);
        let bits = read_window(builder, &words, offset, part.width, straddle, true)?;
        Some((bits, part.alone))
    });
    gathered(builder, ty, pieces)
}

/// Variable-position counterpart of [`insert_companion`].
pub(super) fn insert_dynamic_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    part: IntValue<'ctx>,
    position: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let (total, width) = (companion_elements(companion)?, companion_elements(part)?);
    let position = fit(builder, position, companion.get_type().get_bit_width())?;
    // The groups go to places apart: into a zero companion they are joined,
    // with no place of one to clear for the next.
    let zero = companion.is_null();
    let mut result = companion;
    for (at, place) in companion_parts(total, 0, width).enumerate() {
        let offset = companion_offset(builder, position, place)?;
        let bits = extract_region(builder, part, place.alone, place.width)?;
        result = match (zero, at) {
            (true, 0) | (false, _) => {
                insert_dynamic_aligned(builder, result, bits, offset, place.width, 0)?
            }
            (true, _) => {
                let placed =
                    insert_dynamic_aligned(builder, companion, bits, offset, place.width, 0)?;
                builder.build_or(result, placed, "pv.meta.join").ok()?
            }
        };
    }
    Some(result)
}

/// Every group of `companion` changed on its own, into one of `elements`.
fn change_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    elements: u32,
    mut change: impl FnMut(IntValue<'ctx>) -> Option<IntValue<'ctx>>,
) -> Option<IntValue<'ctx>> {
    let total = companion_elements(companion)?;
    let ty = known_beside(companion, elements)?.get_type();
    let into = companion_parts(elements, 0, elements);
    let groups = companion_parts(total, 0, total)
        .zip(into)
        .map(|(from, into)| {
            let group = extract_region(builder, companion, from.whole, from.width)?;
            Some((change(group)?, into.whole))
        });
    gathered(builder, ty, groups)
}

/// The one value that all of `parts` are, where there are several: `[v; N]`.
pub(super) fn repeated(parts: &[ProcessValueId]) -> Option<ProcessValueId> {
    let (first, rest) = parts.split_first()?;
    (!rest.is_empty() && rest.iter().all(|part| part == first)).then_some(*first)
}

/// `part` side by side `count` times: as many steps as `count` has bits, where
/// each inserted on its own would copy the whole every time.
pub(super) fn repeat_region<'ctx>(
    builder: &Builder<'ctx>,
    part: IntValue<'ctx>,
    count: u32,
) -> Option<IntValue<'ctx>> {
    let width = part.get_type().get_bit_width();
    let total = std::num::NonZeroU32::new(width.checked_mul(count)?)?;
    let ty = (part.get_type().get_context())
        .custom_width_int_type(total)
        .ok()?;
    let mut filled = fit(builder, part, total.get())?;
    let mut have = 1;
    while have < count {
        let by = ty.const_int(u64::from(width) * u64::from(have), false);
        let more = builder
            .build_left_shift(filled, by, "pv.repeat.place")
            .ok()?;
        filled = builder.build_or(filled, more, "pv.repeat").ok()?;
        have = have.saturating_mul(2);
    }
    Some(filled)
}

/// [`repeat_region`] of a companion.
pub(super) fn repeat_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    count: u32,
) -> Option<IntValue<'ctx>> {
    let elements = companion_elements(companion)?.checked_mul(count)?;
    change_companion(builder, companion, elements, |group| {
        repeat_region(builder, group, count)
    })
}

/// `companion` cut to `elements`, or with known ones above its own.
pub(super) fn resize_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    elements: u32,
) -> Option<IntValue<'ctx>> {
    if companion_elements(companion)? == elements {
        return Some(companion);
    }
    change_companion(builder, companion, elements, |group| {
        fit(builder, group, elements)
    })
}

/// `companion` with its elements, `field` bits of value each, in the opposite
/// order.
pub(super) fn reverse_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    field: u32,
) -> Option<IntValue<'ctx>> {
    change_companion(
        builder,
        companion,
        companion_elements(companion)?,
        |group| reverse_elements(builder, group, field),
    )
}

/// `companion` after its vector is shifted by `amount`: known elements come in,
/// or the sign's in an arithmetic shift.
pub(super) fn shift_companion<'ctx>(
    builder: &Builder<'ctx>,
    companion: IntValue<'ctx>,
    operation: &ProcessBinaryOp,
    amount: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let elements = companion_elements(companion)?;
    change_companion(builder, companion, elements, |group| {
        shift_elements(builder, group, operation, amount)
    })
}

/// A value plane shifted as [`shift_companion`] shifts the companion beside it.
pub(super) fn shift_plane<'ctx>(
    builder: &Builder<'ctx>,
    plane: IntValue<'ctx>,
    operation: &ProcessBinaryOp,
    amount: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    shift_elements(builder, plane, operation, amount)
}

/// `group`, with a bit for each element, shifted by `amount` elements.
fn shift_elements<'ctx>(
    builder: &Builder<'ctx>,
    group: IntValue<'ctx>,
    operation: &ProcessBinaryOp,
    amount: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let ty = group.get_type();
    let elements = ty.get_bit_width();
    // A shift by the full width is poison in LLVM: everything is shifted out.
    // Compared before it is cut to the group: few bits do not hold every count.
    let wide = amount.get_type().get_bit_width().max(u32::BITS);
    let amount = fit(builder, amount, wide)?;
    let count = amount.get_type().const_int(u64::from(elements), false);
    let all = builder
        .build_int_compare(IntPredicate::UGE, amount, count, "pv.meta.shift.all")
        .ok()?;
    let select = |then, other| {
        let selected = builder.build_select(all, then, other, "pv.meta.shift");
        selected.ok().map(|value| value.into_int_value())
    };
    let amount = select(amount.get_type().const_zero(), amount)?;
    let amount = fit(builder, amount, ty.get_bit_width())?;
    let shifted = match operation {
        ProcessBinaryOp::Shl => builder.build_left_shift(group, amount, "pv.meta.shl"),
        _ => builder.build_right_shift(group, amount, false, "pv.meta.shr"),
    };
    let shifted = shifted.ok()?;
    if *operation != ProcessBinaryOp::ArithmeticShr {
        return select(ty.const_zero(), shifted);
    }
    let top = ty.get_bit_width().checked_sub(1)?;
    let sign = fit(
        builder,
        extract_region(builder, group, top, 1)?,
        ty.get_bit_width(),
    )?;
    let fill = builder
        .build_int_mul(sign, ty.const_all_ones(), "pv.meta.ashr.fill")
        .ok()?;
    let kept = builder
        .build_right_shift(ty.const_all_ones(), amount, false, "pv.meta.ashr.kept")
        .ok()?;
    let vacated = builder.build_not(kept, "pv.meta.ashr.vacated").ok()?;
    let entered = builder
        .build_and(fill, vacated, "pv.meta.ashr.entered")
        .ok()?;
    let moved = builder.build_or(shifted, entered, "pv.meta.ashr").ok()?;
    select(fill, moved)
}

/// Build the recursive language default into the same packed frame used for
/// aggregate locals/storage. Leaf defaults still come from std-owned metadata.
pub(super) fn layout_default_value<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    layout: &SourceLayout,
) -> Option<IntValue<'ctx>> {
    let width = layout_width(layout)?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    if layout.composite_element().is_some() {
        return composite_default(context, builder, design, layout);
    }
    match &layout.kind {
        // Each element is a code of its enum, and starts as the default one.
        LayoutKind::Packed {
            field,
            element_enum: Some(element),
            ..
        } if *field > 1 => {
            let default = design.new_defaults.get(element).copied().unwrap_or(0);
            let element = context
                .custom_width_int_type(std::num::NonZeroU32::new(*field)?)
                .ok()?
                .const_int(default, false);
            let mut value = ty.const_zero();
            for offset in (0..width).step_by(*field as usize) {
                value = insert_region(builder, value, element, offset, *field)?;
            }
            Some(value)
        }
        LayoutKind::Packed {
            family,
            element_enum: Some(element),
            ..
        } if !design.new_defaults.contains_key(family) => {
            Some(if design.element_default_bit(element) {
                ty.const_all_ones()
            } else {
                ty.const_zero()
            })
        }
        LayoutKind::Scalar { .. } | LayoutKind::Packed { .. } | LayoutKind::Opaque { .. } => {
            Some(ty.const_int(layout_default(design, Some(layout)), false))
        }
        LayoutKind::Array {
            range: Some(range),
            element,
        } => {
            let element_width = layout_width(element)?;
            let element = layout_default_value(context, builder, design, element)?;
            let mut value = ty.const_zero();
            for position in 0..u32::try_from(range.len()?).ok()? {
                value = insert_region(
                    builder,
                    value,
                    element,
                    position.checked_mul(element_width)?,
                    element_width,
                )?;
            }
            Some(value)
        }
        LayoutKind::Struct { fields, .. } => {
            let mut value = ty.const_zero();
            // A payload enum's variants overlap: the first, which the tag's
            // default names, goes in last.
            let order: Vec<&siox::ir::LayoutField> = if layout.is_overlay() {
                fields.iter().rev().collect()
            } else {
                fields.iter().collect()
            };
            for field in order {
                let selected = field_slice(layout, &field.name)?;
                value = insert_region(
                    builder,
                    value,
                    layout_default_value(context, builder, design, &field.layout)?,
                    selected.offset,
                    selected.width,
                )?;
            }
            Some(value)
        }
        // A runtime handle (a `Vec` or `String` field) starts as handle
        // zero: the empty store.
        LayoutKind::Array { range: None, .. } => Some(ty.const_zero()),
    }
}

/// Read one scalar signal value through a word accessor and reconstruct its
/// exact LLVM integer. The current plane uses the stable design ABI; old/event
/// accessors remain internal to the emitted design object.
pub(super) fn signal_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[siox::ir::SignalId],
    state: ProcessSignalState,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let [signal] = signals else {
        return None;
    };
    let signal_width = match state {
        ProcessSignalState::Current | ProcessSignalState::Old => design.signal_width(*signal)?,
        ProcessSignalState::Event => 1,
    };
    let value_type = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let read = module.get_function(match state {
        ProcessSignalState::Current => "sx_read_word",
        ProcessSignalState::Old => "sx.process.read.old",
        ProcessSignalState::Event => "sx.process.read.event",
    })?;
    let mut value = value_type.const_zero();
    // Never request or shift a word whose first bit lies outside the result.
    // A malformed hand-built IR can disagree with the signal width; treating
    // the result width as the cap keeps that mismatch from producing LLVM
    // shift poison before validation grows a stronger shape check.
    for word in 0..super::super::words_for(signal_width.min(width)) {
        let call = builder
            .build_call(
                read,
                &[
                    signal_operand(builder, *signal).into(),
                    context.i32_type().const_int(u64::from(word), false).into(),
                ],
                "pv.word",
            )
            .ok()?
            .try_as_basic_value();
        let raw = match call {
            inkwell::values::ValueKind::Basic(value) => value.into_int_value(),
            _ => return None,
        };
        let placed = fit(builder, raw, width)?;
        let offset = word.checked_mul(super::super::ABI_WORD_BITS)?;
        let placed = if offset == 0 {
            placed
        } else {
            builder
                .build_left_shift(
                    placed,
                    value_type.const_int(u64::from(offset), false),
                    "pv.place",
                )
                .ok()?
        };
        // The first word is the value so far, which is no join.
        value = match word {
            0 => placed,
            _ => builder.build_or(value, placed, "pv.join").ok()?,
        };
    }
    Some(value)
}

/// What `signal` has now, in `width` bits. A value moved as memory is read
/// where it lies: word by word it was a call for each, in one block, which took
/// LLVM the square of their number.
pub(super) fn current_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    planes: &StatePlanes,
    signal: SignalId,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let state = ProcessSignalState::Current;
    if super::super::wide::in_memory(design.signal_width(signal)?) {
        let operand = signal_operand(builder, signal);
        let value = signal_in_place(
            context, module, builder, design, planes, signal, operand, state,
        )?;
        return fit(builder, value, width);
    }
    signal_value(context, module, builder, design, &[signal], state, width)
}

/// Where each signal's state lies in the state planes, for a process to read
/// it in place rather than through the object ABI's word accessors.
pub(in crate::llvm) struct StatePlanes {
    /// Each signal's word and shift in the packed planes.
    #[cfg(feature = "bitpack")]
    slots: Vec<(u32, u32)>,
}

impl StatePlanes {
    pub(in crate::llvm) fn new(#[allow(unused_variables)] design: &Design) -> Self {
        Self {
            #[cfg(feature = "bitpack")]
            slots: super::super::emit::pack_layout(design).0,
        }
    }
}

/// The entry of the signal `operand` in the table `name`, as an `i64`.
fn signal_entry<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
    operand: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let table = module.get_global(name)?.as_pointer_value();
    fit(builder, signal_entry_at(builder, table, operand)?, 64)
}

/// The entry `at` of `table`, which has one there, as an `i32`.
fn signal_entry_at<'ctx>(
    builder: &Builder<'ctx>,
    table: PointerValue<'ctx>,
    at: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let i32 = at.get_type();
    // SAFETY: the caller asks for an entry the table has.
    let entry = unsafe { builder.build_in_bounds_gep(i32, table, &[at], "pv.entry.ptr") }.ok()?;
    let entry = builder.build_load(i32, entry, "pv.entry").ok()?;
    Some(entry.into_int_value())
}

/// Read `signal`'s `state` where it lies, as the integer of its own width, or
/// that of the signal like it which `operand` is the id of.
/// A slot wider than the signal holds zeros above it (every writer extends
/// with zeros), which the load tells LLVM. Through `sx_read_word` it was a
/// call, a round trip through `i64`, and a mask LLVM could not drop.
#[allow(clippy::too_many_arguments)]
fn signal_in_place<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    #[allow(unused_variables)] planes: &StatePlanes,
    signal: SignalId,
    operand: IntValue<'ctx>,
    state: ProcessSignalState,
) -> Option<IntValue<'ctx>> {
    // An element's position may fold to a number: it is that signal then.
    let signal = match operand.get_zero_extended_constant() {
        Some(id) => SignalId(u32::try_from(id).ok()?),
        None => signal,
    };
    let plane = module.get_global(match state {
        ProcessSignalState::Current => "cur",
        ProcessSignalState::Old => "old",
        ProcessSignalState::Event => "event",
    })?;
    let bits = match state {
        ProcessSignalState::Current | ProcessSignalState::Old => design.signal_width(signal)?,
        ProcessSignalState::Event => 1,
    };
    #[cfg(not(feature = "bitpack"))]
    {
        let inkwell::types::AnyTypeEnum::StructType(planes) = plane.get_value_type() else {
            return None;
        };
        let slot = planes.get_field_type_at_index(signal.0)?.into_int_type();
        let pointer = if operand.is_const() {
            builder
                .build_struct_gep(planes, plane.as_pointer_value(), signal.0, "pv.slot")
                .ok()?
        } else {
            let offset = signal_entry(module, builder, "sx.signal.offset", operand)?;
            // SAFETY: the table has the offset of a field of the plane.
            unsafe {
                builder.build_in_bounds_gep(
                    context.i8_type(),
                    plane.as_pointer_value(),
                    &[offset],
                    "pv.slot",
                )
            }
            .ok()?
        };
        let value = builder
            .build_load(slot, pointer, "pv.signal")
            .ok()?
            .into_int_value();
        let load = value.as_instruction()?;
        // Packed fields need not have their integer type's alignment.
        load.set_alignment(1).ok()?;
        if bits < slot.get_bit_width() {
            let range = context.metadata_node(&[
                slot.const_zero().into(),
                slot.const_int(1 << bits, false).into(),
            ]);
            load.set_metadata(range, context.get_kind_id("range"))
                .ok()?;
        }
        fit(builder, value, bits)
    }
    #[cfg(feature = "bitpack")]
    {
        let inkwell::types::AnyTypeEnum::ArrayType(words) = plane.get_value_type() else {
            return None;
        };
        let i64 = context.i64_type();
        let constant = |value: u32| i64.const_int(u64::from(value), false);
        // The word and the bit in it, the table's entry being both in one.
        // A signal of more than a word starts one.
        let (first, shift) = match (operand.is_const(), state) {
            (true, ProcessSignalState::Event) => (constant(signal.0 / 64), constant(signal.0 % 64)),
            (true, _) => {
                let (first, shift) = *planes.slots.get(signal.0 as usize)?;
                (constant(first), constant(shift))
            }
            (false, _) => {
                let place = match state {
                    ProcessSignalState::Event => fit(builder, operand, 64)?,
                    _ => signal_entry(module, builder, "sx.signal.place", operand)?,
                };
                let first = builder
                    .build_right_shift(place, constant(6), false, "pv.word.at")
                    .ok()?;
                let shift = match bits {
                    0..=64 => builder.build_and(place, constant(63), "pv.bit").ok()?,
                    _ => constant(0),
                };
                (first, shift)
            }
        };
        let word = |chunk: u32| -> Option<IntValue<'ctx>> {
            let index = match chunk {
                0 => first,
                _ => builder
                    .build_int_add(first, constant(chunk), "pv.word.at")
                    .ok()?,
            };
            // SAFETY: the signal's words lie within the plane.
            let pointer = unsafe {
                builder.build_in_bounds_gep(
                    words,
                    plane.as_pointer_value(),
                    &[i64.const_zero(), index],
                    "pv.word.ptr",
                )
            }
            .ok()?;
            Some(
                builder
                    .build_load(i64, pointer, "pv.word")
                    .ok()?
                    .into_int_value(),
            )
        };
        // Its words lie side by side, as one integer of them does.
        if super::super::wide::in_memory(bits) && cfg!(target_endian = "little") {
            let whole = context
                .custom_width_int_type(std::num::NonZeroU32::new(bits)?)
                .ok()?;
            // SAFETY: the signal's words lie within the plane.
            let pointer = unsafe {
                builder.build_in_bounds_gep(
                    words,
                    plane.as_pointer_value(),
                    &[i64.const_zero(), first],
                    "pv.word.ptr",
                )
            }
            .ok()?;
            let value = builder.build_load(whole, pointer, "pv.signal").ok()?;
            let value = value.into_int_value();
            value.as_instruction()?.set_alignment(8).ok()?;
            return Some(value);
        }
        let mut value = None;
        for chunk in 0..bits.div_ceil(64) {
            let part = fit(builder, word(chunk)?, bits.max(64))?;
            let part = match chunk {
                0 => part,
                _ => builder
                    .build_left_shift(
                        part,
                        part.get_type().const_int(u64::from(chunk) * 64, false),
                        "pv.place",
                    )
                    .ok()?,
            };
            value = Some(match value {
                Some(value) => builder.build_or(value, part, "pv.join").ok()?,
                None => part,
            });
        }
        let value = match shift.get_zero_extended_constant() {
            Some(0) => value?,
            _ => builder
                .build_right_shift(value?, shift, false, "pv.down")
                .ok()?,
        };
        // The signal's bits alone: those above belong to its neighbours.
        fit(builder, value, bits)
    }
}

/// Whether `signals`, the elements of an array, have ids one after another:
/// the id of an element is then the first one's and its position. In a shared
/// body it is so in all the processes or in none (`shared::Node`).
pub(super) fn consecutive(signals: &[SignalId]) -> bool {
    (signals.windows(2)).all(|pair| pair[0].0.checked_add(1) == Some(pair[1].0))
}

/// The id of the element at `position` of an array whose elements are
/// `signals` of their own.
pub(super) fn element_operand<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signals: &[SignalId],
    position: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let position = fit(builder, position, 32)?;
    let first = signal_operand(builder, *signals.first()?);
    if consecutive(signals) {
        return (builder.build_int_add(first, position, "pv.element.signal")).ok();
    }
    // Connected elsewhere, each may be any signal: these ids are the same in
    // every process that shares the body, and none is an argument.
    if !(signals.iter()).all(|signal| signal_operand(builder, *signal).is_const()) {
        return None;
    }
    let ids: Vec<u32> = signals.iter().map(|signal| signal.0).collect();
    entry_of(module, builder, &ids, position)
}

/// The one of `entries` at `position`: computed where each is as far from the
/// one before, as the same signal of each instance is, or else from a table.
pub(super) fn entry_of<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    entries: &[u32],
    position: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let i32 = position.get_type();
    let number = |entry: u32| i32.const_int(u64::from(entry), false);
    if let Some(at) = position.get_zero_extended_constant() {
        return Some(number(*entries.get(at as usize)?));
    }
    let first = *entries.first()?;
    let step = entries.get(1).map_or(0, |next| next.wrapping_sub(first));
    if (entries.windows(2)).all(|pair| pair[1].wrapping_sub(pair[0]) == step) {
        let from_first = builder.build_int_mul(position, number(step), "pv.element.step");
        let from_first = from_first.ok()?;
        return (builder.build_int_add(number(first), from_first, "pv.element.at")).ok();
    }
    let table = i32.const_array(
        &entries
            .iter()
            .map(|&entry| number(entry))
            .collect::<Vec<_>>(),
    );
    let global = module.add_global(table.get_type(), None, "sx.elements");
    global.set_initializer(&table);
    global.set_constant(true);
    global.set_linkage(Linkage::Private);
    global.set_unnamed_addr(true);
    signal_entry_at(builder, global.as_pointer_value(), position)
}

/// Read the element at `position` of an array whose elements are `signals` of
/// their own, all like the first, where it lies.
#[allow(clippy::too_many_arguments)]
pub(super) fn element_signal_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    planes: &StatePlanes,
    signals: &[SignalId],
    state: ProcessSignalState,
    position: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let first = *signals.first()?;
    let operand = element_operand(module, builder, signals, position)?;
    signal_in_place(
        context, module, builder, design, planes, first, operand, state,
    )
}

/// Read all of the element at `position` of the array `base`, laid out as
/// `layout`, where each element is several signals, as the ports of an instance
/// are: each of them alone, where it lies. The companion of the element with
/// `companion`. `None` where they are not such signals; nothing is written then.
#[allow(clippy::too_many_arguments)]
pub(super) fn element_signals_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    planes: Option<&StatePlanes>,
    base: ProcessValueId,
    layout: &SourceLayout,
    position: IntValue<'ctx>,
    companion: bool,
) -> Option<IntValue<'ctx>> {
    let planes = planes?;
    let value = design.process_ir.values.get(base.0 as usize)?;
    let ProcessValueKind::Signal { signals, state } = &value.kind else {
        return None;
    };
    let LayoutKind::Array {
        range: Some(range),
        element,
    } = &layout.kind
    else {
        return None;
    };
    let count = usize::try_from(range.len()?).ok()?;
    let width = layout_width(element)?;
    if count < 2
        || signals.is_empty()
        || !signals.len().is_multiple_of(count)
        || *state == ProcessSignalState::Event
        || layout_width(layout)? <= NARROW_BITS
        || layout.holds_overlay()
        // The signals of a process that shares its body are its own.
        || !(signals.iter()).all(|signal| signal_operand(builder, *signal).is_const())
    {
        return None;
    }
    let each = signals.len() / count;
    let mut parts = Vec::with_capacity(each);
    let mut offset = 0u32;
    for first in 0..each {
        let mut like: Vec<SignalId> = signals[first..].iter().copied().step_by(each).collect();
        let bits = design.signal_width(like[0])?;
        let at = offset;
        offset = offset.checked_add(bits)?;
        if companion {
            let codes: Vec<SignalId> = (like.iter())
                .filter_map(|signal| design.meta_of.get(&signal.0).copied().map(SignalId))
                .collect();
            match codes.len() {
                0 => continue,
                all if all == count => like = codes,
                _ => return None,
            }
        }
        let held = design.signal_width(like[0]);
        if (like.iter()).any(|signal| design.signal_width(*signal) != held)
            || companion && held != companion_width(bits)
        {
            return None;
        }
        parts.push((at, like));
    }
    if offset != width {
        return None;
    }
    let whole = if companion {
        companion_width(width)?
    } else {
        width
    };
    let mut read = state_type(context, whole).const_zero();
    for (at, like) in parts {
        let part = element_signal_value(
            context, module, builder, design, planes, &like, *state, position,
        )?;
        read = match companion {
            true => insert_companion(builder, read, part, at)?,
            false => insert_region(builder, read, part, at, part.get_type().get_bit_width())?,
        };
    }
    Some(read)
}

/// Read a signal once per state epoch, even when different canonical leaves
/// name it. Reads contain no source checks; those stay at their expression
/// sites and retain branch activity in the surrounding value cache. Read in
/// place, it is loaded once whatever widths it is read at; the entry of
/// width 0 is the signal as loaded.
#[allow(clippy::too_many_arguments)]
pub(super) fn cached_signal_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    state: ProcessSignalState,
    width: u32,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let [signal] = signals else {
        return None;
    };
    let key = (*signal, state, width);
    if let Some(value) = cache.signals.get(&key).copied() {
        return Some(value);
    }
    let value = match cache.planes {
        Some(planes) => {
            let loaded = match cache.signals.get(&(*signal, state, 0)).copied() {
                Some(loaded) => loaded,
                None => {
                    let operand = signal_operand(builder, *signal);
                    let loaded = signal_in_place(
                        context, module, builder, design, planes, *signal, operand, state,
                    )?;
                    cache.signals.insert((*signal, state, 0), loaded);
                    loaded
                }
            };
            fit(builder, loaded, width)?
        }
        None => signal_value(context, module, builder, design, signals, state, width)?,
    };
    cache.signals.insert(key, value);
    Some(value)
}

/// Emit `true` when a comparison operand contains one of the std-declared
/// unknown logic discriminants, which its companion tells. Weak `L`/`H` values
/// are deliberately excluded because the `LogicEncoding` contract does not list
/// them in `unknown`.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_meta_operand_unknown<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    if matches!(
        &value.kind,
        ProcessValueKind::Number(_)
            | ProcessValueKind::Given(_)
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
    ) {
        return Some(context.bool_type().const_zero());
    }
    let layout = process_value_layout(design, id)?;
    let (elements, encoding) = packed_logic_layout(design, layout)?;
    let packed = process_packed_meta_in_layout(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
    )?;
    packed_meta_unknown(context, builder, packed, elements, encoding)
}

/// As [`process_meta_operand_unknown`], and `None` too for a value known to
/// hold no metavalue (a literal, a vector with no plane for them): what reads
/// such a value has nothing to test.
#[allow(clippy::too_many_arguments)]
pub(super) fn meta_operand_unknown<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    process_meta_operand_unknown(
        context,
        module,
        builder,
        design,
        id,
        active,
        index_sites,
        cache,
    )
    // Known where it is built: a constant without metavalues has none, but
    // `integer(K)` of one that holds an `X` is 0 too.
    .filter(|unknown| unknown.get_zero_extended_constant() != Some(0))
}

pub(super) fn state_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    Some(
        builder
            .build_load(ty, state_slot(module, builder, name)?.0, "pv.state")
            .ok()?
            .into_int_value(),
    )
}

pub(super) fn process_storage_state_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
    state: ProcessSignalState,
    width: u32,
) -> Option<IntValue<'ctx>> {
    match state {
        ProcessSignalState::Current => None,
        ProcessSignalState::Old => {
            let stored_width = storage_state_width(design, storage)?;
            let value = state_value(
                context,
                module,
                builder,
                &storage_old_name(storage),
                stored_width,
            )?;
            let signed = design
                .process_ir
                .storages
                .get(storage.0 as usize)
                .is_some_and(|storage| {
                    storage.layout.as_ref().map_or_else(
                        || {
                            storage
                                .ty
                                .as_ref()
                                .is_some_and(|ty| process_type_is_signed(design, ty))
                        },
                        process_layout_is_signed,
                    )
                });
            if signed {
                fit_signed(builder, value, width)
            } else {
                fit(builder, value, width)
            }
        }
        ProcessSignalState::Event if width == 1 => {
            let changed = builder
                .build_load(
                    context.i8_type(),
                    storage_changed_ptr(
                        context,
                        module,
                        builder,
                        u32::try_from(design.process_ir.storages.len()).ok()?,
                        storage.0,
                    ),
                    "pv.storage.event",
                )
                .ok()?
                .into_int_value();
            builder
                .build_int_compare(
                    IntPredicate::NE,
                    changed,
                    context.i8_type().const_zero(),
                    "pv.storage.changed",
                )
                .ok()
        }
        ProcessSignalState::Event => None,
    }
}

pub(super) fn store_state<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
    width: u32,
    value: IntValue<'ctx>,
) -> Option<()> {
    let value = fit(builder, value, width)?;
    builder
        .build_store(state_slot(module, builder, name)?.0, value)
        .ok()?;
    Some(())
}

pub(super) fn stage_signal<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: SignalId,
    value: IntValue<'ctx>,
) -> Option<()> {
    stage_signal_at(module, builder, signal_operand(builder, signal), value)
}

/// [`stage_signal`] of the signal whose id is `signal`.
pub(super) fn stage_signal_at<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: IntValue<'ctx>,
    value: IntValue<'ctx>,
) -> Option<()> {
    let width = value.get_type().get_bit_width();
    let stage = module.get_function(&format!("sx.process.stage.i{width}"))?;
    builder
        .build_call(stage, &[signal.into(), value.into()], "")
        .ok()?;
    Some(())
}

/// Merge selected bits into the signal's pending value and return the complete
/// staged result. The emitted helper chooses committed state for the first
/// write in a delta and pending state for subsequent scalar-lane writes.
pub(super) fn stage_signal_masked<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: SignalId,
    value: IntValue<'ctx>,
    mask: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let width = value.get_type().get_bit_width();
    let function = module.get_function(&format!("sx.process.stage.masked.i{width}"))?;
    let signal = signal_operand(builder, signal);
    match builder
        .build_call(
            function,
            &[signal.into(), value.into(), mask.into()],
            "process.masked.stage",
        )
        .ok()?
        .try_as_basic_value()
    {
        inkwell::values::ValueKind::Basic(value) => Some(value.into_int_value()),
        _ => None,
    }
}

thread_local! {
    /// How many index, arithmetic and immediate range latches this thread
    /// has emitted.
    static LATCHES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// How many index, arithmetic and immediate range latches have been
/// emitted here: those emitted since the last test are tested before an
/// effect and after each instruction ([`stop_on_failure`], #903). Counted by thread, as an instruction is
/// emitted on one: another design compiled beside this one, or another
/// codegen unit of it, emits its own.
pub(super) fn latches_emitted() -> u32 {
    LATCHES.with(std::cell::Cell::get)
}

/// Count one more latch emitted ([`latches_emitted`]).
pub(super) fn latch_emitted() {
    LATCHES.with(|latches| latches.set(latches.get().wrapping_add(1)));
}

/// Set by a write to a ranged signal, local or testbench storage that left
/// the range, so its process stops after it; and by an assert that failed in
/// a body, for what called it.
pub(super) const PROCESS_STOP: &str = "process_stop";

pub(in crate::llvm) fn process_stop<'ctx>(module: &Module<'ctx>) -> PointerValue<'ctx> {
    let stop = module.get_global(PROCESS_STOP).unwrap_or_else(|| {
        let i32 = module.get_context().i32_type();
        let stop = module.add_global(i32, None, PROCESS_STOP);
        stop.set_initializer(&i32.const_zero());
        stop.set_linkage(Linkage::Internal);
        stop
    });
    stop.as_pointer_value()
}

/// Have what called the body being written leave too.
pub(super) fn stop_process<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
) -> Option<()> {
    let set = context.i32_type().const_int(1, false);
    builder.build_store(process_stop(module), set).ok()?;
    Some(())
}

/// Give the next test a stop of its own, once every process is emitted: one
/// left set ended that test at its first check, and passed it.
pub(super) fn reset_process_stop(context: &Context, module: &Module<'_>) {
    let Some(stop) = module.get_global(PROCESS_STOP) else {
        return;
    };
    let end = module
        .get_function("sx.process.reset")
        .and_then(|reset| reset.get_last_basic_block()?.get_terminator())
        .expect("the reset is emitted before the processes");
    let builder = context.create_builder();
    builder.position_before(&end);
    builder
        .build_store(stop.as_pointer_value(), context.i32_type().const_zero())
        .unwrap();
}

/// Leave the entry through `failed` when an index or arithmetic check has
/// latched, or a write that takes effect at once left its range: a later
/// write, print or loop test would run on the stand-in value, and a `while`
/// over it never reached the scheduler that reports it (#903).
pub(super) fn exit_on_latched_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    failed: inkwell::basic_block::BasicBlock<'ctx>,
) -> Option<()> {
    let i32 = context.i32_type();
    let mut any = None;
    for name in ["index_error", "arith_error", PROCESS_STOP] {
        let Some(global) = module.get_global(name) else {
            continue;
        };
        let value = builder
            .build_load(i32, global.as_pointer_value(), "pv.latched")
            .ok()?
            .into_int_value();
        let set = builder
            .build_int_compare(IntPredicate::NE, value, i32.const_zero(), "pv.latched.set")
            .ok()?;
        any = Some(match any {
            Some(any) => builder.build_or(any, set, "pv.latched.any").ok()?,
            None => set,
        });
    }
    let Some(any) = any else {
        return Some(());
    };
    let function = builder.get_insert_block()?.get_parent()?;
    let continuation = context.append_basic_block(function, "latched.clear");
    builder
        .build_conditional_branch(any, failed, continuation)
        .ok()?;
    builder.position_at_end(continuation);
    Some(())
}

/// Record the first checked-index failure in the same globals used by the
/// established hardware emitter. `active` preserves source control flow when
/// LLVM eagerly computes both operands of a value-level `select`.
pub(super) fn latch_index_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    valid: IntValue<'ctx>,
    offending: IntValue<'ctx>,
    active: Option<IntValue<'ctx>>,
    site: IntValue<'ctx>,
) -> Option<()> {
    if active.is_some_and(|active| active.get_zero_extended_constant() == Some(0)) {
        return Some(());
    }
    let invalid = builder.build_not(valid, "pv.index.invalid").ok()?;
    record_index_failure(context, module, builder, invalid, offending, active, site)
}

/// Record the first index outside its labels: `offending` at `site`, where
/// `invalid` holds.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_index_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    invalid: IntValue<'ctx>,
    offending: IntValue<'ctx>,
    active: Option<IntValue<'ctx>>,
    site: IntValue<'ctx>,
) -> Option<()> {
    // Inactive reads cannot latch an error. Avoid even writing the unchanged
    // error state, including read-only debugger inspection of captured places.
    if active.is_some_and(|active| active.get_zero_extended_constant() == Some(0)) {
        return Some(());
    }
    latch_emitted();
    let invalid = match active {
        Some(active) => builder.build_and(active, invalid, "pv.index.active").ok()?,
        None => invalid,
    };
    let i32 = context.i32_type();
    let error = module.get_global("index_error")?.as_pointer_value();
    let previous = builder
        .build_load(i32, error, "pv.index.previous")
        .ok()?
        .into_int_value();
    let empty = builder
        .build_int_compare(
            IntPredicate::EQ,
            previous,
            i32.const_zero(),
            "pv.index.empty",
        )
        .ok()?;
    let record = builder.build_and(empty, invalid, "pv.index.record").ok()?;
    let next = builder
        .build_select(record, site, previous, "pv.index.next")
        .ok()?
        .into_int_value();
    builder.build_store(error, next).ok()?;

    let offending = fit_signed(builder, offending, 64)?;
    let value = module.get_global("index_value")?.as_pointer_value();
    let previous = builder
        .build_load(context.i64_type(), value, "pv.index.value.previous")
        .ok()?
        .into_int_value();
    let next = builder
        .build_select(record, offending, previous, "pv.index.value.next")
        .ok()?
        .into_int_value();
    builder.build_store(value, next).ok()?;
    Some(())
}

/// What a mathematical value's failed arithmetic did, as the runtime reports
/// it (`sx_arith_kind`).
#[derive(Clone, Copy)]
pub(super) enum ArithmeticFailure {
    /// The result does not fit the type (`integer` beyond 64 bits).
    Overflow = 1,
    /// A division or remainder by zero.
    DivisionByZero = 2,
    /// The result does not fit `natural` (negative, or 2^64 and beyond).
    NaturalRange = 3,
    /// A number does not fit the vector it is stored in.
    VectorRange = 4,
}

/// Record the first active arithmetic failure: `failed` at the arithmetic
/// site of `span`. An unselected branch's arithmetic, evaluated eagerly,
/// cannot latch, as with an index failure.
#[allow(clippy::too_many_arguments)]
pub(super) fn latch_arithmetic_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    failed: IntValue<'ctx>,
    kind: ArithmeticFailure,
    active: Option<IntValue<'ctx>>,
    span: siox::diag::Span,
) -> Option<()> {
    if active.is_some_and(|active| active.get_zero_extended_constant() == Some(0)) {
        return Some(());
    }
    let Some(site) = arithmetic_site(context, builder, design, span) else {
        return Some(());
    };
    let kind = context.i32_type().const_int(kind as u64, false);
    record_arithmetic_failure(context, module, builder, failed, [site, kind], active)
}

/// Record the failure at the site and of the kind `failure`, unless one is
/// recorded already.
pub(super) fn record_arithmetic_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    failed: IntValue<'ctx>,
    failure: [IntValue<'ctx>; 2],
    active: Option<IntValue<'ctx>>,
) -> Option<()> {
    if active.is_some_and(|active| active.get_zero_extended_constant() == Some(0)) {
        return Some(());
    }
    latch_emitted();
    let failed = match active {
        Some(active) => builder.build_and(active, failed, "pv.arith.active").ok()?,
        None => failed,
    };
    let [site, kind] = failure;
    builder
        .build_call(
            failure_recorder(context, module)?,
            &[failed.into(), site.into(), kind.into()],
            "",
        )
        .ok()?;
    Some(())
}

/// `sx.arith.check(failed, site, kind)`: a check is one line of the code that
/// makes it, and reads and writes memory only when it fails.
fn failure_recorder<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Option<FunctionValue<'ctx>> {
    const NAME: &str = "sx.arith.check";
    if let Some(function) = module.get_function(NAME) {
        return Some(function);
    }
    let i32 = context.i32_type();
    let function = module.add_function(
        NAME,
        context
            .void_type()
            .fn_type(&[context.bool_type().into(), i32.into(), i32.into()], false),
        Some(inkwell::module::Linkage::Internal),
    );
    add_function_attributes(context, function, &["alwaysinline", "nounwind"]);
    let [failed, site, kind] = [0, 1, 2].map(|index| {
        function
            .get_nth_param(index)
            .map(|value| value.into_int_value())
    });
    let [entry, first, record, done] = ["entry", "failed", "record", "done"]
        .map(|name| context.append_basic_block(function, name));
    let error = module.get_global("arith_error")?.as_pointer_value();
    let builder = context.create_builder();
    builder.position_at_end(entry);
    let branch = builder
        .build_conditional_branch(failed?, first, done)
        .ok()?;
    expect_taken(context, branch, false);
    builder.position_at_end(first);
    let previous = builder.build_load(i32, error, "previous").ok()?;
    let empty = builder
        .build_int_compare(
            IntPredicate::EQ,
            previous.into_int_value(),
            i32.const_zero(),
            "empty",
        )
        .ok()?;
    builder.build_conditional_branch(empty, record, done).ok()?;
    builder.position_at_end(record);
    builder.build_store(error, site?).ok()?;
    let kinds = module.get_global("arith_kind")?.as_pointer_value();
    builder.build_store(kinds, kind?).ok()?;
    builder.build_unconditional_branch(done).ok()?;
    builder.position_at_end(done);
    builder.build_return(None).ok()?;
    Some(function)
}

/// The number `value` is for the range check of `signal`. Bits no wider than
/// the signal are its own: they have a sign only when its range has negative
/// numbers. `integer<0..3>` holds `3` as `11`, which is not `-1`.
pub(super) fn range_candidate<'ctx>(
    builder: &Builder<'ctx>,
    signal: &siox::ir::Signal,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let width = value.get_type().get_bit_width();
    let negative = width > signal.width || signal.range.is_none_or(|(left, _)| left < 0);
    if signal.integer && negative {
        fit_signed(builder, value, width.max(64))
    } else {
        fit(builder, value, width.max(64))
    }
}

/// Check the number `value` written to the ranged `signal` against its
/// range, where it is written at `span`: outside it, the first such failure
/// is recorded and the process stops at its next effect, whatever it would
/// have assigned after (`sx.process.check.range`).
#[allow(clippy::too_many_arguments)]
pub(super) fn latch_range_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signal: SignalId,
    value: IntValue<'ctx>,
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    design.signals.get(signal.0 as usize)?.range?;
    let site = range_site(context, builder, design, span, range_sites);
    latch_range_failure_at(
        module,
        builder,
        signal_operand(builder, signal),
        value,
        site,
    )
}

/// [`latch_range_failure`] of the signal whose id is `signal`.
pub(super) fn latch_range_failure_at<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: IntValue<'ctx>,
    value: IntValue<'ctx>,
    site: IntValue<'ctx>,
) -> Option<()> {
    let value = fit_signed(builder, value, 64)?;
    let check = module.get_function(crate::llvm::emit::RANGE_CHECK)?;
    builder
        .build_call(check, &[signal.into(), value.into(), site.into()], "")
        .ok()?;
    latch_emitted();
    Some(())
}

/// A constant inside `low..=high`, or an unsigned vector whose every value is:
/// `unsigned<3>` indexing eight labels from 0.
fn index_never_fails(design: &Design, index: ProcessValueId, low: i64, high: i64) -> bool {
    let Some(value) = design.process_ir.values.get(index.0 as usize) else {
        return false;
    };
    if let ProcessValueKind::Number(siox::ir::ProcessNumber::Integer(words)) = &value.kind {
        return words.iter().skip(1).all(|word| *word == 0)
            && i64::try_from(words.first().copied().unwrap_or(0))
                .is_ok_and(|index| (low..=high).contains(&index));
    }
    if let ProcessValueKind::Given(index) = value.kind {
        return (low..=high).contains(&index);
    }
    let vector = matches!(
        &value.ty,
        Some(siox::types::Ty::Array { family: Some(_), len, .. })
            if Some(*len) == value.bit_width
    ) || matches!(
        super::value_types::process_value_layout(design, index).map(|layout| &layout.kind),
        Some(LayoutKind::Packed { width, .. }) if Some(*width) == value.bit_width
    );
    let unsigned_vector = vector && !super::value_types::process_value_is_signed(design, index);
    unsigned_vector
        && value
            .bit_width
            .filter(|width| *width < 63)
            .is_some_and(|width| low <= 0 && high >= (1_i64 << width) - 1)
}

/// Whether mathematical arithmetic can fail at run time, so an unselected
/// path must not evaluate it: an `integer` division fails on a zero
/// divisor, and a `real` converted to an `integer` can lie beyond it.
/// `real` arithmetic is IEEE-754, as VHDL's: infinity and NaN are values.
///
/// `integer` and `natural` `+ - *` fail where the result leaves 64 bits.
pub(in crate::llvm) fn arithmetic_can_fail(
    design: &Design,
    value: &siox::ir::ProcessValue,
) -> bool {
    // A hardware `natural` is known by its layout.
    crate::ir::overflow::arithmetic_can_fail(&design.process_ir, value, |id| {
        matches!(
            super::value_types::process_value_layout(design, id).map(|layout| &layout.kind),
            Some(LayoutKind::Scalar {
                domain: siox::ir::ScalarDomain::Natural,
                ..
            })
        )
    })
}

/// Compute which arena nodes need their source activity predicate: checked
/// accesses and host/foreign effects must be inert on unselected paths.
/// One shared table serves every process/block in the module.
pub(super) fn activity_sensitive_process_values(design: &Design) -> Vec<bool> {
    let mut checked = Vec::with_capacity(design.process_ir.values.len());
    let has = |activity_sensitive: &[bool], id: ProcessValueId| {
        activity_sensitive
            .get(id.0 as usize)
            .copied()
            .unwrap_or(false)
    };
    for value in &design.process_ir.values {
        let contains = match &value.kind {
            // An index that cannot leave the declared labels never fails, so
            // its check needs no activity. Keyed by activity, each loop
            // iteration that read the previous one's result (`if r == 255 {
            // r = k; }` over `v[k]`) doubled LLVM lowering: eight took 7 GB.
            ProcessValueKind::CheckedIndex {
                index, left, right, ..
            } => !index_never_fails(design, *index, (*left).min(*right), (*left).max(*right)),
            ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::HostCall { .. }
            | ProcessValueKind::BodyCall { .. }
            | ProcessValueKind::Format { .. } => true,
            ProcessValueKind::Parameter { .. } => false,
            _ if arithmetic_can_fail(design, value) => true,
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. }
            | ProcessValueKind::TableLookup { index: base, .. }
            | ProcessValueKind::Unary { operand: base, .. }
            | ProcessValueKind::RawResize { operand: base } => has(&checked, *base),
            ProcessValueKind::InlineCall {
                operand,
                given,
                written,
                ..
            } => (given.iter().chain(written))
                .chain(std::iter::once(operand))
                .any(|value| has(&checked, *value)),
            ProcessValueKind::Index { base, index }
            | ProcessValueKind::Binary {
                left: base,
                right: index,
                ..
            } => has(&checked, *base) || has(&checked, *index),
            ProcessValueKind::Range { left, right } => left
                .iter()
                .chain(right)
                .copied()
                .any(|value| has(&checked, value)),
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => [*condition, *then_value, *else_value]
                .into_iter()
                .any(|value| has(&checked, value)),
            ProcessValueKind::MetaCompare {
                operands, inner, ..
            } => operands
                .iter()
                .copied()
                .chain(std::iter::once(*inner))
                .any(|value| has(&checked, value)),
            ProcessValueKind::Match { scrutinee, arms } => {
                has(&checked, *scrutinee) || arms.iter().any(|arm| has(&checked, arm.value))
            }
            // A call runs only where its selection reaches it: a recursive
            // call evaluated on an unselected path would never end.
            ProcessValueKind::Call { .. } => true,
            ProcessValueKind::SharedCall { arguments, .. } => {
                selected_call(design, &value.kind)
                    || failing_call(design, &value.kind)
                    || arguments.iter().any(|value| has(&checked, *value))
            }
            ProcessValueKind::Construct { fields, spread, .. } => fields
                .iter()
                .filter_map(|field| field.value)
                .chain(spread.iter().copied())
                .any(|value| has(&checked, value)),
            ProcessValueKind::Concat(values) | ProcessValueKind::Array(values) => {
                values.iter().any(|value| has(&checked, *value))
            }
            ProcessValueKind::Number(_)
            | ProcessValueKind::Given(_)
            | ProcessValueKind::Suffixed { .. }
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
            | ProcessValueKind::String(_)
            | ProcessValueKind::Local { .. }
            | ProcessValueKind::Storage(_)
            | ProcessValueKind::StorageState { .. }
            | ProcessValueKind::Signal { .. }
            | ProcessValueKind::Definition(_)
            | ProcessValueKind::Intrinsic(_)
            | ProcessValueKind::Associated { .. }
            | ProcessValueKind::Default
            | ProcessValueKind::Attribute { .. }
            | ProcessValueKind::Invalid => false,
        };
        checked.push(contains);
    }
    checked
}

/// Keep of what each call evaluates beside its result (`given`, `written`)
/// what needs it. Lowering listed all that may fail; here the ranges are
/// known. What is read before anything else can fail, by what follows it, is
/// evaluated there and needs no place of its own.
pub(in crate::llvm) fn settle_given(design: &mut Design) {
    let beside = |value: &siox::ir::ProcessValue| match &value.kind {
        ProcessValueKind::InlineCall { given, written, .. } => given.len() + written.len(),
        _ => 0,
    };
    let calls: Vec<usize> = (design.process_ir.values.iter().enumerate())
        .filter(|(_, value)| beside(value) != 0)
        .map(|(index, _)| index)
        .collect();
    if calls.is_empty() {
        return;
    }
    let own: Vec<bool> = (design.process_ir.values.iter())
        .map(|value| match &value.kind {
            ProcessValueKind::CheckedIndex {
                index, left, right, ..
            } => !index_never_fails(design, *index, (*left).min(*right), (*left).max(*right)),
            kind => {
                super::functions::selected_call(design, kind) || arithmetic_can_fail(design, value)
            }
        })
        .collect();
    // Operands come first.
    let mut holds = own.clone();
    for id in 0..holds.len() {
        holds[id] |= crate::ir::any_process_value_dependency(
            &design.process_ir.values[id].kind,
            |operand| holds[operand.0 as usize],
        );
    }
    for call in calls {
        let ProcessValueKind::InlineCall {
            operand,
            given,
            written,
            ..
        } = &design.process_ir.values[call].kind
        else {
            continue;
        };
        // What follows the value in question, and what is kept of it.
        let mut rest = std::collections::VecDeque::from([*operand]);
        let mut keep = |list: &[ProcessValueId]| {
            let mut kept = Vec::new();
            for value in list.iter().rev().copied() {
                if !holds[value.0 as usize] {
                    continue;
                }
                let first = (rest.iter())
                    .map(|next| first_check(design, *next, value, &own, &holds))
                    .find(|first| *first != First::Nothing);
                if first != Some(First::Value) {
                    rest.push_front(value);
                    kept.insert(0, value);
                }
            }
            kept
        };
        let kept_written = keep(written);
        let kept_given = keep(given);
        if let ProcessValueKind::InlineCall { given, written, .. } =
            &mut design.process_ir.values[call].kind
        {
            (*given, *written) = (kept_given, kept_written);
        }
    }
}

/// What evaluating a value comes to first.
#[derive(Clone, Copy, PartialEq)]
enum First {
    /// The value asked for.
    Value,
    /// A check outside it, or what cannot be told.
    Check,
    /// Neither.
    Nothing,
}

/// Whether evaluating `from` comes to `value` before any check outside it, on
/// every path. `own` are the operations that can fail, `holds` what holds one.
fn first_check(
    design: &Design,
    from: ProcessValueId,
    value: ProcessValueId,
    own: &[bool],
    holds: &[bool],
) -> First {
    // ponytail: a larger value is not told apart.
    const NODES: usize = 256;
    let mut known = siox::diag::FastMap::default();
    known.insert(value, First::Value);
    let mut pending = vec![from];
    while let Some(id) = pending.last().copied() {
        if known.contains_key(&id) {
            pending.pop();
            continue;
        }
        if known.len() > NODES {
            return First::Check;
        }
        // `value` holds a check, so what holds none does not read it.
        if !holds[id.0 as usize] {
            known.insert(id, First::Nothing);
            continue;
        }
        let kind = &design.process_ir.values[id.0 as usize].kind;
        let operands = crate::ir::process_value_dependencies(kind);
        let open = pending.len();
        pending.extend((operands.iter().copied()).filter(|id| !known.contains_key(id)));
        if pending.len() != open {
            continue;
        }
        let of = |id: &ProcessValueId| known[id];
        // What is read on some path only is known when it holds nothing.
        let sometimes = |ids: &[ProcessValueId]| match ids.iter().all(|id| of(id) == First::Nothing)
        {
            true => First::Nothing,
            false => First::Check,
        };
        let then = |first: First, next: &dyn Fn() -> First| match first {
            First::Nothing => next(),
            first => first,
        };
        let read = match kind {
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => then(of(condition), &|| match (of(then_value), of(else_value)) {
                (left, right) if left == right => left,
                _ => First::Check,
            }),
            ProcessValueKind::Match { scrutinee, arms } => then(of(scrutinee), &|| {
                sometimes(&arms.iter().map(|arm| arm.value).collect::<Vec<_>>())
            }),
            // The right side of a one-bit `and` or `or` may be skipped.
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::And | ProcessBinaryOp::Or,
                left,
                right,
            } => then(of(left), &|| sometimes(&[*right])),
            // Parts of these need not be read.
            ProcessValueKind::Field { .. }
            | ProcessValueKind::Index { .. }
            | ProcessValueKind::BitSlice { .. }
            | ProcessValueKind::PackedSlice { .. }
            | ProcessValueKind::Attribute { .. }
            | ProcessValueKind::Construct {
                spread: Some(_), ..
            } => sometimes(&operands),
            _ => (operands.iter().map(of))
                .find(|first| *first != First::Nothing)
                .unwrap_or(First::Nothing),
        };
        let checks = || match own[id.0 as usize] {
            true => First::Check,
            false => First::Nothing,
        };
        let first = then(read, &checks);
        known.insert(id, first);
    }
    known[&from]
}

/// The arena nodes that hold an effect: a host or foreign call, a format or
/// a call runs only where it is selected, so a node holding one is built per
/// activity. A node that holds only checks is built once ([`super::checks`]).
pub(super) fn effect_sensitive_process_values(design: &Design) -> Vec<bool> {
    let values = &design.process_ir.values;
    // `None` until known; operands may follow the nodes that read them.
    let mut effects: Vec<Option<bool>> = vec![None; values.len()];
    for root in 0..values.len() {
        let mut pending = vec![(root, false)];
        while let Some((index, ready)) = pending.pop() {
            if effects[index].is_some() {
                continue;
            }
            let kind = &values[index].kind;
            let mut operands = Vec::new();
            crate::ir::process::for_each_process_value_dependency(kind, |id| {
                operands.push(id.0 as usize)
            });
            if !ready {
                pending.push((index, true));
                pending.extend(
                    (operands.iter())
                        .filter(|&&operand| operand < values.len() && effects[operand].is_none())
                        .map(|&operand| (operand, false)),
                );
                continue;
            }
            // An operand still unknown here lies on a cycle: assume the worst.
            let effect = matches!(
                kind,
                ProcessValueKind::ForeignCall { .. }
                    | ProcessValueKind::HostCall { .. }
                    | ProcessValueKind::BodyCall { .. }
                    | ProcessValueKind::Format { .. }
            ) || selected_call(design, kind)
                || operands.iter().any(|&operand| {
                    effects
                        .get(operand)
                        .is_none_or(|effect| effect != &Some(false))
                });
            effects[index] = Some(effect);
        }
    }
    effects
        .into_iter()
        .map(|effect| effect != Some(false))
        .collect()
}

/// Whether each arena node reads no local, storage or call result, computed
/// bottom-up in one pass. Within one activation that cannot suspend, write
/// storage or call the runtime, such a value is the same wherever it is read.
pub(super) fn place_free_process_values(design: &Design) -> Vec<bool> {
    let mut free = Vec::with_capacity(design.process_ir.values.len());
    for value in &design.process_ir.values {
        let mut own = !matches!(
            value.kind,
            ProcessValueKind::Local { .. }
                | ProcessValueKind::Storage(_)
                | ProcessValueKind::StorageState { .. }
                | ProcessValueKind::Parameter { .. }
                | ProcessValueKind::HostCall { .. }
                | ProcessValueKind::BodyCall { .. }
                | ProcessValueKind::ForeignCall { .. }
        ) && !selected_call(design, &value.kind);
        siox::ir::for_each_process_value_dependency(&value.kind, |dependency| {
            own &= free.get(dependency.0 as usize).copied().unwrap_or(false);
        });
        free.push(own);
    }
    free
}
