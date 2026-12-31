//! What a hardware item writes and reads, found from its process.
//!
//! The lints (latch, undriven, conflicting drivers, combinational loop) and
//! the resolution of an item's writes ask of each signal an item writes:
//! which bits, on every activation or only on some, under a clock edge or
//! not, and from which signals. An item is a CFG, so this walks it with what
//! is constant known: a `for` over a constant range runs once a value and
//! one over an array once an element, a branch on a constant takes its side,
//! and an index that folds names its element. What does not fold is the whole
//! of what it could be: a write through a run-time index may write any
//! element, and writes none of them for certain.
//!
//! The walk follows the structure the CFG was built from: the arms of a
//! branch run to the block they join at, a loop's body back to its head, and
//! a `break`, `continue` or `return` leaves for a block further out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use super::*;

/// Bits `high..=low` of a signal: `(signal, high, low)`.
pub(crate) type Part = (u32, u32, u32);

/// Bits `high..=low`, ascending and apart.
type Bits = Vec<(u32, u32)>;

/// One write of an item to a signal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ItemWrite {
    /// The signal written.
    pub signal: SignalId,
    /// The highest and lowest bit written.
    pub bits: (u32, u32),
    /// Whether exactly these bits are written: not where a run-time index
    /// picks one element of them.
    pub exact: bool,
    /// Whether the write is under a clock edge.
    pub clocked: bool,
    /// What the value, the place's indices and the conditions it is written
    /// under read of the signals' present values: one set for all the elements
    /// of an array written at once.
    pub reads: Reads,
    /// The assignment.
    pub span: crate::diag::Span,
}

/// What one hardware item's process writes and reads.
#[derive(Clone, Debug, Default)]
pub(crate) struct ItemFacts {
    /// Its writes, each place once.
    pub writes: Vec<ItemWrite>,
    /// The bits of each signal that every activation writes, outside a
    /// clocked branch.
    pub always: BTreeMap<u32, Bits>,
    /// Those, and the bits every activation writes an element of through
    /// an index that is not constant: such a write holds nothing back
    /// either, whichever element it is.
    pub reached: BTreeMap<u32, Bits>,
    /// Every signal it reads, in any state.
    pub reads: BTreeSet<u32>,
    /// The first loop over a range with a bound that is not constant: the
    /// `for` statement, and whether it is the first bound that is not.
    pub unbounded: Option<(crate::diag::Span, bool)>,
    /// Each index that a loop's value makes constant and that is outside
    /// the labels of what it selects from.
    pub outside: Vec<Outside>,
    /// A call that recurses with no end that folding what is constant
    /// finds: the call, and the function where the process names it.
    pub recursion: Option<(crate::diag::Span, Option<String>)>,
}

/// An index known where it is taken, outside the labels `left..right` of
/// the array it selects an element of, or of the vector it selects a `bit`
/// of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outside {
    pub span: crate::diag::Span,
    pub value: i64,
    pub labels: (i64, i64),
    pub bit: bool,
}

impl ItemFacts {
    /// Of a connection that gives `to` the value of `from`.
    pub(crate) fn copy(
        to: SignalId,
        from: SignalId,
        span: crate::diag::Span,
        design: &Design,
    ) -> Self {
        let bits = (signal_high(design, to.0), 0);
        let written = BTreeMap::from([(to.0, vec![bits])]);
        Self {
            writes: vec![ItemWrite {
                signal: to,
                bits,
                exact: true,
                clocked: false,
                reads: Rc::new(BTreeSet::from([(from.0, signal_high(design, from.0), 0)])),
                span,
            }],
            always: written.clone(),
            reached: written,
            reads: BTreeSet::from([from.0]),
            ..Self::default()
        }
    }

    /// What it writes of `from` it writes of `to`, a signal like it.
    pub(crate) fn redirect(&mut self, from: SignalId, to: SignalId) {
        for write in self.writes.iter_mut().filter(|write| write.signal == from) {
            write.signal = to;
        }
        for written in [&mut self.always, &mut self.reached] {
            if let Some(bits) = written.remove(&from.0) {
                written.insert(to.0, bits);
            }
        }
    }

    /// The signals written under a clock edge.
    pub(crate) fn registers(&self) -> Vec<SignalId> {
        let registers: BTreeSet<u32> = (self.writes.iter())
            .filter(|write| write.clocked)
            .map(|write| write.signal.0)
            .collect();
        registers.into_iter().map(SignalId).collect()
    }

    /// The signals written, and never under a clock edge.
    pub(crate) fn continuous(&self) -> Vec<SignalId> {
        let registers = self.registers();
        let written: BTreeSet<u32> = (self.writes.iter())
            .map(|write| write.signal.0)
            .filter(|signal| {
                registers
                    .binary_search_by_key(signal, |register| register.0)
                    .is_err()
            })
            .collect();
        written.into_iter().map(SignalId).collect()
    }

    /// The bits written of each signal that is only written in part.
    pub(crate) fn parts(&self, design: &Design) -> Vec<(SignalId, Vec<(u32, u32)>)> {
        let mut written: BTreeMap<u32, Bits> = BTreeMap::new();
        for write in &self.writes {
            add_bits(written.entry(write.signal.0).or_default(), write.bits);
        }
        (written.into_iter())
            .filter(|(signal, bits)| bits.as_slice() != [(signal_high(design, *signal), 0)])
            .map(|(signal, bits)| (SignalId(signal), bits))
            .collect()
    }
}

/// The highest bit of a signal.
fn signal_high(design: &Design, signal: u32) -> u32 {
    (design.signals.get(signal as usize)).map_or(0, |signal| signal.width.max(1) - 1)
}

/// `bits` with `(high, low)` among them.
pub(crate) fn add_bits(bits: &mut Bits, (mut high, mut low): (u32, u32)) {
    bits.retain(|&(h, l)| {
        let apart = l > high.saturating_add(1) || low > h.saturating_add(1);
        if !apart {
            high = high.max(h);
            low = low.min(l);
        }
        apart
    });
    let at = bits.partition_point(|&(_, l)| l < low);
    bits.insert(at, (high, low));
}

/// The bits in both.
fn common_bits(a: &Bits, b: &Bits) -> Bits {
    let mut common = Vec::new();
    for &(ah, al) in a {
        for &(bh, bl) in b {
            let (high, low) = (ah.min(bh), al.max(bl));
            if low <= high {
                common.push((high, low));
            }
        }
    }
    common.sort_by_key(|&(_, low)| low);
    common
}

pub(crate) type Reads = Rc<BTreeSet<Part>>;

/// What is left of `part` beside the bits `taken`.
fn without(part: Part, taken: &[Part]) -> Vec<Part> {
    let mut left = vec![part];
    for &(signal, high, low) in taken {
        left = (left.into_iter())
            .flat_map(|(at, top, bottom)| {
                if at != signal || high < bottom || low > top {
                    return vec![(at, top, bottom)];
                }
                let above = (top > high).then(|| (at, top, high + 1));
                let below = (bottom < low).then(|| (at, low - 1, bottom));
                above.into_iter().chain(below).collect()
            })
            .collect();
    }
    left
}

fn union(a: &Reads, b: &Reads) -> Reads {
    if b.is_empty() || Rc::ptr_eq(a, b) {
        return a.clone();
    }
    if a.is_empty() {
        return b.clone();
    }
    if b.is_subset(a) {
        return a.clone();
    }
    Rc::new(a.union(b).copied().collect())
}

/// What is known of a value: the integer it is, if it folds, and what it
/// reads.
#[derive(Clone, Default)]
struct Known {
    value: Option<i64>,
    reads: Reads,
    /// Whether it reads no local, and so is the same wherever it is read.
    fixed: bool,
}

/// What holds where the walk stands.
#[derive(Clone, Default)]
struct State {
    locals: HashMap<u32, Known>,
    always: BTreeMap<u32, Bits>,
    reached: BTreeMap<u32, Bits>,
    /// What a recursive call has saved of its caller's activation, the
    /// last saved last.
    frames: Vec<Known>,
}

