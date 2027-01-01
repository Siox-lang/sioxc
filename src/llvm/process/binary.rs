//! Binary operators and dynamic indexing.

use super::*;

/// Companion-plane reductions can contain one node per packed element. Walk
/// equal-width bitwise nodes explicitly rather than consuming a Rust frame
/// per element; leaves still use the shared checked/contextual value emitter.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_bitwise_chain<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    root: ProcessValueId,
    width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let sparse = sparse_chain(
        context,
        module,
        builder,
        design,
        root,
        width,
        active,
        index_sites,
        cache,
    );
    if let Some(Some(value)) = sparse {
        return Some(value);
    }
    let mut pending = vec![(root, 0, active)];
    let mut operands = Vec::new();
    while let Some((id, phase, active)) = pending.pop() {
        let node = design.process_ir.values.get(id.0 as usize)?;
        let key = cache.key(id, active, None);
        if phase == 0 {
            if let Some(value) = debug::argument_value(
                module,
                builder,
                design,
                cache,
                (id, width, false, None),
                active,
            ) {
                debug::capture_value(builder, design, cache, id, value);
                operands.push(value);
                continue;
            }
            if let Some(value) = cache.emitted_value(key) {
                debug::capture_value(builder, design, cache, id, value);
                operands.push(fit(builder, value, width)?);
                continue;
            }
            if let ProcessValueKind::Binary {
                operation: ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor,
                left,
                ..
            } = &node.kind
            {
                if node.bit_width == Some(width) {
                    pending.extend([(id, 1, active), (*left, 0, active)]);
                    continue;
                }
            }
            operands.push(process_value_at(
                context,
                module,
                builder,
                design,
                id,
                width,
                false,
                active,
                index_sites,
                cache,
            )?);
            continue;
        }
        if phase == 1 {
            let ProcessValueKind::Binary {
                operation,
                left,
                right,
            } = &node.kind
            else {
                unreachable!()
            };
            let right_active = binary_right_activity(
                builder,
                operation,
                *operands.last()?,
                (
                    design.process_ir.values[left.0 as usize].bit_width?,
                    design.process_ir.values[right.0 as usize].bit_width?,
                ),
                *right,
                active,
                cache,
            )?;
            pending.extend([(id, 2, active), (*right, 0, right_active)]);
            continue;
        }
        let _location = debug::ValueLocationGuard::new(builder, cache, node.span);
        let right = operands.pop()?;
        let left = operands.pop()?;
        let value = match &node.kind {
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::And,
                ..
            } => builder.build_and(left, right, "pv.and").ok()?,
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Or,
                ..
            } => builder.build_or(left, right, "pv.or").ok()?,
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Xor,
                ..
            } => builder.build_xor(left, right, "pv.xor").ok()?,
            _ => unreachable!("only equal-width bitwise nodes are scheduled"),
        };
        cache.insert_emitted(key, value);
        debug::capture_value(builder, design, cache, id, value);
        operands.push(value);
    }
    (operands.len() == 1).then(|| operands[0])
}

fn binary_right_activity<'ctx>(
    builder: &Builder<'ctx>,
    operation: &ProcessBinaryOp,
    left: IntValue<'ctx>,
    widths: (u32, u32),
    right: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    cache: &ProcessValueCache<'ctx, '_>,
) -> Option<Option<IntValue<'ctx>>> {
    if widths != (1, 1)
        || !cache.requires_activity(right)
        || !matches!(operation, ProcessBinaryOp::And | ProcessBinaryOp::Or)
    {
        return Some(active);
    }
    let left = as_condition(builder, left)?;
    let required = if matches!(operation, ProcessBinaryOp::And) {
        left
    } else {
        builder.build_not(left, "pv.or.right.active").ok()?
    };
    Some(Some(cache.narrow(
        builder,
        active,
        required,
        "pv.logical.right.active",
    )?))
}

