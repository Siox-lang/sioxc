//! The reduction: a process's control flow, simplified by what its source
//! fixes before it runs. Step 1 of `docs/proposals/one-pipeline.md`.
//!
//! A local is read as the value last written to it, where that value cannot
//! have changed since: a constant, or a computation of constants, signals and
//! storage with no call and nothing that can fail. A branch or `match` on a
//! constant takes its arm. A `for` over a constant range with no `await` in
//! it is unrolled within a budget, its variable a constant in each copy. An
//! index the pass knows is in range loses its check. What can no longer run,
//! and a write nothing reads, are dropped, and a branch left with nothing to
//! do joins its two arms.
//!
//! Std's bit helpers (`count_ones`, `leading_zeros`) loop over a vector's
//! length and test `k < x::length` at each step. Hardware decides all of that
//! as it compiles; a testbench ran it, loop by loop, every time.
//!
//! Only procedural processes are reduced: the evaluator reduces hardware as
//! it lowers it. A debugger build keeps a testbench as written.
//!
//! Every write of a local stays where it was until nothing reads the local,
//! so its storage is always current and a read that is not replaced reads it
//! as before. A write is dropped only when its value has no effect and
//! cannot fail. A value that may fail or has an effect is never read in
//! another place than its own.

use std::collections::{HashMap, HashSet};

use super::process::{
    for_each_process_value_dependency, process_instruction_values, process_terminator_values,
    remap_process_value_dependencies,
};
use super::*;
use crate::types::Ty;
use ProcessBinaryOp as Op;
use ProcessValueKind as Kind;

/// What one loop's copies may hold, counted in instructions and blocks.
const LOOP_BUDGET: usize = 4096;
/// What unrolling may add to one process, in the same count.
const PROCESS_BUDGET: usize = 65536;
/// Rounds of propagation and unrolling: a loop nested in another is
/// unrolled the round after the loop around it fixes its bounds.
const ROUNDS: usize = 16;

/// What a value reads and does, as bits of [`Reducer::flags`].
mod flag {
    /// It reads a local of the process being reduced.
    pub(super) const LOCAL: u8 = 1;
    /// It reads a signal or storage, which may change across an `await`.
    pub(super) const STATE: u8 = 2;
    /// It reads storage, which a write in the same stretch changes at once.
    pub(super) const STORAGE: u8 = 4;
    /// It calls into the runtime, C or a shared function, any of which may
    /// write a local.
    pub(super) const EFFECT: u8 = 8;
    /// It may latch a run-time failure.
    pub(super) const FAIL: u8 = 16;
    /// It allocates (formatted text): to be built where it was written.
    pub(super) const OPAQUE: u8 = 32;
}

/// What a stretch of control flow knows a local holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// A number: of an `integer` or `natural` local.
    Const(i128),
    /// A value that, built anywhere in the stretch, is what the local holds.
    Value(ProcessValueId),
    /// A number from the least to the greatest, both included: what a
    /// loop's range, a check that passed or a branch taken leaves of an
    /// `integer` or `natural` local.
    Range(i128, i128),
}

/// What a fact is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    /// A local of the process.
    Local(ProcessLocalId),
    /// A value that reads no local, by the range a check of it that passed
    /// fixed: until what it reads may change, it needs no other check.
    Checked(ProcessValueId),
}

/// What is known: a local absent from the map may hold anything.
type Env = HashMap<Key, Known>;

/// Reduce every procedural process of `ir`.
pub(crate) fn reduce_processes(ir: &mut ProcessIr) {
    let mut processes = std::mem::take(&mut ir.processes);
    for process in &mut processes {
        if process.region == ProcessRegion::Procedural && !process.locals.is_empty() {
            Reducer::new(ir, process).run();
        }
    }
    ir.processes = processes;
}

struct Reducer<'a> {
    ir: &'a mut ProcessIr,
    process: &'a mut ProcessCfg,
    /// The locals read as constants: `integer` and `natural` ones.
    numeric: Vec<bool>,
    /// Whether a value written to the local may stand in for a read of it.
    /// The emitter builds a scalar anywhere, but a vector, array, struct or
    /// string only into a place laid out for it: a struct constructor or a
    /// bit-string literal in an operand's place could not be emitted.
    scalar: Vec<bool>,
    /// The locals whose writes stay: a ranged one checks its range there.
    ranged: Vec<bool>,
    /// [`flag`]s of each value, by value id.
    flags: Vec<u8>,
    /// What unrolling has added so far.
    grown: usize,
    /// A read of each local of this process, once one is asked for.
    places: Option<HashMap<ProcessLocalId, ProcessValueId>>,
}

impl<'a> Reducer<'a> {
    fn new(ir: &'a mut ProcessIr, process: &'a mut ProcessCfg) -> Self {
        let numeric: Vec<bool> = process
            .locals
            .iter()
            .map(|local| matches!(local.ty, Some(Ty::Integer | Ty::Natural)))
            .collect();
        let scalar = process
            .locals
            .iter()
            .zip(&numeric)
            .map(|(local, numeric)| {
                *numeric
                    || local
                        .layout
                        .as_ref()
                        .is_some_and(|layout| matches!(layout.kind, LayoutKind::Scalar { .. }))
            })
            .collect();
        let ranged = process
            .locals
            .iter()
            .map(|local| {
                local.layout.as_ref().is_some_and(|layout| {
                    matches!(
                        layout.kind,
                        LayoutKind::Scalar {
                            value_range: Some(_),
                            ..
                        }
                    )
                })
            })
            .collect();
        Self {
            ir,
            process,
            numeric,
            scalar,
            ranged,
            flags: Vec::new(),
            grown: 0,
            places: None,
        }
    }

    fn run(&mut self) {
        for _ in 0..ROUNDS {
            let facts = self.facts();
            let loops = self.rewrite(&facts);
            let numbers = self.compact();
            // Inner loops first: a loop around them then copies them unrolled.
            let mut loops: Vec<_> = loops
                .into_iter()
                .filter_map(|(header, values)| {
                    let header = numbers.get(header.0 as usize).copied().unwrap_or(header);
                    (header.0 != u32::MAX).then_some((header, values))
                })
                .filter_map(|(header, values)| {
                    let ProcessTerminator::For { body, .. } =
                        self.process.blocks[header.0 as usize].terminator
                    else {
                        return None;
                    };
                    let region = self.loop_region(header, body)?;
                    Some((region.len(), header, values))
                })
                .collect();
            loops.sort_by_key(|(size, header, _)| (*size, header.0));
            let mut unrolled = false;
            for (_, header, values) in loops {
                unrolled |= self.unroll(header, &values);
            }
            if !unrolled {
                break;
            }
            self.compact();
        }
        // Each pass makes longer blocks, in which more is read as written.
        for _ in 0..ROUNDS {
            let before = self.size();
            let facts = self.facts();
            self.rewrite(&facts);
            self.drop_dead_writes();
            self.join_empty_arms();
            self.thread_jumps();
            self.compact();
            if self.size() == before {
                break;
            }
        }
    }

    /// Blocks and instructions: what the cleanup rounds shrink.
    fn size(&self) -> usize {
        self.process
            .blocks
            .iter()
            .map(|block| block.instructions.len() + 1)
            .sum()
    }

    // ----- what values read and do -------------------------------------------

    /// The [`flag`]s of `value`.
    fn flags(&mut self, value: ProcessValueId) -> u8 {
        while self.flags.len() < self.ir.values.len() {
            let node = &self.ir.values[self.flags.len()];
            let mut flags = own_flags(node, self.process.id);
            for_each_process_value_dependency(&node.kind, |dependency| {
                flags |= self.flags[dependency.0 as usize];
            });
            self.flags.push(flags);
        }
        self.flags[value.0 as usize]
    }

    fn has(&mut self, value: ProcessValueId, flags: u8) -> bool {
        self.flags(value) & flags != 0
    }

    /// Whether `value` may be built in another place than its own: in a
    /// later statement, instead of a read of the local it was written to.
    fn forwardable(&mut self, value: ProcessValueId) -> bool {
        !self.has(
            value,
            flag::LOCAL | flag::EFFECT | flag::FAIL | flag::OPAQUE,
        )
    }

    /// Whether building `value` and dropping the result changes nothing.
    fn droppable(&mut self, value: ProcessValueId) -> bool {
        !self.has(value, flag::EFFECT | flag::FAIL | flag::OPAQUE)
    }