/// The bits of each signal in both.
fn common(a: &BTreeMap<u32, Bits>, b: &BTreeMap<u32, Bits>) -> BTreeMap<u32, Bits> {
    (a.iter())
        .filter_map(|(signal, bits)| {
            let common = common_bits(bits, b.get(signal)?);
            (!common.is_empty()).then_some((*signal, common))
        })
        .collect()
}

impl State {
    /// What holds where two paths join.
    fn join(mut self, other: State) -> State {
        self.locals.retain(|local, known| {
            let Some(theirs) = other.locals.get(local) else {
                return false;
            };
            if known.value != theirs.value {
                known.value = None;
            }
            known.reads = union(&known.reads, &theirs.reads);
            true
        });
        self.always = common(&self.always, &other.always);
        self.reached = common(&self.reached, &other.reached);
        // Paths of other depths: what is saved is not known.
        if self.frames.len() != other.frames.len() {
            self.frames.clear();
        }
        for (known, theirs) in self.frames.iter_mut().zip(&other.frames) {
            if known.value != theirs.value {
                known.value = None;
            }
            known.reads = union(&known.reads, &theirs.reads);
        }
        self
    }
}

fn join_some(a: Option<State>, b: Option<State>) -> Option<State> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.join(b)),
        (a, b) => a.or(b),
    }
}

/// A condition the walk is under.
struct Guard {
    reads: Reads,
    clocked: bool,
}

/// The signals a place names, and the bits of the one it narrows to.
struct Place<'a> {
    leaves: Vec<SignalId>,
    layout: Option<&'a SourceLayout>,
    /// `(offset, width)` within the only leaf.
    within: Option<(u32, u32)>,
    exact: bool,
    /// Whether it is in an element of an array of vectors or structs, which
    /// keeps its leaves as `storage::stored_leaves` lays them out.
    stored: bool,
    /// The lowest bit and the elements of the vector it is part of, where
    /// that keeps its codes above its value plane.
    vector: Option<(u32, u32)>,
    /// Where an index in an array of vectors or structs is not known, `within`
    /// is in its first element, and the same of each of the others.
    every: Option<Every>,
    /// How many leaves each element takes, where the place is some element
    /// of an array of separate signals: the same part of every one.
    each: usize,
}

/// The elements a place takes one of, not known which.
struct Every {
    /// The outermost array indexed so, `(offset, width)`.
    array: (u32, u32),
    /// The bits from an element to the next and how many there are, of each
    /// array indexed so.
    steps: Vec<(u32, u32)>,
}

/// The most places a write at an unknown index is told apart as; one that
/// may be at more takes all of its array.
const PLACES: u64 = 1024;

/// The block every path from each block reaches, if one does.
fn joins(process: &ProcessCfg) -> Vec<Option<u32>> {
    let count = process.blocks.len();
    let exit = count;
    let successors = |block: usize| -> Vec<usize> {
        let at = |block: &ProcessBlockId| block.0 as usize;
        match &process.blocks[block].terminator {
            ProcessTerminator::Goto(next) => vec![at(next)],
            ProcessTerminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![at(then_block), at(else_block)],
            ProcessTerminator::Match { arms, fallback, .. } => (arms.iter())
                .map(|arm| at(&arm.block))
                .chain(fallback.as_ref().map(at))
                .collect(),
            ProcessTerminator::For { body, exit, .. } => vec![at(body), at(exit)],
            ProcessTerminator::Suspend {
                operation, resume, ..
            } => std::iter::once(at(resume))
                .chain(operation.timeout().as_ref().map(at))
                .collect(),
            _ => vec![exit],
        }
    };
    let next: Vec<Vec<usize>> = (0..count)
        .map(|block| {
            let mut next = successors(block);
            next.retain(|block| *block <= count);
            next
        })
        .collect();
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); count + 1];
    for (block, next) in next.iter().enumerate() {
        for &after in next {
            before[after].push(block);
        }
    }
    // Blocks from the exit back, each after what it reaches the exit by.
    let mut order = Vec::with_capacity(count + 1);
    let mut seen = vec![false; count + 1];
    let mut pending = vec![(exit, 0usize)];
    seen[exit] = true;
    while let Some((block, at)) = pending.pop() {
        match before[block].get(at) {
            Some(&earlier) => {
                pending.push((block, at + 1));
                if !seen[earlier] {
                    seen[earlier] = true;
                    pending.push((earlier, 0));
                }
            }
            None => order.push(block),
        }
    }
    let mut number = vec![usize::MAX; count + 1];
    for (at, &block) in order.iter().enumerate() {
        number[block] = at;
    }
    let mut join: Vec<Option<usize>> = vec![None; count + 1];
    join[exit] = Some(exit);
    let meet = |join: &[Option<usize>], mut a: usize, mut b: usize| {
        while a != b {
            while number[a] < number[b] {
                a = join[a].unwrap_or(exit);
            }
            while number[b] < number[a] {
                b = join[b].unwrap_or(exit);
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &block in order.iter().rev().skip(1) {
            let mut found: Option<usize> = None;
            for &after in &next[block] {
                if join[after].is_some() {
                    found = Some(match found {
                        Some(found) => meet(&join, found, after),
                        None => after,
                    });
                }
            }
            if found.is_some() && join[block] != found {
                join[block] = found;
                changed = true;
            }
        }
    }
    (join[..count].iter())
        .map(|join| {
            join.filter(|block| *block != exit)
                .map(|block| block as u32)
        })
        .collect()
}

struct Walk<'a> {
    process: &'a ProcessCfg,
    ir: &'a ProcessIr,
    design: &'a Design,
    joins: Vec<Option<u32>>,
    /// What is known of the values that read no local.
    fixed: HashMap<u32, Known>,
    /// What is known of the others, until a local is written.
    moving: HashMap<u32, Known>,
    /// Whether each condition reads an event.
    edges: HashMap<u32, bool>,
    writes: Vec<ItemWrite>,
    /// What every activation has written where each path returns, and
    /// what it has reached.
    ends: Vec<(BTreeMap<u32, Bits>, BTreeMap<u32, Bits>)>,
    unbounded: Option<(crate::diag::Span, bool)>,
    outside: Vec<Outside>,
    /// The shared function each value is a call of, as an index of
    /// `ir.calls`.
    calls: &'a HashMap<u32, usize>,
    /// The branches the walk is in an arm of.
    open: Vec<u32>,
    /// The recursive call that saved a frame last.
    saved: Option<crate::diag::Span>,
    recursion: Option<(crate::diag::Span, Option<String>)>,
    steps: u32,
    /// Take nothing as constant: every branch both ways, every loop once.
    coarse: bool,
}

/// The blocks a walk may visit before it takes nothing as constant.
const STEPS: u32 = 200_000;

/// How deep a shared function's calls may nest before its recursion is
/// taken to have no end, and the values one call's folding may visit.
const DEPTH: u32 = 256;
const CALL_STEPS: u32 = 100_000;

/// The value each call of a shared function is, as an index of `ir.calls`.
pub(crate) fn shared_calls(ir: &ProcessIr) -> HashMap<u32, usize> {
    let calls = ir.calls.iter().enumerate();
    calls.map(|(index, call)| (call.value.0, index)).collect()
}

