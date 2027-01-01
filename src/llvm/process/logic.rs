//! Logic discriminants and metavalue companion planes.

use super::*;

/// Static unknown-plane facts in dependency order. Shared subgraphs are
/// classified once, not recursively revisited for each path or consumer.
pub(in crate::llvm) fn meta_free_process_values(design: &Design) -> Vec<bool> {
    let mut facts = Vec::with_capacity(design.process_ir.values.len());
    for value in &design.process_ir.values {
        let free = |id: ProcessValueId| facts.get(id.0 as usize).copied().unwrap_or(false);
        let meta_free = match &value.kind {
            ProcessValueKind::Number(_)
            | ProcessValueKind::Given(_)
            | ProcessValueKind::Suffixed { .. }
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
            | ProcessValueKind::Default
            | ProcessValueKind::Attribute { .. }
            | ProcessValueKind::TableLookup { .. }
            | ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::HostCall { .. }
            | ProcessValueKind::Format { .. }
            // A shared function is only called with metavalue-free arguments.
            | ProcessValueKind::Parameter { .. }
            | ProcessValueKind::SharedCall { .. }
            | ProcessValueKind::MetaCompare { .. } => true,
            ProcessValueKind::Signal { signals, state } => {
                !matches!(state, ProcessSignalState::Event)
                    && signals
                        .iter()
                        .all(|signal| !design.meta_of.contains_key(&signal.0))
            }
            // The local it initializes takes its codes.
            ProcessValueKind::BodyCall { .. } => false,
            ProcessValueKind::Local { process, local } => {
                local_meta_width(design, *process, *local).is_none()
            }
            ProcessValueKind::Storage(storage) | ProcessValueKind::StorageState { storage, .. } => {
                storage_meta_width(design, *storage).is_none()
            }
            // `integer(x)` leaves the logic domain: a kernel integer has no
            // metavalues, so arithmetic over one stores into a packed word with
            // every element known (VHDL's `to_integer` likewise yields a number).
            ProcessValueKind::RawResize { .. }
                if matches!(value.ty, Some(siox::types::Ty::Integer)) =>
            {
                true
            }
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::WordToNumber { .. } | ProcessUnaryOp::Fits { .. },
                ..
            } => true,
            ProcessValueKind::Unary { operand, .. }
            | ProcessValueKind::RawResize { operand }
            | ProcessValueKind::InlineCall { operand, .. }
            | ProcessValueKind::Field { base: operand, .. }
            | ProcessValueKind::BitSlice { base: operand, .. }
            | ProcessValueKind::PackedSlice { base: operand, .. } => free(*operand),
            ProcessValueKind::CheckedIndex { index, valid, .. } => free(*index) && free(*valid),
            ProcessValueKind::Binary { left, right, .. } => free(*left) && free(*right),
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => free(*condition) && free(*then_value) && free(*else_value),
            ProcessValueKind::Match { scrutinee, arms } => {
                free(*scrutinee) && arms.iter().all(|arm| free(arm.value))
            }
            ProcessValueKind::Construct { fields, spread, .. } => {
                spread.is_none_or(free) && fields.iter().all(|field| field.value.is_none_or(free))
            }
            ProcessValueKind::Concat(values)
                if !concat_joins_codes(design, ProcessValueId(facts.len() as u32)) =>
            {
                values.iter().all(|value| {
                    let encoding = process_scalar_logic_encoding(design, *value);
                    siox::ir::known_part(design, &facts, encoding, *value)
                })
            }
            ProcessValueKind::Array(values) | ProcessValueKind::Concat(values) => {
                values.iter().all(|value| free(*value))
            }
            // An element of an array of vectors holds their codes.
            ProcessValueKind::Index { base, index } => {
                free(*base)
                    && free(*index)
                    && !process_value_layout(design, *base)
                        .is_some_and(|layout| composite_holds_codes(design, layout))
            }
            ProcessValueKind::String(_)
            | ProcessValueKind::Definition(_)
            | ProcessValueKind::Intrinsic(_)
            | ProcessValueKind::Associated { .. }
            | ProcessValueKind::Range { .. }
            | ProcessValueKind::Invalid => false,
            // A recursive call of a shared value function over binary
            // arguments; the shared body's own result is checked at the call.
            ProcessValueKind::Call { arguments, .. } => arguments.iter().all(|value| free(*value)),
        };
        facts.push(meta_free);
    }
    facts
}

/// Emit the companion of one packed Process value: the bits of each element's
/// code above the lowest, which the value plane has. Those of a binary element
/// are zero: reads take its code from the value plane.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_packed_meta_in_layout<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let request = cache.request(id, active);
    let value = process_packed_meta_in_layout_built(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
    );
    cache.finish(request, id, value);
    value
}

