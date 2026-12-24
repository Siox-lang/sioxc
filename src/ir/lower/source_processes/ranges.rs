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

/// The layout of the array `value`, a group of signals included.
fn fixed_layout(value: ProcessValueId, context: &LoweringContext<'_>) -> Option<SourceLayout> {
    process_value_source_layout(value, context.process_ir)
        .cloned()
        .or_else(|| signal_group_layout(value, context))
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
fn elements_read(value: ProcessValueId, context: &mut LoweringContext<'_>) -> ProcessValueId {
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
    let layout = fixed_layout(value, context);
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
    let list = push_value(
        span,
        Some(ty),
        list_width,
        ProcessValueKind::Array(elements),
        context,
    );
    context.process_ir.value_layouts[list.0 as usize] =
        layout.filter(|layout| layout.packed_width() == list_width);
    list
}

/// `value` as a place of `layout` takes it: the parts of a literal and a
/// scalar are each checked against the range declared for them.
pub(super) fn laid_out(
    value: ProcessValueId,
    layout: &SourceLayout,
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
        let checked = laid_out(*part, layout, context);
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
            let mut elements = elements_read(arguments[0], context);
            part(&mut elements, layout, context);
            arguments[0] = elements;
        }
        (ProcessValueKind::InlineCall { operand, .. }, _) => part(operand, layout, context),
        // Another array: each element, unless its own type has the range.
        (_, LayoutKind::Array { range: Some(_), .. }) => {
            if fixed_layout(value, context).is_some_and(|own| in_ranges(&own, layout)) {
                return value;
            }
            let elements = elements_read(value, context);
            if elements == value {
                return value;
            }
            return laid_out(elements, layout, context);
        }
        _ => return value,
    }
    if !changed {
        return value;
    }
    let node = context.process_ir.values[value.0 as usize].clone();
    let own = context.process_ir.value_layouts[value.0 as usize].clone();
    let checked = push_value(node.span, node.ty, node.bit_width, kind, context);
    context.process_ir.value_layouts[checked.0 as usize] = own;
    checked
}

/// `value` as a place declared `ty` takes it.
pub(super) fn declared(
    value: ProcessValueId,
    ty: Option<&ast::Type>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let layout = ty.and_then(|declared| {
        let ty = process_declared_type(declared, context)
            .filter(|ty| matches!(ty, crate::types::Ty::Integer))?;
        let span = context.process_ir.values[value.0 as usize].span;
        let mut layout = process_layout_for_type(&ty, span, context)?;
        apply_process_declared_ranges(&mut layout, declared, context, &mut Default::default())?;
        Some(layout)
    });
    match layout {
        Some(layout) => laid_out(value, &layout, context),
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
        Some(element) => laid_out(value, &element, context),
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
        Some(layout) => laid_out(value, &layout, context),
        None => value,
    }
}

/// The layout the runtime array `handle` declares for its elements. That of
/// an array in another is found from the outer one: the inner handle's own
/// is of its checked type, which has no ranges.
fn element_layout(
    handle: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    let layout = match &context.process_ir.values.get(handle.0 as usize)?.kind {
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            arguments,
        } => element_layout(arguments[0], process, context)?,
        _ => operand_source_layout(handle, process, context)?,
    };
    match layout.kind {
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
            laid_out(value, &layout, context)
        }
        _ => value,
    }
}
