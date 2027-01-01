//! Writing places and emitting schedule calls.

use super::*;

/// Before the first write of a delta to `storage`, keep `current`, its value
/// then, as the snapshot the commit compares with: the dirty flag's pointer
/// and whether it was already set. A storage nothing observes keeps none.
#[allow(clippy::too_many_arguments)]
fn keep_storage_snapshot<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
    current: IntValue<'ctx>,
    width: u32,
) -> Option<Option<(PointerValue<'ctx>, IntValue<'ctx>)>> {
    // A signal's value before is the one the processes still see: the commit
    // keeps it.
    if !storage_snapshot(module, storage) || storage_seen(module, storage) {
        return Some(None);
    }
    let dirty_pointer = storage_dirty_ptr(
        context,
        module,
        builder,
        u32::try_from(design.process_ir.storages.len()).ok()?,
        storage.0,
    );
    let dirty = builder
        .build_load(context.i8_type(), dirty_pointer, "process.storage.dirty")
        .ok()?
        .into_int_value();
    let already_dirty = builder
        .build_int_compare(
            IntPredicate::NE,
            dirty,
            context.i8_type().const_zero(),
            "process.storage.already.dirty",
        )
        .ok()?;
    let old = state_value(context, module, builder, &storage_old_name(storage), width)?;
    let snapshot = builder
        .build_select(already_dirty, old, current, "process.storage.snapshot")
        .ok()?
        .into_int_value();
    store_state(module, builder, &storage_old_name(storage), width, snapshot)?;
    Some(Some((dirty_pointer, already_dirty)))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_static_place<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    place: StaticPlace,
    value: IntValue<'ctx>,
    metadata: Option<IntValue<'ctx>>,
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    let written = (value, metadata, &[][..]);
    write_checked_place(
        context,
        module,
        builder,
        design,
        place,
        written,
        span,
        range_sites,
    )
}

/// Write `(value, metadata, exact)` to `place`. `exact` has, for a ranged
/// port that a storage written here is bound to, the number assigned before
/// it was narrowed to the storage: what the port's range is checked against.
#[allow(clippy::too_many_arguments)]
fn write_checked_place<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    place: StaticPlace,
    (value, metadata, exact): (IntValue<'ctx>, Option<IntValue<'ctx>>, &[ExactNumber<'ctx>]),
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    let value = fit(builder, value, place.width)?;
    let value = match place.reverse {
        Some(field) => reverse_elements(builder, value, field)?,
        None => value,
    };
    match place.root {
        StaticPlaceRoot::Local(process, local) => {
            let name = local_state_name(process, local);
            let value = if place.offset == 0 && place.width == place.root_width {
                value
            } else {
                insert_region(
                    builder,
                    state_value(context, module, builder, &name, place.root_width)?,
                    value,
                    place.offset,
                    place.width,
                )?
            };
            store_state(module, builder, &name, place.root_width, value)?;
            if let Some(meta_width) = local_meta_width(design, process, local) {
                let name = local_meta_name(process, local);
                let current = state_value(context, module, builder, &name, meta_width)?;
                let region = place_companion(context, builder, metadata, place.width)?;
                let region = match place.reverse {
                    Some(field) => reverse_companion(builder, region, field)?,
                    None => region,
                };
                let updated = insert_companion(builder, current, region, place.offset)?;
                store_state(module, builder, &name, meta_width, updated)?;
            }
            Some(())
        }
        StaticPlaceRoot::Storage(storage) => {
            let name = storage_state_name(storage);
            // A whole write of a storage nothing observes reads nothing.
            let whole = place.offset == 0 && place.width == place.root_width;
            let current = if whole && !storage_snapshot(module, storage) {
                None
            } else {
                Some(state_value(
                    context,
                    module,
                    builder,
                    &name,
                    place.root_width,
                )?)
            };
            let dirty = match current {
                Some(current) => keep_storage_snapshot(
                    context,
                    module,
                    builder,
                    design,
                    storage,
                    current,
                    place.root_width,
                )?,
                None => None,
            };
            let metadata = storage_meta_width(design, storage).and_then(|meta_width| {
                let name = storage_meta_name(storage);
                let old_name = storage_meta_old_name(storage);
                let current = state_value(context, module, builder, &name, meta_width)?;
                if let Some((_, already_dirty)) = dirty {
                    let old = state_value(context, module, builder, &old_name, meta_width)?;
                    let snapshot = builder
                        .build_select(already_dirty, old, current, "process.storage.meta.snapshot")
                        .ok()?
                        .into_int_value();
                    store_state(module, builder, &old_name, meta_width, snapshot)?;
                }
                let region = place_companion(context, builder, metadata, place.width)?;
                let region = match place.reverse {
                    Some(field) => reverse_companion(builder, region, field)?,
                    None => region,
                };
                let updated = insert_companion(builder, current, region, place.offset)?;
                store_state(module, builder, &name, meta_width, updated)?;
                Some(updated)
            });
            if let Some((dirty_pointer, _)) = dirty {
                builder
                    .build_store(dirty_pointer, context.i8_type().const_int(1, false))
                    .ok()?;
            }
            let value = if whole {
                value
            } else {
                insert_region(builder, current?, value, place.offset, place.width)?
            };
            store_state(module, builder, &name, place.root_width, value)?;
            let offset = (context.i64_type()).const_int(u64::from(place.offset), false);
            let written = written_alone(
                design.process_ir.storages.get(storage.0 as usize)?,
                Written {
                    offset,
                    width: place.width,
                    base: place.offset,
                    step: place.width,
                },
            );
            stage_storage_value(
                context,
                module,
                builder,
                design,
                storage,
                (value, exact, written),
                span,
                range_sites,
            )?;
            if let Some(metadata) = metadata {
                stage_storage_metadata(module, builder, design, storage, (metadata, written))?;
            }
            Some(())
        }
        StaticPlaceRoot::Signal(signal) => {
            let whole = place.offset == 0 && place.width == place.root_width;
            let word = super::super::ABI_WORD_BITS;
            if !whole
                && place.reverse.is_none()
                && place.offset % word + place.width <= word
                && stage_words(
                    context,
                    module,
                    builder,
                    design,
                    signal,
                    value,
                    metadata,
                    root_offset(context, place.root_width, place.offset)?,
                    place.width,
                )
                .is_some()
            {
                return Some(());
            }
            let value = if whole {
                value
            } else {
                let offset = root_offset(context, place.root_width, place.offset)?;
                stage_signal_part(context, module, builder, signal, value, offset, place.width)?
            };
            if design.signals.get(signal.0 as usize)?.range.is_some() {
                let checked =
                    range_candidate(builder, design.signals.get(signal.0 as usize)?, value)?;
                latch_range_failure(
                    context,
                    module,
                    builder,
                    design,
                    signal,
                    checked,
                    span,
                    range_sites,
                )?;
            }
            if whole {
                stage_signal_value(module, builder, signal, value)?;
            }
            // Its companion takes the codes of what is written, where they
            // are known: a clean write's are zero.
            if let (Some(&companion), Some(metadata)) = (design.meta_of.get(&signal.0), metadata) {
                let region = place_companion(context, builder, Some(metadata), place.width)?;
                let region = match place.reverse {
                    Some(field) => reverse_companion(builder, region, field)?,
                    None => region,
                };
                let root = companion_type(context, place.root_width)?.const_zero();
                let companion = SignalId(companion);
                if whole {
                    stage_signal_value(module, builder, companion, region)?;
                } else {
                    let ones = companion_type(context, place.width)?.const_all_ones();
                    let value = insert_companion(builder, root, region, place.offset)?;
                    let mask = insert_companion(builder, root, ones, place.offset)?;
                    stage_signal_masked(module, builder, companion, value, mask)?;
                }
            }
            Some(())
        }
    }
}

/// Stage the codes of `assigned`, written whole to `signal` with `target`,
/// into its companion, where it has one and they can be worked out.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_signal_codes<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signal: SignalId,
    target: ProcessValueId,
    assigned: ProcessValueId,
    width: u32,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let Some(&companion) = design.meta_of.get(&signal.0) else {
        return Some(());
    };
    let Some(Some(metadata)) = assignment_metadata(
        context,
        module,
        builder,
        design,
        StaticPlaceRoot::Signal(signal),
        target,
        assigned,
        width,
        index_sites,
        cache,
    ) else {
        return Some(());
    };
    let codes = resize_companion(builder, metadata, width)?;
    stage_signal_value(module, builder, SignalId(companion), codes)
}