/// [`process_packed_meta_in_layout`] once its request is recorded.
#[allow(clippy::too_many_arguments)]
fn process_packed_meta_in_layout_built<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let key = (id, cache.key(id, active, None).1, layout.clone());
    if let Some(value) = cache.metadata_value(&key) {
        debug::capture_metadata(builder, design, cache, id, layout);
        return Some(value);
    }
    let value = process_packed_meta_uncached(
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
    cache.insert_metadata(key, value);
    if cache.debug.is_some() {
        // An inspected value shows its plane in this layout beside it.
        process_value_in_layout(
            context,
            module,
            builder,
            design,
            id,
            layout,
            active,
            index_sites,
            cache,
        );
    }
    debug::capture_metadata(builder, design, cache, id, layout);
    Some(value)
}

/// The bits of `plane`, which `id` is stored as, for what its elements count
/// as a number or a condition: of an unknown one its encoding's value bit,
/// which the plane beside a companion need not hold.
#[allow(clippy::too_many_arguments)]
pub(super) fn counted_bits<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    plane: IntValue<'ctx>,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let free = cache.meta_free.get(id.0 as usize).copied().unwrap_or(false);
    let packed = process_value_layout(design, id)
        .and_then(|layout| Some((layout, packed_logic_layout(design, layout)?)))
        .filter(|_| !free);
    let Some((layout, (elements, encoding))) = packed else {
        return Some(plane);
    };
    if plane.get_type().get_bit_width() != elements {
        return Some(plane);
    }
    let Some(companion) = process_packed_meta_in_layout(
        context,
        module,
        builder,
        design,
        id,
        layout,
        active,
        index_sites,
        cache,
    ) else {
        return Some(plane);
    };
    number_bits(context, builder, plane, companion, encoding)
}

