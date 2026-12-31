//! Elements of arrays of vectors and structs, each in a field of one packed
//! value.
//!
//! An element holds its leaves side by side as `storage::stored_leaves` lays
//! them out: a vector its value plane and then its companion, anything else
//! its bits. A process value of the element is what a value of its type is
//! anywhere else: its value planes side by side, the first leaf lowest, and
//! a companion grouped over all of them. These convert one to the other.

use super::*;
use siox::ir::storage::{codes_held, companion_spans, stored_leaves, StoredLeaf};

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

/// The part of an element of an array of structs that the field `id` names
/// (`ps[i].x`, `qs[i].p.x`): the index of the element, the part's layout,
/// and where it is in the element's field and how many bits it takes there.
pub(super) fn composite_part(
    design: &Design,
    id: ProcessValueId,
) -> Option<(ProcessValueId, &SourceLayout, u32, u32)> {
    let ProcessValueKind::Field { base, field } =
        &design.process_ir.values.get(id.0 as usize)?.kind
    else {
        return None;
    };
    let (element, layout, offset) = match composite_index(design, *base) {
        Some((_, _, _, element, _)) => (*base, element, 0),
        None => {
            let (element, layout, offset, _) = composite_part(design, *base)?;
            (element, layout, offset)
        }
    };
    let LayoutKind::Struct { fields, .. } = &layout.kind else {
        return None;
    };
    let stored = |layout: &SourceLayout| -> u32 {
        (element_leaves(design, layout).iter())
            .map(StoredLeaf::bits)
            .sum()
    };
    let at = fields.iter().position(|known| known.name == *field)?;
    let before: u32 = fields[..at].iter().map(|known| stored(&known.layout)).sum();
    let part = &fields[at].layout;
    Some((element, part, offset + before, stored(part)))
}

/// The leaves of `element`, where its field holds them.
pub(super) fn element_leaves(design: &Design, element: &SourceLayout) -> Vec<StoredLeaf> {
    let holds = codes_held(&design.logic_encodings);
    stored_leaves(element, &holds).unwrap_or_default()
}

