//! One arena node as the expression the constant evaluator reads.

use super::*;

/// Inspect one arena node with caller-supplied child handles. Source
/// normalization uses compact references, never recursive tree expansion.
pub(super) fn digital_node(
    ir: &ProcessIr,
    id: ProcessValueId,
    child: impl Fn(ProcessValueId) -> Result<Expr, String>,
) -> Result<Expr, String> {
    let value = ir
        .values
        .get(id.0 as usize)
        .ok_or_else(|| format!("missing Process value {id:?}"))?;
    // Production values are appended after their operands. Enforce that
    // invariant here as well: projection runs before full Design validation,
    // and a malformed arena must return an error, not recurse forever.
    let child_expression = |dependency: ProcessValueId| {
        if dependency.0 >= id.0 {
            return Err(format!(
                "Process value {id:?} has non-dominating dependency {dependency:?}"
            ));
        }
        child(dependency)
    };
    let recurse = |child| child_expression(child).map(Box::new);
    let expression = match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => match words.as_slice() {
            [] => Expr::Const(0),
            [word] => Expr::Const(*word),
            _ => Expr::WideConst(words.clone()),
        },
        ProcessValueKind::Number(ProcessNumber::Real(bits)) => Expr::Real(f64::from_bits(*bits)),
        ProcessValueKind::Char(character) => Expr::Logic(*character),
        ProcessValueKind::Signal { signals, state } => {
            let [signal] = signals.as_slice() else {
                return Err(format!(
                    "Process value {id:?} combines {} signals in a scalar digital expression",
                    signals.len()
                ));
            };
            match state {
                ProcessSignalState::Current => Expr::Current(*signal),
                ProcessSignalState::Old => Expr::Old(*signal),
                ProcessSignalState::Event => Expr::Event(*signal),
            }
        }
        ProcessValueKind::Unary { operation, operand } => Expr::Unary {
            op: match operation {
                ProcessUnaryOp::Neg => UnOp::Neg,
                ProcessUnaryOp::Not => UnOp::Not,
                ProcessUnaryOp::RealToInteger => UnOp::RealToInt,
                ProcessUnaryOp::IntegerToReal => UnOp::IntToReal,
                ProcessUnaryOp::IntegerToNatural => UnOp::IntToNatural,
                ProcessUnaryOp::NaturalToInteger => UnOp::NaturalToInt,
                ProcessUnaryOp::RealToNatural => UnOp::RealToNatural,
                ProcessUnaryOp::NaturalToReal => UnOp::NaturalToReal,
                ProcessUnaryOp::Fits { width, signed } => UnOp::Fits {
                    width: *width,
                    signed: *signed,
                },
                ProcessUnaryOp::WordToNumber { width, signed } => UnOp::WordToNumber {
                    width: *width,
                    signed: *signed,
                },
                ProcessUnaryOp::Real(function) => UnOp::Real(*function),
            },
            rhs: recurse(*operand)?,
        },
        ProcessValueKind::RawResize { operand } | ProcessValueKind::InlineCall { operand, .. } => {
            child_expression(*operand)?
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => Expr::Binary {
            op: digital_binary(operation)?,
            lhs: recurse(*left)?,
            rhs: recurse(*right)?,
        },
        ProcessValueKind::BitSlice { base, high, low } => Expr::Slice {
            base: recurse(*base)?,
            hi: *high,
            lo: *low,
        },
        ProcessValueKind::TableLookup { table, index } => Expr::TableLookup {
            table: *table,
            index: recurse(*index)?,
        },
        // What a value may be is checked where it runs, not scheduled.
        ProcessValueKind::CheckedIndex {
            index, value: true, ..
        } => child_expression(*index)?,
        ProcessValueKind::CheckedIndex {
            index,
            valid,
            left,
            right,
            span,
            value: false,
        } => Expr::CheckedIndex {
            index: recurse(*index)?,
            valid: recurse(*valid)?,
            left: *left,
            right: *right,
            span: *span,
        },
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => Expr::Select {
            cond: recurse(*condition)?,
            then: recurse(*then_value)?,
            els: recurse(*else_value)?,
        },
        ProcessValueKind::MetaCompare {
            not_equal,
            operands,
            inner,
        } => Expr::MetaCmp {
            ne: *not_equal,
            operands: operands
                .iter()
                .map(|operand| child_expression(*operand))
                .collect::<Result<Vec<_>, _>>()?,
            inner: recurse(*inner)?,
        },
        ProcessValueKind::ForeignCall {
            name,
            arguments,
            float_arguments,
            integer_arguments,
            float_result,
            integer_result,
            c_arguments,
            c_result,
            ..
        } => Expr::CCall {
            name: name.clone(),
            args: arguments
                .iter()
                .map(|argument| child_expression(*argument))
                .collect::<Result<Vec<_>, _>>()?,
            f64_args: float_arguments.clone(),
            integer_args: integer_arguments.clone(),
            f64_ret: *float_result,
            integer_ret: *integer_result,
            c_args: c_arguments.clone(),
            c_ret: *c_result,
        },
        ProcessValueKind::Invalid => Expr::Unknown,
        other => {
            return Err(format!(
                "Process value {id:?} cannot derive a digital scheduler expression from {other:?}"
            ));
        }
    };
    Ok(expression)
}