#[allow(clippy::too_many_arguments)]
fn process_packed_meta_uncached<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let (width, encoding) = packed_logic_layout(design, layout)?;
    let meta_width = companion_width(width)?;
    let ty = companion_type(context, width)?;
    let value = design.process_ir.values.get(id.0 as usize)?;
    let scalar_logic = width == 1 && process_scalar_logic_encoding(design, id).is_some();
    if scalar_logic {
        let value = process_value_at(
            context,
            module,
            builder,
            design,
            id,
            value.bit_width?,
            false,
            active,
            index_sites,
            cache,
        )?;
        return compact_discriminant(context, builder, encoding, value);
    }
    if cache.meta_free.get(id.0 as usize).copied().unwrap_or(false) {
        return Some(ty.const_zero());
    }
    if aggregate_metadata_projection(design, id) {
        return process_aggregate_projection_meta(
            context,
            module,
            builder,
            design,
            id,
            layout,
            active,
            index_sites,
            cache,
        );
    }
    match &value.kind {
        ProcessValueKind::Number(_)
        | ProcessValueKind::Given(_)
        | ProcessValueKind::BitString { .. }
        | ProcessValueKind::Default => Some(ty.const_zero()),
        ProcessValueKind::String(text) => {
            let LayoutKind::Packed {
                element_enum: Some(element),
                ..
            } = &layout.kind
            else {
                return None;
            };
            packed_string_meta(context, design, text, width, element, encoding)
        }
        ProcessValueKind::Storage(storage) => {
            (storage_meta_width(design, *storage) == Some(meta_width)).then(|| {
                state_value(
                    context,
                    module,
                    builder,
                    &storage_meta_read_name(module, *storage),
                    meta_width,
                )
            })?
        }
        ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => (storage_meta_width(design, *storage) == Some(meta_width)).then(|| {
            state_value(
                context,
                module,
                builder,
                &storage_meta_old_name(*storage),
                meta_width,
            )
        })?,
        ProcessValueKind::Local { process, local } => {
            (local_meta_width(design, *process, *local) == Some(meta_width)).then(|| {
                state_value(
                    context,
                    module,
                    builder,
                    &local_meta_name(*process, *local),
                    meta_width,
                )
            })?
        }
        ProcessValueKind::Signal { signals, state }
            if !matches!(state, ProcessSignalState::Event) =>
        {
            let mut result = ty.const_zero();
            let mut offset = 0u32;
            for signal in signals {
                let signal_width = design.signal_width(*signal)?;
                if let Some(companion) = design.meta_of.get(&signal.0).copied() {
                    let companion = cached_signal_value(
                        context,
                        module,
                        builder,
                        design,
                        &[SignalId(companion)],
                        *state,
                        companion_width(signal_width)?,
                        cache,
                    )?;
                    result = insert_companion(builder, result, companion, offset)?;
                }
                offset = offset.checked_add(signal_width)?;
            }
            (offset == width).then_some(result)
        }
        ProcessValueKind::Unary { operation, operand } => match operation {
            ProcessUnaryOp::Not => elementwise_meta(
                context,
                module,
                builder,
                design,
                id,
                layout,
                active,
                index_sites,
                cache,
            ),
            ProcessUnaryOp::Neg => {
                let unknown = arithmetic_unknown(
                    context,
                    module,
                    builder,
                    design,
                    &[*operand],
                    layout,
                    active,
                    index_sites,
                    cache,
                )?;
                let poisoned = packed_unknown_meta(context, width, encoding)?;
                builder
                    .build_select(unknown, poisoned, ty.const_zero(), "pv.meta.arithmetic")
                    .ok()
                    .map(|value| value.into_int_value())
            }
            ProcessUnaryOp::RealToInteger
            | ProcessUnaryOp::IntegerToReal
            | ProcessUnaryOp::IntegerToNatural
            | ProcessUnaryOp::NaturalToInteger
            | ProcessUnaryOp::RealToNatural
            | ProcessUnaryOp::NaturalToReal
            | ProcessUnaryOp::Fits { .. }
            | ProcessUnaryOp::WordToNumber { .. }
            | ProcessUnaryOp::Real(_) => None,
        },
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match operation {
            ProcessBinaryOp::And
            | ProcessBinaryOp::Or
            | ProcessBinaryOp::Xor
            | ProcessBinaryOp::Resolve => elementwise_meta(
                context,
                module,
                builder,
                design,
                id,
                layout,
                active,
                index_sites,
                cache,
            ),
            ProcessBinaryOp::Add
            | ProcessBinaryOp::Sub
            | ProcessBinaryOp::Mul
            | ProcessBinaryOp::Div
            | ProcessBinaryOp::Rem
            | ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedMul
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem => {
                let unknown = arithmetic_unknown(
                    context,
                    module,
                    builder,
                    design,
                    &[*left, *right],
                    layout,
                    active,
                    index_sites,
                    cache,
                )?;
                let poisoned = packed_unknown_meta(context, width, encoding)?;
                builder
                    .build_select(unknown, poisoned, ty.const_zero(), "pv.meta.arithmetic")
                    .ok()
                    .map(|value| value.into_int_value())
            }
            ProcessBinaryOp::Shl | ProcessBinaryOp::Shr | ProcessBinaryOp::ArithmeticShr => {
                packed_shift(
                    context,
                    module,
                    builder,
                    design,
                    (operation, *left, *right),
                    layout,
                    false,
                    active,
                    index_sites,
                    cache,
                )
            }
            _ => None,
        },
        ProcessValueKind::PackedSlice { base, left, right } => {
            let base_layout = process_value_layout(design, *base)?;
            let (base_width, _) = packed_logic_layout(design, base_layout)?;
            let base_meta = process_packed_meta_in_layout(
                context,
                module,
                builder,
                design,
                *base,
                base_layout,
                active,
                index_sites,
                cache,
            )?;
            if base_meta.get_type().get_bit_width() != companion_width(base_width)? {
                return None;
            }
            let span = packed_span(base_layout, *left, *right)?;
            let part = extract_companion(builder, base_meta, span.bits().1, span.width())?;
            if span.reversed() {
                reverse_companion(builder, part, span.field)
            } else {
                Some(part)
            }
        }
        ProcessValueKind::Index { .. } if composite_index(design, id).is_some() => {
            let read = composite_read(
                context,
                module,
                builder,
                design,
                id,
                active,
                index_sites,
                cache,
            );
            read?
                .1
                .filter(|meta| meta.get_type().get_bit_width() == meta_width)
        }
        ProcessValueKind::Index { base, index } if width == 1 => {
            let base_layout = process_value_layout(design, *base)?;
            packed_logic_layout(design, base_layout)?;
            let discriminant = packed_index_discriminant(
                context,
                module,
                builder,
                design,
                *base,
                *index,
                base_layout,
                CODE_BITS,
                active,
                index_sites,
                cache,
            )?;
            compact_discriminant(context, builder, encoding, discriminant)
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            let condition = process_value_at(
                context,
                module,
                builder,
                design,
                *condition,
                1,
                false,
                active,
                index_sites,
                cache,
            )?;
            // An arm's checks count where it is chosen, as its value's do.
            let checked_arms =
                cache.requires_activity(*then_value) || cache.requires_activity(*else_value);
            let (then_active, else_active) = if checked_arms {
                let not_selected = builder.build_not(condition, "pv.meta.select.not").ok()?;
                (
                    Some(cache.narrow(builder, active, condition, "pv.meta.then.active")?),
                    Some(cache.narrow(builder, active, not_selected, "pv.meta.else.active")?),
                )
            } else {
                (active, active)
            };
            let then_value = process_packed_meta_in_layout(
                context,
                module,
                builder,
                design,
                *then_value,
                layout,
                then_active,
                index_sites,
                cache,
            )?;
            let else_value = process_packed_meta_in_layout(
                context,
                module,
                builder,
                design,
                *else_value,
                layout,
                else_active,
                index_sites,
                cache,
            )?;
            builder
                .build_select(condition, then_value, else_value, "pv.meta.select")
                .ok()
                .map(|value| value.into_int_value())
        }
        ProcessValueKind::Match { scrutinee, arms } => {
            let scrutinee_value = process_value(
                context,
                module,
                builder,
                design,
                *scrutinee,
                active,
                index_sites,
                cache,
            )?;
            let unknown = match_scrutinee_unknown(
                context,
                module,
                builder,
                design,
                *scrutinee,
                arms.iter().map(|arm| &arm.pattern),
                active,
                index_sites,
                cache,
            );
            let eligible = process_match_eligibility(
                context,
                builder,
                design,
                *scrutinee,
                scrutinee_value,
                unknown,
                arms,
            )?;
            let mut result = None;
            for (arm, eligible) in arms.iter().zip(eligible).rev() {
                // An arm's checks count where it is chosen, as its value's do.
                let arm_active = if cache.requires_activity(arm.value) {
                    Some(cache.narrow(builder, active, eligible, "pv.meta.match.arm.active")?)
                } else {
                    active
                };
                let value = process_packed_meta_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    arm.value,
                    layout,
                    arm_active,
                    index_sites,
                    cache,
                )?;
                result = Some(match result {
                    Some(other) => builder
                        .build_select(eligible, value, other, "pv.meta.match")
                        .ok()?
                        .into_int_value(),
                    None => value,
                });
            }
            result
        }
        ProcessValueKind::Concat(parts) => {
            let mut result = ty.const_zero();
            let mut placed = concat_parts(design, layout, parts)?;
            let one = repeated(parts).is_some();
            placed.truncate(if one { 1 } else { parts.len() });
            for (part, part_layout, offset) in placed {
                let metadata = process_packed_meta_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    part,
                    &part_layout,
                    active,
                    index_sites,
                    cache,
                )?;
                if one {
                    return repeat_companion(builder, metadata, parts.len() as u32);
                }
                result = insert_companion(builder, result, metadata, offset)?;
            }
            Some(result)
        }
        ProcessValueKind::RawResize { operand } | ProcessValueKind::InlineCall { operand, .. } => {
            let operand_layout = packed_operand_layout(design, layout, *operand)?;
            let (operand_width, _) = packed_logic_layout(design, &operand_layout)?;
            let operand = process_packed_meta_in_layout(
                context,
                module,
                builder,
                design,
                *operand,
                &operand_layout,
                active,
                index_sites,
                cache,
            )?;
            let fitted = resize_companion(builder, operand, width)?;
            (operand_width != 0).then_some(fitted)
        }
        _ => None,
    }
}