/// Emit a normalized scalar binary operation with the same defined corner
/// cases as the established hardware LLVM path.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
pub(super) fn process_binary<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    operation: &ProcessBinaryOp,
    left: ProcessValueId,
    right: ProcessValueId,
    result_width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let left_width = design.process_ir.values.get(left.0 as usize)?.bit_width?;
    let right_width = design.process_ir.values.get(right.0 as usize)?.bit_width?;
    let span = design.process_ir.values.get(id.0 as usize)?.span;
    let (left_id, right_id) = (left, right);

    // Places of one shape in different frames compare element by element.
    if let (ProcessBinaryOp::Eq | ProcessBinaryOp::Ne, Some(layout)) =
        (operation, common_frame(design, left, right))
    {
        let mut operand = |id| {
            process_value_in_layout(
                context,
                module,
                builder,
                design,
                id,
                layout,
                active,
                index_sites,
                cache,
            )
        };
        // An aggregate's own width may be more than the frame's: an array
        // literal of 64-bit integers compared in a storage's 2-bit frame.
        let width = layout_width(layout)?;
        let (left, right) = (
            fit(builder, operand(left)?, width)?,
            fit(builder, operand(right)?, width)?,
        );
        let predicate = match operation {
            ProcessBinaryOp::Eq => IntPredicate::EQ,
            _ => IntPredicate::NE,
        };
        let result = builder
            .build_int_compare(predicate, left, right, "pv.frames.eq")
            .ok()?;
        return fit(builder, result, result_width);
    }

    if matches!(
        operation,
        ProcessBinaryOp::FloatAdd
            | ProcessBinaryOp::FloatSub
            | ProcessBinaryOp::FloatMul
            | ProcessBinaryOp::FloatDiv
            | ProcessBinaryOp::FloatRem
            | ProcessBinaryOp::FloatCall(_)
    ) {
        let float = context.f64_type();
        let left = process_value_at(
            context,
            module,
            builder,
            design,
            left,
            64,
            false,
            active,
            index_sites,
            cache,
        )?;
        let right = process_value_at(
            context,
            module,
            builder,
            design,
            right,
            64,
            false,
            active,
            index_sites,
            cache,
        )?;
        let left = builder
            .build_bit_cast(left, float, "pv.fa")
            .ok()?
            .into_float_value();
        let right = builder
            .build_bit_cast(right, float, "pv.fb")
            .ok()?
            .into_float_value();
        let result = match operation {
            ProcessBinaryOp::FloatAdd => builder.build_float_add(left, right, "pv.fadd").ok()?,
            ProcessBinaryOp::FloatSub => builder.build_float_sub(left, right, "pv.fsub").ok()?,
            ProcessBinaryOp::FloatMul => builder.build_float_mul(left, right, "pv.fmul").ok()?,
            ProcessBinaryOp::FloatDiv => builder.build_float_div(left, right, "pv.fdiv").ok()?,
            ProcessBinaryOp::FloatRem => builder.build_float_rem(left, right, "pv.frem").ok()?,
            ProcessBinaryOp::FloatCall(function) => real_intrinsic(
                context,
                module,
                builder,
                function.llvm_name(),
                &[left, right],
            )?,
            _ => return None,
        };
        let bits = builder
            .build_bit_cast(result, context.i64_type(), "pv.fbits")
            .ok()?
            .into_int_value();
        return fit(builder, bits, result_width);
    }

    if matches!(
        operation,
        ProcessBinaryOp::FloatEq
            | ProcessBinaryOp::FloatNe
            | ProcessBinaryOp::FloatLt
            | ProcessBinaryOp::FloatLe
            | ProcessBinaryOp::FloatGt
            | ProcessBinaryOp::FloatGe
    ) {
        let float = context.f64_type();
        let left = process_value_at(
            context,
            module,
            builder,
            design,
            left,
            64,
            false,
            active,
            index_sites,
            cache,
        )?;
        let right = process_value_at(
            context,
            module,
            builder,
            design,
            right,
            64,
            false,
            active,
            index_sites,
            cache,
        )?;
        let left = builder
            .build_bit_cast(left, float, "pv.fa")
            .ok()?
            .into_float_value();
        let right = builder
            .build_bit_cast(right, float, "pv.fb")
            .ok()?
            .into_float_value();
        let predicate = match operation {
            ProcessBinaryOp::FloatEq => inkwell::FloatPredicate::OEQ,
            ProcessBinaryOp::FloatNe => inkwell::FloatPredicate::UNE,
            ProcessBinaryOp::FloatLt => inkwell::FloatPredicate::OLT,
            ProcessBinaryOp::FloatLe => inkwell::FloatPredicate::OLE,
            ProcessBinaryOp::FloatGt => inkwell::FloatPredicate::OGT,
            ProcessBinaryOp::FloatGe => inkwell::FloatPredicate::OGE,
            _ => return None,
        };
        let result = builder
            .build_float_compare(predicate, left, right, "pv.fcmp")
            .ok()?;
        return fit(builder, result, result_width);
    }

    let comparison = matches!(
        operation,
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
    );
    let signed = matches!(
        operation,
        ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedMul
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem
            | ProcessBinaryOp::SignedLt
            | ProcessBinaryOp::SignedLe
            | ProcessBinaryOp::SignedGt
            | ProcessBinaryOp::SignedGe
            | ProcessBinaryOp::ArithmeticShr
    );
    let packed_comparison_width = comparison.then(|| {
        [left, right]
            .into_iter()
            .find_map(|operand| process_value_packed_width(design, operand))
    });
    let operand_width = packed_comparison_width.flatten().unwrap_or_else(|| {
        if comparison {
            left_width.max(right_width)
        } else {
            result_width
        }
    });
    // Equality has no signed LLVM predicate, but scalar mathematical values
    // still need signed widening before their bit patterns can be compared.
    // A constrained `integer<-16..15>` held in five bits must compare equal
    // to the i64 spelling `-2`, rather than being zero-extended to +30.
    // Packed families deliberately retain their selected-width bit-pattern
    // comparison (`signed<16>(...) == 0xFFF0`), so they do not take this path.
    let signed_equality = matches!(operation, ProcessBinaryOp::Eq | ProcessBinaryOp::Ne)
        && packed_comparison_width.flatten().is_none()
        && (process_value_is_signed(design, left) || process_value_is_signed(design, right));
    let signed_operands = signed || signed_equality;
    // A wrapping `+ - *` keeps only its low `result_width` bits, which no
    // higher operand bit reaches: the sign bit only matters to comparisons,
    // division and right shifts. Asking for it here made every link of a
    // chain one bit wider than the next, and each new width built the whole
    // chain again.
    let wraps = matches!(
        operation,
        ProcessBinaryOp::SignedAdd | ProcessBinaryOp::SignedSub | ProcessBinaryOp::SignedMul
    );
    let operand_width = if signed_operands && !wraps {
        operand_width.checked_add(1)?
    } else {
        operand_width
    };
    // A right shift brings the left operand's upper bits down, so it is as
    // wide as that however narrow its result: `(300 + 100) >> 2` stored in 8
    // bits is 100.
    let operand_width = match operation {
        ProcessBinaryOp::Shr => operand_width.max(left_width),
        ProcessBinaryOp::ArithmeticShr => operand_width.max(left_width.checked_add(1)?),
        // So does a division of both: an `unsigned<8>` of 200 divided by 300
        // is 0, as numeric_std's, not 200 / 44.
        ProcessBinaryOp::Div | ProcessBinaryOp::Rem => {
            operand_width.max(left_width).max(right_width)
        }
        _ => operand_width,
    };
    if operand_width > super::super::emit::LLVM_MAX_INT_BITS {
        return None;
    }

    if matches!(
        operation,
        ProcessBinaryOp::Shl | ProcessBinaryOp::Shr | ProcessBinaryOp::ArithmeticShr
    ) {
        // An amount that cannot reach the width, as the position an index
        // gives, shifts at the width with no range check: checked at the
        // amount's 64 bits, a run-time element write took six instructions
        // a shift.
        let reach =
            largest(design, right_id).is_some_and(|amount| amount < u64::from(operand_width));
        let shift_width = if reach {
            operand_width
        } else {
            operand_width.max(right_width)
        };
        let left = process_value_at(
            context,
            module,
            builder,
            design,
            left,
            shift_width,
            matches!(operation, ProcessBinaryOp::ArithmeticShr),
            active,
            index_sites,
            cache,
        )?;
        let right = process_value_at(
            context,
            module,
            builder,
            design,
            right,
            shift_width,
            false,
            active,
            index_sites,
            cache,
        )?;
        let ty = left.get_type();
        if reach {
            let shifted = if matches!(operation, ProcessBinaryOp::Shl) {
                builder.build_left_shift(left, right, "pv.shl").ok()?
            } else {
                builder
                    .build_right_shift(
                        left,
                        right,
                        matches!(operation, ProcessBinaryOp::ArithmeticShr),
                        "pv.shr",
                    )
                    .ok()?
            };
            return fit(builder, shifted, result_width);
        }
        // A constant amount inside the width needs no range check: the
        // checked form cost five instructions more per shift, 1,700 of them
        // in one unrolled square root.
        if let Some(amount) = siox::ir::arena_constant_integer(right_id, &design.process_ir.values)
            .and_then(|amount| u64::try_from(amount).ok())
            .filter(|amount| *amount < u64::from(operand_width))
        {
            let amount = ty.const_int(amount, false);
            let shifted = if matches!(operation, ProcessBinaryOp::Shl) {
                builder.build_left_shift(left, amount, "pv.shl").ok()?
            } else {
                builder
                    .build_right_shift(
                        left,
                        amount,
                        matches!(operation, ProcessBinaryOp::ArithmeticShr),
                        "pv.shr",
                    )
                    .ok()?
            };
            return fit(builder, shifted, result_width);
        }
        let limit = ty.const_int(u64::from(operand_width), false);
        let out_of_range = builder
            .build_int_compare(IntPredicate::UGE, right, limit, "pv.shift.oob")
            .ok()?;
        let zero = ty.const_zero();
        let safe = builder
            .build_select(out_of_range, zero, right, "pv.shift.amount")
            .ok()?
            .into_int_value();
        let shifted = if matches!(operation, ProcessBinaryOp::Shl) {
            builder.build_left_shift(left, safe, "pv.shl").ok()?
        } else {
            builder
                .build_right_shift(
                    left,
                    safe,
                    matches!(operation, ProcessBinaryOp::ArithmeticShr),
                    "pv.shr",
                )
                .ok()?
        };
        let out_of_range_value = if matches!(operation, ProcessBinaryOp::ArithmeticShr) {
            let negative = builder
                .build_int_compare(IntPredicate::SLT, left, zero, "pv.shift.negative")
                .ok()?;
            builder
                .build_select(negative, ty.const_all_ones(), zero, "pv.shift.fill")
                .ok()?
                .into_int_value()
        } else {
            zero
        };
        let result = builder
            .build_select(out_of_range, out_of_range_value, shifted, "pv.shift.result")
            .ok()?
            .into_int_value();
        return fit(builder, result, result_width);
    }

    let packed_signed = packed_comparison_width.flatten().is_some_and(|_| {
        [left, right].into_iter().any(|operand| {
            process_value_packed_width(design, operand).is_some()
                && process_value_is_signed(design, operand)
        })
    });
    // A number beside a vector wraps into it, by its sign: -5 beside an
    // `unsigned<65>` was 2^64 - 5.
    let number = |operand: ProcessValueId, other: ProcessValueId| {
        process_value_packed_width(design, operand).is_none()
            && process_value_packed_width(design, other).is_some()
            && process_value_is_signed(design, operand)
    };
    let left_signed = signed_operands
        || number(left, right)
        || (matches!(operation, ProcessBinaryOp::Eq | ProcessBinaryOp::Ne)
            && packed_signed
            && process_value_packed_width(design, left).is_none()
            && process_value_is_signed(design, left));
    let right_signed = signed_operands
        || number(right, left)
        || (matches!(operation, ProcessBinaryOp::Eq | ProcessBinaryOp::Ne)
            && packed_signed
            && process_value_packed_width(design, right).is_none()
            && process_value_is_signed(design, right));
    let left = process_value_at(
        context,
        module,
        builder,
        design,
        left,
        operand_width,
        left_signed,
        active,
        index_sites,
        cache,
    )?;
    let right_active = binary_right_activity(
        builder,
        operation,
        left,
        (left_width, right_width),
        right,
        active,
        cache,
    )?;
    let right = process_value_at(
        context,
        module,
        builder,
        design,
        right,
        operand_width,
        right_signed,
        right_active,
        index_sites,
        cache,
    )?;
    let compare = |predicate, name| {
        let value = builder
            .build_int_compare(predicate, left, right, name)
            .ok()?;
        fit(builder, value, result_width)
    };
    // An `integer` division by zero has no value: a run-time error. A
    // logic vector (`signed`) keeps its total division.
    // Hardware values carry no checked type, so a vector is told apart by
    // its own or an operand's type or packed layout.
    let vector = |id: ProcessValueId| {
        design
            .process_ir
            .values
            .get(id.0 as usize)
            .is_some_and(|value| matches!(value.ty, Some(crate::types::Ty::Array { .. })))
            || matches!(
                process_value_layout(design, id).map(|layout| &layout.kind),
                Some(LayoutKind::Packed { .. })
            )
    };
    let integer = !(vector(id) || vector(left_id) || vector(right_id));
    // A `natural` (typed, or laid out as one in hardware) is mathematical
    // too: its `+ - *` must stay in 0..2^64 and its divisor must not be 0.
    let natural_value = |id: ProcessValueId| {
        design
            .process_ir
            .values
            .get(id.0 as usize)
            .is_some_and(|value| matches!(value.ty, Some(crate::types::Ty::Natural)))
            || matches!(
                process_value_layout(design, id).map(|layout| &layout.kind),
                Some(LayoutKind::Scalar {
                    domain: siox::ir::ScalarDomain::Natural,
                    ..
                })
            )
    };
    let natural = natural_value(id) || natural_value(left_id) || natural_value(right_id);
    // An `integer` is one too: `+ - *` must stay in 64 bits, signed.
    let mathematical = integer
        && !natural
        && (design.process_ir.values.get(id.0 as usize)).is_some_and(|value| {
            crate::ir::overflow::integer_can_overflow(&design.process_ir, value)
        });
    let fail = |failed: IntValue<'ctx>, kind: ArithmeticFailure| {
        cache.check(
            context,
            module,
            builder,
            design,
            id,
            Check::Arithmetic { failed, kind, span },
            active,
        )
    };
    // `natural` and `integer` `+ - *`: LLVM's overflow intrinsics at 64 bits; a
    // wider operation is exact, and its result must be a number of 64 bits.
    let checked = |name: &str| -> Option<IntValue<'ctx>> {
        let kind = match natural {
            true => ArithmeticFailure::NaturalRange,
            false => ArithmeticFailure::Overflow,
        };
        let asked = left.get_type();
        if asked.get_bit_width() > 64 {
            let extended = |value: IntValue<'ctx>, ty| match natural {
                true => builder.build_int_z_extend(value, ty, "pv.whole").ok(),
                false => builder.build_int_s_extend(value, ty, "pv.whole").ok(),
            };
            // A product is exact in twice the bits: 2^40 * 2^40 was 0 in 65.
            let (ty, left, right) = match name {
                "add" | "sub" => (asked, left, right),
                _ => {
                    let bits = std::num::NonZeroU32::new(asked.get_bit_width() * 2)?;
                    let ty = context.custom_width_int_type(bits).ok()?;
                    (ty, extended(left, ty)?, extended(right, ty)?)
                }
            };
            let result = match name {
                "add" => builder.build_int_add(left, right, "pv.add"),
                "sub" => builder.build_int_sub(left, right, "pv.sub"),
                _ => builder.build_int_mul(left, right, "pv.mul"),
            }
            .ok()?;
            let word = builder
                .build_int_truncate(result, context.i64_type(), "pv.word")
                .ok()?;
            let failed = builder
                .build_int_compare(IntPredicate::NE, extended(word, ty)?, result, "pv.outside")
                .ok()?;
            fail(failed, kind)?;
            return fit(builder, result, asked.get_bit_width());
        }
        let ty = asked;
        // Of two numbers, the result is one: LLVM's builder folds an `add` of
        // them, but not the intrinsic.
        let number = |value: IntValue<'ctx>| match natural {
            true => value.get_zero_extended_constant().map(i128::from),
            false => value.get_sign_extended_constant().map(i128::from),
        };
        let known = match (number(left), number(right), name) {
            (_, Some(0), "add" | "sub") => return Some(left),
            (Some(0), _, "add") => return Some(right),
            (Some(a), Some(b), "add") => Some(a + b),
            (Some(a), Some(b), "sub") => Some(a - b),
            (Some(a), Some(b), _) => a.checked_mul(b),
            _ => None,
        };
        let fits = |number: &i128| match natural {
            true => u64::try_from(*number).is_ok(),
            false => i64::try_from(*number).is_ok(),
        };
        if let Some(number) = known.filter(fits) {
            return Some(ty.const_int(number as u64, true));
        }
        let sign = if natural { 'u' } else { 's' };
        let intrinsic =
            inkwell::intrinsics::Intrinsic::find(&format!("llvm.{sign}{name}.with.overflow"))?;
        let function = intrinsic.get_declaration(module, &[ty.into()])?;
        let inkwell::values::ValueKind::Basic(pair) = builder
            .build_call(function, &[left.into(), right.into()], "pv.checked")
            .ok()?
            .try_as_basic_value()
        else {
            return None;
        };
        let pair = pair.into_struct_value();
        let result = builder
            .build_extract_value(pair, 0, "pv.result")
            .ok()?
            .into_int_value();
        let failed = builder
            .build_extract_value(pair, 1, "pv.overflow")
            .ok()?
            .into_int_value();
        fail(failed, kind)?;
        Some(result)
    };
    let result = match operation {
        ProcessBinaryOp::Add | ProcessBinaryOp::SignedAdd if natural || mathematical => {
            checked("add")?
        }
        ProcessBinaryOp::Sub | ProcessBinaryOp::SignedSub if natural || mathematical => {
            checked("sub")?
        }
        ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul if natural || mathematical => {
            checked("mul")?
        }
        ProcessBinaryOp::Add | ProcessBinaryOp::SignedAdd => {
            builder.build_int_add(left, right, "pv.add").ok()?
        }
        ProcessBinaryOp::Sub | ProcessBinaryOp::SignedSub => {
            builder.build_int_sub(left, right, "pv.sub").ok()?
        }
        ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul => {
            builder.build_int_mul(left, right, "pv.mul").ok()?
        }
        ProcessBinaryOp::Div => {
            let zero = left.get_type().const_zero();
            let one = left.get_type().const_int(1, false);
            let is_zero = builder
                .build_int_compare(IntPredicate::EQ, right, zero, "pv.div.zero")
                .ok()?;
            if natural {
                fail(is_zero, ArithmeticFailure::DivisionByZero)?;
            }
            let safe = builder
                .build_select(is_zero, one, right, "pv.div.denominator")
                .ok()?
                .into_int_value();
            let quotient = builder.build_int_unsigned_div(left, safe, "pv.div").ok()?;
            builder
                .build_select(is_zero, zero, quotient, "pv.div.result")
                .ok()?
                .into_int_value()
        }
        // Remainder is total like `/`: a zero divisor yields 0, and so does
        // `MIN % -1`, where LLVM's `srem` would be poison.
        ProcessBinaryOp::Rem => {
            let zero = left.get_type().const_zero();
            let one = left.get_type().const_int(1, false);
            let is_zero = builder
                .build_int_compare(IntPredicate::EQ, right, zero, "pv.rem.zero")
                .ok()?;
            if natural {
                fail(is_zero, ArithmeticFailure::DivisionByZero)?;
            }
            let safe = builder
                .build_select(is_zero, one, right, "pv.rem.denominator")
                .ok()?
                .into_int_value();
            let remainder = builder.build_int_unsigned_rem(left, safe, "pv.rem").ok()?;
            builder
                .build_select(is_zero, zero, remainder, "pv.rem.result")
                .ok()?
                .into_int_value()
        }
        ProcessBinaryOp::SignedRem => {
            let ty = left.get_type();
            let zero = ty.const_zero();
            let one = ty.const_int(1, false);
            let negative_one = ty.const_all_ones();
            let is_zero = builder
                .build_int_compare(IntPredicate::EQ, right, zero, "pv.srem.zero")
                .ok()?;
            let is_negative_one = builder
                .build_int_compare(
                    IntPredicate::EQ,
                    right,
                    negative_one,
                    "pv.srem.negative_one",
                )
                .ok()?;
            // `x % 1` and `x % -1` are both 0, so a divisor of 1 stands in
            // for -1 (dodging `MIN % -1`) and for zero.
            if integer {
                cache.check(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    Check::Arithmetic {
                        failed: is_zero,
                        kind: ArithmeticFailure::DivisionByZero,
                        span,
                    },
                    active,
                )?;
            }
            let unsafe_divisor = builder
                .build_or(is_zero, is_negative_one, "pv.srem.unsafe")
                .ok()?;
            let safe = builder
                .build_select(unsafe_divisor, one, right, "pv.srem.denominator")
                .ok()?
                .into_int_value();
            builder.build_int_signed_rem(left, safe, "pv.srem").ok()?
        }
        ProcessBinaryOp::SignedDiv => {
            let ty = left.get_type();
            let zero = ty.const_zero();
            let one = ty.const_int(1, false);
            let negative_one = ty.const_all_ones();
            let minimum = builder
                .build_left_shift(
                    one,
                    ty.const_int(u64::from(operand_width - 1), false),
                    "pv.sdiv.minimum",
                )
                .ok()?;
            let is_zero = builder
                .build_int_compare(IntPredicate::EQ, right, zero, "pv.sdiv.zero")
                .ok()?;
            let is_minimum = builder
                .build_int_compare(IntPredicate::EQ, left, minimum, "pv.sdiv.is_minimum")
                .ok()?;
            let is_negative_one = builder
                .build_int_compare(
                    IntPredicate::EQ,
                    right,
                    negative_one,
                    "pv.sdiv.is_negative_one",
                )
                .ok()?;
            let overflow = builder
                .build_and(is_minimum, is_negative_one, "pv.sdiv.overflow")
                .ok()?;
            if integer {
                cache.check(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    Check::Arithmetic {
                        failed: is_zero,
                        kind: ArithmeticFailure::DivisionByZero,
                        span,
                    },
                    active,
                )?;
                // The least `integer` by -1 is one past the greatest. The
                // operands may be computed in more than 64 bits.
                if operand_width >= 64
                    && (design.process_ir.values.get(id.0 as usize)).is_some_and(|value| {
                        crate::ir::overflow::quotient_can_overflow(&design.process_ir, value)
                    })
                {
                    let least = ty.const_int(i64::MIN as u64, true);
                    let is_least = builder
                        .build_int_compare(IntPredicate::EQ, left, least, "pv.sdiv.is_least")
                        .ok()?;
                    let outside = builder
                        .build_and(is_least, is_negative_one, "pv.sdiv.outside")
                        .ok()?;
                    fail(outside, ArithmeticFailure::Overflow)?;
                }
            }
            let unsafe_divisor = builder.build_or(is_zero, overflow, "pv.sdiv.unsafe").ok()?;
            let safe = builder
                .build_select(unsafe_divisor, one, right, "pv.sdiv.denominator")
                .ok()?
                .into_int_value();
            let quotient = builder.build_int_signed_div(left, safe, "pv.sdiv").ok()?;
            let quotient = builder
                .build_select(overflow, minimum, quotient, "pv.sdiv.overflow.result")
                .ok()?
                .into_int_value();
            builder
                .build_select(is_zero, zero, quotient, "pv.sdiv.result")
                .ok()?
                .into_int_value()
        }
        ProcessBinaryOp::And => builder.build_and(left, right, "pv.and").ok()?,
        ProcessBinaryOp::Or => builder.build_or(left, right, "pv.or").ok()?,
        ProcessBinaryOp::Xor => builder.build_xor(left, right, "pv.xor").ok()?,
        ProcessBinaryOp::Eq => return compare(IntPredicate::EQ, "pv.eq"),
        ProcessBinaryOp::Ne => return compare(IntPredicate::NE, "pv.ne"),
        ProcessBinaryOp::Lt => return compare(IntPredicate::ULT, "pv.lt"),
        ProcessBinaryOp::Le => return compare(IntPredicate::ULE, "pv.le"),
        ProcessBinaryOp::Gt => return compare(IntPredicate::UGT, "pv.gt"),
        ProcessBinaryOp::Ge => return compare(IntPredicate::UGE, "pv.ge"),
        ProcessBinaryOp::SignedLt => return compare(IntPredicate::SLT, "pv.slt"),
        ProcessBinaryOp::SignedLe => return compare(IntPredicate::SLE, "pv.sle"),
        ProcessBinaryOp::SignedGt => return compare(IntPredicate::SGT, "pv.sgt"),
        ProcessBinaryOp::SignedGe => return compare(IntPredicate::SGE, "pv.sge"),
        ProcessBinaryOp::Shl
        | ProcessBinaryOp::Shr
        | ProcessBinaryOp::ArithmeticShr
        | ProcessBinaryOp::FloatAdd
        | ProcessBinaryOp::FloatSub
        | ProcessBinaryOp::FloatMul
        | ProcessBinaryOp::FloatDiv
        | ProcessBinaryOp::FloatRem
        | ProcessBinaryOp::FloatCall(_)
        | ProcessBinaryOp::FloatEq
        | ProcessBinaryOp::FloatNe
        | ProcessBinaryOp::FloatLt
        | ProcessBinaryOp::FloatLe
        | ProcessBinaryOp::FloatGt
        | ProcessBinaryOp::FloatGe
        | ProcessBinaryOp::Resolve
        | ProcessBinaryOp::Custom(_) => return None,
    };
    fit(builder, result, result_width)
}

