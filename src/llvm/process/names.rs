//! Names of the emitted state globals, loop shapes, and storage widths.

use super::*;

pub(super) fn local_state_name(process: siox::ir::ProcessId, local: ProcessLocalId) -> String {
    format!("sx.process.local.{}.{}", process.0, local.0)
}

pub(super) fn storage_state_name(storage: ProcessStorageId) -> String {
    format!("sx.process.storage.{}", storage.0)
}

pub(super) fn storage_old_name(storage: ProcessStorageId) -> String {
    format!("sx.process.storage.old.{}", storage.0)
}

/// The value of a storage that is a signal, as the processes see it: what
/// the last commit left. `storage_state_name` is then what they write.
pub(super) fn storage_seen_name(storage: ProcessStorageId) -> String {
    format!("sx.process.storage.seen.{}", storage.0)
}

pub(super) fn storage_meta_seen_name(storage: ProcessStorageId) -> String {
    format!("sx.process.storage.meta.seen.{}", storage.0)
}

/// Where a process reads `storage`: its seen value where it is a signal,
/// see [`signal_storages`].
pub(super) fn storage_read_name(module: &Module<'_>, storage: ProcessStorageId) -> String {
    let seen = storage_seen_name(storage);
    match module.get_global(&seen) {
        Some(_) => seen,
        None => storage_state_name(storage),
    }
}

pub(super) fn storage_meta_read_name(module: &Module<'_>, storage: ProcessStorageId) -> String {
    let seen = storage_meta_seen_name(storage);
    match module.get_global(&seen) {
        Some(_) => seen,
        None => storage_meta_name(storage),
    }
}

pub(super) fn storage_meta_name(storage: ProcessStorageId) -> String {
    format!("sx.process.storage.meta.{}", storage.0)
}

pub(super) fn storage_meta_old_name(storage: ProcessStorageId) -> String {
    format!("sx.process.storage.meta.old.{}", storage.0)
}

pub(super) fn local_meta_name(process: ProcessId, local: ProcessLocalId) -> String {
    format!("sx.process.local.meta.{}.{}", process.0, local.0)
}

pub(super) fn loop_active_name(process: ProcessId, block: siox::ir::ProcessBlockId) -> String {
    format!("sx.process.loop.active.{}.{}", process.0, block.0)
}

pub(super) fn loop_cursor_name(process: ProcessId, block: siox::ir::ProcessBlockId) -> String {
    format!("sx.process.loop.cursor.{}.{}", process.0, block.0)
}

pub(super) fn loop_end_name(process: ProcessId, block: siox::ir::ProcessBlockId) -> String {
    format!("sx.process.loop.end.{}.{}", process.0, block.0)
}

pub(super) fn loop_iterable_name(process: ProcessId, block: siox::ir::ProcessBlockId) -> String {
    format!("sx.process.loop.iterable.{}.{}", process.0, block.0)
}

pub(super) fn loop_iterable_meta_name(
    process: ProcessId,
    block: siox::ir::ProcessBlockId,
) -> String {
    format!("sx.process.loop.iterable.meta.{}.{}", process.0, block.0)
}

pub(super) fn range_loop_bounds(
    design: &Design,
    iterable: ProcessValueId,
) -> Option<(ProcessValueId, ProcessValueId)> {
    match &design.process_ir.values.get(iterable.0 as usize)?.kind {
        ProcessValueKind::Range {
            left: Some(left),
            right: Some(right),
        } => Some((*left, *right)),
        _ => None,
    }
}

/// The array a loop walks, element by element.
pub(super) struct ArrayLoop<'a> {
    pub(super) layout: &'a SourceLayout,
    pub(super) element_width: u32,
    pub(super) length: u32,
    /// The first element is the highest, as elements in one register are.
    pub(super) first_is_highest: bool,
}

pub(super) fn array_loop_shape(design: &Design, iterable: ProcessValueId) -> Option<ArrayLoop<'_>> {
    let layout = process_value_layout(design, iterable)?;
    let (range, element_width, first_is_highest) = match &layout.kind {
        LayoutKind::Array {
            range: Some(range),
            element,
        } => (range, layout_width(element)?, false),
        LayoutKind::Packed {
            range: Some(range),
            field,
            family,
            ..
        } if family.is_empty() => (range, *field, true),
        _ => return None,
    };
    let length = u32::try_from(range.len()?).ok()?;
    (length != 0).then_some(ArrayLoop {
        layout,
        element_width,
        length,
        first_is_highest,
    })
}

/// In a process frame an unranged array is a runtime-owned handle: 64 bits
/// (`SourceLayout::field_width`).
pub(super) fn layout_width(layout: &siox::ir::SourceLayout) -> Option<u32> {
    layout.field_width()
}

/// Dynamic UTF-8 strings cross the fixed runtime ABI as opaque handles. Their
/// source type remains the unconstrained `[Char]` array, so its semantic bit
/// width is deliberately zero; only Process-frame storage uses this ABI width.
pub(super) fn runtime_handle_width(ty: Option<&siox::types::Ty>) -> Option<u32> {
    matches!(
        ty,
        Some(siox::types::Ty::Array {
            elem,
            len: 0,
            family: None,
            ..
        }) if matches!(elem.as_ref(), siox::types::Ty::Char)
    )
    .then_some(64)
}

