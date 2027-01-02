//! Lowering a Process value to LLVM.

use super::*;

/// Whether a layout is a kernel-integer scalar.
/// A struct field or array element (`base` at the `selected` slice) read as
/// a value of `width` bits. A ranged integer is stored in its range's width
/// (a `c_int` field in 32 bits), so it widens as the number it holds; any
/// other mismatch has no reading.
#[allow(clippy::too_many_arguments)]
fn scalar_in_layout<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let stored = layout_width(layout)?;
    if stored == width {
        return process_value_in_layout(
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
    if !matches!(layout.kind, LayoutKind::Scalar { .. }) {
        return None;
    }
    // Read the slice from its base directly: emitting `id` in its own layout
    // would come back here.
    let (base, selected) = match &design.process_ir.values.get(id.0 as usize)?.kind {
        ProcessValueKind::Field { base, field } => {
            let base_layout = process_value_layout(design, *base)?;
            (*base, field_slice(base_layout, field)?)
        }
        ProcessValueKind::Index { base, index } => {
            let base_layout = process_value_layout(design, *base)?;
            (
                *base,
                array_slice(base_layout, process_constant_i64(design, *index)?)?,
            )
        }
        _ => return None,
    };
    let base_layout = process_value_layout(design, base)?;
    let packed = process_value_in_layout(
        context,
        module,
        builder,
        design,
        base,
        base_layout,
        active,
        index_sites,
        cache,
    )?;
    let value = extract_region(builder, packed, selected.offset, selected.width)?;
    if process_layout_is_signed(layout) {
        fit_signed(builder, value, width)
    } else {
        fit(builder, value, width)
    }
}

/// `id`, which has no form of its own in the scalar or packed `layout`, as wide
/// as that. A vector among the elements of another is its own plane there, not
/// what it counts for.
#[allow(clippy::too_many_arguments)]
fn plane_at<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    (layout, width): (&SourceLayout, u32),
    signed: bool,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let packed = |layout: &SourceLayout| packed_logic_layout(design, layout).is_some();
    let own = process_value_layout(design, id)
        .filter(|own| packed(layout) && packed(own) && *own != layout);
    match own {
        Some(own) => {
            let plane = process_value_in_layout(
                context,
                module,
                builder,
                design,
                id,
                own,
                active,
                index_sites,
                cache,
            )?;
            fit(builder, plane, width)
        }
        None => process_value_at(
            context,
            module,
            builder,
            design,
            id,
            width,
            signed,
            active,
            index_sites,
            cache,
        ),
    }
}

/// Whether `layout` is of an `integer` or a `natural`, which a range holds in
/// fewer bits.
pub(super) fn number_scalar(layout: &SourceLayout) -> bool {
    matches!(
        layout.kind,
        LayoutKind::Scalar {
            domain: siox::ir::ScalarDomain::Integer | siox::ir::ScalarDomain::Natural,
            ..
        }
    )
}

/// Emit a value using an expected recursive layout. Aggregates have no LLVM
/// ABI of their own; they are packed only inside the design object so field
/// reads, copies, and bindings share one exact-width representation.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_value_in_layout<'ctx>(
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
    let value = process_value_in_layout_built(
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

/// [`process_value_in_layout`] once its request is recorded.
#[allow(clippy::too_many_arguments)]
fn process_value_in_layout_built<'ctx>(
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
    // A place in another frame of the same shape converts element by element.
    if let Some(own) = reframed_from(design, id, layout) {
        let value = process_value_in_layout(
            context,
            module,
            builder,
            design,
            id,
            own,
            active,
            index_sites,
            cache,
        )?;
        return reframe(builder, design, value, own, layout);
    }
    let width = process_value_width_in_layout(design, id, layout)?;
    if let Some(parameter) = cache.parameters.get(&id).copied() {
        debug::capture_value(builder, design, cache, id, parameter);
        return fit(builder, parameter, width);
    }
    if let Some(parameter) = debug::argument_value(
        module,
        builder,
        design,
        cache,
        (id, width, false, Some(layout.clone())),
        active,
    ) {
        debug::capture_plane(builder, design, cache, id, parameter);
        return Some(parameter);
    }
    let cache_key = cache.key(id, active, Some(width));
    if let Some(value) = cache.emitted_value(cache_key) {
        debug::capture_plane(builder, design, cache, id, value);
        return (value.get_type().get_bit_width() == width).then_some(value);
    }
    let value = design.process_ir.values.get(id.0 as usize)?;
    let _location = debug::ValueLocationGuard::new(builder, cache, value.span);
    // A shared call already has the layout's representation at its width.
    if value.bit_width == Some(width) && matches!(value.kind, ProcessValueKind::SharedCall { .. }) {
        return process_value(
            context,
            module,
            builder,
            design,
            id,
            active,
            index_sites,
            cache,
        );
    }
    let emitted = match &value.kind {
        // The frame shows the call's number: the plane is its operand's.
        ProcessValueKind::InlineCall { operand, .. }
            if debug::frames_numbers(design, cache, id, layout) =>
        {
            process_value(
                context,
                module,
                builder,
                design,
                id,
                active,
                index_sites,
                cache,
            )?;
            inline_operand_in_layout(
                context,
                module,
                builder,
                design,
                *operand,
                (layout, width),
                active,
                index_sites,
                cache,
            )?
        }
        ProcessValueKind::InlineCall {
            operand, source, ..
        } => {
            if cache.debug.is_none() {
                evaluate_given(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    active,
                    index_sites,
                    cache,
                )?;
            }
            debug::inline_value(
                module,
                builder,
                design,
                id,
                *operand,
                source.as_deref(),
                width,
                false,
                Some(layout),
                active,
                index_sites,
                cache,
                |builder, cache, active, operand| {
                    inline_operand_in_layout(
                        context,
                        module,
                        builder,
                        design,
                        operand,
                        (layout, width),
                        active,
                        index_sites,
                        cache,
                    )
                },
            )?
        }
        ProcessValueKind::Storage(storage) => match storage_state_width(design, *storage) {
            Some(storage_width) if storage_width == width => state_value(
                context,
                module,
                builder,
                &storage_read_name(module, *storage),
                width,
            )?,
            Some(_)
                if matches!(
                    layout.kind,
                    LayoutKind::Scalar { .. } | LayoutKind::Packed { .. }
                ) =>
            {
                // A narrow constrained integer widens by its own range: as
                // zero-extended, `integer<-8..7>` holding -5 copied as 11.
                plane_at(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    (layout, width),
                    number_scalar(layout),
                    active,
                    index_sites,
                    cache,
                )?
            }
            _ => return None,
        },
        ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => (storage_state_width(design, *storage) == Some(width))
            .then(|| state_value(context, module, builder, &storage_old_name(*storage), width))??,
        ProcessValueKind::Local { process, local } => match local_width(design, *process, *local) {
            Some(local_width) if local_width == width => state_value(
                context,
                module,
                builder,
                &local_state_name(*process, *local),
                width,
            )?,
            Some(_)
                if matches!(
                    layout.kind,
                    LayoutKind::Scalar { .. } | LayoutKind::Packed { .. }
                ) =>
            {
                // A narrow constrained integer widens by its own range: as
                // zero-extended, `integer<-8..7>` holding -5 copied as 11.
                plane_at(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    (layout, width),
                    number_scalar(layout),
                    active,
                    index_sites,
                    cache,
                )?
            }
            _ => return None,
        },
        ProcessValueKind::Signal { signals, state } => {
            let stored_width = if matches!(state, ProcessSignalState::Event) {
                1
            } else {
                signal_group_width(design, signals, Some(layout))?
            };
            if stored_width == width {
                aggregate_signal_value(
                    context,
                    module,
                    builder,
                    design,
                    signals,
                    Some(layout),
                    *state,
                    width,
                    cache,
                )?
            } else if signals.len() == 1
                && matches!(
                    layout.kind,
                    LayoutKind::Scalar { .. } | LayoutKind::Packed { .. }
                )
            {
                // Constrained integers use the leaf signal's physical width,
                // while their containing scalar layout uses the consumer's
                // mathematical width. Re-emit the scalar at that width so a
                // negative range sign-extends and a non-negative range
                // zero-extends. Packed resize remains raw bit-pattern logic,
                // and a scalar of codes (a `Logic`) is a plane's element, as
                // a variable of it is.
                plane_at(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    (layout, width),
                    number_scalar(layout),
                    active,
                    index_sites,
                    cache,
                )?
            } else {
                return None;
            }
        }
        ProcessValueKind::Default => layout_default_value(context, builder, design, layout)?,
        ProcessValueKind::Concat(parts) | ProcessValueKind::Array(parts)
            if layout.composite_element().is_some() =>
        {
            composite_concat(
                context,
                module,
                builder,
                design,
                parts,
                layout,
                active,
                index_sites,
                cache,
            )?
        }
        ProcessValueKind::Field { base, field } => {
            let base_layout = process_value_layout(design, *base)?;
            let selected = field_slice(base_layout, field)?;
            if selected.width != width {
                if !(number_scalar(layout) && number_scalar(selected.layout)) {
                    return None;
                }
                // A narrow constrained integer field widens by its own
                // range, as a variable of it does.
                plane_at(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    (layout, width),
                    true,
                    active,
                    index_sites,
                    cache,
                )?
            } else {
                let base = process_value_in_layout(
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
                extract_region(builder, base, selected.offset, selected.width)?
            }
        }
        ProcessValueKind::Index { base, index } => {
            let base_layout = process_value_layout(design, *base)?;
            if base_layout.composite_element().is_some() {
                // An array's vector or struct, as its value planes.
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
                fit(builder, read?.0, width)?
            } else if matches!(base_layout.kind, LayoutKind::Packed { .. }) {
                // Packed elements may be enum discriminants, not physical
                // one-bit array slices. Use the same source-owned decoding
                // as scalar expression consumers, including debug arguments.
                process_value_at(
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
                )?
            } else if matches!(layout.kind, LayoutKind::Scalar { .. })
                && match process_constant_i64(design, *index) {
                    Some(index) => array_slice(base_layout, index)
                        .map(|selected| (selected.layout, selected.width)),
                    None => match &base_layout.kind {
                        LayoutKind::Array { element, .. } => {
                            Some((&**element, layout_width(element).unwrap_or(0)))
                        }
                        _ => None,
                    },
                }
                .is_some_and(|(element, element_width)| {
                    element_width != width && matches!(element.kind, LayoutKind::Scalar { .. })
                })
            {
                // A narrow constrained integer element widens by its own
                // range, as a variable of it does.
                plane_at(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    (layout, width),
                    number_scalar(layout),
                    active,
                    index_sites,
                    cache,
                )?
            } else if let Some(index) = process_constant_i64(design, *index) {
                let selected = array_slice(base_layout, index)?;
                if selected.width != width {
                    return None;
                }
                let base = process_value_in_layout(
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
                extract_region(builder, base, selected.offset, selected.width)?
            } else {
                dynamic_index_region(
                    context,
                    module,
                    builder,
                    design,
                    *base,
                    *index,
                    base_layout,
                    width,
                    active,
                    index_sites,
                    cache,
                )?
            }
        }
        ProcessValueKind::String(text) => {
            if let LayoutKind::Packed {
                width: packed_width,
                field,
                element_enum: Some(element),
                ..
            } = &layout.kind
            {
                let characters = text.chars().collect::<Vec<_>>();
                if u32::try_from(characters.len()).ok()?.checked_mul(*field)? != *packed_width {
                    return None;
                }
                let ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(width)?)
                    .ok()?;
                let field_ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(*field)?)
                    .ok()?;
                let mut packed = ty.const_zero();
                let mut destination = *packed_width;
                for character in characters {
                    destination = destination.checked_sub(*field)?;
                    let code = character_code(design, element, character)?;
                    // A vector keeps the plane's bit; the rest is in its companion.
                    let stored = match field {
                        1 => plane_bit(design.logic_encodings.get(element)?, code)?,
                        _ => code,
                    };
                    if stored != 0 {
                        let stored = field_ty.const_int(stored, false);
                        packed = insert_region(builder, packed, stored, destination, *field)?;
                    }
                }
                packed
            } else {
                let LayoutKind::Array {
                    range: Some(range),
                    element,
                } = &layout.kind
                else {
                    return None;
                };
                let characters = text.chars().collect::<Vec<_>>();
                if usize::try_from(range.len()?).ok()? != characters.len()
                    || !matches!(
                        element.kind,
                        LayoutKind::Scalar {
                            domain: siox::ir::ScalarDomain::Character,
                            ..
                        }
                    )
                {
                    return None;
                }
                let element_width = layout_width(element)?;
                let ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(width)?)
                    .ok()?;
                let element_ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(element_width)?)
                    .ok()?;
                let mut aggregate = ty.const_zero();
                for (position, character) in characters.into_iter().enumerate() {
                    aggregate = insert_region(
                        builder,
                        aggregate,
                        element_ty.const_int(u64::from(u32::from(character)), false),
                        u32::try_from(position).ok()?.checked_mul(element_width)?,
                        element_width,
                    )?;
                }
                aggregate
            }
        }
        ProcessValueKind::Construct { fields, spread, .. } => {
            let LayoutKind::Struct {
                fields: layout_fields,
                ..
            } = &layout.kind
            else {
                return None;
            };
            let mut aggregate = match spread {
                Some(spread) => process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *spread,
                    layout,
                    active,
                    index_sites,
                    cache,
                )?,
                None => layout_default_value(context, builder, design, layout)?,
            };
            let mut positional = 0usize;
            for field in fields {
                let field_index = match &field.name {
                    Some(name) => layout_fields
                        .iter()
                        .position(|candidate| candidate.name == *name)?,
                    None => {
                        let index = positional;
                        positional = positional.checked_add(1)?;
                        index
                    }
                };
                let field_layout = layout_fields.get(field_index)?;
                let field_value = process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    field.value?,
                    &field_layout.layout,
                    active,
                    index_sites,
                    cache,
                )?;
                let selected = field_slice(layout, &field_layout.name)?;
                aggregate = insert_region(
                    builder,
                    aggregate,
                    field_value,
                    selected.offset,
                    selected.width,
                )?;
            }
            aggregate
        }
        ProcessValueKind::Array(elements) => {
            let LayoutKind::Array {
                range: Some(range),
                element,
            } = &layout.kind
            else {
                return None;
            };
            if usize::try_from(range.len()?).ok()? != elements.len() {
                return None;
            }
            let ty = context
                .custom_width_int_type(std::num::NonZeroU32::new(width)?)
                .ok()?;
            let mut aggregate = ty.const_zero();
            let element_width = layout_width(element)?;
            if let Some(one) = repeated(elements) {
                let one = process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    one,
                    element,
                    active,
                    index_sites,
                    cache,
                )?;
                let one = fit(builder, one, element_width)?;
                return repeat_region(builder, one, elements.len() as u32);
            }
            for (position, element_value) in elements.iter().enumerate() {
                let value = process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *element_value,
                    element,
                    active,
                    index_sites,
                    cache,
                )?;
                aggregate = insert_region(
                    builder,
                    aggregate,
                    value,
                    u32::try_from(position).ok()?.checked_mul(element_width)?,
                    element_width,
                )?;
            }
            aggregate
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            let condition = process_value(
                context,
                module,
                builder,
                design,
                *condition,
                active,
                index_sites,
                cache,
            )?;
            let condition = as_condition(builder, condition)?;
            let source_frame = cache.debug.is_some() && !cache.value_frames.is_empty();
            if debug::requires_source_selection(design, cache, id, [*then_value, *else_value]) {
                debug::selected_value(
                    module,
                    builder,
                    design,
                    id,
                    condition,
                    None,
                    cache,
                    |builder, _, id, cache| {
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
                    },
                )?
            } else {
                let checked_arms = !source_frame
                    && (cache.requires_activity(*then_value)
                        || cache.requires_activity(*else_value));
                let (then_active, else_active) = if checked_arms {
                    let then_active =
                        cache.narrow(builder, active, condition, "pv.aggregate.then.active")?;
                    let not_condition = builder
                        .build_not(condition, "pv.aggregate.else.condition")
                        .ok()?;
                    let else_active =
                        cache.narrow(builder, active, not_condition, "pv.aggregate.else.active")?;
                    (Some(then_active), Some(else_active))
                } else {
                    (None, None)
                };
                let then_value = process_value_in_layout(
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
                let else_value = process_value_in_layout(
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
                    .build_select(condition, then_value, else_value, "pv.aggregate.select")
                    .ok()?
                    .into_int_value()
            }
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
                let arm_active = if cache.requires_activity(arm.value) {
                    Some(cache.narrow(
                        builder,
                        active,
                        eligible,
                        "pv.aggregate.match.arm.active",
                    )?)
                } else {
                    None
                };
                let value = process_value_in_layout(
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
                        .build_select(eligible, value, other, "pv.aggregate.match.select")
                        .ok()?
                        .into_int_value(),
                    None => value,
                });
            }
            result?
        }
        _ => match process_packed_plane(
            context,
            module,
            builder,
            design,
            id,
            layout,
            active,
            index_sites,
            cache,
        )? {
            Some(plane) => plane,
            None => plane_at(
                context,
                module,
                builder,
                design,
                id,
                (layout, width),
                false,
                active,
                index_sites,
                cache,
            )?,
        },
    };
    cache.insert_emitted(cache_key, emitted);
    debug::capture_plane(builder, design, cache, id, emitted);
    Some(emitted)
}