/// Whether an element of the packed `layout` holds the codes of a vector,
/// one in an array in a field of it too, where seeding finds them.
pub(super) fn composite_holds_codes(design: &Design, layout: &SourceLayout) -> bool {
    let holds = codes_held(&design.logic_encodings);
    composite_element(layout)
        .is_some_and(|(element, _)| !companion_spans(element, &holds).is_empty())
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
    let value = layout_default_value(context, builder, design, element)?;
    let stored = element_to_stored(builder, design, element, field, value, None)?;
    repeat_region(builder, stored, layout_width(layout)? / field)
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
    // A value whose checks are deferred is built where its checks see it.
    let key = (!cache.deferring(id)).then(|| cache.key(id, active, None));
    if let Some(read) = key.and_then(|key| cache.composite_elements.get(&(key.0, key.1))) {
        return Some(*read);
    }
    let read = dynamic_index_region(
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
    )?;
    if let Some((id, active, _)) = key {
        cache.composite_elements.insert((id, active), read);
    }
    Some(read)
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

/// The vector in an element of an array of vectors or structs that the place
/// `target` writes some elements of (`a[i][k]`, `a[i][3..0]`, `ps[i].v[3]`):
/// the element or field that is that vector, and its layout.
fn composite_part_target(
    design: &Design,
    target: ProcessValueId,
) -> Option<(ProcessValueId, &SourceLayout)> {
    let inner = match design.process_ir.values.get(target.0 as usize)?.kind {
        ProcessValueKind::Index { base, .. } | ProcessValueKind::PackedSlice { base, .. } => base,
        _ => return None,
    };
    let layout = match composite_index(design, inner) {
        Some((_, _, _, element, _)) => element,
        None => composite_part(design, inner)?.1,
    };
    packed_logic_layout(design, layout)?;
    Some((inner, layout))
}

/// The value plane and the companion of the vector `inner` (an element, or a
/// field of one, that [`composite_part_target`] names), read from its field,
/// and the bits it takes there.
#[allow(clippy::too_many_arguments)]
fn composite_vector_read<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    inner: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<(IntValue<'ctx>, IntValue<'ctx>, u32)> {
    let (element, layout, offset, bits) = match composite_index(design, inner) {
        Some((_, _, _, element, field)) => (inner, element, 0, field),
        None => composite_part(design, inner)?,
    };
    let stored = composite_stored(
        context,
        module,
        builder,
        design,
        element,
        None,
        index_sites,
        cache,
    )?;
    let stored = extract_region(builder, stored, offset, bits)?;
    let (plane, meta) = element_from_stored(builder, design, layout, stored)?;
    Some((plane, meta?, bits))
}

/// The value plane and the companion of the elements of a vector that
/// `assigned` writes through `target` (`a[i][k] = x`, `a[i][3..0] = y`), the
/// lowest first.
#[allow(clippy::too_many_arguments)]
fn written_elements<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (target, assigned): (ProcessValueId, ProcessValueId),
    layout: &SourceLayout,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<(IntValue<'ctx>, IntValue<'ctx>)> {
    let (_, encoding) = packed_logic_layout(design, layout)?;
    match design.process_ir.values.get(target.0 as usize)?.kind {
        ProcessValueKind::Index { .. } => {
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
            Some((bit, resize_companion(builder, rest, 1)?))
        }
        ProcessValueKind::PackedSlice { left, right, .. } => {
            let part = packed_span(layout, left, right)?;
            let target_layout = process_value_layout(design, target)?;
            let value = process_value_in_layout(
                context,
                module,
                builder,
                design,
                assigned,
                target_layout,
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
                target_layout,
                None,
                index_sites,
                cache,
            )?;
            let value = fit(builder, value, part.width())?;
            let value_meta = resize_companion(builder, value_meta, part.width())?;
            Some(match part.reversed() {
                true => (
                    reverse_elements(builder, value, part.field)?,
                    reverse_companion(builder, value_meta, part.field)?,
                ),
                false => (value, value_meta),
            })
        }
        _ => None,
    }
}

/// Stage the elements of the vector at `place` that `target` writes, and
/// their codes, each where that vector keeps them. What it does not write is
/// left as staged: the vector's present value lacks the writes before this one.
#[allow(clippy::too_many_arguments)]
fn stage_vector_part<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (target, assigned): (ProcessValueId, ProcessValueId),
    (layout, vector): (&SourceLayout, DynamicPlace),
    span: siox::diag::Span,
    index_sites: &HashMap<IndexSite, u32>,
    range_sites: &HashMap<siox::diag::Span, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let (elements, _) = packed_logic_layout(design, layout)?;
    let (value, codes) = written_elements(
        context,
        module,
        builder,
        design,
        (target, assigned),
        layout,
        index_sites,
        cache,
    )?;
    let (at, width, position) = match design.process_ir.values.get(target.0 as usize)?.kind {
        ProcessValueKind::Index { index, .. } => match process_constant_i64(design, index) {
            Some(label) => (packed_span(layout, label, label)?.bits().1, 1, None),
            None => {
                let position = dynamic_index_position(
                    context,
                    module,
                    builder,
                    design,
                    index,
                    layout.index_range()?,
                    false,
                    None,
                    index_sites,
                    cache,
                )?;
                (0, 1, Some(fit(builder, position, vector.root_width)?))
            }
        },
        ProcessValueKind::PackedSlice { left, right, .. } => {
            let part = packed_span(layout, left, right)?;
            (part.bits().1, part.width(), None)
        }
        _ => return None,
    };
    let constant = vector.indices.is_empty() && position.is_none();
    let mut start = dynamic_place_offset(
        context,
        module,
        builder,
        design,
        &vector,
        index_sites,
        cache,
    )?;
    if let Some(position) = position {
        start = (builder.build_int_add(start, position, "process.element.bit")).ok()?;
    }
    let write = |value: IntValue<'ctx>, at: u32| -> Option<()> {
        if constant {
            let place = StaticPlace {
                root: vector.root,
                root_width: vector.root_width,
                offset: vector.constant_offset.checked_add(at)?,
                width,
                reverse: None,
            };
            return write_static_place(
                context,
                module,
                builder,
                design,
                place,
                value,
                None,
                span,
                range_sites,
            );
        }
        let mut place = vector.clone();
        place.constant_offset = place.constant_offset.checked_add(at)?;
        place.width = width;
        let offset = (start.get_type()).const_int(u64::from(at), false);
        let offset = (builder.build_int_add(start, offset, "process.element.part")).ok()?;
        write_dynamic_place(
            context,
            module,
            builder,
            design,
            &place,
            value,
            None,
            offset,
            span,
            range_sites,
        )
    };
    write(value, at)?;
    for part in companion_parts(elements, at, width) {
        let codes = extract_region(builder, codes, part.alone, width)?;
        write(codes, elements + part.whole)?;
    }
    Some(())
}

