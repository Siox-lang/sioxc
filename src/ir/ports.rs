//! A port connected to a signal is that signal.
//!
//! In VHDL a port map adds no delta cycle: a port and the signal it is
//! connected to change together. Lowering connects them with a process that
//! copies one to the other, which the lints and the metavalue analysis read.
//! Simulated as written, a clock would reach a register one delta later for
//! each port it passes, after the data that another path brought there.
//!
//! So once the processes are complete, a signal that nothing writes but such
//! a copy of another whole signal becomes that signal: every process reads
//! and is woken by the one that is written, and the copy is gone. Its name
//! stays, for waveforms, debuggers and the design ABI, which find its value
//! where [`Design::stored`] says.
//!
//! A connection that converts, selects a part or computes keeps its process,
//! as does a port whose own range must be checked.

use std::collections::{HashMap, HashSet};

use super::{
    Design, LayoutDirection, ProcessAssignment, ProcessCfg, ProcessId, ProcessInstruction,
    ProcessIr, ProcessRegion, ProcessSensitivity, ProcessSignalState, ProcessTerminator,
    ProcessValueId, ProcessValueKind, SignalId,
};

impl Design {
    /// The signal that holds the value of `signal`: itself, or the one it is
    /// connected to.
    pub fn stored(&self, signal: SignalId) -> SignalId {
        SignalId(self.connected.get(&signal.0).copied().unwrap_or(signal.0))
    }
}

/// Make each signal that only a port connection writes the signal it is
/// connected to.
pub(crate) fn share_connected_signals(design: &mut Design) {
    let mut writes = vec![0u32; design.signals.len()];
    // What a hardware item writes is known by the signal: the place
    // `cells[k].value` names every signal of every cell.
    for item in &design.procedural_items {
        for signal in item.writes.iter().chain(&item.registers) {
            writes[signal.0 as usize] += 1;
        }
        for (_, contribution) in &item.contributions {
            writes[contribution.0 as usize] += 1;
        }
    }
    let items: HashSet<_> = (design.procedural_items.iter())
        .map(|item| item.span)
        .collect();
    for process in &design.process_ir.processes {
        if process.region == ProcessRegion::Procedural && items.contains(&process.span) {
            continue;
        }
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            if let ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. } = instruction
            {
                count_written(&design.process_ir, *target, &mut writes);
            }
        }
    }
    for binding in (design.process_ir.storages.iter()).flat_map(|storage| &storage.bindings) {
        if binding.direction != LayoutDirection::Out {
            writes[binding.signal.0 as usize] += 1;
        }
    }

    // Each process that is a connection, with what it copies: `(to, from)`.
    let mut connections: HashMap<usize, Vec<(u32, u32)>> = HashMap::new();
    for (index, process) in design.process_ir.processes.iter().enumerate() {
        let copies = copies(process, &design.process_ir).filter(|copies| {
            (copies.iter()).all(|&(to, from)| writes[to as usize] == 1 && alike(design, to, from))
        });
        if let Some(copies) = copies {
            connections.insert(index, copies);
        }
    }

    let owners: HashMap<u32, u32> = (design.meta_of.iter())
        .map(|(&signal, &companion)| (companion, signal))
        .collect();
    // An `inout` port shares its net from the start; its own signal is unused.
    let mut nets = std::mem::take(&mut design.connected);
    nets.retain(|&port, net| alike(design, port, *net));
    let mut connected = loop {
        let copies: HashMap<u32, u32> = connections.values().flatten().copied().collect();
        // A vector and its companion of codes are shared together or not.
        let together = |&(to, from): &(u32, u32)| {
            let companions = (design.meta_of.get(&to), design.meta_of.get(&from));
            let companion = match companions {
                (None, None) => true,
                (Some(to), Some(from)) => copies.get(to) == Some(from),
                _ => false,
            };
            let owner = match (owners.get(&to), owners.get(&from)) {
                (None, _) => true,
                (Some(to), Some(from)) => copies.get(to) == Some(from),
                (Some(_), None) => false,
            };
            companion && owner && source(&copies, to).is_some()
        };
        let before = connections.len();
        connections.retain(|_, copies| copies.iter().all(together));
        if connections.len() == before {
            break (copies.keys())
                .filter_map(|&to| Some((to, source(&copies, to)?)))
                .collect::<HashMap<u32, u32>>();
        }
    };
    for (port, net) in nets {
        let net = connected.get(&net).copied().unwrap_or(net);
        connected.insert(port, net);
    }
    design.connected = connected;
    if design.connected.is_empty() {
        return;
    }
    let gone: HashSet<usize> = connections.into_keys().collect();
    redirect(design);
    remove_processes(&mut design.process_ir, &gone);
}

/// The signal at the end of the connections from `signal`, or `None` where
/// they come back to it.
fn source(copies: &HashMap<u32, u32>, signal: u32) -> Option<u32> {
    let mut at = signal;
    for _ in 0..=copies.len() {
        match copies.get(&at) {
            Some(&from) => at = from,
            None => return Some(at),
        }
    }
    None
}

