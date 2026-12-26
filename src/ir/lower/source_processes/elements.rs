//! Runtime arrays and what holds them are values: a copy has elements of its
//! own, however deep they are.
//!
//! Where a runtime array is a field of a local, it is copied there by an
//! assignment. The elements of a runtime array are the runtime's, which is
//! given a map of them (`ProcessHostValueOp::ArrayWalk`): the arrays in an
//! element, to copy or to enter, and the integers whose range is to be checked.

use super::*;

/// The payload of a sum a part lies in: the first bit and the width of the
/// tag, and the code it has then.
type Tag = [u64; 3];

/// What the runtime does with a part of an element.
enum Part {
    /// Stop the run where the integer, or `natural`, lies outside the range.
    Check(i64, i64, bool),
    /// Enter the array: its elements have a map of their own.
    Enter(Vec<u64>),
    /// Give the element a copy of the array, then enter that.
    Copy(Vec<u64>),
}

/// Add to `map` what is done with the part of an element at bit `offset`.
fn place(part: Part, offset: u32, width: u32, tags: &[Tag], map: &mut Vec<u64>) {
    let (kind, low, high, inner) = match part {
        Part::Check(low, high, natural) => (
            if natural { 3 } else { 0 },
            low as u64,
            high as u64,
            Vec::new(),
        ),
        Part::Enter(inner) => (1, 0, 0, inner),
        Part::Copy(inner) => (2, 0, 0, inner),
    };
    map.extend([kind, offset.into(), width.into(), tags.len() as u64]);
    map.extend(tags.iter().flatten());
    map.extend([low, high, inner.len() as u64]);
    map.extend(inner);
}

/// The payloads of the sum laid out as `fields`, from bit `offset`, each with
/// its place among them, its first bit and `tags` with its own.
fn payloads<'l>(
    fields: &'l [crate::ir::LayoutField],
    offset: u32,
    tags: &[Tag],
    context: &LoweringContext<'_>,
) -> Vec<(usize, &'l SourceLayout, u32, Vec<Tag>)> {
    let Some((tag, payloads)) = fields.split_first() else {
        return Vec::new();
    };
    let Some(width) = tag.layout.field_width() else {
        return Vec::new();
    };
    (payloads.iter().enumerate())
        .filter_map(|(index, payload)| {
            let code = payload_code(&tag.layout, &payload.name, context)?;
            let tags = [tags, &[[offset.into(), width.into(), code]]].concat();
            Some((index + 1, &payload.layout, offset + width, tags))
        })
        .collect()
}

/// Add to `map` the arrays held in a part laid out as `layout`, from bit
/// `offset` of an element, for a copy of the element to have its own. An
/// element that is an array is `copied` with the one it is in.
fn arrays(
    layout: &SourceLayout,
    copied: bool,
    offset: u32,
    tags: &[Tag],
    context: &LoweringContext<'_>,
    map: &mut Vec<u64>,
) {
    if !holds_stores(layout) {
        return;
    }
    match &layout.kind {
        LayoutKind::Array {
            range: None,
            element,
        } => {
            let mut inner = Vec::new();
            arrays(element, copied, 0, &[], context, &mut inner);
            if !copied {
                place(Part::Copy(inner), offset, 64, tags, map);
            } else if !inner.is_empty() {
                place(Part::Enter(inner), offset, 64, tags, map);
            }
        }
        LayoutKind::Struct { fields, .. } if layout.is_overlay() => {
            for (_, payload, offset, tags) in payloads(fields, offset, tags, context) {
                arrays(payload, false, offset, &tags, context, map);
            }
        }
        LayoutKind::Struct { fields, .. } => {
            let mut offset = offset;
            for field in fields {
                arrays(&field.layout, false, offset, tags, context, map);
                offset += field.layout.field_width().unwrap_or(0);
            }
        }
        LayoutKind::Array {
            range: Some(range),
            element,
        } => {
            let (Some(count), Some(width)) = (range.len(), element.field_width()) else {
                return;
            };
            for position in 0..count as u32 {
                arrays(
                    element,
                    false,
                    offset + position * width,
                    tags,
                    context,
                    map,
                );
            }
        }
        _ => {}
    }
}

/// Add to `map` the integers of a part laid out as `own`, from bit `offset` of
/// an element, that may lie outside the ranges `wanted` declares. A part whose
/// layout is not known is a whole integer, or an array of them.
fn integers(
    own: Option<&SourceLayout>,
    wanted: &SourceLayout,
    offset: u32,
    tags: &[Tag],
    context: &LoweringContext<'_>,
    map: &mut Vec<u64>,
) {
    if own.is_some_and(|own| ranges::in_ranges(own, wanted)) {
        return;
    }
    if let Some((low, high)) = ranges::declared_range(wanted) {
        let width = own.map_or(Some(64), SourceLayout::field_width);
        if let Some(width @ 1..=64) = width {
            let check = Part::Check(low, high, wanted.is_natural());
            place(check, offset, width, tags, map);
        }
        return;
    }
    if let LayoutKind::Array {
        range: None,
        element,
    } = &wanted.kind
    {
        let own = match own.map(|own| &own.kind) {
            Some(LayoutKind::Array {
                range: None,
                element,
            }) => Some(element.as_ref()),
            None => None,
            _ => return,
        };
        let mut inner = Vec::new();
        integers(own, element, 0, &[], context, &mut inner);
        if !inner.is_empty() {
            place(Part::Enter(inner), offset, 64, tags, map);
        }
        return;
    }
    let Some(own) = own else { return };
    match (&own.kind, &wanted.kind) {
        (LayoutKind::Struct { fields: held, .. }, LayoutKind::Struct { fields, .. })
            if held.len() == fields.len() && own.is_overlay() == wanted.is_overlay() =>
        {
            if own.is_overlay() {
                for (index, payload, offset, tags) in payloads(held, offset, tags, context) {
                    integers(
                        Some(payload),
                        &fields[index].layout,
                        offset,
                        &tags,
                        context,
                        map,
                    );
                }
                return;
            }
            let mut offset = offset;
            for (own, field) in held.iter().zip(fields) {
                integers(Some(&own.layout), &field.layout, offset, tags, context, map);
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
                let offset = offset + position * width;
                integers(Some(own), element, offset, tags, context, map);
            }
        }
        _ => {}
    }
}

