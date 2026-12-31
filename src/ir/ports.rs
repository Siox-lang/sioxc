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
//! where [`Design::stored`] says. `docs/proposals/signal-aliases.md` has what
//! else is to become one signal.
//!
//! A connection that converts, selects a part or computes keeps its process,
//! as does a port whose own range must be checked. See `wiring` for when
//! those run.

use std::collections::{HashMap, HashSet};

use crate::types::Ty;

use super::process::for_each_process_value_dependency;
use super::{
    Design, LayoutDirection, LayoutKind, ProcessActivation, ProcessCfg, ProcessId,
    ProcessInstruction, ProcessIr, ProcessRegion, ProcessRuntimeOp, ProcessSensitivity,
    ProcessSignalState, ProcessStorage, ProcessStorageId, ProcessValueId, ProcessValueKind,
    SignalId,
};

impl Design {
    /// The signal that holds the value of `signal`: itself, or the one it is
    /// connected to.
    pub fn stored(&self, signal: SignalId) -> SignalId {
        SignalId(self.connected.get(&signal.0).copied().unwrap_or(signal.0))
    }
}

/// Give each value that signals hold together, where a payload enum is or is
/// in it, its declared layout and that layout's width: the fields of the
/// variants share its bits, so it is narrower than its signals are together.
/// The declaration is found by their names, so before connected signals
/// take the names of others.
fn size_payload_enums(design: &mut Design) {
    let ir = &mut design.process_ir;
    ir.value_layouts.resize(ir.values.len(), None);
    for (value, layout) in ir.values.iter_mut().zip(&mut ir.value_layouts) {
        let ProcessValueKind::Signal { signals, state } = &value.kind else {
            continue;
        };
        if signals.len() < 2 || *state == ProcessSignalState::Event {
            continue;
        }
        if layout.is_none() {
            // Of a struct whose one field is an enum both hold these signals:
            // the one the value's type names, or else the innermost.
            let path = design.signals[signals[0].0 as usize].path.as_str();
            let mut declared = (path.rmatch_indices(['.', '[']))
                .filter_map(|(at, _)| design.source_layouts.get(&path[..at]))
                .filter(|layout| layout.leaf_count() == Some(signals.len() as u64))
                .filter(|layout| layout.holds_overlay());
            let innermost = declared.clone().next();
            let named = declared.find(|layout| match (&layout.kind, &value.ty) {
                (LayoutKind::Struct { owner, .. }, Some(Ty::Named(definition, _))) => {
                    owner.is_some_and(|(owner, _)| owner == *definition)
                }
                (LayoutKind::Array { .. }, Some(Ty::Array { .. })) => true,
                _ => false,
            });
            *layout = named.or(innermost).cloned();
        }
        if let Some(layout) = layout.as_ref().filter(|layout| layout.holds_overlay()) {
            value.bit_width = layout.packed_width();
        }
    }
}