pub(super) fn runtime_handle_layout(layout: Option<&SourceLayout>) -> Option<u32> {
    runtime_handle_element_width(layout).map(|_| 64)
}

/// The element width of a runtime-owned string (32-bit code points) or array
/// (packed elements up to 64 bits) held as a handle.
pub(super) fn runtime_handle_element_width(layout: Option<&SourceLayout>) -> Option<u32> {
    let Some(LayoutKind::Array {
        range: None,
        element,
    }) = layout.map(|layout| &layout.kind)
    else {
        return None;
    };
    if matches!(
        element.kind,
        LayoutKind::Scalar {
            domain: siox::ir::ScalarDomain::Character,
            ..
        }
    ) {
        return Some(32);
    }
    // An element that is a runtime array itself is its handle.
    if runtime_handle_element_width(Some(element)).is_some() {
        return Some(64);
    }
    element.packed_width().filter(|width| *width > 0)
}

pub(super) fn initializer_can_raise_host_error(
    design: &Design,
    initializer: ProcessValueId,
) -> bool {
    matches!(
        design
            .process_ir
            .values
            .get(initializer.0 as usize)
            .map(|value| &value.kind),
        Some(ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::ReadUtf8
                | ProcessHostValueOp::ReadArray
                | ProcessHostValueOp::ArrayCopy
                | ProcessHostValueOp::ArraySlice
                | ProcessHostValueOp::ArrayRelabel
                | ProcessHostValueOp::ArrayWalk
                | ProcessHostValueOp::ArrayPush
                | ProcessHostValueOp::ArrayResize
                | ProcessHostValueOp::ReadSymbols
                | ProcessHostValueOp::ArrayFrom
                | ProcessHostValueOp::StringFrom
                | ProcessHostValueOp::ArrayText
                | ProcessHostValueOp::ReadUtf8Fixed
                | ProcessHostValueOp::ReadBinary,
            ..
        })
    )
}

pub(super) fn dynamic_string_value(design: &Design, value: ProcessValueId) -> bool {
    design
        .process_ir
        .values
        .get(value.0 as usize)
        .is_some_and(|value| value.bit_width == Some(64))
        && runtime_handle_layout(process_value_layout(design, value)) == Some(64)
}

pub(super) fn local_width(
    design: &Design,
    process: siox::ir::ProcessId,
    local: ProcessLocalId,
) -> Option<u32> {
    let local = design
        .process_ir
        .processes
        .get(process.0 as usize)?
        .locals
        .get(local.0 as usize)?;
    local
        .layout
        .as_ref()
        .and_then(layout_width)
        .or_else(|| {
            local
                .ty
                .as_ref()
                .and_then(siox::types::Ty::bit_width)
                .filter(|width| *width != 0)
        })
        .or_else(|| runtime_handle_width(local.ty.as_ref()))
        .or_else(|| runtime_handle_layout(local.layout.as_ref()))
        .or_else(|| {
            design.process_ir.values.iter().find_map(|value| {
                matches!(
                    value.kind,
                    ProcessValueKind::Local {
                        process: owner,
                        local: id,
                    } if owner == process && id == local.id
                )
                .then_some(value.bit_width)
                .flatten()
            })
        })
        // One that nothing reads, a call's result that is dropped, is what
        // it is declared with.
        .or_else(|| {
            let process = design.process_ir.processes.get(process.0 as usize)?;
            (process.blocks.iter())
                .flat_map(|block| &block.instructions)
                .find_map(|instruction| match instruction {
                    ProcessInstruction::Declare {
                        local: declared,
                        initializer: Some(value),
                        ..
                    } if *declared == local.id => {
                        design.process_ir.values.get(value.0 as usize)?.bit_width
                    }
                    _ => None,
                })
        })
        .filter(|width| *width != 0 && *width <= super::super::emit::LLVM_MAX_INT_BITS)
}

pub(super) fn storage_width(design: &Design, storage: ProcessStorageId) -> Option<u32> {
    let storage = design.process_ir.storages.get(storage.0 as usize)?;
    storage
        .layout
        .as_ref()
        .and_then(layout_width)
        .or_else(|| {
            storage
                .ty
                .as_ref()
                .and_then(siox::types::Ty::bit_width)
                .filter(|width| *width != 0)
        })
        .or_else(|| runtime_handle_width(storage.ty.as_ref()))
        .or_else(|| runtime_handle_layout(storage.layout.as_ref()))
        .or_else(|| {
            design.process_ir.values.iter().find_map(|value| {
                matches!(value.kind, ProcessValueKind::Storage(id) if id == storage.id)
                    .then_some(value.bit_width)
                    .flatten()
            })
        })
        .filter(|width| *width != 0 && *width <= super::super::emit::LLVM_MAX_INT_BITS)
}
