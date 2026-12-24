//! Loops that do the same to every element of a packed word, as operations on
//! the whole word.
//!
//! A packed array is one word, so `y[k] = f(a[k])`, unrolled, writes that word
//! once per element: take one element out of `a`, compute `f` of it, clear its
//! place in `y` and put it there. LLVM never sees that 64 of those are one `f`
//! of 64 bits.
//!
//! This pass traces each *bit* of the written word to the bits it depends on,
//! as `and`/`xor` gates, through every write, guard and inlined function on the
//! way. Seen from the bit it is for, `a[k]` in `y[k]` is always zero bits away,
//! so elements that are alike become the same expression over whole words,
//! whatever their type, width, order or number ([`words`]). Each expression is
//! computed once, and a mask picks the bits it is for.
//!
//! What cannot be traced (an adder, a call into C) is read as it stands, so the
//! result is never wrong, only no cheaper, and it is used only where it costs
//! less than the writes it replaces. Elements that depend on each other give an
//! expression each and so keep their own writes.
//!
//! A loop's result need not go to a signal: a local written by element and
//! then read by an expression (`integer(m)`, `m + k`, a function's return) is
//! the same chain of writes, and becomes the same words in its place.

use std::collections::{HashMap, HashSet};
use std::mem::Discriminant;

use super::process::{
    any_process_value_dependency, for_each_process_value_dependency, integer_words_width,
    process_instruction_values, process_terminator_values, remap_process_value_dependencies,
};
use super::*;
use crate::types::Ty;
use ProcessBinaryOp as Op;
use ProcessValueKind as Kind;

mod gates;
mod words;

use gates::{Bit, Functions, Gates};

/// Rewrite the element loops of every hardware process, and the scheduler's
/// view of them.
pub(crate) fn merge_element_loops(design: &mut Design) -> Result<(), derive::SchedulerError> {
    let loops = written_by_element(design);
    let ir = &design.process_ir;
    if loops.is_empty() && read_by_expressions(ir, &ir.processes).0.is_empty() {
        return Ok(());
    }
    let writers = writers(&design.process_ir);
    let mut processes = std::mem::take(&mut design.process_ir.processes);
    let mut arena = Arena::new(design);
    let mut changed = false;
    for loops in loops.chunk_by(|one, next| one.process == next.process) {
        let plans = loops
            .iter()
            .map(|writes| arena.plan(writes, writers[&writes.target].is_some()))
            .collect();
        for (writes, plan) in loops.iter().zip(arena.worthwhile(plans)) {
            let Some(plan) = plan else { continue };
            let guarded = plan.guarded;
            let value = arena.merge(writes, plan);
            writes.replace(&mut processes[writes.process], value, guarded);
            changed = true;
        }
    }
    // The values each of those writes now reads are known; what is left is
    // read by expressions.
    let start = arena.ir.values.len();
    let (roots, read) = read_by_expressions(arena.ir, &processes);
    let mut merged = HashMap::new();
    let mut replaced = HashMap::new();
    for root in roots {
        let name = arena.name(root);
        let operand = match merged.get(&name) {
            Some(operand) => *operand,
            None => {
                let operand = arena.in_place(name);
                merged.insert(name, operand);
                operand
            }
        };
        let Some(operand) = operand else { continue };
        let mut value = arena.ir.values[root.0 as usize].clone();
        value.kind = Kind::RawResize { operand };
        let layout = arena.ir.value_layouts.get(root.0 as usize).cloned();
        replaced.insert(root, arena.append(value, layout.flatten()));
    }
    if let Some(first) = replaced.keys().min_by_key(|root| root.0).copied() {
        let read = |value: ProcessValueId| read.contains(&value) || value.0 as usize >= start;
        let moved = arena.rebuild(replaced, first, read);
        for process in &mut processes {
            if !matches!(process.region, ProcessRegion::Procedural) {
                remap_reads(process, &moved);
            }
        }
        changed = true;
    }
    design.process_ir.processes = processes;
    if changed {
        derive_scheduler_forms(design)?;
    }
    Ok(())
}

/// One assignment of a hardware process.
struct Write {
    block: usize,
    guard: Option<ProcessValueId>,
    /// The signal, as this assignment names it.
    place: ProcessValueId,
    value: ProcessValueId,
}

/// What one process writes to one signal, in order.
struct Writes {
    process: usize,
    /// The first block whose writes have no guard of their own.
    start: usize,
    event: bool,
    target: SignalId,
    all: Vec<Write>,
}

impl Writes {
    /// `value` in the place of every write, under the guard of the last one or
    /// under none.
    fn replace(&self, process: &mut ProcessCfg, value: ProcessValueId, guarded: bool) {
        let place = |instruction: &ProcessInstruction| match instruction {
            ProcessInstruction::Assign { target, .. } => Some(*target),
            _ => None,
        };
        let last = self.all.last().expect("a signal is listed for its writes");
        let mut merged = None;
        let places: HashSet<_> = self.all.iter().map(|write| write.place).collect();
        for block in self.all.iter().map(|write| write.block) {
            process.blocks[block].instructions.retain(|instruction| {
                let place = place(instruction);
                if place == Some(last.place) {
                    merged = Some(instruction.clone());
                }
                !place.is_some_and(|place| places.contains(&place))
            });
        }
        let mut merged = merged.expect("the last write is in its block");
        if let ProcessInstruction::Assign { value: written, .. } = &mut merged {
            *written = value;
        }
        let block = if guarded { last.block } else { self.start };
        process.blocks[block].instructions.insert(0, merged);
    }
}