/// Stage the codes of `assigned`, written whole to the aggregate `signals`
/// with `target`, into each leaf's companion: the leaf's elements of the codes of the whole, which are where
/// its bits are in the value.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_group_codes<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    target: ProcessValueId,
    assigned: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    if !signals
        .iter()
        .any(|signal| design.meta_of.contains_key(&signal.0))
    {
        return Some(());
    }
    let Some(layout) = process_value_layout(design, target) else {
        return Some(());
    };
    let Some(codes) = process_value_meta_in_layout(
        context,
        module,
        builder,
        design,
        assigned,
        layout,
        None,
        index_sites,
        cache,
    ) else {
        return Some(());
    };
    let leaves = signal_group(design, signals, Some(layout))?;
    for (signal, GroupLeaf { offset, .. }) in signals.iter().zip(leaves) {
        let width = design.signal_width(*signal)?;
        if let Some(&companion) = design.meta_of.get(&signal.0) {
            let part = extract_companion(builder, codes, offset, width)?;
            stage_signal_value(module, builder, SignalId(companion), part)?;
        }
    }
    Some(())
}

/// The companion that a write of `width` elements stores: without one they are
/// all known.
fn place_companion<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    metadata: Option<IntValue<'ctx>>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    match metadata {
        Some(metadata) => resize_companion(builder, metadata, width),
        None => Some(companion_type(context, width)?.const_zero()),
    }
}

/// The stage of one word of a signal of `width` bits, where it is held as
/// words, and `signal` as it takes it.
fn word_stage<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: SignalId,
    width: u32,
) -> Option<(inkwell::values::FunctionValue<'ctx>, IntValue<'ctx>)> {
    // The words are lanes as memory holds them, the low one first only on a
    // little-endian target.
    let stage = module
        .get_function(&format!("sx.process.stage.word.masked.i{width}"))
        .filter(|_| cfg!(target_endian = "little"))?;
    Some((stage, signal_operand(builder, signal)))
}

