//! Which changes wake a process: those of what it reads.
//!
//! A reactive process reads the same whenever it runs, so what it is
//! sensitive to is a list of its own. What it reads only under an event, as
//! `d` of `if clk.rising() { q = d; }`, is sampled when that event occurs and
//! wakes nothing: the process is VHDL's `process (clk)`. A process waiting for
//! a condition is sensitive to what that condition reads, as VHDL's
//! `wait until` is.

use std::collections::HashMap;

use super::process::{
    process_value_dependencies, successors, ProcessBlock, ProcessBlockId, ProcessCfg,
    ProcessInstruction, ProcessIr, ProcessNumber, ProcessSensitivity, ProcessSignalState,
    ProcessTerminator, ProcessValueId, ProcessValueKind,
};
use super::SignalId;

/// Every signal and every storage of a test that `blocks` read: the values
/// their instructions and branches use, written places aside. `companions`
/// has the companion of each signal that keeps metavalues in one.
pub(crate) fn of_blocks<'a>(
    blocks: impl IntoIterator<Item = &'a ProcessBlock>,
    ir: &ProcessIr,
    companions: &HashMap<u32, u32>,
) -> Vec<ProcessSensitivity> {
    let blocks: Vec<&ProcessBlock> = blocks.into_iter().collect();
    of_values(block_reads(outside_events(&blocks, ir), ir), ir, companions)
}

/// The blocks of a process that run without an event: those reached from the
/// first one other than through a branch taken only under one. All of them
/// where the process suspends, and so does not start at its first block.
fn outside_events<'a>(blocks: &[&'a ProcessBlock], ir: &ProcessIr) -> Vec<&'a ProcessBlock> {
    let numbered = (blocks.iter().enumerate()).all(|(index, block)| block.id.0 as usize == index);
    let suspends =
        (blocks.iter()).any(|block| matches!(block.terminator, ProcessTerminator::Suspend { .. }));
    if !numbered || suspends {
        return blocks.to_vec();
    }
    let mut reached = vec![false; blocks.len()];
    let mut pending = vec![ProcessBlockId(0)];
    while let Some(block) = pending.pop() {
        let Some(seen) = reached.get_mut(block.0 as usize) else {
            return blocks.to_vec();
        };
        if std::mem::replace(seen, true) {
            continue;
        }
        match &blocks[block.0 as usize].terminator {
            ProcessTerminator::Branch {
                condition,
                else_block,
                ..
            } if needs_event(*condition, ir) => pending.push(*else_block),
            terminator => pending.extend(successors(terminator)),
        }
    }
    (blocks.iter().zip(reached))
        .filter(|(_, reached)| *reached)
        .map(|(block, _)| *block)
        .collect()
}

/// Whether `condition` holds only in a delta cycle in which something it
/// reads changed: `clk::event and clk == '1'`, and so `clk.rising()`.
fn needs_event(condition: ProcessValueId, ir: &ProcessIr) -> bool {
    let Some(value) = ir.values.get(condition.0 as usize) else {
        return false;
    };
    match &value.kind {
        ProcessValueKind::Signal {
            state: ProcessSignalState::Event,
            ..
        }
        | ProcessValueKind::StorageState {
            state: ProcessSignalState::Event,
            ..
        } => true,
        ProcessValueKind::InlineCall { operand, .. } => needs_event(*operand, ir),
        // `a and b` is `if a { b } else { false }`, `a or b` is
        // `if a { true } else { b }`.
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            (never(*then_value, ir) || needs_event(*condition, ir) || needs_event(*then_value, ir))
                && (never(*else_value, ir) || needs_event(*else_value, ir))
        }
        _ => false,
    }
}

/// Whether `value` is the constant `false`.
fn never(value: ProcessValueId, ir: &ProcessIr) -> bool {
    matches!(
        ir.values.get(value.0 as usize).map(|value| &value.kind),
        Some(ProcessValueKind::Number(ProcessNumber::Integer(words)))
            if words.iter().all(|word| *word == 0)
    )
}