/// The signals that hardware processes write more than one part of at a time.
fn written_by_element(design: &Design) -> Vec<Writes> {
    let ir = &design.process_ir;
    let mut loops = Vec::new();
    for (index, process) in ir.processes.iter().enumerate() {
        let (start, event) = match process.region {
            ProcessRegion::Procedural => continue,
            ProcessRegion::Combinational => (process.entry.0 as usize, false),
            ProcessRegion::Event { body, .. } => (body.0 as usize, true),
        };
        let mut order = Vec::new();
        let mut writes: HashMap<SignalId, Vec<Write>> = HashMap::new();
        let mut visit = |block: usize, guard| {
            for instruction in &process.blocks[block].instructions {
                let ProcessInstruction::Assign { target, value, .. } = instruction else {
                    continue;
                };
                let Kind::Signal { signals, .. } = &ir.values[target.0 as usize].kind else {
                    continue;
                };
                let [signal] = signals[..] else { continue };
                let all = writes.entry(signal).or_insert_with(|| {
                    order.push(signal);
                    Vec::new()
                });
                all.push(Write {
                    block,
                    guard,
                    place: *target,
                    value: *value,
                });
            }
        };
        // The shape `derive` accepts: a line of blocks, some with one guarded
        // block beside them.
        let mut next = Some(start);
        while let Some(block) = next {
            visit(block, None);
            next = match process.blocks[block].terminator {
                ProcessTerminator::Goto(next) => Some(next.0 as usize),
                ProcessTerminator::Branch {
                    condition,
                    then_block,
                    else_block,
                } => {
                    visit(then_block.0 as usize, Some(condition));
                    Some(else_block.0 as usize)
                }
                _ => None,
            };
        }
        for target in order {
            let mut all = writes.remove(&target).expect("listed when first written");
            let signal = &design.signals[target.0 as usize];
            let plain = signal.range.is_none() && !signal.real && !signal.char;
            if signal.width > 1 && plain && all.iter().rev().any(|write| inserts(ir, write.value)) {
                all.shrink_to_fit();
                loops.push(Writes {
                    process: index,
                    start,
                    event,
                    target,
                    all,
                });
            }
        }
    }
    loops
}

/// The results of element loops that hardware processes read other than by
/// writing them to a signal: each element write that follows another
/// ([`written_over`]) and is read by more than the write after it, the
/// latest first, so that a loop is tried before the loops it reads. With
/// them, every value those processes read.
fn read_by_expressions(
    ir: &ProcessIr,
    processes: &[ProcessCfg],
) -> (Vec<ProcessValueId>, HashSet<ProcessValueId>) {
    let kind = |id: ProcessValueId| &ir.values[id.0 as usize].kind;
    let mut seen = HashSet::new();
    let mut whole = HashSet::new();
    for process in processes {
        if matches!(process.region, ProcessRegion::Procedural) {
            continue;
        }
        let mut pending: Vec<_> = process
            .blocks
            .iter()
            .flat_map(|block| {
                let read = block
                    .instructions
                    .iter()
                    .flat_map(process_instruction_values);
                read.chain(process_terminator_values(&block.terminator))
            })
            .collect();
        whole.extend(pending.iter().copied());
        while let Some(value) = pending.pop() {
            if seen.insert(value) {
                for_each_process_value_dependency(kind(value), |operand| pending.push(operand));
            }
        }
    }
    // Operands first: a value is computed only from those before it.
    let mut order: Vec<_> = seen.iter().copied().collect();
    order.sort_unstable_by_key(|value| value.0);
    let mut prior = HashMap::new();
    // The values that read the one a write starts from as part of it.
    let mut within = HashSet::new();
    let mut nodes = Vec::new();
    for &value in &order {
        nodes.clear();
        if let Some(over) = written_over(ir, value, &prior, &mut nodes) {
            prior.insert(value, over);
            within.extend(nodes.iter().map(|node| (*node, over)));
        }
    }
    for &value in &order {
        for_each_process_value_dependency(kind(value), |operand| {
            if !within.contains(&(value, operand)) {
                whole.insert(operand);
            }
        });
    }
    let mut roots: Vec<_> = whole
        .into_iter()
        .filter(|value| {
            prior
                .get(value)
                .is_some_and(|over| prior.contains_key(over))
        })
        .collect();
    roots.sort_unstable_by_key(|value| std::cmp::Reverse(value.0));
    (roots, seen)
}

