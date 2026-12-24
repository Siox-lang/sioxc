//! Storage bindings, operand layouts, and default values.

use super::*;
use siox::ir::storage::StoredLeaf;

/// Follow a flattened storage-binding suffix such as `.payload[2].valid`.
pub(super) fn projection_slice<'a>(
    layout: &'a SourceLayout,
    projection: &str,
) -> Option<LayoutSlice<'a>> {
    let mut selected = LayoutSlice {
        layout,
        offset: 0,
        width: layout_width(layout)?,
    };
    let mut rest = projection;
    while !rest.is_empty() {
        let child = if let Some(field) = rest.strip_prefix('.') {
            let boundary = field.find(['.', '[']).unwrap_or(field.len());
            let (name, tail) = field.split_at(boundary);
            rest = tail;
            field_slice(selected.layout, name)?
        } else if let Some(index) = rest.strip_prefix('[') {
            let (index, tail) = index.split_once(']')?;
            rest = tail;
            array_slice(selected.layout, index.parse().ok()?)?
        } else {
            return None;
        };
        selected.offset = selected.offset.checked_add(child.offset)?;
        selected.layout = child.layout;
        selected.width = child.width;
    }
    Some(selected)
}

pub(super) fn storage_binding_slice(
    design: &Design,
    storage: ProcessStorageId,
    projection: &str,
) -> Option<(u32, u32)> {
    let metadata = design.process_ir.storages.get(storage.0 as usize)?;
    if metadata.layout.is_some() {
        let selected = storage_binding_layout_slice(design, storage, projection)?;
        return Some((selected.offset, selected.width));
    }
    let width = storage_width(design, storage)?;
    projection.is_empty().then_some((0, width))
}

pub(super) fn storage_binding_layout_slice<'a>(
    design: &'a Design,
    storage: ProcessStorageId,
    projection: &str,
) -> Option<LayoutSlice<'a>> {
    if let Some(leaf) = stored_binding_leaf(design, storage, projection) {
        return Some(LayoutSlice {
            layout: leaf.layout,
            offset: leaf.offset,
            width: leaf.value,
        });
    }
    let layout = design
        .process_ir
        .storages
        .get(storage.0 as usize)?
        .layout
        .as_ref()?;
    projection_slice(layout, projection)
}

/// A vector or scalar that a binding names inside an element of an array of
/// vectors or structs in one storage, where its field holds it.
pub(super) struct StoredBindingLeaf<'a> {
    /// Its own layout.
    pub(super) layout: &'a SourceLayout,
    /// The lowest bit of its value plane in the storage.
    pub(super) offset: u32,
    /// The bits of its value plane.
    pub(super) value: u32,
    /// The bits of its codes, after the value plane, when it keeps them.
    pub(super) codes: Option<u32>,
}

/// The leaf `projection` names in `storage`, when that is in an element of
/// an array of vectors or structs, each in a field; `None` otherwise.
pub(super) fn stored_binding_leaf<'a>(
    design: &'a Design,
    storage: ProcessStorageId,
    projection: &str,
) -> Option<StoredBindingLeaf<'a>> {
    let mut layout = design
        .process_ir
        .storages
        .get(storage.0 as usize)?
        .layout
        .as_ref()?;
    let mut offset = 0u32;
    let mut stored = false;
    let mut rest = projection;
    while !rest.is_empty() {
        if let Some(field) = rest.strip_prefix('.') {
            let boundary = field.find(['.', '[']).unwrap_or(field.len());
            let (name, tail) = field.split_at(boundary);
            rest = tail;
            if !stored {
                let child = field_slice(layout, name)?;
                offset = offset.checked_add(child.offset)?;
                layout = child.layout;
                continue;
            }
            let LayoutKind::Struct { fields, .. } = &layout.kind else {
                return None;
            };
            let at = fields.iter().position(|known| known.name == name)?;
            for before in &fields[..at] {
                let bits: u32 = (element_leaves(design, &before.layout).iter())
                    .map(StoredLeaf::bits)
                    .sum();
                offset = offset.checked_add(bits)?;
            }
            layout = &fields[at].layout;
        } else if let Some(index) = rest.strip_prefix('[') {
            let (index, tail) = index.split_once(']')?;
            rest = tail;
            let label = index.parse().ok()?;
            if let Some((element, _)) = composite_element(layout) {
                offset = offset.checked_add(packed_span(layout, label, label)?.bits().1)?;
                layout = element;
                stored = true;
                continue;
            }
            if stored {
                return None;
            }
            let child = array_slice(layout, label)?;
            offset = offset.checked_add(child.offset)?;
            layout = child.layout;
        } else {
            return None;
        }
    }
    if !stored {
        return None;
    }
    let [leaf] = element_leaves(design, layout).try_into().ok()?;
    leaf.path.is_empty().then_some(StoredBindingLeaf {
        layout,
        offset: offset.checked_add(leaf.offset)?,
        value: leaf.value,
        codes: leaf.codes.then(|| leaf.bits() - leaf.value),
    })
}

