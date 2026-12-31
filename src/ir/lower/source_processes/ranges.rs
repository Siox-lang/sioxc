//! Checks of values against the range their type declares.
//!
//! `integer<0..255>` is checked as `integer`, and `natural<0..255>` as
//! `natural`; the range is a constraint every
//! place and boundary of that type keeps (spec 3.26). A signal, a storage and
//! a local check what is written to the whole of them. What they hold in part,
//! a struct's field or an array's element, and what a function takes, binds
//! and returns, is checked here, by a [`ProcessValueKind::CheckedIndex`] of
//! the value.

use super::*;

/// The range `layout` declares of an `integer` or a `natural`.
pub(super) fn declared_range(layout: &SourceLayout) -> Option<(i64, i64)> {
    match layout.kind {
        LayoutKind::Scalar {
            domain: crate::ir::ScalarDomain::Integer | crate::ir::ScalarDomain::Natural,
            value_range,
            ..
        } => value_range.map(|(left, right)| (left.min(right), left.max(right))),
        _ => None,
    }
}

/// Whether a signal of `layout` holds numbers that may have a range: one of
/// them, or an array of structs.
pub(super) fn holds_numbers(layout: &SourceLayout) -> bool {
    layout.composite_element().is_some()
        || matches!(
            layout.kind,
            LayoutKind::Scalar {
                domain: crate::ir::ScalarDomain::Integer | crate::ir::ScalarDomain::Natural,
                ..
            }
        )
}

/// Whether a connection between `own` and `port` converts: numbers of another
/// range, or an array whose elements are another enum's.
pub(crate) fn converts(own: &SourceLayout, port: &SourceLayout) -> bool {
    holds_numbers(own) && !same_ranges(own, port) || wiring::elements_differ(own, port)
}

/// Whether two layouts of one type have the same ranges.
fn same_ranges(one: &SourceLayout, other: &SourceLayout) -> bool {
    in_ranges(one, other) && in_ranges(other, one)
}

/// Whether `element` is a number of a range, or an array of such elements.
pub(super) fn is_ranged_list(element: &SourceLayout) -> bool {
    match &element.kind {
        LayoutKind::Array { element, .. } => is_ranged_list(element),
        _ => declared_range(element).is_some(),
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
    let number = matches!(
        node.ty,
        None | Some(crate::types::Ty::Integer | crate::types::Ty::Natural)
    );
    if known || !number {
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
        _ => match layout.composite_element() {
            Some(element) => holds_range(element),
            None => declared_range(layout).is_some(),
        },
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
                | ProcessHostValueOp::ArrayResize
                | ProcessHostValueOp::ArrayCopy
                | ProcessHostValueOp::ArraySlice
                | ProcessHostValueOp::ArrayRelabel
                | ProcessHostValueOp::ArrayWalk,
            arguments,
        } => own_layout(arguments[0], process, context),
        // That of an array in another is found from the outer one: the inner
        // handle's own is of its checked type, which has no ranges.
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::StringIndex,
            arguments,
        } => element_layout(arguments[0], process, context),
        // What a function returns was checked where it returns it.
        ProcessValueKind::Call { callee, .. } => {
            let declared = match context.process_ir.values[callee.0 as usize].kind {
                ProcessValueKind::Definition(definition) => context
                    .functions
                    .get_definition(definition)
                    .filter(|function| {
                        function.body.is_some() && function.generics.params.is_empty()
                    })
                    .and_then(|function| function.ret.as_ref()),
                _ => None,
            };
            let span = context.process_ir.values[value.0 as usize].span;
            declared
                .and_then(|declared| declared_layout(declared, span, context))
                .or_else(|| operand_source_layout(value, process, context))
        }
        _ => operand_source_layout(value, process, context),
    }
}

/// The layout of the written type `declared`, with the ranges it declares.
fn declared_layout(
    declared: &ast::Type,
    span: crate::diag::Span,
    context: &LoweringContext<'_>,
) -> Option<SourceLayout> {
    let ty = process_declared_type(declared, context)
        .filter(|ty| !matches!(ty, crate::types::Ty::Error))?;
    let mut layout = process_layout_for_type(&ty, span, context)?;
    apply_process_declared_ranges(&mut layout, declared, context, &mut Default::default())?;
    Some(layout)
}