/// The runtime array `handle` after the runtime did with its elements what
/// `map` says.
fn walk(
    handle: ProcessValueId,
    map: Vec<u64>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    if map.is_empty() {
        return handle;
    }
    let node = &context.process_ir.values[handle.0 as usize];
    let (span, ty) = (node.span, node.ty.clone());
    let layout = context.process_ir.value_layouts[handle.0 as usize].clone();
    let numbers = map.into_iter().map(|number| {
        let kind = ProcessValueKind::Number(ProcessNumber::Integer(vec![number]));
        push_value(
            span,
            Some(crate::types::Ty::Integer),
            Some(64),
            kind,
            context,
        )
    });
    let arguments = std::iter::once(handle).chain(numbers).collect();
    let kind = ProcessValueKind::HostCall {
        operation: ProcessHostValueOp::ArrayWalk,
        arguments,
    };
    let walked = push_value(span, ty, Some(64), kind, context);
    context.process_ir.value_layouts[walked.0 as usize] = layout;
    walked
}

/// The runtime array `handle`, whose elements are laid out as `own`, stopping
/// the run where an integer in it lies outside the range `wanted` declares.
pub(super) fn in_range(
    handle: ProcessValueId,
    own: Option<&SourceLayout>,
    wanted: &SourceLayout,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let mut map = Vec::new();
    integers(own, wanted, 0, &[], context, &mut map);
    walk(handle, map, context)
}

/// `copy`, a new runtime array of `element`s, with its own of the arrays that
/// its elements hold in a struct or a sum.
pub(super) fn owned(
    copy: ProcessValueId,
    element: &crate::types::Ty,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let span = context.process_ir.values[copy.0 as usize].span;
    match process_layout_for_type(element, span, context) {
        Some(layout) => owned_elements(copy, &layout, context),
        None => copy,
    }
}

/// [`owned`] where an element is laid out as `element`.
pub(super) fn owned_elements(
    copy: ProcessValueId,
    element: &SourceLayout,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let mut map = Vec::new();
    arrays(element, true, 0, &[], context, &mut map);
    walk(copy, map, context)
}

/// Whether `value` shares no runtime array with a variable.
pub(super) fn unshared(value: ProcessValueId, context: &LoweringContext<'_>) -> bool {
    match &context.process_ir.values[value.0 as usize].kind {
        ProcessValueKind::Number(_) | ProcessValueKind::Default => true,
        ProcessValueKind::HostCall { operation, .. } => !matches!(
            operation,
            ProcessHostValueOp::StringIndex
                | ProcessHostValueOp::ArraySlice
                | ProcessHostValueOp::ArrayPush
                | ProcessHostValueOp::ArrayResize
        ),
        ProcessValueKind::InlineCall { operand, .. } => unshared(*operand, context),
        ProcessValueKind::Construct {
            fields,
            spread: None,
            ..
        } => (fields.iter().filter_map(|field| field.value)).all(|field| unshared(field, context)),
        ProcessValueKind::Array(elements) => {
            (elements.iter()).all(|element| unshared(*element, context))
        }
        _ => process_value_source_layout(value, context.process_ir)
            .is_some_and(|layout| !holds_stores(layout)),
    }
}

/// The struct or sum `value` with its own of the arrays it holds, to be kept
/// where an assignment does not copy them: in an element of a runtime array.
pub(super) fn own(
    value: ProcessValueId,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let holds = operand_source_layout(value, process, context)
        .filter(|layout| holds_stores(layout) && !is_store(layout));
    match holds {
        Some(layout) if !unshared(value, context) => {
            let span = context.process_ir.values[value.0 as usize].span;
            let copy = cfg_calls::frame_copy(value, process, context, block);
            copy_store_fields(copy, &layout, span, process, block, context);
            copy
        }
        _ => value,
    }
}

/// `operand` of a call that may take elements out of it. What another call
/// returned (`from`), it may have read from a variable (`m.keys().pop()`):
/// then it is a copy.
pub(super) fn own_result(
    from: ProcessValueId,
    operand: ProcessValueId,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let mut root = from;
    loop {
        match &context.process_ir.values[root.0 as usize].kind {
            ProcessValueKind::Field { base, .. } | ProcessValueKind::Index { base, .. } => {
                root = *base
            }
            ProcessValueKind::Call { .. } | ProcessValueKind::InlineCall { .. } => break,
            _ => return operand,
        }
    }
    let Some(layout) = operand_source_layout(operand, process, context) else {
        return operand;
    };
    if !holds_stores(&layout) || unshared(operand, context) {
        return operand;
    }
    if !is_store(&layout) {
        return own(operand, process, block, context);
    }
    let ty = process_value_type(operand, context)
        .filter(|ty| runtime_array_element(Some(ty)).is_some())
        .or_else(|| process_type_from_layout(&layout, context.functions));
    let copy = runtime_array_copy(operand, ty.as_ref(), context);
    cfg_calls::frame_copy(copy, process, context, block)
}