/// The facts of `process`, a hardware item of `design` whose values are in
/// `ir`, with `calls` its [`shared_calls`].
pub(crate) fn item_facts(
    process: &ProcessCfg,
    ir: &ProcessIr,
    design: &Design,
    calls: &HashMap<u32, usize>,
) -> ItemFacts {
    let walk = |coarse: bool| {
        let mut walk = Walk {
            process,
            ir,
            design,
            joins: joins(process),
            fixed: HashMap::new(),
            moving: HashMap::new(),
            edges: HashMap::new(),
            writes: Vec::new(),
            ends: Vec::new(),
            unbounded: None,
            outside: Vec::new(),
            calls,
            open: Vec::new(),
            saved: None,
            recursion: None,
            steps: 0,
            coarse,
        };
        let entry = process.entry.0;
        let left = walk.run(entry, &mut Vec::new(), State::default(), &mut Vec::new());
        debug_assert!(left.is_empty() || walk.steps > STEPS);
        walk
    };
    let mut walked = walk(false);
    if walked.steps > STEPS {
        walked = walk(true);
    }
    let mut always: Option<(BTreeMap<u32, Bits>, BTreeMap<u32, Bits>)> = None;
    for end in std::mem::take(&mut walked.ends) {
        always = Some(match always {
            Some((always, reached)) => (common(&always, &end.0), common(&reached, &end.1)),
            None => end,
        });
    }
    let (always, reached) = always.unwrap_or_default();
    // Each place once, with everything any write of it reads.
    let mut writes: Vec<ItemWrite> = Vec::new();
    let mut found: HashMap<(u32, (u32, u32), bool, bool), usize> = HashMap::new();
    for write in std::mem::take(&mut walked.writes) {
        let key = (write.signal.0, write.bits, write.exact, write.clocked);
        match found.get(&key) {
            Some(&at) => {
                writes[at].reads = union(&writes[at].reads, &write.reads);
            }
            None => {
                found.insert(key, writes.len());
                writes.push(write);
            }
        }
    }
    // Every signal a value, a condition or an index reads. The place a write
    // names is not read by being written.
    fn indices(place: ProcessValueId, ir: &ProcessIr, roots: &mut Vec<ProcessValueId>) {
        match ir.values.get(place.0 as usize).map(|value| &value.kind) {
            Some(ProcessValueKind::Index { base, index }) => {
                roots.push(*index);
                indices(*base, ir, roots);
            }
            Some(
                ProcessValueKind::Field { base, .. }
                | ProcessValueKind::PackedSlice { base, .. }
                | ProcessValueKind::BitSlice { base, .. },
            ) => indices(*base, ir, roots),
            Some(ProcessValueKind::Concat(parts)) => {
                for part in parts {
                    indices(*part, ir, roots);
                }
            }
            Some(ProcessValueKind::Signal { .. }) | None => {}
            Some(_) => roots.push(place),
        }
    }
    let mut roots = Vec::new();
    for block in &process.blocks {
        for instruction in &block.instructions {
            match instruction {
                ProcessInstruction::Assign { target, value, .. } => {
                    roots.push(*value);
                    indices(*target, ir, &mut roots);
                }
                ProcessInstruction::Schedule {
                    target,
                    value,
                    delay,
                    ..
                } => {
                    roots.extend([*value, *delay]);
                    indices(*target, ir, &mut roots);
                }
                other => roots.extend(process_instruction_values(other)),
            }
        }
        roots.extend(process_terminator_values(&block.terminator));
    }
    let mut reads = BTreeSet::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = roots.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(value) = ir.values.get(id.0 as usize) else {
            continue;
        };
        if let ProcessValueKind::Signal { signals, .. } = &value.kind {
            reads.extend(signals.iter().map(|signal| signal.0));
        }
        // A struct update reads of its base what no field replaces.
        if let ProcessValueKind::Construct {
            fields,
            spread: Some(base),
            ..
        } = &value.kind
        {
            let state = State::default();
            let whole = (walked.place(*base, &state)).filter(|found| found.exact);
            if let Some(whole) = whole {
                let mut replaced = Vec::new();
                for field in fields {
                    roots.extend(field.value);
                    let place = (field.name.as_deref())
                        .zip(walked.place(*base, &state))
                        .and_then(|(name, found)| walked.field(found, name))
                        .filter(|place| place.exact);
                    if let Some(place) = place {
                        replaced.extend(walked.parts(&place));
                    }
                }
                let kept =
                    (walked.parts(&whole).into_iter()).flat_map(|part| without(part, &replaced));
                reads.extend(kept.map(|(signal, _, _)| signal));
                indices(*base, ir, &mut roots);
                continue;
            }
        }
        for_each_process_value_dependency(&value.kind, |operand| roots.push(operand));
    }
    ItemFacts {
        writes,
        always,
        reached,
        reads,
        unbounded: walked.unbounded,
        outside: walked.outside,
        recursion: walked.recursion,
    }
}

impl<'a> Walk<'a> {
    /// Walk from `block` until a block of `stops`, with `state` holding and
    /// under `guards`. Gives what holds at each stop reached; a path that
    /// returns ends in `self.ends`.
    fn run(
        &mut self,
        mut block: u32,
        stops: &mut Vec<u32>,
        mut state: State,
        guards: &mut Vec<Guard>,
    ) -> BTreeMap<u32, State> {
        let mut reached: BTreeMap<u32, State> = BTreeMap::new();
        let reach = |reached: &mut BTreeMap<u32, State>, at: u32, state: State| {
            let joined = match reached.remove(&at) {
                Some(earlier) => earlier.join(state),
                None => state,
            };
            reached.insert(at, joined);
        };
        loop {
            if stops.contains(&block) {
                reach(&mut reached, block, state);
                return reached;
            }
            self.steps += 1;
            if self.steps > STEPS {
                // A function that does nothing but call itself has no branch
                // to come round to.
                if let Some(call) = self.saved.filter(|_| !state.frames.is_empty()) {
                    self.recursion.get_or_insert((call, None));
                }
                return reached;
            }
            let process = self.process;
            let Some(cfg) = process.blocks.get(block as usize) else {
                return reached;
            };
            self.moving.clear();
            for instruction in &cfg.instructions {
                self.execute(instruction, &mut state, guards);
            }
            match &cfg.terminator {
                ProcessTerminator::Goto(next) => block = next.0,
                ProcessTerminator::Suspend { resume, .. } => block = resume.0,
                ProcessTerminator::Return { .. } => {
                    self.ends.push((state.always, state.reached));
                    return reached;
                }
                ProcessTerminator::Branch {
                    condition,
                    then_block,
                    else_block,
                } => {
                    let known = self.known(*condition, &state);
                    if let Some(value) = known.value.filter(|_| !self.coarse) {
                        block = if value != 0 {
                            then_block.0
                        } else {
                            else_block.0
                        };
                        continue;
                    }
                    if !self.enter(block) {
                        return reached;
                    }
                    let join = self.joins[block as usize];
                    let clocked = self.edge(*condition);
                    let arms = [then_block.0, else_block.0];
                    let joined = self.arms(&arms, join, known.reads, clocked, state, stops, guards);
                    self.open.pop();
                    match joined {
                        (Some(next), left) => {
                            for (at, state) in left {
                                reach(&mut reached, at, state);
                            }
                            state = next;
                            block = join.expect("a state at the join");
                        }
                        (None, left) => {
                            for (at, state) in left {
                                reach(&mut reached, at, state);
                            }
                            return reached;
                        }
                    }
                }
                ProcessTerminator::Match {
                    scrutinee,
                    arms,
                    fallback,
                    covered,
                } => {
                    let known = self.known(*scrutinee, &state);
                    if !self.enter(block) {
                        return reached;
                    }
                    let join = self.joins[block as usize];
                    // Arms that name every value leave none for the fallback.
                    let arms: Vec<u32> = (arms.iter().map(|arm| arm.block.0))
                        .chain(fallback.filter(|_| !covered).map(|block| block.0))
                        .collect();
                    let joined = self.arms(&arms, join, known.reads, false, state, stops, guards);
                    self.open.pop();
                    match joined {
                        (Some(next), left) => {
                            for (at, state) in left {
                                reach(&mut reached, at, state);
                            }
                            state = next;
                            block = join.expect("a state at the join");
                        }
                        (None, left) => {
                            for (at, state) in left {
                                reach(&mut reached, at, state);
                            }
                            return reached;
                        }
                    }
                }
                ProcessTerminator::For {
                    local,
                    iterable,
                    body,
                    exit,
                    span,
                } => {
                    let (after, left) = self.repeat(
                        block,
                        (local.0, *iterable, body.0, exit.0, *span),
                        state,
                        stops,
                        guards,
                    );
                    for (at, state) in left {
                        reach(&mut reached, at, state);
                    }
                    match after {
                        Some(after) => {
                            state = after;
                            block = exit.0;
                        }
                        None => return reached,
                    }
                }
                _ => return reached,
            }
        }
    }

    /// Take the arms of the branch at `block`, unless the walk is in one of
    /// them already: a way round that no constant ends. Only a recursive
    /// call's frames make one in a hardware item, whose loops are `for`s.
    fn enter(&mut self, block: u32) -> bool {
        if self.open.contains(&block) {
            if let Some(call) = self.saved {
                self.recursion.get_or_insert((call, None));
            }
            return false;
        }
        self.open.push(block);
        true
    }