pub(super) fn scalar_logic_encoding<'a>(
    design: &'a Design,
    layout: &SourceLayout,
) -> Option<(u32, &'a siox::ir::LogicEncoding)> {
    let LayoutKind::Scalar {
        width,
        domain: siox::ir::ScalarDomain::Enum(name),
        ..
    } = &layout.kind
    else {
        return None;
    };
    Some((*width, design.logic_encodings.get(name)?))
}

/// Packed indexing reconstructs a scalar discriminant even when its result
/// has no separately registered scalar layout.
pub(super) fn process_scalar_logic_encoding(
    design: &Design,
    id: ProcessValueId,
) -> Option<&siox::ir::LogicEncoding> {
    if let Some((_, encoding)) =
        process_value_layout(design, id).and_then(|layout| scalar_logic_encoding(design, layout))
    {
        return Some(encoding);
    }
    let ProcessValueKind::Index { base, .. } = &design.process_ir.values.get(id.0 as usize)?.kind
    else {
        return None;
    };
    packed_logic_layout(design, process_value_layout(design, *base)?).map(|(_, encoding)| encoding)
}

/// Whether a concatenation joins whole codes, as an array of a wide enum holds
/// them, rather than the bits of a vector.
pub(super) fn concat_joins_codes(design: &Design, id: ProcessValueId) -> bool {
    process_value_layout(design, id).is_some_and(|layout| layout.field() > 1)
}

/// One concatenation part's width: a scalar logic enum joins a vector as one
/// element, not as its code's bits (`{n, l}` of an `unsigned<3>` is 4 bits).
pub(super) fn concat_part_width(design: &Design, part: ProcessValueId, codes: bool) -> Option<u32> {
    if !codes && process_scalar_logic_encoding(design, part).is_some() {
        return Some(1);
    }
    design.process_ir.values.get(part.0 as usize)?.bit_width
}

pub(super) fn storage_binding_is_compatible(
    design: &Design,
    storage: ProcessStorageId,
    projection: &str,
    signal: SignalId,
) -> bool {
    let Some(selected) = storage_binding_layout_slice(design, storage, projection) else {
        return storage_binding_slice(design, storage, projection)
            .is_some_and(|(_, width)| design.signal_width(signal) == Some(width));
    };
    if design.signal_width(signal) == Some(selected.width) {
        return true;
    }
    let Some(signal_layout) = signal_layout(design, &[signal]) else {
        return false;
    };
    scalar_logic_encoding(design, selected.layout).is_some()
        && scalar_logic_encoding(design, signal_layout).is_some()
}