/// The value an element write changes part of, if `value` is one:
/// `(prior and clear) or (part << at)`, or that or `prior` as a guard
/// chooses. `prior` has the writes among the values before; `nodes` gets
/// the values of this one that may read what it changes, but for those of
/// a write it chooses, which are known already.
fn written_over(
    ir: &ProcessIr,
    value: ProcessValueId,
    prior: &HashMap<ProcessValueId, ProcessValueId>,
    nodes: &mut Vec<ProcessValueId>,
) -> Option<ProcessValueId> {
    let kind = |id: ProcessValueId| &ir.values[id.0 as usize].kind;
    let over = match *kind(value) {
        Kind::Select {
            then_value,
            else_value,
            ..
        } => {
            if prior.get(&then_value) == Some(&else_value) {
                else_value
            } else if prior.get(&else_value) == Some(&then_value) {
                then_value
            } else {
                return None;
            }
        }
        Kind::Binary {
            operation: Op::Or,
            left,
            right,
        } if matches!(
            kind(right),
            Kind::Binary {
                operation: Op::Shl,
                ..
            }
        ) =>
        {
            nodes.push(right);
            match *kind(left) {
                Kind::Binary {
                    operation: Op::And,
                    left: over,
                    right: clear,
                } if matches!(kind(clear), Kind::Number(_)) => {
                    nodes.push(left);
                    over
                }
                _ => left,
            }
        }
        _ => return None,
    };
    nodes.push(value);
    Some(over)
}

/// Read `moved[v]` in place of each value `v` a process reads.
fn remap_reads(process: &mut ProcessCfg, moved: &HashMap<ProcessValueId, ProcessValueId>) {
    let remap = |value: &mut ProcessValueId| {
        if let Some(new) = moved.get(value) {
            *value = *new;
        }
    };
    for block in &mut process.blocks {
        for instruction in &mut block.instructions {
            match instruction {
                ProcessInstruction::Declare { initializer, .. } => {
                    initializer.iter_mut().for_each(remap);
                }
                ProcessInstruction::Assign { target, value, .. } => {
                    remap(target);
                    remap(value);
                }
                ProcessInstruction::Schedule {
                    target,
                    value,
                    delay,
                    ..
                } => [target, value, delay].into_iter().for_each(remap),
                ProcessInstruction::Runtime {
                    arguments, format, ..
                } => {
                    arguments.iter_mut().for_each(remap);
                    for part in format.iter_mut().flatten() {
                        if let ProcessFormatPart::Value { value, .. } = part {
                            remap(value);
                        }
                    }
                }
            }
        }
        match &mut block.terminator {
            ProcessTerminator::Return { value, .. } => value.iter_mut().for_each(remap),
            ProcessTerminator::Branch { condition, .. } => remap(condition),
            ProcessTerminator::Match { scrutinee, .. } => remap(scrutinee),
            ProcessTerminator::For { iterable, .. } => remap(iterable),
            ProcessTerminator::Suspend { arguments, .. } => arguments.iter_mut().for_each(remap),
            ProcessTerminator::Goto(_)
            | ProcessTerminator::Stop { .. }
            | ProcessTerminator::Finish { .. } => {}
        }
    }
}

/// Whether a value puts two or more parts in a word, one after the other.
fn inserts(ir: &ProcessIr, value: ProcessValueId) -> bool {
    let kind = |id: ProcessValueId| &ir.values[id.0 as usize].kind;
    let mut pending = vec![value];
    let mut found = 0;
    // Enough to see past an operator on the results of two functions.
    for _ in 0..32 {
        let Some(value) = pending.pop() else { break };
        match *kind(value) {
            Kind::InlineCall { operand, .. }
            | Kind::RawResize { operand }
            | Kind::BitSlice { base: operand, .. }
            | Kind::Unary { operand, .. } => pending.push(operand),
            Kind::Select {
                then_value,
                else_value,
                ..
            } => pending.extend([else_value, then_value]),
            Kind::Binary {
                ref operation,
                left,
                right,
            } => match operation {
                Op::Or
                    if matches!(
                        kind(right),
                        Kind::Binary {
                            operation: Op::Shl,
                            ..
                        }
                    ) =>
                {
                    found += 1;
                    if found == 2 {
                        return true;
                    }
                    pending.push(left);
                }
                Op::And | Op::Or | Op::Xor => pending.extend([right, left]),
                _ => {}
            },
            _ => {}
        }
    }
    false
}

/// Every signal a process writes, with the process if it is the only one.
fn writers(ir: &ProcessIr) -> HashMap<SignalId, Option<usize>> {
    let mut writers = HashMap::new();
    for (index, process) in ir.processes.iter().enumerate() {
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            let (ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. }) = instruction
            else {
                continue;
            };
            // A place read inside an index counts too, which is only careful.
            for signal in ir.signal_reads(*target).unwrap_or_default() {
                writers
                    .entry(signal)
                    .and_modify(|writer| {
                        if *writer != Some(index) {
                            *writer = None;
                        }
                    })
                    .or_insert(Some(index));
            }
        }
    }
    writers
}

/// What a signal is written, and words that give the same.
struct Plan {
    root: ProcessValueId,
    /// Whether the words need the guard of the last write.
    guarded: bool,
    words: Option<words::Words>,
}

/// Equal for values that are computed the same way from the same ones.
#[derive(PartialEq, Eq, Hash)]
enum Key {
    /// Equal to nothing else.
    Only(ProcessValueId),
    Number(Vec<u64>),
    Signal(SignalId, ProcessSignalState),
    Slice(ProcessValueId, u32, u32),
    Call(ProcessValueId),
    Resize(ProcessValueId),
    Not(ProcessValueId),
    Binary(Discriminant<Op>, ProcessValueId, ProcessValueId),
    Select([ProcessValueId; 3]),
}