/// Each part of a concatenation in `layout` with a layout of its own elements
/// and the element it starts at: the first part is the highest.
fn concat_parts(
    design: &Design,
    layout: &SourceLayout,
    parts: &[ProcessValueId],
) -> Option<Vec<(ProcessValueId, SourceLayout, u32)>> {
    let LayoutKind::Packed {
        width,
        family,
        owner,
        signed,
        element_enum,
        element_owner,
        ..
    } = &layout.kind
    else {
        return None;
    };
    let mut offset = *width;
    let mut placed = Vec::with_capacity(parts.len());
    for part in parts {
        let part_width = concat_part_width(design, *part, false)?;
        offset = offset.checked_sub(part_width)?;
        let part_layout = SourceLayout {
            span: design.process_ir.values.get(part.0 as usize)?.span,
            kind: LayoutKind::Packed {
                width: part_width,
                field: 1,
                family: family.clone(),
                owner: *owner,
                signed: *signed,
                range: Some(LayoutRange {
                    left: 0,
                    right: i64::from(part_width).checked_sub(1)?,
                }),
                element_enum: element_enum.clone(),
                element: None,
                element_owner: *element_owner,
            },
        };
        placed.push((*part, part_layout, offset));
    }
    (offset == 0).then_some(placed)
}

/// Whether an operand of arithmetic in `layout` has an unknown element: every
/// element of the result is unknown then.
#[allow(clippy::too_many_arguments)]
fn arithmetic_unknown<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    operands: &[ProcessValueId],
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let mut unknown = None;
    for operand in operands {
        let operand_layout = packed_arithmetic_operand_layout(design, layout, *operand)?;
        let (width, encoding) = packed_logic_layout(design, &operand_layout)?;
        let metadata = process_packed_meta_in_layout(
            context,
            module,
            builder,
            design,
            *operand,
            &operand_layout,
            active,
            index_sites,
            cache,
        )?;
        let one = packed_meta_unknown(context, builder, metadata, width, encoding)?;
        unknown = Some(match unknown {
            Some(other) => builder
                .build_or(other, one, "pv.meta.arithmetic.unknown")
                .ok()?,
            None => one,
        });
    }
    unknown
}