/// Stage `width` bits of a wide, unranged `signal` at `offset`, which lie in
/// one word, and their codes in each group of its companion: the words that
/// change, where a masked whole value and mask moved all of it. `None`, with
/// nothing built, where it is not held as words.
#[allow(clippy::too_many_arguments)]
fn stage_words<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signal: SignalId,
    value: IntValue<'ctx>,
    metadata: Option<IntValue<'ctx>>,
    offset: IntValue<'ctx>,
    width: u32,
) -> Option<()> {
    let total = design.signal_width(signal)?;
    let stage = word_stage(module, builder, signal, total)?;
    if design.signals.get(signal.0 as usize)?.range.is_some() {
        return None;
    }
    let offset = fit(builder, offset, super::super::ABI_WORD_BITS)?;
    // A group of the companion starts a word when the signal fills words, and
    // one of its elements otherwise.
    let elements = total.is_multiple_of(width)
        && super::super::ABI_WORD_BITS.is_multiple_of(width)
        && (offset.get_zero_extended_constant())
            .is_none_or(|offset| offset.is_multiple_of(u64::from(width)));
    if !super::super::whole_words(total) && !elements {
        return None;
    }
    let companion = match (design.meta_of.get(&signal.0), metadata) {
        (Some(&companion), Some(metadata)) => {
            let companion = SignalId(companion);
            let width = design.signal_width(companion)?;
            Some((word_stage(module, builder, companion, width)?, metadata))
        }
        _ => None,
    };
    stage_word(context, builder, stage, value, offset, width)?;
    if let Some((stage, metadata)) = companion {
        let region = place_companion(context, builder, Some(metadata), width)?;
        for part in companion_parts(total, 0, width) {
            let bits = extract_region(builder, region, part.alone, part.width)?;
            let at = match part.whole {
                0 => offset,
                whole => builder
                    .build_int_add(
                        offset,
                        offset.get_type().const_int(u64::from(whole), false),
                        "process.word.group",
                    )
                    .ok()?,
            };
            stage_word(context, builder, stage, bits, at, part.width)?;
        }
    }
    Some(())
}

/// Stage `width` bits of `value` at bit `offset` (an `i64`) of the word they
/// lie in.
fn stage_word<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    (stage, signal): (inkwell::values::FunctionValue<'ctx>, IntValue<'ctx>),
    value: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
) -> Option<()> {
    let word = context.i64_type();
    let lane = builder
        .build_right_shift(offset, word.const_int(6, false), false, "process.word.lane")
        .ok()?;
    let lane = builder
        .build_int_truncate(lane, context.i32_type(), "process.word.lane")
        .ok()?;
    let bit = builder
        .build_and(offset, word.const_int(63, false), "process.word.bit")
        .ok()?;
    let low = u64::MAX >> (super::super::ABI_WORD_BITS - width);
    let value = fit(builder, value, width)?;
    let value = fit(builder, value, super::super::ABI_WORD_BITS)?;
    let placed = builder
        .build_left_shift(value, bit, "process.word.value")
        .ok()?;
    let mask = builder
        .build_left_shift(word.const_int(low, false), bit, "process.word.mask")
        .ok()?;
    builder
        .build_call(
            stage,
            &[signal.into(), lane.into(), placed.into(), mask.into()],
            "",
        )
        .ok()?;
    Some(())
}

/// An offset into a value of `width` bits.
fn root_offset(context: &Context, width: u32, offset: u32) -> Option<IntValue<'_>> {
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    Some(ty.const_int(u64::from(offset), false))
}