/// What the condition tested from `check` on reads, up to the next
/// suspension. `None` where it calls the host or C, whose answer may change
/// with anything: it is tested again after every change.
// Only the LLVM backend lists them.
#[cfg_attr(not(feature = "llvm"), allow(dead_code))]
pub(crate) fn of_condition(
    process: &ProcessCfg,
    check: ProcessBlockId,
    ir: &ProcessIr,
    companions: &HashMap<u32, u32>,
) -> Option<Vec<ProcessSensitivity>> {
    let mut tested = vec![false; process.blocks.len()];
    let mut pending = vec![check];
    while let Some(block) = pending.pop() {
        if std::mem::replace(tested.get_mut(block.0 as usize)?, true) {
            continue;
        }
        let terminator = &process.blocks[block.0 as usize].terminator;
        if !matches!(terminator, ProcessTerminator::Suspend { .. }) {
            pending.extend(successors(terminator));
        }
    }
    let blocks = (process.blocks.iter().zip(&tested))
        .filter(|(block, tested)| {
            **tested && !matches!(block.terminator, ProcessTerminator::Suspend { .. })
        })
        .map(|(block, _)| block);
    let reads = block_reads(blocks, ir);
    let mut seen = std::collections::HashSet::new();
    let mut pending = reads.clone();
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        let kind = &ir.values.get(value.0 as usize)?.kind;
        if matches!(
            kind,
            ProcessValueKind::HostCall { .. }
                | ProcessValueKind::ForeignCall { .. }
                | ProcessValueKind::Call { .. }
        ) {
            return None;
        }
        pending.extend(process_value_dependencies(kind));
    }
    Some(of_values(reads, ir, companions))
}

/// The values `blocks` read directly.
pub(super) fn block_reads<'a>(
    blocks: impl IntoIterator<Item = &'a ProcessBlock>,
    ir: &ProcessIr,
) -> Vec<ProcessValueId> {
    let mut reads = Vec::new();
    for block in blocks {
        for instruction in &block.instructions {
            match instruction {
                ProcessInstruction::Declare {
                    initializer: Some(value),
                    ..
                } => reads.push(*value),
                ProcessInstruction::Assign { target, value, .. } => {
                    reads.push(*value);
                    place_reads(*target, ir, &mut reads);
                }
                ProcessInstruction::Schedule {
                    target,
                    value,
                    delay,
                    ..
                } => {
                    reads.extend([*value, *delay]);
                    place_reads(*target, ir, &mut reads);
                }
                ProcessInstruction::Runtime { arguments, .. } => reads.extend(arguments),
                ProcessInstruction::Declare { .. } => {}
            }
        }
        match &block.terminator {
            ProcessTerminator::Branch { condition, .. } => reads.push(*condition),
            ProcessTerminator::Match { scrutinee, .. } => reads.push(*scrutinee),
            ProcessTerminator::For { iterable, .. } => reads.push(*iterable),
            ProcessTerminator::Suspend { arguments, .. } => reads.extend(arguments),
            ProcessTerminator::Return {
                value: Some(value), ..
            } => reads.push(*value),
            _ => {}
        }
    }
    reads
}

/// What selects the place a write goes to is read: `addr` of `mem[addr]`.
fn place_reads(place: ProcessValueId, ir: &ProcessIr, reads: &mut Vec<ProcessValueId>) {
    match ir.values.get(place.0 as usize).map(|value| &value.kind) {
        Some(ProcessValueKind::Index { base, index }) => {
            reads.push(*index);
            place_reads(*base, ir, reads);
        }
        Some(ProcessValueKind::Field { base, .. }) => place_reads(*base, ir, reads),
        Some(ProcessValueKind::PackedSlice { base, .. }) => place_reads(*base, ir, reads),
        Some(ProcessValueKind::Concat(parts)) => {
            for part in parts {
                place_reads(*part, ir, reads);
            }
        }
        _ => {}
    }
}

fn of_values(
    values: Vec<ProcessValueId>,
    ir: &ProcessIr,
    companions: &HashMap<u32, u32>,
) -> Vec<ProcessSensitivity> {
    let mut sensitivity: Vec<_> = (ir.storage_reads(&values).into_iter())
        .map(ProcessSensitivity::Storage)
        .collect();
    for value in values {
        for signal in ir.signal_reads(value).unwrap_or_default() {
            // An `X` that takes a `0`'s place changes the companion alone.
            let companion = companions.get(&signal.0).map(|&id| SignalId(id));
            for signal in std::iter::once(signal).chain(companion) {
                let signal = ProcessSensitivity::Signal(signal);
                if !sensitivity.contains(&signal) {
                    sensitivity.push(signal);
                }
            }
        }
    }
    sensitivity
}