/// The value arena, where equal values have one name.
struct Arena<'d> {
    signals: &'d [Signal],
    /// The two's-complement vector families.
    signed_families: &'d HashSet<crate::resolve::DefId>,
    tables: &'d [LookupTable],
    ir: &'d mut ProcessIr,
    /// Whether computing a value can fail or have an effect.
    acts: Vec<bool>,
    /// The first value equal to each, once asked for.
    same: Vec<Option<ProcessValueId>>,
    first: HashMap<(Key, Option<u32>, Option<u32>, bool), ProcessValueId>,
}

impl<'d> Arena<'d> {
    fn new(design: &'d mut Design) -> Self {
        let mut arena = Self {
            signals: &design.signals,
            signed_families: &design.signed_families,
            tables: &design.lookup_tables,
            acts: Vec::with_capacity(design.process_ir.values.len()),
            same: Vec::new(),
            ir: &mut design.process_ir,
            first: HashMap::new(),
        };
        arena.grow();
        arena
    }

    /// Know the values added since.
    fn grow(&mut self) {
        for value in &self.ir.values[self.acts.len()..] {
            let acts = matches!(
                value.kind,
                Kind::CheckedIndex { .. } | Kind::ForeignCall { .. } | Kind::HostCall { .. }
            ) || any_process_value_dependency(&value.kind, |operand| {
                self.acts[operand.0 as usize]
            });
            self.acts.push(acts);
        }
        self.same.resize(self.acts.len(), None);
    }

    fn kind(&self, id: ProcessValueId) -> &Kind {
        &self.ir.values[id.0 as usize].kind
    }

    fn width(&self, id: ProcessValueId) -> Option<u32> {
        self.ir.values[id.0 as usize].bit_width
    }

    fn acts(&self, id: ProcessValueId) -> bool {
        self.acts[id.0 as usize]
    }

    /// The name of a value whose operands are named, once [`Self::name`]d.
    fn same(&self, id: ProcessValueId) -> ProcessValueId {
        self.same[id.0 as usize].unwrap_or(id)
    }

    /// Name a value and all it is computed from.
    fn name(&mut self, id: ProcessValueId) -> ProcessValueId {
        let mut pending = vec![id];
        while let Some(&id) = pending.last() {
            let known = pending.len();
            if self.same[id.0 as usize].is_none() {
                for_each_process_value_dependency(self.kind(id), |operand| {
                    if self.same[operand.0 as usize].is_none() {
                        pending.push(operand);
                    }
                });
            }
            if pending.len() > known {
                continue;
            }
            pending.pop();
            if self.same[id.0 as usize].is_none() {
                let key = (
                    self.key(id),
                    self.width(id),
                    self.compared_width(id),
                    self.signed(id),
                );
                let first = *self.first.entry(key).or_insert(id);
                self.same[id.0 as usize] = Some(first);
            }
        }
        self.same(id)
    }

    fn key(&self, id: ProcessValueId) -> Key {
        match *self.kind(id) {
            Kind::Number(ProcessNumber::Integer(ref words)) => Key::Number(words.clone()),
            Kind::Signal { ref signals, state } if signals.len() == 1 => {
                Key::Signal(signals[0], state)
            }
            Kind::BitSlice { base, high, low } => Key::Slice(self.same(base), high, low),
            Kind::InlineCall { operand, .. } => Key::Call(self.same(operand)),
            Kind::RawResize { operand } => Key::Resize(self.same(operand)),
            Kind::Unary {
                operation: ProcessUnaryOp::Not,
                operand,
            } => Key::Not(self.same(operand)),
            Kind::Binary {
                ref operation,
                left,
                right,
            } if !matches!(operation, Op::Custom(_)) => Key::Binary(
                std::mem::discriminant(operation),
                self.same(left),
                self.same(right),
            ),
            Kind::Select {
                condition,
                then_value,
                else_value,
            } => Key::Select([condition, then_value, else_value].map(|id| self.same(id))),
            _ => Key::Only(id),
        }
    }

    fn layout(&self, id: ProcessValueId) -> Option<&LayoutKind> {
        let layout = self.ir.value_layouts.get(id.0 as usize)?.as_ref()?;
        Some(&layout.kind)
    }

    /// Whether the value itself says that a wider reader extends its sign.
    fn signed(&self, id: ProcessValueId) -> bool {
        let by_layout = match self.layout(id) {
            Some(LayoutKind::Scalar { domain, .. }) => *domain == ScalarDomain::Integer,
            Some(LayoutKind::Packed { signed, .. }) => *signed,
            _ => false,
        };
        let by_type = match &self.ir.values[id.0 as usize].ty {
            Some(Ty::Integer) => true,
            Some(Ty::Array {
                family: Some(family),
                ..
            }) => self.signed_families.contains(family),
            _ => false,
        };
        let by_signal = match self.kind(id) {
            Kind::Signal { signals, .. } => signals
                .iter()
                .any(|signal| self.signals[signal.0 as usize].integer),
            _ => false,
        };
        by_layout || by_type || by_signal
    }