/// A shift of `left` by `right` in `layout`: of its value plane, or of its
/// companion. Both move alike.
#[allow(clippy::too_many_arguments)]
fn packed_shift<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (operation, left, right): (&ProcessBinaryOp, ProcessValueId, ProcessValueId),
    layout: &SourceLayout,
    plane: bool,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let (width, _) = packed_logic_layout(design, layout)?;
    let left_layout = packed_shift_operand_layout(design, layout, (left, right))?;
    let (left_width, _) = packed_logic_layout(design, &left_layout)?;
    // A wider operand shifts at its width, then gives the result's elements.
    let at = width.max(left_width);
    let shift = if plane { shift_plane } else { shift_companion };
    let narrow = |value| match plane {
        true => fit(builder, value, width),
        false => resize_companion(builder, value, width),
    };
    let read = if plane {
        process_value_in_layout
    } else {
        process_packed_meta_in_layout
    };
    let left = read(
        context,
        module,
        builder,
        design,
        left,
        &left_layout,
        active,
        index_sites,
        cache,
    )?;
    let mut left = if plane {
        fit(builder, left, at)?
    } else {
        resize_companion(builder, left, at)?
    };
    // A narrower operand of an arithmetic shift is in the top first, so its
    // sign fills what it lacks.
    if let Some(lacks @ 1..) = width
        .checked_sub(left_width)
        .filter(|_| *operation == ProcessBinaryOp::ArithmeticShr)
    {
        let lacks = context.i32_type().const_int(u64::from(lacks), false);
        left = shift(builder, left, &ProcessBinaryOp::Shl, lacks)?;
        left = shift(builder, left, operation, lacks)?;
    }
    let amount_width = design.process_ir.values.get(right.0 as usize)?.bit_width?;
    let amount = process_value_at(
        context,
        module,
        builder,
        design,
        right,
        amount_width,
        false,
        active,
        index_sites,
        cache,
    )?;
    narrow(shift(builder, left, operation, amount)?)
}