/// A write of `assigned` to elements of a vector that is an element of an
/// array of vectors, or a field of an element of an array of structs (`a[i][k]
/// = x`, `a[i][3..0] = y`, `ps[i].v[3] = x`): that vector is read, the
/// elements changed in its value plane and its companion, and it is written
/// back whole, as its field holds them side by side. `None` when `target` is
/// no such place.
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
    let (inner, layout) = composite_part_target(design, target)?;
    let constant = static_place(design, inner)
        .filter(|place| place.reverse.is_none())
        .map(|place| DynamicPlace {
            root: place.root,
            root_width: place.root_width,
            constant_offset: place.offset,
            width: place.width,
            indices: Vec::new(),
        });
    if let Some(place) = constant
        .or_else(|| dynamic_place(design, inner))
        .filter(|place| matches!(place.root, StaticPlaceRoot::Signal(_)))
        .filter(|place| root_has_semantics(place.root, owner, semantics))
    {
        return Some(stage_vector_part(
            context,
            module,
            builder,
            design,
            (target, assigned),
            (layout, place),
            span,
            index_sites,
            range_sites,
            cache,
        ));
    }
    let written = (|| {
        let (elements, _) = packed_logic_layout(design, layout)?;
        let (plane, meta, bits) =
            composite_vector_read(context, module, builder, design, inner, index_sites, cache)?;
        let (value, value_meta) = written_elements(
            context,
            module,
            builder,
            design,
            (target, assigned),
            layout,
            index_sites,
            cache,
        )?;
        let (plane, meta) = match design.process_ir.values.get(target.0 as usize)?.kind {
            ProcessValueKind::Index { index, .. } => match process_constant_i64(design, index) {
                Some(label) => {
                    let at = packed_span(layout, label, label)?.bits().1;
                    (
                        insert_region(builder, plane, value, at, 1)?,
                        insert_companion(builder, meta, value_meta, at)?,
                    )
                }
                None => {
                    let position = dynamic_index_position(
                        context,
                        module,
                        builder,
                        design,
                        index,
                        layout.index_range()?,
                        false,
                        None,
                        index_sites,
                        cache,
                    )?;
                    let at = fit(builder, position, elements)?;
                    (
                        insert_dynamic_region(builder, plane, value, at, 1)?,
                        insert_dynamic_companion(builder, meta, value_meta, position)?,
                    )
                }
            },
            ProcessValueKind::PackedSlice { left, right, .. } => {
                let part = packed_span(layout, left, right)?;
                let at = part.bits().1;
                (
                    insert_region(builder, plane, value, at, part.width())?,
                    insert_companion(builder, meta, value_meta, at)?,
                )
            }
            _ => return None,
        };
        let stored = element_to_stored(builder, design, layout, bits, plane, Some(meta))?;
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

/// Whether `target` writes into the field of an element of an array of
/// vectors or structs, whose codes that field holds and no companion does.
pub(super) fn writes_composite(design: &Design, target: ProcessValueId) -> bool {
    composite_index(design, target).is_some()
        || composite_part(design, target).is_some()
        || composite_part_target(design, target).is_some()
}

/// What a delayed write into the field of an element of an array of vectors
/// or structs (`ps[i] = p`, `ps[i].v = x`, `ps[i].v[k] = y after t`) writes.
/// Its event holds what it writes as a value of its type has it, the codes of
/// its vectors in the event's companion, so that a scalar has one waveform
/// whichever statement writes it, its codes with it. The event's offset is
/// where the element starts in its root and the written bits in its value:
/// as an element's value takes no more bits than its field, no two scalars of
/// a root share one.
pub(super) struct CompositeWrite<'a> {
    /// The element written, an index of the array.
    element: ProcessValueId,
    /// The element's layout, and the bits its field takes.
    layout: &'a SourceLayout,
    field: u32,
    /// Where what is written starts in the element's value, and its bits.
    at: u32,
    pub(super) width: u32,
    /// The vector some elements of which are written, each a scalar.
    pub(super) vector: Option<&'a SourceLayout>,
}

impl CompositeWrite<'_> {
    /// Whether the element has codes, and its event with them a companion.
    pub(super) fn has_codes(&self, design: &Design) -> bool {
        layout_has_packed_metadata(design, self.layout)
    }
}

