//! Elements of arrays of vectors and structs, each in a field of one packed
//! value (step 6 of `docs/proposals/packed-storage.md`).
//!
//! An element holds its leaves side by side as `storage::stored_leaves` lays
//! them out: a vector its value plane and then its companion, anything else
//! its bits. A process value of the element is what a value of its type is
//! anywhere else: its value planes side by side, the first leaf lowest, and
//! a companion grouped over all of them. These convert one to the other.

use super::*;
use siox::ir::storage::{codes_held, stored_leaves, StoredLeaf};

/// The element of a packed `layout` of vectors or structs, and the bits each
/// takes.
pub(super) fn composite_element(layout: &SourceLayout) -> Option<(&SourceLayout, u32)> {
    Some((layout.composite_element()?, layout.field()))
}

/// The element and field of the packed base of the index `id`, when it is
/// an array of vectors or structs.
pub(super) fn composite_index(
    design: &Design,
    id: ProcessValueId,
) -> Option<(
    ProcessValueId,
    ProcessValueId,
    &SourceLayout,
    &SourceLayout,
    u32,
)> {
    let ProcessValueKind::Index { base, index } = design.process_ir.values.get(id.0 as usize)?.kind
    else {
        return None;
    };
    let layout = process_value_layout(design, base)?;
    let (element, field) = composite_element(layout)?;
    Some((base, index, layout, element, field))
}

/// The leaves of `element`, where its field holds them.
pub(super) fn element_leaves(design: &Design, element: &SourceLayout) -> Vec<StoredLeaf> {
    let holds = codes_held(&design.logic_encodings);
    stored_leaves(element, &holds).unwrap_or_default()
}

/// Whether an element of the packed `layout` holds the codes of a vector.
pub(super) fn composite_holds_codes(design: &Design, layout: &SourceLayout) -> bool {
    composite_element(layout)
        .is_some_and(|(element, _)| (element_leaves(design, element).iter()).any(|leaf| leaf.codes))
}

/// The value of an element, and its companion when its type has one, read
/// from the bits its field holds.
pub(super) fn element_from_stored<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    element: &SourceLayout,
    stored: IntValue<'ctx>,
) -> Option<(IntValue<'ctx>, Option<IntValue<'ctx>>)> {
    let context = stored.get_type().get_context();
    let width = layout_width(element)?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let mut value = ty.const_zero();
    let mut meta = match layout_meta_width(design, element) {
        Some(bits) => Some(
            context
                .custom_width_int_type(std::num::NonZeroU32::new(bits)?)
                .ok()?
                .const_zero(),
        ),
        None => None,
    };
    let mut at = 0;
    for leaf in element_leaves(design, element) {
        let plane = extract_region(builder, stored, leaf.offset, leaf.value)?;
        value = insert_region(builder, value, plane, at, leaf.value)?;
        if let (true, Some(whole)) = (leaf.codes, meta) {
            let companion = companion_width(leaf.value)?;
            let codes = extract_region(builder, stored, leaf.offset + leaf.value, companion)?;
            meta = Some(insert_companion(builder, whole, codes, at)?);
        }
        at += leaf.value;
    }
    Some((value, meta))
}

/// The bits the field of an element holds whose value is `value`, with the
/// companion `meta` when it has one; without, its vectors are all known.
pub(super) fn element_to_stored<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    element: &SourceLayout,
    field: u32,
    value: IntValue<'ctx>,
    meta: Option<IntValue<'ctx>>,
) -> Option<IntValue<'ctx>> {
    let context = value.get_type().get_context();
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(field)?)
        .ok()?;
    let value = fit(builder, value, layout_width(element)?)?;
    let mut stored = ty.const_zero();
    let mut at = 0;
    for leaf in element_leaves(design, element) {
        let plane = extract_region(builder, value, at, leaf.value)?;
        stored = insert_region(builder, stored, plane, leaf.offset, leaf.value)?;
        if let (true, Some(meta)) = (leaf.codes, meta) {
            let codes = extract_companion(builder, meta, at, leaf.value)?;
            let companion = companion_width(leaf.value)?;
            stored = insert_region(builder, stored, codes, leaf.offset + leaf.value, companion)?;
        }
        at += leaf.value;
    }
    Some(stored)
}