    /// Walk each of `arms` to `join` under a condition that reads `reads`.
    /// Gives what holds at the join, if a path reaches it, and at the stops
    /// further out that others left for.
    #[allow(clippy::too_many_arguments)]
    fn arms(
        &mut self,
        arms: &[u32],
        join: Option<u32>,
        reads: Reads,
        clocked: bool,
        state: State,
        stops: &mut Vec<u32>,
        guards: &mut Vec<Guard>,
    ) -> (Option<State>, BTreeMap<u32, State>) {
        guards.push(Guard { reads, clocked });
        stops.extend(join);
        let mut joined: Option<State> = None;
        let mut left: BTreeMap<u32, State> = BTreeMap::new();
        for &arm in arms {
            for (at, state) in self.run(arm, stops, state.clone(), guards) {
                if Some(at) == join {
                    joined = join_some(joined, Some(state));
                } else {
                    let state = join_some(left.remove(&at), Some(state));
                    left.extend(state.map(|state| (at, state)));
                }
            }
        }
        if join.is_some() {
            stops.pop();
        }
        guards.pop();
        self.moving.clear();
        // The join may be a stop further out as well: a branch that ends a
        // loop's body joins at the loop's head.
        (joined, left)
    }

    /// Walk the loop at `head`: `(local, iterable, body, exit, span)`. Gives
    /// what holds at its exit, and at the stops further out that a path
    /// left for.
    fn repeat(
        &mut self,
        head: u32,
        (local, iterable, body, exit, span): (u32, ProcessValueId, u32, u32, crate::diag::Span),
        state: State,
        stops: &mut Vec<u32>,
        guards: &mut Vec<Guard>,
    ) -> (Option<State>, BTreeMap<u32, State>) {
        let known = self.known(iterable, &state);
        let range = match &self.ir.values[iterable.0 as usize].kind {
            ProcessValueKind::Range {
                left: Some(left),
                right: Some(right),
            } => Some((
                self.known(*left, &state).value,
                self.known(*right, &state).value,
            )),
            _ => None,
        };
        let mut left: BTreeMap<u32, State> = BTreeMap::new();
        let leave = |left: &mut BTreeMap<u32, State>, at: u32, state: State| {
            let state = join_some(left.remove(&at), Some(state));
            left.extend(state.map(|state| (at, state)));
        };
        // Once a value, in the order the range is written, or once an element
        // of an array, whose length is its type's.
        let count = match range {
            Some((Some(first), Some(last))) => Some(first.abs_diff(last).saturating_add(1)),
            Some(_) => None,
            None => self.elements(iterable),
        };
        // The elements of an array as they are when the loop starts.
        let elements: Vec<Known> = match self.literal(iterable) {
            Some(elements) => (elements.iter())
                .map(|element| self.known(*element, &state))
                .collect(),
            None => Vec::new(),
        };
        if let (Some(count), false) = (count, self.coarse) {
            let mut next = Some(state);
            let mut broke: Option<State> = None;
            for step in 0..count {
                let Some(mut state) = next.take() else {
                    break;
                };
                if self.steps > STEPS {
                    return (None, left);
                }
                let bound = match range {
                    Some((Some(first), Some(last))) => Known {
                        value: Some(if first <= last {
                            first.wrapping_add(step as i64)
                        } else {
                            first.wrapping_sub(step as i64)
                        }),
                        reads: Reads::default(),
                        fixed: false,
                    },
                    _ => {
                        let element = elements.get(step as usize);
                        Known {
                            value: element.and_then(|element| element.value),
                            reads: element
                                .map_or(&known.reads, |element| &element.reads)
                                .clone(),
                            fixed: false,
                        }
                    }
                };
                state.locals.insert(local, bound);
                self.moving.clear();
                stops.extend([head, exit]);
                let reached = self.run(body, stops, state, guards);
                stops.truncate(stops.len() - 2);
                for (at, state) in reached {
                    if at == head {
                        next = join_some(next, Some(state));
                    } else if at == exit {
                        broke = join_some(broke.take(), Some(state));
                    } else {
                        leave(&mut left, at, state);
                    }
                }
            }
            self.moving.clear();
            return (join_some(next, broke), left);
        }
        // Not of a constant length: the body once, for any value, with what it
        // writes of the locals unknown before it. A range with a bound that
        // is not constant may be empty, and has no RTL form.
        let may_skip = range.is_some();
        if let (Some((first, _)), false) = (range, self.coarse) {
            self.unbounded.get_or_insert((span, first.is_none()));
        }
        let carried = self.written_locals(body, head, exit);
        let mut entry = state.clone();
        let mut after: Option<State> = None;
        guards.push(Guard {
            reads: known.reads.clone(),
            clocked: false,
        });
        for _ in 0..8 {
            let mut inside = entry.clone();
            for carried in &carried {
                if let Some(known) = inside.locals.get_mut(carried) {
                    known.value = None;
                }
            }
            let bound = Known {
                value: None,
                reads: known.reads.clone(),
                fixed: false,
            };
            inside.locals.insert(local, bound);
            self.moving.clear();
            stops.extend([head, exit]);
            let reached = self.run(body, stops, inside, guards);
            stops.truncate(stops.len() - 2);
            let mut back: Option<State> = None;
            for (at, state) in reached {
                if at == head || at == exit {
                    back = join_some(back, Some(state));
                } else {
                    leave(&mut left, at, state);
                }
            }
            let Some(back) = back else {
                after = None;
                break;
            };
            // What the locals read grows until a pass adds nothing.
            let mut grown = false;
            for (local, known) in &back.locals {
                let Some(earlier) = entry.locals.get_mut(local) else {
                    continue;
                };
                let reads = union(&earlier.reads, &known.reads);
                grown |= reads.len() != earlier.reads.len();
                earlier.reads = reads;
            }
            after = Some(back);
            if !grown {
                break;
            }
        }
        guards.pop();
        self.moving.clear();
        let after = match (after, may_skip) {
            (Some(after), true) => Some(state.join(after)),
            (Some(after), false) => Some(after),
            (None, true) => Some(state),
            (None, false) => None,
        };
        let after = after.map(|mut after| {
            for carried in &carried {
                if let Some(known) = after.locals.get_mut(carried) {
                    known.value = None;
                }
            }
            after
        });
        (after, left)
    }

    /// How many elements a loop over the array `iterable` visits.
    fn elements(&self, iterable: ProcessValueId) -> Option<u64> {
        match &self.layout(iterable)?.kind {
            LayoutKind::Array { range, .. } | LayoutKind::Packed { range, .. } => {
                range.as_ref()?.len().filter(|length| *length > 0)
            }
            _ => None,
        }
    }