/// A call's operand at the call's width in `layout`. A packed operand is read
/// in its own layout, as its companion is, so the two are built once.
#[allow(clippy::too_many_arguments)]
fn inline_operand_in_layout<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    operand: ProcessValueId,
    (layout, width): (&SourceLayout, u32),
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let own = packed_logic_layout(design, layout)
        .and_then(|_| packed_operand_layout(design, layout, operand))
        .filter(|own| own != layout);
    let Some(own) = own else {
        let value = process_value_in_layout(
            context,
            module,
            builder,
            design,
            operand,
            layout,
            active,
            index_sites,
            cache,
        )?;
        return fit(builder, value, width);
    };
    let plane = process_value_in_layout(
        context,
        module,
        builder,
        design,
        operand,
        &own,
        active,
        index_sites,
        cache,
    )?;
    fit(builder, plane, width)
}

/// Evaluate what the call `id` does beside its result, before that: the
/// arguments that may fail and its body need not read, and the `let`s of the
/// body, each failing where the call is reached. A debugger is shown those
/// within the call ([`evaluate_written`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_given<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let Some(ProcessValueKind::InlineCall { given, .. }) =
        (design.process_ir.values.get(id.0 as usize)).map(|value| &value.kind)
    else {
        return Some(());
    };
    evaluate_first(
        context,
        module,
        builder,
        design,
        given,
        active,
        index_sites,
        cache,
    )?;
    if cache.debug.is_none() {
        evaluate_written(
            context,
            module,
            builder,
            design,
            id,
            active,
            index_sites,
            cache,
        )?;
    }
    Some(())
}

/// Evaluate the `let`s of the body of `id` that may fail and that its result
/// need not read.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_written<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let Some(ProcessValueKind::InlineCall { written, .. }) =
        (design.process_ir.values.get(id.0 as usize)).map(|value| &value.kind)
    else {
        return Some(());
    };
    evaluate_first(
        context,
        module,
        builder,
        design,
        written,
        active,
        index_sites,
        cache,
    )
}

/// Evaluate `values` in order, for what may fail in them.
#[allow(clippy::too_many_arguments)]
fn evaluate_first<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    values: &[ProcessValueId],
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let mut pending: Vec<_> = values.iter().rev().copied().collect();
    while let Some(argument) = pending.pop() {
        if !cache.activity_sensitive.get(argument.0 as usize).copied()? {
            continue;
        }
        let kind = &design.process_ir.values.get(argument.0 as usize)?.kind;
        // A literal's parts, not the literal: nothing reads it whole.
        if matches!(
            kind,
            ProcessValueKind::Construct { .. }
                | ProcessValueKind::Array(_)
                | ProcessValueKind::Concat(_)
        ) {
            let mut parts = crate::ir::process_value_dependencies(kind);
            parts.reverse();
            pending.extend(parts);
            continue;
        }
        let layout = process_value_layout(design, argument).filter(|layout| {
            matches!(
                layout.kind,
                LayoutKind::Struct { .. } | LayoutKind::Array { range: Some(_), .. }
            )
        });
        match layout {
            Some(layout) => process_value_in_layout(
                context,
                module,
                builder,
                design,
                argument,
                layout,
                active,
                index_sites,
                cache,
            )?,
            // As a number is read: a debugger's call is made once for both.
            None if cache.debug.is_some() => process_value_at(
                context,
                module,
                builder,
                design,
                argument,
                design
                    .process_ir
                    .values
                    .get(argument.0 as usize)?
                    .bit_width?,
                process_value_is_signed(design, argument),
                active,
                index_sites,
                cache,
            )?,
            None => process_value(
                context,
                module,
                builder,
                design,
                argument,
                active,
                index_sites,
                cache,
            )?,
        };
        if !cache.deferring(argument) {
            cache.given.push((argument, active));
        }
    }
    Some(())
}

/// Emit the scalar subset needed by direct CFG control. Values are dependency
/// ordered, but the per-block cache also prevents a shared arena node from
/// being emitted more than once in one LLVM block. Foreign calls invalidate
/// cached signal reads because they may mutate state through the public ABI.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let request = cache.request(id, active);
    let value = process_value_built(
        context,
        module,
        builder,
        design,
        id,
        active,
        index_sites,
        cache,
    );
    cache.finish(request, id, value);
    value
}

/// Whether `kind` formats values, which it can read only where it is
/// selected: the fields of a sum type's other variants share their bits, and
/// `Err(3)` has no string that `Ok(text)` could print.
fn formats_values(kind: &ProcessValueKind) -> bool {
    matches!(kind, ProcessValueKind::Format { parts }
        if parts.iter().any(|part| matches!(part, ProcessFormatPart::Value { .. })))
}

/// The packed vector layout a text literal of `width` bits fills: the
/// characters are its elements' codes, metavalues included.
pub(super) fn text_vector_layout(
    design: &Design,
    id: ProcessValueId,
    width: u32,
) -> Option<&SourceLayout> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    process_value_layout(design, id)
        .or_else(|| value.ty.as_ref().and_then(|ty| layout_for_type(design, ty)))
        .filter(|layout| {
            matches!(
                layout.kind,
                LayoutKind::Packed {
                    element_enum: Some(_),
                    ..
                }
            ) && layout_width(layout) == Some(width)
        })
}