/// Every persistent value, including recursive structs/arrays, has one exact
/// packed LLVM frame. Bindings must identify a concrete region whose width
/// agrees with the flattened DUT signal.
pub(super) fn storage_state_width(design: &Design, storage: ProcessStorageId) -> Option<u32> {
    let metadata = design.process_ir.storages.get(storage.0 as usize)?;
    let width = storage_width(design, storage)?;
    metadata
        .bindings
        .iter()
        .all(|binding| {
            storage_binding_is_compatible(design, storage, &binding.projection, binding.signal)
        })
        .then_some(width)
}

pub(super) fn packed_logic_layout<'a>(
    design: &'a Design,
    layout: &'a SourceLayout,
) -> Option<(u32, &'a siox::ir::LogicEncoding)> {
    // Wider elements are whole codes, with no companion.
    let LayoutKind::Packed {
        width,
        field: 1,
        element_enum: Some(element),
        ..
    } = &layout.kind
    else {
        return None;
    };
    let encoding = design.logic_encodings.get(element)?;
    Some((*width, encoding))
}

/// Give a resize operand the packed element contract of its destination while
/// retaining the operand's own element count. Conversion syntax may wrap a
/// scalar element or an untyped concatenation, neither of which owns a packed
/// `SourceLayout`; their value graph still carries the exact width and the
/// destination supplies the element enum needed for metadata propagation.
pub(super) fn packed_resize_operand_layout(
    target: &SourceLayout,
    width: u32,
    span: siox::diag::Span,
) -> Option<SourceLayout> {
    let LayoutKind::Packed {
        field: 1,
        family,
        owner,
        signed,
        element_enum: Some(element_enum),
        element_owner,
        ..
    } = &target.kind
    else {
        return None;
    };
    (width != 0).then(|| SourceLayout {
        span,
        kind: LayoutKind::Packed {
            width,
            field: 1,
            family: family.clone(),
            owner: *owner,
            signed: *signed,
            range: Some(LayoutRange {
                left: 0,
                right: i64::from(width) - 1,
            }),
            element_enum: Some(element_enum.clone()),
            element: None,
            element_owner: *element_owner,
        },
    })
}

/// Select the concrete packed contract an operand already owns, or derive one
/// from the result's element enum when the value is an untyped numeric
/// intermediate. Source-defined numeric operators intentionally mix a fixed
/// vector (`self`) with kernel-width arithmetic (`0 - self`); metadata only
/// needs each operand's own width to detect a non-binary element before the
/// result is poisoned at its destination width.
pub(super) fn packed_operand_layout(
    design: &Design,
    target: &SourceLayout,
    operand: ProcessValueId,
) -> Option<SourceLayout> {
    let value = design.process_ir.values.get(operand.0 as usize)?;
    if process_scalar_logic_encoding(design, operand).is_some() {
        return packed_resize_operand_layout(target, 1, value.span);
    }
    process_value_layout(design, operand)
        .filter(|layout| packed_logic_layout(design, layout).is_some_and(|(width, _)| width != 0))
        .cloned()
        .or_else(|| packed_resize_operand_layout(target, value.bit_width?, value.span))
}

/// Give an arithmetic dependency its declaration-owned packed layout when it
/// has one, otherwise evaluate the unsized intermediate in the result
/// context. A raw resize needs the operand's exact width; arithmetic instead
/// inherits context width while fixed locals, signals, and storage must still
/// read their own metadata planes.
pub(super) fn packed_arithmetic_operand_layout(
    design: &Design,
    target: &SourceLayout,
    operand: ProcessValueId,
) -> Option<SourceLayout> {
    packed_logic_layout(design, target)?;
    let packed = |layout: &&SourceLayout| {
        packed_logic_layout(design, layout).is_some_and(|(width, _)| width != 0)
    };
    process_value_layout(design, operand)
        .filter(packed)
        .or_else(|| bitwise_operand_layout(design, operand).filter(packed))
        .cloned()
        .or_else(|| Some(target.clone()))
}

