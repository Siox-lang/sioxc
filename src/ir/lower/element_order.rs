//! Elements of a packed signal that feed one another.
//!
//! `carry[i + 1]` depends on `carry[i]`, not on all of `carry`, but the
//! evaluation order is one of signals: a packed `carry` would depend on itself
//! and settle one element a pass. The elements such a cycle reads are given
//! signals of their own here, so it is ordered by what it reads and a loop that
//! is left is a real one.

use super::element_writers::add_bits;
use super::source_values::SourceValues;
use super::*;
use crate::ir::process::{for_each_process_value_dependency, remap_process_value_dependencies};
use crate::ir::process::{remap_process_value_bindings, ProcessBinaryOp};
use std::collections::{BTreeMap, HashSet};

/// The bits `hi..=lo` of a signal.
type Part = (u32, u32, u32);

/// What [`Lowering::separate_fed_elements`] finds before it rewrites.
#[derive(Default)]
struct FedElements {
    cyclic: HashSet<u32>,
    drivers: HashMap<u32, Vec<Driver>>,
    /// The value a read of a part is replaced by.
    parts: HashMap<Part, ProcessValueId>,
    /// What a part with a signal of its own holds where it is not written.
    holds: HashMap<Part, ProcessValueId>,
    /// The expression a part's signal holds, for its vector's own driver.
    sources: HashMap<u32, HashMap<ProcessValueId, ProcessValueId>>,
    added: Vec<Driver>,
    scanned: HashSet<ProcessValueId>,
    wanted: Vec<Part>,
    projected: HashMap<(ProcessValueId, u32, u32), ProcessValueId>,
}

/// How bits of a value are made of bits of its operands.
enum Projection {
    Value(ProcessValueId),
    Bitwise(
        BinOp,
        (ProcessValueId, u32, u32),
        (ProcessValueId, u32, u32),
    ),
    Select(
        ProcessValueId,
        (ProcessValueId, u32, u32),
        (ProcessValueId, u32, u32),
    ),
}

impl<'a> Lowering<'a> {
    pub(super) fn separate_fed_elements(&mut self) {
        self.drop_unused_holds();
        let mut fed = FedElements {
            cyclic: self.cyclic_signals(),
            ..FedElements::default()
        };
        if fed.cyclic.is_empty() {
            return;
        }
        for driver in &self.hardware.drivers {
            if fed.cyclic.contains(&driver.target.0) {
                let drivers = fed.drivers.entry(driver.target.0).or_default();
                drivers.push(driver.clone());
            }
        }
        for driver in fed.drivers.values().flatten() {
            let values = driver.cond.iter().chain([&driver.expr]);
            for value in values {
                let arena = &self.source_values.borrow();
                scan(
                    arena,
                    canonical(value),
                    &fed.cyclic,
                    &mut fed.scanned,
                    &mut fed.wanted,
                );
            }
        }
        // The order parts are named in must not depend on a hash.
        fed.wanted.sort_unstable();
        fed.wanted.reverse();
        while let Some(part) = fed.wanted.pop() {
            if !fed.parts.contains_key(&part) {
                self.name_part(part, &mut fed);
            }
        }
        if fed.parts.is_empty() {
            return;
        }
        let mut shared = HashMap::new();
        let mut drivers = std::mem::take(&mut self.hardware.drivers);
        for driver in &mut drivers {
            if fed.cyclic.contains(&driver.target.0) {
                match fed.sources.get(&driver.target.0) {
                    Some(sources) => self.rewrite_driver(driver, &fed, &mut sources.clone()),
                    None => self.rewrite_driver(driver, &fed, &mut shared),
                }
            }
        }
        for mut driver in std::mem::take(&mut fed.added) {
            self.rewrite_driver(&mut driver, &fed, &mut shared);
            drivers.push(driver);
        }
        self.hardware.drivers = drivers;
    }