/// [`process_value`] once its request is recorded.
#[allow(clippy::too_many_arguments)]
fn process_value_built<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    if let Some(parameter) = debug::argument_value(
        module,
        builder,
        design,
        cache,
        (
            id,
            design.process_ir.values.get(id.0 as usize)?.bit_width?,
            false,
            None,
        ),
        active,
    ) {
        debug::capture_value(builder, design, cache, id, parameter);
        return Some(parameter);
    }
    let cache_key = cache.key(id, active, None);
    if let Some(value) = cache.emitted_value(cache_key) {
        debug::capture_value(builder, design, cache, id, value);
        return Some(value);
    }
    let value = design.process_ir.values.get(id.0 as usize)?;
    let _location = debug::ValueLocationGuard::new(builder, cache, value.span);
    let width = value.bit_width?;
    if width > super::super::emit::LLVM_MAX_INT_BITS {
        return None;
    }
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    if let Some(active) = active.filter(|_| {
        matches!(
            value.kind,
            ProcessValueKind::ForeignCall { .. } | ProcessValueKind::HostCall { .. }
        ) || formats_values(&value.kind)
            || selected_call(design, &value.kind)
    }) {
        if let Some(value) = cache.evaluated_calls.get(&(id, Some(active))).copied() {
            return Some(value);
        }
        let previous = builder.get_insert_block()?;
        let function = previous.get_parent()?;
        let execute = context.append_basic_block(function, "pv.effect.execute");
        let join = context.append_basic_block(function, "pv.effect.join");
        // The checks built so far latch before the branch they dominate.
        flush_checks(context, module, builder, design, cache)?;
        let (tested, latched) = (cache.tested, latches_emitted());
        builder
            .build_conditional_branch(active, execute, join)
            .ok()?;
        // Keep only call values that dominated the branch. All other caches
        // are state-dependent, and values built in the taken arm cannot be
        // reused after the join unless they are represented by a phi.
        let dominating_calls = cache
            .evaluated_calls
            .keys()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        cache.clear();
        builder.position_at_end(execute);
        let Some(returned) = process_value(
            context,
            module,
            builder,
            design,
            id,
            None,
            index_sites,
            cache,
        ) else {
            // An effect that cannot be emitted leaves the value unsupported
            // for the caller to report; the guard it was given must go too,
            // or its blocks stay without terminators and the module fails
            // verification (#416).
            if let Some(branch) = previous.get_terminator() {
                branch.erase_from_basic_block();
            }
            // SAFETY: both blocks were appended above, nothing outside this
            // function refers to them, and the only branch to them is gone.
            unsafe {
                let _ = join.delete();
                let _ = execute.delete();
            }
            builder.position_at_end(previous);
            cache.discard_checks();
            return None;
        };
        flush_checks(context, module, builder, design, cache)?;
        // The arm tested only for itself what latched before the branch.
        if tested != latched {
            cache.tested = tested;
        }
        let exit = builder.get_insert_block()?;
        builder.build_unconditional_branch(join).ok()?;
        builder.position_at_end(join);
        cache.clear();
        cache
            .evaluated_calls
            .retain(|key, _| dominating_calls.contains(key));
        let result = builder.build_phi(ty, "pv.effect.result").ok()?;
        result.add_incoming(&[(&ty.const_zero(), previous), (&returned, exit)]);
        let result = result.as_basic_value().into_int_value();
        cache.evaluated_calls.insert((id, Some(active)), result);
        cache.insert_emitted(cache_key, result);
        return Some(result);
    }
    let emitted = match &value.kind {
        ProcessValueKind::Parameter { .. } => cache.parameters.get(&id).copied()?,
        // One to make only where it is selected ran inside the guarded
        // branch above.
        ProcessValueKind::SharedCall { .. } => shared_call(
            context,
            module,
            builder,
            design,
            id,
            active,
            index_sites,
            cache,
        )?,
        ProcessValueKind::Given(index) => index_operand(builder, id, *index, ty)?,
        ProcessValueKind::Number(ProcessNumber::Integer(words))
        | ProcessValueKind::BitString { words, .. } => ty.const_int_arbitrary_precision(words),
        ProcessValueKind::Number(ProcessNumber::Real(bits)) => ty.const_int(*bits, false),
        ProcessValueKind::Char(character) => ty.const_int(u64::from(u32::from(*character)), false),
        // A packed logic string (a constant's bit pattern) is its vector.
        ProcessValueKind::String(_)
            if process_value_layout(design, id)
                .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. })) =>
        {
            let layout = process_value_layout(design, id)?;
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
            )?
        }
        ProcessValueKind::String(text) => {
            let characters = text.chars().collect::<Vec<_>>();
            let expected = u32::try_from(characters.len()).ok()?.checked_mul(32)?;
            if expected != width || width == 0 {
                // A vector's literal with metavalues (`"10X0"`) as an operand:
                // its codes, as a place of that vector holds them.
                let layout = text_vector_layout(design, id, width)?;
                return process_value_in_layout(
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
            let character_ty = context.i32_type();
            let mut aggregate = ty.const_zero();
            for (position, character) in characters.into_iter().enumerate() {
                aggregate = insert_region(
                    builder,
                    aggregate,
                    character_ty.const_int(u64::from(u32::from(character)), false),
                    u32::try_from(position).ok()?.checked_mul(32)?,
                    32,
                )?;
            }
            aggregate
        }
        ProcessValueKind::Signal { signals, state } => {
            let stored_width = if matches!(state, ProcessSignalState::Event) {
                1
            } else {
                signal_group_width(design, signals, process_value_layout(design, id))?
            };
            let stored = if signals.len() == 1 {
                cached_signal_value(
                    context,
                    module,
                    builder,
                    design,
                    signals,
                    *state,
                    stored_width,
                    cache,
                )?
            } else {
                aggregate_signal_value(
                    context,
                    module,
                    builder,
                    design,
                    signals,
                    process_value_layout(design, id),
                    *state,
                    stored_width,
                    cache,
                )?
            };
            if process_value_is_signed(design, id) {
                fit_signed(builder, stored, width)?
            } else {
                fit(builder, stored, width)?
            }
        }
        ProcessValueKind::Local { process, local } => {
            let stored_width = local_width(design, *process, *local)?;
            let stored = state_value(
                context,
                module,
                builder,
                &local_state_name(*process, *local),
                stored_width,
            )?;
            if process_value_is_signed(design, id) {
                fit_signed(builder, stored, width)?
            } else {
                fit(builder, stored, width)?
            }
        }
        ProcessValueKind::Storage(storage) => {
            let stored_width = storage_state_width(design, *storage)?;
            let stored = state_value(
                context,
                module,
                builder,
                &storage_read_name(module, *storage),
                stored_width,
            )?;
            if process_value_is_signed(design, id) {
                fit_signed(builder, stored, width)?
            } else {
                fit(builder, stored, width)?
            }
        }
        ProcessValueKind::StorageState { storage, state } => {
            process_storage_state_value(context, module, builder, design, *storage, *state, width)?
        }
        ProcessValueKind::Default => match process_value_layout(design, id) {
            Some(layout) if layout_width(layout) == Some(width) => {
                layout_default_value(context, builder, design, layout)?
            }
            _ => ty.const_zero(),
        },
        ProcessValueKind::Attribute { base, attribute } => {
            let value = ty.const_int(process_layout_attribute(design, *base, attribute)?, false);
            if cache.debug.is_some() && process_string(design, *base).is_some() {
                let emit = |builder: &Builder<'ctx>, cache: &mut ProcessValueCache<'ctx, '_>| {
                    debug::literal_value(
                        context,
                        module,
                        builder,
                        design,
                        *base,
                        None,
                        index_sites,
                        cache,
                    )?;
                    Some(value)
                };
                if let Some(active) = active {
                    // The attribute stays a constant; only its consumed source
                    // boundary is selected. Never execute an untaken empty call.
                    debug::active_value(context, builder, width, active, cache, emit)?;
                } else {
                    emit(builder, cache)?;
                }
            }
            value
        }
        // A word or less of a wide value reads only the words that hold it,
        // as an element at a run-time position does.
        ProcessValueKind::BitSlice { base, high, low }
            if cache.debug.is_none()
                && high
                    .checked_sub(*low)
                    .is_some_and(|span| span < super::super::ABI_WORD_BITS)
                && design
                    .process_ir
                    .values
                    .get(base.0 as usize)
                    .and_then(|base| base.bit_width)
                    .is_some_and(|whole| whole > NARROW_BITS && *high < whole) =>
        {
            let whole = design.process_ir.values.get(base.0 as usize)?.bit_width?;
            let signed = !process_value_layout(design, *base)
                .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. }))
                && process_value_is_signed(design, *base);
            let bits = process_bits(
                context,
                module,
                builder,
                design,
                (*base, whole),
                (*low, high - low + 1),
                active,
                index_sites,
                cache,
            )?;
            if signed {
                fit_signed(builder, bits, width)?
            } else {
                fit(builder, bits, width)?
            }
        }
        ProcessValueKind::BitSlice { base, high, low } => {
            // A slice introduced for a packed conversion is a raw resize even
            // when its family is `signed`; its high bit is data. A
            // kernel-integer expression, including the select synthesized by
            // `sext`, is mathematical and must instead keep its sign while it
            // is evaluated at the selected width.
            let signed = !process_value_layout(design, *base)
                .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. }))
                && process_value_is_signed(design, *base);
            if high < low {
                return None;
            }
            // A normalized kernel conversion is represented as a slice of
            // its mathematical operand. Evaluate that operand in at least
            // the selected width before slicing: computing `-5` in its
            // positive literal's natural i3 first produces `3`, which no
            // later extension can recover. `process_value_at` preserves an
            // already-wide packed operand and only re-evaluates arithmetic
            // when the slice genuinely asks for more bits.
            let required = high.checked_add(1)?;
            let base = process_value_at(
                context,
                module,
                builder,
                design,
                *base,
                required,
                signed,
                active,
                index_sites,
                cache,
            )?;
            let base_width = base.get_type().get_bit_width();
            if *low >= base_width {
                if !signed {
                    return Some(ty.const_zero());
                }
                let sign = builder
                    .build_right_shift(
                        base,
                        base.get_type().const_int(u64::from(base_width - 1), false),
                        true,
                        "pv.slice.sign",
                    )
                    .ok()?;
                return fit_signed(builder, sign, width);
            }
            let shifted = if *low == 0 {
                base
            } else {
                builder
                    .build_right_shift(
                        base,
                        base.get_type().const_int(u64::from(*low), false),
                        signed,
                        "pv.slice",
                    )
                    .ok()?
            };
            if signed {
                fit_signed(builder, shifted, width)?
            } else {
                fit(builder, shifted, width)?
            }
        }
        ProcessValueKind::PackedSlice { base, left, right } => packed_slice_value(
            context,
            module,
            builder,
            design,
            *base,
            *left,
            *right,
            active,
            index_sites,
            cache,
        )?,
        ProcessValueKind::CheckedIndex {
            index,
            valid,
            left,
            right,
            span,
            value: of_value,
        } => {
            let index_value = process_value(
                context,
                module,
                builder,
                design,
                *index,
                active,
                index_sites,
                cache,
            )?;
            let valid = process_value(
                context,
                module,
                builder,
                design,
                *valid,
                active,
                index_sites,
                cache,
            )?;
            let valid = as_condition(builder, valid)?;
            let checked = IndexSite {
                span: *span,
                left: *left,
                right: *right,
                value: *of_value,
                natural: design.is_natural(*index),
            };
            let site = index_site(context, builder, design, checked, index_sites)?;
            let offending = if process_value_is_signed(design, *index) {
                fit_signed(builder, index_value, 64)?
            } else {
                fit(builder, index_value, 64)?
            };
            cache.check(
                context,
                module,
                builder,
                design,
                id,
                Check::Index {
                    valid,
                    offending,
                    site,
                },
                active,
            )?;
            fit(builder, index_value, width)?
        }
        ProcessValueKind::TableLookup { table, index } => {
            let metadata = design.lookup_tables.get(table.0)?;
            let count = u64::try_from(metadata.values.len()).ok()?;
            let count_width = (64 - count.leading_zeros()).max(1);
            let index_width = design
                .process_ir
                .values
                .get(index.0 as usize)?
                .bit_width?
                .max(count_width);
            let index = process_value_at(
                context,
                module,
                builder,
                design,
                *index,
                index_width,
                false,
                active,
                index_sites,
                cache,
            )?;
            let in_range = builder
                .build_int_compare(
                    IntPredicate::ULT,
                    index,
                    index.get_type().const_int(count, false),
                    "pv.table.in_range",
                )
                .ok()?;
            let safe_index = builder
                .build_select(
                    in_range,
                    index,
                    index.get_type().const_zero(),
                    "pv.table.safe_index",
                )
                .ok()?
                .into_int_value();
            let safe_index = fit(builder, safe_index, 64)?;
            let storage_width = metadata.element_width.next_power_of_two().max(8);
            let storage = context
                .custom_width_int_type(std::num::NonZeroU32::new(storage_width)?)
                .ok()?;
            let array = storage.array_type(u32::try_from(metadata.values.len()).ok()?);
            let global = module.get_global(&format!("sx.lookup.{}", table.0))?;
            let pointer = unsafe {
                builder
                    .build_in_bounds_gep(
                        array,
                        global.as_pointer_value(),
                        &[context.i64_type().const_zero(), safe_index],
                        "pv.table.pointer",
                    )
                    .ok()?
            };
            let loaded = builder
                .build_load(storage, pointer, "pv.table.value")
                .ok()?
                .into_int_value();
            let selected = builder
                .build_select(in_range, loaded, storage.const_zero(), "pv.table.result")
                .ok()?
                .into_int_value();
            fit(builder, selected, width)?
        }
        ProcessValueKind::ForeignCall { .. } => foreign_call_value(
            context,
            module,
            builder,
            design,
            id,
            width,
            active,
            index_sites,
            cache,
        )?,
        // `format!`: the message as a print renders it, registered as a new
        // runtime string.
        ProcessValueKind::Format { parts } => {
            let text = emit_process_format(
                context,
                module,
                builder,
                design,
                ProcessId(u32::MAX),
                siox::ir::ProcessBlockId(id.0),
                0,
                parts,
                index_sites,
                cache,
            )?;
            let (from, arguments) = string_from_format(context, module, builder, text)?;
            let handle = match builder
                .build_call(from, &arguments, "process.format.string")
                .ok()?
                .try_as_basic_value()
            {
                inkwell::values::ValueKind::Basic(handle) => handle.into_int_value(),
                _ => return None,
            };
            fit(builder, handle, width)?
        }
        ProcessValueKind::HostCall {
            operation,
            arguments,
        } => {
            let (emitted, done) = host_call_value(
                context,
                module,
                builder,
                design,
                id,
                value,
                (operation, arguments),
                width,
                active,
                index_sites,
                cache,
            )?;
            if done {
                return Some(emitted);
            }
            emitted
        }
        ProcessValueKind::Unary { operation, operand } => match operation {
            ProcessUnaryOp::Neg => {
                let operand_id = *operand;
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    width,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                if process_value_is_real(design, operand_id) {
                    let real = builder
                        .build_bit_cast(operand, context.f64_type(), "pv.neg.real.bits")
                        .ok()?
                        .into_float_value();
                    let negated = builder.build_float_neg(real, "pv.neg.real").ok()?;
                    let bits = builder
                        .build_bit_cast(negated, context.i64_type(), "pv.neg.real.result")
                        .ok()?
                        .into_int_value();
                    fit(builder, bits, width)?
                } else {
                    let node = design.process_ir.values.get(id.0 as usize)?;
                    if crate::ir::overflow::integer_can_overflow(&design.process_ir, node) {
                        let ty = operand.get_type();
                        let sign = ty.const_int(u64::from(ty.get_bit_width() - 1), false);
                        let least = builder
                            .build_left_shift(ty.const_int(1, false), sign, "pv.neg.least")
                            .ok()?;
                        let failed = builder
                            .build_int_compare(IntPredicate::EQ, operand, least, "pv.neg.outside")
                            .ok()?;
                        cache.check(
                            context,
                            module,
                            builder,
                            design,
                            id,
                            Check::Arithmetic {
                                failed,
                                kind: ArithmeticFailure::Overflow,
                                span: node.span,
                            },
                            active,
                        )?;
                    }
                    builder.build_int_neg(operand, "pv.neg").ok()?
                }
            }
            ProcessUnaryOp::Not => {
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    width,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                // `not` is Boolean per bit: on a scalar Bool/Bit this is the
                // familiar truth complement, while a packed vector inverts
                // every element. Width-one values make both descriptions the
                // same operation. Comparing the whole operand with zero was a
                // scalar-only shortcut that turned `not 0b11001000` into 0.
                builder.build_not(operand, "pv.not").ok()?
            }
            ProcessUnaryOp::RealToInteger => {
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                let real = builder
                    .build_bit_cast(operand, context.f64_type(), "pv.real.bits")
                    .ok()?
                    .into_float_value();
                // The nearest integer, a half away from zero, as VHDL's
                // `integer(r)` in NVC and GHDL: 2.5 is 3 and -2.5 is -3.
                let real = real_intrinsic(context, module, builder, "llvm.round.f64", &[real])?;
                // Only a `real` in [-2^63, 2^63) has an `integer`; LLVM's
                // conversion of anything else (NaN included) is poison.
                let span = design.process_ir.values.get(id.0 as usize)?.span;
                let float = context.f64_type();
                let low = builder
                    .build_float_compare(
                        inkwell::FloatPredicate::OGE,
                        real,
                        float.const_float(-9_223_372_036_854_775_808.0),
                        "pv.real.integer.low",
                    )
                    .ok()?;
                let high = builder
                    .build_float_compare(
                        inkwell::FloatPredicate::OLT,
                        real,
                        float.const_float(9_223_372_036_854_775_808.0),
                        "pv.real.integer.high",
                    )
                    .ok()?;
                let fits = builder.build_and(low, high, "pv.real.integer.fits").ok()?;
                let failed = builder.build_not(fits, "pv.real.integer.failed").ok()?;
                cache.check(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    Check::Arithmetic {
                        failed,
                        kind: ArithmeticFailure::Overflow,
                        span,
                    },
                    active,
                )?;
                let real = builder
                    .build_select(fits, real, float.const_zero(), "pv.real.integer.safe")
                    .ok()?
                    .into_float_value();
                let integer = builder
                    .build_float_to_signed_int(real, context.i64_type(), "pv.real.integer")
                    .ok()?;
                fit_signed(builder, integer, width)?
            }
            // `natural(i)` and `integer(n)`: the same 64-bit word, whose
            // number must lie in the target. `-1` has no natural and 2^63 no
            // integer: both read as negative in the signed view.
            ProcessUnaryOp::IntegerToNatural | ProcessUnaryOp::NaturalToInteger => {
                let word = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    matches!(operation, ProcessUnaryOp::IntegerToNatural),
                    active,
                    index_sites,
                    cache,
                )?;
                let failed = builder
                    .build_int_compare(
                        IntPredicate::SLT,
                        word,
                        context.i64_type().const_zero(),
                        "pv.natural.outside",
                    )
                    .ok()?;
                let kind = if matches!(operation, ProcessUnaryOp::IntegerToNatural) {
                    ArithmeticFailure::NaturalRange
                } else {
                    ArithmeticFailure::Overflow
                };
                let span = design.process_ir.values.get(id.0 as usize)?.span;
                cache.check(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    Check::Arithmetic { failed, kind, span },
                    active,
                )?;
                fit(builder, word, width)?
            }
            ProcessUnaryOp::WordToNumber {
                width: bits,
                signed: sign,
            } => {
                let bits = *bits;
                let word = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    bits,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                let natural = matches!(
                    design.process_ir.values.get(id.0 as usize)?.ty,
                    Some(crate::types::Ty::Natural)
                );
                let ty = context.i64_type();
                let number = if bits <= 64 {
                    match sign {
                        true => fit_signed(builder, word, 64)?,
                        false => fit(builder, word, 64)?,
                    }
                } else {
                    builder.build_int_truncate(word, ty, "pv.number").ok()?
                };
                // With a metavalue in it the vector has no number: it reads
                // as 0, whatever its other elements are, and is in range.
                let unknown = meta_operand_unknown(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    active,
                    index_sites,
                    cache,
                );
                let number = match unknown {
                    Some(unknown) => builder
                        .build_select(unknown, ty.const_zero(), number, "pv.number.known")
                        .ok()?
                        .into_int_value(),
                    None => number,
                };
                let word = match unknown {
                    Some(unknown) => builder
                        .build_select(unknown, word.get_type().const_zero(), word, "pv.word.known")
                        .ok()?
                        .into_int_value(),
                    None => word,
                };
                let failed = if bits > 64 {
                    // Its 64 low bits, extended as the result is, are not it.
                    let same = match natural {
                        true => fit(builder, number, bits)?,
                        false => fit_signed(builder, number, bits)?,
                    };
                    let changed = builder
                        .build_int_compare(IntPredicate::NE, same, word, "pv.number.changed")
                        .ok()?;
                    // All ones above a negative low word is no such number of
                    // an `unsigned`.
                    Some(match natural || *sign {
                        true => changed,
                        false => {
                            let negative = builder
                                .build_int_compare(
                                    IntPredicate::SLT,
                                    number,
                                    ty.const_zero(),
                                    "pv.number.negative",
                                )
                                .ok()?;
                            builder
                                .build_or(changed, negative, "pv.number.outside")
                                .ok()?
                        }
                    })
                } else if (natural && *sign) || (!natural && !*sign && bits == 64) {
                    Some(
                        builder
                            .build_int_compare(
                                IntPredicate::SLT,
                                number,
                                ty.const_zero(),
                                "pv.number.outside",
                            )
                            .ok()?,
                    )
                } else {
                    None
                };
                if let Some(failed) = failed {
                    let kind = match natural {
                        true => ArithmeticFailure::NaturalRange,
                        false => ArithmeticFailure::Overflow,
                    };
                    let span = design.process_ir.values.get(id.0 as usize)?.span;
                    cache.check(
                        context,
                        module,
                        builder,
                        design,
                        id,
                        Check::Arithmetic { failed, kind, span },
                        active,
                    )?;
                }
                if natural {
                    fit(builder, number, width)?
                } else {
                    fit_signed(builder, number, width)?
                }
            }
            // A number stored in a vector: outside when dropping the bits past
            // the vector's changes it.
            ProcessUnaryOp::Fits {
                width: bits,
                signed: sign,
            } => {
                let word = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    true,
                    active,
                    index_sites,
                    cache,
                )?;
                let natural = matches!(
                    design.process_ir.values.get(operand.0 as usize)?.ty,
                    Some(crate::types::Ty::Natural)
                );
                let ty = context.i64_type();
                let failed = if *bits >= 64 {
                    // Only where one of the two reads the top bit as a sign.
                    let differs = match natural {
                        true => *sign && *bits == 64,
                        false => !*sign,
                    };
                    differs.then(|| {
                        builder.build_int_compare(
                            IntPredicate::SLT,
                            word,
                            ty.const_zero(),
                            "pv.fits.outside",
                        )
                    })
                } else {
                    let low = context
                        .custom_width_int_type(std::num::NonZeroU32::new(*bits)?)
                        .ok()?;
                    let low = builder.build_int_truncate(word, low, "pv.fits.low").ok()?;
                    let same = match sign {
                        true => builder.build_int_s_extend(low, ty, "pv.fits.same"),
                        false => builder.build_int_z_extend(low, ty, "pv.fits.same"),
                    }
                    .ok()?;
                    Some(builder.build_int_compare(IntPredicate::NE, same, word, "pv.fits.outside"))
                };
                if let Some(failed) = failed {
                    let failed = failed.ok()?;
                    let span = design.process_ir.values.get(id.0 as usize)?.span;
                    let kind = ArithmeticFailure::VectorRange;
                    cache.check(
                        context,
                        module,
                        builder,
                        design,
                        id,
                        Check::Arithmetic { failed, kind, span },
                        active,
                    )?;
                }
                fit_signed(builder, word, width)?
            }
            ProcessUnaryOp::RealToNatural => {
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                let float = context.f64_type();
                let real = builder
                    .build_bit_cast(operand, float, "pv.real.bits")
                    .ok()?
                    .into_float_value();
                // Rounded as `integer(r)` is, then in range: -0.4 is 0, a
                // natural, and -0.5 is -1, none.
                let real = real_intrinsic(context, module, builder, "llvm.round.f64", &[real])?;
                let low = builder
                    .build_float_compare(
                        inkwell::FloatPredicate::OGE,
                        real,
                        float.const_zero(),
                        "pv.real.natural.low",
                    )
                    .ok()?;
                let high = builder
                    .build_float_compare(
                        inkwell::FloatPredicate::OLT,
                        real,
                        float.const_float(18_446_744_073_709_551_616.0),
                        "pv.real.natural.high",
                    )
                    .ok()?;
                let fits = builder.build_and(low, high, "pv.real.natural.fits").ok()?;
                let failed = builder.build_not(fits, "pv.real.natural.failed").ok()?;
                let span = design.process_ir.values.get(id.0 as usize)?.span;
                cache.check(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    Check::Arithmetic {
                        failed,
                        kind: ArithmeticFailure::NaturalRange,
                        span,
                    },
                    active,
                )?;
                let real = builder
                    .build_select(fits, real, float.const_zero(), "pv.real.natural.safe")
                    .ok()?
                    .into_float_value();
                let natural = builder
                    .build_float_to_unsigned_int(real, context.i64_type(), "pv.real.natural")
                    .ok()?;
                fit(builder, natural, width)?
            }
            ProcessUnaryOp::NaturalToReal => {
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                let real = builder
                    .build_unsigned_int_to_float(operand, context.f64_type(), "pv.natural.real")
                    .ok()?;
                builder
                    .build_bit_cast(real, context.i64_type(), "pv.real.bits")
                    .ok()?
                    .into_int_value()
            }
            ProcessUnaryOp::IntegerToReal => {
                // Extended by the operand's own signedness: `1 << 4` held in
                // five bits is 16, not -16.
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    process_value_is_signed(design, *operand),
                    active,
                    index_sites,
                    cache,
                )?;
                let real = builder
                    .build_signed_int_to_float(operand, context.f64_type(), "pv.integer.real")
                    .ok()?;
                builder
                    .build_bit_cast(real, context.i64_type(), "pv.real.bits")
                    .ok()?
                    .into_int_value()
            }
            ProcessUnaryOp::Real(function) => {
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    64,
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                let real = builder
                    .build_bit_cast(operand, context.f64_type(), "pv.real.arg")
                    .ok()?
                    .into_float_value();
                let result =
                    real_intrinsic(context, module, builder, function.llvm_name(), &[real])?;
                builder
                    .build_bit_cast(result, context.i64_type(), "pv.real.bits")
                    .ok()?
                    .into_int_value()
            }
        },
        ProcessValueKind::InlineCall {
            operand, source, ..
        } => {
            if cache.debug.is_none() {
                evaluate_given(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    active,
                    index_sites,
                    cache,
                )?;
            }
            debug::inline_value(
                module,
                builder,
                design,
                id,
                *operand,
                source.as_deref(),
                width,
                false,
                None,
                active,
                index_sites,
                cache,
                |builder, cache, active, operand| {
                    process_value(
                        context,
                        module,
                        builder,
                        design,
                        operand,
                        active,
                        index_sites,
                        cache,
                    )
                },
            )?
        }
        ProcessValueKind::RawResize { operand } => {
            // `integer(u)`: the number of a vector, which has none with a
            // metavalue in it and reads as 0 then.
            let number_of = number_of_vector(design, value);
            // A ranged `integer` kept in fewer bits than the kernel word is
            // still its number: converted, `integer<-8..7>` -3 is what
            // `integer` -3 is. Its two's complement widens to the word first.
            // Its layout tells it, also of a read that has no type.
            let ranged_negative = declared_negative_integer(design, *operand);
            let integer = ranged_negative
                || matches!(
                    design
                        .process_ir
                        .values
                        .get(operand.0 as usize)
                        .and_then(|v| v.ty.as_ref()),
                    Some(siox::types::Ty::Integer)
                );
            // `integer<0..15>` 15 in four bits is no -1.
            let signed_integer_to_signed = integer
                && declared_integer_sign(design, *operand) != Some(false)
                && matches!(
                    value.ty.as_ref(),
                    Some(siox::types::Ty::Array {
                        family: Some(family),
                        ..
                    }) if design.signed_families.contains(family)
                );
            // A logic string literal (`Word<8>("10XZ")`) has its value bits
            // only in its packed layout; as a bare value it is text.
            let literal_layout = process_value_layout(design, *operand).filter(|_| {
                matches!(
                    design
                        .process_ir
                        .values
                        .get(operand.0 as usize)
                        .map(|v| &v.kind),
                    Some(ProcessValueKind::String(_))
                )
            });
            let operand = match literal_layout {
                Some(layout) => process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    layout,
                    active,
                    index_sites,
                    cache,
                )?,
                None => process_value(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    active,
                    index_sites,
                    cache,
                )?,
            };
            let operand = if ranged_negative && operand.get_type().get_bit_width() < 64 {
                fit_signed(builder, operand, 64)?
            } else {
                operand
            };
            let resized = if signed_integer_to_signed {
                fit_signed(builder, operand, width)?
            } else {
                fit(builder, operand, width)?
            };
            let unknown = number_of.and_then(|vector| {
                meta_operand_unknown(
                    context,
                    module,
                    builder,
                    design,
                    vector,
                    active,
                    index_sites,
                    cache,
                )
            });
            match unknown {
                Some(unknown) => builder
                    .build_select(unknown, ty.const_zero(), resized, "pv.number.known")
                    .ok()?
                    .into_int_value(),
                None => resized,
            }
        }
        ProcessValueKind::Binary {
            operation: ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor,
            ..
        } => process_bitwise_chain(
            context,
            module,
            builder,
            design,
            id,
            width,
            active,
            index_sites,
            cache,
        )?,
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match process_empty_string_comparison(design, operation, *left, *right) {
            Some(result) => ty.const_int(u64::from(result), false),
            None => process_binary(
                context,
                module,
                builder,
                design,
                id,
                operation,
                *left,
                *right,
                width,
                active,
                index_sites,
                cache,
            )?,
        },
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => process_select(
            context,
            module,
            builder,
            design,
            id,
            *condition,
            *then_value,
            *else_value,
            width,
            active,
            index_sites,
            cache,
        )?,
        ProcessValueKind::MetaCompare {
            not_equal,
            operands,
            inner,
        } => {
            let ordinary = process_value(
                context,
                module,
                builder,
                design,
                *inner,
                active,
                index_sites,
                cache,
            )?;
            let ordinary = as_condition(builder, ordinary)?;
            let mut unknown = context.bool_type().const_zero();
            for operand in operands {
                let Some(operand_unknown) = process_meta_operand_unknown(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    active,
                    index_sites,
                    cache,
                ) else {
                    continue;
                };
                unknown = builder
                    .build_or(unknown, operand_unknown, "pv.meta.operand")
                    .ok()?;
            }
            let result = if *not_equal {
                builder.build_or(ordinary, unknown, "pv.meta.ne").ok()?
            } else {
                let known = builder.build_not(unknown, "pv.meta.known").ok()?;
                builder.build_and(ordinary, known, "pv.meta.compare").ok()?
            };
            fit(builder, result, width)?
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
                let arm_active = if cache.requires_activity(arm.value) {
                    Some(cache.narrow(builder, active, eligible, "pv.match.arm.active")?)
                } else {
                    None
                };
                let value = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    arm.value,
                    width,
                    true,
                    arm_active,
                    index_sites,
                    cache,
                )?;
                result = Some(match result {
                    Some(other) => builder
                        .build_select(eligible, value, other, "pv.match.select")
                        .ok()?
                        .into_int_value(),
                    None => value,
                });
            }
            result?
        }
        ProcessValueKind::Field { .. } => {
            let layout = process_value_layout(design, id)?;
            scalar_in_layout(
                context,
                module,
                builder,
                design,
                id,
                layout,
                width,
                active,
                index_sites,
                cache,
            )?
        }
        ProcessValueKind::Index { base, index } => {
            let base_layout = process_value_layout(design, *base)?;
            match &base_layout.kind {
                LayoutKind::Array { .. } => {
                    let layout = process_value_layout(design, id)?;
                    scalar_in_layout(
                        context,
                        module,
                        builder,
                        design,
                        id,
                        layout,
                        width,
                        active,
                        index_sites,
                        cache,
                    )?
                }
                LayoutKind::Packed { .. } if base_layout.composite_element().is_some() => {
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
                    fit(builder, read?.0, width)?
                }
                LayoutKind::Packed { range: Some(_), .. }
                    if packed_logic_layout(design, base_layout).is_some() =>
                {
                    packed_index_discriminant(
                        context,
                        module,
                        builder,
                        design,
                        *base,
                        *index,
                        base_layout,
                        width,
                        active,
                        index_sites,
                        cache,
                    )?
                }
                LayoutKind::Packed {
                    range: Some(_),
                    field,
                    ..
                } => {
                    let element = dynamic_index_region(
                        context,
                        module,
                        builder,
                        design,
                        *base,
                        *index,
                        base_layout,
                        *field,
                        active,
                        index_sites,
                        cache,
                    )?;
                    fit(builder, element, width)?
                }
                _ => return None,
            }
        }
        ProcessValueKind::Concat(parts)
            if process_value_layout(design, id)
                .is_some_and(|layout| layout.composite_element().is_some()) =>
        {
            let layout = process_value_layout(design, id)?;
            composite_concat(
                context,
                module,
                builder,
                design,
                parts,
                layout,
                active,
                index_sites,
                cache,
            )?
        }
        ProcessValueKind::Concat(parts) => {
            let codes = concat_joins_codes(design, id);
            let mut joined = ty.const_zero();
            let mut offset = width;
            // One of `[v; N]` is joined once, and the rest filled from it.
            let one = repeated(parts);
            for part in one.as_ref().map_or(parts.as_slice(), std::slice::from_ref) {
                let part_width = concat_part_width(design, *part, codes)?;
                offset = offset.checked_sub(part_width)?;
                let logic = process_scalar_logic_encoding(design, *part).filter(|_| !codes);
                let part = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *part,
                    match logic {
                        Some(_) => design.process_ir.values.get(part.0 as usize)?.bit_width?,
                        None => width,
                    },
                    false,
                    active,
                    index_sites,
                    cache,
                )?;
                // A logic scalar joins as its value bit; the bits of its
                // code above it are the element's in the companion.
                let part = match logic {
                    Some(encoding) => builder
                        .build_int_z_extend(
                            logic_value_bit(context, builder, encoding, part)?,
                            ty,
                            "pv.concat.logic",
                        )
                        .ok()?,
                    None => part,
                };
                let part = if offset == 0 {
                    part
                } else {
                    builder
                        .build_left_shift(
                            part,
                            ty.const_int(u64::from(offset), false),
                            "pv.concat.place",
                        )
                        .ok()?
                };
                joined = builder.build_or(joined, part, "pv.concat").ok()?;
            }
            if one.is_some() {
                let part = width - offset;
                if u64::from(part) * parts.len() as u64 != u64::from(width) {
                    return None;
                }
                let top = extract_region(builder, joined, offset, part)?;
                joined = repeat_region(builder, top, parts.len() as u32)?;
                offset = 0;
            }
            if offset != 0 {
                return None;
            }
            joined
        }
        _ => return None,
    };
    let stored = match &value.kind {
        ProcessValueKind::Signal { state, .. } | ProcessValueKind::StorageState { state, .. } => {
            !matches!(state, ProcessSignalState::Event)
        }
        ProcessValueKind::Local { .. }
        | ProcessValueKind::Storage(_)
        | ProcessValueKind::Field { .. }
        | ProcessValueKind::Index { .. } => true,
        _ => false,
    };
    let emitted = match stored {
        true => counted_bits(
            context,
            module,
            builder,
            design,
            id,
            emitted,
            active,
            index_sites,
            cache,
        )?,
        false => emitted,
    };
    cache.insert_emitted(cache_key, emitted);
    debug::capture_value(builder, design, cache, id, emitted);
    Some(emitted)
}