    /// The width a comparison with this value is cut to, if it is a vector.
    fn compared_width(&self, id: ProcessValueId) -> Option<u32> {
        let value = &self.ir.values[id.0 as usize];
        if matches!(
            value.ty,
            Some(Ty::Array {
                family: Some(_),
                ..
            })
        ) {
            return value.bit_width;
        }
        if let Kind::InlineCall { operand, .. } = value.kind {
            if self.layout(id).is_none() {
                return match self.layout(operand) {
                    Some(LayoutKind::Packed { width, .. }) => Some(*width),
                    _ => self.compared_width(operand),
                };
            }
        }
        match self.layout(id) {
            Some(LayoutKind::Packed { width, .. }) => Some(*width),
            _ => None,
        }
    }

    /// A constant no wider than a word, as a number of bits.
    fn small(&self, id: ProcessValueId) -> Option<u32> {
        match self.kind(id) {
            Kind::Number(ProcessNumber::Integer(words)) => {
                let (low, high) = words.split_first()?;
                let low = u32::try_from(*low).ok()?;
                high.iter().all(|word| *word == 0).then_some(low)
            }
            _ => None,
        }
    }

    /// Add a value, or find the one it is equal to.
    fn push(&mut self, kind: Kind, width: u32) -> ProcessValueId {
        let mut span = None;
        any_process_value_dependency(&kind, |operand| {
            span = Some(self.ir.values[operand.0 as usize].span);
            !matches!(self.kind(operand), Kind::Number(_))
        });
        let span = span.unwrap_or(self.ir.values[0].span);
        self.append(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(width),
                kind,
            },
            None,
        )
    }

    fn append(&mut self, value: ProcessValue, layout: Option<SourceLayout>) -> ProcessValueId {
        let id = ProcessValueId(self.ir.values.len() as u32);
        self.ir.values.push(value);
        if !self.ir.value_layouts.is_empty() {
            self.ir.value_layouts.push(layout);
        }
        self.grow();
        let same = self.name(id);
        if same != id {
            self.ir.values.pop();
            if !self.ir.value_layouts.is_empty() {
                self.ir.value_layouts.pop();
            }
            self.acts.pop();
            self.same.pop();
        }
        same
    }

    fn constant(&mut self, words: &[u64]) -> ProcessValueId {
        let length = words
            .iter()
            .rposition(|word| *word != 0)
            .map_or(1, |at| at + 1);
        let words = words[..length].to_vec();
        let width = integer_words_width(&words).expect("a constant has a width");
        self.push(Kind::Number(ProcessNumber::Integer(words)), width)
    }

    /// One value for all that `writes` do, as words.
    fn plan(&mut self, writes: &Writes, alone: bool) -> Option<Plan> {
        // An unguarded write hides those before it.
        let all = &writes.all;
        let live = all.iter().rposition(|write| write.guard.is_none());
        let (hidden, live) = all.split_at(live.unwrap_or(0));
        for write in hidden {
            if self.acts(write.value) || write.guard.is_some_and(|guard| self.acts(guard)) {
                return None;
            }
        }
        let guards: Vec<_> = live
            .iter()
            .map(|write| write.guard.map(|guard| self.name(guard)))
            .collect();
        let last = live.last()?;
        let alike = guards.iter().all(|guard| *guard == guards[0]);
        let root = if alike {
            self.name(last.value)
        } else if writes.event && !alone {
            // Another process may write in the same step what this one keeps.
            return None;
        } else {
            let mut value = self.name(last.place);
            for (write, guard) in live.iter().zip(&guards) {
                let then_value = self.name(write.value);
                value = match *guard {
                    Some(condition) if self.width(then_value) == self.width(value) => {
                        let kind = Kind::Select {
                            condition,
                            then_value,
                            else_value: value,
                        };
                        self.push(kind, self.width(value)?)
                    }
                    Some(_) => return None,
                    None => then_value,
                };
            }
            value
        };
        let width = self.width(root)?;
        if width != self.signals[writes.target.0 as usize].width {
            return None;
        }
        let holds = guards[0].filter(|_| alike);
        let words = Trace::bits(self, root, width, holds)
            .and_then(|(gates, bits)| words::Words::new(self, &gates, &bits));
        Some(Plan {
            root,
            guarded: holds.is_some(),
            words,
        })
    }

    /// The plans of one process that make it smaller together. What one signal
    /// is computed from, another often is too (the bits of a vector and which
    /// of them are unknown): it is only saved if neither keeps its writes.
    fn worthwhile(&self, mut plans: Vec<Option<Plan>>) -> Vec<Option<Plan>> {
        let costs: Vec<_> = plans
            .iter()
            .map(|plan| Some(plan.as_ref()?.words.as_ref()?.cost(self)))
            .collect();
        let alone: Vec<_> = plans
            .iter()
            .map(|plan| plan.as_ref().map_or(0, |plan| self.cost(&[plan], &[])))
            .collect();
        let mut used: Vec<_> = (0..plans.len())
            .filter(|&at| costs[at].is_some_and(|cost| cost < alone[at]))
            .collect();
        while !used.is_empty() {
            let (mut new, mut kept) = (Vec::new(), Vec::new());
            for (at, plan) in plans.iter().enumerate() {
                let Some(plan) = plan else { continue };
                if used.contains(&at) {
                    &mut new
                } else {
                    &mut kept
                }
                .push(plan);
            }
            let cost: usize = used.iter().filter_map(|at| costs[*at]).sum();
            // LLVM makes less of the writes than this counts, by up to half.
            if 2 * cost < self.cost(&new, &kept) {
                break;
            }
            let least = used.iter().enumerate().min_by_key(|(_, &at)| {
                let cost = costs[at].unwrap_or(0).max(1);
                64 * alone[at] / cost
            });
            let least = least.map_or(0, |(index, _)| index);
            used.remove(least);
        }
        for (at, plan) in plans.iter_mut().enumerate() {
            if !used.contains(&at) {
                *plan = None;
            }
        }
        plans
    }

    /// About how many instructions are saved by replacing the writes of `new`
    /// where those of `kept` stay.
    fn cost(&self, new: &[&Plan], kept: &[&Plan]) -> usize {
        let mut seen = HashSet::new();
        self.visit(kept.iter().map(|plan| plan.root).collect(), &mut seen);
        for words in new.iter().filter_map(|plan| plan.words.as_ref()) {
            seen.extend(words.sources());
        }
        self.visit(new.iter().map(|plan| plan.root).collect(), &mut seen)
    }

    /// About how many instructions values take, with those they are computed
    /// from, but for the ones seen before.
    fn visit(&self, mut pending: Vec<ProcessValueId>, seen: &mut HashSet<ProcessValueId>) -> usize {
        let mut cost = 0;
        while let Some(id) = pending.pop() {
            let id = self.same(id);
            if !seen.insert(id) {
                continue;
            }
            for_each_process_value_dependency(self.kind(id), |operand| pending.push(operand));
            let words = self.width(id).unwrap_or(64).div_ceil(64) as usize;
            cost += match self.kind(id) {
                Kind::BitSlice { low: 0, .. }
                | Kind::Number(_)
                | Kind::Signal { .. }
                | Kind::InlineCall { .. }
                | Kind::RawResize { .. } => 0,
                Kind::BitSlice { .. } => 1,
                Kind::Binary {
                    operation: Op::Shl | Op::Shr,
                    ..
                } => 1,
                _ => words,
            };
        }
        cost
    }

    /// The words that give a value read by expressions, if they cost less
    /// than what it is computed from now.
    fn in_place(&mut self, value: ProcessValueId) -> Option<ProcessValueId> {
        if self.acts(value) {
            return None;
        }
        let width = self.width(value)?;
        let (gates, bits) = Trace::bits(self, value, width, None)?;
        let words = words::Words::new(self, &gates, &bits)?;
        let plan = Plan {
            root: value,
            guarded: false,
            words: Some(words),
        };
        let cost = plan.words.as_ref()?.cost(self);
        if cost >= self.cost(&[&plan], &[]) {
            return None;
        }
        let operand = plan.words?.merged(self);
        (self.same(operand) != value).then_some(operand)
    }

    /// `moved` with every value from `first` on that `read` asks for and that
    /// is computed from a moved one, moved: a value is computed only from
    /// those before it, so each is added again after the values it now reads.
    fn rebuild(
        &mut self,
        mut moved: HashMap<ProcessValueId, ProcessValueId>,
        first: ProcessValueId,
        read: impl Fn(ProcessValueId) -> bool,
    ) -> HashMap<ProcessValueId, ProcessValueId> {
        for at in first.0..self.ir.values.len() as u32 {
            let id = ProcessValueId(at);
            if moved.contains_key(&id) || !read(id) {
                continue;
            }
            let from = |operand| moved.contains_key(&operand);
            if !any_process_value_dependency(self.kind(id), from) {
                continue;
            }
            let mut value = self.ir.values[at as usize].clone();
            remap_process_value_dependencies(&mut value.kind, |operand| {
                moved.get(&operand).copied().unwrap_or(operand)
            });
            let layout = self.ir.value_layouts.get(at as usize).cloned();
            let copy = self.append(value, layout.flatten());
            moved.insert(id, copy);
        }
        moved
    }

    /// The value of a plan, as one of the kind the last write had.
    fn merge(&mut self, writes: &Writes, plan: Plan) -> ProcessValueId {
        let last = writes
            .all
            .last()
            .expect("a signal is listed for its writes");
        let words = plan.words.expect("only plans with words are worthwhile");
        let operand = words.merged(self);
        let mut value = self.ir.values[last.value.0 as usize].clone();
        value.kind = Kind::RawResize { operand };
        let layout = self.ir.value_layouts.get(last.value.0 as usize).cloned();
        self.append(value, layout.flatten())
    }
}