/// The default value of a packed `layout` of vectors or structs: each
/// element's, in its field.
pub(super) fn composite_default<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    layout: &SourceLayout,
) -> Option<IntValue<'ctx>> {
    let (element, field) = composite_element(layout)?;
    let width = layout_width(layout)?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let value = layout_default_value(context, builder, design, element)?;
    let stored = element_to_stored(builder, design, element, field, value, None)?;
    let mut whole = ty.const_zero();
    for offset in (0..width).step_by(field as usize) {
        whole = insert_region(builder, whole, stored, offset, field)?;
    }
    Some(whole)
}

/// The element of an array of vectors or structs that the index `id` reads,
/// as it is stored.
#[allow(clippy::too_many_arguments)]
pub(super) fn composite_stored<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let (base, index, layout, _, field) = composite_index(design, id)?;
    dynamic_index_region(
        context,
        module,
        builder,
        design,
        base,
        index,
        layout,
        field,
        active,
        index_sites,
        cache,
    )
}

/// The value the index `id` reads of an array of vectors or structs, and
/// its companion when its type has one.
#[allow(clippy::too_many_arguments)]
pub(super) fn composite_read<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<(IntValue<'ctx>, Option<IntValue<'ctx>>)> {
    let (_, _, _, element, _) = composite_index(design, id)?;
    let stored = composite_stored(
        context,
        module,
        builder,
        design,
        id,
        active,
        index_sites,
        cache,
    )?;
    element_from_stored(builder, design, element, stored)
}

/// The vector element of an array of vectors that the place `target` writes
/// some elements of (`a[i][k]`, `a[i][3..0]`), and how it selects them.
fn composite_part_target(design: &Design, target: ProcessValueId) -> Option<ProcessValueId> {
    let inner = match design.process_ir.values.get(target.0 as usize)?.kind {
        ProcessValueKind::Index { base, .. } | ProcessValueKind::PackedSlice { base, .. } => base,
        _ => return None,
    };
    let (_, _, _, element, _) = composite_index(design, inner)?;
    packed_logic_layout(design, element)?;
    Some(inner)
}

/// A write of `assigned` to elements of a vector that is an element of an
/// array of vectors (`a[i][k] = x`, `a[i][3..0] = y`): that vector is read,
/// the elements changed in its value plane and its companion, and it is
/// written back whole, as its field holds them side by side. `None` when
/// `target` is no such place.
#[allow(clippy::too_many_arguments)]
pub(super) fn composite_part_assignment<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (owner, semantics): (ProcessId, ProcessAssignment),
    (target, assigned): (ProcessValueId, ProcessValueId),
    span: siox::diag::Span,
    index_sites: &HashMap<IndexSite, u32>,
    range_sites: &HashMap<siox::diag::Span, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<Option<()>> {
    let inner = composite_part_target(design, target)?;
    let written = (|| {
        let (_, _, _, element, field) = composite_index(design, inner)?;
        let (elements, encoding) = packed_logic_layout(design, element)?;
        let (plane, meta) = composite_read(
            context,
            module,
            builder,
            design,
            inner,
            None,
            index_sites,
            cache,
        )?;
        let meta = meta?;
        let (plane, meta) = match design.process_ir.values.get(target.0 as usize)?.kind {
            ProcessValueKind::Index { index, .. } => {
                let width = design
                    .process_ir
                    .values
                    .get(assigned.0 as usize)?
                    .bit_width?;
                let code = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    assigned,
                    width,
                    false,
                    None,
                    index_sites,
                    cache,
                )?;
                let bit = logic_plane_bit(context, builder, encoding, code)?;
                let rest = compact_discriminant(context, builder, encoding, code)?;
                let rest = resize_companion(builder, rest, 1)?;
                match process_constant_i64(design, index) {
                    Some(label) => {
                        let at = packed_span(element, label, label)?.bits().1;
                        (
                            insert_region(builder, plane, bit, at, 1)?,
                            insert_companion(builder, meta, rest, at)?,
                        )
                    }
                    None => {
                        let position = dynamic_index_position(
                            context,
                            module,
                            builder,
                            design,
                            index,
                            element.index_range()?,
                            false,
                            elements,
                            None,
                            index_sites,
                            cache,
                        )?;
                        let at = fit(builder, position, elements)?;
                        (
                            insert_dynamic_region(builder, plane, bit, at, 1)?,
                            insert_dynamic_companion(builder, meta, rest, position)?,
                        )
                    }
                }
            }
            ProcessValueKind::PackedSlice { left, right, .. } => {
                let part = packed_span(element, left, right)?;
                let layout = process_value_layout(design, target)?;
                let value = process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    assigned,
                    layout,
                    None,
                    index_sites,
                    cache,
                )?;
                let value_meta = process_value_meta_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    assigned,
                    layout,
                    None,
                    index_sites,
                    cache,
                )?;
                let value = fit(builder, value, part.width())?;
                let value_meta = resize_companion(builder, value_meta, part.width())?;
                let (value, value_meta) = match part.reversed() {
                    true => (
                        reverse_elements(builder, value, part.field)?,
                        reverse_companion(builder, value_meta, part.field)?,
                    ),
                    false => (value, value_meta),
                };
                let at = part.bits().1;
                (
                    insert_region(builder, plane, value, at, part.width())?,
                    insert_companion(builder, meta, value_meta, at)?,
                )
            }
            _ => return None,
        };
        let stored = element_to_stored(builder, design, element, field, plane, Some(meta))?;
        if let Some(place) = static_place(design, inner)
            .filter(|place| place_has_semantics(*place, owner, semantics))
        {
            return write_static_place(
                context,
                module,
                builder,
                design,
                place,
                stored,
                None,
                span,
                range_sites,
            );
        }
        let place = dynamic_place(design, inner)
            .filter(|place| root_has_semantics(place.root, owner, semantics))?;
        let offset =
            dynamic_place_offset(context, module, builder, design, &place, index_sites, cache)?;
        write_dynamic_place(
            context,
            module,
            builder,
            design,
            &place,
            stored,
            None,
            offset,
            span,
            range_sites,
        )
    })();
    Some(written)
}