    /// The elements of an array written out: a literal, a constant, or an
    /// array that is an element of one at indices known here.
    fn literal(&self, array: ProcessValueId) -> Option<&'a [ProcessValueId]> {
        match &self.ir.values[array.0 as usize].kind {
            ProcessValueKind::Array(elements) => Some(elements),
            ProcessValueKind::Index { base, index } => {
                self.literal(self.literal_element(*base, *index)?)
            }
            _ => None,
        }
    }

    fn literal_element(
        &self,
        base: ProcessValueId,
        index: ProcessValueId,
    ) -> Option<ProcessValueId> {
        let elements = self.literal(base)?;
        let range = match &self.layout(base)?.kind {
            LayoutKind::Array { range, .. } | LayoutKind::Packed { range, .. } => {
                *range.as_ref()?
            }
            _ => return None,
        };
        let index = self.get(index).value?;
        let position = match range.ascending() {
            true => index.checked_sub(range.left),
            false => range.left.checked_sub(index),
        };
        elements.get(usize::try_from(position?).ok()?).copied()
    }

    /// The locals written from `body` on, before the loop's `head` or its
    /// `exit`.
    fn written_locals(&self, body: u32, head: u32, exit: u32) -> Vec<u32> {
        let mut written = BTreeSet::new();
        let mut seen = std::collections::HashSet::from([head, exit]);
        let mut pending = vec![body];
        while let Some(block) = pending.pop() {
            if !seen.insert(block) {
                continue;
            }
            let Some(cfg) = self.process.blocks.get(block as usize) else {
                continue;
            };
            for instruction in &cfg.instructions {
                match instruction {
                    ProcessInstruction::Declare { local, .. } => {
                        written.insert(local.0);
                    }
                    ProcessInstruction::Assign { target, .. } => {
                        written.extend(self.local_root(*target));
                    }
                    _ => {}
                }
            }
            match &cfg.terminator {
                ProcessTerminator::Goto(next) => pending.push(next.0),
                ProcessTerminator::Branch {
                    then_block,
                    else_block,
                    ..
                } => pending.extend([then_block.0, else_block.0]),
                ProcessTerminator::Match { arms, fallback, .. } => {
                    pending.extend(arms.iter().map(|arm| arm.block.0));
                    pending.extend(fallback.map(|block| block.0));
                }
                ProcessTerminator::For {
                    local, body, exit, ..
                } => {
                    written.insert(local.0);
                    pending.extend([body.0, exit.0]);
                }
                ProcessTerminator::Suspend { resume, .. } => pending.push(resume.0),
                _ => {}
            }
        }
        written.into_iter().collect()
    }

    /// The local of this process a place is, or is part of.
    fn local_root(&self, mut place: ProcessValueId) -> Option<u32> {
        loop {
            match &self.ir.values.get(place.0 as usize)?.kind {
                ProcessValueKind::Local { process, local } => {
                    return (*process == self.process.id).then_some(local.0);
                }
                ProcessValueKind::Index { base, .. }
                | ProcessValueKind::Field { base, .. }
                | ProcessValueKind::PackedSlice { base, .. }
                | ProcessValueKind::BitSlice { base, .. } => place = *base,
                _ => return None,
            }
        }
    }

    fn execute(&mut self, instruction: &ProcessInstruction, state: &mut State, guards: &[Guard]) {
        match instruction {
            ProcessInstruction::Declare {
                local, initializer, ..
            } => {
                let known = match initializer {
                    Some(value) => match self.frame(*value, state) {
                        Some(known) => known,
                        None => self.known(*value, state),
                    },
                    None => Known::default(),
                };
                state.locals.insert(local.0, known);
                self.moving.clear();
            }
            ProcessInstruction::Assign {
                target,
                value,
                span,
                ..
            } => self.assign(*target, &[*value], *span, state, guards),
            ProcessInstruction::Schedule {
                target,
                value,
                delay,
                span,
                ..
            } => self.assign(*target, &[*value, *delay], *span, state, guards),
            ProcessInstruction::Runtime { .. } => {}
        }
    }

    /// Run `value` where it saves or restores a recursive call's frame, and
    /// give what it is. Each is run by the one instruction that declares a
    /// local of it.
    fn frame(&mut self, value: ProcessValueId, state: &mut State) -> Option<Known> {
        let ProcessValueKind::HostCall {
            operation,
            arguments,
        } = &self.ir.values[value.0 as usize].kind
        else {
            return None;
        };
        let moved = |mut known: Known| {
            known.fixed = false;
            known
        };
        match (operation, arguments.as_slice()) {
            (ProcessHostValueOp::FramePush, [saved]) => {
                let known = self.known(*saved, state);
                state.frames.push(moved(known));
                self.saved = Some(self.ir.values[saved.0 as usize].span);
                Some(Known::default())
            }
            (ProcessHostValueOp::FramePop, []) => Some(state.frames.pop().unwrap_or_default()),
            (ProcessHostValueOp::FrameRestore, [place]) => {
                let known = state.frames.pop().unwrap_or_default();
                if let Some(local) = self.local_root(*place) {
                    state.locals.insert(local, known.clone());
                }
                Some(known)
            }
            _ => None,
        }
    }

    /// Write `values` (the value, and what else the write reads) to `target`.
    fn assign(
        &mut self,
        target: ProcessValueId,
        values: &[ProcessValueId],
        span: crate::diag::Span,
        state: &mut State,
        guards: &[Guard],
    ) {
        let mut known = self.known(values[0], state);
        for value in &values[1..] {
            known.reads = union(&known.reads, &self.known(*value, state).reads);
            known.value = None;
        }
        if let Some(local) = self.local_root(target) {
            let whole = matches!(
                self.ir.values[target.0 as usize].kind,
                ProcessValueKind::Local { .. }
            );
            if whole {
                known.fixed = false;
                state.locals.insert(local, known);
            } else {
                let indices = self.index_reads(target, state);
                let held = state.locals.entry(local).or_default();
                held.value = None;
                held.reads = union(&union(&held.reads, &known.reads), &indices);
            }
            self.moving.clear();
            return;
        }
        let mut places = vec![target];
        let mut reads = known.reads.clone();
        for guard in guards {
            reads = union(&reads, &guard.reads);
        }
        let clocked = guards.iter().any(|guard| guard.clocked);
        while let Some(place) = places.pop() {
            if let ProcessValueKind::Concat(parts) = &self.ir.values[place.0 as usize].kind {
                places.extend(parts.iter().rev());
                continue;
            }
            let reads = union(&reads, &self.index_reads(place, state));
            let (parts, exact) = match self.place(place, state) {
                Some(found) => (self.written(&found), found.exact),
                // Not a place this knows: any of what it names.
                None => {
                    let signals = self.ir.signal_reads(place).unwrap_or_default();
                    let whole = |signal: SignalId| (signal.0, self.high(signal.0), 0);
                    (signals.into_iter().map(whole).collect(), false)
                }
            };
            for (signal, high, low) in parts {
                if !clocked {
                    if exact {
                        add_bits(state.always.entry(signal).or_default(), (high, low));
                    }
                    add_bits(state.reached.entry(signal).or_default(), (high, low));
                }
                self.writes.push(ItemWrite {
                    signal: SignalId(signal),
                    bits: (high, low),
                    exact,
                    clocked,
                    reads: reads.clone(),
                    span,
                });
            }
        }
    }

    fn high(&self, signal: u32) -> u32 {
        signal_high(self.design, signal)
    }

    /// The bits a write of a place may take of each signal it names: where
    /// it is some element of an array, the same of every one.
    fn written(&self, place: &Place<'_>) -> Vec<Part> {
        let (Some(every), Some((_, width))) = (&place.every, place.within) else {
            return self.parts(place);
        };
        let first = self.parts_within(place);
        let mut steps = every.steps.clone();
        // Whole elements side by side are all of their array.
        let mut run = width;
        while let (Some(&(step, count)), None) = (steps.last(), place.vector) {
            if step != run {
                break;
            }
            run = step * count;
            steps.pop();
        }
        let places = (steps.iter()).try_fold(first.len() as u64, |places, &(_, count)| {
            places.checked_mul(u64::from(count))
        });
        if places.is_none_or(|places| places > PLACES) {
            return self.parts(place);
        }
        let mut parts: Vec<Part> = (first.into_iter())
            .map(|(signal, high, low)| (signal, high + run - width, low))
            .collect();
        for (step, count) in steps {
            parts = (0..count)
                .flat_map(|at| {
                    (parts.iter()).map(move |&(signal, high, low)| {
                        (signal, high + at * step, low + at * step)
                    })
                })
                .collect();
        }
        parts
    }

    /// The bits a place takes of each signal it names, or more.
    fn parts(&self, place: &Place<'_>) -> Vec<Part> {
        match (&place.every, place.leaves.as_slice()) {
            (Some(every), [signal]) => {
                let (offset, width) = every.array;
                vec![(signal.0, offset + width - 1, offset)]
            }
            _ => self.parts_within(place),
        }
    }

    fn parts_within(&self, place: &Place<'_>) -> Vec<Part> {
        match (place.within, place.leaves.as_slice()) {
            (Some((offset, width)), [signal]) if width > 0 => {
                let mut parts = vec![(signal.0, offset + width - 1, offset)];
                if let Some((from, elements)) = place.vector {
                    let codes = storage::companion_parts(elements, offset - from, width);
                    parts.extend(codes.map(|part| {
                        let low = from + elements + part.whole;
                        (signal.0, low + part.width - 1, low)
                    }));
                }
                parts
            }
            (_, leaves) => (leaves.iter())
                .map(|signal| (signal.0, self.high(signal.0), 0))
                .collect(),
        }
    }

    /// What the indices of a place read.
    fn index_reads(&mut self, mut place: ProcessValueId, state: &State) -> Reads {
        let mut reads = Reads::default();
        loop {
            match &self.ir.values[place.0 as usize].kind {
                ProcessValueKind::Index { base, index } => {
                    let (base, index) = (*base, *index);
                    reads = union(&reads, &self.known(index, state).reads);
                    place = base;
                }
                ProcessValueKind::Field { base, .. }
                | ProcessValueKind::PackedSlice { base, .. }
                | ProcessValueKind::BitSlice { base, .. } => place = *base,
                _ => return reads,
            }
        }
    }

    /// The layout of a place.
    fn layout(&self, place: ProcessValueId) -> Option<&'a SourceLayout> {
        let ir = self.ir;
        if let Some(layout) = ir
            .value_layouts
            .get(place.0 as usize)
            .and_then(Option::as_ref)
        {
            return Some(layout);
        }
        match &ir.values.get(place.0 as usize)?.kind {
            ProcessValueKind::Signal { signals, .. } => {
                let [signal] = signals.as_slice() else {
                    return None;
                };
                let path = &self.design.signals.get(signal.0 as usize)?.path;
                self.design.source_layouts.get(path)
            }
            ProcessValueKind::Field { base, field } => {
                let LayoutKind::Struct { fields, .. } = &self.layout(*base)?.kind else {
                    return None;
                };
                (fields.iter())
                    .find(|candidate| candidate.name == *field)
                    .map(|candidate| &candidate.layout)
            }
            ProcessValueKind::Index { base, .. } => match &self.layout(*base)?.kind {
                LayoutKind::Array { element, .. } => Some(element),
                LayoutKind::Packed { element, .. } => element.as_deref(),
                _ => None,
            },
            _ => None,
        }
    }

    /// `base[index]` where the walk knows the index its lowering did not:
    /// a loop's value in a clocked block, say. One outside the labels fails
    /// its check on every run that reaches it, so it is reported here.
    fn check_index(&mut self, base: ProcessValueId, index: ProcessValueId, state: &State) {
        let Some(ProcessValueKind::CheckedIndex {
            left, right, span, ..
        }) = (self.ir.values.get(index.0 as usize)).map(|value| &value.kind)
        else {
            return;
        };
        let Some(value) = self.known(index, state).value else {
            return;
        };
        if (*left.min(right)..=*left.max(right)).contains(&value) {
            return;
        }
        let bit = self.layout(base).is_some_and(|layout| {
            matches!(layout.kind, LayoutKind::Packed { .. }) && layout.composite_element().is_none()
        });
        let outside = Outside {
            span: *span,
            value,
            labels: (*left, *right),
            bit,
        };
        if !self.outside.contains(&outside) {
            self.outside.push(outside);
        }
    }

    /// The signals a place names with the present value of, narrowed as far
    /// as its indices fold.
    fn place(&mut self, place: ProcessValueId, state: &State) -> Option<Place<'a>> {
        let ir = self.ir;
        let layout = self.layout(place);
        match &ir.values.get(place.0 as usize)?.kind {
            ProcessValueKind::Signal {
                signals,
                state: ProcessSignalState::Current,
            } => Some(Place {
                leaves: signals.clone(),
                layout,
                within: None,
                exact: true,
                stored: false,
                vector: None,
                every: None,
                each: 0,
            }),
            ProcessValueKind::Index { base, index } => {
                self.check_index(*base, *index, state);
                let mut found = self.place(*base, state)?;
                let index = self.known(*index, state).value;
                // Any element of what is named so far.
                let any = |mut found: Place<'a>| {
                    found.exact = false;
                    found.layout = None;
                    Some(found)
                };
                let Some(base) = found.layout else {
                    return any(found);
                };
                match &base.kind {
                    LayoutKind::Packed {
                        field,
                        range: Some(range),
                        ..
                    } if found.leaves.len() == 1 => {
                        let composite = base.composite_element().is_some();
                        let vector = self.vector_of(&found);
                        let end = self.high(found.leaves[0].0) + 1;
                        let (offset, width) = (found.within).unwrap_or((0, end));
                        let position = index.and_then(|index| range.bit_position(index));
                        let position = match position {
                            Some(position) => position,
                            // Some element: the same part of each.
                            None if composite && width > 0 => {
                                let array = (offset, width);
                                let steps = Vec::new();
                                let every = found.every.get_or_insert(Every { array, steps });
                                every.steps.push((*field, width / field));
                                found.exact = false;
                                0
                            }
                            None => return any(found),
                        };
                        let offset = offset + position * field;
                        let Some(width) = (offset + field).min(offset + width).checked_sub(offset)
                        else {
                            return any(found);
                        };
                        found.within = Some((offset, width.min(end.saturating_sub(offset))));
                        found.layout = layout.or(base.composite_element());
                        found.stored |= composite;
                        found.vector = vector;
                        Some(found)
                    }
                    LayoutKind::Array {
                        range: Some(range),
                        element,
                    } if found.each == 0 => {
                        let length = range.len().unwrap_or(0);
                        let each = element.leaf_count().unwrap_or(0);
                        let apart = each > 0 && found.leaves.len() as u64 == each * length;
                        let position = index
                            .and_then(|index| match range.ascending() {
                                true => index.checked_sub(range.left),
                                false => range.left.checked_sub(index),
                            })
                            .and_then(|position| u64::try_from(position).ok())
                            .filter(|position| *position < length);
                        match (position, apart, found.leaves.as_slice()) {
                            (Some(position), true, _) => {
                                let from = (position * each) as usize;
                                found.leaves = found.leaves[from..from + each as usize].to_vec();
                                found.layout = Some(element);
                                Some(found)
                            }
                            // Some element: the same part of each.
                            (None, true, _) => {
                                found.exact = false;
                                found.each = each as usize;
                                found.layout = Some(element);
                                Some(found)
                            }
                            (Some(position), false, [signal]) => {
                                let Some(width) = element.field_width() else {
                                    return any(found);
                                };
                                let (offset, _) =
                                    (found.within).unwrap_or((0, self.high(signal.0) + 1));
                                found.within = Some((offset + position as u32 * width, width));
                                found.layout = Some(element);
                                Some(found)
                            }
                            _ => any(found),
                        }
                    }
                    _ => any(found),
                }
            }
            ProcessValueKind::PackedSlice { base, left, right } => {
                let mut found = self.place(*base, state)?;
                let vector = self.vector_of(&found);
                let elements = found.layout.is_some_and(|layout| {
                    matches!(layout.kind, LayoutKind::Packed { element: None, .. })
                });
                if found.stored && !elements {
                    return Some(found);
                }
                let Some(LayoutKind::Packed {
                    field,
                    range: Some(range),
                    ..
                }) = found.layout.map(|layout| &layout.kind)
                else {
                    found.exact = false;
                    found.layout = None;
                    return Some(found);
                };
                let [signal] = found.leaves.as_slice() else {
                    return None;
                };
                let (Some(first), Some(last)) =
                    (range.bit_position(*left), range.bit_position(*right))
                else {
                    found.exact = false;
                    found.layout = None;
                    return Some(found);
                };
                let (offset, _) = (found.within).unwrap_or((0, self.high(signal.0) + 1));
                let low = first.min(last) * field;
                let width = (first.abs_diff(last) + 1) * field;
                found.within = Some((offset + low, width));
                found.vector = vector;
                // Elements written against the declared direction are the
                // same bits; what a further index of them names is not
                // worked out.
                found.layout = layout.filter(|_| first >= last);
                Some(found)
            }
            ProcessValueKind::BitSlice { base, high, low } => {
                let mut found = self.place(*base, state)?;
                let vector = self.vector_of(&found);
                let elements = found.layout.is_some_and(|layout| {
                    matches!(layout.kind, LayoutKind::Packed { element: None, .. })
                });
                if found.stored && !elements {
                    return Some(found);
                }
                let [signal] = found.leaves.as_slice() else {
                    return None;
                };
                let (offset, _) = (found.within).unwrap_or((0, self.high(signal.0) + 1));
                found.within = Some((offset + low, high.checked_sub(*low)? + 1));
                found.vector = vector;
                found.layout = None;
                Some(found)
            }
            ProcessValueKind::Field { base, field } => {
                let found = self.place(*base, state)?;
                self.field(found, field)
            }
            _ => None,
        }
    }

    /// What a part of `found` is in: a vector that keeps its codes in the
    /// element it is in, by its lowest bit and its elements.
    fn vector_of(&self, found: &Place<'_>) -> Option<(u32, u32)> {
        let LayoutKind::Packed {
            width,
            family,
            element_enum: Some(element),
            element: None,
            ..
        } = &found.layout?.kind
        else {
            return found.vector;
        };
        let holds = storage::codes_held(&self.design.logic_encodings);
        let codes = found.stored && !family.is_empty() && holds(element);
        found.vector.or_else(|| {
            let (offset, _) = found.within.filter(|_| codes)?;
            Some((offset, *width))
        })
    }

    /// Field `field` of the struct at `found`.
    fn field(&self, mut found: Place<'a>, field: &str) -> Option<Place<'a>> {
        let Some(LayoutKind::Struct { fields, .. }) = found.layout.map(|layout| &layout.kind)
        else {
            found.exact = false;
            found.layout = None;
            return Some(found);
        };
        let overlay = found.layout.is_some_and(SourceLayout::is_overlay);
        let at = fields
            .iter()
            .position(|candidate| candidate.name == field)?;
        let count = |field: &LayoutField| field.layout.leaf_count().unwrap_or(0) as usize;
        let before: usize = fields[..at].iter().map(count).sum();
        let all: usize = fields.iter().map(count).sum();
        let chosen = count(&fields[at]);
        if found.each == all && all > 0 && !overlay {
            // The field of every element.
            found.leaves = (found.leaves.chunks(all))
                .flat_map(|element| element[before..before + chosen].to_vec())
                .collect();
            found.each = chosen;
            found.layout = Some(&fields[at].layout);
            return Some(found);
        }
        if found.each == 0 && found.leaves.len() == all && !overlay && !found.stored {
            found.leaves = found.leaves[before..before + chosen].to_vec();
            found.layout = Some(&fields[at].layout);
            return Some(found);
        }
        let ([signal], true) = (found.leaves.as_slice(), found.stored) else {
            found.exact = false;
            found.layout = None;
            return Some(found);
        };
        // In an element of an array: its leaves side by side, a
        // vector's codes after its value.
        let holds = storage::codes_held(&self.design.logic_encodings);
        let stored = |layout: &SourceLayout| -> Option<u32> {
            let leaves = storage::stored_leaves(layout, &holds)?;
            Some(leaves.iter().map(storage::StoredLeaf::bits).sum())
        };
        let mut offset = 0u32;
        for candidate in &fields[..at] {
            let Some(bits) = stored(&candidate.layout) else {
                found.exact = false;
                found.layout = None;
                return Some(found);
            };
            offset += bits;
        }
        let Some(bits) = stored(&fields[at].layout) else {
            found.exact = false;
            found.layout = None;
            return Some(found);
        };
        let (base, _) = (found.within).unwrap_or((0, self.high(signal.0) + 1));
        found.within = Some((base + offset, bits));
        found.layout = Some(&fields[at].layout);
        Some(found)
    }

    /// Whether a condition reads an event: a clock edge.
    fn edge(&mut self, condition: ProcessValueId) -> bool {
        if let Some(edge) = self.edges.get(&condition.0) {
            return *edge;
        }
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![condition];
        let mut edge = false;
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let kind = &self.ir.values[id.0 as usize].kind;
            // An element's event is its old value against its present one.
            if let ProcessValueKind::Signal {
                state: ProcessSignalState::Event | ProcessSignalState::Old,
                ..
            } = kind
            {
                edge = true;
                break;
            }
            for_each_process_value_dependency(kind, |operand| pending.push(operand));
        }
        self.edges.insert(condition.0, edge);
        edge
    }

    /// The operands a value is worked out from.
    fn operands(&self, id: ProcessValueId) -> Vec<ProcessValueId> {
        match &self.ir.values[id.0 as usize].kind {
            ProcessValueKind::InlineCall { operand, .. } => vec![*operand],
            ProcessValueKind::CheckedIndex { index, .. } => vec![*index],
            kind => {
                let mut operands = Vec::new();
                for_each_process_value_dependency(kind, |operand| operands.push(operand));
                operands
            }
        }
    }

    /// What is known of a value where `state` holds.
    fn known(&mut self, id: ProcessValueId, state: &State) -> Known {
        let mut pending = vec![id];
        while let Some(&at) = pending.last() {
            if self.fixed.contains_key(&at.0) || self.moving.contains_key(&at.0) {
                pending.pop();
                continue;
            }
            let operands = self.operands(at);
            let before = pending.len();
            for operand in &operands {
                if !self.fixed.contains_key(&operand.0) && !self.moving.contains_key(&operand.0) {
                    pending.push(*operand);
                }
            }
            if pending.len() != before {
                continue;
            }
            pending.pop();
            let known = self.work_out(at, &operands, state);
            if known.fixed {
                self.fixed.insert(at.0, known);
            } else {
                self.moving.insert(at.0, known);
            }
        }
        self.get(id)
    }

    fn get(&self, id: ProcessValueId) -> Known {
        (self.fixed.get(&id.0))
            .or_else(|| self.moving.get(&id.0))
            .cloned()
            .unwrap_or_default()
    }

    /// What is known of a value whose `operands` are.
    fn work_out(
        &mut self,
        id: ProcessValueId,
        operands: &[ProcessValueId],
        state: &State,
    ) -> Known {
        let value = &self.ir.values[id.0 as usize];
        // A call of a shared function: whether its recursion ends.
        let ir = self.ir;
        if let Some(call) = self.calls.get(&id.0).map(|call| &ir.calls[*call]) {
            let arguments: Vec<Option<i64>> = (call.arguments.iter())
                .map(|argument| self.known(*argument, state).value)
                .collect();
            let result = ir.functions[call.function.0 as usize].result;
            self.folded(result, &arguments, 1, &mut 0);
        }
        let fixed = operands.iter().all(|operand| self.get(*operand).fixed);
        let all = |walk: &Self| {
            let mut reads = Reads::default();
            for operand in operands {
                reads = union(&reads, &walk.get(*operand).reads);
            }
            reads
        };
        let fits = |result: Option<i64>| fits(result, value.bit_width);
        if let ProcessValueKind::Index { base, index } = &value.kind {
            if let Some(element) = self.literal_element(*base, *index) {
                let element = self.get(element);
                return Known {
                    value: element.value,
                    reads: union(&element.reads, &self.index_reads(id, state)),
                    fixed,
                };
            }
        }
        match &value.kind {
            ProcessValueKind::Number(ProcessNumber::Integer(words)) => Known {
                value: match words.as_slice() {
                    [word] => Some(*word as i64),
                    _ => None,
                },
                reads: Reads::default(),
                fixed: true,
            },
            ProcessValueKind::Local { process, local } => {
                let mut known = match *process == self.process.id {
                    true => state.locals.get(&local.0).cloned().unwrap_or_default(),
                    false => Known::default(),
                };
                known.fixed = false;
                if self.coarse {
                    known.value = None;
                }
                known
            }
            ProcessValueKind::Signal {
                signals,
                state: ProcessSignalState::Current,
            } => Known {
                value: None,
                reads: Rc::new(
                    (signals.iter())
                        .map(|signal| (signal.0, self.high(signal.0), 0))
                        .collect(),
                ),
                fixed: true,
            },
            // What a signal held, or whether it changed, is not its present
            // value.
            ProcessValueKind::Signal { .. } => Known {
                fixed: true,
                ..Known::default()
            },
            ProcessValueKind::Index { .. }
            | ProcessValueKind::PackedSlice { .. }
            | ProcessValueKind::BitSlice { .. }
            | ProcessValueKind::Field { .. } => {
                let reads = match self.place(id, state) {
                    Some(place) => {
                        let parts: BTreeSet<Part> = self.parts(&place).into_iter().collect();
                        union(&Rc::new(parts), &self.index_reads(id, state))
                    }
                    None => all(self),
                };
                Known {
                    value: None,
                    reads,
                    fixed,
                }
            }
            // A struct update reads of its base what no field replaces.
            ProcessValueKind::Construct {
                fields,
                spread: Some(base),
                ..
            } => {
                let mut reads = Reads::default();
                let mut replaced = Vec::new();
                for field in fields {
                    if let Some(value) = field.value {
                        reads = union(&reads, &self.get(value).reads);
                    }
                    let place = (field.name.as_deref())
                        .zip(self.place(*base, state))
                        .and_then(|(name, found)| self.field(found, name))
                        .filter(|place| place.exact);
                    if let Some(place) = place {
                        replaced.extend(self.parts(&place));
                    }
                }
                let kept: BTreeSet<Part> = (self.get(*base).reads.iter())
                    .flat_map(|part| without(*part, &replaced))
                    .collect();
                Known {
                    value: None,
                    reads: union(&reads, &Rc::new(kept)),
                    fixed,
                }
            }
            ProcessValueKind::InlineCall { .. } | ProcessValueKind::CheckedIndex { .. } => {
                let mut known = self.get(operands[0]);
                known.fixed = fixed;
                known
            }
            ProcessValueKind::RawResize { operand } => {
                let mut known = self.get(*operand);
                known.value = fits(known.value);
                known.fixed = fixed;
                known
            }
            ProcessValueKind::Unary { operation, operand } => {
                let operand = self.get(*operand);
                let result = match operation {
                    ProcessUnaryOp::Neg => operand.value.and_then(i64::checked_neg),
                    ProcessUnaryOp::Not if value.bit_width == Some(1) => {
                        operand.value.map(|value| i64::from(value == 0))
                    }
                    ProcessUnaryOp::IntegerToNatural | ProcessUnaryOp::NaturalToInteger => {
                        operand.value
                    }
                    ProcessUnaryOp::Fits { width, signed } => {
                        let (low, high) = super::overflow::vector_range(*width, *signed);
                        operand
                            .value
                            .filter(|value| (low..=high).contains(&i128::from(*value)))
                    }
                    _ => None,
                };
                Known {
                    value: fits(result),
                    reads: operand.reads,
                    fixed,
                }
            }
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => {
                let (left, right) = (self.get(*left), self.get(*right));
                let result = match (left.value, right.value) {
                    (Some(a), Some(b)) => fold(operation, a, b),
                    _ => None,
                };
                Known {
                    value: fits(result),
                    reads: union(&left.reads, &right.reads),
                    fixed,
                }
            }
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => {
                let condition = self.get(*condition);
                let (then_value, else_value) = (self.get(*then_value), self.get(*else_value));
                match condition.value {
                    Some(chosen) => {
                        let mut known = if chosen != 0 { then_value } else { else_value };
                        known.fixed = fixed;
                        known
                    }
                    None => Known {
                        value: then_value
                            .value
                            .filter(|_| then_value.value == else_value.value),
                        reads: union(
                            &union(&condition.reads, &then_value.reads),
                            &else_value.reads,
                        ),
                        fixed,
                    },
                }
            }
            _ => Known {
                value: None,
                reads: all(self),
                fixed,
            },
        }
    }

    /// What `id`, a value of a shared function called with `arguments`, is
    /// where what is constant folds: a selection on a constant takes its
    /// side, and a call is followed into the function it calls. One nested
    /// `DEPTH` deep recurses with no end that folding finds, which hardware
    /// has no form for; the testbench's recursion is not walked.
    fn folded(
        &mut self,
        id: ProcessValueId,
        arguments: &[Option<i64>],
        depth: u32,
        steps: &mut u32,
    ) -> Option<i64> {
        *steps += 1;
        if *steps > CALL_STEPS || self.recursion.is_some() {
            return None;
        }
        let ir = self.ir;
        let value = ir.values.get(id.0 as usize)?;
        if let Some(call) = self.calls.get(&id.0).map(|call| &ir.calls[*call]) {
            let inner: Vec<Option<i64>> = (call.arguments.iter())
                .map(|argument| self.folded(*argument, arguments, depth, steps))
                .collect();
            let function = &ir.functions[call.function.0 as usize];
            if depth >= DEPTH {
                let name = function.name.clone();
                self.recursion.get_or_insert((value.span, Some(name)));
                return None;
            }
            return self.folded(function.result, &inner, depth + 1, steps);
        }
        let mut next =
            |id: &ProcessValueId, walk: &mut Self| walk.folded(*id, arguments, depth, steps);
        let result = match &value.kind {
            ProcessValueKind::Number(ProcessNumber::Integer(words)) => match words.as_slice() {
                [word] => return Some(*word as i64),
                _ => return None,
            },
            ProcessValueKind::Parameter { index, .. } => {
                return arguments.get(*index as usize).copied().flatten();
            }
            ProcessValueKind::InlineCall { operand, .. } => return next(operand, self),
            ProcessValueKind::CheckedIndex { index, .. } => return next(index, self),
            ProcessValueKind::RawResize { operand } => next(operand, self),
            ProcessValueKind::Unary { operation, operand } => {
                let operand = next(operand, self);
                match operation {
                    ProcessUnaryOp::Neg => operand.and_then(i64::checked_neg),
                    ProcessUnaryOp::Not if value.bit_width == Some(1) => {
                        operand.map(|value| i64::from(value == 0))
                    }
                    ProcessUnaryOp::IntegerToNatural | ProcessUnaryOp::NaturalToInteger => operand,
                    ProcessUnaryOp::Fits { width, signed } => {
                        let (low, high) = super::overflow::vector_range(*width, *signed);
                        operand.filter(|value| (low..=high).contains(&i128::from(*value)))
                    }
                    _ => None,
                }
            }
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => match (next(left, self), next(right, self)) {
                (Some(a), Some(b)) => fold(operation, a, b),
                _ => None,
            },
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => match next(condition, self) {
                Some(chosen) => {
                    return next(if chosen != 0 { then_value } else { else_value }, self);
                }
                None => {
                    let (then_value, else_value) = (next(then_value, self), next(else_value, self));
                    return then_value.filter(|_| then_value == else_value);
                }
            },
            // Whatever else it is, a call among its operands is one made.
            kind => {
                let mut operands = Vec::new();
                for_each_process_value_dependency(kind, |operand| operands.push(operand));
                for operand in &operands {
                    next(operand, self);
                }
                return None;
            }
        };
        fits(result, value.bit_width)
    }
}