/// The value plane of a packed value that is computed, where the plane holds
/// the lowest bit of every code: of an unknown element too, which the same
/// operation on the operands' bits does not give. `Some(None)` for a value
/// whose own bits are its plane.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_packed_plane<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<Option<IntValue<'ctx>>> {
    let free = cache.meta_free.get(id.0 as usize).copied().unwrap_or(false);
    if free {
        return Some(None);
    }
    let Some((width, encoding)) = packed_logic_layout(design, layout) else {
        return Some(None);
    };
    // One element that is a scalar's code, or part of an aggregate.
    if width == 1 && process_scalar_logic_encoding(design, id).is_some()
        || aggregate_metadata_projection(design, id)
    {
        return Some(None);
    }
    let kind = &design.process_ir.values.get(id.0 as usize)?.kind;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let operands = match kind {
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Neg,
            operand,
        } => vec![*operand],
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } if packed_arithmetic(operation) => vec![*left, *right],
        _ => Vec::new(),
    };
    let bitwise = matches!(
        kind,
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Not,
            ..
        } | ProcessValueKind::Binary {
            operation: ProcessBinaryOp::And
                | ProcessBinaryOp::Or
                | ProcessBinaryOp::Xor
                | ProcessBinaryOp::Resolve,
            ..
        }
    );
    if bitwise || !operands.is_empty() {
        if bitwise {
            let plane = elementwise_plane(
                context,
                module,
                builder,
                design,
                id,
                layout,
                active,
                index_sites,
                cache,
            );
            return Some(plane);
        }
        // The bits are right wherever the result is known.
        let bits = match wrapping_planes(
            context,
            module,
            builder,
            design,
            kind,
            (layout, width, encoding),
            active,
            index_sites,
            cache,
        ) {
            Some(bits) => bits,
            None => process_value_at(
                context,
                module,
                builder,
                design,
                id,
                width,
                false,
                active,
                index_sites,
                cache,
            )?,
        };
        // Unknown where its companion is, which tested the operands once:
        // no code but a binary one has a companion of zeros.
        let companion = process_packed_meta_in_layout(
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
        let known = companion.get_type().const_zero();
        let unknown = builder
            .build_int_compare(IntPredicate::NE, companion, known, "pv.plane.unknown")
            .ok()?;
        let poisoned = match plane_bit(encoding, encoding.canonical_unknown()?)? {
            0 => ty.const_zero(),
            _ => ty.const_all_ones(),
        };
        let plane = builder.build_select(unknown, poisoned, bits, "pv.plane.arithmetic");
        return Some(Some(plane.ok()?.into_int_value()));
    }
    let mut read = |id: ProcessValueId, layout: &SourceLayout| {
        process_value_in_layout(
            context,
            module,
            builder,
            design,
            id,
            layout,
            active,
            index_sites,
            cache,
        )
    };
    let plane = match kind {
        ProcessValueKind::Binary {
            operation:
                operation @ (ProcessBinaryOp::Shl
                | ProcessBinaryOp::Shr
                | ProcessBinaryOp::ArithmeticShr),
            left,
            right,
        } => packed_shift(
            context,
            module,
            builder,
            design,
            (operation, *left, *right),
            layout,
            true,
            active,
            index_sites,
            cache,
        )?,
        ProcessValueKind::PackedSlice { base, left, right } => {
            let base_layout = process_value_layout(design, *base)?;
            packed_logic_layout(design, base_layout)?;
            let span = packed_span(base_layout, *left, *right)?;
            let base = read(*base, base_layout)?;
            let part = extract_region(builder, base, span.bits().1, span.width())?;
            if span.reversed() {
                reverse_elements(builder, part, span.field)?
            } else {
                part
            }
        }
        ProcessValueKind::Concat(parts) => {
            let mut result = ty.const_zero();
            let mut placed = concat_parts(design, layout, parts)?;
            let one = repeated(parts).is_some();
            placed.truncate(if one { 1 } else { parts.len() });
            for (part, part_layout, offset) in placed {
                let (part_width, _) = packed_logic_layout(design, &part_layout)?;
                let plane = read(part, &part_layout)?;
                if one {
                    let plane = fit(builder, plane, part_width)?;
                    let filled = repeat_region(builder, plane, parts.len() as u32)?;
                    return Some(Some(filled));
                }
                result = insert_region(builder, result, plane, offset, part_width)?;
            }
            result
        }
        ProcessValueKind::RawResize { operand } => {
            let operand_layout = packed_operand_layout(design, layout, *operand)?;
            let plane = read(*operand, &operand_layout)?;
            fit(builder, plane, width)?
        }
        _ => return Some(None),
    };
    Some(Some(plane))
}

/// The bits of a wrapping `+ - *` over operands as wide as its result, from
/// the operands' planes as they are. Where every operand is known its plane
/// is the number it counts as, unless some code that is not unknown has a
/// lowest bit other than its value; and where one is not, the result is
/// poisoned, so the bits are not read. `None` where they have to be counted.
#[allow(clippy::too_many_arguments)]
fn wrapping_planes<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    kind: &ProcessValueKind,
    (layout, width, encoding): (&SourceLayout, u32, &siox::ir::LogicEncoding),
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let ProcessValueKind::Binary {
        operation,
        left,
        right,
    } = kind
    else {
        return None;
    };
    let counted = |code: &u64| {
        encoding.unknown.contains(code) || plane_bit(encoding, *code) == encoding.value_bit(*code)
    };
    if !encoding.value_bits.keys().all(counted) {
        return None;
    }
    let operands = [*left, *right].map(|operand| {
        let operand_layout = packed_arithmetic_operand_layout(design, layout, operand)?;
        let (operand_width, _) = packed_logic_layout(design, &operand_layout)?;
        (operand_width == width).then_some((operand, operand_layout))
    });
    let [Some((left, left_layout)), Some((right, right_layout))] = operands else {
        return None;
    };
    let mut plane = |operand, operand_layout: &SourceLayout| {
        // A number beside a vector wraps into it, by its sign: -5 beside a
        // `signed<65>` was 2^64 - 5.
        if process_value_packed_width(design, operand).is_none() {
            let signed = process_value_is_signed(design, operand);
            return process_value_at(
                context,
                module,
                builder,
                design,
                operand,
                width,
                signed,
                active,
                index_sites,
                cache,
            );
        }
        let plane = process_value_in_layout(
            context,
            module,
            builder,
            design,
            operand,
            operand_layout,
            active,
            index_sites,
            cache,
        )?;
        fit(builder, plane, width)
    };
    let (left, right) = (plane(left, &left_layout)?, plane(right, &right_layout)?);
    let bits = match operation {
        ProcessBinaryOp::Add | ProcessBinaryOp::SignedAdd => {
            builder.build_int_add(left, right, "pv.plane.add")
        }
        ProcessBinaryOp::Sub | ProcessBinaryOp::SignedSub => {
            builder.build_int_sub(left, right, "pv.plane.sub")
        }
        ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul => {
            builder.build_int_mul(left, right, "pv.plane.mul")
        }
        _ => return None,
    };
    bits.ok()
}