/// Whether the elements `parts` of an array of vectors or structs, joined
/// the first highest (`[a, b, c]`), can be emitted in `layout`. `None` when
/// `layout` is no such array.
pub(super) fn composite_concat_supported(
    design: &Design,
    parts: &[ProcessValueId],
    layout: &SourceLayout,
    supported: &ProcessValueSupport,
) -> Option<bool> {
    let (element, field) = composite_element(layout)?;
    let count = layout_width(layout)? / field;
    Some(
        u32::try_from(parts.len()).ok() == Some(count)
            && parts.iter().all(|part| {
                process_value_supported_in_layout(design, *part, element, supported)
                    && (!layout_has_packed_metadata(design, element)
                        || process_value_meta_supported(design, *part, element, supported))
            }),
    )
}

/// The elements `parts` of an array of vectors or structs in `layout`, the
/// first one highest, each in its field as it is stored.
#[allow(clippy::too_many_arguments)]
pub(super) fn composite_concat<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    parts: &[ProcessValueId],
    layout: &SourceLayout,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let (element, field) = composite_element(layout)?;
    let width = layout_width(layout)?;
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let mut joined = ty.const_zero();
    let mut at = width;
    for part in parts {
        at = at.checked_sub(field)?;
        let value = process_value_in_layout(
            context,
            module,
            builder,
            design,
            *part,
            element,
            active,
            index_sites,
            cache,
        )?;
        let meta = match layout_has_packed_metadata(design, element) {
            true => Some(process_value_meta_in_layout(
                context,
                module,
                builder,
                design,
                *part,
                element,
                active,
                index_sites,
                cache,
            )?),
            false => None,
        };
        let stored = element_to_stored(builder, design, element, field, value, meta)?;
        joined = insert_region(builder, joined, stored, at, field)?;
    }
    (at == 0).then_some(joined)
}

/// Put the element `stored`, the bits of a field of an array of vectors or
/// structs, in a process local as its value and companion.
#[allow(clippy::too_many_arguments)]
pub(super) fn store_composite_local<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    local: ProcessLocalId,
    element: &SourceLayout,
    stored: IntValue<'ctx>,
) -> Option<()> {
    let (frame, meta) = element_from_stored(builder, design, element, stored)?;
    let name = local_state_name(process, local);
    store_state(module, builder, &name, layout_width(element)?, frame)?;
    if let (Some(meta), Some(width)) = (meta, local_meta_width(design, process, local)) {
        let meta = fit(builder, meta, width)?;
        store_state(
            module,
            builder,
            &local_meta_name(process, local),
            width,
            meta,
        )?;
    }
    Some(())
}
