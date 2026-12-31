//! Which assignments can run together, across delta cycles, without a process
//! being able to tell.
//!
//! `a = d + 1; b = a + 1;` are two processes and two delta cycles. Where nobody
//! looks at `a` or `b` between the two, one block could compute both. Whether
//! anybody does is known from when, within one moment of time, each signal can
//! change and each process looks. `docs/proposals/assignment-grouping.md` has
//! the rule and why it holds; this is the rule.
//!
//! What cannot be decided is kept apart. Nothing is changed here: the result
//! is a list, `--emit groups` prints it.
//!
//! The moment is counted in delta cycles from 0, in which the time has just
//! gone on. The first moment of a test is not covered: every process runs then.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt::Write;

use super::overflow::{arithmetic_can_fail, number_within};
use super::process::{
    arena_constant_integer, for_each_process_value_dependency, successors, ProcessBinaryOp,
};
use super::sensitivity::{block_reads, of_condition};
use super::wiring::peel;
use super::*;
use crate::diag::{SourceMap, Span};
use crate::elab::InstanceId;
use crate::types::Ty;

/// A signal, or a storage of a test: a storage is numbered after the signals.
/// A signal and its companion of codes are one.
type Place = u32;

/// The first and the last delta cycle of a moment something can happen in;
/// `None` where it cannot.
type When = Option<(u32, u32)>;

/// Later than any delta cycle: it is not known when it ends.
const NEVER_ENDS: u32 = u32::MAX;

/// In any delta cycle.
const ANY: When = Some((0, NEVER_ENDS));

/// In the first one.
const FIRST: When = Some((0, 0));

fn hull(a: When, b: When) -> When {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        (a, b) => a.or(b),
    }
}

/// Why an assignment is not in a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Apart {
    /// It looks at an edge or at an old value.
    History,
    /// It waits.
    Waits,
    /// It writes after a delay.
    Delays,
    /// It calls C, the runtime, or a function with steps of its own.
    Calls,
    /// It reads this place without waking on it.
    Sleeps(Place),
    /// It reads what it writes.
    ReadsItself(Place),
    /// Another process writes this place too.
    Shared(Place),
    /// On some path, or in part, this place keeps the value it had.
    Keeps(Place),
    /// It reads or writes this variable of a test, which has its value from a
    /// commit alone.
    Variable(Place),
    /// It can fail, on a value that lasts one delta cycle.
    Fails,
    /// What it reads depends on what it writes.
    Loop,
    /// This process of the test waits until all has settled: how many delta
    /// cycles that takes decides when it goes on.
    Settles(ProcessId),
    /// This process wakes on the place it writes.
    Wakes(ProcessId, Place),
    /// It is not known when this process reads the place.
    Anytime(ProcessId, Place),
    /// This process may read the place while it changes.
    Between(ProcessId, Place),
    /// This process asks for the value the place had before, or whether it
    /// changed: a value that is not computed is missing there.
    Past(ProcessId, Place),
}

/// What is known of one process that assigns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Assignment {
    pub process: ProcessId,
    /// What it writes, in the order it does.
    pub writes: Vec<Place>,
    /// Its group, a place in [`Groups::groups`].
    pub group: Result<usize, Apart>,
}

/// Assignments that can run as one block, with the connections between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    /// The test it is of.
    pub root: InstanceId,
    /// What it is computed from: it runs when one of these changes.
    pub sources: Vec<Place>,
    /// Its processes, each after those that write what it reads.
    pub members: Vec<ProcessId>,
    /// Those of them that are connections.
    pub wires: HashSet<ProcessId>,
}

/// The groups of a design and what each assignment has to do with them. A
/// group comes after those that write what it reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Groups {
    pub groups: Vec<Group>,
    pub assignments: Vec<Assignment>,
}

/// A process or a connection, as the rule sees it.
#[derive(Default)]
struct Node {
    /// Without one it connects a storage with a signal.
    process: Option<ProcessId>,
    /// It takes no delta cycle.
    wire: bool,
    reads: HashSet<Place>,
    /// What it reads the old value or the event of.
    past: HashSet<Place>,
    wakes: HashSet<Place>,
    writes: Vec<Place>,
    delayed: Vec<Place>,
    /// When it runs other than for what it wakes on.
    runs: When,
    /// It waits until all has settled.
    settles: bool,
    /// Why it is no candidate, or later why it is in no group.
    apart: Option<Apart>,
}

impl Design {
    /// Which assignments of the tests can run together.
    pub(crate) fn groups(&self) -> Groups {
        let places = Places::new(self);
        let mut nodes = places.nodes();
        self.refuse_settling(&mut nodes);
        let graph = Graph::new(&nodes, places.count);
        graph.refuse_shared(&mut nodes);
        graph.refuse_loops(&mut nodes);
        graph.refuse_behind_variables(&mut nodes, self.signals.len() as Place);
        let times = Times::new(&nodes, &graph);
        graph.refuse_observed(&mut nodes, &times);
        self.collect(&nodes, &graph)
    }