/// Whether every value of layout `own` is one of `wanted`: each range
/// `wanted` declares contains the one `own` has there.
pub(super) fn in_ranges(own: &SourceLayout, wanted: &SourceLayout) -> bool {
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
        _ => match (own.composite_element(), wanted.composite_element()) {
            (Some(own), Some(element)) => in_ranges(own, element),
            _ => match (declared_range(own), declared_range(wanted)) {
                (Some(own), Some(wanted)) => own.0 >= wanted.0 && own.1 <= wanted.1,
                _ => false,
            },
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
        })
        | Some(LayoutKind::Packed {
            range: Some(range),
            element: Some(element),
            ..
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
            // An array of structs has each in a field of whole bits.
            let own = element.as_ref().and_then(SourceLayout::packed_width);
            let width = own.or(bit_width.map(|width| width / len));
            let read = push_value(span, Some((**elem).clone()), width, kind, context);
            context.process_ir.value_layouts[read.0 as usize] = element.clone();
            read
        })
        .collect();
    // One in a single signal joins its elements, each laid out as it is there.
    if let Some(own) = (layout.as_ref()).filter(|layout| layout.composite_element().is_some()) {
        let shape = (Some(ty), Some(own), own.packed_width());
        let list = ProcessValueKind::Concat(elements);
        return push_laid_out(context.process_ir, span, list, shape);
    }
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
/// scalar are each checked against the range declared for them, and the fields
/// of a struct, also in an array, are put where `layout` has them.
pub(super) fn laid_out(
    value: ProcessValueId,
    layout: &SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let value = checked(value, layout, process, context);
    match holds_struct(layout) {
        true => rebuilt(value, layout, process, context),
        false => value,
    }
}

/// Whether `layout` is of a struct, or of an array of them.
fn holds_struct(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Struct { .. } => true,
        LayoutKind::Array {
            range: Some(_),
            element,
        } => holds_struct(element),
        _ => layout.composite_element().is_some(),
    }
}

/// `value`, which has the parts of `layout`, laid out as it: read field by
/// field and element by element where their ranges give them other bits, or a
/// local has the numbers in whole words that a signal has in fewer bits.
fn rebuilt(
    value: ProcessValueId,
    layout: &SourceLayout,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let own = own_layout(value, process, context);
    let differs = |own: &SourceLayout| {
        !same_ranges(own, layout)
            || holds_range(layout) && own.packed_width() != layout.packed_width()
    };
    let Some(own) = own.filter(differs) else {
        return value;
    };
    let node = context.process_ir.values[value.0 as usize].clone();
    let read = |held: &crate::ir::LayoutField, context: &mut LoweringContext<'_>| {
        constructed_field(value, &held.name, context.process_ir).unwrap_or_else(|| {
            let kind = ProcessValueKind::Field {
                base: value,
                field: held.name.clone(),
            };
            push_projection(node.span, kind, &held.layout, process, context)
        })
    };
    let kind = match (&layout.kind, &own.kind) {
        (
            LayoutKind::Packed {
                element: Some(element),
                ..
            }
            | LayoutKind::Array {
                range: Some(_),
                element,
            },
            LayoutKind::Packed {
                element: Some(_), ..
            }
            | LayoutKind::Array { range: Some(_), .. },
        ) => {
            let list = match node.kind {
                ProcessValueKind::Array(_) | ProcessValueKind::Concat(_) => value,
                _ => elements_read(value, process, context),
            };
            let list = &context.process_ir.values[list.0 as usize].kind;
            let (ProcessValueKind::Array(elements) | ProcessValueKind::Concat(elements)) =
                list.clone()
            else {
                return value;
            };
            let elements = (elements.into_iter())
                .map(|part| rebuilt(part, element, process, context))
                .collect();
            match layout.kind {
                LayoutKind::Packed { .. } => ProcessValueKind::Concat(elements),
                _ => ProcessValueKind::Array(elements),
            }
        }
        (LayoutKind::Struct { fields, .. }, LayoutKind::Struct { fields: held, .. })
            if !layout.is_overlay() && fields.len() == held.len() =>
        {
            let parts = (fields.iter().zip(held))
                .map(|(field, held)| {
                    let part = read(held, context);
                    crate::ir::process::ProcessAggregateField {
                        name: Some(field.name.clone()),
                        value: Some(rebuilt(part, &field.layout, process, context)),
                        span: node.span,
                    }
                })
                .collect();
            ProcessValueKind::Construct {
                ty: node.ty.clone(),
                fields: parts,
                spread: None,
            }
        }
        // A sum: the payload its tag selects.
        (LayoutKind::Struct { fields, .. }, LayoutKind::Struct { fields: held, .. })
            if own.is_overlay() && fields.len() == held.len() =>
        {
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
            let tag = read(&held[0], context);
            let shape = (node.ty.clone(), Some(layout), layout.packed_width());
            let part = |name: &str, value| crate::ir::process::ProcessAggregateField {
                name: Some(name.to_string()),
                value: Some(value),
                span: node.span,
            };
            let whole = |fields, context: &mut LoweringContext<'_>| {
                let kind = ProcessValueKind::Construct {
                    ty: node.ty.clone(),
                    fields,
                    spread: None,
                };
                push_laid_out(context.process_ir, node.span, kind, shape.clone())
            };
            let mut arms = Vec::new();
            for (held, field) in held.iter().zip(fields).skip(1) {
                let Some((code, _)) = codes.iter().find(|(_, name)| **name == held.name) else {
                    continue;
                };
                let payload = read(held, context);
                let payload = rebuilt(payload, &field.layout, process, context);
                let fields = vec![part(&fields[0].name, tag), part(&field.name, payload)];
                arms.push(ProcessValueMatchArm {
                    pattern: ProcessPattern::Number(ProcessNumber::Integer(vec![*code])),
                    value: whole(fields, context),
                    span: node.span,
                });
            }
            arms.push(ProcessValueMatchArm {
                pattern: ProcessPattern::Wildcard,
                value: whole(vec![part(&fields[0].name, tag)], context),
                span: node.span,
            });
            ProcessValueKind::Match {
                scrutinee: tag,
                arms,
            }
        }
        _ => return value,
    };
    let shape = (node.ty, Some(layout), layout.packed_width());
    push_laid_out(context.process_ir, node.span, kind, shape)
}