/// One bit of a value that is read as it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Source {
    word: ProcessValueId,
    bit: u32,
}

/// What each bit of a value depends on.
struct Trace<'a, 'd> {
    arena: &'a Arena<'d>,
    gates: Gates<Source>,
    /// A guard that holds wherever the value is used.
    holds: Option<ProcessValueId>,
    known: HashMap<(ProcessValueId, u32), Option<Bit>>,
    depth: u32,
    /// Steps left: a value whose bits each depend on all before is left alone.
    fuel: u32,
}

impl<'a, 'd> Trace<'a, 'd> {
    fn bits(
        arena: &'a Arena<'d>,
        value: ProcessValueId,
        width: u32,
        holds: Option<ProcessValueId>,
    ) -> Option<(Gates<Source>, Vec<Bit>)> {
        let mut trace = Self {
            arena,
            gates: Gates::new(),
            holds,
            known: HashMap::new(),
            depth: 0,
            fuel: 4096 + 256 * width,
        };
        let mut bits: Vec<_> = (0..width)
            .map(|at| trace.bit(value, at))
            .collect::<Option<_>>()?;
        if trace.fuel == 0 {
            return None;
        }
        let mut functions = Functions::new();
        for bit in &mut bits {
            *bit = functions.simplified(&mut trace.gates, *bit);
        }
        Some((trace.gates, bits))
    }

