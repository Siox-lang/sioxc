//! Which `integer` arithmetic can leave 64 bits. An `integer` is a mathematical
//! number, as VHDL's: a result outside is an error and never a wrap. What
//! lists the places to report (`Design::arithmetic_sites`) and what emits the
//! checks both ask here, so neither has one the other lacks.
//!
//! A check is left out where the ranges of the operands show that the result
//! fits: numbers, ranged integers, vectors read as numbers and the counters of
//! loops over known ranges, with arithmetic on them.

use super::process::{arena_constant_integer, ProcessInstruction, ProcessTerminator};
use super::*;
use crate::types::Ty;
use ProcessBinaryOp as Op;

/// The least and the greatest number a value can be.
type Range = (i128, i128);

/// Every `integer`.
const WORD: Range = (i64::MIN as i128, i64::MAX as i128);

/// How many operations deep a range is worked out.
const DEPTH: u32 = 6;

/// Whether `value` is `integer` arithmetic whose result may leave 64 bits.
pub(crate) fn integer_can_overflow(ir: &ProcessIr, value: &ProcessValue) -> bool {
    arithmetic(ir, value, 0).is_some_and(|(low, high)| low < WORD.0 || high > WORD.1)
}

/// Whether `value` divides what may be the least `integer` by what may be -1,
/// which gives one past the greatest.
pub(crate) fn quotient_can_overflow(ir: &ProcessIr, value: &ProcessValue) -> bool {
    let ProcessValueKind::Binary {
        operation: Op::SignedDiv,
        left,
        right,
    } = &value.kind
    else {
        return false;
    };
    let by = range(ir, *right, 0);
    by.0 <= -1 && by.1 >= -1 && range(ir, *left, 0).0 == WORD.0
}

/// Whether the operation of `value` itself may fail: an overflow, a division
/// by zero, a `natural` below 0, a conversion of a number the result has not.
/// `laid_natural` says whether a value is laid out as a `natural`.
pub(crate) fn arithmetic_can_fail(
    ir: &ProcessIr,
    value: &ProcessValue,
    laid_natural: impl Fn(ProcessValueId) -> bool,
) -> bool {
    if integer_can_overflow(ir, value) || quotient_can_overflow(ir, value) {
        return true;
    }
    let (operation, left, right) = match &value.kind {
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => (operation, *left, *right),
        ProcessValueKind::Unary { operation, .. } => {
            return matches!(
                operation,
                ProcessUnaryOp::RealToInteger
                    | ProcessUnaryOp::RealToNatural
                    | ProcessUnaryOp::IntegerToNatural
                    | ProcessUnaryOp::NaturalToInteger
                    | ProcessUnaryOp::Fits { .. }
                    | ProcessUnaryOp::WordToNumber { .. }
            );
        }
        _ => return false,
    };
    let natural = |id: ProcessValueId| {
        (ir.values.get(id.0 as usize)).is_some_and(|value| matches!(value.ty, Some(Ty::Natural)))
            || laid_natural(id)
    };
    match operation {
        Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => natural(left) || natural(right),
        Op::SignedDiv | Op::SignedRem => !arena_constant_integer(right, &ir.values)
            .is_some_and(|value| value != 0 && value != -1),
        _ => false,
    }
}

/// The numbers an `unsigned` or `signed` of `width` bits has.
pub(crate) fn vector_range(width: u32, signed: bool) -> (i128, i128) {
    match (signed, width) {
        (_, 0) => (0, 0),
        (true, width) => {
            let half = 1i128 << (width - 1).min(100);
            (-half, half - 1)
        }
        (false, width) => (0, (1i128 << width.min(100)) - 1),
    }
}

/// Whether `value`, a number, is known to be one a vector has.
pub(crate) fn number_fits(ir: &ProcessIr, value: ProcessValueId, width: u32, signed: bool) -> bool {
    let of_vector = vector_range(width, signed);
    let number = if matches!(ir.values[value.0 as usize].ty, Some(Ty::Natural)) {
        arena_constant_integer(value, &ir.values).map_or((0, u64::MAX.into()), |n| (n, n))
    } else {
        range(ir, value, 0)
    };
    of_vector.0 <= number.0 && number.1 <= of_vector.1
}

