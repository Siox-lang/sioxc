//! Widths of normalized source values.

use super::*;

/// Natural width of one dependency-ordered normalized value.
pub(super) fn normalized_value_width(
    process_ir: &ProcessIr,
    id: ProcessValueId,
    design: &Design,
) -> Option<u32> {
    let value = process_ir.values.get(id.0 as usize)?;
    if matches!(value.kind, ProcessValueKind::RawResize { .. }) {
        if let Some(width) = value.bit_width {
            return (width != 0).then_some(width);
        }
    }
    let width = |id: &ProcessValueId| process_ir.values.get(id.0 as usize)?.bit_width;
    let signal_width = |signals: &[SignalId]| {
        signals.iter().try_fold(0u32, |total, signal| {
            total.checked_add(design.signal_width(*signal)?)
        })
    };
    if let Some(width) = exact_literal_width(value.ty.as_ref(), &value.kind, &process_ir.values) {
        return Some(width);
    }
    let width = match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => integer_words_width(words),
        ProcessValueKind::Number(ProcessNumber::Real(_))
        | ProcessValueKind::Given(_)
        | ProcessValueKind::ForeignCall { .. }
        | ProcessValueKind::HostCall { .. }
        | ProcessValueKind::Format { .. } => Some(64),
        ProcessValueKind::BitString { width, .. } => Some(*width),
        ProcessValueKind::Parameter { .. }
        | ProcessValueKind::BodyCall { .. }
        | ProcessValueKind::SharedCall { .. } => value.bit_width,
        ProcessValueKind::Char(_) => Some(1),
        ProcessValueKind::Signal {
            state: ProcessSignalState::Event,
            ..
        }
        | ProcessValueKind::StorageState {
            state: ProcessSignalState::Event,
            ..
        } => Some(1),
        ProcessValueKind::Signal { signals, .. } => signal_width(signals),
        ProcessValueKind::BitSlice { high, low, .. } => high.checked_sub(*low)?.checked_add(1),
        ProcessValueKind::PackedSlice { left, right, .. } => left
            .abs_diff(*right)
            .checked_add(1)
            .and_then(|width| u32::try_from(width).ok()),
        ProcessValueKind::CheckedIndex { index, .. } => width(index),
        ProcessValueKind::TableLookup { table, .. } => design
            .lookup_tables
            .get(table.0)
            .map(|table| table.element_width),
        ProcessValueKind::Unary { operation, operand } => match operation {
            ProcessUnaryOp::RealToInteger
            | ProcessUnaryOp::IntegerToReal
            | ProcessUnaryOp::IntegerToNatural
            | ProcessUnaryOp::NaturalToInteger
            | ProcessUnaryOp::RealToNatural
            | ProcessUnaryOp::NaturalToReal
            | ProcessUnaryOp::Fits { .. }
            | ProcessUnaryOp::WordToNumber { .. }
            | ProcessUnaryOp::Real(_) => Some(64),
            ProcessUnaryOp::Neg => {
                let natural = width(operand)?;
                let literal_sign_headroom = matches!(
                    process_ir
                        .values
                        .get(operand.0 as usize)
                        .map(|value| &value.kind),
                    Some(ProcessValueKind::Number(ProcessNumber::Integer(_)))
                );
                Some(if literal_sign_headroom {
                    natural.saturating_add(1).min(64.max(natural))
                } else {
                    natural
                })
            }
            ProcessUnaryOp::Not => width(operand),
        },
        ProcessValueKind::RawResize { operand } | ProcessValueKind::InlineCall { operand, .. } => {
            width(operand)
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match operation {
            ProcessBinaryOp::Eq
            | ProcessBinaryOp::Ne
            | ProcessBinaryOp::Lt
            | ProcessBinaryOp::Le
            | ProcessBinaryOp::Gt
            | ProcessBinaryOp::Ge
            | ProcessBinaryOp::SignedLt
            | ProcessBinaryOp::SignedLe
            | ProcessBinaryOp::SignedGt
            | ProcessBinaryOp::SignedGe
            | ProcessBinaryOp::FloatEq
            | ProcessBinaryOp::FloatNe
            | ProcessBinaryOp::FloatLt
            | ProcessBinaryOp::FloatLe
            | ProcessBinaryOp::FloatGt
            | ProcessBinaryOp::FloatGe => Some(1),
            ProcessBinaryOp::FloatAdd
            | ProcessBinaryOp::FloatSub
            | ProcessBinaryOp::FloatMul
            | ProcessBinaryOp::FloatDiv
            | ProcessBinaryOp::FloatRem
            | ProcessBinaryOp::FloatCall(_) => Some(64),
            // Raw kernel multiplication is evaluated before a consuming
            // slice, shift, or assignment selects the result's bits. Keeping
            // only max(lhs, rhs) here would drop fixed-point fraction bits
            // before the source-defined operator shifts them into place.
            ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul => {
                width(left)?.checked_add(width(right)?)
            }
            ProcessBinaryOp::Shl => shifted_arena_width(width(left)?, *right, &process_ir.values),
            // A constant's natural width has no sign bit: as a one-bit signed
            // value `1` is -1, so the index `v[0 + 1]` sign-extended to 3.
            ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem => {
                let signed = |id: &ProcessValueId| {
                    let natural = width(id)?;
                    Some(
                        match process_ir
                            .values
                            .get(id.0 as usize)
                            .map(|value| &value.kind)
                        {
                            Some(ProcessValueKind::Number(ProcessNumber::Integer(_))) => {
                                natural.saturating_add(1).min(64.max(natural))
                            }
                            _ => natural,
                        },
                    )
                };
                Some(signed(left)?.max(signed(right)?))
            }
            _ => Some(width(left)?.max(width(right)?)),
        },
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => Some(width(then_value)?.max(width(else_value)?)),
        ProcessValueKind::MetaCompare { .. } => Some(1),
        ProcessValueKind::Concat(values) => values
            .iter()
            .try_fold(0u32, |total, value| total.checked_add(width(value)?)),
        ProcessValueKind::Suffixed { .. }
        | ProcessValueKind::String(_)
        | ProcessValueKind::Local { .. }
        | ProcessValueKind::Storage(_)
        | ProcessValueKind::StorageState { .. }
        | ProcessValueKind::Definition(_)
        | ProcessValueKind::Intrinsic(_)
        | ProcessValueKind::Associated { .. }
        | ProcessValueKind::Default
        | ProcessValueKind::Field { .. }
        | ProcessValueKind::Attribute { .. }
        | ProcessValueKind::Index { .. }
        | ProcessValueKind::Range { .. }
        | ProcessValueKind::Match { .. }
        | ProcessValueKind::Call { .. }
        | ProcessValueKind::Construct { .. }
        | ProcessValueKind::Array(_)
        | ProcessValueKind::Invalid => None,
    };
    let width = match (&value.ty, width) {
        (Some(crate::types::Ty::Integer | crate::types::Ty::Real), Some(width)) => {
            Some(width.max(64))
        }
        (_, width) => width,
    };
    width.filter(|width| *width != 0)
}