    /// No groups in a test one of whose processes waits until all has settled.
    fn refuse_settling(&self, nodes: &mut [Node]) {
        let root = |process: ProcessId| self.process_ir.processes[process.0 as usize].root;
        let settling: HashMap<InstanceId, ProcessId> = (nodes.iter())
            .filter(|node| node.settles)
            .filter_map(|node| Some((root(node.process?), node.process?)))
            .collect();
        for node in nodes.iter_mut().filter(|node| !node.wire) {
            let settles = node
                .process
                .and_then(|process| settling.get(&root(process)));
            if let (None, Some(&process)) = (node.apart, settles) {
                node.apart = Some(Apart::Settles(process));
            }
        }
    }

    /// Those that nothing keeps apart, by what they are computed from.
    fn collect(&self, nodes: &[Node], graph: &Graph) -> Groups {
        // What a connection carries that no group writes is there when the
        // group runs. The others run with the groups.
        let free = |at: usize| nodes[at].apart.is_none();
        let (_, after) = graph.links(nodes, free);
        let behind = graph.behind(nodes, &after);
        let inside = |at: usize| free(at) && behind[at];
        let (before, after) = graph.links(nodes, inside);
        let order = peel(&before, &after);
        // Of the connections, those that a group reads from.
        let mut used: Vec<bool> = nodes.iter().map(|node| !node.wire).collect();
        for &at in order.iter().rev() {
            used[at] |= after[at].iter().any(|&next| used[next]);
        }
        // The sources of each node, as a number: many nodes have the same.
        let mut known: HashMap<Vec<Place>, usize> = HashMap::new();
        let mut lists: Vec<Vec<Place>> = Vec::new();
        let mut sources = vec![0; nodes.len()];
        let mut number: HashMap<(InstanceId, usize), usize> = HashMap::new();
        let mut groups: Vec<Group> = Vec::new();
        for at in order.into_iter().filter(|&at| inside(at) && used[at]) {
            let node = &nodes[at];
            let mut list: Vec<Place> = (node.wakes.iter().copied())
                .filter(|&place| !graph.writers(place).iter().any(|&writer| inside(writer)))
                .collect();
            let mut inner: Vec<usize> = before[at].iter().map(|&writer| sources[writer]).collect();
            inner.sort_unstable();
            inner.dedup();
            list.extend(inner.iter().flat_map(|&inner| &lists[inner]));
            list.sort_unstable();
            list.dedup();
            let same = *known.entry(list).or_insert_with_key(|list| {
                lists.push(list.clone());
                lists.len() - 1
            });
            sources[at] = same;
            let process = (node.process).expect("what reads a variable is in no group");
            let root = self.process_ir.processes[process.0 as usize].root;
            let group = *number.entry((root, same)).or_insert_with(|| {
                groups.push(Group {
                    root,
                    sources: lists[same].clone(),
                    members: Vec::new(),
                    wires: HashSet::new(),
                });
                groups.len() - 1
            });
            groups[group].members.push(process);
            if node.wire {
                groups[group].wires.insert(process);
            }
        }
        // One that reads what another writes has all the sources of that one,
        // and more.
        groups.sort_by_key(|group| group.sources.len());
        let group_of: HashMap<ProcessId, usize> = (groups.iter().enumerate())
            .flat_map(|(at, group)| group.members.iter().map(move |&member| (member, at)))
            .collect();
        let mut assignments = Vec::new();
        for node in nodes {
            let Some(process) = node.process.filter(|_| !node.wire) else {
                continue;
            };
            if node.writes.is_empty() && node.delayed.is_empty() {
                continue;
            }
            assignments.push(Assignment {
                process,
                writes: node.writes.iter().chain(&node.delayed).copied().collect(),
                group: match node.apart {
                    Some(apart) => Err(apart),
                    None => Ok(group_of[&process]),
                },
            });
        }
        Groups {
            groups,
            assignments,
        }
    }