/// A shifted operand without a layout of its own that is wider than the
/// result is read whole, as a raw resize reads it: a right shift brings in the
/// elements above the result's, which a read at its width has dropped. The
/// number `+ - * / rem` give has bits above its elements too (`ufixed`'s
/// product), so it is read as wide as the shift's amount, as a shift of words
/// reads its operand.
pub(super) fn packed_shift_operand_layout(
    design: &Design,
    target: &SourceLayout,
    (operand, amount): (ProcessValueId, ProcessValueId),
) -> Option<SourceLayout> {
    let layout = packed_arithmetic_operand_layout(design, target, operand)?;
    let value = design.process_ir.values.get(operand.0 as usize)?;
    let (width, _) = packed_logic_layout(design, target)?;
    let number = matches!(
        &value.kind,
        ProcessValueKind::Binary { operation, .. } if packed_arithmetic(operation)
    );
    let amount = design.process_ir.values.get(amount.0 as usize)?;
    let word = number.then_some(amount.bit_width).flatten();
    match value.bit_width.max(word) {
        Some(whole) if layout == *target && whole > width => {
            packed_resize_operand_layout(target, whole, value.span)
        }
        _ => Some(layout),
    }
}

/// A bitwise `and`/`or`/`xor`/`not` keeps its operands' shape, so a node of
/// one without a layout has a leaf operand's. Falling back to the consumer's
/// instead checked `a` in `0 - (a and b)` at the wrong width, and a signed
/// division by `a and b` failed to lower.
fn bitwise_operand_layout(design: &Design, operand: ProcessValueId) -> Option<&SourceLayout> {
    match &design.process_ir.values.get(operand.0 as usize)?.kind {
        ProcessValueKind::Binary {
            operation: ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor,
            left,
            right,
        } => [*left, *right].into_iter().find_map(|side| {
            process_value_layout(design, side).or_else(|| bitwise_operand_layout(design, side))
        }),
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Not,
            operand,
        } => process_value_layout(design, *operand)
            .or_else(|| bitwise_operand_layout(design, *operand)),
        _ => None,
    }
}

/// Metadata regions are those of the elements at the same offsets.
/// Non-packed fields are padding: scalar enums already store discriminants in
/// the value frame. Allocate a plane only when a recursive packed leaf needs it.
pub(super) fn layout_has_packed_metadata(design: &Design, layout: &SourceLayout) -> bool {
    match &layout.kind {
        // A plain array keeps only elements of one bit, which have no unknowns.
        LayoutKind::Packed { family, .. } => {
            !family.is_empty() && packed_logic_layout(design, layout).is_some()
        }
        // A runtime array is a handle; its elements come from a binary file
        // and are always two-valued, so they carry no companion plane.
        LayoutKind::Array { range: None, .. } if runtime_handle_layout(Some(layout)).is_some() => {
            false
        }
        LayoutKind::Array { element, .. } => layout_has_packed_metadata(design, element),
        LayoutKind::Struct { fields, .. } => fields
            .iter()
            .any(|field| layout_has_packed_metadata(design, &field.layout)),
        LayoutKind::Scalar { .. } | LayoutKind::Opaque { .. } => false,
    }
}

pub(super) fn layout_meta_width(design: &Design, layout: &SourceLayout) -> Option<u32> {
    layout_has_packed_metadata(design, layout).then(|| companion_width(layout_width(layout)?))?
}

/// Initialization CFGs own all explicit initializer writes for their root.
/// The retained storage initializer is metadata, not a second execution path.
pub(super) fn storage_initialized_by_cfg(design: &Design, storage: ProcessStorageId) -> bool {
    let Some(storage) = design.process_ir.storages.get(storage.0 as usize) else {
        return false;
    };
    design.process_ir.processes.iter().any(|process| {
        process.owner == storage.owner
            && matches!(process.activation, ProcessActivation::Initialization)
    })
}

pub(super) fn storage_meta_width(design: &Design, storage: ProcessStorageId) -> Option<u32> {
    let storage = design.process_ir.storages.get(storage.0 as usize)?;
    let layout = storage.layout.as_ref().or_else(|| {
        storage
            .ty
            .as_ref()
            .and_then(|ty| layout_for_type(design, ty))
    })?;
    layout_meta_width(design, layout)
}