/// A host service's value: a runtime call, out of line like
/// [`foreign_call_value`], so its locals do not widen every frame of the
/// recursive [`process_value`]. `true` beside the value when it is final, as
/// a `return` from [`process_value`] was: not cached nor captured again.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn host_call_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    value: &siox::ir::ProcessValue,
    (operation, arguments): (&ProcessHostValueOp, &[ProcessValueId]),
    width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<(IntValue<'ctx>, bool)> {
    use inkwell::values::BasicMetadataValueEnum as MetadataValue;

    let i64 = context.i64_type();
    let pointer = context.ptr_type(AddressSpace::default());
    let scalar_argument = |argument: ProcessValueId,
                           cache: &mut ProcessValueCache<'ctx, '_>|
     -> Option<MetadataValue<'ctx>> {
        process_value_at(
            context,
            module,
            builder,
            design,
            argument,
            64,
            false,
            active,
            index_sites,
            cache,
        )
        .map(Into::into)
    };
    let string_argument = |argument: ProcessValueId,
                           cache: &mut ProcessValueCache<'ctx, '_>|
     -> Option<MetadataValue<'ctx>> {
        debug::literal_value(
            context,
            module,
            builder,
            design,
            argument,
            active,
            index_sites,
            cache,
        )?;
        let text = process_string(design, argument)?;
        Some(
            private_string(
                context,
                module,
                &format!("sx.host.string.{}", argument.0),
                text,
            )
            .into(),
        )
    };
    let (name, signature, emitted) = match operation {
        ProcessHostValueOp::Random => ("sx_runtime_rand", i64.fn_type(&[], false), Vec::new()),
        ProcessHostValueOp::RandomRange => {
            let [left, right] = arguments else {
                return None;
            };
            (
                "sx_runtime_randint",
                i64.fn_type(&[i64.into(), i64.into()], false),
                vec![
                    scalar_argument(*left, cache)?,
                    scalar_argument(*right, cache)?,
                ],
            )
        }
        ProcessHostValueOp::Uniform => ("sx_runtime_uniform", i64.fn_type(&[], false), Vec::new()),
        ProcessHostValueOp::ReadUtf8 => {
            let [path] = arguments else {
                return None;
            };
            (
                "sx_runtime_read_utf8",
                i64.fn_type(&[pointer.into()], false),
                vec![host_path(
                    context,
                    module,
                    builder,
                    design,
                    *path,
                    &format!("sx.host.string.{}", path.0),
                    index_sites,
                    cache,
                )?
                .into()],
            )
        }
        ProcessHostValueOp::ReadUtf8Fixed | ProcessHostValueOp::ReadBinary => {
            let [path, segments @ ..] = arguments else {
                return None;
            };
            let (runtime_name, capacity) = if *operation == ProcessHostValueOp::ReadUtf8Fixed {
                if !width.is_multiple_of(32) {
                    return None;
                }
                ("sx_runtime_read_utf8_fixed", width / 32)
            } else {
                ("sx_runtime_read_binary", width.div_ceil(8))
            };
            let path = host_path(
                context,
                module,
                builder,
                design,
                *path,
                &format!("sx.host.buffered.path.{}.{}", path.0, runtime_name),
                index_sites,
                cache,
            )?;
            stop_on_failure(context, module, builder, design, cache)?;
            // An array of vectors or structs: the file holds its
            // elements' bits, which go where `segments` says.
            if !segments.is_empty() {
                return read_into_fields(
                    context,
                    module,
                    builder,
                    design,
                    (path, runtime_name),
                    segments,
                    width,
                    value.span,
                )
                .map(|value| (value, true));
            }
            return emit_buffered_read_value(
                context,
                module,
                builder,
                path,
                width,
                runtime_name,
                capacity,
                design,
                value.span,
            )
            .map(|value| (value, true));
        }
        ProcessHostValueOp::FileExists => {
            let [path] = arguments else {
                return None;
            };
            (
                "sx_runtime_file_exists",
                i64.fn_type(&[pointer.into()], false),
                vec![host_path(
                    context,
                    module,
                    builder,
                    design,
                    *path,
                    &format!("sx.host.string.{}", path.0),
                    index_sites,
                    cache,
                )?
                .into()],
            )
        }
        ProcessHostValueOp::ReadArray => {
            let [path, bytes, fields @ ..] = arguments else {
                return None;
            };
            let path = host_path(
                context,
                module,
                builder,
                design,
                *path,
                &format!("sx.host.string.{}", path.0),
                index_sites,
                cache,
            )?;
            let bytes = scalar_argument(*bytes, cache)?;
            read_array_call(context, module, design, id, path, bytes, fields)
        }
        ProcessHostValueOp::FramePush => {
            let [saved] = arguments else {
                return None;
            };
            let saved_width = design.process_ir.values.get(saved.0 as usize)?.bit_width?;
            let bits = process_value_at(
                context,
                module,
                builder,
                design,
                *saved,
                saved_width,
                false,
                active,
                index_sites,
                cache,
            )?;
            emit_frame_words(context, module, builder, bits)?;
            // A local's X/Z plane goes with it, after the value.
            if let ProcessValueKind::Local { process, local } =
                design.process_ir.values.get(saved.0 as usize)?.kind
            {
                let name = local_meta_name(process, local);
                if let Some(meta_width) = state_width(module, builder, &name) {
                    let meta = state_value(context, module, builder, &name, meta_width)?;
                    emit_frame_words(context, module, builder, meta)?;
                }
            }
            emit_host_read_check(context, module, builder, design, value.span)?;
            return fit(builder, context.i64_type().const_zero(), width).map(|value| (value, true));
        }
        ProcessHostValueOp::FrameRestore => {
            let [place] = arguments else {
                return None;
            };
            let ProcessValueKind::Local { process, local } =
                design.process_ir.values.get(place.0 as usize)?.kind
            else {
                return None;
            };
            let meta_name = local_meta_name(process, local);
            if let Some(meta_width) = state_width(module, builder, &meta_name) {
                let meta = emit_frame_pop(context, module, builder, meta_width)?;
                store_state(module, builder, &meta_name, meta_width, meta)?;
            }
            let local_width = local_width(design, process, local)?;
            let restored = emit_frame_pop(context, module, builder, local_width)?;
            store_state(
                module,
                builder,
                &local_state_name(process, local),
                local_width,
                restored,
            )?;
            emit_host_read_check(context, module, builder, design, value.span)?;
            return fit(builder, restored, width).map(|value| (value, true));
        }
        ProcessHostValueOp::ArrayStore => {
            let [handle, index, stored] = arguments else {
                return None;
            };
            let handle = scalar_argument(*handle, cache)?.into_int_value();
            let index = scalar_argument(*index, cache)?.into_int_value();
            let composite = process_value_layout(design, *stored).filter(|layout| {
                matches!(
                    layout.kind,
                    siox::ir::LayoutKind::Struct { .. }
                        | siox::ir::LayoutKind::Array { range: Some(_), .. }
                )
            });
            let bits = match composite {
                Some(layout) => process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *stored,
                    layout,
                    active,
                    index_sites,
                    cache,
                )?,
                None => {
                    let stored_width = design.process_ir.values.get(stored.0 as usize)?.bit_width?;
                    process_value_at(
                        context,
                        module,
                        builder,
                        design,
                        *stored,
                        stored_width,
                        false,
                        active,
                        index_sites,
                        cache,
                    )?
                }
            };
            stop_on_failure(context, module, builder, design, cache)?;
            emit_array_store(context, module, builder, handle, index, bits)?;
            emit_host_read_check(context, module, builder, design, value.span)?;
            return fit(builder, context.i64_type().const_zero(), width).map(|value| (value, true));
        }
        ProcessHostValueOp::ReadSymbols => {
            let [path, alphabet, codes @ ..] = arguments else {
                return None;
            };
            let codes = codes
                .iter()
                .map(
                    |code| match &design.process_ir.values[code.0 as usize].kind {
                        ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
                            Some(i64.const_int(*words.first()?, false))
                        }
                        _ => None,
                    },
                )
                .collect::<Option<Vec<_>>>()?;
            let name = format!("sx.host.codes.{}", alphabet.0);
            let codes = module.get_global(&name).unwrap_or_else(|| {
                let table = i64.const_array(&codes);
                let global = module.add_global(table.get_type(), None, &name);
                global.set_initializer(&table);
                global.set_constant(true);
                global.set_linkage(Linkage::Private);
                global
            });
            (
                "sx_runtime_read_symbols",
                i64.fn_type(&[pointer.into(), pointer.into(), pointer.into()], false),
                vec![
                    host_path(
                        context,
                        module,
                        builder,
                        design,
                        *path,
                        &format!("sx.host.string.{}", path.0),
                        index_sites,
                        cache,
                    )?
                    .into(),
                    string_argument(*alphabet, cache)?,
                    codes.as_pointer_value().into(),
                ],
            )
        }
        ProcessHostValueOp::ArrayPush => {
            let [handle, pushed] = arguments else {
                return None;
            };
            let handle = scalar_argument(*handle, cache)?.into_int_value();
            // A struct, tuple or fixed array element is its layout's
            // bits, in as many words as it takes (#424, #470). An
            // element that is itself a runtime array (`rows.push([7])`
            // of `[[integer]]`) is a handle, made from the literal.
            let handle_element = matches!(
                &value.ty,
                Some(siox::types::Ty::Array { elem, .. })
                    if matches!(elem.as_ref(), siox::types::Ty::Array { len: 0, .. })
            );
            let composite = process_value_layout(design, *pushed)
                .filter(|_| !handle_element)
                .filter(|layout| {
                    matches!(
                        layout.kind,
                        siox::ir::LayoutKind::Struct { .. }
                            | siox::ir::LayoutKind::Array { range: Some(_), .. }
                    )
                });
            let bits = match composite {
                Some(layout) => process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *pushed,
                    layout,
                    active,
                    index_sites,
                    cache,
                )?,
                None => {
                    let pushed_width = design.process_ir.values.get(pushed.0 as usize)?.bit_width?;
                    process_value_at(
                        context,
                        module,
                        builder,
                        design,
                        *pushed,
                        pushed_width,
                        false,
                        active,
                        index_sites,
                        cache,
                    )?
                }
            };
            stop_on_failure(context, module, builder, design, cache)?;
            let appended = emit_array_push(context, module, builder, handle, bits)?;
            emit_host_read_check(context, module, builder, design, value.span)?;
            return fit(builder, appended, width).map(|value| (value, true));
        }
        ProcessHostValueOp::StringFrom => {
            let [fixed] = arguments else {
                return None;
            };
            let text = emit_process_format(
                context,
                module,
                builder,
                design,
                ProcessId(u32::MAX),
                siox::ir::ProcessBlockId(fixed.0),
                0,
                &[ProcessFormatPart::Value {
                    value: *fixed,
                    kind: ProcessDisplayKind::String,
                    spec: Default::default(),
                }],
                index_sites,
                cache,
            )?;
            let length = format_length(context, module, builder)?;
            (
                "sx_runtime_string_from_bytes",
                i64.fn_type(&[pointer.into(), i64.into()], false),
                vec![text.into(), length.into()],
            )
        }
        ProcessHostValueOp::ArrayFrom => {
            let [fixed, count, element_width] = arguments else {
                return None;
            };
            let fixed_width = design.process_ir.values.get(fixed.0 as usize)?.bit_width?;
            let bits = if let Some(layout) = process_value_layout(design, *fixed) {
                process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *fixed,
                    layout,
                    active,
                    index_sites,
                    cache,
                )?
            } else {
                process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *fixed,
                    fixed_width,
                    false,
                    active,
                    index_sites,
                    cache,
                )?
            };
            let count = scalar_argument(*count, cache)?.into_int_value();
            let element_width = scalar_argument(*element_width, cache)?.into_int_value();
            let made = emit_array_from(context, module, builder, bits, count, element_width)?;
            emit_host_read_check(context, module, builder, design, value.span)?;
            return fit(builder, made, width).map(|value| (value, true));
        }
        ProcessHostValueOp::ArrayCopy => {
            let [handle, depth] = arguments else {
                return None;
            };
            (
                "sx_runtime_array_copy",
                i64.fn_type(&[i64.into(), i64.into()], false),
                vec![
                    scalar_argument(*handle, cache)?,
                    scalar_argument(*depth, cache)?,
                ],
            )
        }
        ProcessHostValueOp::ArrayText => {
            let [handle, kind, element_width, debug] = arguments else {
                return None;
            };
            let i32 = context.i32_type();
            let narrow = |id: ProcessValueId, cache: &mut ProcessValueCache<'ctx, '_>| {
                let word = scalar_argument(id, cache)?.into_int_value();
                builder
                    .build_int_truncate(word, i32, "pv.array.text.arg")
                    .ok()
                    .map(Into::into)
            };
            (
                "sx_runtime_array_text",
                i64.fn_type(&[i64.into(), i32.into(), i32.into(), i32.into()], false),
                vec![
                    scalar_argument(*handle, cache)?,
                    narrow(*kind, cache)?,
                    narrow(*element_width, cache)?,
                    narrow(*debug, cache)?,
                ],
            )
        }
        ProcessHostValueOp::ArraySlice => {
            let [handle, left, right] = arguments else {
                return None;
            };
            (
                "sx_runtime_array_slice",
                i64.fn_type(&[i64.into(), i64.into(), i64.into()], false),
                vec![
                    scalar_argument(*handle, cache)?,
                    scalar_argument(*left, cache)?,
                    scalar_argument(*right, cache)?,
                ],
            )
        }
        ProcessHostValueOp::ArrayWalk => {
            let (handle, map) = arguments.split_first()?;
            let map = constant_numbers(design, map)?;
            let table = private_u64_table(context, module, &format!("sx.host.map.{}", id.0), &map);
            (
                "sx_runtime_array_walk",
                i64.fn_type(&[i64.into(), pointer.into(), i64.into()], false),
                vec![
                    scalar_argument(*handle, cache)?,
                    table.into(),
                    i64.const_int(map.len() as u64, false).into(),
                ],
            )
        }
        ProcessHostValueOp::ArrayResize
        | ProcessHostValueOp::ArrayRelabel
        | ProcessHostValueOp::ArrayBound => (
            match operation {
                ProcessHostValueOp::ArrayResize => "sx_runtime_array_resize",
                ProcessHostValueOp::ArrayRelabel => "sx_runtime_array_relabel",
                _ => "sx_runtime_array_bound",
            },
            i64.fn_type(&vec![i64.into(); arguments.len()], false),
            (arguments.iter())
                .map(|argument| scalar_argument(*argument, cache))
                .collect::<Option<_>>()?,
        ),
        ProcessHostValueOp::FramePop => {
            let restored = emit_frame_pop(context, module, builder, width)?;
            emit_host_read_check(context, module, builder, design, value.span)?;
            return Some((restored, true));
        }
        ProcessHostValueOp::StringLength => {
            let [handle] = arguments else {
                return None;
            };
            (
                "sx_runtime_string_length",
                i64.fn_type(&[i64.into()], false),
                vec![scalar_argument(*handle, cache)?],
            )
        }
        ProcessHostValueOp::StringIndex => {
            let [handle, index] = arguments else {
                return None;
            };
            // An array element wider than a word comes through a buffer.
            if width > 64 {
                let handle = scalar_argument(*handle, cache)?.into_int_value();
                let index = scalar_argument(*index, cache)?.into_int_value();
                stop_on_failure(context, module, builder, design, cache)?;
                let element =
                    emit_wide_handle_element(context, module, builder, handle, index, true, width)?;
                emit_host_read_check(context, module, builder, design, value.span)?;
                return Some((element, true));
            }
            let [file, offset] = source_place(context, builder, design, value.span)?;
            (
                "sx_runtime_string_index_at",
                i64.fn_type(
                    &[
                        i64.into(),
                        i64.into(),
                        context.i32_type().into(),
                        context.i32_type().into(),
                    ],
                    false,
                ),
                vec![
                    scalar_argument(*handle, cache)?,
                    scalar_argument(*index, cache)?,
                    file.into(),
                    offset.into(),
                ],
            )
        }
        ProcessHostValueOp::StringEqualsUtf8 => {
            let [handle, literal] = arguments else {
                return None;
            };
            (
                "sx_runtime_string_equals_utf8",
                i64.fn_type(&[i64.into(), pointer.into(), i64.into()], false),
                vec![
                    scalar_argument(*handle, cache)?,
                    string_argument(*literal, cache)?,
                    i64.const_int(process_string(design, *literal)?.len() as u64, false)
                        .into(),
                ],
            )
        }
        ProcessHostValueOp::StringEquals => {
            let [left, right] = arguments else {
                return None;
            };
            (
                "sx_runtime_string_equals",
                i64.fn_type(&[i64.into(), i64.into()], false),
                vec![
                    scalar_argument(*left, cache)?,
                    scalar_argument(*right, cache)?,
                ],
            )
        }
    };
    let function = module
        .get_function(name)
        .unwrap_or_else(|| module.add_function(name, signature, Some(Linkage::External)));
    stop_on_failure(context, module, builder, design, cache)?;
    let returned = match builder
        .build_call(function, &emitted, "pv.host")
        .ok()?
        .try_as_basic_value()
    {
        inkwell::values::ValueKind::Basic(value) => value.into_int_value(),
        _ => return None,
    };
    if matches!(
        operation,
        ProcessHostValueOp::ReadUtf8
            | ProcessHostValueOp::ReadArray
            | ProcessHostValueOp::ReadSymbols
            | ProcessHostValueOp::ArrayCopy
            | ProcessHostValueOp::ArraySlice
            | ProcessHostValueOp::ArrayRelabel
            | ProcessHostValueOp::ArrayWalk
            | ProcessHostValueOp::ArrayResize
    ) {
        emit_host_read_check(context, module, builder, design, value.span)?;
    }
    Some((fit(builder, returned, width)?, false))
}