/// `result` where it fits a value `width` bits wide: one that does not is not
/// the integer it folds to.
fn fits(result: Option<i64>, width: Option<u32>) -> Option<i64> {
    result.filter(|result| match width {
        Some(width) if width < 64 => {
            *result < (1i64 << width) && *result >= -(1i64 << (width - 1).min(62))
        }
        _ => true,
    })
}

/// `a operation b` of integers, where it folds.
fn fold(operation: &ProcessBinaryOp, a: i64, b: i64) -> Option<i64> {
    use ProcessBinaryOp as Op;
    let unsigned = a >= 0 && b >= 0;
    Some(match operation {
        Op::Add | Op::SignedAdd => a.checked_add(b)?,
        Op::Sub | Op::SignedSub => a.checked_sub(b)?,
        Op::Mul | Op::SignedMul => a.checked_mul(b)?,
        Op::SignedDiv => a.checked_div(b)?,
        Op::SignedRem => a.checked_rem(b)?,
        Op::Div if unsigned => a.checked_div(b)?,
        Op::Rem if unsigned => a.checked_rem(b)?,
        Op::And => a & b,
        Op::Or => a | b,
        Op::Xor => a ^ b,
        Op::Shl if (0..63).contains(&b) && a >= 0 => a.checked_shl(b as u32)?,
        Op::Shr if (0..64).contains(&b) && a >= 0 => a >> b,
        Op::Eq => i64::from(a == b),
        Op::Ne => i64::from(a != b),
        Op::SignedLt => i64::from(a < b),
        Op::SignedLe => i64::from(a <= b),
        Op::SignedGt => i64::from(a > b),
        Op::SignedGe => i64::from(a >= b),
        Op::Lt if unsigned => i64::from(a < b),
        Op::Le if unsigned => i64::from(a <= b),
        Op::Gt if unsigned => i64::from(a > b),
        Op::Ge if unsigned => i64::from(a >= b),
        _ => return None,
    })
}