/// Arithmetic on integer literals is exact once a literal is past the 64-bit
/// kernel word: such a literal is the non-negative number it spells, and
/// `+ - *` keep every carry. The signed width that holds `kind` exactly when
/// it is `+ - *` over literal trees with a wide literal; `None` otherwise, so
/// kernel words (`0xFFFF_FFFF_FFFF_FFFF` is -1) and typed arithmetic keep
/// their widths (a result typed by its context already has its type's
/// width). `0x7FFF..F + 1` (127 bits) took its operand's width and lost the
/// carry. A testbench value is typed by its context instead.
fn exact_literal_width(
    ty: Option<&crate::types::Ty>,
    kind: &ProcessValueKind,
    values: &[ProcessValue],
) -> Option<u32> {
    /// A literal tree's signed width, and whether it holds a wide literal.
    fn literal(id: ProcessValueId, values: &[ProcessValue]) -> Option<(u32, bool)> {
        let value = values.get(id.0 as usize)?;
        match &value.kind {
            // A typed constant's word wraps at its type; only an untyped
            // literal (or the kernel `integer` it defaults to) is a number.
            ProcessValueKind::Number(ProcessNumber::Integer(words))
                if matches!(value.ty, None | Some(crate::types::Ty::Integer)) =>
            {
                let natural = integer_words_width(words)?;
                Some(if natural > 64 {
                    (natural.checked_add(1)?, true)
                } else {
                    ((natural + 1).min(64), false)
                })
            }
            kind => tree(kind, values),
        }
    }
    fn tree(kind: &ProcessValueKind, values: &[ProcessValue]) -> Option<(u32, bool)> {
        let ProcessValueKind::Binary {
            operation,
            left,
            right,
        } = kind
        else {
            return None;
        };
        let (left, right) = (literal(*left, values)?, literal(*right, values)?);
        let width = match operation {
            ProcessBinaryOp::Add
            | ProcessBinaryOp::Sub
            | ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub => left.0.max(right.0).checked_add(1)?,
            ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul => left.0.checked_add(right.0)?,
            _ => return None,
        };
        Some((width, left.1 || right.1))
    }
    if !matches!(ty, None | Some(crate::types::Ty::Integer)) {
        return None;
    }
    tree(kind, values).and_then(|(width, wide)| wide.then_some(width))
}