/// A foreign C call, out of line: its locals would otherwise widen every
/// frame of the recursive value emitter, which a debug build stacks deep.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn foreign_call_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let ProcessValueKind::ForeignCall {
        name,
        arguments,
        float_arguments,
        integer_arguments,
        float_result,
        integer_result,
        void_result,
        c_arguments,
        c_result,
        pointer_arguments,
        aggregate_result,
        runtime,
    } = &design.process_ir.values.get(id.0 as usize)?.kind
    else {
        return None;
    };
    Some({
        use inkwell::types::BasicMetadataTypeEnum as MetadataType;
        use inkwell::values::BasicMetadataValueEnum as MetadataValue;

        if let Some(returned) = cache.evaluated_calls.get(&(id, active)).copied() {
            debug::capture_value(builder, design, cache, id, returned);
            return if *integer_result {
                fit_signed(builder, returned, width)
            } else {
                fit(builder, returned, width)
            };
        }

        let float = context.f64_type();
        let mut write_backs = Vec::new();
        let mut parameter_types = Vec::<MetadataType>::with_capacity(arguments.len());
        let mut argument_values = Vec::<MetadataValue>::with_capacity(arguments.len());
        for (index, argument) in arguments.iter().enumerate() {
            // A struct or array crosses by pointer to a copy laid out as
            // C lays it out, read back into the variable passed.
            if pointer_arguments.get(index).copied().unwrap_or(false) {
                // A local is packed as it is stored, which can be wider
                // than its type's own layout (a ranged element).
                let local = match design.process_ir.values.get(argument.0 as usize)?.kind {
                    ProcessValueKind::Local { process, local } => Some((process, local)),
                    _ => None,
                };
                let stored = local.and_then(|(process, local)| {
                    design
                        .process_ir
                        .processes
                        .get(process.0 as usize)?
                        .locals
                        .get(local.0 as usize)?
                        .layout
                        .as_ref()
                });
                let layout = match stored {
                    Some(layout) => layout,
                    None => process_value_layout(design, *argument)?,
                };
                let aggregate = crate::llvm::foreign::c_aggregate(context, layout)?;
                let packed = process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *argument,
                    layout,
                    active,
                    index_sites,
                    cache,
                )?;
                let buffer =
                    crate::llvm::foreign::c_aggregate_store(context, builder, &aggregate, packed)?;
                parameter_types.push(context.ptr_type(inkwell::AddressSpace::default()).into());
                argument_values.push(buffer.into());
                // The variable passed receives what C writes: a local whole,
                // or a field or element of a local or storage, a runtime
                // index (`arr[i]`) evaluated before the call (#918).
                let width = layout.packed_width()?;
                let local_root = |root: StaticPlaceRoot| {
                    matches!(
                        root,
                        StaticPlaceRoot::Local(..) | StaticPlaceRoot::Storage(_)
                    )
                };
                let span = design.process_ir.values.get(argument.0 as usize)?.span;
                if let Some((process, local)) = local {
                    let name = local_state_name(process, local);
                    write_backs.push((buffer, aggregate, ForeignWriteBack::Local(name), width));
                } else if let Some(place) = static_place(design, *argument)
                    .filter(|place| place.width == width && local_root(place.root))
                {
                    write_backs.push((
                        buffer,
                        aggregate,
                        ForeignWriteBack::Static(place, span),
                        width,
                    ));
                } else if let Some(place) = dynamic_place(design, *argument)
                    .filter(|place| place.width == width && local_root(place.root))
                {
                    let offset = dynamic_place_offset(
                        context,
                        module,
                        builder,
                        design,
                        &place,
                        index_sites,
                        cache,
                    )?;
                    write_backs.push((
                        buffer,
                        aggregate,
                        ForeignWriteBack::Dynamic(place, offset, span),
                        width,
                    ));
                }
                continue;
            }
            let argument = process_value_at(
                context,
                module,
                builder,
                design,
                *argument,
                64,
                integer_arguments.get(index).copied().unwrap_or(false),
                active,
                index_sites,
                cache,
            )?;
            let (ty, value): (MetadataType, MetadataValue) =
                if float_arguments.get(index).copied().unwrap_or(false) {
                    let value = builder
                        .build_bit_cast(argument, float, "pv.foreign.float_argument")
                        .ok()?
                        .into_float_value();
                    (float.into(), value.into())
                } else {
                    (context.i64_type().into(), argument.into())
                };
            match c_arguments.get(index).copied().flatten() {
                Some(scalar) => {
                    parameter_types.push(crate::llvm::foreign::c_type(context, scalar).into());
                    argument_values.push(crate::llvm::foreign::c_argument(
                        context, builder, value, scalar,
                    )?);
                }
                None => {
                    parameter_types.push(ty);
                    argument_values.push(value);
                }
            }
        }
        // Where a runtime function that fails says it was called.
        if *runtime && *void_result {
            let span = design.process_ir.values.get(id.0 as usize)?.span;
            for place in source_place(context, builder, design, span)? {
                let place = fit(builder, place, 64)?;
                parameter_types.push(context.i64_type().into());
                argument_values.push(place.into());
            }
        }
        // A struct result follows the platform's struct-return rules: in
        // registers, or through a buffer passed as a hidden first `sret`
        // pointer.
        let aggregate_return = match aggregate_result {
            true => {
                let layout = process_value_layout(design, id)?;
                let aggregate = crate::llvm::foreign::c_aggregate(context, layout)?;
                let convention = crate::llvm::foreign::c_return(context, &aggregate)?;
                Some((aggregate, convention))
            }
            false => None,
        };
        let sret = match &aggregate_return {
            Some((aggregate, crate::llvm::foreign::CReturn::Indirect)) => {
                let buffer = crate::llvm::foreign::entry_alloca(context, builder, aggregate.ty)?;
                parameter_types
                    .insert(0, context.ptr_type(inkwell::AddressSpace::default()).into());
                argument_values.insert(0, buffer.into());
                Some((buffer, aggregate.ty))
            }
            _ => None,
        };
        let function = module.get_function(name).unwrap_or_else(|| {
            let signature = if *void_result && !*runtime || sret.is_some() {
                context.void_type().fn_type(&parameter_types, false)
            } else if let Some((_, crate::llvm::foreign::CReturn::Direct(ty))) = &aggregate_return {
                inkwell::types::BasicType::fn_type(ty, &parameter_types, false)
            } else if let Some(scalar) = c_result {
                inkwell::types::BasicType::fn_type(
                    &crate::llvm::foreign::c_type(context, *scalar),
                    &parameter_types,
                    false,
                )
            } else if *float_result {
                float.fn_type(&parameter_types, false)
            } else {
                context.i64_type().fn_type(&parameter_types, false)
            };
            let function = module.add_function(name, signature, Some(Linkage::External));
            match sret {
                Some((_, ty)) => {
                    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id("sret");
                    function.add_attribute(
                        inkwell::attributes::AttributeLoc::Param(0),
                        context.create_type_attribute(
                            kind,
                            inkwell::types::AnyType::as_any_type_enum(&ty),
                        ),
                    );
                    let shifted: Vec<_> = std::iter::once(None)
                        .chain(c_arguments.iter().copied())
                        .collect();
                    crate::llvm::foreign::mark_extensions(context, function, &shifted, None);
                }
                None => {
                    crate::llvm::foreign::mark_extensions(context, function, c_arguments, *c_result)
                }
            }
            function
        });
        stop_on_failure(context, module, builder, design, cache)?;
        // What C wrote through a pointer reaches the variable passed.
        let write_back = |builder: &Builder<'ctx>| -> Option<()> {
            for (buffer, aggregate, target, width) in &write_backs {
                let packed = crate::llvm::foreign::c_aggregate_load(
                    context, builder, aggregate, *buffer, *width,
                )?;
                match target {
                    ForeignWriteBack::Local(name) => {
                        store_state(module, builder, name, *width, packed)?
                    }
                    ForeignWriteBack::Static(place, span) => write_static_place(
                        context,
                        module,
                        builder,
                        design,
                        *place,
                        packed,
                        None,
                        *span,
                        &HashMap::new(),
                    )?,
                    ForeignWriteBack::Dynamic(place, offset, span) => write_dynamic_place(
                        context,
                        module,
                        builder,
                        design,
                        place,
                        packed,
                        None,
                        *offset,
                        *span,
                        &HashMap::new(),
                    )?,
                }
            }
            Some(())
        };
        if let Some((aggregate, convention)) = &aggregate_return {
            let call = builder
                .build_call(function, &argument_values, "pv.foreign.aggregate")
                .ok()?;
            let buffer = match (convention, sret) {
                (_, Some((buffer, _))) => buffer,
                (crate::llvm::foreign::CReturn::Direct(ty), None) => {
                    let inkwell::values::ValueKind::Basic(returned) = call.try_as_basic_value()
                    else {
                        return None;
                    };
                    // The register type covers the struct; read its fields
                    // back through memory, as C does.
                    let buffer = crate::llvm::foreign::entry_alloca(context, builder, *ty)?;
                    builder.build_store(buffer, returned).ok()?;
                    buffer
                }
                (crate::llvm::foreign::CReturn::Indirect, None) => return None,
            };
            write_back(builder)?;
            flush_checks(context, module, builder, design, cache)?;
            cache.clear();
            let packed =
                crate::llvm::foreign::c_aggregate_load(context, builder, aggregate, buffer, width)?;
            cache.evaluated_calls.insert((id, active), packed);
            return Some(packed);
        }
        // `fn srand(seed: integer);`: called for its effect, read as 0.
        if *void_result {
            let called = builder.build_call(function, &argument_values, "").ok()?;
            // `fs::write(path, text);` says whether it failed: the process
            // leaves, and what called the body being written too.
            if let (true, inkwell::values::ValueKind::Basic(failed)) =
                (*runtime, called.try_as_basic_value())
            {
                let failed = fit(builder, failed.into_int_value(), 32)?;
                builder.build_store(process_stop(module), failed).ok()?;
                latch_emitted();
            }
            write_back(builder)?;
            flush_checks(context, module, builder, design, cache)?;
            cache.clear();
            let zero = context.i64_type().const_zero();
            cache.evaluated_calls.insert((id, active), zero);
            return fit(builder, zero, width);
        }
        let returned = match builder
            .build_call(function, &argument_values, "pv.foreign")
            .ok()?
            .try_as_basic_value()
        {
            inkwell::values::ValueKind::Basic(value) => value,
            _ => return None,
        };
        write_back(builder)?;
        let returned = match c_result {
            Some(scalar) => crate::llvm::foreign::c_result(context, builder, returned, *scalar)?,
            None => returned,
        };
        // Foreign code may call public signal accessors. Later arena reads
        // must observe that mutation rather than reuse an earlier load.
        flush_checks(context, module, builder, design, cache)?;
        cache.clear();
        let returned = if *float_result {
            builder
                .build_bit_cast(
                    returned.into_float_value(),
                    context.i64_type(),
                    "pv.foreign.float_result",
                )
                .ok()?
                .into_int_value()
        } else {
            returned.into_int_value()
        };
        cache.evaluated_calls.insert((id, active), returned);
        if *integer_result {
            fit_signed(builder, returned, width)?
        } else {
            fit(builder, returned, width)?
        }
    })
}