/// The element of an array of vectors or structs that `id` is or is a field
/// of, its layout and field, and the layout of `id` and where its value is in
/// the element's.
fn element_value_part(
    design: &Design,
    id: ProcessValueId,
) -> Option<(ProcessValueId, &SourceLayout, u32, &SourceLayout, u32)> {
    if let Some((_, _, _, element, field)) = composite_index(design, id) {
        return Some((id, element, field, element, 0));
    }
    let ProcessValueKind::Field { base, field: name } =
        &design.process_ir.values.get(id.0 as usize)?.kind
    else {
        return None;
    };
    let (element, layout, field, part, at) = element_value_part(design, *base)?;
    let selected = field_slice(part, name)?;
    Some((
        element,
        layout,
        field,
        selected.layout,
        at + selected.offset,
    ))
}

/// The [`CompositeWrite`] of a delayed write to `target`, when it writes into
/// the field of an element of an array of vectors or structs.
pub(super) fn composite_write(
    design: &Design,
    target: ProcessValueId,
) -> Option<CompositeWrite<'_>> {
    if let Some((inner, vector)) = composite_part_target(design, target) {
        let (element, layout, field, _, at) = element_value_part(design, inner)?;
        let width = match design.process_ir.values.get(target.0 as usize)?.kind {
            ProcessValueKind::PackedSlice { left, right, .. } => {
                packed_span(vector, left, right)?.width()
            }
            _ => 1,
        };
        return Some(CompositeWrite {
            element,
            layout,
            field,
            at,
            width,
            vector: Some(vector),
        });
    }
    let (element, layout, field, part, at) = element_value_part(design, target)?;
    Some(CompositeWrite {
        element,
        layout,
        field,
        at,
        width: layout_width(part)?,
        vector: None,
    })
}

/// The place a [`CompositeWrite`] schedules on: the root of its element, its
/// width what it writes.
pub(super) fn composite_delayed_place(
    design: &Design,
    target: ProcessValueId,
) -> Option<StaticPlace> {
    let write = composite_write(design, target)?;
    let (root, root_width) = match static_place(design, write.element) {
        Some(place) => (place.root, place.root_width),
        None => {
            let place = dynamic_place(design, write.element)?;
            (place.root, place.root_width)
        }
    };
    Some(StaticPlace {
        root,
        root_width,
        offset: 0,
        width: write.width,
        reverse: None,
    })
}

/// Where the array whose element `element` is starts in its root.
fn array_base(design: &Design, element: ProcessValueId) -> Option<u32> {
    let (array, ..) = composite_index(design, element)?;
    static_place(design, array)
        .map(|place| place.offset)
        .or_else(|| {
            dynamic_place(design, array)
                .filter(|place| place.indices.is_empty())
                .map(|place| place.constant_offset)
        })
}