/// The largest value `id` has, read at any width, where its operations show
/// one: a constant, a value resized from a narrower one, or their product.
fn largest(design: &Design, id: ProcessValueId) -> Option<u64> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    let ones = |width: u32| u64::MAX.checked_shr(64 - width.min(64)).unwrap_or(0);
    match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => match words.as_slice() {
            [] => Some(0),
            [word, rest @ ..] => rest.iter().all(|word| *word == 0).then_some(*word),
        },
        // Resized from its operand as that is, cut or zero-extended; a
        // vector of an integer, and a number that may be negative, may be
        // sign-extended instead.
        ProcessValueKind::RawResize { operand }
            if !matches!(value.ty, Some(siox::types::Ty::Array { .. }))
                && !declared_negative_integer(design, *operand) =>
        {
            let operand_width = design
                .process_ir
                .values
                .get(operand.0 as usize)?
                .bit_width?;
            let natural = largest(design, *operand).map_or(ones(operand_width), |largest| {
                largest.min(ones(operand_width))
            });
            Some(natural.min(ones(value.bit_width?)))
        }
        ProcessValueKind::Binary {
            operation: ProcessBinaryOp::Mul,
            left,
            right,
        } => largest(design, *left)?.checked_mul(largest(design, *right)?),
        _ => None,
    }
}