/// The bytes formatted so far: a string made of them keeps a `\0` (#908).
fn format_length<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
) -> Option<inkwell::values::IntValue<'ctx>> {
    let length = module
        .get_function("sx_runtime_format_length")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_format_length",
                context.i64_type().fn_type(&[], false),
                Some(Linkage::External),
            )
        });
    match builder
        .build_call(length, &[], "process.format.length")
        .ok()?
        .try_as_basic_value()
    {
        inkwell::values::ValueKind::Basic(length) => Some(length.into_int_value()),
        _ => None,
    }
}

/// `sx_runtime_string_from_bytes` and its arguments for the formatted `text`.
fn string_from_format<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    text: PointerValue<'ctx>,
) -> Option<(
    inkwell::values::FunctionValue<'ctx>,
    Vec<inkwell::values::BasicMetadataValueEnum<'ctx>>,
)> {
    let pointer = context.ptr_type(AddressSpace::default());
    let length = format_length(context, module, builder)?;
    let from = module
        .get_function("sx_runtime_string_from_bytes")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_string_from_bytes",
                context
                    .i64_type()
                    .fn_type(&[pointer.into(), context.i64_type().into()], false),
                Some(Linkage::External),
            )
        });
    Some((from, vec![text.into(), length.into()]))
}

/// Where what C wrote through an aggregate pointer goes back to (#918).
enum ForeignWriteBack<'ctx> {
    /// A whole process local, by its state name.
    Local(String),
    /// A field or constant element of a local or storage.
    Static(StaticPlace, siox::diag::Span),
    /// A runtime-indexed element, at the offset taken before the call.
    Dynamic(DynamicPlace, IntValue<'ctx>, siox::diag::Span),
}