#[cfg(test)]
mod tests {
    use super::super::source_values::SourceValues;
    use super::*;
    use crate::diag::FileId;

    fn normalized_test_value(
        expression: &Expr,
        span: crate::diag::Span,
    ) -> (ProcessIr, ProcessValueId) {
        let mut values = SourceValues::default();
        let value = values.import_test_fragment(expression, span, None);
        let mut ir = values.ir;
        for index in 0..ir.values.len() {
            ir.values[index].bit_width =
                normalized_value_width(&ir, ProcessValueId(index as u32), &Design::default());
        }
        (ir, value)
    }

    #[test]
    fn event_process_values_are_one_bit() {
        let span = crate::diag::Span::new(FileId(0), 0..0);
        let process_ir = ProcessIr {
            values: vec![ProcessValue {
                span,
                ty: None,
                bit_width: None,
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(0)],
                    state: ProcessSignalState::Event,
                },
            }],
            ..ProcessIr::default()
        };
        assert_eq!(
            normalized_value_width(&process_ir, ProcessValueId(0), &Design::default()),
            Some(1)
        );
    }

    #[test]
    fn normalized_shift_width_folds_integer_expression() {
        let span = crate::diag::Span::new(FileId(0), 0..0);
        let expression = Expr::Binary {
            op: BinOp::Shl,
            lhs: Box::new(Expr::Const(1)),
            rhs: Box::new(Expr::Binary {
                op: BinOp::Sub,
                lhs: Box::new(Expr::Const(8)),
                rhs: Box::new(Expr::Const(1)),
            }),
        };

        let (process_ir, shifted) = normalized_test_value(&expression, span);

        assert_eq!(process_ir.values[shifted.0 as usize].bit_width, Some(8));
    }

    #[test]
    fn a_fraction_shift_keeps_the_full_raw_product() {
        let span = crate::diag::Span::new(FileId(0), 0..1);
        let expression = Expr::Binary {
            op: BinOp::Shr,
            lhs: Box::new(Expr::Binary {
                op: BinOp::Mul,
                lhs: Box::new(Expr::Const(40)),
                rhs: Box::new(Expr::Const(24)),
            }),
            rhs: Box::new(Expr::Const(4)),
        };
        let (process_ir, shifted) = normalized_test_value(&expression, span);
        // 40 needs six bits, 24 five. Their full product must survive until
        // the consumer shifts it: (40 * 24) >> 4 == 60, not 12 or 4.
        assert_eq!(process_ir.values[shifted.0 as usize].bit_width, Some(11));
    }
}