fn digital_binary(operation: &ProcessBinaryOp) -> Result<BinOp, String> {
    Ok(match operation {
        ProcessBinaryOp::Add => BinOp::Add,
        ProcessBinaryOp::Sub => BinOp::Sub,
        ProcessBinaryOp::Mul => BinOp::Mul,
        ProcessBinaryOp::Div => BinOp::Div,
        ProcessBinaryOp::Rem => BinOp::Rem,
        ProcessBinaryOp::SignedAdd => BinOp::SAdd,
        ProcessBinaryOp::SignedSub => BinOp::SSub,
        ProcessBinaryOp::SignedMul => BinOp::SMul,
        ProcessBinaryOp::SignedDiv => BinOp::SDiv,
        ProcessBinaryOp::SignedRem => BinOp::SRem,
        ProcessBinaryOp::And => BinOp::And,
        ProcessBinaryOp::Or => BinOp::Or,
        ProcessBinaryOp::Xor => BinOp::Xor,
        ProcessBinaryOp::Shl => BinOp::Shl,
        ProcessBinaryOp::Shr => BinOp::Shr,
        ProcessBinaryOp::ArithmeticShr => BinOp::AShr,
        ProcessBinaryOp::Eq => BinOp::Eq,
        ProcessBinaryOp::Ne => BinOp::Ne,
        ProcessBinaryOp::Lt => BinOp::Lt,
        ProcessBinaryOp::Le => BinOp::Le,
        ProcessBinaryOp::Gt => BinOp::Gt,
        ProcessBinaryOp::Ge => BinOp::Ge,
        ProcessBinaryOp::SignedLt => BinOp::SLt,
        ProcessBinaryOp::SignedLe => BinOp::SLe,
        ProcessBinaryOp::SignedGt => BinOp::SGt,
        ProcessBinaryOp::SignedGe => BinOp::SGe,
        ProcessBinaryOp::FloatAdd => BinOp::FAdd,
        ProcessBinaryOp::FloatSub => BinOp::FSub,
        ProcessBinaryOp::FloatMul => BinOp::FMul,
        ProcessBinaryOp::FloatDiv => BinOp::FDiv,
        ProcessBinaryOp::FloatRem => BinOp::FRem,
        ProcessBinaryOp::FloatCall(function) => BinOp::FCall(*function),
        ProcessBinaryOp::FloatEq => BinOp::FEq,
        ProcessBinaryOp::FloatNe => BinOp::FNe,
        ProcessBinaryOp::FloatLt => BinOp::FLt,
        ProcessBinaryOp::FloatLe => BinOp::FLe,
        ProcessBinaryOp::FloatGt => BinOp::FGt,
        ProcessBinaryOp::FloatGe => BinOp::FGe,
        // No source expression that folds has either.
        ProcessBinaryOp::Resolve | ProcessBinaryOp::Custom(_) => {
            return Err(format!("{operation:?} has no normalized digital opcode"));
        }
    })
}

/// The whole tree of `id`, which unit tests match on.
#[cfg(test)]
pub(crate) fn digital_expression(ir: &ProcessIr, id: ProcessValueId) -> Result<Expr, String> {
    digital_node(ir, id, |child| digital_expression(ir, child))
}