/// Whether `value`, a number, is known to be one of `left` to `right`, in
/// either order.
pub(crate) fn number_within(ir: &ProcessIr, value: ProcessValueId, left: i64, right: i64) -> bool {
    let number = range(ir, value, 0);
    i128::from(left.min(right)) <= number.0 && number.1 <= i128::from(left.max(right))
}

/// Note the numbers each loop counter of `design` can be, for the arithmetic
/// on it ([`ProcessLocal::range`]).
pub(crate) fn mark_counter_ranges(design: &mut Design) {
    let ir = &mut design.process_ir;
    // A bound may be an outer loop's counter: a round for each loop around.
    for _ in 0..4 {
        let mut found = Vec::new();
        for (index, process) in ir.processes.iter().enumerate() {
            for block in &process.blocks {
                let ProcessTerminator::For {
                    local, iterable, ..
                } = &block.terminator
                else {
                    continue;
                };
                let Some(ProcessValueKind::Range {
                    left: Some(left),
                    right: Some(right),
                }) = (ir.values.get(iterable.0 as usize)).map(|value| &value.kind)
                else {
                    continue;
                };
                let range = hull(range(ir, *left, 0), range(ir, *right, 0));
                let range = (range.0 as i64, range.1 as i64);
                let counter = &process.locals[local.0 as usize];
                if range != (i64::MIN, i64::MAX)
                    && counter.range != Some(range)
                    && counts_only(ir, process, *local)
                {
                    found.push((index, *local, range));
                }
            }
        }
        if found.is_empty() {
            break;
        }
        for (process, local, range) in found {
            ir.processes[process].locals[local.0 as usize].range = Some(range);
        }
    }
}

/// Whether one loop, and nothing else, writes `local`.
fn counts_only(ir: &ProcessIr, process: &ProcessCfg, local: ProcessLocalId) -> bool {
    let mut loops = 0;
    for block in &process.blocks {
        if matches!(&block.terminator, ProcessTerminator::For { local: of, .. } if *of == local) {
            loops += 1;
        }
        for instruction in &block.instructions {
            let written = match instruction {
                ProcessInstruction::Declare {
                    local: of,
                    initializer,
                    ..
                } => *of == local && initializer.is_some(),
                ProcessInstruction::Assign { target, .. } => holds(ir, *target, process.id, local),
                ProcessInstruction::Schedule { .. } | ProcessInstruction::Runtime { .. } => false,
            };
            if written {
                return false;
            }
        }
    }
    loops == 1
}

/// Whether `local` occurs in the place `target`.
fn holds(ir: &ProcessIr, target: ProcessValueId, of: ProcessId, local: ProcessLocalId) -> bool {
    let mut pending = vec![target];
    while let Some(id) = pending.pop() {
        let Some(value) = ir.values.get(id.0 as usize) else {
            continue;
        };
        if matches!(value.kind, ProcessValueKind::Local { process, local: read }
            if process == of && read == local)
        {
            return true;
        }
        super::process::for_each_process_value_dependency(&value.kind, |id| pending.push(id));
    }
    false
}

fn hull(a: Range, b: Range) -> Range {
    (a.0.min(b.0), a.1.max(b.1))
}