    /// Bit `at` of a value, as a reader of any width finds it.
    fn bit(&mut self, value: ProcessValueId, at: u32) -> Option<Bit> {
        let (value, at) = self.passed_on(self.arena.same(value), at);
        if let Some(known) = self.known.get(&(value, at)) {
            return *known;
        }
        self.fuel = self.fuel.saturating_sub(1);
        if self.fuel == 0 {
            return None;
        }
        self.depth += 1;
        let traced = (self.depth < 200)
            .then(|| self.computed(value, at))
            .flatten();
        self.depth -= 1;
        let bit = traced.or_else(|| {
            let own = self.arena.width(value).is_some_and(|width| at < width);
            (own && !self.arena.acts(value)).then(|| {
                self.gates.leaf(Source {
                    word: value,
                    bit: at,
                })
            })
        });
        self.known.insert((value, at), bit);
        bit
    }

    /// The value that a bit comes from unchanged: past the writes of other
    /// elements, and whatever only moves bits.
    fn passed_on(&self, mut value: ProcessValueId, mut at: u32) -> (ProcessValueId, u32) {
        loop {
            let next = match *self.arena.kind(value) {
                _ if self.extended(value, at) => return (value, at),
                Kind::InlineCall { operand, .. } => (operand, at),
                Kind::RawResize { operand } => {
                    let width = self.arena.width(value).min(self.arena.width(operand));
                    if width.is_none_or(|width| at >= width) {
                        return (value, at);
                    }
                    (operand, at)
                }
                Kind::BitSlice { base, high, low } => {
                    let inside = self.arena.width(base).is_some_and(|width| low + at < width);
                    if at > high - low || !inside {
                        return (value, at);
                    }
                    (base, low + at)
                }
                Kind::Binary {
                    operation: ref operation @ (Op::Shl | Op::Shr),
                    left,
                    right,
                } => match (operation, self.arena.small(right)) {
                    (Op::Shr, Some(by)) => (left, at + by),
                    (_, Some(by)) if at >= by => (left, at - by),
                    _ => return (value, at),
                },
                Kind::Binary { .. } => match self.kept(value, at) {
                    Some(kept) => (kept, at),
                    None => return (value, at),
                },
                Kind::Select {
                    condition,
                    then_value,
                    else_value,
                } => {
                    if self.holds == Some(self.arena.same(condition)) {
                        (then_value, at)
                    } else if self.leaves(then_value, at, else_value) {
                        (else_value, at)
                    } else {
                        return (value, at);
                    }
                }
                _ => return (value, at),
            };
            (value, at) = (self.arena.same(next.0), next.1);
        }
    }

    /// Whether `at` is above a value's own bits, and copies its sign there.
    fn extended(&self, value: ProcessValueId, at: u32) -> bool {
        self.arena.width(value).is_none_or(|width| at >= width) && self.arena.signed(value)
    }

    /// The operand an `and`, `or` or `xor` passes bit `at` of, the other being
    /// a constant there.
    fn kept(&self, value: ProcessValueId, at: u32) -> Option<ProcessValueId> {
        let Kind::Binary {
            ref operation,
            left,
            right,
        } = *self.arena.kind(value)
        else {
            return None;
        };
        let neutral = match operation {
            Op::And => true,
            Op::Or | Op::Xor => false,
            _ => return None,
        };
        if self.constant(right, at, 8) == Some(neutral) {
            Some(left)
        } else if self.constant(left, at, 8) == Some(neutral) {
            Some(right)
        } else {
            None
        }
    }

    /// Whether bit `at` of a guarded write is that of the value it writes to.
    fn leaves(&self, written: ProcessValueId, at: u32, other: ProcessValueId) -> bool {
        let other = self.arena.same(other);
        let mut value = self.arena.same(written);
        while value != other {
            if self.extended(value, at) {
                return false;
            }
            let Some(kept) = self.kept(value, at) else {
                return false;
            };
            value = self.arena.same(kept);
        }
        true
    }