/// Stage a write of `width` bits of a signal and return all it will hold. The
/// other bits keep what this delta already staged for them: built on the
/// committed value, a loop over the elements kept only its last write.
fn stage_signal_part<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: SignalId,
    value: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let part = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    // An offset into a value is as wide as the value.
    let root = offset.get_type();
    let zero = root.const_zero();
    let value = insert_dynamic_region(builder, zero, value, offset, width)?;
    let mask = insert_dynamic_region(builder, zero, part.const_all_ones(), offset, width)?;
    stage_signal_masked(module, builder, signal, value, mask)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_scheduled_place_masked<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    place: StaticPlace,
    value: IntValue<'ctx>,
    mask: IntValue<'ctx>,
    metadata: Option<(IntValue<'ctx>, IntValue<'ctx>)>,
    offset: IntValue<'ctx>,
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    let mut value = fit(builder, value, place.width)?;
    let mut mask = fit(builder, mask, place.width)?;
    if let Some(field) = place.reverse {
        value = reverse_elements(builder, value, field)?;
        mask = reverse_elements(builder, mask, field)?;
    }
    let root_type = context
        .custom_width_int_type(std::num::NonZeroU32::new(place.root_width)?)
        .ok()?;
    let offset = fit(builder, offset, place.root_width)?;
    let root_value =
        insert_dynamic_region(builder, root_type.const_zero(), value, offset, place.width)?;
    let root_mask =
        insert_dynamic_region(builder, root_type.const_zero(), mask, offset, place.width)?;

    match place.root {
        StaticPlaceRoot::Signal(signal) => {
            let merged = stage_signal_masked(module, builder, signal, root_value, root_mask)?;
            if design.signals.get(signal.0 as usize)?.range.is_some() {
                let checked =
                    range_candidate(builder, design.signals.get(signal.0 as usize)?, merged)?;
                latch_range_failure(
                    context,
                    module,
                    builder,
                    design,
                    signal,
                    checked,
                    span,
                    range_sites,
                )?;
            }
            Some(())
        }
        StaticPlaceRoot::Storage(storage) => {
            let metadata = if let Some((mut meta_value, mut meta_mask)) = metadata {
                let meta_width = storage_meta_width(design, storage)?;
                if let Some(field) = place.reverse {
                    meta_value = reverse_companion(builder, meta_value, field)?;
                    meta_mask = reverse_companion(builder, meta_mask, field)?;
                }
                let current = state_value(
                    context,
                    module,
                    builder,
                    &storage_meta_name(storage),
                    meta_width,
                )?;
                let zero = current.get_type().const_zero();
                let root_value = insert_dynamic_companion(builder, zero, meta_value, offset)?;
                let root_mask = insert_dynamic_companion(builder, zero, meta_mask, offset)?;
                let kept = builder
                    .build_and(
                        current,
                        builder
                            .build_not(root_mask, "process.schedule.meta.keep")
                            .ok()?,
                        "process.schedule.meta.kept",
                    )
                    .ok()?;
                let replacement = builder
                    .build_and(root_value, root_mask, "process.schedule.meta.replacement")
                    .ok()?;
                Some(
                    builder
                        .build_or(kept, replacement, "process.schedule.meta.merged")
                        .ok()?,
                )
            } else {
                // A write without codes (into the field of an element of an
                // array, which holds its own) keeps the companion's.
                match storage_meta_width(design, storage) {
                    Some(meta_width) => Some(state_value(
                        context,
                        module,
                        builder,
                        &storage_meta_name(storage),
                        meta_width,
                    )?),
                    None => None,
                }
            };
            let current = state_value(
                context,
                module,
                builder,
                &storage_state_name(storage),
                place.root_width,
            )?;
            let kept = builder
                .build_and(
                    current,
                    builder.build_not(root_mask, "process.schedule.keep").ok()?,
                    "process.schedule.kept",
                )
                .ok()?;
            let replacement = builder
                .build_and(root_value, root_mask, "process.schedule.replacement")
                .ok()?;
            let merged = builder
                .build_or(kept, replacement, "process.schedule.merged")
                .ok()?;
            write_static_place(
                context,
                module,
                builder,
                design,
                StaticPlace {
                    root: place.root,
                    root_width: place.root_width,
                    offset: 0,
                    width: place.root_width,
                    reverse: None,
                },
                merged,
                metadata,
                span,
                range_sites,
            )
        }
        StaticPlaceRoot::Local(_, _) => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dynamic_place_offset<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    place: &DynamicPlace,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    // A bit offset fits a word, however many the root has.
    let width = place.root_width.min(super::super::ABI_WORD_BITS);
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let mut offset = ty.const_int(u64::from(place.constant_offset), false);
    for projection in &place.indices {
        let position = dynamic_index_position(
            context,
            module,
            builder,
            design,
            projection.value,
            projection.range,
            projection.source_order,
            None,
            index_sites,
            cache,
        )?;
        let position = fit(builder, position, width)?;
        let contribution = if projection.stride == 1 {
            position
        } else {
            builder
                .build_int_mul(
                    position,
                    ty.const_int(u64::from(projection.stride), false),
                    "process.place.stride",
                )
                .ok()?
        };
        offset = if offset.is_null() {
            contribution
        } else {
            builder
                .build_int_add(offset, contribution, "process.place.offset")
                .ok()?
        };
    }
    fit(builder, offset, place.root_width)
}

/// The greatest number that divides both.
fn gcd(a: u32, b: u32) -> u32 {
    match b {
        0 => a,
        _ => gcd(b, a % b),
    }
}

/// Store `value` where it lies in the state `name` of several words: at its bytes, or in
/// the words that hold it. `None` where it is neither, and nothing is
/// written: the caller writes the root whole.
fn store_place_alone<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
    place: &DynamicPlace,
    value: IntValue<'ctx>,
    offset: IntValue<'ctx>,
) -> Option<()> {
    // The lowest bit of all of them: what every element's address divides by.
    let starts = (place.indices.iter()).fold(place.constant_offset, |all, i| all | i.stride);
    let bytes = (starts | place.width).is_multiple_of(8);
    if place.root_width <= super::super::ABI_WORD_BITS || (!bytes && place.width > PIECES_BITS) {
        return None;
    }
    let pointer = state_slot(module, builder, name)?.0;
    store_bits(
        context,
        builder,
        pointer,
        place.root_width,
        value,
        offset,
        starts,
    )
}

/// Where in memory the byte is that has bit `offset`, a multiple of 8, of the
/// state at `pointer`.
fn byte_of<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    pointer: PointerValue<'ctx>,
    offset: IntValue<'ctx>,
) -> Option<PointerValue<'ctx>> {
    let offset = fit(builder, offset, super::super::ABI_WORD_BITS)?;
    let byte = builder
        .build_right_shift(
            offset,
            offset.get_type().const_int(3, false),
            false,
            "process.place.byte",
        )
        .ok()?;
    // SAFETY: an index is brought within its dimension before it is scaled,
    // so the element lies in the state.
    unsafe { builder.build_in_bounds_gep(context.i8_type(), pointer, &[byte], "process.place.at") }
        .ok()
}

/// The words of a value of `width` bits: the first bit and the number of each.
fn pieces(width: u32) -> impl Iterator<Item = (u32, u32)> {
    let word = super::super::ABI_WORD_BITS;
    (0..width)
        .step_by(word as usize)
        .map(move |from| (from, word.min(width - from)))
}

