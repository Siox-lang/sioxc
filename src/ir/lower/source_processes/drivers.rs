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
        .filter_map(|driver| {
            let net = design
                .testbench_nets
                .get(&format!("{root_path}.{}", driver.name))?;
            Some((*net, driver.signal))
        })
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
            let written = &ir.values[target.0 as usize];
            let ProcessValueKind::Signal { signals, state } = &written.kind else {
                continue;
            };
            let driver = match signals.as_slice() {
                [net] => drivers.iter().find(|(driven, _)| driven == net),
                _ => None,
            };
            let Some((_, driver)) = driver else {
                continue;
            };
            let id = ProcessValueId(ir.values.len() as u32);
            let value = ProcessValue {
                kind: ProcessValueKind::Signal {
                    signals: vec![*driver],
                    state: *state,
                },
                ..written.clone()
            };
            let layout = ir.value_layouts.get(target.0 as usize).cloned();
            ir.values.push(value);
            if let Some(layout) = layout {
                ir.value_layouts.resize(id.0 as usize, None);
                ir.value_layouts.push(layout);
            }
            *target = id;
        }
    }
}