    /// The bits driven continuously of each signal that is not all driven so:
    /// its other elements change with a clock, or never.
    pub(super) fn partly_driven(&self) -> HashMap<u32, Vec<(u32, u32)>> {
        let mut parts: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for driver in &self.hardware.drivers {
            let bits = parts.entry(driver.target.0).or_default();
            if driver.part.is_empty() {
                add_bits(bits, (u32::MAX, 0));
            }
            for &part in &driver.part {
                add_bits(bits, part);
            }
        }
        parts.retain(|&signal, bits| {
            let top = self.out.signals[signal as usize].width.max(1) - 1;
            !bits.iter().any(|&(hi, lo)| lo == 0 && hi >= top)
        });
        parts
    }

    /// The signals a value depends on continuously: what it reads, but for
    /// what a signal holds and for elements nothing drives continuously.
    pub(super) fn continuous_reads(
        &self,
        value: &Expr,
        partly: &HashMap<u32, Vec<(u32, u32)>>,
        reads: &mut Vec<u32>,
    ) {
        let mut all = Vec::new();
        read_set(value, &mut all);
        let holds = !self.source_values.borrow().holds.is_empty();
        if !holds && !all.iter().any(|signal| partly.contains_key(&signal.0)) {
            reads.extend(all.iter().map(|signal| signal.0));
            return;
        }
        let arena = &self.source_values.borrow();
        let (mut pending, mut seen) = (vec![canonical(value)], HashSet::new());
        while let Some(id) = pending.pop() {
            if arena.holds.contains(&id) || !seen.insert(id) {
                continue;
            }
            if let Some((signal, hi, lo)) = signal_part(&arena.ir, id) {
                if let Some(driven) = partly.get(&signal) {
                    if !driven.iter().any(|&(h, l)| l <= hi && lo <= h) {
                        continue;
                    }
                }
            }
            let kind = &arena.ir.values[id.0 as usize].kind;
            if let ProcessValueKind::Signal { signals, .. } = kind {
                reads.extend(signals.iter().map(|signal| signal.0));
            }
            for_each_process_value_dependency(kind, |child| pending.push(child));
        }
    }

    /// Where every path writes an element, or nothing ever does, a write of
    /// other elements need not read what its signal holds. An element a
    /// clock or a procedural process writes changes all the same.
    fn drop_unused_holds(&mut self) {
        if self.source_values.borrow().holds.is_empty() {
            return;
        }
        let clocked: HashSet<u32> = (self.hardware.event_blocks.iter())
            .flat_map(|block| block.updates.iter().map(|update| update.target.0))
            .collect();
        let mut written: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        let mut used: HashMap<u32, HashMap<ProcessValueId, Vec<u64>>> = HashMap::new();
        for driver in &self.hardware.drivers {
            let width = self.out.signals[driver.target.0 as usize].width;
            let bits = written.entry(driver.target.0).or_default();
            if driver.part.is_empty() {
                add_bits(bits, (width.max(1) - 1, 0));
            }
            for &part in &driver.part {
                add_bits(bits, part);
            }
            let used = used.entry(driver.target.0).or_default();
            self.used_holds(canonical(&driver.expr), width, used);
        }
        let mut constants = Vec::new();
        for (signal, holds) in used {
            if clocked.contains(&signal) || self.procedural_driven.contains(&signal) {
                continue;
            }
            let bits = &written[&signal];
            for (id, used) in holds {
                let needed = |at: u32| used[at as usize / 64] >> (at % 64) & 1 != 0;
                let width = used.len() as u32 * 64;
                if (bits.iter()).all(|&(hi, lo)| !(lo..=hi.min(width - 1)).any(needed)) {
                    let words = self.out.signals[signal as usize].init.clone();
                    constants.push((id, if words.is_empty() { vec![0] } else { words }));
                }
            }
        }
        if constants.is_empty() {
            return;
        }
        let arena = self.source_values.get_mut();
        for (id, _) in &constants {
            arena.holds.remove(id);
        }
        arena.set_constants(constants);
        for value in self.hardware.expressions_mut() {
            *value = arena.reference(canonical(value));
        }
    }