    /// A bit that is the same whatever the signals hold, if that is cheap to
    /// see.
    fn constant(&self, value: ProcessValueId, at: u32, depth: u32) -> Option<bool> {
        if depth == 0 || self.extended(value, at) {
            return None;
        }
        let width = self.arena.width(value)?;
        let known = |value, at| self.constant(value, at, depth - 1);
        match *self.arena.kind(value) {
            Kind::Number(ProcessNumber::Integer(ref words)) => Some(word_bit(words, at)),
            Kind::Signal { .. } => (at >= width).then_some(false),
            Kind::BitSlice { high, low, .. } => (at > high - low).then_some(false),
            Kind::RawResize { operand } if at < width && self.arena.width(operand)? > at => {
                known(operand, at)
            }
            Kind::Binary {
                ref operation,
                left,
                right,
            } => match operation {
                Op::And if known(right, at) == Some(false) => Some(false),
                Op::And if known(left, at) == Some(false) => Some(false),
                Op::Or => match (known(left, at), known(right, at)) {
                    (Some(true), _) | (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                },
                Op::Shl => {
                    let by = self.arena.small(right)?;
                    at.checked_sub(by).map_or(Some(false), |at| known(left, at))
                }
                Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => (at > 0).then_some(false),
                _ => None,
            },
            Kind::Select {
                then_value,
                else_value,
                ..
            } => known(then_value, at).filter(|bit| known(else_value, at) == Some(*bit)),
            _ => None,
        }
    }

    /// Bit `at` of a value from the bits it is computed from; `None` if the
    /// value has to be read as it stands.
    fn computed(&mut self, value: ProcessValueId, at: u32) -> Option<Bit> {
        if self.extended(value, at) {
            return None;
        }
        let above = self.arena.width(value)? <= at;
        match *self.arena.kind(value) {
            Kind::Number(ProcessNumber::Integer(ref words)) => {
                Some(Bit::constant(word_bit(words, at)))
            }
            Kind::Signal { .. } if above => Some(Bit::ZERO),
            Kind::BitSlice { high, low, .. } if at > high - low => Some(Bit::ZERO),
            Kind::RawResize { operand } => {
                // An `integer` made `signed` keeps its sign; the rest get zeros.
                let cleared = above || !self.arena.signed(operand);
                cleared.then_some(Bit::ZERO)
            }
            Kind::TableLookup { .. } if above => Some(Bit::ZERO),
            Kind::TableLookup { table, index } => {
                let width = self.arena.width(index).filter(|width| *width <= 6)?;
                let index: Vec<_> = (0..width)
                    .map(|at| self.bit(index, at))
                    .collect::<Option<_>>()?;
                let entries = &self.arena.tables[table.0].values;
                let entry = |index: usize| {
                    entries
                        .get(index)
                        .is_some_and(|entry| word_bit(&[*entry], at))
                };
                Some(self.gates.table(&index, &entry))
            }
            Kind::Unary {
                operation: ProcessUnaryOp::Not,
                ..
            } if above => Some(Bit::ZERO),
            Kind::Unary {
                operation: ProcessUnaryOp::Not,
                operand,
            } => Some(self.bit(operand, at)?.not()),
            Kind::Binary {
                operation: Op::Shl,
                right,
                ..
            } => (at < self.arena.small(right)?).then_some(Bit::ZERO),
            Kind::Binary {
                ref operation,
                left,
                right,
            } => match operation {
                Op::And | Op::Or | Op::Xor => {
                    let bits = [left, right].map(|operand| self.bit(operand, at));
                    match (operation, bits) {
                        (Op::And, [Some(Bit::ZERO), _] | [_, Some(Bit::ZERO)]) => Some(Bit::ZERO),
                        (Op::And, [left, right]) => Some(self.gates.and(left?, right?)),
                        (Op::Or, [left, right]) => Some(self.gates.or(left?, right?)),
                        (_, [left, right]) => Some(self.gates.xor(left?, right?)),
                    }
                }
                Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                    if at > 0 {
                        return Some(Bit::ZERO);
                    }
                    self.compared(operation, left, right)
                }
                _ => None,
            },
            Kind::Select {
                condition,
                then_value,
                else_value,
            } => {
                if self.arena.width(condition) != Some(1) {
                    return None;
                }
                let condition = self.bit(condition, 0)?;
                if condition == Bit::ONE {
                    return self.bit(then_value, at);
                }
                if condition == Bit::ZERO {
                    return self.bit(else_value, at);
                }
                let then = self.bit(then_value, at)?;
                let other = self.bit(else_value, at)?;
                Some(self.gates.select(condition, then, other))
            }
            _ => None,
        }
    }

    fn compared(
        &mut self,
        operation: &Op,
        left: ProcessValueId,
        right: ProcessValueId,
    ) -> Option<Bit> {
        let arena = self.arena;
        let width = arena
            .compared_width(left)
            .or_else(|| arena.compared_width(right))
            .or_else(|| Some(arena.width(left)?.max(arena.width(right)?)))
            .filter(|width| *width <= 64)?;
        let mut pairs = Vec::new();
        for at in 0..width {
            pairs.push((self.bit(left, at)?, self.bit(right, at)?));
        }
        let gates = &mut self.gates;
        let (swapped, inverted) = match operation {
            Op::Eq | Op::Ne => {
                let equal: Vec<_> = pairs
                    .iter()
                    .map(|(left, right)| gates.xor(*left, *right).not())
                    .collect();
                let equal = gates.all_of(&equal);
                return Some(if matches!(operation, Op::Eq) {
                    equal
                } else {
                    equal.not()
                });
            }
            Op::Lt => (false, false),
            Op::Ge => (false, true),
            Op::Gt => (true, false),
            _ => (true, true),
        };
        let less = pairs.into_iter().fold(Bit::ZERO, |less, (left, right)| {
            let (left, right) = if swapped {
                (right, left)
            } else {
                (left, right)
            };
            let differ = gates.xor(left, right);
            gates.select(differ, right, less)
        });
        Some(if inverted { less.not() } else { less })
    }
}

fn word_bit(words: &[u64], at: u32) -> bool {
    words
        .get(at as usize / 64)
        .is_some_and(|word| word >> (at % 64) & 1 != 0)
}
