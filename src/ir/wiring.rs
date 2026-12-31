//! When the wiring between processes runs.
//!
//! In VHDL a port association takes no delta cycle, also where it selects a
//! part or converts: the value goes on to the port in the update that gave
//! the signal its own (IEEE 1076, 14.7.3; `SOURCE_PORT` in NVC's
//! `rt/model.c`). The resolution of a signal is of that update too. So the
//! processes of [`ProcessRegion::Wiring`] do not wait for the next cycle: the
//! commit runs each once, after those that write what it reads.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::ports::for_each_written;
use super::{
    Design, LayoutDirection, ProcessActivation, ProcessCfg, ProcessId, ProcessInstruction,
    ProcessRegion, ProcessSensitivity, ProcessTerminator, SignalId,
};

/// The processes a commit runs, in order.
#[derive(Clone, Debug, Default)]
pub(crate) struct WiringOrder {
    /// Those that read only signals.
    pub signals: Vec<ProcessId>,
    /// Those that read a test's storage, so after the storages have their
    /// values: what a test wrote is seen from the commit on, and one may
    /// have the value of an output.
    pub storages: Vec<ProcessId>,
}

impl WiringOrder {
    pub fn is_empty(&self) -> bool {
        self.all().next().is_none()
    }

    /// Each process, in the order they run.
    pub fn all(&self) -> impl Iterator<Item = ProcessId> + '_ {
        self.signals.iter().chain(&self.storages).copied()
    }
}

/// What a wiring process reads and writes.
struct Wire {
    id: ProcessId,
    reads: Vec<ProcessSensitivity>,
    writes: BTreeSet<u32>,
}

impl Design {
    /// The order in which a commit runs the wiring. A process of a loop of
    /// wiring is not in it: it runs as any other, so that a loop that does not
    /// settle meets the limit on delta cycles.
    pub(crate) fn wiring_order(&self) -> WiringOrder {
        let mut wires: Vec<Wire> = (self.process_ir.processes.iter())
            .filter_map(|process| self.wire(process))
            .collect();
        // Each output a test's storage has the value of.
        let mut observed = HashSet::new();
        for storage in &self.process_ir.storages {
            for binding in &storage.bindings {
                if matches!(
                    binding.direction,
                    LayoutDirection::Out | LayoutDirection::InOut
                ) {
                    observed.insert(self.stored(binding.signal).0);
                }
            }
        }
        loop {
            let sorted = sort(&mut wires);
            // The signals written after the storages have their values.
            let mut late: HashSet<u32> = HashSet::new();
            let mut order = WiringOrder::default();
            let mut again = None;
            for at in sorted {
                let wire = &wires[at];
                let after = wire.reads.iter().any(|read| match read {
                    ProcessSensitivity::Signal(signal) => late.contains(&signal.0),
                    ProcessSensitivity::Storage(_) => true,
                });
                if !after {
                    order.signals.push(wire.id);
                    continue;
                }
                // A storage does not get its value twice.
                if wire.writes.iter().any(|signal| observed.contains(signal)) {
                    again = Some(at);
                    break;
                }
                late.extend(&wire.writes);
                order.storages.push(wire.id);
            }
            match again {
                Some(at) => drop(wires.remove(at)),
                None => return order,
            }
        }
    }

    /// The signals `process` writes, with their companions of codes.
    pub(crate) fn written_signals(&self, process: &ProcessCfg) -> BTreeSet<u32> {
        let mut written = BTreeSet::new();
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            if let ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. } = instruction
            {
                for_each_written(&self.process_ir, *target, &mut |signal| {
                    written.insert(signal);
                });
            }
        }
        written
            .into_iter()
            .flat_map(|signal| [Some(signal), self.meta_of.get(&signal).copied()])
            .flatten()
            .map(|signal| self.stored(SignalId(signal)).0)
            .collect()
    }

    /// The signals that the commit computes, those of [`Self::wiring_order`].
    pub(crate) fn wired_signals(&self) -> HashSet<u32> {
        let order: HashSet<_> = self.wiring_order().all().collect();
        (self.process_ir.processes.iter())
            .filter(|process| order.contains(&process.id))
            .flat_map(|process| self.written_signals(process))
            .collect()
    }

    fn wire(&self, process: &ProcessCfg) -> Option<Wire> {
        let ProcessActivation::Reactive { sensitivity } = &process.activation else {
            return None;
        };
        let ends = (process.blocks.iter()).any(|block| {
            matches!(
                block.terminator,
                ProcessTerminator::Suspend { .. }
                    | ProcessTerminator::Stop { .. }
                    | ProcessTerminator::Finish { .. }
            )
        });
        let scheduled = (process.blocks.iter().flat_map(|block| &block.instructions))
            .any(|instruction| matches!(instruction, ProcessInstruction::Schedule { .. }));
        (process.region == ProcessRegion::Wiring && !ends && !scheduled).then(|| Wire {
            id: process.id,
            reads: (sensitivity.iter())
                .map(|read| match read {
                    ProcessSensitivity::Signal(signal) => {
                        ProcessSensitivity::Signal(self.stored(*signal))
                    }
                    storage => *storage,
                })
                .collect(),
            writes: self.written_signals(process),
        })
    }
}

/// The places of `wires` in an order in which each follows those that write
/// what it reads. Those of a loop are dropped.
fn sort(wires: &mut Vec<Wire>) -> Vec<usize> {
    loop {
        let mut writers: HashMap<u32, Vec<usize>> = HashMap::new();
        for (at, wire) in wires.iter().enumerate() {
            for &signal in &wire.writes {
                writers.entry(signal).or_default().push(at);
            }
        }
        let mut before: Vec<Vec<usize>> = Vec::with_capacity(wires.len());
        let mut after: Vec<Vec<usize>> = vec![Vec::new(); wires.len()];
        for (at, wire) in wires.iter().enumerate() {
            let mut sources: Vec<usize> = (wire.reads.iter())
                .filter_map(|read| match read {
                    ProcessSensitivity::Signal(signal) => writers.get(&signal.0),
                    ProcessSensitivity::Storage(_) => None,
                })
                .flatten()
                .copied()
                .collect();
            sources.sort_unstable();
            sources.dedup();
            for &source in &sources {
                after[source].push(at);
            }
            before.push(sources);
        }
        let sorted = peel(&before, &after);
        if sorted.len() == wires.len() {
            return sorted;
        }
        // What is left is in a loop, before one or after one. Those after
        // one can go on once the loop is out.
        let mut done = vec![false; wires.len()];
        for at in sorted.into_iter().chain(peel(&after, &before)) {
            done[at] = true;
        }
        let mut done = done.into_iter();
        wires.retain(|_| done.next() == Some(true));
    }
}

/// The nodes that can go one by one once all in `before` of them have gone.
pub(super) fn peel(before: &[Vec<usize>], after: &[Vec<usize>]) -> Vec<usize> {
    let mut waits: Vec<usize> = before.iter().map(Vec::len).collect();
    let mut order: Vec<usize> = (0..waits.len()).filter(|&at| waits[at] == 0).collect();
    let mut next = 0;
    while let Some(&at) = order.get(next) {
        next += 1;
        for &follower in &after[at] {
            waits[follower] -= 1;
            if waits[follower] == 0 {
                order.push(follower);
            }
        }
    }
    order
}