/// Count a write of each signal the place `target` names.
fn count_written(ir: &ProcessIr, target: ProcessValueId, writes: &mut [u32]) {
    match &ir.values[target.0 as usize].kind {
        ProcessValueKind::Signal { signals, .. } => {
            for signal in signals {
                writes[signal.0 as usize] += 1;
            }
        }
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Index { base, .. }
        | ProcessValueKind::BitSlice { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => count_written(ir, *base, writes),
        ProcessValueKind::Concat(parts) => {
            for part in parts {
                count_written(ir, *part, writes);
            }
        }
        _ => {}
    }
}

/// What `process` copies, `(to, from)`, if it does nothing else than copy
/// whole signals.
fn copies(process: &ProcessCfg, ir: &ProcessIr) -> Option<Vec<(u32, u32)>> {
    let [block] = process.blocks.as_slice() else {
        return None;
    };
    if process.region != ProcessRegion::Combinational
        || !matches!(
            block.terminator,
            ProcessTerminator::Return { value: None, .. }
        )
    {
        return None;
    }
    let whole = |value: ProcessValueId| match &ir.values[value.0 as usize].kind {
        ProcessValueKind::Signal {
            signals,
            state: ProcessSignalState::Current,
        } => match signals.as_slice() {
            [signal] => Some(signal.0),
            _ => None,
        },
        _ => None,
    };
    let copies = (block.instructions.iter())
        .map(|instruction| match instruction {
            ProcessInstruction::Assign {
                semantics: ProcessAssignment::StagedSignal,
                target,
                value,
                ..
            } => Some((whole(*target)?, whole(*value)?)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (!copies.is_empty()).then_some(copies)
}

/// Whether the value of `from` is one of `to` as it is stored, with nothing
/// to check where it arrives.
fn alike(design: &Design, to: u32, from: u32) -> bool {
    let (left, right) = (&design.signals[to as usize], &design.signals[from as usize]);
    left.width == right.width
        && left.real == right.real
        && left.integer == right.integer
        && left.char == right.char
        && left.enum_type == right.enum_type
        && (left.range.is_none() || left.range == right.range)
        && design.array_element_enums.get(&to) == design.array_element_enums.get(&from)
}

/// Name the signal that is written wherever one connected to it is named.
fn redirect(design: &mut Design) {
    let connected = &design.connected;
    let stored = |signal: &mut SignalId| {
        let from = connected.get(&signal.0).copied();
        *signal = SignalId(from.unwrap_or(signal.0));
        from.is_some()
    };
    let ir = &mut design.process_ir;
    ir.value_layouts.resize(ir.values.len(), None);
    for (value, layout) in ir.values.iter_mut().zip(&mut ir.value_layouts) {
        let ProcessValueKind::Signal { signals, .. } = &mut value.kind else {
            continue;
        };
        // A port's elements keep the labels the port gives them.
        if let ([signal], None) = (signals.as_slice(), &layout) {
            if connected.contains_key(&signal.0) {
                let path = &design.signals[signal.0 as usize].path;
                *layout = design.source_layouts.get(path).cloned();
            }
        }
        for signal in signals {
            stored(signal);
        }
    }
    for process in &mut ir.processes {
        let super::ProcessActivation::Reactive { sensitivity } = &mut process.activation else {
            continue;
        };
        let mut moved = false;
        for entry in sensitivity.iter_mut() {
            if let ProcessSensitivity::Signal(signal) = entry {
                moved |= stored(signal);
            }
        }
        if moved {
            let mut seen = Vec::with_capacity(sensitivity.len());
            sensitivity.retain(|entry| {
                let new = !seen.contains(entry);
                if new {
                    seen.push(*entry);
                }
                new
            });
        }
    }
    for binding in (ir.storages.iter_mut()).flat_map(|storage| &mut storage.bindings) {
        stored(&mut binding.signal);
    }
    for net in design.testbench_nets.values_mut() {
        stored(net);
    }
}

/// Drop the processes at `gone`; the others close the gaps.
pub(crate) fn remove_processes(ir: &mut ProcessIr, gone: &HashSet<usize>) {
    let mut moved: Vec<Option<ProcessId>> = Vec::with_capacity(ir.processes.len());
    let mut next = 0;
    for index in 0..ir.processes.len() {
        let stays = !gone.contains(&index);
        moved.push(stays.then_some(ProcessId(next)));
        next += u32::from(stays);
    }
    let mut index = 0;
    ir.processes.retain_mut(|process| {
        let id = moved[index];
        index += 1;
        process.id = id.unwrap_or(process.id);
        id.is_some()
    });
    for value in &mut ir.values {
        if let ProcessValueKind::Local { process, .. }
        | ProcessValueKind::BodyCall { body: process, .. } = &mut value.kind
        {
            if let Some(Some(id)) = moved.get(process.0 as usize) {
                *process = *id;
            }
        }
    }
    for test in &mut ir.tests {
        test.processes = (test.processes.iter())
            .filter_map(|process| moved[process.0 as usize])
            .collect();
    }
}