/// The offset of the event of a [`CompositeWrite`] to `target`, as an `i32`.
#[allow(clippy::too_many_arguments)]
pub(super) fn composite_event_offset<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    target: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let write = composite_write(design, target)?;
    let i32 = context.i32_type();
    let start = match static_place(design, write.element) {
        Some(place) => i32.const_int(u64::from(place.offset), false),
        None => {
            let place = dynamic_place(design, write.element)?;
            let offset =
                dynamic_place_offset(context, module, builder, design, &place, index_sites, cache)?;
            fit(builder, offset, 32)?
        }
    };
    let mut at = i32.const_int(u64::from(write.at), false);
    if let Some(vector) = write.vector {
        let position = match design.process_ir.values.get(target.0 as usize)?.kind {
            ProcessValueKind::Index { index, .. } => match process_constant_i64(design, index) {
                Some(label) => i32.const_int(
                    u64::from(packed_span(vector, label, label)?.bits().1),
                    false,
                ),
                None => {
                    packed_logic_layout(design, vector)?;
                    let position = dynamic_index_position(
                        context,
                        module,
                        builder,
                        design,
                        index,
                        vector.index_range()?,
                        false,
                        None,
                        index_sites,
                        cache,
                    )?;
                    fit(builder, position, 32)?
                }
            },
            ProcessValueKind::PackedSlice { left, right, .. } => {
                i32.const_int(u64::from(packed_span(vector, left, right)?.bits().1), false)
            }
            _ => return None,
        };
        at = builder
            .build_int_add(at, position, "process.schedule.composite.at")
            .ok()?;
    }
    builder
        .build_int_add(start, at, "process.schedule.composite.offset")
        .ok()
}

/// What the event of a [`CompositeWrite`] of `assigned` to `target` holds:
/// its value, and its companion when the element has one.
#[allow(clippy::too_many_arguments)]
pub(super) fn composite_event_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (target, assigned): (ProcessValueId, ProcessValueId),
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<(IntValue<'ctx>, Option<IntValue<'ctx>>)> {
    let write = composite_write(design, target)?;
    let (value, meta) = match write.vector {
        Some(vector) => {
            let (value, meta) = written_elements(
                context,
                module,
                builder,
                design,
                (target, assigned),
                vector,
                index_sites,
                cache,
            )?;
            (value, Some(meta))
        }
        None => {
            let part = process_value_layout(design, target)?;
            let value = process_value_in_layout(
                context,
                module,
                builder,
                design,
                assigned,
                part,
                None,
                index_sites,
                cache,
            )?;
            let meta = match layout_has_packed_metadata(design, part) {
                true => Some(process_value_meta_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    assigned,
                    part,
                    None,
                    index_sites,
                    cache,
                )?),
                false => None,
            };
            (value, meta)
        }
    };
    let value = fit(builder, value, write.width)?;
    let meta = match write.has_codes(design) {
        true => Some(match meta {
            Some(meta) => resize_companion(builder, meta, write.width)?,
            None => companion_type(context, write.width)?.const_zero(),
        }),
        false => None,
    };
    Some((value, meta))
}