/// Whether `operation` on packed vectors gives unknown elements throughout
/// once an operand has one.
pub(super) fn packed_arithmetic(operation: &ProcessBinaryOp) -> bool {
    matches!(
        operation,
        ProcessBinaryOp::Add
            | ProcessBinaryOp::Sub
            | ProcessBinaryOp::Mul
            | ProcessBinaryOp::Div
            | ProcessBinaryOp::Rem
            | ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedMul
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem
    )
}

/// The bit the value plane holds for an element of `code`: the value of a
/// binary one, and the lowest bit of any other.
pub(super) fn plane_bit(encoding: &siox::ir::LogicEncoding, code: u64) -> Option<u64> {
    if !encoding.binary.contains(&code) {
        return encoding.value_bits.contains_key(&code).then_some(code & 1);
    }
    encoding.value_bit(code)
}

/// The code of an element from its bit of the value plane and its part of the
/// companion, `width` bits wide.
pub(super) fn packed_discriminant<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    encoding: &siox::ir::LogicEncoding,
    value_bit: IntValue<'ctx>,
    metadata: Option<IntValue<'ctx>>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let low = ty.const_int(encoding.binary_value(false)?, false);
    let high = ty.const_int(encoding.binary_value(true)?, false);
    // Preserve the std-defined codes without introducing branchy -O0 selects
    // into native-input inspection before LLVM's prologue_end marker.
    let bit = fit(builder, value_bit, width)?;
    let delta = builder
        .build_int_mul(bit, high.const_sub(low), "pv.logic.binary.delta")
        .ok()?;
    let clean = builder.build_int_add(low, delta, "pv.logic.binary").ok()?;
    let Some(metadata) = metadata else {
        return Some(clean);
    };
    // The companion has the code's bits above the plane's.
    let wide = width.max(CODE_BITS);
    let rest = fit(builder, metadata, wide)?;
    let held = rest
        .get_type()
        .const_int(u64::from(CODE_BITS - GROUPS), false);
    let rest = builder.build_left_shift(rest, held, "pv.logic.rest").ok()?;
    let code = builder
        .build_or(rest, fit(builder, bit, wide)?, "pv.logic.code")
        .ok()?;
    let code = fit(builder, code, width)?;
    // A binary value's code need not be its bit.
    if low.is_null() && high == ty.const_int(1, false) {
        return Some(code);
    }
    let known = builder
        .build_int_compare(
            IntPredicate::EQ,
            metadata,
            metadata.get_type().const_zero(),
            "pv.logic.known",
        )
        .ok()?;
    let code = builder.build_select(known, clean, code, "pv.logic.discriminant");
    code.ok().map(|value| value.into_int_value())
}

/// The value bit of an element that is `value`. X/Z and weak states need not
/// have the same parity as their encoded value bit.
pub(super) fn logic_value_bit<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    encoding: &siox::ir::LogicEncoding,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    logic_bit(context, builder, value, &encoding.value_bits, |code| {
        encoding.value_bit(code)
    })
}

/// The bit of the value plane for an element that is `value`: see
/// [`plane_bit`].
pub(super) fn logic_plane_bit<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    encoding: &siox::ir::LogicEncoding,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    logic_bit(context, builder, value, &encoding.value_bits, |code| {
        plane_bit(encoding, code)
    })
}

/// Whether `value` is one of the `codes` that `bit` is set for.
fn logic_bit<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    codes: &HashMap<u64, bool>,
    bit: impl Fn(u64) -> Option<u64>,
) -> Option<IntValue<'ctx>> {
    let mut high = codes
        .keys()
        .filter(|code| bit(**code) == Some(1))
        .copied()
        .collect::<Vec<_>>();
    high.sort_unstable();
    let width = value.get_type().get_bit_width();
    // The bit is bit `at` of every code.
    let at = (0..width.min(64)).filter(|_| !codes.is_empty()).find(|at| {
        codes
            .keys()
            .all(|code| bit(*code) == Some((code >> at) & 1))
    });
    if let Some(at) = at {
        let shifted = match at {
            0 => value,
            _ => builder
                .build_right_shift(
                    value,
                    value.get_type().const_int(u64::from(at), false),
                    false,
                    "pv.logic.value.down",
                )
                .ok()?,
        };
        return builder
            .build_int_truncate(shifted, context.bool_type(), "pv.logic.value.bit")
            .ok();
    }
    if high.len() > 1 {
        if let Some(bit) = code_in(context, builder, value, &high, "pv.logic.value.bit") {
            return Some(bit);
        }
    }
    let mut result = context.bool_type().const_zero();
    for discriminant in high {
        let member = builder
            .build_int_compare(
                IntPredicate::EQ,
                value,
                value.get_type().const_int(discriminant, false),
                "pv.logic.value.member",
            )
            .ok()?;
        result = builder
            .build_or(result, member, "pv.logic.value.bit")
            .ok()?;
    }
    Some(result)
}