/// Width of the packed-vector domain governing a comparison. Integer
/// literals are polymorphic at a vector comparison site: both
/// `signed<8>(x) == -56` and `signed<16>(x) == 0xFFF0` compare the low 8/16-bit
/// patterns. Widening both sides to the fallback kernel-integer width would
/// make one of those equivalent spellings fail.
pub(super) fn process_value_packed_width(design: &Design, id: ProcessValueId) -> Option<u32> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    if matches!(
        value.ty,
        Some(siox::types::Ty::Array {
            family: Some(_),
            ..
        })
    ) {
        return value.bit_width;
    }
    match &process_value_layout(design, id)?.kind {
        LayoutKind::Packed { width, .. } => Some(*width),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn aggregate_signal_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    layout: Option<&SourceLayout>,
    state: ProcessSignalState,
    width: u32,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    if matches!(state, ProcessSignalState::Event) {
        // An event of the tag is one of the value, so what the fields of the
        // variant that is now active do is all that is left to see. The
        // layout of an event is that of a `Bool`: the signals have their own.
        let leaves = signal_group(design, signals, signal_layout(design, signals))?;
        let mut event = context.bool_type().const_zero();
        for (signal, leaf) in signals.iter().zip(&leaves) {
            let current = ProcessSignalState::Current;
            let active = group_leaf_active(
                context, module, builder, design, signals, leaf, current, cache,
            )?;
            let leaf = cached_signal_value(
                context,
                module,
                builder,
                design,
                &[*signal],
                state,
                1,
                cache,
            )?;
            let with = builder.build_or(event, leaf, "pv.aggregate.event").ok()?;
            event = where_active(builder, active, with, event)?;
        }
        return Some(event);
    }
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let leaves = signal_group(design, signals, layout)?;
    let mut packed = ty.const_zero();
    for (signal, place) in signals.iter().zip(&leaves) {
        let leaf_width = design.signal_width(*signal)?;
        let active = group_leaf_active(
            context, module, builder, design, signals, place, state, cache,
        )?;
        let leaf = cached_signal_value(
            context,
            module,
            builder,
            design,
            &[*signal],
            state,
            leaf_width,
            cache,
        )?;
        let with = insert_region(builder, packed, leaf, place.offset, leaf_width)?;
        packed = where_active(builder, active, with, packed)?;
    }
    (signal_group_width(design, signals, layout) == Some(width)).then_some(packed)
}

