//! Copies between the frames of one shape.
//!
//! A storage keeps a ranged integer in its range's width, the 2 bits of an
//! `integer<0..3>`, and a testbench local keeps it in a word. An array of
//! them is a different frame in each: copied whole as its bits, the 4 bits of
//! a `[integer<0..3>; 2]` storage filled the first word of a local, which then
//! read 11 and 0. A copy between such frames converts element by element.

use super::*;
use siox::ir::storage::StoredLeaf;

/// How a value laid out as `from` becomes one laid out as `to`: `Some(false)`
/// when the frames are the same, `Some(true)` when they lay out the same
/// shape at different widths, and `None` when they are not one shape.
pub(super) fn reframing(design: &Design, from: &SourceLayout, to: &SourceLayout) -> Option<bool> {
    match (&from.kind, &to.kind) {
        (
            LayoutKind::Scalar {
                width: from_width,
                domain: from_domain,
                ..
            },
            LayoutKind::Scalar {
                width: to_width,
                domain: to_domain,
                ..
            },
        ) => (from_domain == to_domain).then_some(from_width != to_width),
        (
            LayoutKind::Array {
                element: from_element,
                ..
            },
            LayoutKind::Array {
                element: to_element,
                ..
            },
        ) => {
            (from.length()? == to.length()?).then_some(())?;
            reframing(design, from_element, to_element)
        }
        (
            LayoutKind::Struct {
                fields: from_fields,
                ..
            },
            LayoutKind::Struct {
                fields: to_fields, ..
            },
        ) => {
            (from_fields.len() == to_fields.len() && from.is_overlay() == to.is_overlay())
                .then_some(())?;
            from_fields
                .iter()
                .zip(to_fields)
                .try_fold(false, |differs, (from, to)| {
                    (from.name == to.name).then_some(())?;
                    Some(differs | reframing(design, &from.layout, &to.layout)?)
                })
        }
        _ if from.composite_element().is_some() || to.composite_element().is_some() => {
            let (from_element, to_element) = (from.composite_element()?, to.composite_element()?);
            (from.length()? == to.length()?).then_some(())?;
            let differs = reframing(design, from_element, to_element)?;
            // Each leaf of an element converts on its own; their codes stay
            // where they are, beside planes as wide as before.
            let (from_leaves, to_leaves) = (
                element_leaves(design, from_element),
                element_leaves(design, to_element),
            );
            (from_leaves.len() == to_leaves.len()
                && (from_leaves.iter().zip(&to_leaves)).all(|(from, to)| {
                    from.codes == to.codes && (!from.codes || from.value == to.value)
                }))
            .then_some(differs)
        }
        _ => (layout_width(from)? == layout_width(to)?).then_some(false),
    }
}

/// Whether `id`, a place whose own layout is in another frame than `layout`,
/// converts to that one: its own layout when it does.
pub(super) fn reframed_from<'a>(
    design: &'a Design,
    id: ProcessValueId,
    layout: &SourceLayout,
) -> Option<&'a SourceLayout> {
    if !matches!(
        layout.kind,
        LayoutKind::Array { .. } | LayoutKind::Struct { .. } | LayoutKind::Packed { .. }
    ) || layout_has_packed_metadata(design, layout)
    {
        return None;
    }
    // Only a place knows its frame for certain; any other value's layout may
    // be its type's guess.
    let place = matches!(
        design.process_ir.values.get(id.0 as usize)?.kind,
        ProcessValueKind::Storage(_)
            | ProcessValueKind::StorageState {
                state: ProcessSignalState::Old,
                ..
            }
            | ProcessValueKind::Local { .. }
            | ProcessValueKind::Signal { .. }
            | ProcessValueKind::Field { .. }
            | ProcessValueKind::Index { .. }
    );
    let own = process_value_layout(design, id).filter(|_| place)?;
    (!layout_has_packed_metadata(design, own) && reframing(design, own, layout)?).then_some(own)
}