/// The numbers `integer` arithmetic gives before its result is stored; `None`
/// where `value` is no such arithmetic.
fn arithmetic(ir: &ProcessIr, value: &ProcessValue, depth: u32) -> Option<Range> {
    if !matches!(value.ty, Some(Ty::Integer)) {
        return None;
    }
    let of = |id: ProcessValueId| range(ir, id, depth + 1);
    match &value.kind {
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Neg,
            operand,
        } => {
            let (low, high) = of(*operand);
            Some((-high, -low))
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } if matches!(
            operation,
            Op::Add | Op::SignedAdd | Op::Sub | Op::SignedSub | Op::Mul | Op::SignedMul
        ) =>
        {
            let (a, b) = (of(*left), of(*right));
            match operation {
                Op::Add | Op::SignedAdd => Some((a.0 + b.0, a.1 + b.1)),
                Op::Sub | Op::SignedSub => Some((a.0 - b.1, a.1 - b.0)),
                Op::Mul | Op::SignedMul => {
                    let ends = [a.0 * b.0, a.0 * b.1, a.1 * b.0, a.1 * b.1];
                    Some((*ends.iter().min()?, *ends.iter().max()?))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// The numbers `id` can be, inside [`WORD`]: a result outside stops the test.
fn range(ir: &ProcessIr, id: ProcessValueId, depth: u32) -> Range {
    let Some(value) = ir.values.get(id.0 as usize) else {
        return WORD;
    };
    let found = known_range(ir, id, value, depth).unwrap_or(WORD);
    let clipped = (found.0.max(WORD.0), found.1.min(WORD.1));
    if clipped.0 <= clipped.1 {
        clipped
    } else {
        WORD
    }
}

fn known_range(
    ir: &ProcessIr,
    id: ProcessValueId,
    value: &ProcessValue,
    depth: u32,
) -> Option<Range> {
    if let Some(number) = arena_constant_integer(id, &ir.values) {
        return Some((number, number));
    }
    if !matches!(value.ty, Some(Ty::Integer)) {
        return None;
    }
    let layout = (ir.value_layouts.get(id.0 as usize).and_then(Option::as_ref)).or_else(|| {
        match &value.kind {
            ProcessValueKind::Storage(storage) => ir.storages[storage.0 as usize].layout.as_ref(),
            ProcessValueKind::Local { process, local } => {
                let locals = &ir.processes.get(process.0 as usize)?.locals;
                locals.get(local.0 as usize)?.layout.as_ref()
            }
            _ => None,
        }
    });
    if let Some(LayoutKind::Scalar {
        domain: ScalarDomain::Integer,
        value_range: Some((left, right)),
        ..
    }) = layout.map(|layout| &layout.kind)
    {
        let (left, right) = (i128::from(*left), i128::from(*right));
        // With 0, which what is not written yet may hold.
        return Some((left.min(right).min(0), left.max(right).max(0)));
    }
    if depth >= DEPTH {
        return None;
    }
    let of = |id: ProcessValueId| range(ir, id, depth + 1);
    match &value.kind {
        ProcessValueKind::Local { process, local } => {
            let locals = &ir.processes.get(process.0 as usize)?.locals;
            let (low, high) = locals.get(local.0 as usize)?.range?;
            Some((i128::from(low), i128::from(high)))
        }
        ProcessValueKind::InlineCall { operand, .. } => Some(of(*operand)),
        // A vector of few bits read as a number, whichever sign it is given.
        ProcessValueKind::RawResize { operand } => {
            let operand = ir.values.get(operand.0 as usize)?;
            let width = operand.bit_width.filter(|width| (1..63).contains(width))?;
            matches!(operand.ty, Some(Ty::Array { .. }))
                .then(|| (-(1i128 << (width - 1)), (1i128 << width) - 1))
        }
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::WordToNumber { width, signed },
            ..
        } => Some(vector_range(*width, *signed)),
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Fits { width, signed },
            operand,
        } => {
            let (low, high) = vector_range(*width, *signed);
            let number = of(*operand);
            Some((number.0.max(low), number.1.min(high)))
        }
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => Some(hull(of(*then_value), of(*else_value))),
        ProcessValueKind::Binary {
            operation: Op::SignedRem,
            right,
            ..
        } => {
            let (low, high) = of(*right);
            let most = (low.abs().max(high.abs()) - 1).max(0);
            Some((-most, most))
        }
        _ => arithmetic(ir, value, depth),
    }
}
