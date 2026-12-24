//! Checks of values against the range their type declares.
//!
//! `integer<0..255>` is checked as `integer`; its range is a constraint every
//! place and boundary of that type keeps (spec 3.26). A signal, a storage and
//! a local check what is written to the whole of them. What they hold in part,
//! a struct's field or an array's element, and what a function takes, binds
//! and returns, is checked here, by a [`ProcessValueKind::CheckedIndex`] of
//! the value.

use super::*;

/// The range `layout` declares of an integer.
fn declared_range(layout: &SourceLayout) -> Option<(i64, i64)> {
    match layout.kind {
        LayoutKind::Scalar {
            domain: crate::ir::ScalarDomain::Integer,
            value_range,
            ..
        } => value_range.map(|(left, right)| (left.min(right), left.max(right))),
        _ => None,
    }
}

/// `value`, stopping the run where it lies outside `range`.
fn in_range(
    value: ProcessValueId,
    range: (i64, i64),
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let node = &context.process_ir.values[value.0 as usize];
    let within = |low: i64, high: i64| range.0 <= low && high <= range.1;
    let known = match node.kind {
        ProcessValueKind::CheckedIndex { left, right, .. } => {
            within(left.min(right), left.max(right))
        }
        _ => {
            process_value_source_layout(value, context.process_ir)
                .and_then(declared_range)
                .is_some_and(|(low, high)| within(low, high))
                || arena_constant_integer(value, &context.process_ir.values).is_some_and(|value| {
                    (i128::from(range.0)..=i128::from(range.1)).contains(&value)
                })
        }
    };
    if known || !matches!(node.ty, None | Some(crate::types::Ty::Integer)) {
        return value;
    }
    let span = node.span;
    let range = crate::ir::LayoutRange {
        left: range.0,
        right: range.1,
    };
    checked_range(value, span, range, true, context)
}

/// Whether `layout` declares a range of anything it holds.
fn holds_range(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Struct { fields, .. } => fields.iter().any(|field| holds_range(&field.layout)),
        LayoutKind::Array { element, .. } => holds_range(element),
        _ => declared_range(layout).is_some(),
    }
}

/// The layout `value` is known to have, with the ranges of what it holds.
fn own_layout(
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    match &context.process_ir.values.get(value.0 as usize)?.kind {
        ProcessValueKind::HostCall {
            operation:
                ProcessHostValueOp::ArrayPush
                | ProcessHostValueOp::ArrayCopy
                | ProcessHostValueOp::ArraySlice
                | ProcessHostValueOp::ArrayInRange,
            arguments,
        } => own_layout(arguments[0], process, context),
        // That of an array in another is found from the outer one: the inner
        // handle's own is of its checked type, which has no ranges.
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            arguments,
        } => element_layout(arguments[0], process, context),
        _ => operand_source_layout(value, process, context),
    }
}

/// Whether every value of layout `own` is one of `wanted`: each range
/// `wanted` declares contains the one `own` has there.
fn in_ranges(own: &SourceLayout, wanted: &SourceLayout) -> bool {
    if !holds_range(wanted) {
        return true;
    }
    match (&own.kind, &wanted.kind) {
        (LayoutKind::Struct { fields: own, .. }, LayoutKind::Struct { fields, .. }) => {
            own.len() == fields.len()
                && (own.iter().zip(fields))
                    .all(|(own, field)| in_ranges(&own.layout, &field.layout))
        }
        (LayoutKind::Array { element: own, .. }, LayoutKind::Array { element, .. }) => {
            in_ranges(own, element)
        }
        _ => match (declared_range(own), declared_range(wanted)) {
            (Some(own), Some(wanted)) => own.0 >= wanted.0 && own.1 <= wanted.1,
            _ => false,
        },
    }
}

/// The fixed array `value` as the list of its elements.
fn elements_read(
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let node = &context.process_ir.values[value.0 as usize];
    let (span, bit_width) = (node.span, node.bit_width);
    let Some(ty @ crate::types::Ty::Array { len, .. }) = node.ty.clone() else {
        return value;
    };
    let crate::types::Ty::Array { elem, .. } = &ty else {
        return value;
    };
    if len == 0 || matches!(node.kind, ProcessValueKind::Array(_)) {
        return value;
    }
    let layout = own_layout(value, process, context);
    let (labels, element) = match layout.as_ref().map(|layout| &layout.kind) {
        Some(LayoutKind::Array {
            range: Some(range),
            element,
        }) => (
            crate::ir::loop_range(range.left, range.right),
            Some((**element).clone()),
        ),
        _ => ((0..i64::from(len)).collect(), None),
    };
    let elements = (labels.into_iter())
        .map(|label| {
            let index = push_value(
                span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::Number(ProcessNumber::Integer(vec![label as u64])),
                context,
            );
            let kind = ProcessValueKind::Index { base: value, index };
            let width = bit_width.map(|width| width / len);
            let read = push_value(span, Some((**elem).clone()), width, kind, context);
            context.process_ir.value_layouts[read.0 as usize] = element.clone();
            read
        })
        .collect();
    // The list has whole integers, also of a signal that keeps them in the
    // bits of their range.
    let list_width = ty.bit_width().or(bit_width);
    let list = crate::ir::ProcessValue {
        span,
        ty: Some(ty),
        bit_width: list_width,
        kind: ProcessValueKind::Array(elements),
    };
    let layout = layout.filter(|layout| layout.packed_width() == list_width);
    push_alike(list, layout, context)
}