pub(super) fn local_meta_width(
    design: &Design,
    process: ProcessId,
    local: ProcessLocalId,
) -> Option<u32> {
    let local = design
        .process_ir
        .processes
        .get(process.0 as usize)?
        .locals
        .get(local.0 as usize)?;
    // Only known elements are ever written to it.
    if local.known {
        return None;
    }
    let layout = local
        .layout
        .as_ref()
        .or_else(|| local.ty.as_ref().and_then(|ty| layout_for_type(design, ty)))?;
    layout_meta_width(design, layout)
}

pub(super) fn layout_default(design: &Design, layout: Option<&siox::ir::SourceLayout>) -> u64 {
    let Some(layout) = layout else { return 0 };
    // A ranged number starts in its range.
    if let LayoutKind::Scalar {
        width,
        value_range: Some(range),
        ..
    } = &layout.kind
    {
        if let Some(start) = siox::ir::range_start(*range, *width) {
            return start;
        }
    }
    let key = match &layout.kind {
        LayoutKind::Scalar {
            nominal: Some(name),
            ..
        } => Some(name.as_str()),
        LayoutKind::Scalar {
            domain: siox::ir::ScalarDomain::Enum(name),
            ..
        }
        | LayoutKind::Packed { family: name, .. } => Some(name.as_str()),
        _ => None,
    };
    key.and_then(|key| design.new_defaults.get(key).copied())
        .unwrap_or(0)
}

pub(super) fn storage_default(design: &Design, storage: ProcessStorageId) -> u64 {
    layout_default(
        design,
        design
            .process_ir
            .storages
            .get(storage.0 as usize)
            .and_then(|storage| storage.layout.as_ref()),
    )
}

pub(super) fn local_default(
    design: &Design,
    process: siox::ir::ProcessId,
    local: ProcessLocalId,
) -> u64 {
    layout_default(
        design,
        design
            .process_ir
            .processes
            .get(process.0 as usize)
            .and_then(|process| process.locals.get(local.0 as usize))
            .and_then(|local| local.layout.as_ref()),
    )
}

/// `value`, the bits of `storage`, with the codes of the vector `signal`
/// observes put where the leaf `projection` keeps them, when it is one in an
/// element of an array of vectors or structs. A signal with no companion
/// holds known values only.
#[allow(clippy::too_many_arguments)]
pub(super) fn observe_stored_codes<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
    projection: &str,
    signal: SignalId,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let Some(leaf) = stored_binding_leaf(design, storage, projection) else {
        return Some(value);
    };
    let Some(codes) = leaf.codes else {
        return Some(value);
    };
    let observed = match design.meta_of.get(&signal.0) {
        Some(&companion) => signal_value(
            context,
            module,
            builder,
            design,
            &[SignalId(companion)],
            ProcessSignalState::Current,
            codes,
        )?,
        None => context
            .custom_width_int_type(std::num::NonZeroU32::new(codes)?)
            .ok()?
            .const_zero(),
    };
    insert_region(builder, value, observed, leaf.offset + leaf.value, codes)
}

/// Stage the codes the leaf `projection` of `storage` keeps in `value`, the
/// storage's bits, on the companion of the vector `signal` it drives, when it
/// is one in an element of an array of vectors or structs.
pub(super) fn drive_stored_codes<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
    projection: &str,
    signal: SignalId,
    value: IntValue<'ctx>,
) -> Option<()> {
    let Some(leaf) = stored_binding_leaf(design, storage, projection) else {
        return Some(());
    };
    let (Some(codes), Some(&companion)) = (leaf.codes, design.meta_of.get(&signal.0)) else {
        return Some(());
    };
    let staged = extract_region(builder, value, leaf.offset + leaf.value, codes)?;
    stage_signal(module, builder, SignalId(companion), staged)
}