/// Bit `from` of a value that starts at bit `offset`.
fn piece_offset<'ctx>(
    builder: &Builder<'ctx>,
    offset: IntValue<'ctx>,
    from: u32,
) -> Option<IntValue<'ctx>> {
    let offset = fit(builder, offset, super::super::ABI_WORD_BITS)?;
    let from = offset.get_type().const_int(u64::from(from), false);
    builder
        .build_int_add(offset, from, "process.place.piece")
        .ok()
}

/// Store `value` at bit `offset` of the state of `total` bits at `pointer`,
/// more than a word. `starts` has each bit that is set in some offset the code
/// is used with.
pub(super) fn store_bits<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    pointer: PointerValue<'ctx>,
    total: u32,
    value: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    starts: u32,
) -> Option<()> {
    let width = value.get_type().get_bit_width();
    let steps = starts | width;
    if !steps.is_multiple_of(8) {
        for (from, bits) in pieces(width) {
            let part = extract_region(builder, value, from, bits)?;
            let at = piece_offset(builder, offset, from)?;
            let straddle = words::can_straddle(bits, starts.trailing_zeros());
            words::store_window(builder, pointer, total, part, at, bits, straddle)?;
        }
        return Some(());
    }
    let at = byte_of(context, builder, pointer, offset)?;
    builder
        .build_store(at, value)
        .ok()?
        .set_alignment((1 << steps.trailing_zeros() >> 3).min(4))
        .ok()
}

/// The `width` bits from bit `offset` on that [`store_bits`] stores.
#[allow(clippy::too_many_arguments)]
pub(super) fn load_bits<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    pointer: PointerValue<'ctx>,
    total: u32,
    width: u32,
    offset: IntValue<'ctx>,
    starts: u32,
) -> Option<IntValue<'ctx>> {
    let steps = starts | width;
    if !steps.is_multiple_of(8) {
        let count = super::super::words_for(total);
        let words = Words::Memory { pointer, count };
        let mut value = state_type(context, width).const_zero();
        for (from, bits) in pieces(width) {
            let at = piece_offset(builder, offset, from)?;
            let straddle = words::can_straddle(bits, starts.trailing_zeros());
            let part = read_window(builder, &words, at, bits, straddle, true)?;
            value = insert_region(builder, value, part, from, bits)?;
        }
        return Some(value);
    }
    let at = byte_of(context, builder, pointer, offset)?;
    let load = builder.build_load(state_type(context, width), at, "process.place");
    let value = load.ok()?.into_int_value();
    (value.as_instruction()?)
        .set_alignment((1 << steps.trailing_zeros() >> 3).min(4))
        .ok()?;
    Some(value)
}