    /// Which bits of each hold below `root` its value of `width` bits uses.
    fn used_holds(
        &self,
        root: ProcessValueId,
        width: u32,
        used: &mut HashMap<ProcessValueId, Vec<u64>>,
    ) {
        let arena = &self.source_values.borrow();
        let ones = |bits: u32| bits_of(&vec![u64::MAX; bits.div_ceil(64) as usize], bits - 1, 0);
        // Operands precede their users, so the last pending value has all of
        // its users behind it. `None` stands for every bit.
        let mut pending = BTreeMap::from([(root.0, Some(ones(width.max(1))))]);
        while let Some((id, bits)) = pending.pop_last() {
            let id = ProcessValueId(id);
            if arena.holds.contains(&id) {
                let words = width.div_ceil(64).max(1) as usize;
                let all = used.entry(id).or_insert_with(|| vec![0; words]);
                for (at, word) in all.iter_mut().enumerate() {
                    *word |= bits
                        .as_ref()
                        .map_or(u64::MAX, |bits| bits.get(at).copied().unwrap_or(0));
                }
                continue;
            }
            let mut use_bits = |id: ProcessValueId, bits: Option<Vec<u64>>| {
                if bits
                    .as_ref()
                    .is_some_and(|bits| bits.iter().all(|word| *word == 0))
                {
                    return;
                }
                let entry = pending.entry(id.0).or_insert_with(|| Some(Vec::new()));
                *entry = match (entry.take(), bits) {
                    (Some(mut left), Some(right)) => {
                        left.resize(left.len().max(right.len()), 0);
                        left.iter_mut().zip(right).for_each(|(l, r)| *l |= r);
                        Some(left)
                    }
                    _ => None,
                };
            };
            let constant = |id: ProcessValueId| match &arena.ir.values[id.0 as usize].kind {
                ProcessValueKind::Number(ProcessNumber::Integer(words)) => Some(words),
                _ => None,
            };
            let kind = &arena.ir.values[id.0 as usize].kind;
            match kind {
                ProcessValueKind::Select {
                    condition,
                    then_value,
                    else_value,
                } => {
                    use_bits(*condition, None);
                    use_bits(*then_value, bits.clone());
                    use_bits(*else_value, bits);
                }
                ProcessValueKind::BitSlice { base, high, low } => {
                    let width = high - low + 1;
                    let bits =
                        bits.map_or_else(|| ones(width), |bits| bits_of(&bits, width - 1, 0));
                    use_bits(*base, Some(shifted_up(&bits, *low)));
                }
                ProcessValueKind::Binary {
                    operation,
                    left,
                    right,
                } => match (operation, constant(*left), constant(*right)) {
                    (ProcessBinaryOp::And, Some(mask), _) => {
                        use_bits(*right, Some(masked(mask, bits)));
                    }
                    (ProcessBinaryOp::And, _, Some(mask)) => {
                        use_bits(*left, Some(masked(mask, bits)));
                    }
                    (ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor, _, _) => {
                        use_bits(*left, bits.clone());
                        use_bits(*right, bits);
                    }
                    _ => {
                        use_bits(*left, None);
                        use_bits(*right, None);
                    }
                },
                _ => for_each_process_value_dependency(kind, |child| use_bits(child, None)),
            }
        }
    }