/// Convert a checked logical index into a bounded zero-based storage position.
/// The modulo is semantically inert for a valid index and keeps later LLVM
/// shifts defined on an invalid path while the checked operand latches the
/// source diagnostic.
#[allow(clippy::too_many_arguments)]
pub(super) fn dynamic_index_position<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    index: ProcessValueId,
    range: LayoutRange,
    source_order: bool,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let count = u32::try_from(range.len()?).ok()?;
    if count == 0 {
        return None;
    }
    // A signed index sign-extends: `arr[i]` with `i: signed<4> = -2` on
    // `[T; -2..0]` read the element two past it (#345).
    let signed = process_value_is_signed(design, index);
    // At the index's own width, at least a word's: a valid index's position
    // is below `count` there too. It was the width of the whole array, so an
    // `i640` urem found an element of ten words.
    let of = design.process_ir.values.get(index.0 as usize)?;
    let index_width = of.bit_width?;
    let width = index_width.max(super::super::ABI_WORD_BITS);
    // One of these is an index inside the array.
    let literal = matches!(of.kind, ProcessValueKind::Given(_));
    let index = process_value_at(
        context,
        module,
        builder,
        design,
        index,
        width,
        signed,
        active,
        index_sites,
        cache,
    )?;
    let ty = index.get_type();
    // An array element counts from the left index; a packed bit from the
    // right, the LSB (#853).
    let (origin, down) = if source_order {
        (range.left, !range.ascending())
    } else {
        (range.right, range.ascending())
    };
    // The positions an unsigned index of its width can take: when all lie in
    // the range, none wraps.
    let within = (!signed && index_width < 63).then(|| {
        let most = (1i128 << index_width) - 1;
        let (origin, count) = (i128::from(origin), i128::from(count));
        let (low, high) = if down {
            (origin - most, origin)
        } else {
            (-origin, most - origin)
        };
        low >= 0 && high < count
    });
    let origin = ty.const_int(origin as u64, true);
    let position = if !down && origin.get_zero_extended_constant() == Some(0) {
        index
    } else if down {
        builder
            .build_int_sub(origin, index, "pv.index.position")
            .ok()?
    } else {
        builder
            .build_int_sub(index, origin, "pv.index.position")
            .ok()?
    };
    if literal || within == Some(true) {
        return Some(position);
    }
    builder
        .build_int_unsigned_rem(
            position,
            ty.const_int(u64::from(count), false),
            "pv.index.safe_position",
        )
        .ok()
}