/// Apply one captured runtime-selected write as a single root
/// read/modify/write. The caller supplies the already-evaluated value,
/// metadata, and offset, so this mutation boundary cannot interleave target or
/// right-hand evaluation with publication. Overlapping aggregate copies
/// therefore observe the pre-write snapshot.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_dynamic_place<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    place: &DynamicPlace,
    value: IntValue<'ctx>,
    metadata: Option<IntValue<'ctx>>,
    offset: IntValue<'ctx>,
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    let value = fit(builder, value, place.width)?;
    match place.root {
        StaticPlaceRoot::Local(process, local) => {
            let name = local_state_name(process, local);
            if store_place_alone(context, module, builder, &name, place, value, offset).is_none() {
                let current = state_value(context, module, builder, &name, place.root_width)?;
                let value = insert_dynamic_region(builder, current, value, offset, place.width)?;
                store_state(module, builder, &name, place.root_width, value)?;
            }
            if let Some(meta_width) = local_meta_width(design, process, local) {
                let name = local_meta_name(process, local);
                let current = state_value(context, module, builder, &name, meta_width)?;
                let region = place_companion(context, builder, metadata, place.width)?;
                let updated = insert_dynamic_companion(builder, current, region, offset)?;
                store_state(module, builder, &name, meta_width, updated)?;
            }
            Some(())
        }
        StaticPlaceRoot::Storage(storage) => {
            let name = storage_state_name(storage);
            // Nothing reads the whole of a storage whose snapshot the commit
            // alone keeps, that has no companion and drives what it does part
            // by part.
            let of = design.process_ir.storages.get(storage.0 as usize)?;
            let written = written_alone(
                of,
                Written {
                    offset: fit(builder, offset, super::super::ABI_WORD_BITS)?,
                    width: place.width,
                    base: place.constant_offset,
                    step: (place.indices.iter()).fold(0, |all, index| gcd(all, index.stride)),
                },
            );
            let drives = driven(builder, design, of, &[]);
            let alone = (!storage_snapshot(module, storage) || storage_seen(module, storage))
                && storage_meta_width(design, storage).is_none()
                && (drives.iter()).all(|moved| matches!(moved, Moved::Rows(_)));
            if alone
                && store_place_alone(context, module, builder, &name, place, value, offset)
                    .is_some()
            {
                for moved in &drives {
                    if let Moved::Rows(columns) = moved {
                        let state = (name.as_str(), place.root_width);
                        stage_rows(
                            context,
                            module,
                            builder,
                            design,
                            state,
                            (columns, written),
                            (span, range_sites),
                        )?;
                    }
                }
                return Some(());
            }
            let current = state_value(context, module, builder, &name, place.root_width)?;
            let dirty = keep_storage_snapshot(
                context,
                module,
                builder,
                design,
                storage,
                current,
                place.root_width,
            )?;
            let metadata = storage_meta_width(design, storage).and_then(|meta_width| {
                let name = storage_meta_name(storage);
                let old_name = storage_meta_old_name(storage);
                let current = state_value(context, module, builder, &name, meta_width)?;
                if let Some((_, already_dirty)) = dirty {
                    let old = state_value(context, module, builder, &old_name, meta_width)?;
                    let snapshot = builder
                        .build_select(already_dirty, old, current, "process.storage.meta.snapshot")
                        .ok()?
                        .into_int_value();
                    store_state(module, builder, &old_name, meta_width, snapshot)?;
                }
                let region = place_companion(context, builder, metadata, place.width)?;
                let updated = insert_dynamic_companion(builder, current, region, offset)?;
                store_state(module, builder, &name, meta_width, updated)?;
                Some(updated)
            });
            if let Some((dirty_pointer, _)) = dirty {
                builder
                    .build_store(dirty_pointer, context.i8_type().const_int(1, false))
                    .ok()?;
            }
            // LLVM takes long over a wide value moved by a number of bits known
            // only as the test runs, and over a word put in a value of very
            // many, so there an element is stored where it lies.
            let stored = (place.width > super::super::ABI_WORD_BITS
                || super::super::wide::in_memory(place.root_width))
                && store_place_alone(context, module, builder, &name, place, value, offset)
                    .is_some();
            let value = if stored {
                state_value(context, module, builder, &name, place.root_width)?
            } else {
                let value = insert_dynamic_region(builder, current, value, offset, place.width)?;
                store_state(module, builder, &name, place.root_width, value)?;
                value
            };
            stage_storage_value(
                context,
                module,
                builder,
                design,
                storage,
                (value, &[], written),
                span,
                range_sites,
            )?;
            if let Some(metadata) = metadata {
                stage_storage_metadata(module, builder, design, storage, (metadata, written))?;
            }
            Some(())
        }
        StaticPlaceRoot::Signal(signal) => {
            // Each write lies in a word: the constant part of its offset and
            // every stride are whole elements, and a word holds whole ones.
            let within = place.width <= super::super::ABI_WORD_BITS
                && super::super::ABI_WORD_BITS.is_multiple_of(place.width)
                && place.constant_offset.is_multiple_of(place.width)
                && (place.indices.iter()).all(|index| index.stride.is_multiple_of(place.width));
            if within
                && stage_words(
                    context,
                    module,
                    builder,
                    design,
                    signal,
                    value,
                    metadata,
                    offset,
                    place.width,
                )
                .is_some()
            {
                return Some(());
            }
            let value =
                stage_signal_part(context, module, builder, signal, value, offset, place.width)?;
            // Its companion takes the codes of what is written there, as at
            // a constant place.
            if let (Some(&companion), Some(metadata)) = (design.meta_of.get(&signal.0), metadata) {
                let region = place_companion(context, builder, Some(metadata), place.width)?;
                let root = companion_type(context, place.root_width)?.const_zero();
                let ones = companion_type(context, place.width)?.const_all_ones();
                let value = insert_dynamic_companion(builder, root, region, offset)?;
                let mask = insert_dynamic_companion(builder, root, ones, offset)?;
                stage_signal_masked(module, builder, SignalId(companion), value, mask)?;
            }
            if design.signals.get(signal.0 as usize)?.range.is_some() {
                let checked =
                    range_candidate(builder, design.signals.get(signal.0 as usize)?, value)?;
                latch_range_failure(
                    context,
                    module,
                    builder,
                    design,
                    signal,
                    checked,
                    span,
                    range_sites,
                )?;
            }
            Some(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_place_assignment<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    owner: ProcessId,
    semantics: ProcessAssignment,
    target: ProcessValueId,
    assigned: ProcessValueId,
    span: siox::diag::Span,
    index_sites: &HashMap<IndexSite, u32>,
    range_sites: &HashMap<siox::diag::Span, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    if let Some(written) = composite_part_assignment(
        context,
        module,
        builder,
        design,
        (owner, semantics),
        (target, assigned),
        span,
        index_sites,
        range_sites,
        cache,
    ) {
        return written;
    }
    if let Some(place) =
        static_place(design, target).filter(|place| place_has_semantics(*place, owner, semantics))
    {
        let mut storage_range_checks = Vec::new();
        if let StaticPlaceRoot::Storage(storage) = place.root {
            for binding in &design.process_ir.storages.get(storage.0 as usize)?.bindings {
                if !matches!(
                    binding.direction,
                    LayoutDirection::In | LayoutDirection::InOut
                ) || design
                    .signals
                    .get(binding.signal.0 as usize)?
                    .range
                    .is_none()
                {
                    continue;
                }
                let (offset, width) = storage_binding_slice(design, storage, &binding.projection)?;
                if offset != place.offset || width != place.width {
                    continue;
                }
                let assigned_width = design
                    .process_ir
                    .values
                    .get(assigned.0 as usize)?
                    .bit_width?;
                let checked_width = assigned_width
                    .max(design.signal_width(binding.signal)?)
                    .max(64);
                let checked = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    assigned,
                    checked_width,
                    true,
                    None,
                    index_sites,
                    cache,
                )?;
                storage_range_checks.push((binding.signal, checked));
            }
        }
        // A storage of a ranged type checks the value before it is narrowed
        // to the storage: `s = 100` into `integer<0..5>` stored -4 in
        // silence (#165). One bound to a ranged port leaves it to the port's
        // check above, which names the port, but not one whose connection
        // converts to another range.
        let converted = |signal: &SignalId| {
            let mut nets = design.testbench_drives.values();
            nets.any(|net| net.as_ref() == Some(signal))
        };
        let own_range_check = match place.root {
            root @ (StaticPlaceRoot::Storage(_) | StaticPlaceRoot::Local(..))
                if (storage_range_checks.iter()).all(|(signal, _)| converted(signal))
                    && place.offset == 0
                    && place.width == place.root_width
                    && super::metadata::ranged_places(design)
                        .iter()
                        .any(|(id, _, _)| *id == root) =>
            {
                let assigned_width = design
                    .process_ir
                    .values
                    .get(assigned.0 as usize)?
                    .bit_width?;
                let checked = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    assigned,
                    assigned_width.max(64),
                    true,
                    None,
                    index_sites,
                    cache,
                )?;
                Some((root, checked))
            }
            _ => None,
        };
        let value = assignment_value(
            context,
            module,
            builder,
            design,
            target,
            assigned,
            place.width,
            index_sites,
            cache,
        )?;
        let metadata = assignment_metadata(
            context,
            module,
            builder,
            design,
            place.root,
            target,
            assigned,
            place.width,
            index_sites,
            cache,
        )?;
        // Its own range first: the failure names the variable, not what
        // it is connected to.
        if let Some((root, checked)) = own_range_check {
            latch_place_range_failure(
                context,
                module,
                builder,
                design,
                root,
                checked,
                range_site(context, builder, design, span, range_sites),
            )?;
        }
        // What is staged for a port is the narrowed storage image. A port
        // this write exactly targets is checked against the original
        // mathematical value instead, so 8 assigned to a 4-bit
        // integer<0..10> remains 8 rather than sign-extending as -8.
        let written = (value, metadata, storage_range_checks.as_slice());
        write_checked_place(
            context,
            module,
            builder,
            design,
            place,
            written,
            span,
            range_sites,
        )?;
        return Some(());
    }
    let place = dynamic_place(design, target)
        .filter(|place| root_has_semantics(place.root, owner, semantics))?;
    let value = assignment_value(
        context,
        module,
        builder,
        design,
        target,
        assigned,
        place.width,
        index_sites,
        cache,
    )?;
    let metadata = assignment_metadata(
        context,
        module,
        builder,
        design,
        place.root,
        target,
        assigned,
        place.width,
        index_sites,
        cache,
    )?;
    let offset =
        dynamic_place_offset(context, module, builder, design, &place, index_sites, cache)?;
    write_dynamic_place(
        context,
        module,
        builder,
        design,
        &place,
        value,
        metadata,
        offset,
        span,
        range_sites,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_schedule_call<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    site: &ScheduleSite,
    target: ProcessValueId,
    value: ProcessValueId,
    delay: Option<ProcessValueId>,
    span: siox::diag::Span,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let place = delayed_place(design, target)?;
    if place != site.place || place.width != site.width || site.lanes.is_empty() {
        return None;
    }
    let offset = if composite_write(design, target).is_some() {
        composite_event_offset(context, module, builder, design, target, index_sites, cache)?
    } else if let Some(dynamic) = dynamic_place(design, target) {
        let offset = dynamic_place_offset(
            context,
            module,
            builder,
            design,
            &dynamic,
            index_sites,
            cache,
        )?;
        fit(builder, offset, 32)?
    } else {
        context.i32_type().const_int(u64::from(place.offset), false)
    };
    let (captured, metadata) = match composite_write(design, target) {
        Some(_) => composite_event_value(
            context,
            module,
            builder,
            design,
            (target, value),
            index_sites,
            cache,
        )?,
        None => (
            assignment_value(
                context,
                module,
                builder,
                design,
                target,
                value,
                place.width,
                index_sites,
                cache,
            )?,
            assignment_metadata(
                context,
                module,
                builder,
                design,
                place.root,
                target,
                value,
                place.width,
                index_sites,
                cache,
            )?,
        ),
    };
    if metadata.is_some() != site.metadata_width.is_some() {
        return None;
    }
    // A computed delay is a signed `time`, which the runtime rejects when
    // negative, as it does for an `await`.
    let computed = delay.is_some_and(|delay| computed_time(design, delay));
    let schedule = match computed {
        true => "sx_runtime_schedule_signed",
        false => "sx_runtime_schedule",
    };
    let delay = match delay {
        Some(delay) => process_value_at(
            context,
            module,
            builder,
            design,
            delay,
            64,
            false,
            None,
            index_sites,
            cache,
        )?,
        // A plain write: a transaction of no delay.
        None => context.i64_type().const_zero(),
    };

    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let pointer = context.ptr_type(AddressSpace::default());
    let value_words = super::super::words_for(place.width);
    let metadata_words = site.metadata_width.map_or(0, super::super::words_for);
    let word_count = value_words.checked_add(metadata_words)?;
    let array = i64.array_type(word_count);
    let words = entry_words(context, builder, word_count, "process.schedule.words")?;
    for word in 0..word_count {
        let (captured, word_in_plane) = if word < value_words {
            (captured, word)
        } else {
            (metadata?, word.checked_sub(value_words)?)
        };
        let offset = word_in_plane.checked_mul(super::super::ABI_WORD_BITS)?;
        let part = if offset == 0 {
            captured
        } else {
            builder
                .build_right_shift(
                    captured,
                    captured.get_type().const_int(u64::from(offset), false),
                    false,
                    "process.schedule.word.shift",
                )
                .ok()?
        };
        let part = fit(builder, part, 64)?;
        let destination = unsafe {
            builder
                .build_in_bounds_gep(
                    array,
                    words,
                    &[i32.const_zero(), i32.const_int(u64::from(word), false)],
                    "process.schedule.word.pointer",
                )
                .ok()?
        };
        builder.build_store(destination, part).ok()?;
    }

    let descriptor = |suffix: &str, values: Vec<u32>| {
        let ty = i32.array_type(u32::try_from(values.len()).ok()?);
        let global = module.add_global(ty, None, &format!("sx.schedule.{suffix}.{}", site.id));
        global.set_linkage(Linkage::Private);
        let values = values
            .into_iter()
            .map(|value| i32.const_int(u64::from(value), false))
            .collect::<Vec<_>>();
        global.set_initializer(&i32.const_array(&values));
        Some(global.as_pointer_value())
    };
    let offsets = descriptor(
        "offsets",
        site.lanes.iter().map(|lane| lane.offset).collect(),
    )?;
    let widths = descriptor("widths", site.lanes.iter().map(|lane| lane.width).collect())?;
    let lane_count = u32::try_from(site.lanes.len()).ok()?;

    let function = module.get_function(schedule).unwrap_or_else(|| {
        module.add_function(
            schedule,
            context.void_type().fn_type(
                &[
                    i32.into(),
                    i64.into(),
                    pointer.into(),
                    i32.into(),
                    i32.into(),
                    i32.into(),
                    i32.into(),
                    context.i8_type().into(),
                    pointer.into(),
                    pointer.into(),
                    i32.into(),
                ],
                false,
            ),
            Some(Linkage::External),
        )
    });
    builder
        .build_call(
            function,
            &[
                i32.const_int(u64::from(site.id), false).into(),
                delay.into(),
                words.into(),
                i32.const_int(u64::from(word_count), false).into(),
                i32.const_int(u64::from(site.lanes[0].waveform), false)
                    .into(),
                offset.into(),
                i32.const_int(u64::from(place.width), false).into(),
                context
                    .i8_type()
                    .const_int(u64::from(place.reverse.is_some()), false)
                    .into(),
                offsets.into(),
                widths.into(),
                i32.const_int(u64::from(lane_count), false).into(),
            ],
            "",
        )
        .ok()?;
    // The process stops at a write the runtime rejected, as VHDL stops at
    // the assignment: nothing after it runs.
    if computed {
        emit_host_read_check(context, module, builder, design, span)?;
    }
    Some(())
}

/// Latch the first range failure of a write to a ranged testbench storage or
/// process local, as a ranged signal's commit does: its id after the
/// signals', the value and the site. The write takes effect at once, so the
/// process stops after it, as after a failed index: a read of the place gets
/// a value in its range.
pub(super) fn latch_place_range_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    root: StaticPlaceRoot,
    value: IntValue<'ctx>,
    site: IntValue<'ctx>,
) -> Option<()> {
    let ranged = super::metadata::ranged_places(design);
    let Some(position) = ranged.iter().position(|(id, _, _)| *id == root) else {
        return Some(());
    };
    let (_, left, right) = ranged[position];
    latch_emitted();
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let value = fit_signed(builder, value, 64)?;
    let below = builder
        .build_int_compare(
            IntPredicate::SLT,
            value,
            i64.const_int(left as u64, true),
            "pv.range.below",
        )
        .ok()?;
    let above = builder
        .build_int_compare(
            IntPredicate::SGT,
            value,
            i64.const_int(right as u64, true),
            "pv.range.above",
        )
        .ok()?;
    let outside = builder.build_or(below, above, "pv.range.outside").ok()?;
    let error = module.get_global("range_error")?.as_pointer_value();
    let previous = builder
        .build_load(i32, error, "pv.range.previous")
        .ok()?
        .into_int_value();
    let first = builder
        .build_int_compare(
            IntPredicate::EQ,
            previous,
            i32.const_zero(),
            "pv.range.first",
        )
        .ok()?;
    // Whatever range failure was latched first, this write stops its
    // process.
    let stop = process_stop(module);
    let stopped = builder
        .build_load(i32, stop, "pv.range.stopped")
        .ok()?
        .into_int_value();
    let stopped = builder
        .build_select(outside, i32.const_int(1, false), stopped, "pv.range.stop")
        .ok()?
        .into_int_value();
    builder.build_store(stop, stopped).ok()?;
    let fire = builder.build_and(outside, first, "pv.range.fire").ok()?;
    let id = u32::try_from(design.signals.len() + position + 1).ok()?;
    for (name, ty, fired) in [
        ("range_error", i32, range_operand(builder, root, id)),
        ("range_value", i64, value),
        ("range_site", i32, site),
    ] {
        let pointer = module.get_global(name)?.as_pointer_value();
        let old = builder
            .build_load(ty, pointer, "pv.range.old")
            .ok()?
            .into_int_value();
        let next = builder
            .build_select(fire, fired, old, "pv.range.next")
            .ok()?
            .into_int_value();
        builder.build_store(pointer, next).ok()?;
    }
    Some(())
}