    /// Continuously driven signals that depend on themselves.
    fn cyclic_signals(&self) -> HashSet<u32> {
        let partly = self.partly_driven();
        let mut reads: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for driver in &self.hardware.drivers {
            let from = reads.entry(driver.target.0).or_default();
            for value in driver.cond.iter().chain([&driver.expr]) {
                self.continuous_reads(value, &partly, from);
            }
        }
        // What is left once nothing depends on it, or it depends on nothing.
        let driven: HashSet<u32> = reads.keys().copied().collect();
        for from in reads.values_mut() {
            from.retain(|signal| driven.contains(signal));
            from.sort_unstable();
            from.dedup();
        }
        let mut forward = reads;
        let mut left = driven;
        loop {
            let mut reversed: BTreeMap<u32, Vec<u32>> =
                left.iter().map(|&signal| (signal, Vec::new())).collect();
            let mut waiting: HashMap<u32, usize> = HashMap::new();
            for (&signal, from) in &forward {
                waiting.insert(signal, from.len());
                for &read in from {
                    reversed
                        .get_mut(&read)
                        .expect("a driven signal")
                        .push(signal);
                }
            }
            let before = left.len();
            let mut ready: Vec<u32> = (waiting.iter())
                .filter(|(_, &count)| count == 0)
                .map(|(&signal, _)| signal)
                .collect();
            while let Some(signal) = ready.pop() {
                left.remove(&signal);
                for &reader in &reversed[&signal] {
                    let count = waiting.get_mut(&reader).expect("a driven signal");
                    *count -= 1;
                    if *count == 0 {
                        ready.push(reader);
                    }
                }
            }
            for from in reversed.values_mut() {
                from.retain(|signal| left.contains(signal));
            }
            reversed.retain(|signal, _| left.contains(signal));
            // One pass each way trims both the sources and the sinks.
            let trimmed = before != left.len();
            forward = reversed;
            if left.is_empty() || !trimmed {
                return left;
            }
        }
    }

    /// Decide what a read of `part` becomes: the value it is made of where
    /// that is a constant or another signal, or a signal of its own.
    fn name_part(&mut self, part: Part, fed: &mut FedElements) {
        let (signal, hi, lo) = part;
        // A write of other elements leaves these as they were.
        let writes = |driver: &&Driver| {
            driver.part.is_empty() || driver.part.iter().any(|&(h, l)| l <= hi && lo <= h)
        };
        let drivers: Vec<_> = (fed.drivers[&signal].iter().filter(writes))
            .cloned()
            .collect();
        if drivers.is_empty() {
            // Nothing drives them continuously: no order to get right.
            return;
        }
        let values: Vec<_> = (drivers.iter())
            .map(|driver| self.project(canonical(&driver.expr), hi, lo, &mut fed.projected))
            .collect();
        let sole = matches!(drivers.as_slice(), [driver] if driver.cond.is_none());
        if sole {
            let arena = self.source_values.get_mut();
            let read = signal_part(&arena.ir, values[0]);
            if let Some(read) = read.filter(|read| fed.cyclic.contains(&read.0)) {
                fed.parts.insert(part, values[0]);
                fed.wanted.push(read);
                return;
            }
            let leaf = matches!(
                arena.ir.values[values[0].0 as usize].kind,
                ProcessValueKind::Number(_) | ProcessValueKind::Signal { .. }
            );
            if leaf || read.is_some() {
                fed.parts.insert(part, values[0]);
                return;
            }
        }
        let whole = &self.out.signals[signal as usize];
        let id = SignalId(self.out.signals.len() as u32);
        let span = whole.declaration_span;
        self.out.signals.push(Signal {
            path: format!("$element{}", id.0),
            declaration_span: span,
            width: hi - lo + 1,
            real: false,
            integer: false,
            char: false,
            range: None,
            init: bits_of(&whole.init, hi, lo),
            enum_type: None,
        });
        self.out.metavalue_temps.insert(id.0);
        self.element_of.insert(id.0, signal);
        let arena = self.source_values.get_mut();
        let read = canonical(&arena.signal(id, ProcessSignalState::Current, span));
        let hold = canonical(&arena.signal(id, ProcessSignalState::Current, span));
        arena.holds.insert(hold);
        fed.holds.insert(part, hold);
        fed.parts.insert(part, read);
        if sole {
            fed.sources
                .entry(signal)
                .or_default()
                .insert(values[0], read);
        }
        let first = fed.wanted.len();
        for (driver, value) in drivers.into_iter().zip(values) {
            let arena = self.source_values.get_mut();
            scan(arena, value, &fed.cyclic, &mut fed.scanned, &mut fed.wanted);
            fed.added.push(Driver {
                target: id,
                expr: arena.reference(value),
                part: Vec::new(),
                ..driver
            });
        }
        fed.wanted[first..].sort_unstable();
    }

