//! The drivers a test's processes have of a name the test declares.
//!
//! Where a name has more than one source, hardware lowering made it a net
//! with a signal for each process that drives it
//! ([`crate::ir::TestDriver`]). A process of the test names the net; here its
//! writes of it go to the signal of its own driver instead, as a hardware
//! process's go to its contribution.

use super::*;
use crate::ir::TestWriter;

/// Let every write of `process`, which is `writer` of the test at
/// `root_path`, to a net of the test go to its driver of it.
pub(super) fn redirect(
    process: &mut ProcessCfg,
    writer: TestWriter,
    root_path: &str,
    design: &Design,
    ir: &mut ProcessIr,
) {
    let drivers: Vec<(SignalId, SignalId)> = (design.test_drivers.iter())
        .filter(|driver| driver.test == root_path && driver.writer == writer)
        .map(|driver| (driver.net, driver.signal))
        .collect();
    if drivers.is_empty() {
        return;
    }
    for block in &mut process.blocks {
        for instruction in &mut block.instructions {
            let (ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. }) = instruction
            else {
                continue;
            };
            if let Some(driven) = driven_place(*target, &drivers, ir) {
                *target = driven;
            }
        }
    }
}

/// `place` with each signal that `drivers` names as its driver, or `None`
/// where it is of none.
fn driven_place(
    place: ProcessValueId,
    drivers: &[(SignalId, SignalId)],
    ir: &mut ProcessIr,
) -> Option<ProcessValueId> {
    let written = ir.values[place.0 as usize].clone();
    let mut kind = written.kind.clone();
    match &mut kind {
        ProcessValueKind::Signal { signals, .. } => {
            let mut named = false;
            for signal in signals {
                if let Some((_, driver)) = drivers.iter().find(|(net, _)| net == signal) {
                    (*signal, named) = (*driver, true);
                }
            }
            named.then_some(())?;
        }
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Index { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => *base = driven_place(*base, drivers, ir)?,
        ProcessValueKind::Concat(parts) => {
            let driven: Vec<_> = (parts.iter())
                .map(|part| driven_place(*part, drivers, ir))
                .collect();
            driven.iter().flatten().next()?;
            for (part, driven) in parts.iter_mut().zip(driven) {
                *part = driven.unwrap_or(*part);
            }
        }
        _ => return None,
    }
    let id = ProcessValueId(ir.values.len() as u32);
    let layout = ir.value_layouts.get(place.0 as usize).cloned();
    ir.values.push(ProcessValue { kind, ..written });
    if let Some(layout) = layout {
        ir.value_layouts.resize(id.0 as usize, None);
        ir.value_layouts.push(layout);
    }
    Some(id)
}