/// Select one runtime-indexed region from a recursively packed process value.
#[allow(clippy::too_many_arguments)]
pub(super) fn dynamic_index_region<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    base: ProcessValueId,
    index: ProcessValueId,
    layout: &SourceLayout,
    result_width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let base_width = layout_width(layout)?;
    let (range, element_width, source_order) = match &layout.kind {
        LayoutKind::Array {
            range: Some(range),
            element,
        } => (*range, layout_width(element)?, true),
        LayoutKind::Packed {
            range: Some(range),
            field,
            ..
        } => (*range, *field, false),
        _ => return None,
    };
    if element_width != result_width {
        return None;
    }
    let safe_position = dynamic_index_position(
        context,
        module,
        builder,
        design,
        index,
        range,
        source_order,
        active,
        index_sites,
        cache,
    )?;
    // An element that is a signal of its own is read alone, not selected in all
    // of them side by side.
    if let (Some(planes), Some(ProcessValueKind::Signal { signals, state })) = (
        cache.planes.filter(|_| base_width > NARROW_BITS),
        design
            .process_ir
            .values
            .get(base.0 as usize)
            .map(|base| &base.kind),
    ) {
        if Some(signals.len() as u64) == range.len()
            && *state != ProcessSignalState::Event
            && siox::ir::elements_alike(design, signals)
            && design.signal_width(signals[0]) == Some(element_width)
        {
            let element = element_signal_value(
                context,
                module,
                builder,
                design,
                planes,
                signals,
                *state,
                safe_position,
            )?;
            return fit(builder, element, result_width);
        }
    }
    if let Some(element) = element_signals_value(
        context,
        module,
        builder,
        design,
        cache.planes,
        base,
        layout,
        safe_position,
        false,
    ) {
        return fit(builder, element, result_width);
    }
    // The element's first bit.
    let offset = || {
        if element_width == 1 {
            return Some(safe_position);
        }
        builder
            .build_int_mul(
                safe_position,
                safe_position
                    .get_type()
                    .const_int(u64::from(element_width), false),
                "pv.index.offset",
            )
            .ok()
    };
    let aligned = element_width.trailing_zeros();
    let whole_bytes = element_width.is_multiple_of(8);
    // An element of a wide signal is read from the words that hold it.
    let signal = signal_words(module, design, base, base_width).filter(|_| {
        base_width > NARROW_BITS
            && element_width <= super::super::ABI_WORD_BITS
            && cache.debug.is_none()
            && !cache.parameters.contains_key(&base)
    });
    // So is one of a wide local or storage, from memory.
    let words = signal.or_else(|| {
        memory_words(module, builder, design, base, layout, base_width).filter(|_| {
            base_width > NARROW_BITS
                && (whole_bytes || element_width <= PIECES_BITS)
                && cache.debug.is_none()
                && !cache.parameters.contains_key(&base)
        })
    });
    if let Some(words) = words {
        // An element of a whole word is the word at its position.
        if element_width == super::super::ABI_WORD_BITS {
            let index = builder
                .build_int_truncate(safe_position, context.i32_type(), "pv.word.index")
                .ok()?;
            return fit(builder, words.word(builder, index)?, result_width);
        }
        if let Words::Memory { pointer, .. } = words {
            if element_width > super::super::ABI_WORD_BITS {
                let (total, starts) = (base_width, element_width);
                let element = load_bits(
                    context,
                    builder,
                    pointer,
                    total,
                    element_width,
                    offset()?,
                    starts,
                )?;
                return fit(builder, element, result_width);
            }
        }
        let straddle = can_straddle(element_width, aligned);
        let element = read_window(builder, &words, offset()?, element_width, straddle, true)?;
        return fit(builder, element, result_width);
    }
    let base = process_value_in_layout(
        context,
        module,
        builder,
        design,
        base,
        layout,
        active,
        index_sites,
        cache,
    )?;
    if base.get_type().get_bit_width() > NARROW_BITS {
        let element =
            constant_table_element(context, module, builder, base, safe_position, element_width);
        if let Some(element) = element {
            return fit(builder, element, result_width);
        }
    }
    let element = extract_dynamic_aligned(builder, base, offset()?, element_width, aligned)?;
    fit(builder, element, result_width)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn packed_index_discriminant<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    base: ProcessValueId,
    index: ProcessValueId,
    layout: &SourceLayout,
    result_width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let (base_width, encoding) = packed_logic_layout(design, layout)?;
    let range = layout.index_range()?;
    let value_bit = dynamic_index_region(
        context,
        module,
        builder,
        design,
        base,
        index,
        layout,
        1,
        active,
        index_sites,
        cache,
    )?;
    // The companion of a wide signal is read from the words that hold the
    // element's part of it.
    let companion = companion_signal_words(module, design, base, base_width).filter(|_| {
        cache.debug.is_none()
            && !cache.parameters.contains_key(&base)
            && !cache
                .meta_free
                .get(base.0 as usize)
                .copied()
                .unwrap_or(false)
            && !aggregate_metadata_projection(design, base)
    });
    let metadata = match companion {
        Some(_) => None,
        None => Some(process_packed_meta_in_layout(
            context,
            module,
            builder,
            design,
            base,
            layout,
            active,
            index_sites,
            cache,
        )?),
    };
    let position = dynamic_index_position(
        context,
        module,
        builder,
        design,
        index,
        range,
        false,
        active,
        index_sites,
        cache,
    )?;
    let metadata = match (companion, metadata) {
        (Some(words), _) => extract_companion_words(builder, &words, base_width, position, 1)?,
        (None, Some(metadata)) => extract_dynamic_companion(builder, metadata, position, 1)?,
        (None, None) => return None,
    };
    packed_discriminant(
        context,
        builder,
        encoding,
        value_bit,
        Some(metadata),
        result_width,
    )
}