    fn rewrite_driver(
        &mut self,
        driver: &mut Driver,
        fed: &FedElements,
        done: &mut HashMap<ProcessValueId, ProcessValueId>,
    ) {
        let arena = self.source_values.get_mut();
        for value in driver.cond.iter_mut().chain([&mut driver.expr]) {
            let id = rewrite(arena, canonical(value), fed, done);
            *value = arena.reference(id);
        }
    }

    /// The bits `hi..=lo` of `value`, through the masks and shifts that put a
    /// vector together.
    fn project(
        &self,
        value: ProcessValueId,
        hi: u32,
        lo: u32,
        done: &mut HashMap<(ProcessValueId, u32, u32), ProcessValueId>,
    ) -> ProcessValueId {
        let whole = (value, hi, lo);
        let mut pending = vec![whole];
        while let Some(&bits) = pending.last() {
            if done.contains_key(&bits) {
                pending.pop();
                continue;
            }
            let projection = self.project_once(bits);
            let operands = match &projection {
                Projection::Value(_) => Vec::new(),
                Projection::Bitwise(_, left, right) | Projection::Select(_, left, right) => {
                    vec![*left, *right]
                }
            };
            let missing: Vec<_> = (operands.into_iter())
                .filter(|operand| !done.contains_key(operand))
                .collect();
            if !missing.is_empty() {
                pending.extend(missing);
                continue;
            }
            let mut arena = self.source_values.borrow_mut();
            let span = arena.ir.values[bits.0 .0 as usize].span;
            let result = match projection {
                Projection::Value(value) => value,
                Projection::Bitwise(operation, left, right) => {
                    let (left, right) =
                        (arena.reference(done[&left]), arena.reference(done[&right]));
                    canonical(&arena.binary(operation, &left, &right, span))
                }
                Projection::Select(_, left, right) if done[&left] == done[&right] => done[&left],
                Projection::Select(condition, left, right) => {
                    let condition = arena.reference(condition);
                    let (left, right) =
                        (arena.reference(done[&left]), arena.reference(done[&right]));
                    canonical(&arena.select(&condition, &left, &right, span))
                }
            };
            done.insert(bits, result);
            pending.pop();
        }
        done[&whole]
    }