    /// The listing of `--emit groups`.
    pub(crate) fn groups_text(&self, sources: &SourceMap) -> String {
        let ir = &self.process_ir;
        if ir.tests.is_empty() {
            return "no tests: what drives a design from outside may look at any time, \
                    so nothing is grouped\n"
                .to_owned();
        }
        let at = |span: Span| {
            let (line, column) = sources.line_col(span.file, span.start);
            let file = sources
                .get(span.file)
                .map_or("?", |file| file.name.as_str());
            format!("{file}:{line}:{column}")
        };
        let place = |place: &Place| match self.signals.get(*place as usize) {
            Some(signal) => format!("`{}`", signal.path),
            None => format!(
                "`{}`",
                ir.storages[*place as usize - self.signals.len()].name
            ),
        };
        let list = |places: &[Place]| places.iter().map(place).collect::<Vec<_>>().join(", ");
        let process = |id: ProcessId| at(ir.processes[id.0 as usize].span);
        let reason = |apart: &Apart| match apart {
            Apart::History => "looks at an edge or an old value".to_owned(),
            Apart::Waits => "waits".to_owned(),
            Apart::Delays => "writes after a delay".to_owned(),
            Apart::Calls => "calls C, the runtime, or a function with steps of its own".to_owned(),
            Apart::Fails => "can fail".to_owned(),
            Apart::Loop => "is in a loop of assignments".to_owned(),
            Apart::Sleeps(of) => format!("reads {} without waking on it", place(of)),
            Apart::ReadsItself(of) => format!("reads {}, which it writes", place(of)),
            Apart::Shared(of) => format!("another process writes {} too", place(of)),
            Apart::Keeps(of) => format!("may leave {} as it was", place(of)),
            Apart::Variable(of) => format!("reads or writes {}, a variable of the test", place(of)),
            Apart::Past(reader, of) => format!(
                "the process at {} asks what {} was before",
                process(*reader),
                place(of)
            ),
            Apart::Settles(waiting) => format!(
                "the process at {} calls a method of an entity, and waits until all has settled",
                process(*waiting)
            ),
            Apart::Wakes(reader, of) => {
                format!("the process at {} wakes on {}", process(*reader), place(of))
            }
            Apart::Anytime(reader, of) => format!(
                "the process at {} reads {} at a time not known",
                process(*reader),
                place(of)
            ),
            Apart::Between(reader, of) => format!(
                "the process at {} may read {} while it changes",
                process(*reader),
                place(of)
            ),
        };
        let found = self.groups();
        let written: HashMap<ProcessId, &Assignment> = (found.assignments.iter())
            .map(|assignment| (assignment.process, assignment))
            .collect();
        let mut text = String::new();
        for test in &ir.tests {
            let _ = writeln!(text, "test {}", test.qualified_name);
            let of_test = found.groups.iter().filter(|group| group.root == test.root);
            for (number, group) in of_test.enumerate() {
                let _ = writeln!(text, "  group {} from {}", number + 1, list(&group.sources));
                for member in group
                    .members
                    .iter()
                    .filter(|member| !group.wires.contains(member))
                {
                    let writes = list(&written[member].writes);
                    let _ = writeln!(text, "    {} {writes}", process(*member));
                }
            }
            let mut apart = (found.assignments.iter())
                .filter(|assignment| ir.processes[assignment.process.0 as usize].root == test.root)
                .filter_map(|assignment| Some((assignment, assignment.group.as_ref().err()?)))
                .peekable();
            if apart.peek().is_some() {
                let _ = writeln!(text, "  apart");
            }
            for (assignment, why) in apart {
                let _ = writeln!(
                    text,
                    "    {} {}: {}",
                    process(assignment.process),
                    list(&assignment.writes),
                    reason(why)
                );
            }
        }
        text
    }
}

/// The places of a design, and what its processes do with them.
struct Places<'a> {
    design: &'a Design,
    /// How many there are.
    count: usize,
    /// The signal each companion of codes is of.
    owner: HashMap<u32, u32>,
    /// The storages that only their initializer writes.
    fixed: HashSet<ProcessStorageId>,
}