/// Whether the narrow code `value` is one of `members`: the bit of a mask
/// at the code, past a comparison per member. `None` for a code too wide
/// for a word of its members.
fn code_in<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    members: &[u64],
    name: &str,
) -> Option<IntValue<'ctx>> {
    let width = value.get_type().get_bit_width();
    if width > 6 {
        return None;
    }
    let lanes = 1u32 << width;
    let mask = (members.iter())
        .filter(|member| **member < u64::from(lanes))
        .fold(0u64, |mask, member| mask | (1 << member));
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(lanes.max(8))?)
        .ok()?;
    let at = builder
        .build_int_z_extend_or_bit_cast(value, ty, "pv.code.at")
        .ok()?;
    let shifted = builder
        .build_right_shift(ty.const_int(mask, false), at, false, "pv.code.in")
        .ok()?;
    builder
        .build_int_truncate(shifted, context.bool_type(), name)
        .ok()
}

/// The companion of one element that is `value`.
pub(super) fn compact_discriminant<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    encoding: &siox::ir::LogicEncoding,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let code = context
        .custom_width_int_type(std::num::NonZeroU32::new(CODE_BITS)?)
        .ok()?;
    let value = fit(builder, value, CODE_BITS)?;
    // Where no binary code has a companion bit, the field is the code's.
    let shift = CODE_BITS - GROUPS;
    if encoding
        .binary
        .iter()
        .all(|discriminant| discriminant >> shift == 0)
    {
        return extract_region(builder, value, shift, GROUPS);
    }
    let mut binary = context.bool_type().const_zero();
    for discriminant in &encoding.binary {
        let member = builder
            .build_int_compare(
                IntPredicate::EQ,
                value,
                code.const_int(*discriminant, false),
                "pv.logic.compact.member",
            )
            .ok()?;
        binary = builder
            .build_or(binary, member, "pv.logic.compact.binary")
            .ok()?;
    }
    let field = builder
        .build_select(binary, code.const_zero(), value, "pv.logic.compact")
        .ok()?
        .into_int_value();
    extract_region(builder, field, CODE_BITS - GROUPS, GROUPS)
}

/// Convert one scalar logic enum through the source-defined `LogicEncoding`
/// contracts. A binding may connect differently represented logic domains
/// (for example a four-bit `Logic` discriminant to a one-bit `Bit` port), so
/// raw truncation is not a representation-safe connection rule.
pub(super) fn convert_logic_scalar<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    source: &siox::ir::LogicEncoding,
    target: &siox::ir::LogicEncoding,
    value: IntValue<'ctx>,
    target_width: u32,
) -> Option<IntValue<'ctx>> {
    let source_width = value.get_type().get_bit_width();
    let source_ty = value.get_type();
    let target_ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(target_width)?)
        .ok()?;
    let low = target_ty.const_int(target.binary_value(false)?, false);
    let mut converted = low;
    let mut entries = source.value_bits.iter().collect::<Vec<_>>();
    entries.sort_by_key(|(discriminant, _)| **discriminant);
    for (&discriminant, &bit) in entries.into_iter().rev() {
        let selected = target_ty.const_int(target.binary_value(bit)?, false);
        let member = builder
            .build_int_compare(
                IntPredicate::EQ,
                value,
                source_ty.const_int(discriminant, false),
                "pv.binding.logic.member",
            )
            .ok()?;
        converted = builder
            .build_select(member, selected, converted, "pv.binding.logic")
            .ok()?
            .into_int_value();
    }
    (source_width != 0).then_some(converted)
}

pub(super) fn adapt_binding_value<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    source_layout: &SourceLayout,
    target_layout: &SourceLayout,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let (source_width, source) = scalar_logic_encoding(design, source_layout)?;
    let (target_width, target) = scalar_logic_encoding(design, target_layout)?;
    (value.get_type().get_bit_width() == source_width).then_some(())?;
    convert_logic_scalar(context, builder, source, target, value, target_width)
}