/// Push `value` as it stands, in the form and with the layout of the one it
/// is made from: `push_value` chooses both by the type, and joins the
/// elements of some arrays the other way round.
fn push_alike(
    value: crate::ir::ProcessValue,
    layout: Option<SourceLayout>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let (kind, ty) = (value.kind.clone(), value.ty.clone());
    let id = push_value(value.span, ty, value.bit_width, kind, context);
    // Without a layout to go by, the chosen form stands.
    if layout.is_some() {
        context.process_ir.values[id.0 as usize] = value;
        context.process_ir.value_layouts[id.0 as usize] = layout;
    }
    id
}

/// `value` as a place of `layout` takes it: the parts of a literal and a
/// scalar are each checked against the range declared for them.
pub(super) fn laid_out(
    value: ProcessValueId,
    layout: &SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    if let Some(range) = declared_range(layout) {
        return in_range(value, range, context);
    }
    if !holds_range(layout) {
        return value;
    }
    let mut kind = context.process_ir.values[value.0 as usize].kind.clone();
    let mut changed = false;
    let mut part = |part: &mut ProcessValueId, layout, context: &mut LoweringContext<'_>| {
        let checked = laid_out(*part, layout, process, context);
        changed |= checked != *part;
        *part = checked;
    };
    match (&mut kind, &layout.kind) {
        (ProcessValueKind::Array(elements), LayoutKind::Array { element, .. }) => {
            for value in elements {
                part(value, element, context);
            }
        }
        (
            ProcessValueKind::Construct { fields, .. },
            LayoutKind::Struct {
                fields: declared, ..
            },
        ) => {
            for (position, field) in fields.iter_mut().enumerate() {
                let declared = match &field.name {
                    Some(name) => declared.iter().find(|declared| declared.name == *name),
                    None => declared.get(position),
                };
                if let (Some(value), Some(declared)) = (&mut field.value, declared) {
                    part(value, &declared.layout, context);
                }
            }
        }
        // A literal of a runtime array is made from a fixed one.
        (
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::ArrayFrom,
                arguments,
            },
            LayoutKind::Array { range: None, .. },
        ) => {
            // It may be in a variable of its own by now.
            let mut elements = elements_read(arguments[0], process, context);
            part(&mut elements, layout, context);
            arguments[0] = elements;
        }
        (ProcessValueKind::InlineCall { operand, .. }, _) => part(operand, layout, context),
        // Another array: each element, unless its own type has the range.
        (_, LayoutKind::Array { range: Some(_), .. }) => {
            if own_layout(value, process, context).is_some_and(|own| in_ranges(&own, layout)) {
                return value;
            }
            let elements = elements_read(value, process, context);
            if elements == value {
                return value;
            }
            return laid_out(elements, layout, process, context);
        }
        (_, LayoutKind::Array { element, .. }) => {
            if own_layout(value, process, context).is_some_and(|own| in_ranges(&own, layout)) {
                return value;
            }
            return array_in_range(value, element, process, context);
        }
        // Another struct: each field. Which a sum type has depends on its tag.
        (_, LayoutKind::Struct { fields, .. }) => {
            if own_layout(value, process, context).is_none_or(|own| in_ranges(&own, layout)) {
                return value;
            }
            if layout.is_overlay() {
                return payload_in_range(value, layout, process, context);
            }
            return fields_in_range(value, fields, layout, process, context);
        }
        _ => return value,
    }
    if !changed {
        return value;
    }
    let node = context.process_ir.values[value.0 as usize].clone();
    let own = context.process_ir.value_layouts[value.0 as usize].clone();
    push_alike(crate::ir::ProcessValue { kind, ..node }, own, context)
}

/// An integer in an element of a runtime array: its first bit and width there,
/// and the range it is to be in.
type Placed = (u32, u32, (i64, i64));