/// The constant integers `values` are, for a host call's static arguments;
/// `None` when one is not one or there are none.
pub(super) fn constant_numbers(design: &Design, values: &[ProcessValueId]) -> Option<Vec<u64>> {
    if values.is_empty() {
        return None;
    }
    (values.iter())
        .map(
            |value| match &design.process_ir.values.get(value.0 as usize)?.kind {
                ProcessValueKind::Number(ProcessNumber::Integer(words)) => words.first().copied(),
                _ => None,
            },
        )
        .collect()
}

/// A fixed binary read of an array of vectors or structs, `width` bits as
/// stored: the file holds its elements' bits side by side, and each goes where
/// the `(from, to, width)` triples of `segments` say. Kept out of
/// [`process_value`], whose frame every nested value repeats.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn read_into_fields<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (path, runtime_name): (PointerValue<'ctx>, &str),
    segments: &[ProcessValueId],
    width: u32,
    span: siox::diag::Span,
) -> Option<IntValue<'ctx>> {
    let segments = constant_numbers(design, segments)?;
    let spread = (segments.chunks(3))
        .map(|part| {
            part.first()
                .zip(part.get(2))
                .map(|(from, bits)| from + bits)
        })
        .max()
        .flatten()?;
    let spread = u32::try_from(spread).ok()?;
    let raw = emit_buffered_read_value(
        context,
        module,
        builder,
        path,
        spread,
        runtime_name,
        spread.div_ceil(8),
        design,
        span,
    )?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let mut stored = ty.const_zero();
    for part in segments.chunks(3) {
        let &[from, to, bits] = part else {
            return None;
        };
        let [from, to, bits] = [from, to, bits].map(|value| u32::try_from(value).ok());
        let (from, to, bits) = (from?, to?, bits?);
        let bits_of = extract_region(builder, raw, from, bits)?;
        stored = insert_region(builder, stored, bits_of, to, bits)?;
    }
    Some(stored)
}