    fn project_once(&self, (mut id, mut hi, mut lo): (ProcessValueId, u32, u32)) -> Projection {
        loop {
            if self.known_bits(id, hi, lo, false, 8) {
                let mut arena = self.source_values.borrow_mut();
                let span = arena.ir.values[id.0 as usize].span;
                let none = words_const(vec![0; (hi - lo + 1).div_ceil(64) as usize]);
                return Projection::Value(arena.append(&none, span, None));
            }
            let kind = self.source_values.borrow().ir.values[id.0 as usize]
                .kind
                .clone();
            match kind {
                ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
                    let mut arena = self.source_values.borrow_mut();
                    let span = arena.ir.values[id.0 as usize].span;
                    let bits = words_const(bits_of(&words, hi, lo));
                    return Projection::Value(arena.append(&bits, span, None));
                }
                ProcessValueKind::BitSlice { base, high, low } if low + hi <= high => {
                    (id, hi, lo) = (base, low + hi, low + lo);
                    continue;
                }
                // Below the width it is cut to, a resize has its operand's
                // bits, wherever they are decided.
                ProcessValueKind::RawResize { operand }
                    if self.known_width(id).is_some_and(|width| hi < width)
                        && (self.known_width(operand).is_some_and(|width| hi < width)
                            || self.covers(operand, hi, 8)) =>
                {
                    id = operand;
                    continue;
                }
                ProcessValueKind::InlineCall { operand, .. } => {
                    id = operand;
                    continue;
                }
                ProcessValueKind::Select {
                    condition,
                    then_value,
                    else_value,
                } if self.covers(then_value, hi, 8) && self.covers(else_value, hi, 8) => {
                    return Projection::Select(
                        condition,
                        (then_value, hi, lo),
                        (else_value, hi, lo),
                    );
                }
                ProcessValueKind::Binary {
                    operation,
                    left,
                    right,
                } => {
                    let zero = |id| self.known_bits(id, hi, lo, false, 8);
                    match operation {
                        ProcessBinaryOp::And if self.known_bits(left, hi, lo, true, 1) => {
                            id = right;
                            continue;
                        }
                        ProcessBinaryOp::And if self.known_bits(right, hi, lo, true, 1) => {
                            id = left;
                            continue;
                        }
                        ProcessBinaryOp::Or if zero(left) => {
                            id = right;
                            continue;
                        }
                        ProcessBinaryOp::Or if zero(right) => {
                            id = left;
                            continue;
                        }
                        ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor
                            if self.covers(left, hi, 8) && self.covers(right, hi, 8) =>
                        {
                            let operation = match operation {
                                ProcessBinaryOp::And => BinOp::And,
                                ProcessBinaryOp::Or => BinOp::Or,
                                _ => BinOp::Xor,
                            };
                            return Projection::Bitwise(operation, (left, hi, lo), (right, hi, lo));
                        }
                        ProcessBinaryOp::Shl => {
                            if let Some(by) = self.constant(right).filter(|&by| by <= lo) {
                                if self.covers(left, hi - by, 8) {
                                    (id, hi, lo) = (left, hi - by, lo - by);
                                    continue;
                                }
                            }
                        }
                        ProcessBinaryOp::Shr => {
                            if let Some(by) = self.constant(right) {
                                if self.covers(left, hi + by, 8) {
                                    (id, hi, lo) = (left, hi + by, lo + by);
                                    continue;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            // What reaches above the bits of a value has zeros there.
            let bits = self
                .bits_width(id)
                .filter(|&width| lo < width && width <= hi);
            let hi = bits.map_or(hi, |width| width - 1);
            if lo == 0 && self.known_width(id) == Some(hi + 1) {
                return Projection::Value(id);
            }
            let mut arena = self.source_values.borrow_mut();
            let span = arena.ir.values[id.0 as usize].span;
            let value = arena.reference(id);
            return Projection::Value(canonical(&arena.raw_slice(&value, hi, lo, span)));
        }
    }

    fn known_width(&self, id: ProcessValueId) -> Option<u32> {
        let value = self.source_values.borrow().reference(id);
        self.source_evaluated_width(&value)
    }

    /// The known width of a value that is bits, not a number: a wider reader
    /// finds zeros above it, where it would extend a number's sign.
    fn bits_width(&self, id: ProcessValueId) -> Option<u32> {
        let width = self.known_width(id)?;
        let arena = self.source_values.borrow();
        let value = &arena.ir.values[id.0 as usize];
        let typed = value.ty.is_some()
            || (arena.ir.value_layouts.get(id.0 as usize)).is_some_and(Option::is_some);
        let bits = match &value.kind {
            ProcessValueKind::Number(_)
            | ProcessValueKind::BitSlice { .. }
            | ProcessValueKind::RawResize { .. } => true,
            ProcessValueKind::Binary { operation, .. } => matches!(
                operation,
                ProcessBinaryOp::And
                    | ProcessBinaryOp::Or
                    | ProcessBinaryOp::Xor
                    | ProcessBinaryOp::Shl
                    | ProcessBinaryOp::Shr
            ),
            _ => false,
        };
        (bits && !typed).then_some(width)
    }

    /// Whether bit `hi` of a value means the same wherever it is used: it is
    /// one of the value's own, or a constant or a mask decides it, or it is
    /// above the bits a value is.
    fn covers(&self, id: ProcessValueId, hi: u32, depth: u32) -> bool {
        if self.known_width(id).is_some_and(|width| hi < width) || self.bits_width(id).is_some() {
            return true;
        }
        let kind = self.source_values.borrow().ir.values[id.0 as usize]
            .kind
            .clone();
        let both = |left, right| {
            depth > 0 && self.covers(left, hi, depth - 1) && self.covers(right, hi, depth - 1)
        };
        match kind {
            ProcessValueKind::Number(_) => true,
            ProcessValueKind::Select {
                then_value,
                else_value,
                ..
            } => both(then_value, else_value),
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => match operation {
                ProcessBinaryOp::And => {
                    self.constant_words(left).is_some()
                        || self.constant_words(right).is_some()
                        || both(left, right)
                }
                ProcessBinaryOp::Or | ProcessBinaryOp::Xor => both(left, right),
                ProcessBinaryOp::Shl => self.constant(right).is_some_and(|by| {
                    hi < by || depth > 0 && self.covers(left, hi - by, depth - 1)
                }),
                _ => false,
            },
            _ => false,
        }
    }

    fn constant_words(&self, id: ProcessValueId) -> Option<Vec<u64>> {
        match &self.source_values.borrow().ir.values[id.0 as usize].kind {
            ProcessValueKind::Number(ProcessNumber::Integer(words)) => Some(words.clone()),
            _ => None,
        }
    }

    fn constant(&self, id: ProcessValueId) -> Option<u32> {
        let words = self.constant_words(id)?;
        let (first, rest) = words.split_first()?;
        rest.iter().all(|word| *word == 0).then_some(())?;
        u32::try_from(*first).ok()
    }

    /// Whether the bits `hi..=lo` are all `ones`, as far as `depth` operations
    /// tell.
    fn known_bits(&self, id: ProcessValueId, hi: u32, lo: u32, ones: bool, depth: u32) -> bool {
        if let Some(words) = self.constant_words(id) {
            let bit = |at: u32| words.get(at as usize / 64).copied().unwrap_or(0) >> (at % 64) & 1;
            return (lo..=hi).all(|at| bit(at) == u64::from(ones));
        }
        if ones {
            return false;
        }
        if self.bits_width(id).is_some_and(|width| lo >= width) {
            return true;
        }
        if depth == 0 {
            return false;
        }
        let kind = self.source_values.borrow().ir.values[id.0 as usize]
            .kind
            .clone();
        let ProcessValueKind::Binary {
            operation,
            left,
            right,
        } = kind
        else {
            return false;
        };
        match operation {
            ProcessBinaryOp::And => {
                self.known_bits(right, hi, lo, false, depth - 1)
                    || self.known_bits(left, hi, lo, false, depth - 1)
            }
            ProcessBinaryOp::Or => {
                self.known_bits(right, hi, lo, false, depth - 1)
                    && self.known_bits(left, hi, lo, false, depth - 1)
            }
            ProcessBinaryOp::Shl => self.constant(right).is_some_and(|by| {
                hi < by || by <= lo && self.known_bits(left, hi - by, lo - by, false, depth - 1)
            }),
            _ => false,
        }
    }
}

pub(super) fn canonical(value: &Expr) -> ProcessValueId {
    match value {
        Expr::Canonical { value, .. } => *value,
        _ => unreachable!("hardware writes are canonical once their reads are"),
    }
}

/// The part of a signal's present value that a slice reads.
pub(super) fn signal_part(arena: &ProcessIr, id: ProcessValueId) -> Option<Part> {
    let ProcessValueKind::BitSlice { base, high, low } = arena.values[id.0 as usize].kind else {
        return None;
    };
    match &arena.values[base.0 as usize].kind {
        ProcessValueKind::Signal {
            signals,
            state: ProcessSignalState::Current,
        } => match signals.as_slice() {
            [signal] => Some((signal.0, high, low)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a slice is of what a signal holds.
fn reads_hold(arena: &SourceValues, slice: ProcessValueId) -> bool {
    matches!(arena.ir.values[slice.0 as usize].kind,
        ProcessValueKind::BitSlice { base, .. } if arena.holds.contains(&base))
}

fn scan(
    arena: &SourceValues,
    root: ProcessValueId,
    cyclic: &HashSet<u32>,
    scanned: &mut HashSet<ProcessValueId>,
    wanted: &mut Vec<Part>,
) {
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if !scanned.insert(id) {
            continue;
        }
        match signal_part(&arena.ir, id) {
            Some(_) if reads_hold(arena, id) => {}
            Some(part) if cyclic.contains(&part.0) => wanted.push(part),
            _ => {
                let kind = &arena.ir.values[id.0 as usize].kind;
                for_each_process_value_dependency(kind, |child| pending.push(child));
            }
        }
    }
}

/// `root` with each read of a named part replaced.
fn rewrite(
    arena: &mut SourceValues,
    root: ProcessValueId,
    fed: &FedElements,
    done: &mut HashMap<ProcessValueId, ProcessValueId>,
) -> ProcessValueId {
    let (mut pending, mut nodes, mut seen) = (vec![root], Vec::new(), HashSet::new());
    while let Some(id) = pending.pop() {
        if done.contains_key(&id) || !seen.insert(id) {
            continue;
        }
        nodes.push(id);
        if signal_part(&arena.ir, id).is_none_or(|part| !fed.parts.contains_key(&part)) {
            let kind = &arena.ir.values[id.0 as usize].kind;
            for_each_process_value_dependency(kind, |child| pending.push(child));
        }
    }
    // Operands precede their users.
    nodes.sort_unstable_by_key(|id| id.0);
    for id in nodes {
        let part = signal_part(&arena.ir, id).filter(|part| fed.parts.contains_key(part));
        let new = if let Some(part) = part.filter(|_| reads_hold(arena, id)) {
            fed.holds.get(&part).copied().unwrap_or(id)
        } else if let Some(mut part) = part {
            // A part that is another signal's part is that one's, unless the
            // two are each other's.
            let mut value = fed.parts[&part];
            let mut followed = HashSet::from([part]);
            while let Some(next) = signal_part(&arena.ir, value) {
                part = next;
                match fed.parts.get(&part) {
                    Some(&next) if followed.insert(part) => value = next,
                    _ => break,
                }
            }
            value
        } else {
            let mut changed = false;
            let kind = &arena.ir.values[id.0 as usize].kind;
            for_each_process_value_dependency(kind, |child| changed |= done[&child] != child);
            if changed {
                let mut value = arena.ir.values[id.0 as usize].clone();
                let layout = arena.ir.value_layouts[id.0 as usize].clone();
                remap_process_value_dependencies(&mut value.kind, |child| done[&child]);
                remap_process_value_bindings(&mut value.kind, |child| {
                    Some(done.get(&child).copied().unwrap_or(child))
                });
                arena.push_node(value, layout)
            } else {
                id
            }
        };
        done.insert(id, new);
    }
    done[&root]
}

fn masked(mask: &[u64], bits: Option<Vec<u64>>) -> Vec<u64> {
    let Some(bits) = bits else {
        return mask.to_vec();
    };
    mask.iter()
        .zip(bits)
        .map(|(mask, bits)| mask & bits)
        .collect()
}

fn shifted_up(words: &[u64], by: u32) -> Vec<u64> {
    let mut result = vec![0; (by / 64) as usize];
    let by = by % 64;
    let mut carried = 0;
    for &word in words {
        result.push(word << by | carried);
        carried = if by == 0 { 0 } else { word >> (64 - by) };
    }
    result.push(carried);
    result
}

/// The bits `hi..=lo` of little-endian words.
pub(super) fn bits_of(words: &[u64], hi: u32, lo: u32) -> Vec<u64> {
    let word = |at: usize| words.get(at).copied().unwrap_or(0);
    let width = hi - lo + 1;
    (0..width.div_ceil(64))
        .map(|index| {
            let (at, shift) = ((lo / 64 + index) as usize, lo % 64);
            let mut bits = word(at) >> shift;
            if shift != 0 {
                bits |= word(at + 1) << (64 - shift);
            }
            match width - index * 64 {
                left @ 1..=63 => bits & ((1 << left) - 1),
                _ => bits,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{bits_of, shifted_up};

    #[test]
    fn bits_are_cut_across_words() {
        let words = [0x8000_0000_0000_0001, 0b1011];
        assert_eq!(bits_of(&words, 0, 0), [1]);
        assert_eq!(bits_of(&words, 65, 63), [0b111]);
        assert_eq!(bits_of(&words, 67, 1), [0xc000_0000_0000_0000, 0b101]);
        assert_eq!(bits_of(&words, 200, 198), [0]);
        assert_eq!(
            bits_of(&shifted_up(&words, 70), 137, 70),
            [words[0], 0b1011]
        );
    }
}