/// Make each signal that only a port connection writes the signal it is
/// connected to.
pub(crate) fn share_connected_signals(design: &mut Design) {
    // First, so that a port on an element is one on a whole signal.
    super::bundles::split_wire_bundles(design);
    size_payload_enums(design);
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
        if items.contains(&process.span) {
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

    // A variable of a test that an output drives and that no process writes
    // only observes: the inputs it is connected to have the output's value
    // from the connection, and nothing for the variable to add.
    let observing = observed_inputs(design);
    for storage in &mut design.process_ir.storages {
        (storage.bindings).retain(|binding| {
            let observed = binding.direction == LayoutDirection::In
                && observing.contains(&(storage.id, binding.signal.0));
            if observed {
                writes[binding.signal.0 as usize] -= 1;
            }
            !observed
        });
    }

    // Each process that is a connection, with what it copies: `(to, from)`.
    // Their companions of codes are shared with them. Where only one side
    // has one, the other takes it: the copy would have carried the codes
    // across, and a companion of its own is only decided after this.
    let mut connections: HashMap<usize, Vec<(u32, u32)>> = HashMap::new();
    for (index, process) in design.process_ir.processes.iter().enumerate() {
        let shared = |&(to, from): &(u32, u32)| writes[to as usize] == 1 && alike(design, to, from);
        let copy = copy(process, &design.process_ir).filter(|copy| copy.iter().all(shared));
        if let Some(copy) = copy {
            connections.insert(index, copy);
        }
    }

    // The inputs one variable of a test drives are bound to it once.
    let bound = bound_together(design, &writes);
    let extra: HashSet<u32> = bound.iter().map(|&(to, _)| to).collect();
    for storage in &mut design.process_ir.storages {
        (storage.bindings).retain(|binding| !extra.contains(&binding.signal.0));
    }

    // An `inout` port shares its net from the start; its own signal is unused.
    let mut nets = std::mem::take(&mut design.connected);
    nets.retain(|&port, net| alike(design, port, *net));
    // A connection that comes back to itself stays a process, and with it
    // whatever it would have been the source of.
    let copies = loop {
        let mut copies: HashMap<u32, u32> = connections.values().flatten().copied().collect();
        copies.extend(bound.iter().copied());
        let before = connections.len();
        connections.retain(|_, copy| copy.iter().all(|(to, _)| source(&copies, *to).is_some()));
        if connections.len() == before {
            break copies;
        }
    };
    // In the order of the signals, so that every build shares alike.
    let mut shared: Vec<u32> = (connections.values().flatten().chain(&bound))
        .map(|&(to, _)| to)
        .collect();
    shared.sort_unstable();
    let mut connected = HashMap::new();
    let mut adopted: HashMap<u32, u32> = HashMap::new();
    for to in shared {
        let from = source(&copies, to).expect("a connection that comes back is not shared");
        connected.insert(to, from);
        match (
            design.meta_of.get(&to).copied(),
            design.meta_of.get(&from).copied(),
        ) {
            (Some(to), Some(from)) => drop(connected.insert(to, from)),
            // The source had no codes yet and the port did: the port's
            // companion is the source's from here on, and starts clean as the
            // source does.
            (Some(codes), None) => {
                let path = format!("{}$meta", design.signals[from as usize].path);
                let companion = &mut design.signals[codes as usize];
                (companion.path, companion.init) = (path, vec![0]);
                design.meta_of.insert(from, codes);
                adopted.insert(from, codes);
            }
            (None, _) => {}
        }
    }
    // What woke for such a source wakes for its codes too.
    for process in &mut design.process_ir.processes {
        let ProcessActivation::Reactive { sensitivity } = &mut process.activation else {
            continue;
        };
        let codes: Vec<ProcessSensitivity> = (sensitivity.iter())
            .filter_map(|entry| match entry {
                ProcessSensitivity::Signal(signal) => adopted.get(&signal.0).copied(),
                ProcessSensitivity::Storage(_) => None,
            })
            .map(|codes| ProcessSensitivity::Signal(SignalId(codes)))
            .collect();
        for entry in codes {
            if !sensitivity.contains(&entry) {
                sensitivity.push(entry);
            }
        }
    }
    for (port, net) in nets {
        let net = connected.get(&net).copied().unwrap_or(net);
        // A port that nothing assigns is the net's one source: the net is
        // stored in it, not it in the net.
        if net != port {
            connected.insert(port, net);
        }
    }
    design.connected = connected;
    if design.connected.is_empty() {
        return;
    }
    let gone: HashSet<usize> = connections.into_keys().collect();
    redirect(design);
    remove_processes(&mut design.process_ir, &gone);
}

/// The input ports a variable of a test is bound to beside an output that a
/// connection copies to them, where no process writes the variable: each with
/// the variable. A test that writes such a variable puts its value on the
/// inputs until the output next changes, so there the binding stays.
fn observed_inputs(design: &Design) -> HashSet<(ProcessStorageId, u32)> {
    let ir = &design.process_ir;
    let between = |storage: &&ProcessStorage| {
        let has =
            |direction| (storage.bindings.iter()).any(|binding| binding.direction == direction);
        has(LayoutDirection::In) && has(LayoutDirection::Out)
    };
    if !ir.storages.iter().any(|storage| between(&storage)) {
        return HashSet::new();
    }
    let written = written_storages(ir);
    let copied: HashSet<(u32, u32)> = (ir.processes.iter())
        .filter_map(|process| copy(process, ir))
        .flatten()
        .collect();
    let mut observed = HashSet::new();
    for storage in ir.storages.iter().filter(between) {
        if written.contains(&storage.id) {
            continue;
        }
        let of = |direction| {
            (storage.bindings.iter())
                .filter(move |binding| binding.direction == direction)
                .map(|binding| binding.signal.0)
        };
        for input in of(LayoutDirection::In) {
            if of(LayoutDirection::Out).any(|output| copied.contains(&(input, output))) {
                observed.insert((storage.id, input));
            }
        }
    }
    observed
}

/// The variables of tests that a process may write: one it assigns after the
/// declarations have given theirs a value, or that it hands to a call or to
/// the runtime, which may write an argument back.
fn written_storages(ir: &ProcessIr) -> HashSet<ProcessStorageId> {
    let mut roots: Vec<ProcessValueId> = Vec::new();
    for (id, value) in (0u32..).zip(&ir.values) {
        if matches!(
            value.kind,
            ProcessValueKind::InlineCall { .. }
                | ProcessValueKind::SharedCall { .. }
                | ProcessValueKind::Call { .. }
                | ProcessValueKind::BodyCall { .. }
                | ProcessValueKind::ForeignCall { .. }
        ) {
            roots.push(ProcessValueId(id));
        }
    }
    for process in &ir.processes {
        let declares = matches!(process.activation, ProcessActivation::Initialization);
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            match instruction {
                ProcessInstruction::Assign { target, .. }
                | ProcessInstruction::Schedule { target, .. } => {
                    if !declares {
                        roots.push(*target);
                    }
                }
                ProcessInstruction::Runtime {
                    operation:
                        ProcessRuntimeOp::Assert | ProcessRuntimeOp::Warn | ProcessRuntimeOp::Print,
                    ..
                }
                | ProcessInstruction::Declare { .. } => {}
                ProcessInstruction::Runtime { arguments, .. } => roots.extend(arguments),
            }
        }
    }
    // Whatever a root names, however deep: more than can be written, never
    // less.
    let mut written = HashSet::new();
    let mut seen: HashSet<ProcessValueId> = HashSet::new();
    while let Some(value) = roots.pop() {
        if !seen.insert(value) {
            continue;
        }
        let kind = &ir.values[value.0 as usize].kind;
        if let ProcessValueKind::Storage(storage) | ProcessValueKind::StorageState { storage, .. } =
            kind
        {
            written.insert(*storage);
        }
        for_each_process_value_dependency(kind, |child| roots.push(child));
    }
    written
}