/// The runtime call reading a binary file into a runtime array: an array of
/// vectors or structs puts each element's bits into its fields, as the words
/// and triples of `fields` say. Kept out of [`process_value`].
#[inline(never)]
fn read_array_call<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    id: ProcessValueId,
    path: PointerValue<'ctx>,
    bytes: inkwell::values::BasicMetadataValueEnum<'ctx>,
    fields: &[ProcessValueId],
) -> (
    &'static str,
    inkwell::types::FunctionType<'ctx>,
    Vec<inkwell::values::BasicMetadataValueEnum<'ctx>>,
) {
    let i64 = context.i64_type();
    let pointer = context.ptr_type(AddressSpace::default());
    let fields = constant_numbers(design, fields).and_then(|fields| {
        let (words, segments) = fields.split_first()?;
        let segments = (segments.iter())
            .map(|&value| u32::try_from(value).ok())
            .collect::<Option<Vec<_>>>()?;
        Some((*words, segments))
    });
    let Some((words, segments)) = fields else {
        return (
            "sx_runtime_read_array",
            i64.fn_type(&[pointer.into(), i64.into()], false),
            vec![path.into(), bytes],
        );
    };
    let table = private_u32_table(
        context,
        module,
        &format!("sx.host.fields.{}", id.0),
        &segments,
    );
    let parameters = [
        pointer.into(),
        i64.into(),
        i64.into(),
        pointer.into(),
        i64.into(),
    ];
    (
        "sx_runtime_read_array_fields",
        i64.fn_type(&parameters, false),
        vec![
            path.into(),
            bytes,
            i64.const_int(words, false).into(),
            table.into(),
            i64.const_int(segments.len() as u64 / 3, false).into(),
        ],
    )
}