/// Add to `found` the integers of an element laid out as `own`, from bit
/// `offset` of it, that may lie outside the ranges `wanted` declares.
fn placed(own: &SourceLayout, wanted: &SourceLayout, offset: u32, found: &mut Vec<Placed>) {
    if in_ranges(own, wanted) {
        return;
    }
    match (&own.kind, &wanted.kind) {
        (LayoutKind::Struct { fields: own, .. }, LayoutKind::Struct { fields, .. })
            if own.len() == fields.len() && !wanted.is_overlay() =>
        {
            let mut offset = offset;
            for (own, field) in own.iter().zip(fields) {
                placed(&own.layout, &field.layout, offset, found);
                let Some(width) = own.layout.field_width() else {
                    return;
                };
                offset += width;
            }
        }
        (
            LayoutKind::Array {
                range: Some(range),
                element: own,
            },
            LayoutKind::Array { element, .. },
        ) => {
            let (Some(count), Some(width)) = (range.len(), own.field_width()) else {
                return;
            };
            for position in 0..count as u32 {
                placed(own, element, offset + position * width, found);
            }
        }
        _ => {
            if let (Some(range), Some(width @ 1..=64)) = (declared_range(wanted), own.field_width())
            {
                found.push((offset, width, range));
            }
        }
    }
}

/// The runtime array `handle`, stopping the run where an integer in it lies
/// outside the range `element` declares.
fn array_in_range(
    handle: ProcessValueId,
    element: &SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let mut own = element_layout(handle, process, context);
    let (mut element, mut depth) = (element, 0);
    while let LayoutKind::Array {
        range: None,
        element: inner,
    } = &element.kind
    {
        (element, depth) = (inner, depth + 1);
        own = own.and_then(|own| match own.kind {
            LayoutKind::Array { element, .. } => Some(*element),
            _ => None,
        });
    }
    let mut found = Vec::new();
    match own {
        Some(own) => placed(&own, element, 0, &mut found),
        // A whole integer, if nothing says otherwise.
        None => found.extend(declared_range(element).map(|range| (0, 64, range))),
    }
    let node = &context.process_ir.values[handle.0 as usize];
    if node.bit_width != Some(64) {
        return handle;
    }
    let (span, ty) = (node.span, node.ty.clone());
    let layout = context.process_ir.value_layouts[handle.0 as usize].clone();
    let mut checked = handle;
    for (offset, width, (low, high)) in found {
        let mut arguments = vec![checked];
        for number in [low, high, depth, i64::from(offset), i64::from(width)] {
            let kind = ProcessValueKind::Number(ProcessNumber::Integer(vec![number as u64]));
            let ty = Some(crate::types::Ty::Integer);
            arguments.push(push_value(span, ty, Some(64), kind, context));
        }
        let kind = ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ArrayInRange,
            arguments,
        };
        checked = push_value(span, ty.clone(), Some(64), kind, context);
        context.process_ir.value_layouts[checked.0 as usize] = layout.clone();
    }
    checked
}

/// The sum value `value`, of which the payload its tag selects is checked as
/// `layout` declares it.
fn payload_in_range(
    value: ProcessValueId,
    layout: &SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let own = own_layout(value, process, context);
    let (Some(own), LayoutKind::Struct { fields, .. }) = (own, &layout.kind) else {
        return value;
    };
    let LayoutKind::Struct { fields: held, .. } = &own.kind else {
        return value;
    };
    let Some(LayoutKind::Scalar {
        domain: crate::ir::ScalarDomain::Enum(key),
        ..
    }) = held.first().map(|tag| &tag.layout.kind)
    else {
        return value;
    };
    let Some(codes) = context.design.enum_syms.get(key).cloned() else {
        return value;
    };
    let node = &context.process_ir.values[value.0 as usize];
    let (span, ty, bit_width) = (node.span, node.ty.clone(), node.bit_width);
    let read = |field: &crate::ir::LayoutField, context: &mut LoweringContext<'_>| {
        let kind = ProcessValueKind::Field {
            base: value,
            field: field.name.clone(),
        };
        push_projection(span, kind, &field.layout, process, context)
    };
    let tag = read(&held[0], context);
    let mut arms = Vec::new();
    for (own_payload, wanted) in held.iter().zip(fields).skip(1) {
        let code = codes.iter().find(|(_, name)| **name == own_payload.name);
        let (Some((code, _)), false) = (code, in_ranges(&own_payload.layout, &wanted.layout))
        else {
            continue;
        };
        let payload = read(own_payload, context);
        let payload = laid_out(payload, &wanted.layout, process, context);
        let named =
            |field: &crate::ir::LayoutField, value| crate::ir::process::ProcessAggregateField {
                name: Some(field.name.clone()),
                value: Some(value),
                span,
            };
        let kind = ProcessValueKind::Construct {
            ty: ty.clone(),
            fields: vec![named(&held[0], tag), named(own_payload, payload)],
            spread: None,
        };
        let whole = push_value(span, ty.clone(), bit_width, kind, context);
        context.process_ir.value_layouts[whole.0 as usize] = Some(own.clone());
        arms.push(ProcessValueMatchArm {
            pattern: ProcessPattern::Number(ProcessNumber::Integer(vec![*code])),
            value: whole,
            span,
        });
    }
    if arms.is_empty() {
        return value;
    }
    arms.push(ProcessValueMatchArm {
        pattern: ProcessPattern::Wildcard,
        value,
        span,
    });
    let kind = ProcessValueKind::Match {
        scrutinee: tag,
        arms,
    };
    let checked = push_value(span, ty, bit_width, kind, context);
    context.process_ir.value_layouts[checked.0 as usize] = Some(own);
    checked
}