/// The input ports that a variable of a test drives as it drives an earlier
/// one, each with that one: `(to, from)`. They get the same part of the
/// variable in the same write, have the same type and check, and nothing else
/// writes them, so they never differ.
fn bound_together(design: &Design, writes: &[u32]) -> Vec<(u32, u32)> {
    let coded = |signal: u32| design.meta_of.contains_key(&signal);
    let same = |one: u32, other: u32| {
        alike(design, one, other) && alike(design, other, one) && coded(one) == coded(other)
    };
    let mut together = Vec::new();
    for storage in &design.process_ir.storages {
        let mut firsts: HashMap<&str, Vec<u32>> = HashMap::new();
        for binding in &storage.bindings {
            let signal = binding.signal.0;
            if binding.direction != LayoutDirection::In || writes[signal as usize] != 1 {
                continue;
            }
            let firsts = firsts.entry(&binding.projection).or_default();
            match firsts.iter().find(|&&first| same(signal, first)) {
                Some(&first) => together.push((signal, first)),
                None => firsts.push(signal),
            }
        }
    }
    together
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
pub(super) fn count_written(ir: &ProcessIr, target: ProcessValueId, writes: &mut [u32]) {
    for_each_written(ir, target, &mut |signal| writes[signal as usize] += 1);
}

/// Call `each` with each signal the place `target` names.
pub(super) fn for_each_written(ir: &ProcessIr, target: ProcessValueId, each: &mut impl FnMut(u32)) {
    match &ir.values[target.0 as usize].kind {
        ProcessValueKind::Signal { signals, .. } => {
            signals.iter().for_each(|signal| each(signal.0));
        }
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Index { base, .. }
        | ProcessValueKind::BitSlice { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => for_each_written(ir, *base, each),
        ProcessValueKind::Concat(parts) => {
            for part in parts {
                for_each_written(ir, *part, each);
            }
        }
        _ => {}
    }
}

/// What `process` copies, each `(to, from)`, if it is a connection of a whole
/// signal to a whole signal, or of a struct's signals to those of another.
pub(super) fn copy(process: &ProcessCfg, ir: &ProcessIr) -> Option<Vec<(u32, u32)>> {
    let [block] = process.blocks.as_slice() else {
        return None;
    };
    let [ProcessInstruction::Assign { target, value, .. }] = block.instructions.as_slice() else {
        return None;
    };
    let whole = |value: ProcessValueId| match &ir.values[value.0 as usize].kind {
        ProcessValueKind::Signal {
            signals,
            state: ProcessSignalState::Current,
        } => Some(signals.as_slice()),
        _ => None,
    };
    if process.region != ProcessRegion::Wiring {
        return None;
    }
    let (to, from) = (whole(*target)?, whole(*value)?);
    // Each signal of the target once: one written twice has two sources.
    let apart = (to.iter().enumerate()).all(|(index, signal)| !to[..index].contains(signal));
    (!to.is_empty() && to.len() == from.len() && apart).then(|| {
        to.iter()
            .zip(from)
            .map(|(to, from)| (to.0, from.0))
            .collect()
    })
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
    let (connected, meta_of) = (&design.connected, &design.meta_of);
    let stored = |signal: &mut SignalId| {
        let from = connected.get(&signal.0).copied();
        *signal = SignalId(from.unwrap_or(signal.0));
        from.is_some()
    };
    let ir = &mut design.process_ir;
    ir.value_layouts.resize(ir.values.len(), None);
    for (value, layout) in ir.values.iter_mut().zip(&mut ir.value_layouts) {
        let ProcessValueKind::Signal { signals, state } = &mut value.kind else {
            continue;
        };
        // A port's elements keep the labels the port gives them. An event is
        // a `Bool`, whatever the port is.
        if let ([signal], None) = (signals.as_slice(), &layout) {
            if *state != ProcessSignalState::Event && connected.contains_key(&signal.0) {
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
        // What wakes for a signal wakes for its codes. A port that had none
        // of its own is now a signal that may.
        let mut codes = Vec::new();
        for entry in sensitivity.iter_mut() {
            if let ProcessSensitivity::Signal(signal) = entry {
                if stored(signal) {
                    moved = true;
                    let companion = meta_of.get(&signal.0).copied().map(SignalId);
                    codes.extend(companion.map(ProcessSensitivity::Signal));
                }
            }
        }
        sensitivity.extend(codes);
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
