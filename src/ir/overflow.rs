//! Which `integer` arithmetic can leave 64 bits. An `integer` is a mathematical
//! number, as VHDL's: a result outside is an error and never a wrap. What
//! lists the places to report (`Design::arithmetic_sites`) and what emits the
//! checks both ask here, so neither has one the other lacks.

use super::process::{arena_constant_integer, ProcessValue, ProcessValueId, ProcessValueKind};

/// Whether `value` is `integer` arithmetic whose result may leave 64 bits: a
/// check is left out where the operands' ranges show that it fits.
pub fn integer_can_overflow(values: &[ProcessValue], value: &ProcessValue) -> bool {
    integer_range(values, value, 0)
        .is_some_and(|(low, high)| low < i128::from(i64::MIN) || high > i128::from(i64::MAX))
}

/// The numbers `integer` arithmetic gives before its result is stored, from
/// the ranges of its operands; `None` where `value` is no such arithmetic.
fn integer_range(
    values: &[ProcessValue],
    value: &ProcessValue,
    depth: u32,
) -> Option<(i128, i128)> {
    use super::ProcessBinaryOp as B;
    if !matches!(value.ty, Some(crate::types::Ty::Integer)) {
        return None;
    }
    let operand = |id: ProcessValueId| operand_range(values, id, depth + 1);
    let corners = |a: (i128, i128), b: (i128, i128), of: fn(i128, i128) -> i128| {
        let all = [of(a.0, b.0), of(a.0, b.1), of(a.1, b.0), of(a.1, b.1)];
        (*all.iter().min().unwrap(), *all.iter().max().unwrap())
    };
    Some(match &value.kind {
        ProcessValueKind::Unary {
            operation: super::ProcessUnaryOp::Neg,
            operand: of,
        } => {
            let (low, high) = operand(*of);
            (-high, -low)
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match operation {
            B::Add | B::SignedAdd => corners(operand(*left), operand(*right), |a, b| a + b),
            B::Sub | B::SignedSub => corners(operand(*left), operand(*right), |a, b| a - b),
            B::Mul | B::SignedMul => {
                corners(operand(*left), operand(*right), |a, b| a.saturating_mul(b))
            }
            _ => return None,
        },
        _ => return None,
    })
}

/// The numbers an operand of `integer` arithmetic can hold.
fn operand_range(values: &[ProcessValue], id: ProcessValueId, depth: u32) -> (i128, i128) {
    let word = (i128::from(i64::MIN), i128::from(i64::MAX));
    let Some(value) = values.get(id.0 as usize) else {
        return word;
    };
    if let Some(number) = arena_constant_integer(id, values) {
        return (number, number);
    }
    if depth < 8 {
        if let Some((low, high)) = integer_range(values, value, depth) {
            return (low.max(word.0), high.min(word.1));
        }
        if let ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } = &value.kind
        {
            let then = operand_range(values, *then_value, depth + 1);
            let other = operand_range(values, *else_value, depth + 1);
            return (then.0.min(other.0), then.1.max(other.1));
        }
    }
    word
}