    /// Every local of this process `value` reads, in its whole graph, and
    /// whether that graph restores a saved frame.
    fn locals_read(
        &self,
        value: ProcessValueId,
        seen: &mut HashSet<ProcessValueId>,
        out: &mut HashSet<ProcessLocalId>,
    ) -> bool {
        let mut frames = false;
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            if !seen.insert(value) {
                continue;
            }
            let node = &self.ir.values[value.0 as usize].kind;
            match node {
                Kind::Local { process, local } if *process == self.process.id => {
                    out.insert(*local);
                }
                Kind::HostCall {
                    operation: ProcessHostValueOp::FramePop | ProcessHostValueOp::FrameRestore,
                    ..
                } => frames = true,
                _ => {}
            }
            for_each_process_value_dependency(node, |dependency| stack.push(dependency));
        }
        frames
    }

    /// The locals a write to `target` may change. A whole local is the
    /// place itself; an element, field or slice changes the local it is of,
    /// and its index is only read.
    fn written_locals(&self, target: ProcessValueId, out: &mut HashSet<ProcessLocalId>) {
        let mut stack = vec![target];
        while let Some(place) = stack.pop() {
            match &self.ir.values[place.0 as usize].kind {
                Kind::Local { process, local } if *process == self.process.id => {
                    out.insert(*local);
                }
                Kind::Index { base, .. }
                | Kind::Field { base, .. }
                | Kind::BitSlice { base, .. }
                | Kind::PackedSlice { base, .. } => stack.push(*base),
                Kind::Concat(parts) => stack.extend(parts.iter().copied()),
                Kind::Storage(_) | Kind::Signal { .. } | Kind::Local { .. } => {}
                // A place of another shape: whatever it names may change.
                _ => {
                    self.locals_read(place, &mut HashSet::new(), out);
                }
            }
        }
    }

    // ----- constants -------------------------------------------------------------

    /// The exact value of `value` under `env`, for the integer subset whose
    /// meaning this pass knows for certain: `integer`, `natural`, one-bit
    /// truth values and the constants they are made of. Anything else, and
    /// any result its type cannot hold, is `None`.
    fn eval(&self, value: ProcessValueId, env: &Env) -> Option<i128> {
        self.eval_at(value, env, 0)
    }

    fn eval_at(&self, value: ProcessValueId, env: &Env, depth: u32) -> Option<i128> {
        if depth > 64 {
            return None;
        }
        let eval = |value: ProcessValueId| self.eval_at(value, env, depth + 1);
        let node = self.ir.values.get(value.0 as usize)?;
        let result = match &node.kind {
            Kind::Number(ProcessNumber::Integer(words)) => words_value(words)?,
            Kind::Local { process, local } if *process == self.process.id => {
                match env.get(&Key::Local(*local))? {
                    Known::Const(constant) => *constant,
                    Known::Value(value) => eval(*value)?,
                    Known::Range(..) => return None,
                }
            }
            Kind::InlineCall { operand, .. } => eval(*operand)?,
            Kind::CheckedIndex { index, valid, .. } if eval(*valid)? != 0 => eval(*index)?,
            Kind::Unary { operation, operand } => {
                let operand = eval(*operand)?;
                match operation {
                    ProcessUnaryOp::Neg => operand.checked_neg()?,
                    ProcessUnaryOp::Not
                        if node.bit_width == Some(1) && (0..=1).contains(&operand) =>
                    {
                        1 - operand
                    }
                    ProcessUnaryOp::IntegerToNatural | ProcessUnaryOp::NaturalToInteger => operand,
                    _ => return None,
                }
            }
            Kind::RawResize { operand } => {
                // Within the low half of the width, the bits mean the same
                // number signed or not.
                let operand = eval(*operand)?;
                let width = node.bit_width?.min(127);
                if operand < 0 || operand >= 1i128 << width.saturating_sub(1) {
                    return None;
                }
                operand
            }
            Kind::Select {
                condition,
                then_value,
                else_value,
            } => {
                if eval(*condition)? != 0 {
                    eval(*then_value)?
                } else {
                    eval(*else_value)?
                }
            }
            Kind::Attribute { base, attribute } if attribute == "length" => self.length(*base)?,
            Kind::Binary {
                operation,
                left,
                right,
            } => arithmetic(operation, eval(*left)?, eval(*right)?)?,
            _ => return None,
        };
        fits(node, result).then_some(result)
    }

    /// The length of `base` when it is fixed, as the emitter reads it: a
    /// string literal's characters, or the array type's length. A `String`
    /// is an array of length 0 to its type, and holds as many as it holds.
    fn length(&self, base: ProcessValueId) -> Option<i128> {
        let mut literal = base;
        loop {
            match &self.ir.values.get(literal.0 as usize)?.kind {
                Kind::String(text) => return i128::try_from(text.chars().count()).ok(),
                Kind::InlineCall { operand, .. } => literal = *operand,
                _ => break,
            }
        }
        match self.ir.values.get(base.0 as usize)?.ty {
            Some(Ty::Array { len, .. }) if len != 0 => Some(i128::from(len)),
            _ => None,
        }
    }

    /// The least and greatest number `value` may be under `env`, for the
    /// subset [`Self::eval`] knows. A check that fails stops the process, so
    /// past it a checked number is one its check allows.
    fn bounds(&self, value: ProcessValueId, env: &Env) -> Option<(i128, i128)> {
        self.bounds_at(value, env, 0, &mut HashMap::new())
    }

    fn bounds_at(
        &self,
        value: ProcessValueId,
        env: &Env,
        depth: u32,
        done: &mut HashMap<ProcessValueId, Option<(i128, i128)>>,
    ) -> Option<(i128, i128)> {
        if let Some(known) = done.get(&value) {
            return *known;
        }
        if depth > 64 {
            return None;
        }
        let bounds = self.bounds_of(value, env, depth, done);
        done.insert(value, bounds);
        bounds
    }

    fn bounds_of(
        &self,
        value: ProcessValueId,
        env: &Env,
        depth: u32,
        done: &mut HashMap<ProcessValueId, Option<(i128, i128)>>,
    ) -> Option<(i128, i128)> {
        let mut range = |value: ProcessValueId| self.bounds_at(value, env, depth + 1, done);
        let node = self.ir.values.get(value.0 as usize)?;
        let truth = |low: bool, high: bool| (i128::from(low), i128::from(high));
        if let Some(Known::Range(low, high)) = env.get(&Key::Checked(value)) {
            return intersect((*low, *high), type_range(node)?);
        }
        let (low, high) = match &node.kind {
            Kind::Number(ProcessNumber::Integer(words)) => {
                let number = words_value(words)?;
                (number, number)
            }
            Kind::Local { process, local } if *process == self.process.id => {
                let known = match env.get(&Key::Local(*local)) {
                    Some(Known::Const(constant)) => (*constant, *constant),
                    Some(Known::Range(low, high)) => (*low, *high),
                    Some(Known::Value(value)) => range(*value)?,
                    // A ranged local's write latches a failure and goes on,
                    // so its range is not one a read may count on.
                    None => type_range(node)?,
                };
                intersect(known, type_range(node).unwrap_or((i128::MIN, i128::MAX)))?
            }
            Kind::InlineCall { operand, .. } => range(*operand)?,
            Kind::CheckedIndex {
                index, left, right, ..
            } => {
                let allowed = (i128::from(*left.min(right)), i128::from(*left.max(right)));
                match range(*index) {
                    Some(known) => intersect(known, allowed)?,
                    None => allowed,
                }
            }
            Kind::Unary { operation, operand } => {
                let (low, high) = range(*operand)?;
                match operation {
                    ProcessUnaryOp::Neg => (high.checked_neg()?, low.checked_neg()?),
                    ProcessUnaryOp::Not if node.bit_width == Some(1) && low >= 0 && high <= 1 => {
                        (1 - high, 1 - low)
                    }
                    // A conversion that fails stops the process.
                    ProcessUnaryOp::IntegerToNatural => (low.max(0), high),
                    ProcessUnaryOp::NaturalToInteger => (low, high.min(i128::from(i64::MAX))),
                    _ => return None,
                }
            }
            Kind::RawResize { operand } => {
                let (low, high) = range(*operand)?;
                let width = node.bit_width?.min(127);
                if low < 0 || high >= 1i128 << width.saturating_sub(1) {
                    return None;
                }
                (low, high)
            }
            Kind::Select {
                condition,
                then_value,
                else_value,
            } => match range(*condition)? {
                (0, 0) => range(*else_value)?,
                (low, high) if low > 0 || high < 0 => range(*then_value)?,
                _ => {
                    let (then_low, then_high) = range(*then_value)?;
                    let (else_low, else_high) = range(*else_value)?;
                    (then_low.min(else_low), then_high.max(else_high))
                }
            },
            Kind::Attribute { .. } => {
                let length = self.eval(value, env)?;
                (length, length)
            }
            Kind::Binary {
                operation,
                left,
                right,
            } => {
                let (a, b) = (range(*left)?, range(*right)?);
                let unsigned = a.0 >= 0 && b.0 >= 0;
                let one_bit = node.bit_width == Some(1)
                    && [a, b].iter().all(|(low, high)| *low >= 0 && *high <= 1);
                match operation {
                    _ if a.0 == a.1 && b.0 == b.1 => {
                        let result = arithmetic(operation, a.0, b.0)?;
                        (result, result)
                    }
                    Op::Add | Op::SignedAdd => (a.0.checked_add(b.0)?, a.1.checked_add(b.1)?),
                    Op::Sub | Op::SignedSub => (a.0.checked_sub(b.1)?, a.1.checked_sub(b.0)?),
                    Op::Mul | Op::SignedMul => {
                        let products = [
                            a.0.checked_mul(b.0)?,
                            a.0.checked_mul(b.1)?,
                            a.1.checked_mul(b.0)?,
                            a.1.checked_mul(b.1)?,
                        ];
                        (*products.iter().min()?, *products.iter().max()?)
                    }
                    Op::Div | Op::SignedDiv if unsigned && b.0 > 0 => (a.0 / b.1, a.1 / b.0),
                    Op::Rem | Op::SignedRem if unsigned && b.0 > 0 => (0, a.1.min(b.1 - 1)),
                    Op::Shr | Op::ArithmeticShr if unsigned && b.0 == b.1 && b.0 < 128 => {
                        (a.0 >> b.0, a.1 >> b.0)
                    }
                    Op::And if one_bit => truth(a.0 == 1 && b.0 == 1, a.1 == 1 && b.1 == 1),
                    Op::Or if one_bit => truth(a.0 == 1 || b.0 == 1, a.1 == 1 || b.1 == 1),
                    Op::And if unsigned => (0, a.1.min(b.1)),
                    Op::Lt | Op::Le | Op::Gt | Op::Ge if !unsigned => return None,
                    Op::Lt | Op::SignedLt => truth(a.1 < b.0, a.0 < b.1),
                    Op::Le | Op::SignedLe => truth(a.1 <= b.0, a.0 <= b.1),
                    Op::Gt | Op::SignedGt => truth(a.0 > b.1, a.1 > b.0),
                    Op::Ge | Op::SignedGe => truth(a.0 >= b.1, a.1 >= b.0),
                    Op::Eq => truth(false, intersect(a, b).is_some()),
                    Op::Ne => truth(intersect(a, b).is_none(), true),
                    _ => return None,
                }
            }
            _ => return None,
        };
        (fits(node, low) && fits(node, high)).then_some((low, high))
    }

    /// Whether the check of an index with `index`, from `left` to `right`,
    /// passes under `env`.
    fn passes(&self, index: ProcessValueId, left: i64, right: i64, env: &Env) -> bool {
        self.bounds(index, env).is_some_and(|(low, high)| {
            low >= i128::from(left.min(right)) && high <= i128::from(left.max(right))
        })
    }

    /// The number local `value` reads, through what keeps its number.
    fn number_read(&self, mut value: ProcessValueId) -> Option<ProcessLocalId> {
        loop {
            match &self.ir.values[value.0 as usize].kind {
                Kind::Local { process, local }
                    if *process == self.process.id && self.numeric[local.0 as usize] =>
                {
                    return Some(*local);
                }
                Kind::InlineCall { operand, .. }
                | Kind::Unary {
                    operation: ProcessUnaryOp::IntegerToNatural | ProcessUnaryOp::NaturalToInteger,
                    operand,
                } => value = *operand,
                _ => return None,
            }
        }
    }

    /// What `local` is known to hold once it is known to lie in `range`:
    /// nothing when that is all its type allows.
    fn narrowed(&self, local: ProcessLocalId, range: (i128, i128)) -> Option<Known> {
        let ty = self.process.locals[local.0 as usize].ty.as_ref();
        let whole = match ty {
            Some(Ty::Integer) => (i128::from(i64::MIN), i128::from(i64::MAX)),
            Some(Ty::Natural) => (0, i128::from(u64::MAX)),
            _ => return None,
        };
        let range = intersect(range, whole)?;
        if range == whole {
            return None;
        }
        Some(if range.0 == range.1 {
            Known::Const(range.0)
        } else {
            Known::Range(range.0, range.1)
        })
    }

    /// Narrow `local` in `env` to `range`, when nothing more exact is known.
    fn narrow(&self, local: ProcessLocalId, range: (i128, i128), env: &mut Env) {
        let current = match env.get(&Key::Local(local)) {
            Some(Known::Range(low, high)) => (*low, *high),
            None => (i128::MIN, i128::MAX),
            // A number or a value says more than a range.
            Some(_) => return,
        };
        if let Some(range) = intersect(current, range) {
            set(env, local, self.narrowed(local, range));
        }
    }

    /// What the checks of `roots` tell of the locals they read, once they
    /// have passed: a check that fails stops the process. A check under a
    /// `select` or `match` arm runs only where that arm is taken.
    fn learn(&mut self, roots: &[ProcessValueId], env: &mut Env) {
        let mut stack = roots.to_vec();
        let mut seen = HashSet::new();
        while let Some(value) = stack.pop() {
            if !seen.insert(value) {
                continue;
            }
            let node = self.ir.values[value.0 as usize].kind.clone();
            match &node {
                Kind::Select { condition, .. } => {
                    stack.push(*condition);
                    continue;
                }
                Kind::Match { scrutinee, .. } => {
                    stack.push(*scrutinee);
                    continue;
                }
                Kind::CheckedIndex {
                    index, left, right, ..
                } => {
                    let allowed = (i128::from(*left.min(right)), i128::from(*left.max(right)));
                    let index = *index;
                    if let Some(local) = self.number_read(index) {
                        self.narrow(local, allowed, env);
                    } else if self.forwardable(index) {
                        self.check_value(index, allowed, env);
                    }
                }
                _ => {}
            }
            for_each_process_value_dependency(&node, |dependency| stack.push(dependency));
        }
    }

    /// What taking a branch on `condition`, which is `holds`, tells of the
    /// locals it compares.
    fn refine(&self, condition: ProcessValueId, holds: bool, env: &mut Env) {
        let Kind::Binary {
            operation,
            left,
            right,
        } = &self.ir.values[condition.0 as usize].kind
        else {
            if let Kind::Unary {
                operation: ProcessUnaryOp::Not,
                operand,
            } = &self.ir.values[condition.0 as usize].kind
            {
                if self.ir.values[condition.0 as usize].bit_width == Some(1) {
                    self.refine(*operand, !holds, env);
                }
            }
            return;
        };
        match operation {
            Op::And if holds => {
                self.refine(*left, true, env);
                self.refine(*right, true, env);
                return;
            }
            Op::Or if !holds => {
                self.refine(*left, false, env);
                self.refine(*right, false, env);
                return;
            }
            _ => {}
        }
        // `local < other`, or the comparison mirrored.
        let sides = [(*left, *right, false), (*right, *left, true)];
        for (side, other, mirrored) in sides {
            let Some(local) = self.number_read(side) else {
                continue;
            };
            let Some((low, high)) = self.bounds(other, env) else {
                continue;
            };
            let below = |bound: i128| (i128::MIN, bound);
            let above = |bound: i128| (bound, i128::MAX);
            // What holds of `local` when `local op other` is `truth`.
            let unsigned = matches!(operation, Op::Lt | Op::Le | Op::Gt | Op::Ge);
            if unsigned && low < 0 {
                continue;
            }
            let operation = match (operation, mirrored) {
                (Op::Lt | Op::SignedLt, false) | (Op::Gt | Op::SignedGt, true) => Op::Lt,
                (Op::Le | Op::SignedLe, false) | (Op::Ge | Op::SignedGe, true) => Op::Le,
                (Op::Gt | Op::SignedGt, false) | (Op::Lt | Op::SignedLt, true) => Op::Gt,
                (Op::Ge | Op::SignedGe, false) | (Op::Le | Op::SignedLe, true) => Op::Ge,
                (Op::Eq, _) => Op::Eq,
                (Op::Ne, _) => Op::Ne,
                _ => continue,
            };
            let range = match (operation, holds) {
                (Op::Lt, true) | (Op::Ge, false) => below(high.saturating_sub(1)),
                (Op::Le, true) | (Op::Gt, false) => below(high),
                (Op::Gt, true) | (Op::Le, false) => above(low.saturating_add(1)),
                (Op::Ge, true) | (Op::Lt, false) => above(low),
                (Op::Eq, true) | (Op::Ne, false) => (low, high),
                _ => continue,
            };
            let range = if unsigned {
                intersect(range, (0, i128::MAX))
            } else {
                Some(range)
            };
            if let Some(range) = range {
                self.narrow(local, range, env);
            }
        }
    }

    /// A constant of `value`'s type, width and layout, to read in its place.
    fn constant_like(&mut self, value: ProcessValueId, constant: i128) -> ProcessValueId {
        let node = self.ir.values[value.0 as usize].clone();
        let layout = self.layout(value);
        let magnitude = constant.unsigned_abs();
        let words = if magnitude >> 64 == 0 {
            vec![magnitude as u64]
        } else {
            vec![magnitude as u64, (magnitude >> 64) as u64]
        };
        let number = self.push(
            ProcessValue {
                kind: Kind::Number(ProcessNumber::Integer(words)),
                ..node.clone()
            },
            layout.clone(),
        );
        if constant >= 0 {
            return number;
        }
        self.push(
            ProcessValue {
                kind: Kind::Unary {
                    operation: ProcessUnaryOp::Neg,
                    operand: number,
                },
                ..node
            },
            layout,
        )
    }

    fn layout(&self, value: ProcessValueId) -> Option<SourceLayout> {
        self.ir
            .value_layouts
            .get(value.0 as usize)
            .cloned()
            .flatten()
    }

    fn push(&mut self, value: ProcessValue, layout: Option<SourceLayout>) -> ProcessValueId {
        let id = ProcessValueId(self.ir.values.len() as u32);
        if self.ir.value_layouts.len() == self.ir.values.len() {
            self.ir.value_layouts.push(layout);
        }
        self.ir.values.push(value);
        id
    }

    /// Drop the value pushed last, which nothing refers to yet.
    fn pop(&mut self) {
        if self.ir.value_layouts.len() == self.ir.values.len() {
            self.ir.value_layouts.pop();
        }
        self.ir.values.pop();
        self.flags.truncate(self.ir.values.len());
    }

    /// Whether `value` can be read where `read` is: the same width, and the
    /// same layout or type.
    fn interchangeable(&self, read: ProcessValueId, value: ProcessValueId) -> bool {
        let (read_node, node) = (
            &self.ir.values[read.0 as usize],
            &self.ir.values[value.0 as usize],
        );
        if read_node.bit_width != node.bit_width {
            return false;
        }
        match (
            self.ir
                .value_layouts
                .get(read.0 as usize)
                .and_then(Option::as_ref),
            self.ir
                .value_layouts
                .get(value.0 as usize)
                .and_then(Option::as_ref),
        ) {
            (Some(read_layout), Some(layout)) => read_layout == layout,
            _ => read_node.ty == node.ty,
        }
    }

    /// `value` with each local `env` knows read as what it holds.
    fn substitute(
        &mut self,
        root: ProcessValueId,
        env: &Env,
        done: &mut HashMap<ProcessValueId, ProcessValueId>,
    ) -> ProcessValueId {
        let mut stack = vec![(root, false)];
        while let Some((value, expanded)) = stack.pop() {
            if done.contains_key(&value) {
                continue;
            }
            if !self.has(value, flag::LOCAL) {
                done.insert(value, value);
                continue;
            }
            let node = &self.ir.values[value.0 as usize];
            if let Kind::Local { local, .. } = node.kind {
                let replaced = match env.get(&Key::Local(local)) {
                    // `i64::MIN` has no magnitude of its own type to negate.
                    Some(Known::Const(constant))
                        if self.numeric[local.0 as usize] && *constant != i128::from(i64::MIN) =>
                    {
                        self.constant_like(value, *constant)
                    }
                    Some(Known::Value(known)) if self.interchangeable(value, *known) => *known,
                    _ => value,
                };
                done.insert(value, replaced);
                continue;
            }
            if !expanded {
                stack.push((value, true));
                for_each_process_value_dependency(&node.kind, |dependency| {
                    stack.push((dependency, false))
                });
                continue;
            }
            let mut kind = node.kind.clone();
            let mut changed = false;
            remap_process_value_dependencies(&mut kind, |dependency| {
                let mapped = done.get(&dependency).copied().unwrap_or(dependency);
                changed |= mapped != dependency;
                mapped
            });
            let replaced = if let Kind::CheckedIndex {
                index,
                valid,
                left,
                right,
                ..
            } = kind
            {
                // An index known to be in range needs no check: a number,
                // or one whose range was fixed where it was written.
                let passes = self
                    .eval(valid, &Env::new())
                    .is_some_and(|valid| valid != 0)
                    || self.passes(index, left, right, env);
                if passes && self.interchangeable(value, index) {
                    index
                } else if changed {
                    self.rebuilt(value, kind)
                } else {
                    value
                }
            } else if !changed {
                value
            } else {
                let rebuilt = self.rebuilt(value, kind);
                let numeric = matches!(
                    self.ir.values[value.0 as usize].ty,
                    Some(Ty::Integer | Ty::Natural)
                );
                match numeric.then(|| self.eval(rebuilt, &Env::new())).flatten() {
                    // Arithmetic on constants is a constant, with no check.
                    Some(constant) if constant != i128::from(i64::MIN) => {
                        self.pop();
                        self.constant_like(value, constant)
                    }
                    _ => rebuilt,
                }
            };
            done.insert(value, replaced);
        }
        done[&root]
    }

    /// `value`'s node with operands `kind` names, as a new value.
    fn rebuilt(&mut self, value: ProcessValueId, kind: ProcessValueKind) -> ProcessValueId {
        let node = ProcessValue {
            kind,
            ..self.ir.values[value.0 as usize].clone()
        };
        let layout = self.layout(value);
        self.push(node, layout)
    }

    /// The place `target` with its indexes read under `env`. The local it
    /// writes stays a place.
    fn substitute_place(
        &mut self,
        target: ProcessValueId,
        env: &Env,
        done: &mut HashMap<ProcessValueId, ProcessValueId>,
    ) -> ProcessValueId {
        let node = self.ir.values[target.0 as usize].clone();
        let kind = match node.kind {
            Kind::Index { base, index } => {
                let new_base = self.substitute_place(base, env, done);
                let new_index = self.substitute(index, env, done);
                if (new_base, new_index) == (base, index) {
                    return target;
                }
                Kind::Index {
                    base: new_base,
                    index: new_index,
                }
            }
            Kind::Field { base, ref field } => {
                let new_base = self.substitute_place(base, env, done);
                if new_base == base {
                    return target;
                }
                Kind::Field {
                    base: new_base,
                    field: field.clone(),
                }
            }
            _ => return target,
        };
        let layout = self.layout(target);
        self.push(ProcessValue { kind, ..node }, layout)
    }

    // ----- propagation ------------------------------------------------------------

    /// What each block knows on entry; `None` where nothing reaches it.
    fn facts(&mut self) -> Vec<Option<Env>> {
        let count = self.process.blocks.len();
        let mut facts: Vec<Option<Env>> = vec![None; count];
        let entry = self.process.entry.0 as usize;
        facts[entry] = Some(Env::new());
        // Blocks in reverse postorder: each is visited once what reaches it
        // is known, but across a loop's back edge.
        let order = self.reverse_postorder();
        let mut position = vec![usize::MAX; count];
        for (at, block) in order.iter().enumerate() {
            position[*block] = at;
        }
        let mut pending = std::collections::BTreeSet::from([position[entry]]);
        let mut visits = vec![0u32; count];
        while let Some(at) = pending.pop_first() {
            let block = order[at];
            visits[block] += 1;
            let mut env = facts[block].clone().expect("a queued block is reached");
            let instructions = std::mem::take(&mut self.process.blocks[block].instructions);
            for instruction in &instructions {
                self.transfer(instruction, &mut env);
            }
            self.process.blocks[block].instructions = instructions;
            let terminator = self.process.blocks[block].terminator.clone();
            for (next, env) in self.edges(&terminator, env) {
                let next = next.0 as usize;
                // Ranges widen to hold each way in, but around a loop, or past
                // a few rounds, only what stays the same is kept: that ends.
                let meet = if visits[next] >= 16 {
                    Meet::Keep
                } else if position[next] > at {
                    Meet::Hull
                } else {
                    Meet::Widen
                };
                let changed = match &mut facts[next] {
                    Some(known) => join(known, &env, meet),
                    slot @ None => {
                        *slot = Some(env);
                        true
                    }
                };
                if changed {
                    pending.insert(position[next]);
                }
            }
        }
        facts
    }

    /// The blocks the entry reaches, each before those it goes to but
    /// across a back edge.
    fn reverse_postorder(&self) -> Vec<usize> {
        let count = self.process.blocks.len();
        let mut visited = vec![false; count];
        let mut order = Vec::with_capacity(count);
        let entry = self.process.entry.0 as usize;
        let mut stack = vec![(entry, successors(&self.process.blocks[entry].terminator), 0)];
        visited[entry] = true;
        while let Some((block, next, index)) = stack.last_mut() {
            if let Some(successor) = next.get(*index).map(|next| next.0 as usize) {
                *index += 1;
                if !std::mem::replace(&mut visited[successor], true) {
                    let next = successors(&self.process.blocks[successor].terminator);
                    stack.push((successor, next, 0));
                }
            } else {
                order.push(*block);
                stack.pop();
            }
        }
        order.reverse();
        order
    }

    /// What `instruction` leaves `env` knowing.
    fn transfer(&mut self, instruction: &ProcessInstruction, env: &mut Env) {
        let values = process_instruction_values(instruction);
        let effects = values.iter().any(|value| self.has(*value, flag::EFFECT));
        // A runtime operation may build its message only when it fails.
        if !effects && !matches!(instruction, ProcessInstruction::Runtime { .. }) {
            self.learn(&values, env);
        }
        if effects {
            let mut seen = HashSet::new();
            let mut touched = HashSet::new();
            let mut frames = false;
            for value in &values {
                frames |= self.locals_read(*value, &mut seen, &mut touched);
            }
            if frames {
                env.clear();
            }
            env.retain(|key, _| !matches!(key, Key::Local(local) if touched.contains(local)));
            // A call may fill storage in place, as `read` fills an array.
            self.forget(env, flag::STORAGE);
        }
        match instruction {
            ProcessInstruction::Declare {
                local, initializer, ..
            } => {
                let known = initializer.and_then(|value| self.known(*local, value, env));
                set(env, *local, known);
            }
            ProcessInstruction::Assign {
                semantics,
                target,
                value,
                ..
            } => {
                let whole = match self.ir.values[target.0 as usize].kind {
                    Kind::Local { process, local }
                        if process == self.process.id
                            && *semantics == ProcessAssignment::ImmediateLocal =>
                    {
                        Some(local)
                    }
                    _ => None,
                };
                match whole {
                    Some(local) => {
                        let known = self.known(local, *value, env);
                        set(env, local, known);
                    }
                    None => {
                        let mut written = HashSet::new();
                        self.written_locals(*target, &mut written);
                        env.retain(
                            |key, _| !matches!(key, Key::Local(local) if written.contains(local)),
                        );
                        if self.has(*target, flag::STORAGE) {
                            self.forget(env, flag::STORAGE);
                        }
                    }
                }
            }
            ProcessInstruction::Runtime {
                operation: ProcessRuntimeOp::Call(_),
                arguments,
                ..
            } => {
                // A runtime call may write through an argument.
                let mut seen = HashSet::new();
                let mut touched = HashSet::new();
                let mut frames = false;
                for argument in arguments {
                    frames |= self.locals_read(*argument, &mut seen, &mut touched);
                }
                if frames {
                    env.clear();
                }
                env.retain(|key, _| !matches!(key, Key::Local(local) if touched.contains(local)));
                self.forget(env, flag::STORAGE);
            }
            ProcessInstruction::Schedule { .. } | ProcessInstruction::Runtime { .. } => {}
        }
    }

    /// What `local` holds once `value` is written to it under `env`.
    fn known(&mut self, local: ProcessLocalId, value: ProcessValueId, env: &Env) -> Option<Known> {
        let numeric = self.numeric[local.0 as usize];
        if numeric {
            if let Some(constant) = self.eval(value, env) {
                return Some(Known::Const(constant));
            }
        }
        if self.scalar[local.0 as usize] && self.forwardable(value) {
            return Some(Known::Value(value));
        }
        // What a number is written from bounds it.
        let bounds = numeric.then(|| self.bounds(value, env)).flatten()?;
        self.narrowed(local, bounds)
    }

    /// Record that `value`, which reads no local, lies in `range`.
    fn check_value(&self, value: ProcessValueId, range: (i128, i128), env: &mut Env) {
        let current = match env.get(&Key::Checked(value)) {
            Some(Known::Range(low, high)) => (*low, *high),
            _ => (i128::MIN, i128::MAX),
        };
        if let Some((low, high)) = intersect(current, range) {
            env.insert(Key::Checked(value), Known::Range(low, high));
        }
    }

    /// Forget each value that reads what `flags` name.
    fn forget(&mut self, env: &mut Env, flags: u8) {
        let stale: Vec<_> = env
            .iter()
            .filter_map(|(key, known)| match (key, known) {
                (_, Known::Value(value)) | (Key::Checked(value), _) => Some((*key, *value)),
                _ => None,
            })
            .filter(|(_, value)| self.has(*value, flags))
            .map(|(key, _)| key)
            .collect();
        for key in stale {
            env.remove(&key);
        }
    }

    /// The blocks `terminator` may go to under `env`, each with what it
    /// knows there.
    fn edges(
        &mut self,
        terminator: &ProcessTerminator,
        mut env: Env,
    ) -> Vec<(ProcessBlockId, Env)> {
        match terminator {
            ProcessTerminator::Goto(next) => vec![(*next, env)],
            ProcessTerminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                if !self.has(*condition, flag::EFFECT) {
                    self.learn(&[*condition], &mut env);
                }
                match self.eval(*condition, &env) {
                    Some(0) => vec![(*else_block, env)],
                    Some(_) => vec![(*then_block, env)],
                    None => {
                        let mut taken = env.clone();
                        self.refine(*condition, true, &mut taken);
                        self.refine(*condition, false, &mut env);
                        vec![(*then_block, taken), (*else_block, env)]
                    }
                }
            }
            ProcessTerminator::Match { scrutinee, .. } => {
                if !self.has(*scrutinee, flag::EFFECT) {
                    self.learn(&[*scrutinee], &mut env);
                }
                match self.decided_arm(terminator, &env) {
                    Some(next) => vec![(next, env)],
                    None => successors(terminator)
                        .into_iter()
                        .map(|next| (next, env.clone()))
                        .collect(),
                }
            }
            ProcessTerminator::For {
                local,
                iterable,
                body,
                exit,
                ..
            } => {
                // A value read in a loop that stays would be built again on
                // every iteration.
                env.remove(&Key::Local(*local));
                env.retain(|_, known| !matches!(known, Known::Value(_)));
                // The variable takes each number of the range, and only those.
                let mut inside = env.clone();
                if let Some(range) = self.loop_range(*iterable, &env) {
                    set(&mut inside, *local, self.narrowed(*local, range));
                }
                vec![(*body, inside), (*exit, env)]
            }
            ProcessTerminator::Suspend { .. } => {
                self.forget(&mut env, flag::STATE);
                successors(terminator)
                    .into_iter()
                    .map(|next| (next, env.clone()))
                    .collect()
            }
            ProcessTerminator::Return { .. }
            | ProcessTerminator::Stop { .. }
            | ProcessTerminator::Finish { .. } => Vec::new(),
        }
    }

    /// The block a `match` on a known scrutinee goes to, when every pattern
    /// up to the one that matches is one this pass can decide.
    fn decided_arm(&self, terminator: &ProcessTerminator, env: &Env) -> Option<ProcessBlockId> {
        let ProcessTerminator::Match {
            scrutinee,
            arms,
            fallback,
        } = terminator
        else {
            return None;
        };
        let scrutinee = self.eval(*scrutinee, env)?;
        for arm in arms {
            if matches(&arm.pattern, scrutinee)? {
                return Some(arm.block);
            }
        }
        *fallback
    }

    // ----- rewriting ---------------------------------------------------------------

    /// Read each local as what it is known to hold, and take the arm of each
    /// branch and `match` that is decided. Returns the loops whose ranges are
    /// constant, with the values their variables take.
    fn rewrite(&mut self, facts: &[Option<Env>]) -> Vec<(ProcessBlockId, Vec<i128>)> {
        let mut loops = Vec::new();
        for (block, known) in facts.iter().enumerate() {
            let Some(mut env) = known.clone() else {
                continue;
            };
            let instructions = std::mem::take(&mut self.process.blocks[block].instructions);
            let mut rewritten = Vec::with_capacity(instructions.len());
            for instruction in instructions {
                let instruction = self.rewrite_instruction(instruction, &env);
                self.transfer(&instruction, &mut env);
                rewritten.push(instruction);
            }
            self.process.blocks[block].instructions = rewritten;
            let terminator = self.process.blocks[block].terminator.clone();
            let terminator = match terminator {
                ProcessTerminator::Branch {
                    condition,
                    then_block,
                    else_block,
                } => match self.eval(condition, &env) {
                    Some(0) => ProcessTerminator::Goto(else_block),
                    Some(_) => ProcessTerminator::Goto(then_block),
                    None if !self.has(condition, flag::EFFECT) => ProcessTerminator::Branch {
                        condition: self.substitute(condition, &env, &mut HashMap::new()),
                        then_block,
                        else_block,
                    },
                    None => ProcessTerminator::Branch {
                        condition,
                        then_block,
                        else_block,
                    },
                },
                ProcessTerminator::Match {
                    scrutinee,
                    arms,
                    fallback,
                } => {
                    let decided = self.decided_arm(
                        &ProcessTerminator::Match {
                            scrutinee,
                            arms: arms.clone(),
                            fallback,
                        },
                        &env,
                    );
                    match decided {
                        Some(next) => ProcessTerminator::Goto(next),
                        None => ProcessTerminator::Match {
                            scrutinee: if self.has(scrutinee, flag::EFFECT) {
                                scrutinee
                            } else {
                                self.substitute(scrutinee, &env, &mut HashMap::new())
                            },
                            arms,
                            fallback,
                        },
                    }
                }
                ProcessTerminator::For {
                    local,
                    iterable,
                    body,
                    exit,
                    span,
                } => {
                    if let Some(values) = self.range_values(iterable, &env) {
                        loops.push((ProcessBlockId(block as u32), values));
                    }
                    ProcessTerminator::For {
                        local,
                        iterable,
                        body,
                        exit,
                        span,
                    }
                }
                ProcessTerminator::Suspend {
                    operation,
                    arguments,
                    resume,
                    span,
                } if !arguments
                    .iter()
                    .any(|argument| self.has(*argument, flag::EFFECT)) =>
                {
                    let mut done = HashMap::new();
                    let arguments = arguments
                        .iter()
                        .map(|argument| self.substitute(*argument, &env, &mut done))
                        .collect();
                    ProcessTerminator::Suspend {
                        operation,
                        arguments,
                        resume,
                        span,
                    }
                }
                ProcessTerminator::Return {
                    value: Some(value),
                    span,
                } if !self.has(value, flag::EFFECT) => ProcessTerminator::Return {
                    value: Some(self.substitute(value, &env, &mut HashMap::new())),
                    span,
                },
                other => other,
            };
            self.process.blocks[block].terminator = terminator;
        }
        loops
    }

    /// `instruction` reading what `env` knows. One that calls something
    /// that may write a local is left as it is.
    fn rewrite_instruction(
        &mut self,
        instruction: ProcessInstruction,
        env: &Env,
    ) -> ProcessInstruction {
        if env.is_empty()
            || process_instruction_values(&instruction)
                .iter()
                .any(|value| self.has(*value, flag::EFFECT))
        {
            return instruction;
        }
        let mut done = HashMap::new();
        match instruction {
            ProcessInstruction::Declare {
                local,
                initializer,
                span,
            } => ProcessInstruction::Declare {
                local,
                initializer: initializer.map(|value| self.substitute(value, env, &mut done)),
                span,
            },
            ProcessInstruction::Assign {
                semantics,
                driver_context,
                target,
                value,
                span,
            } => ProcessInstruction::Assign {
                semantics,
                driver_context,
                target: self.substitute_place(target, env, &mut done),
                value: self.substitute(value, env, &mut done),
                span,
            },
            ProcessInstruction::Schedule {
                driver_context,
                target,
                value,
                delay,
                span,
            } => ProcessInstruction::Schedule {
                driver_context,
                target,
                value: self.substitute(value, env, &mut done),
                delay: self.substitute(delay, env, &mut done),
                span,
            },
            ProcessInstruction::Runtime {
                operation,
                arguments,
                format,
                span,
            } if !matches!(operation, ProcessRuntimeOp::Call(_)) => {
                let arguments = arguments
                    .iter()
                    .map(|argument| self.substitute(*argument, env, &mut done))
                    .collect();
                let format = format.map(|parts| {
                    parts
                        .into_iter()
                        .map(|part| match part {
                            ProcessFormatPart::Value { value, kind, spec } => {
                                ProcessFormatPart::Value {
                                    value: self.substitute(value, env, &mut done),
                                    kind,
                                    spec,
                                }
                            }
                            other => other,
                        })
                        .collect()
                });
                ProcessInstruction::Runtime {
                    operation,
                    arguments,
                    format,
                    span,
                }
            }
            runtime @ ProcessInstruction::Runtime { .. } => runtime,
        }
    }

    /// The values a `for` over `iterable` gives its variable, when its
    /// bounds are known: inclusive, stepping toward the right bound.
    fn loop_range(&self, iterable: ProcessValueId, env: &Env) -> Option<(i128, i128)> {
        let Kind::Range {
            left: Some(left),
            right: Some(right),
        } = self.ir.values.get(iterable.0 as usize)?.kind
        else {
            return None;
        };
        let (left, right) = (self.bounds(left, env)?, self.bounds(right, env)?);
        let range = (left.0.min(right.0), left.1.max(right.1));
        // Bounds are taken as signed 64-bit numbers.
        let signed = (i128::from(i64::MIN), i128::from(i64::MAX));
        (intersect(range, signed)? == range).then_some(range)
    }

    fn range_values(&self, iterable: ProcessValueId, env: &Env) -> Option<Vec<i128>> {
        let Kind::Range {
            left: Some(left),
            right: Some(right),
        } = self.ir.values.get(iterable.0 as usize)?.kind
        else {
            return None;
        };
        let (left, right) = (self.eval(left, env)?, self.eval(right, env)?);
        let count = usize::try_from(left.abs_diff(right)).ok()?.checked_add(1)?;
        if count > LOOP_BUDGET {
            return None;
        }
        Some(if left <= right {
            (left..=right).collect()
        } else {
            (right..=left).rev().collect()
        })
    }

    // ----- unrolling ---------------------------------------------------------------

    /// Unroll the loop `header` heads into one copy of its body per value of
    /// its variable. A loop that suspends, that is entered other than through
    /// its header, or whose copies would exceed the budget stays a loop.
    fn unroll(&mut self, header: ProcessBlockId, values: &[i128]) -> bool {
        let ProcessTerminator::For {
            local,
            body,
            exit,
            span,
            ..
        } = self.process.blocks[header.0 as usize].terminator
        else {
            return false;
        };
        // The header's own statements would run once per iteration.
        if !self.process.blocks[header.0 as usize]
            .instructions
            .is_empty()
        {
            return false;
        }
        let Some(region) = self.loop_region(header, body) else {
            return false;
        };
        // A copy of the body would share its calls' values with the others,
        // and the emitter builds a value once where one block leads to the
        // next: a call with an effect would run only in the first copy.
        let read: Vec<ProcessValueId> = region
            .iter()
            .flat_map(|block| {
                let block = &self.process.blocks[block.0 as usize];
                block
                    .instructions
                    .iter()
                    .flat_map(process_instruction_values)
                    .chain(process_terminator_values(&block.terminator))
                    .collect::<Vec<_>>()
            })
            .collect();
        if read.into_iter().any(|value| self.has(value, flag::EFFECT)) {
            return false;
        }
        let cost: usize = region
            .iter()
            .map(|block| self.process.blocks[block.0 as usize].instructions.len() + 1)
            .sum();
        let added = cost.saturating_mul(values.len());
        if added > LOOP_BUDGET || self.grown + added > PROCESS_BUDGET {
            return false;
        }
        // The variable, as the body reads it: none, when it reads it nowhere.
        let place = self.place(local);
        if place.is_some() && !self.numeric[local.0 as usize] {
            return false;
        }
        self.grown += added;
        let copies: Vec<(ProcessBlockId, HashMap<ProcessBlockId, ProcessBlockId>)> = values
            .iter()
            .map(|_| {
                let entry = self.process.push_block();
                let blocks = region
                    .iter()
                    .map(|block| (*block, self.process.push_block()))
                    .collect();
                (entry, blocks)
            })
            .collect();
        for (index, (entry, blocks)) in copies.iter().enumerate() {
            let next = copies.get(index + 1).map_or(exit, |(entry, _)| *entry);
            let mut instructions = Vec::new();
            if let Some(place) = place {
                let value = self.constant_like(place, values[index]);
                instructions.push(ProcessInstruction::Assign {
                    semantics: ProcessAssignment::ImmediateLocal,
                    driver_context: None,
                    target: place,
                    value,
                    span,
                });
            }
            let entry_block = &mut self.process.blocks[entry.0 as usize];
            entry_block.instructions = instructions;
            entry_block.terminator = ProcessTerminator::Goto(blocks[&body]);
            for (original, copy) in blocks {
                let mut block = self.process.blocks[original.0 as usize].clone();
                block.id = *copy;
                retarget(&mut block.terminator, |target| {
                    if target == header {
                        next
                    } else {
                        blocks.get(&target).copied().unwrap_or(target)
                    }
                });
                self.process.blocks[copy.0 as usize] = block;
            }
        }
        self.process.blocks[header.0 as usize].terminator =
            ProcessTerminator::Goto(copies.first().map_or(exit, |(entry, _)| *entry));
        true
    }

    /// The blocks of the loop `header` heads: those that `body` reaches and
    /// that come back to the header, none of them reached from outside but
    /// through the header, and none suspending.
    fn loop_region(
        &self,
        header: ProcessBlockId,
        body: ProcessBlockId,
    ) -> Option<Vec<ProcessBlockId>> {
        let predecessors = self.predecessors();
        let mut reached = HashSet::new();
        let mut stack = vec![body];
        while let Some(block) = stack.pop() {
            if block == header || !reached.insert(block) {
                continue;
            }
            stack.extend(successors(
                &self.process.blocks[block.0 as usize].terminator,
            ));
        }
        let mut region = HashSet::new();
        let mut stack: Vec<_> = predecessors[header.0 as usize]
            .iter()
            .copied()
            .filter(|block| reached.contains(block))
            .collect();
        while let Some(block) = stack.pop() {
            if !reached.contains(&block) || !region.insert(block) {
                continue;
            }
            stack.extend(
                predecessors[block.0 as usize]
                    .iter()
                    .copied()
                    .filter(|block| *block != header),
            );
        }
        if !region.contains(&body) {
            return None;
        }
        for block in &region {
            if matches!(
                self.process.blocks[block.0 as usize].terminator,
                ProcessTerminator::Suspend { .. }
            ) {
                return None;
            }
            let entered_from_outside = predecessors[block.0 as usize]
                .iter()
                .any(|from| !(region.contains(from) || *from == header && *block == body));
            if entered_from_outside {
                return None;
            }
        }
        let mut region: Vec<_> = region.into_iter().collect();
        region.sort_unstable_by_key(|block| block.0);
        Some(region)
    }

    /// A read of `local` already in the arena, to write it through.
    fn place(&mut self, local: ProcessLocalId) -> Option<ProcessValueId> {
        if self.places.is_none() {
            let mut places = HashMap::new();
            for (index, value) in self.ir.values.iter().enumerate() {
                if let Kind::Local { process, local } = value.kind {
                    if process == self.process.id {
                        places.entry(local).or_insert(ProcessValueId(index as u32));
                    }
                }
            }
            self.places = Some(places);
        }
        self.places.as_ref()?.get(&local).copied()
    }

    fn predecessors(&self) -> Vec<Vec<ProcessBlockId>> {
        let mut predecessors = vec![Vec::new(); self.process.blocks.len()];
        for block in &self.process.blocks {
            for next in successors(&block.terminator) {
                predecessors[next.0 as usize].push(block.id);
            }
        }
        predecessors
    }

    // ----- cleanup ------------------------------------------------------------------

    /// Drop the writes of locals nothing reads any more, where the value
    /// written has no effect and cannot fail.
    fn drop_dead_writes(&mut self) {
        let mut seen = HashSet::new();
        let mut read = HashSet::new();
        for block in &self.process.blocks {
            for instruction in &block.instructions {
                match instruction {
                    ProcessInstruction::Assign { target, value, .. }
                        if matches!(self.ir.values[target.0 as usize].kind, Kind::Local { .. }) =>
                    {
                        self.locals_read(*value, &mut seen, &mut read);
                    }
                    _ => {
                        for value in process_instruction_values(instruction) {
                            self.locals_read(value, &mut seen, &mut read);
                        }
                    }
                }
            }
            for value in process_terminator_values(&block.terminator) {
                self.locals_read(value, &mut seen, &mut read);
            }
        }
        let process = self.process.id;
        let mut blocks = std::mem::take(&mut self.process.blocks);
        for block in &mut blocks {
            let instructions = std::mem::take(&mut block.instructions);
            for instruction in instructions {
                let dead = match &instruction {
                    ProcessInstruction::Declare {
                        local, initializer, ..
                    } => {
                        !read.contains(local)
                            && !self.ranged[local.0 as usize]
                            && initializer.is_none_or(|value| self.droppable(value))
                    }
                    ProcessInstruction::Assign {
                        semantics: ProcessAssignment::ImmediateLocal,
                        target,
                        value,
                        ..
                    } => match self.ir.values[target.0 as usize].kind {
                        Kind::Local {
                            process: owner,
                            local,
                        } if owner == process => {
                            !read.contains(&local)
                                && !self.ranged[local.0 as usize]
                                && self.droppable(*value)
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if !dead {
                    block.instructions.push(instruction);
                }
            }
        }
        self.process.blocks = blocks;
    }

    /// Send a branch or `match` whose arms all come to the same block,
    /// doing nothing on the way, straight there, when its condition has no
    /// effect and cannot fail.
    fn join_empty_arms(&mut self) {
        let through = |blocks: &[ProcessBlock], mut block: ProcessBlockId| {
            for _ in 0..blocks.len() {
                match &blocks[block.0 as usize] {
                    ProcessBlock {
                        instructions,
                        terminator: ProcessTerminator::Goto(next),
                        ..
                    } if instructions.is_empty() && *next != block => block = *next,
                    _ => break,
                }
            }
            block
        };
        for block in 0..self.process.blocks.len() {
            let (tested, arms) = match &self.process.blocks[block].terminator {
                ProcessTerminator::Branch {
                    condition,
                    then_block,
                    else_block,
                } => (*condition, vec![*then_block, *else_block]),
                ProcessTerminator::Match {
                    scrutinee,
                    arms,
                    fallback,
                } => (
                    *scrutinee,
                    arms.iter().map(|arm| arm.block).chain(*fallback).collect(),
                ),
                _ => continue,
            };
            let ends: Vec<_> = arms
                .iter()
                .map(|arm| through(&self.process.blocks, *arm))
                .collect();
            if !ends.is_empty()
                && ends.windows(2).all(|pair| pair[0] == pair[1])
                && self.droppable(tested)
            {
                self.process.blocks[block].terminator = ProcessTerminator::Goto(ends[0]);
            }
        }
    }

    /// Join each block that only goes to the next with that block, when
    /// nothing else goes there.
    fn thread_jumps(&mut self) {
        let predecessors = self.predecessors();
        let mut count: Vec<usize> = predecessors.iter().map(Vec::len).collect();
        count[self.process.entry.0 as usize] += 1;
        for block in 0..self.process.blocks.len() {
            while let ProcessTerminator::Goto(next) = self.process.blocks[block].terminator {
                let next = next.0 as usize;
                if next == block || count[next] != 1 {
                    break;
                }
                let taken = std::mem::replace(
                    &mut self.process.blocks[next],
                    ProcessBlock::empty(ProcessBlockId(next as u32)),
                );
                count[next] = 0;
                let joined = &mut self.process.blocks[block];
                joined.instructions.extend(taken.instructions);
                joined.terminator = taken.terminator;
            }
        }
    }

    /// Drop the blocks nothing reaches and number the rest densely. Returns
    /// each old block's new number, `u32::MAX` for one dropped, or nothing
    /// when every block stays where it was.
    fn compact(&mut self) -> Vec<ProcessBlockId> {
        let count = self.process.blocks.len();
        let mut reached = vec![false; count];
        let mut stack = vec![self.process.entry];
        while let Some(block) = stack.pop() {
            if std::mem::replace(&mut reached[block.0 as usize], true) {
                continue;
            }
            stack.extend(successors(
                &self.process.blocks[block.0 as usize].terminator,
            ));
        }
        if reached.iter().all(|reached| *reached) {
            return Vec::new();
        }
        let mut numbers = vec![ProcessBlockId(u32::MAX); count];
        let mut next = 0;
        for (block, reached) in reached.iter().enumerate() {
            if *reached {
                numbers[block] = ProcessBlockId(next);
                next += 1;
            }
        }
        let blocks = std::mem::take(&mut self.process.blocks);
        self.process.blocks = blocks
            .into_iter()
            .zip(reached)
            .filter(|(_, reached)| *reached)
            .map(|(mut block, _)| {
                block.id = numbers[block.id.0 as usize];
                retarget(&mut block.terminator, |target| numbers[target.0 as usize]);
                block
            })
            .collect();
        self.process.entry = numbers[self.process.entry.0 as usize];
        // Which blocks an inlined call spans is for a debugger, which never
        // sees a reduced process.
        self.process.inline_calls.clear();
        numbers
    }
}

/// What a value's own node reads and does, before its operands'.
fn own_flags(node: &ProcessValue, process: ProcessId) -> u8 {
    let natural = matches!(node.ty, Some(Ty::Natural));
    match &node.kind {
        Kind::Local { process: owner, .. } if *owner == process => flag::LOCAL,
        Kind::Signal { .. } => flag::STATE,
        Kind::Storage(_) | Kind::StorageState { .. } => flag::STATE | flag::STORAGE,
        Kind::HostCall { .. } | Kind::ForeignCall { .. } | Kind::Call { .. } => flag::EFFECT,
        Kind::Format { .. } | Kind::Invalid => flag::OPAQUE,
        Kind::CheckedIndex { .. } => flag::FAIL,
        Kind::Binary { operation, .. } => match operation {
            Op::Div | Op::Rem | Op::SignedDiv | Op::SignedRem => flag::FAIL,
            Op::Add | Op::Sub | Op::Mul if natural => flag::FAIL,
            Op::Custom(_) => flag::EFFECT,
            _ => 0,
        },
        Kind::Unary { operation, .. } => match operation {
            ProcessUnaryOp::RealToInteger
            | ProcessUnaryOp::IntegerToNatural
            | ProcessUnaryOp::NaturalToInteger
            | ProcessUnaryOp::RealToNatural => flag::FAIL,
            ProcessUnaryOp::Neg if natural => flag::FAIL,
            _ => 0,
        },
        _ => 0,
    }
}

/// Record what `local` holds after a write: `None` when it is not known.
fn set(env: &mut Env, local: ProcessLocalId, known: Option<Known>) {
    match known {
        Some(known) => env.insert(Key::Local(local), known),
        None => env.remove(&Key::Local(local)),
    };
}

/// The number little-endian `words` spell, when an `i128` holds it.
fn words_value(words: &[u64]) -> Option<i128> {
    let mut result = 0i128;
    for &word in words.iter().rev() {
        result = result.checked_shl(64)?.checked_add(i128::from(word))?;
    }
    Some(result)
}

/// Whether `value`'s type can hold `result`. A type this pass does not know
/// holds nothing it computed.
fn fits(node: &ProcessValue, result: i128) -> bool {
    match &node.ty {
        Some(Ty::Integer) => i64::try_from(result).is_ok(),
        Some(Ty::Natural) => u64::try_from(result).is_ok(),
        _ if node.bit_width == Some(1) => (0..=1).contains(&result),
        // An untyped literal: its value is its meaning.
        None => matches!(node.kind, Kind::Number(_)),
        _ => false,
    }
}

/// `left operation right` on numbers, for the operations whose result this
/// pass knows exactly; `None` where it would fail or wrap.
fn arithmetic(operation: &ProcessBinaryOp, left: i128, right: i128) -> Option<i128> {
    let unsigned = left >= 0 && right >= 0;
    let truth = |holds: bool| i128::from(holds);
    Some(match operation {
        Op::Add | Op::SignedAdd => left.checked_add(right)?,
        Op::Sub | Op::SignedSub => left.checked_sub(right)?,
        Op::Mul | Op::SignedMul => left.checked_mul(right)?,
        Op::Div | Op::Rem if !unsigned || right == 0 => return None,
        Op::SignedDiv | Op::SignedRem if right == 0 => return None,
        Op::Div | Op::SignedDiv => left.checked_div(right)?,
        Op::Rem | Op::SignedRem => left.checked_rem(right)?,
        Op::Shl if unsigned && right < 64 => left.checked_shl(right as u32)?,
        Op::Shr if unsigned && right < 128 => left >> right,
        Op::ArithmeticShr if (0..64).contains(&right) => left >> right,
        Op::And | Op::Or | Op::Xor if !unsigned => return None,
        Op::And => left & right,
        Op::Or => left | right,
        Op::Xor => left ^ right,
        Op::Eq => truth(left == right),
        Op::Ne => truth(left != right),
        Op::Lt | Op::Le | Op::Gt | Op::Ge if !unsigned => return None,
        Op::Lt | Op::SignedLt => truth(left < right),
        Op::Le | Op::SignedLe => truth(left <= right),
        Op::Gt | Op::SignedGt => truth(left > right),
        Op::Ge | Op::SignedGe => truth(left >= right),
        _ => return None,
    })
}

/// How [`join`] meets two ranges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Meet {
    /// Into one that holds both: on an edge forward.
    Hull,
    /// Each bound that moved, to as far as it goes: on an edge back to a
    /// loop's head, so that the loop's facts settle.
    Widen,
    /// Only what stays the same.
    Keep,
}

/// Keep in `known` what `incoming` also knows, ranges met as `meet` says.
/// Returns whether `known` changed.
fn join(known: &mut Env, incoming: &Env, meet: Meet) -> bool {
    let mut changed = false;
    known.retain(|key, value| {
        let Some(other) = incoming.get(key) else {
            changed = true;
            return false;
        };
        if other == value {
            return true;
        }
        let range = |known: &Known| match *known {
            Known::Const(constant) => Some((constant, constant)),
            Known::Range(low, high) => Some((low, high)),
            Known::Value(_) => None,
        };
        let met = match (meet, range(value), range(other)) {
            (Meet::Hull, Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
            (Meet::Widen, Some(a), Some(b)) => Some((
                if b.0 < a.0 { i128::MIN } else { a.0 },
                if b.1 > a.1 { i128::MAX } else { a.1 },
            )),
            _ => None,
        };
        let Some(met) = met else {
            changed = true;
            return false;
        };
        let met = Known::Range(met.0, met.1);
        changed |= met != *value;
        *value = met;
        true
    });
    changed
}

/// The numbers both ranges hold, when there are any.
fn intersect(a: (i128, i128), b: (i128, i128)) -> Option<(i128, i128)> {
    let range = (a.0.max(b.0), a.1.min(b.1));
    (range.0 <= range.1).then_some(range)
}

/// Every number a read of `node`'s type may give.
fn type_range(node: &ProcessValue) -> Option<(i128, i128)> {
    match node.ty {
        Some(Ty::Integer) => Some((i128::from(i64::MIN), i128::from(i64::MAX))),
        Some(Ty::Natural) => Some((0, i128::from(u64::MAX))),
        _ => None,
    }
}

/// Whether `pattern` matches `value`, when this pass can tell.
fn matches(pattern: &ProcessPattern, value: i128) -> Option<bool> {
    match pattern {
        ProcessPattern::Wildcard => Some(true),
        ProcessPattern::Number(ProcessNumber::Integer(words)) => Some(words_value(words)? == value),
        ProcessPattern::Range { left, right } => {
            let (low, high) = ((*left).min(*right), (*left).max(*right));
            Some((i128::from(low)..=i128::from(high)).contains(&value))
        }
        ProcessPattern::Or(patterns) => {
            for pattern in patterns {
                if matches(pattern, value)? {
                    return Some(true);
                }
            }
            Some(false)
        }
        _ => None,
    }
}

/// The blocks `terminator` may go to.
fn successors(terminator: &ProcessTerminator) -> Vec<ProcessBlockId> {
    match terminator {
        ProcessTerminator::Goto(next) => vec![*next],
        ProcessTerminator::Branch {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        ProcessTerminator::Match { arms, fallback, .. } => {
            arms.iter().map(|arm| arm.block).chain(*fallback).collect()
        }
        ProcessTerminator::For { body, exit, .. } => vec![*body, *exit],
        ProcessTerminator::Suspend {
            operation, resume, ..
        } => std::iter::once(*resume)
            .chain(operation.timeout())
            .collect(),
        ProcessTerminator::Return { .. }
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => Vec::new(),
    }
}

/// Send each edge of `terminator` where `map` says.
fn retarget(
    terminator: &mut ProcessTerminator,
    mut map: impl FnMut(ProcessBlockId) -> ProcessBlockId,
) {
    match terminator {
        ProcessTerminator::Goto(next) => *next = map(*next),
        ProcessTerminator::Branch {
            then_block,
            else_block,
            ..
        } => {
            *then_block = map(*then_block);
            *else_block = map(*else_block);
        }
        ProcessTerminator::Match { arms, fallback, .. } => {
            for arm in arms {
                arm.block = map(arm.block);
            }
            if let Some(fallback) = fallback {
                *fallback = map(*fallback);
            }
        }
        ProcessTerminator::For { body, exit, .. } => {
            *body = map(*body);
            *exit = map(*exit);
        }
        ProcessTerminator::Suspend {
            operation, resume, ..
        } => {
            *resume = map(*resume);
            if let ProcessSuspendOp::AwaitConditionFor { timeout } = operation {
                *timeout = map(*timeout);
            }
        }
        ProcessTerminator::Return { .. }
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => {}
    }
}