impl<'a> Places<'a> {
    fn new(design: &'a Design) -> Self {
        let ir = &design.process_ir;
        let owner = (design.meta_of.iter())
            .map(|(&signal, &codes)| {
                let stored = |signal| design.stored(SignalId(signal)).0;
                (stored(codes), stored(signal))
            })
            .collect();
        let mut places = Self {
            design,
            count: design.signals.len() + ir.storages.len(),
            owner,
            fixed: HashSet::new(),
        };
        let mut fixed: HashSet<_> = (ir.storages.iter())
            .filter(|storage| storage.bindings.is_empty())
            .map(|storage| storage.id)
            .collect();
        for process in &ir.processes {
            if process.activation == ProcessActivation::Initialization {
                continue;
            }
            for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
                if let ProcessInstruction::Assign { target, .. }
                | ProcessInstruction::Schedule { target, .. } = instruction
                {
                    places.written(*target, &mut |place, _| {
                        if let Some(storage) = place.checked_sub(design.signals.len() as u32) {
                            fixed.remove(&ProcessStorageId(storage));
                        }
                    });
                }
            }
        }
        places.fixed = fixed;
        places
    }

    fn signal(&self, signal: SignalId) -> Place {
        let stored = self.design.stored(signal).0;
        self.owner.get(&stored).copied().unwrap_or(stored)
    }

    fn storage(&self, storage: ProcessStorageId) -> Place {
        self.design.signals.len() as u32 + storage.0
    }

    fn source(&self, source: &ProcessSensitivity) -> Place {
        match source {
            ProcessSensitivity::Signal(signal) => self.signal(*signal),
            ProcessSensitivity::Storage(storage) => self.storage(*storage),
        }
    }

    /// Each place a write of `target` goes to, and whether to all of it.
    /// Signals are given as stored, a companion by itself.
    fn written(&self, target: ProcessValueId, each: &mut dyn FnMut(Place, bool)) {
        let ir = &self.design.process_ir;
        match &ir.values[target.0 as usize].kind {
            ProcessValueKind::Signal { signals, .. } => {
                for signal in signals {
                    each(self.design.stored(*signal).0, true);
                }
            }
            ProcessValueKind::Storage(storage) => each(self.storage(*storage), true),
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::Index { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => {
                self.written(*base, &mut |place, _| each(place, false));
            }
            ProcessValueKind::Concat(parts) => {
                for part in parts {
                    self.written(*part, each);
                }
            }
            _ => {}
        }
    }

    /// The processes of the tests and the connections of their storages.
    fn nodes(&self) -> Vec<Node> {
        let ir = &self.design.process_ir;
        let roots: HashSet<InstanceId> = ir.tests.iter().map(|test| test.root).collect();
        let mut nodes: Vec<Node> = (ir.processes.iter())
            .filter(|process| {
                // The initial values are of the first moment.
                roots.contains(&process.root)
                    && !matches!(
                        process.activation,
                        ProcessActivation::Called { .. } | ProcessActivation::Initialization
                    )
            })
            .map(|process| self.node(process))
            .collect();
        for storage in ir
            .storages
            .iter()
            .filter(|storage| roots.contains(&storage.owner))
        {
            for binding in &storage.bindings {
                let (outer, inner) = (self.storage(storage.id), self.signal(binding.signal));
                let mut connect = |from, to| {
                    nodes.push(Node {
                        wire: true,
                        reads: HashSet::from([from]),
                        wakes: HashSet::from([from]),
                        writes: vec![to],
                        ..Node::default()
                    });
                };
                if binding.direction != LayoutDirection::Out {
                    connect(outer, inner);
                }
                if binding.direction != LayoutDirection::In {
                    connect(inner, outer);
                }
            }
        }
        nodes
    }

    fn node(&self, process: &ProcessCfg) -> Node {
        let ir = &self.design.process_ir;
        let mut node = Node {
            process: Some(process.id),
            wire: process.region == ProcessRegion::Wiring,
            ..Node::default()
        };
        if let ProcessActivation::Reactive { sensitivity } = &process.activation {
            node.wakes = sensitivity.iter().map(|item| self.source(item)).collect();
        }
        let mut apart = None;
        let mut note = |why| {
            apart.get_or_insert(why);
        };
        // With the functions it calls that have steps of their own.
        let mut bodies = vec![process.id];
        let mut next = 0;
        let mut seen = HashSet::new();
        while let Some(&body) = bodies.get(next) {
            next += 1;
            let blocks = &ir.processes[body.0 as usize].blocks;
            let mut pending = block_reads(blocks, ir);
            for block in blocks {
                for instruction in &block.instructions {
                    match instruction {
                        ProcessInstruction::Assign { target, .. } => {
                            self.written(*target, &mut |place, _| node.writes.push(place));
                        }
                        ProcessInstruction::Schedule { target, delay, .. } => {
                            note(Apart::Delays);
                            let known = self.is_later(*delay);
                            self.written(*target, &mut |place, _| {
                                node.delayed.push(place);
                                if !known {
                                    node.writes.push(place);
                                }
                            });
                        }
                        ProcessInstruction::Runtime { .. } => note(Apart::Calls),
                        ProcessInstruction::Declare { .. } => {}
                    }
                }
                if let ProcessTerminator::Suspend {
                    operation,
                    arguments,
                    resume,
                    ..
                } = &block.terminator
                {
                    note(Apart::Waits);
                    let runs = match operation {
                        // It goes on in the delta cycle it is in.
                        ProcessSuspendOp::AwaitMet => None,
                        ProcessSuspendOp::Settle => {
                            node.settles = true;
                            ANY
                        }
                        // Where a function waits is not followed.
                        _ if body != process.id => ANY,
                        ProcessSuspendOp::AwaitTime => self.after(arguments),
                        ProcessSuspendOp::AwaitCondition
                        | ProcessSuspendOp::AwaitConditionFor { .. } => {
                            let meta = &self.design.meta_of;
                            match of_condition(process, *resume, ir, meta) {
                                Some(on) => node.wakes.extend(on.iter().map(|on| self.source(on))),
                                None => node.runs = ANY,
                            }
                            match operation.timeout() {
                                Some(_) => self.after(arguments),
                                None => None,
                            }
                        }
                    };
                    node.runs = hull(node.runs, runs);
                }
            }
            while let Some(id) = pending.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let kind = &ir.values[id.0 as usize].kind;
                match kind {
                    ProcessValueKind::Signal { signals, state } => {
                        let places = signals.iter().map(|signal| self.signal(*signal));
                        node.reads.extend(places.clone());
                        if *state != ProcessSignalState::Current {
                            node.past.extend(places);
                            note(Apart::History);
                        }
                    }
                    ProcessValueKind::Storage(storage) => {
                        node.reads.insert(self.storage(*storage));
                    }
                    ProcessValueKind::StorageState { storage, .. } => {
                        node.reads.insert(self.storage(*storage));
                        node.past.insert(self.storage(*storage));
                        note(Apart::History);
                    }
                    ProcessValueKind::BodyCall { body, .. } => {
                        note(Apart::Calls);
                        if !bodies.contains(body) {
                            bodies.push(*body);
                        }
                    }
                    ProcessValueKind::SharedCall { function, .. } => {
                        pending.push(ir.functions[function.0 as usize].result);
                    }
                    ProcessValueKind::Call { .. }
                    | ProcessValueKind::ForeignCall { .. }
                    | ProcessValueKind::HostCall { .. }
                    | ProcessValueKind::Format { .. } => note(Apart::Calls),
                    _ => {}
                }
                for_each_process_value_dependency(kind, |operand| pending.push(operand));
            }
        }
        for places in [&mut node.writes, &mut node.delayed] {
            let mut seen = HashSet::new();
            for place in places.iter_mut() {
                *place = self.owner.get(place).copied().unwrap_or(*place);
            }
            places.retain(|place| seen.insert(*place));
        }
        node.apart = apart.or_else(|| {
            // What is not a function of what it wakes on.
            let least = |places: &mut dyn Iterator<Item = &Place>| places.min().copied();
            if !matches!(process.activation, ProcessActivation::Reactive { .. }) {
                return Some(Apart::Waits);
            }
            if let Some(place) = least(&mut node.reads.difference(&node.wakes)) {
                return Some(Apart::Sleeps(place));
            }
            if let Some(place) = node.writes.iter().find(|place| node.reads.contains(place)) {
                return Some(Apart::ReadsItself(*place));
            }
            let signals = self.design.signals.len() as Place;
            let mut touched = node.reads.iter().chain(&node.writes);
            if let Some(place) = least(&mut touched.by_ref().filter(|place| **place >= signals)) {
                // A connection to one is followed as any.
                if !node.wire {
                    return Some(Apart::Variable(place));
                }
            }
            if let Some(place) = self.kept(process) {
                return Some(Apart::Keeps(place));
            }
            // A connection fails, or not, in the update it is of.
            (!node.wire && self.can_fail(process, &seen)).then_some(Apart::Fails)
        });
        node
    }

    /// When a process goes on after the time of `arguments`.
    fn after(&self, arguments: &[ProcessValueId]) -> When {
        let later = !arguments.is_empty() && arguments.iter().all(|&time| self.is_later(time));
        if later {
            FIRST
        } else {
            ANY
        }
    }

    /// Whether `time` is known to be above zero.
    fn is_later(&self, time: ProcessValueId) -> bool {
        self.constant(time, 0).is_some_and(|time| time > 0)
    }

    /// The number `id` is, also where a storage that nothing but its
    /// initializer writes holds it.
    fn constant(&self, id: ProcessValueId, depth: u32) -> Option<i128> {
        let ir = &self.design.process_ir;
        if let Some(number) = arena_constant_integer(id, &ir.values) {
            return Some(number);
        }
        let of = |id| self.constant(id, depth + 1).filter(|_| depth < 16);
        match &ir.values[id.0 as usize].kind {
            ProcessValueKind::Storage(storage) if self.fixed.contains(storage) => {
                of(ir.storages[storage.0 as usize].initializer?)
            }
            ProcessValueKind::InlineCall { operand, .. }
            | ProcessValueKind::RawResize { operand } => of(*operand),
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => {
                let (left, right) = (of(*left)?, of(*right)?);
                match operation {
                    ProcessBinaryOp::SignedMul => left.checked_mul(right),
                    ProcessBinaryOp::SignedDiv => left.checked_div(right),
                    ProcessBinaryOp::SignedAdd => left.checked_add(right),
                    ProcessBinaryOp::SignedSub => left.checked_sub(right),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A place `process` writes that has not all of a new value at the end of
    /// each run: a latch, or a part.
    fn kept(&self, process: &ProcessCfg) -> Option<Place> {
        let mut all = HashSet::new();
        let mut within: Vec<HashSet<Place>> = Vec::with_capacity(process.blocks.len());
        for block in &process.blocks {
            let mut whole = HashSet::new();
            for instruction in &block.instructions {
                if let ProcessInstruction::Assign { target, .. } = instruction {
                    self.written(*target, &mut |place, is_whole| {
                        all.insert(place);
                        if is_whole {
                            whole.insert(place);
                        }
                    });
                }
            }
            within.push(whole);
        }
        // What each path up to the start of a block has written.
        let mut before: Vec<Option<HashSet<Place>>> = vec![None; within.len()];
        let entry = process.entry.0 as usize;
        *before.get_mut(entry)? = Some(HashSet::new());
        let mut pending = vec![entry];
        let mut kept: Option<Place> = None;
        while let Some(at) = pending.pop() {
            let mut now = before[at].clone().unwrap_or_default();
            now.extend(&within[at]);
            for next in successors(&process.blocks[at].terminator) {
                let known = &mut before[next.0 as usize];
                let less = match known {
                    None => now.clone(),
                    Some(known) => known.intersection(&now).copied().collect(),
                };
                if known.as_ref() != Some(&less) {
                    *known = Some(less);
                    pending.push(next.0 as usize);
                }
            }
        }
        for (at, before) in before.iter().enumerate() {
            let Some(before) = before else { continue };
            if !successors(&process.blocks[at].terminator).is_empty() {
                continue;
            }
            let missing = all.iter().copied();
            let missing =
                missing.filter(|place| !before.contains(place) && !within[at].contains(place));
            kept = kept.into_iter().chain(missing).min();
        }
        kept.map(|place| self.owner.get(&place).copied().unwrap_or(place))
    }

    /// Whether a run of `process`, which reads `values`, may stop the test.
    fn can_fail(&self, process: &ProcessCfg, values: &HashSet<ProcessValueId>) -> bool {
        let ir = &self.design.process_ir;
        let fails = |id: &ProcessValueId| {
            let value = &ir.values[id.0 as usize];
            match &value.kind {
                ProcessValueKind::CheckedIndex {
                    index, left, right, ..
                } => !self.is_label(*index, (*left).min(*right), (*left).max(*right)),
                _ => arithmetic_can_fail(ir, value, |id| self.design.is_natural(id)),
            }
        };
        let outside = |instruction: &ProcessInstruction| match instruction {
            ProcessInstruction::Assign { target, value, .. } => self
                .bounds(*target)
                .is_some_and(|(left, right)| !number_within(ir, *value, left, right)),
            _ => false,
        };
        values.iter().any(fails)
            || (process.blocks.iter().flat_map(|block| &block.instructions)).any(outside)
    }

    /// The numbers that may be written to `target`, where not each may.
    fn bounds(&self, target: ProcessValueId) -> Option<(i64, i64)> {
        let ir = &self.design.process_ir;
        let layout = match &ir.values[target.0 as usize].kind {
            ProcessValueKind::Signal { signals, .. } => {
                return (signals.iter()).find_map(|id| self.design.signals[id.0 as usize].range);
            }
            ProcessValueKind::Local { process, local } => {
                &ir.processes[process.0 as usize].locals[local.0 as usize].layout
            }
            ProcessValueKind::Storage(storage) => &ir.storages[storage.0 as usize].layout,
            _ => &None,
        };
        match layout.as_ref().map(|layout| &layout.kind) {
            Some(LayoutKind::Scalar { value_range, .. }) => *value_range,
            _ => None,
        }
    }

    /// Whether every value `index` can have is one of `low..=high`.
    fn is_label(&self, index: ProcessValueId, low: i64, high: i64) -> bool {
        let ir = &self.design.process_ir;
        let value = &ir.values[index.0 as usize];
        if let (
            Some(Ty::Array {
                family: Some(family),
                len,
                ..
            }),
            Some(width),
        ) = (&value.ty, value.bit_width)
        {
            let unsigned = !self.design.signed_families.contains(family);
            if unsigned && *len == width && width < 63 {
                return low <= 0 && high >= (1i64 << width) - 1;
            }
        }
        number_within(ir, index, low, high)
    }
}

/// Who writes and who reads each place.
struct Graph {
    writers: Vec<Vec<usize>>,
    readers: Vec<Vec<usize>>,
}

impl Graph {
    fn new(nodes: &[Node], places: usize) -> Self {
        let mut graph = Self {
            writers: vec![Vec::new(); places],
            readers: vec![Vec::new(); places],
        };
        for (at, node) in nodes.iter().enumerate() {
            for &place in &node.writes {
                graph.writers[place as usize].push(at);
            }
            for &place in &node.delayed {
                if !node.writes.contains(&place) {
                    graph.writers[place as usize].push(at);
                }
            }
            for &place in node.reads.union(&node.wakes) {
                graph.readers[place as usize].push(at);
            }
        }
        graph
    }

    fn writers(&self, place: Place) -> &[usize] {
        &self.writers[place as usize]
    }

    fn readers(&self, place: Place) -> &[usize] {
        &self.readers[place as usize]
    }

    /// For each node that `of` holds for, those of them that write what wakes
    /// it, and those that what it writes wakes. A delayed write is no link: it
    /// is of a later moment.
    fn links(
        &self,
        nodes: &[Node],
        of: impl Fn(usize) -> bool,
    ) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
        let mut before = vec![Vec::new(); nodes.len()];
        let mut after = vec![Vec::new(); nodes.len()];
        for at in (0..nodes.len()).filter(|&at| of(at)) {
            let mut writers: Vec<usize> = (nodes[at].wakes.iter())
                .flat_map(|place| {
                    self.writers(*place)
                        .iter()
                        .map(move |&writer| (writer, place))
                })
                .filter(|(writer, place)| of(*writer) && nodes[*writer].writes.contains(place))
                .map(|(writer, _)| writer)
                .collect();
            writers.sort_unstable();
            writers.dedup();
            for &writer in &writers {
                after[writer].push(at);
            }
            before[at] = writers;
        }
        (before, after)
    }

    /// Who is one of several to write a place decides no value of it alone.
    fn refuse_shared(&self, nodes: &mut [Node]) {
        for writers in self.writers.iter().filter(|writers| writers.len() > 1) {
            for &at in writers {
                let node = &mut nodes[at];
                let shared = node
                    .writes
                    .iter()
                    .find(|&&place| self.writers(place).len() > 1);
                if let (None, Some(&place)) = (node.apart, shared) {
                    node.apart = Some(Apart::Shared(place));
                }
            }
        }
    }

    /// Those of a loop have no order to run in, nor have those between two.
    fn refuse_loops(&self, nodes: &mut [Node]) {
        let (before, after) = self.links(nodes, |at| nodes[at].apart.is_none());
        let mut ordered = vec![false; nodes.len()];
        for at in peel(&before, &after)
            .into_iter()
            .chain(peel(&after, &before))
        {
            ordered[at] = true;
        }
        for (node, ordered) in nodes.iter_mut().zip(ordered) {
            if !ordered {
                node.apart = Some(Apart::Loop);
            }
        }
    }

    /// Which connections carry on what a candidate writes, and the candidates.
    fn behind(&self, nodes: &[Node], after: &[Vec<usize>]) -> Vec<bool> {
        let mut behind: Vec<bool> = (nodes.iter())
            .map(|node| node.apart.is_none() && !node.wire)
            .collect();
        let mut pending: Vec<usize> = (0..nodes.len()).filter(|&at| behind[at]).collect();
        while let Some(at) = pending.pop() {
            for &next in &after[at] {
                if nodes[next].wire && !std::mem::replace(&mut behind[next], true) {
                    pending.push(next);
                }
            }
        }
        behind
    }

    /// A variable of a test, a place from `variables` on, has the value of an
    /// output from the commit on. So what reads one through a connection is
    /// not computed in one go with what the output is.
    fn refuse_behind_variables(&self, nodes: &mut [Node], variables: Place) {
        let (_, after) = self.links(nodes, |_| true);
        let behind = self.behind(nodes, &after);
        for at in 0..nodes.len() {
            if !(behind[at] && nodes[at].wire) {
                continue;
            }
            let of = nodes[at].reads.iter().find(|place| **place >= variables);
            let Some(&of) = of else { continue };
            for &reader in &after[at] {
                nodes[reader].apart.get_or_insert(Apart::Variable(of));
            }
        }
    }

    /// Refuse what a process may see at another value than as written, and what
    /// is read by what is refused, until nothing more is.
    fn refuse_observed(&self, nodes: &mut [Node], times: &Times) {
        let mut pending: Vec<usize> = (0..nodes.len())
            .filter(|&at| nodes[at].apart.is_none())
            .collect();
        while let Some(at) = pending.pop() {
            if nodes[at].apart.is_some() {
                continue;
            }
            let found = (nodes[at].writes.iter()).find_map(|&place| {
                (self.readers(place).iter())
                    .find_map(|&reader| self.observes(nodes, times, reader, place))
            });
            if found.is_none() {
                continue;
            }
            nodes[at].apart = found;
            let sources = nodes[at]
                .wakes
                .iter()
                .flat_map(|&place| self.writers(place));
            pending.extend(sources.copied());
        }
    }

    /// Whether `reader`, as it is now, can tell that `place` changes in another
    /// delta cycle.
    fn observes(
        &self,
        nodes: &[Node],
        times: &Times,
        reader: usize,
        place: Place,
    ) -> Option<Apart> {
        let node = &nodes[reader];
        let why = node.apart?;
        let Some(process) = node.process.filter(|_| !node.wire) else {
            // Behind a connection is who can tell. Itself, where it is that
            // which cannot be followed: it runs in no order known.
            return Some(why);
        };
        let (Some(looks), Some(changes)) = (times.runs[reader], times.changes[place as usize])
        else {
            return None;
        };
        if node.wakes.contains(&place) {
            return Some(Apart::Wakes(process, place));
        }
        if node.past.contains(&place) {
            return Some(Apart::Past(process, place));
        }
        let earliest = times.earliest[place as usize].unwrap_or(changes.0);
        if looks.1 < earliest || looks.0 >= changes.1 {
            return None;
        }
        Some(if looks.1 == NEVER_ENDS {
            Apart::Anytime(process, place)
        } else {
            Apart::Between(process, place)
        })
    }
}

/// When, within one moment, what happens.
struct Times {
    /// When each node runs.
    runs: Vec<When>,
    /// When each place changes, as written.
    changes: Vec<When>,
    /// When each place changes at the earliest, with every candidate grouped.
    earliest: Vec<Option<u32>>,
}

impl Times {
    fn new(nodes: &[Node], graph: &Graph) -> Self {
        let (before, after) = graph.links(nodes, |_| true);
        let takes = |at: usize| u32::from(!nodes[at].wire);
        // What a node runs for that no process publishes in this moment: its
        // own time, and a delayed write.
        let mut runs: Vec<When> = nodes.iter().map(|node| node.runs).collect();
        for &place in nodes.iter().flat_map(|node| &node.delayed) {
            for &reader in graph.readers(place) {
                if nodes[reader].wakes.contains(&place) {
                    runs[reader] = hull(runs[reader], FIRST);
                }
            }
        }
        let first = shortest(runs.iter().map(|when| when.map(|when| when.0)), |from| {
            after[from].iter().map(move |&to| (to, takes(from)))
        });
        // The last: in order, and for what is in a loop or after one, never.
        let mut last: Vec<Option<u32>> = runs.iter().map(|when| when.map(|when| when.1)).collect();
        let mut ordered = vec![false; nodes.len()];
        for at in peel(&before, &after) {
            ordered[at] = true;
            for &from in &before[at] {
                let reached = last[from].map(|last| last.saturating_add(takes(from)));
                last[at] = last[at].max(reached);
            }
        }
        for (at, when) in runs.iter_mut().enumerate() {
            let last = if ordered[at] {
                last[at]
            } else {
                Some(NEVER_ENDS)
            };
            *when = first[at].zip(last);
        }

        let mut changes: Vec<When> = vec![None; graph.writers.len()];
        for (at, node) in nodes.iter().enumerate() {
            let when = runs[at].map(|(first, last)| {
                let takes = takes(at);
                (first.saturating_add(takes), last.saturating_add(takes))
            });
            for &place in &node.writes {
                changes[place as usize] = hull(changes[place as usize], when);
            }
            for &place in &node.delayed {
                changes[place as usize] = hull(changes[place as usize], FIRST);
            }
        }
        let earliest = earliest(nodes, graph, &changes, &after);
        Self {
            runs,
            changes,
            earliest,
        }
    }
}

/// When each place changes at the earliest if every candidate is in a group:
/// one delta cycle after what its group is computed from.
fn earliest(
    nodes: &[Node],
    graph: &Graph,
    changes: &[When],
    after: &[Vec<usize>],
) -> Vec<Option<u32>> {
    let candidate = |at: usize| nodes[at].apart.is_none();
    // A connection has what a group writes if one stands before it.
    let behind = graph.behind(nodes, after);
    let moves = |at: usize| candidate(at) || nodes[at].wire;
    let takes = |at: usize| u32::from(!nodes[at].wire);
    let start = (0..nodes.len()).map(|at| {
        let node = &nodes[at];
        if !moves(at) {
            // Processes run when they did.
            return (node.writes.iter())
                .filter_map(|&place| changes[place as usize])
                .map(|when| when.0)
                .min();
        }
        (node.wakes.iter())
            .filter(|&&place| graph.writers(place).iter().any(|&writer| !moves(writer)))
            .filter_map(|&place| changes[place as usize])
            .map(|when| when.0.saturating_add(takes(at)))
            .min()
    });
    let behind = &behind;
    let writes = shortest(start, |from| {
        (after[from].iter().copied())
            .filter(move |&to| moves(from) && moves(to))
            .map(move |to| (to, if behind[from] { 0 } else { takes(to) }))
    });
    let mut earliest: Vec<Option<u32>> =
        changes.iter().map(|when| when.map(|when| when.0)).collect();
    for (node, first) in nodes.iter().zip(writes) {
        for &place in &node.writes {
            let known = &mut earliest[place as usize];
            *known = known.iter().copied().chain(first).min();
        }
    }
    earliest
}

/// The least number of each node: what it starts with, or that of one before
/// it with what the step from there takes.
fn shortest<I: Iterator<Item = (usize, u32)>>(
    start: impl Iterator<Item = Option<u32>>,
    next: impl Fn(usize) -> I,
) -> Vec<Option<u32>> {
    let mut least: Vec<Option<u32>> = start.collect();
    let mut pending: BinaryHeap<_> = (least.iter().enumerate())
        .filter_map(|(at, first)| Some(Reverse((first.as_ref().copied()?, at))))
        .collect();
    while let Some(Reverse((first, at))) = pending.pop() {
        if least[at] != Some(first) {
            continue;
        }
        for (to, takes) in next(at) {
            let reached = first.saturating_add(takes);
            if least[to].is_none_or(|known| reached < known) {
                least[to] = Some(reached);
                pending.push(Reverse((reached, to)));
            }
        }
    }
    least
}