/// `value`, laid out as `from`, laid out as `to` instead: each scalar widened
/// by its own range or narrowed, element by element and field by field.
pub(super) fn reframe<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    value: IntValue<'ctx>,
    from: &SourceLayout,
    to: &SourceLayout,
) -> Option<IntValue<'ctx>> {
    let width = layout_width(to)?;
    if !reframing(design, from, to)? {
        return fit(builder, value, width);
    }
    let context = value.get_type().get_context();
    let mut out = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?
        .const_zero();
    match (&from.kind, &to.kind) {
        (LayoutKind::Scalar { .. }, LayoutKind::Scalar { .. }) => {
            return if process_layout_is_signed(from) {
                fit_signed(builder, value, width)
            } else {
                fit(builder, value, width)
            };
        }
        (
            LayoutKind::Array {
                element: from_element,
                ..
            },
            LayoutKind::Array {
                element: to_element,
                ..
            },
        ) => {
            let (from_width, to_width) = (layout_width(from_element)?, layout_width(to_element)?);
            for position in 0..u32::try_from(from.length()?).ok()? {
                let part = extract_region(builder, value, position * from_width, from_width)?;
                let part = reframe(builder, design, part, from_element, to_element)?;
                out = insert_region(builder, out, part, position * to_width, to_width)?;
            }
        }
        (
            LayoutKind::Struct {
                fields: from_fields,
                ..
            },
            LayoutKind::Struct {
                fields: to_fields, ..
            },
        ) => {
            for (from_field, to_field) in from_fields.iter().zip(to_fields) {
                let source = field_slice(from, &from_field.name)?;
                let target = field_slice(to, &to_field.name)?;
                let part = extract_region(builder, value, source.offset, source.width)?;
                let part = reframe(builder, design, part, source.layout, target.layout)?;
                out = insert_region(builder, out, part, target.offset, target.width)?;
            }
        }
        _ => {
            let (from_element, to_element) = (from.composite_element()?, to.composite_element()?);
            let (from_field, to_field) = (from.field(), to.field());
            let leaves = element_leaves(design, from_element)
                .into_iter()
                .zip(element_leaves(design, to_element))
                .collect::<Vec<(StoredLeaf, StoredLeaf)>>();
            for position in 0..u32::try_from(from.length()?).ok()? {
                let (_, source) = ElementSpan::one(position, from_field).bits();
                let (_, target) = ElementSpan::one(position, to_field).bits();
                for (from_leaf, to_leaf) in &leaves {
                    let part =
                        extract_region(builder, value, source + from_leaf.offset, from_leaf.value)?;
                    let part = reframe(builder, design, part, &from_leaf.layout, &to_leaf.layout)?;
                    out =
                        insert_region(builder, out, part, target + to_leaf.offset, to_leaf.value)?;
                    if from_leaf.codes {
                        let codes = from_leaf.bits() - from_leaf.value;
                        let part = extract_region(
                            builder,
                            value,
                            source + from_leaf.offset + from_leaf.value,
                            codes,
                        )?;
                        out = insert_region(
                            builder,
                            out,
                            part,
                            target + to_leaf.offset + to_leaf.value,
                            codes,
                        )?;
                    }
                }
            }
        }
    }
    Some(out)
}

/// The layout two places of one shape in different frames compare in, the
/// wider: a storage's `[integer<0..3>; 2]` against a local's compared their
/// bits, and equal elements were unequal.
pub(super) fn common_frame(
    design: &Design,
    left: ProcessValueId,
    right: ProcessValueId,
) -> Option<&SourceLayout> {
    // An array literal (`v == [3, 2]`) is in the frame of what it is
    // compared with, element by element.
    let literal = |id: ProcessValueId| {
        matches!(
            design
                .process_ir
                .values
                .get(id.0 as usize)
                .map(|value| &value.kind),
            Some(ProcessValueKind::Array(_))
        )
    };
    // An array of vectors or structs keeps its elements' codes in their
    // fields: the literal's are put there too, and compare as they are.
    let aggregate = |id: ProcessValueId| {
        process_value_layout(design, id).filter(|layout| {
            matches!(
                layout.kind,
                LayoutKind::Array { .. } | LayoutKind::Struct { .. }
            ) && !layout_has_packed_metadata(design, layout)
                || layout.composite_element().is_some()
        })
    };
    match (literal(left), literal(right)) {
        (false, true) => return aggregate(left),
        (true, false) => return aggregate(right),
        // Two of them (two slices, `a[0..1] == a[4..5]`, are their elements
        // as written) are of one type, and compare in its frame.
        (true, true) => return aggregate(left),
        _ => {}
    }
    let (left_layout, right_layout) = (
        process_value_layout(design, left)?,
        process_value_layout(design, right)?,
    );
    let (wider, narrower) = if layout_width(left_layout)? >= layout_width(right_layout)? {
        (left_layout, right)
    } else {
        (right_layout, left)
    };
    reframed_from(design, narrower, wider).map(|_| wider)
}