/// `value`, with a check of each number in it that `layout` has in a range
/// of its own.
fn checked(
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
        let checked = checked(*part, layout, process, context);
        changed |= checked != *part;
        *part = checked;
    };
    match (&mut kind, &layout.kind) {
        (
            ProcessValueKind::Array(elements) | ProcessValueKind::Concat(elements),
            LayoutKind::Array { element, .. }
            | LayoutKind::Packed {
                element: Some(element),
                ..
            },
        ) => {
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
        // What was done with its elements changed none of their integers.
        (
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::ArrayWalk,
                arguments,
            },
            _,
        ) => part(&mut arguments[0], layout, context),
        // `if c { return [x]; } return v;`: a literal is no runtime array yet.
        (
            ProcessValueKind::Select {
                then_value,
                else_value,
                ..
            },
            LayoutKind::Array { range: None, .. },
        ) => {
            part(then_value, layout, context);
            part(else_value, layout, context);
        }
        (ProcessValueKind::Match { arms, .. }, LayoutKind::Array { range: None, .. }) => {
            for arm in arms {
                part(&mut arm.value, layout, context);
            }
        }
        // Another array: each element, unless its own type has the range.
        (
            _,
            LayoutKind::Array { range: Some(_), .. }
            | LayoutKind::Packed {
                element: Some(_), ..
            },
        ) => {
            if own_layout(value, process, context).is_some_and(|own| in_ranges(&own, layout)) {
                return value;
            }
            let elements = elements_read(value, process, context);
            if elements == value {
                return value;
            }
            return checked(elements, layout, process, context);
        }
        (_, LayoutKind::Array { element, .. }) => {
            if own_layout(value, process, context).is_some_and(|own| in_ranges(&own, layout)) {
                return value;
            }
            if context.process_ir.values[value.0 as usize].bit_width != Some(64) {
                return value;
            }
            let own = element_layout(value, process, context);
            return elements::in_range(value, own.as_ref(), element, context);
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
    // The signals of a sum are wider together than its value is.
    let bit_width = own.packed_width();
    let node = &context.process_ir.values[value.0 as usize];
    let (span, ty) = (node.span, node.ty.clone());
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
        let payload = checked(payload, &wanted.layout, process, context);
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
    let (span, ty) = (node.span, node.ty.clone());
    let Some(own) = own_layout(value, process, context) else {
        return value;
    };
    let bit_width = own.packed_width();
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
    checked(whole, layout, process, context)
}

/// `value` as a place declared `ty` takes it.
pub(super) fn declared(
    value: ProcessValueId,
    ty: Option<&ast::Type>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let layout = ty.and_then(|declared| {
        let span = context.process_ir.values[value.0 as usize].span;
        declared_layout(declared, span, context)
    });
    match layout {
        Some(layout) => {
            let value = whole_number(laid_out(value, &layout, process, context), &layout, context);
            relabelled(value, Some(&layout), process, context)
        }
        None => value,
    }
}

/// The layouts the parameters of a call declare, where one of `arguments` has
/// labels, also those the call gives: `x: [T; N]` counts from 0 whatever part
/// of an array it takes. A parameter without a range keeps its argument's.
pub(super) fn parameter_layouts(
    (function, call): (&ast::FnDecl, crate::diag::Span),
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Vec<Option<SourceLayout>> {
    let has_labels = |value: &ProcessValueId| {
        own_layout(*value, process, context).is_some_and(|own| own.index_range().is_some())
    };
    let labels: Vec<_> = arguments.iter().map(has_labels).collect();
    if !labels.contains(&true) {
        return vec![None; labels.len()];
    }
    let generics = cfg_calls::call_generic_arguments(
        function, receiver, arguments, process, context, call, None,
    );
    let bound = !generics.is_empty();
    if bound {
        context.generic_arguments.push(generics);
    }
    let parameters = (function.params.iter()).filter(|parameter| !parameter.is_self);
    let layouts = (labels.into_iter().zip(parameters))
        .map(|(labels, parameter)| {
            // `x: T` is its argument's type, labels and all.
            let own = |ty: &ast::Type| {
                matches!(ty, ast::Type::Path(path) if (context.resolved.resolved(path.span))
                    .is_some_and(|id| context.resolved.parameter_kind(id).is_some()))
            };
            let ty = parameter.ty.as_ref().filter(|ty| labels && !own(ty))?;
            declared_layout(ty, call, context)
        })
        .collect();
    if bound {
        context.generic_arguments.pop();
    }
    layouts
}

/// Each of `arguments` with the labels its parameter declares.
pub(super) fn labelled(
    called: (&ast::FnDecl, crate::diag::Span),
    receiver: Option<ProcessValueId>,
    arguments: &mut [ProcessValueId],
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) {
    let layouts = parameter_layouts(called, receiver, arguments, process, context);
    for (argument, layout) in arguments.iter_mut().zip(layouts) {
        *argument = relabelled(*argument, layout.as_ref(), process, context);
    }
}

/// The array or vector `value` with the labels `layout` declares: a place with
/// a range of its own takes the elements by position.
pub(super) fn relabelled(
    value: ProcessValueId,
    layout: Option<&SourceLayout>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let wanted = layout.and_then(|layout| Some((layout, layout.index_range()?)));
    let Some((layout, range)) = wanted else {
        return value;
    };
    let Some(mut own) = own_layout(value, process, context) else {
        return value;
    };
    let node = context.process_ir.values[value.0 as usize].clone();
    let labels = |range: crate::ir::LayoutRange| (range.left, range.right);
    let Some(held) = (own.index_range())
        .filter(|held| labels(*held) != labels(range) && held.len() == range.len())
    else {
        return value;
    };
    let packed = matches!(own.kind, LayoutKind::Packed { .. });
    match (&mut own.kind, &layout.kind) {
        (LayoutKind::Packed { range, .. }, LayoutKind::Packed { range: wanted, .. })
        | (LayoutKind::Array { range, .. }, LayoutKind::Array { range: wanted, .. }) => {
            *range = *wanted;
        }
        _ => return value,
    }
    // Vectors read their labels where they are declared, a part of one where
    // it is taken.
    let part = matches!(
        node.kind,
        ProcessValueKind::Index { .. }
            | ProcessValueKind::PackedSlice { .. }
            | ProcessValueKind::Concat(_)
    );
    let kind = match packed && !part {
        true => ProcessValueKind::PackedSlice {
            base: value,
            left: held.left,
            right: held.right,
        },
        false => node.kind,
    };
    let shape = (node.ty, Some(&own), node.bit_width);
    push_laid_out(context.process_ir, node.span, kind, shape)
}

/// A number of a range held in fewer bits, as a place of an `integer` or a
/// `natural` without one takes it: in whole words. `float(a)` of an
/// `integer<0..15>` computed its exponent in four bits.
fn whole_number(
    value: ProcessValueId,
    layout: &SourceLayout,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let node = &context.process_ir.values[value.0 as usize];
    let narrow = node.bit_width.is_some_and(|width| width < 64)
        && process_value_source_layout(value, context.process_ir)
            .and_then(declared_range)
            .is_some();
    if !narrow || !holds_numbers(layout) || declared_range(layout).is_some() {
        return value;
    }
    let (span, ty) = (node.span, node.ty.clone());
    let kind = ProcessValueKind::RawResize { operand: value };
    push_value(span, ty, Some(64), kind, context)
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