/// The struct `value` with each of its fields as `fields` declare them.
fn fields_in_range(
    value: ProcessValueId,
    fields: &[crate::ir::LayoutField],
    layout: &SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let node = &context.process_ir.values[value.0 as usize];
    let (span, ty, bit_width) = (node.span, node.ty.clone(), node.bit_width);
    let Some(own) = own_layout(value, process, context) else {
        return value;
    };
    let LayoutKind::Struct { fields: held, .. } = &own.kind else {
        return value;
    };
    if held.len() != fields.len() {
        return value;
    }
    let read = (held.iter())
        .map(|field| {
            let ty = process_type_from_layout(&field.layout, context.functions);
            let kind = ProcessValueKind::Field {
                base: value,
                field: field.name.clone(),
            };
            let read = push_value(span, ty, field.layout.field_width(), kind, context);
            context.process_ir.value_layouts[read.0 as usize] = Some(field.layout.clone());
            crate::ir::process::ProcessAggregateField {
                name: Some(field.name.clone()),
                value: Some(read),
                span,
            }
        })
        .collect();
    let kind = ProcessValueKind::Construct {
        ty: ty.clone(),
        fields: read,
        spread: None,
    };
    let whole = push_value(span, ty, bit_width, kind, context);
    context.process_ir.value_layouts[whole.0 as usize] = Some(own);
    laid_out(whole, layout, process, context)
}

/// `value` as a place declared `ty` takes it.
pub(super) fn declared(
    value: ProcessValueId,
    ty: Option<&ast::Type>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let layout = ty.and_then(|declared| {
        let ty = process_declared_type(declared, context)
            .filter(|ty| !matches!(ty, crate::types::Ty::Error))?;
        let span = context.process_ir.values[value.0 as usize].span;
        let mut layout = process_layout_for_type(&ty, span, context)?;
        apply_process_declared_ranges(&mut layout, declared, context, &mut Default::default())?;
        Some(layout)
    });
    match layout {
        Some(layout) => laid_out(value, &layout, process, context),
        None => value,
    }
}

/// `value` as an element of the runtime array `handle` holds.
pub(super) fn stored(
    handle: ProcessValueId,
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    match element_layout(handle, process, context) {
        Some(element) => laid_out(value, &element, process, context),
        None => value,
    }
}

/// `value` as the part `place` of an element of the runtime array `handle`
/// takes it.
pub(super) fn stored_part(
    handle: ProcessValueId,
    (place, element): (ProcessValueId, ProcessValueId),
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    fn part(
        place: ProcessValueId,
        element: ProcessValueId,
        layout: SourceLayout,
        context: &LoweringContext<'_>,
    ) -> Option<SourceLayout> {
        if place == element {
            return Some(layout);
        }
        match &context.process_ir.values[place.0 as usize].kind {
            ProcessValueKind::Field { base, field } => {
                match part(*base, element, layout, context)?.kind {
                    LayoutKind::Struct { fields, .. } => (fields.into_iter())
                        .find(|declared| declared.name == *field)
                        .map(|declared| declared.layout),
                    _ => None,
                }
            }
            ProcessValueKind::Index { base, .. } => {
                match part(*base, element, layout, context)?.kind {
                    LayoutKind::Array { element, .. } => Some(*element),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    let declared = element_layout(handle, process, context)
        .and_then(|layout| part(place, element, layout, context));
    match declared {
        Some(layout) => laid_out(value, &layout, process, context),
        None => value,
    }
}

/// The layout the runtime array `handle` declares for its elements.
fn element_layout(
    handle: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    match own_layout(handle, process, context)?.kind {
        LayoutKind::Array {
            range: None,
            element,
        } => Some(*element),
        _ => None,
    }
}

/// `value` as the place `target` takes it. A write to the whole of a signal,
/// a storage or a local is checked where it is made.
pub(super) fn written(
    target: ProcessValueId,
    value: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let whole = matches!(
        context.process_ir.values[target.0 as usize].kind,
        ProcessValueKind::Signal { .. }
            | ProcessValueKind::Storage(_)
            | ProcessValueKind::Local { .. }
    );
    match operand_source_layout(target, process, context) {
        Some(layout) if !(whole && declared_range(&layout).is_some()) => {
            laid_out(value, &layout, process, context)
        }
        _ => value,
    }
}
