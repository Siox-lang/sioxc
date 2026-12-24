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