/// Apply what an event of a [`CompositeWrite`] to `target` holds, `mask`
/// saying what it still drives, at `offset` in the root of `place`: in the
/// field of the element, as it is stored there.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_scheduled_composite<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    place: StaticPlace,
    target: ProcessValueId,
    (value, mask): (IntValue<'ctx>, IntValue<'ctx>),
    metadata: Option<(IntValue<'ctx>, IntValue<'ctx>)>,
    offset: IntValue<'ctx>,
    (span, range_sites): (siox::diag::Span, &HashMap<siox::diag::Span, u32>),
) -> Option<()> {
    let write = composite_write(design, target)?;
    let base = array_base(design, write.element)?;
    let element_width = layout_width(write.layout)?;
    let ty = offset.get_type();
    let from_base = builder
        .build_int_sub(
            offset,
            ty.const_int(u64::from(base), false),
            "process.scheduled.composite.from_base",
        )
        .ok()?;
    let within = builder
        .build_int_unsigned_rem(
            from_base,
            ty.const_int(u64::from(write.field), false),
            "process.scheduled.composite.within",
        )
        .ok()?;
    let start = builder
        .build_int_sub(offset, within, "process.scheduled.composite.start")
        .ok()?;
    let element_type = context
        .custom_width_int_type(std::num::NonZeroU32::new(element_width)?)
        .ok()?;
    let at = fit(builder, within, element_width)?;
    let plane = |part: IntValue<'ctx>| {
        let part = fit(builder, part, write.width)?;
        insert_dynamic_region(builder, element_type.const_zero(), part, at, write.width)
    };
    let companion = |part: IntValue<'ctx>| {
        let part = resize_companion(builder, part, write.width)?;
        let whole = companion_type(context, element_width)?.const_zero();
        insert_dynamic_companion(builder, whole, part, within)
    };
    let (meta, meta_mask) = match metadata {
        Some((meta, meta_mask)) => (Some(companion(meta)?), Some(companion(meta_mask)?)),
        None => (None, None),
    };
    let stored = element_to_stored(
        builder,
        design,
        write.layout,
        write.field,
        plane(value)?,
        meta,
    )?;
    let stored_mask = element_to_stored(
        builder,
        design,
        write.layout,
        write.field,
        plane(mask)?,
        meta_mask,
    )?;
    let root_type = context
        .custom_width_int_type(std::num::NonZeroU32::new(place.root_width)?)
        .ok()?;
    let start = fit(builder, start, place.root_width)?;
    let root_value =
        insert_dynamic_region(builder, root_type.const_zero(), stored, start, write.field)?;
    let root_mask = insert_dynamic_region(
        builder,
        root_type.const_zero(),
        stored_mask,
        start,
        write.field,
    )?;
    let whole = StaticPlace {
        root: place.root,
        root_width: place.root_width,
        offset: 0,
        width: place.root_width,
        reverse: None,
    };
    write_scheduled_place_masked(
        context,
        module,
        builder,
        design,
        whole,
        root_value,
        root_mask,
        None,
        ty.const_zero(),
        span,
        range_sites,
    )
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
    let mut fields = Vec::with_capacity(parts.len());
    // One of `[v; N]` is stored once, and the rest filled from it.
    let one = repeated(parts);
    for part in one.as_ref().map_or(parts, std::slice::from_ref) {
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
        if one.is_some() {
            let stored = fit(builder, stored, field)?;
            let filled = repeat_region(builder, stored, parts.len() as u32)?;
            return (filled.get_type().get_bit_width() == width).then_some(filled);
        }
        fields.push(stored);
    }
    if u64::from(field) * fields.len() as u64 != u64::from(width) {
        return None;
    }
    if fields.iter().all(|stored| stored.is_const()) {
        return joined_constants(builder, &fields);
    }
    let mut joined = ty.const_zero();
    let mut at = width;
    for stored in fields {
        at -= field;
        joined = insert_region(builder, joined, stored, at, field)?;
    }
    Some(joined)
}

/// The constants `fields` side by side, the first one highest: joined in
/// halves, where each inserted on its own would copy the whole every time.
fn joined_constants<'ctx>(
    builder: &Builder<'ctx>,
    fields: &[IntValue<'ctx>],
) -> Option<IntValue<'ctx>> {
    let (high, low) = match fields {
        [] => return None,
        [one] => return Some(*one),
        _ => fields.split_at(fields.len() / 2),
    };
    let high = joined_constants(builder, high)?;
    let low = joined_constants(builder, low)?;
    let below = low.get_type().get_bit_width();
    let width = below + high.get_type().get_bit_width();
    let high = fit(builder, high, width)?;
    let by = high.get_type().const_int(u64::from(below), false);
    let high = builder.build_left_shift(high, by, "pv.field.place").ok()?;
    builder
        .build_or(high, fit(builder, low, width)?, "pv.field.join")
        .ok()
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
