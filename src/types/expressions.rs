//! `check_expr`: the walk that records a checked type for every expression.

use super::*;

/// What a `time` literal counts to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeCount {
    /// Femtoseconds that its place holds.
    Fits,
    /// No whole number of them.
    Fraction,
    /// More than a `time` holds.
    PastTime,
    /// More than the timeline has.
    PastDelay,
}

impl<'a> Checker<'a> {
    /// Walk an expression for the Phase-2 `::ddt` guard (the only expression-
    /// local check so far).
    pub(super) fn check_expr(&mut self, e: &Expr, sym: &HashMap<String, Ty>) {
        match e {
            Expr::SysAttr { base, attr, span } => {
                // `integer::low`, `[Logic; 8]::length`: a type's shape attribute
                // is a constant, recorded here; the base is no value (#539).
                if matches!(
                    attr.text.as_str(),
                    "length" | "high" | "low" | "left" | "right"
                ) && self.type_shape_attribute(base, attr, *span).is_some()
                {
                    return;
                }
                if PHASE2_ATTRS.contains(&attr.text.as_str()) {
                    self.error(
                        codes::PHASE2_SYNTAX,
                        *span,
                        format!(
                            "`::{}` is Phase-2 analogue syntax, not available in Phase 1",
                            attr.text
                        ),
                    );
                    // The whole construct is unavailable in this phase. Do
                    // not descend into its receiver and turn one rejected
                    // analogue expression into unrelated value/type errors.
                    return;
                }
                // `::event` and `::old` are a signal's history: a computed value
                // (`(a and b)::event`) has none, and lowering failed (#248).
                if matches!(attr.text.as_str(), "event" | "old")
                    && !matches!(
                        base.as_ref(),
                        Expr::Path(_) | Expr::Field { .. } | Expr::Index { .. }
                    )
                {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        expr_span(base),
                        format!(
                            "`::{}` reads a signal's history, and `{}` is a computed value",
                            attr.text,
                            crate::syntax::pretty::expr_string(base)
                        ),
                        format!(
                            "apply it to the signals instead, e.g. `a::{} or b::{}`",
                            attr.text, attr.text
                        ),
                    );
                    return;
                }
                // Anything outside the implemented set is reported here.
                // Silently lowering it produced an `Unknown` that only failed
                // at codegen, naming a driver index rather than the attribute.
                let a = attr.text.as_str();
                let type_attr = if SYS_ATTRS.contains(&a) {
                    None
                } else {
                    self.type_attr(base, a, sym)
                };
                if let Some((owner, declaration, _)) = &type_attr {
                    let receiver = self.type_attr_receiver(base, sym);
                    self.check_type_attr_read(*owner, declaration, *span, receiver.as_ref());
                }
                // Metadata reads were folded after resolution; one left here
                // already failed with its reason.
                if type_attr.is_none()
                    && !PHASE2_ATTRS.contains(&a)
                    && !SYS_ATTRS.contains(&a)
                    && !self
                        .resolved
                        .resolved(attr.span)
                        .is_some_and(|id| self.attr_value_kinds.contains_key(&id))
                {
                    // The edge helpers are ordinary trait methods now, so this
                    // is the one wrong attribute worth a migration hint.
                    let help = if matches!(a, "rising" | "falling" | "edge") {
                        format!("the edge helpers are `ClockLike` methods now — write `.{a}()`")
                    } else {
                        format!(
                            "known system attributes: {}",
                            SYS_ATTRS
                                .iter()
                                .map(|s| format!("`::{s}`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    self.error_with_help(
                        codes::UNKNOWN_NAME,
                        *span,
                        format!("unknown system attribute `::{a}`"),
                        help,
                    );
                }
                // A struct or a tuple has fields, not a range: `p::length`
                // passed here and failed in lowering (#571).
                if matches!(
                    attr.text.as_str(),
                    "length" | "high" | "low" | "left" | "right" | "ascending"
                ) {
                    let base_ty = self.type_of(base, sym);
                    let shapeless = match &base_ty {
                        Ty::Tuple(_) => Some(self.ty_name(&base_ty)),
                        Ty::Named(owner, _) if !self.base_struct_fields_of(*owner).is_empty() => {
                            self.ty_head(&base_ty)
                        }
                        _ => None,
                    };
                    if let Some(name) = shapeless {
                        self.error(
                            codes::INVALID_ATTR_TARGET,
                            *span,
                            format!(
                                "`::{}` reads an array's range, and `{name}` has fields, not a range",
                                attr.text
                            ),
                        );
                        return;
                    }
                }
                if matches!(attr.text.as_str(), "event" | "old") {
                    self.report_variable_edge(base, &format!("`::{}`", attr.text), *span);
                    let base_ty = self.type_of(base, sym);
                    // An unresolved receiver (notably generic `self` in a
                    // trait method) cannot be classified here; avoid a
                    // cascading error and let its declaration/use checks speak.
                    if base_ty != Ty::Error && !self.is_digital_ty(&base_ty) {
                        self.error(
                            codes::INVALID_ATTR_TARGET,
                            *span,
                            format!(
                                "`::{}` requires a digital value, found {}",
                                attr.text,
                                self.ty_name(&base_ty)
                            ),
                        );
                    }
                }
                // An attribute of a type (`Meter::width`) has no value under it.
                let of_type = matches!(base.as_ref(), Expr::Path(path)
                    if (self.resolved.resolved(path.span))
                        .and_then(|id| self.resolved.kind_of(id))
                        .is_some_and(|kind| !matches!(kind, DefKind::Local | DefKind::Const | DefKind::Param)));
                if !of_type {
                    self.check_expr(base, sym);
                }
            }
            Expr::Match {
                scrutinee,
                arms,
                span,
            } => {
                self.check_expr(scrutinee, sym);
                if matches!(self.type_of(scrutinee, sym), Ty::Void) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(scrutinee),
                        "a procedure call has no value and cannot be matched".to_string(),
                    );
                    return;
                }
                // An expression must yield a value for every case it can meet,
                // so a missing variant matters at least as much here as in a
                // statement — and this form was not checked at all.
                self.check_arms_exhaustive(scrutinee, arms, *span, sym, true);
                // Unreachability was statement-only for the same reason
                // exhaustiveness was: the two forms share `MatchArm` but not
                // the code that walks it.
                self.check_unreachable_arms(arms);
                for arm in arms {
                    self.check_pattern_form(&arm.pattern);
                    match arm.value_expr() {
                        Some(v) => self.check_expr(v, sym),
                        // Skipped, it had no native lowering, and in
                        // hardware it read as zero (#977).
                        None => self.error_with_help(
                            codes::TYPE_MISMATCH,
                            arm.span,
                            "an arm of a `match` used as a value is one expression".to_string(),
                            "compute it in a function, or assign in the arms of a `match` \
                             statement"
                                .to_string(),
                        ),
                    }
                }
                self.type_branch_literals(e, sym);
                let values: Vec<&Expr> = arms.iter().filter_map(MatchArm::value_expr).collect();
                let anchor = self
                    .value_domain_anchor(&values, sym)
                    .filter(|_| self.growable_arms.get() != Some(*span));
                if let Some(anchor) = anchor {
                    for value in values {
                        if !self.value_expressions_compatible(anchor, value, sym) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                expr_span(value),
                                format!(
                                    "match arms yield incompatible types: {} and {}",
                                    self.ty_display(&self.type_of(anchor, sym)),
                                    self.ty_display(&self.type_of(value, sym))
                                ),
                            );
                        }
                    }
                }
            }
            Expr::Field { base, field, .. } => {
                self.check_expr(base, sym);
                if matches!(self.type_of(base, sym), Ty::Void) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(base),
                        "a procedure call has no value and therefore has no fields".to_string(),
                    );
                    return;
                }
                self.check_field_exists(base, field, sym);
            }
            Expr::Index { base, index, .. } => {
                self.record_partial_range(base, index, sym);
                self.record_slice_chain(base, index, sym);
                self.check_expr(base, sym);
                match index.as_ref() {
                    Expr::PartialRange { lo, hi, .. } => {
                        if let Some(lo) = lo {
                            self.check_expr(lo, sym);
                        }
                        if let Some(hi) = hi {
                            self.check_expr(hi, sym);
                        }
                    }
                    _ => self.check_expr(index, sym),
                }
                if matches!(self.type_of(base, sym), Ty::Void)
                    || matches!(self.type_of(index, sym), Ty::Void)
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(e),
                        "a procedure call has no value and cannot be indexed".to_string(),
                    );
                    return;
                }
                // An `Index` implementation chooses its own key type.
                let indexed = runtime_view(&self.type_of(base, sym), self.resolved.lang("vec"));
                if !matches!(indexed, Ty::Array { .. }) && !self.is_string(&indexed) {
                    self.type_literals(&Ty::Error, index, LiteralSite::Unknown, sym);
                }
                self.check_index_operand(base, index, sym);
                self.check_index_bounds(base, index, sym);
                self.check_custom_index(base, index, sym);
            }
            Expr::Range { lo, hi, .. } => {
                self.check_expr(lo, sym);
                self.check_expr(hi, sym);
            }
            Expr::PartialRange { lo, hi, span } => {
                if let Some(lo) = lo {
                    self.check_expr(lo, sym);
                }
                if let Some(hi) = hi {
                    self.check_expr(hi, sym);
                }
                self.error(
                    codes::TYPE_MISMATCH,
                    *span,
                    "a partial range needs an indexed value to supply its omitted bounds"
                        .to_string(),
                );
            }
            Expr::Unary { op, rhs, span } => {
                if matches!((op, rhs.as_ref()), (UnOp::Neg, Expr::Int { .. })) {
                    self.type_literals(&Ty::Integer, e, LiteralSite::Default, sym);
                } else {
                    // `-9223372036854775808fs`, as an integer's literal.
                    if let (UnOp::Neg, Expr::SuffixLit { span, .. }) = (op, rhs.as_ref()) {
                        let least = i128::from(i64::MIN);
                        self.time_limits.insert(*span, -least);
                    }
                    self.check_expr(rhs, sym);
                }
                if matches!(self.type_of(rhs, sym), Ty::Void) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        "a procedure call has no value for a unary operator".to_string(),
                    );
                    return;
                }
                // `flip x` needs `impl UnaryOperator<"flip", Out>` for the
                // operand's type.
                if let UnOp::Custom { symbol, .. } = op {
                    let t = self.type_of(rhs, sym);
                    if let Some(owner) = self.ty_head(&t) {
                        let key = crate::syntax::ast::unary_operator_key(symbol);
                        if !self.has_operator_capability(&key, &t) {
                            self.error(
                                codes::TYPE_MISMATCH,
                                *span,
                                format!(
                                    "`{symbol}` needs an `impl UnaryOperator<\"{symbol}\", Out> for {}`",
                                    self.key_leaf(&owner)
                                ),
                            );
                        }
                    }
                }
                // A newtype has the operators it defines or derives alone.
                if let Some(role) = match op {
                    UnOp::Neg => Some("neg"),
                    UnOp::Not => Some("not"),
                    UnOp::Custom { .. } => None,
                } {
                    let ty = self.type_of(rhs, sym);
                    let symbol = if role == "neg" { "-" } else { role };
                    if self.newtype_of(&ty).is_some()
                        && !self.implements_role(&ty, role)
                        && self.report_missing_operator(symbol, role, &ty, *span)
                    {
                        return;
                    }
                }
                // `not` is per-bit boolean — bit-derived / Boolean operands only.
                if matches!(op, UnOp::Not) {
                    let t = self.type_of(rhs, sym);
                    // `not` of an array is that of its elements.
                    let mut element = &t;
                    while let Ty::Array {
                        elem, family: None, ..
                    } = element
                    {
                        element = elem;
                    }
                    let number = matches!(element, Ty::Integer | Ty::Natural);
                    if matches!(element, Ty::Real | Ty::Char)
                        || number && matches!(t, Ty::Array { .. })
                    {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!(
                                "`not` is a per-bit operator; `{}` is not a bit-derived type",
                                self.ty_display(&t)
                            ),
                        );
                        return;
                    }
                    if let Some(owner) = self.ty_head(&t) {
                        if !self.implements_role(&t, "not") {
                            self.error(
                                codes::TYPE_MISMATCH,
                                *span,
                                format!("`not` needs an `impl Not<Out> for {owner}`"),
                            );
                        }
                    }
                }
                // Only numbers negate by themselves: `-z` on a `Complex`, a
                // `Bit`, an array or a tuple was accepted, or had no code,
                // and computed nonsense. A `natural` has no negative.
                if matches!(op, UnOp::Neg) {
                    let ty = self.type_of(rhs, sym);
                    let help = match &ty {
                        Ty::Error | Ty::Integer | Ty::Real => None,
                        Ty::Array {
                            family: Some(_), ..
                        } => None,
                        ty if self.implements_role(ty, "neg") => None,
                        Ty::Natural => Some("write `-integer(n)`".to_string()),
                        Ty::Named(..) => Some(format!(
                            "it needs an `impl Neg<Out> for {}`",
                            self.ty_display(&ty)
                        )),
                        _ => Some("negate its numbers one by one".to_string()),
                    };
                    if let Some(help) = help {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!("no unary `-` for `{}`", self.ty_display(&ty)),
                            help,
                        );
                    }
                }
            }
            Expr::IfExpr {
                cond,
                then,
                els,
                span,
            } => {
                // Same condition rule as statement `if` (must be Boolean).
                self.check_condition(cond, sym);
                self.check_expr(cond, sym);
                self.check_branch(cond, false, |checker| checker.check_expr(then, sym));
                self.check_branch(cond, true, |checker| checker.check_expr(els, sym));
                self.type_branch_literals(e, sym);
                if self.growable_arms.get() != Some(*span)
                    && !self.value_expressions_compatible(then, els, sym)
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(els),
                        format!(
                            "`if` branches yield incompatible types: {} and {}",
                            self.ty_display(&self.type_of(then, sym)),
                            self.ty_display(&self.type_of(els, sym))
                        ),
                    );
                }
            }
            Expr::Binary { op, lhs, rhs, span } => {
                self.check_expr(lhs, sym);
                match op {
                    BinOp::And => {
                        self.check_branch(lhs, false, |checker| checker.check_expr(rhs, sym))
                    }
                    BinOp::Or => {
                        self.check_branch(lhs, true, |checker| checker.check_expr(rhs, sym))
                    }
                    _ => self.check_expr(rhs, sym),
                }
                self.type_chosen_operands(lhs, rhs, sym);
                if self.report_unequal_bits(op, lhs, rhs, *span, sym) {
                    return;
                }
                // A literal takes the type of the operand beside it.
                let (left, right) = (self.type_of(lhs, sym), self.type_of(rhs, sym));
                for (operand, ty) in [(lhs, right), (rhs, left)] {
                    if ty != Ty::Integer {
                        self.type_literals(
                            literals::widened(&ty),
                            operand,
                            LiteralSite::Typed,
                            sym,
                        );
                    }
                }
                // An operand has no expected type to make `{ .. }` a struct:
                // it is a concatenation, and its parts must be bits (#218).
                let vector = Ty::Array {
                    elem: Box::new(Ty::Error),
                    family: None,
                    len: 0,
                    low: 0,
                };
                if self.report_bitless_concat(&vector, lhs, sym)
                    | self.report_bitless_concat(&vector, rhs, sym)
                {
                    return;
                }
                if matches!(self.type_of(lhs, sym), Ty::Void)
                    || matches!(self.type_of(rhs, sym), Ty::Void)
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        "a procedure call has no value for a binary operator".to_string(),
                    );
                    return;
                }
                // A tuple compares position by position and has no other
                // operator.
                let (left, right) = (self.type_of(lhs, sym), self.type_of(rhs, sym));
                // A tuple on the right is an operand like any other when the
                // left's type has an impl taking it (`impl Add<(integer,
                // integer)> for Point`, #639).
                let implemented = !matches!(left, Ty::Tuple(_))
                    && self
                        .operator_output(crate::syntax::pretty::bin_op(op), &left, &right, false)
                        .is_some();
                if (matches!(left, Ty::Tuple(_)) || matches!(right, Ty::Tuple(_))) && !implemented {
                    if !matches!(op, BinOp::Eq | BinOp::Ne) {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!(
                                "a tuple has no `{}` operator",
                                crate::syntax::pretty::bin_op(op)
                            ),
                            "tuples compare with `==` and `!=`, position by position".to_string(),
                        );
                    } else {
                        self.check_tuple_equality(&left, &right, rhs, *span, sym);
                    }
                    return;
                }
                // `u + arr`: an `unsigned` and a `[Logic]` are different
                // types, and an operator's operand never converts implicitly
                // (conversions proposal), so one is converted by hand.
                let literal = |e: &Expr| {
                    matches!(
                        e,
                        Expr::StrLit { .. }
                            | Expr::BitStrLit { .. }
                            | Expr::Array { .. }
                            | Expr::Repeat { .. }
                            | Expr::Concat { .. }
                            | Expr::Int { .. }
                            | Expr::CharLit { .. }
                    )
                };
                if !literal(lhs) && !literal(rhs) {
                    let (left, right) = (self.type_of(lhs, sym), self.type_of(rhs, sym));
                    if let (
                        Ty::Array {
                            family: a,
                            elem: ea,
                            ..
                        },
                        Ty::Array {
                            family: b,
                            elem: eb,
                            ..
                        },
                    ) = (&left, &right)
                    {
                        if a.is_some() != b.is_some() && ea == eb {
                            let (family, plain) = if a.is_some() {
                                (&left, rhs)
                            } else {
                                (&right, lhs)
                            };
                            self.error_with_help(
                                codes::TYPE_MISMATCH,
                                expr_span(plain),
                                format!(
                                    "`{}` mixes {} and {}",
                                    crate::syntax::pretty::bin_op(op),
                                    self.ty_display(&left),
                                    self.ty_display(&right)
                                ),
                                format!(
                                    "an operand is not converted implicitly; write `{}({})`",
                                    self.ty_display(family),
                                    crate::syntax::pretty::expr_string(plain)
                                ),
                            );
                            return;
                        }
                    }
                }
                // Mixed numbers: each operand that is not already of the
                // promoted type widens to it (spec 3.17).
                if !matches!(
                    op,
                    BinOp::Custom { .. } | BinOp::And | BinOp::Or | BinOp::Shl | BinOp::Shr
                ) {
                    let (left, right) = (self.type_of(lhs, sym), self.type_of(rhs, sym));
                    let compared = || match is_comparison(op) {
                        true => self.compared_integer_promotion(lhs, rhs, &left, &right),
                        false => None,
                    };
                    if let Some(promoted) = self.numeric_promotion(&left, &right).or_else(compared)
                    {
                        for (operand, ty) in [(lhs, left), (rhs, right)] {
                            if ty != promoted {
                                self.promotions.insert(expr_span(operand), promoted.clone());
                            }
                        }
                    }
                }
                if self.report_newtype_operator(op, lhs, rhs, *span, sym) {
                    return;
                }
                // A constant must fit the sized vector it meets under any
                // operator, as under a comparison: `x << 300` on an 8-bit
                // vector reached code generation as a 9-bit `unsigned<8>`,
                // and `x + 300` added 44.
                if !is_comparison(op) {
                    self.check_comparison_fit(op, lhs, rhs, sym);
                }
                let comparison_handled = if is_comparison(op) {
                    self.check_comparison_fit(op, lhs, rhs, sym);
                    self.check_comparison_operands(op, lhs, rhs, *span, sym)
                } else {
                    false
                };
                self.check_intrinsic_binary_operands(op, lhs, rhs, *span, sym);
                // A constant zero divisor is always a mistake: the division
                // stops the test wherever it runs. A named constant (`10 /
                // ZERO`) is one too (#233).
                if matches!(op, BinOp::Div | BinOp::Rem)
                    && !self.unselected.get()
                    && self.is_constant_zero(rhs)
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(rhs),
                        "division by a constant zero".to_string(),
                    );
                }
                // A character literal's identity comes from its counterpart's
                // type (spec: type kernel); a numeric counterpart cannot read
                // one — conversion goes through an encoding table.
                for (lit, other) in [(lhs, rhs), (rhs, lhs)] {
                    if matches!(lit.as_ref(), Expr::CharLit { .. })
                        && matches!(
                            self.type_of(other, sym),
                            Ty::Array {
                                family: Some(_),
                                ..
                            } | Ty::Integer
                                | Ty::Real
                        )
                    {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            "a character literal has no numeric identity; convert it                              through an encoding table (std::text)"
                                .to_string(),
                        );
                    }
                }
                let op_str = crate::syntax::pretty::bin_op(op);
                if let BinOp::Custom { symbol, .. } = op {
                    let lhs_ty = self.type_of(lhs, sym);
                    let rhs_ty = self.type_of(rhs, sym);
                    // An integer literal on the right coerces to a
                    // Self-typed parameter, as it does for the symbolic
                    // operators — `a + 255` worked and `a xor 255` did not,
                    // purely because the textual half dispatches here.
                    let matching = self.operator_accepts_expr(symbol, &lhs_ty, &rhs_ty, rhs, sym)
                        // ...and on the left, taking the right operand's
                        // type: `255 xor a` as `255 and a` already does.
                        || Self::is_contextual_literal(lhs)
                            && self.assignable(&rhs_ty, lhs, sym)
                            && self.operator_accepts(symbol, &rhs_ty, &rhs_ty, false);
                    // A plain array has no type head, so the exact
                    // `(symbol, owner)` lookup above cannot see the blanket
                    // `for [T]` impl that lifts the element's operator.
                    // `and`/`or` never reach here — they are built-in
                    // operators with their own array handling — which is why
                    // only the textual half of the logic family failed on
                    // arrays.
                    // An array literal on the right is the left's array, as
                    // under `and`/`or`: `m xor ["1100", "0011"]`.
                    let rhs_ty = if matches!(rhs.as_ref(), Expr::Array { .. } | Expr::Repeat { .. })
                        && self.assignable(&lhs_ty, rhs, sym)
                    {
                        lhs_ty.clone()
                    } else {
                        rhs_ty
                    };
                    let lifted = is_liftable_array_key(symbol)
                        && self
                            .array_operand_element(&lhs_ty)
                            .zip(self.array_operand_element(&rhs_ty))
                            .is_some_and(|(left, right)| {
                                // An open `T` is checked at each instance.
                                matches!((left, right), (Ty::Error, Ty::Error))
                                    || self.checked_nominal_owner(left).is_some_and(|owner| {
                                        self.checked_nominal_owner(right) == Some(owner)
                                            && self.has_operator_impl(symbol, left)
                                    })
                            });
                    // So are operands whose types are open.
                    let open = matches!((&lhs_ty, &rhs_ty), (Ty::Error, Ty::Error));
                    if !matching && !lifted && !open {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!(
                                "custom operator `{symbol}` has no implementation for these operand types"
                            ),
                        );
                    }
                }
                // The core boolean operators (`and`/`or`) are "boolean,
                // per bit": on a bit array they act element-wise and return
                // the same array, on `Bool` they are plain boolean. They are
                // only meaningful on Boolean and bit-derived types — never on
                // `real` or `Char`.
                if matches!(op_str, "and" | "or") {
                    for (operand, other) in [(lhs, rhs), (rhs, lhs)] {
                        // A char literal reads through the other operand's
                        // enum, as in a comparison (`l and '0'`).
                        if let (Expr::CharLit { ch, .. }, Ty::Named(id, _)) =
                            (operand.as_ref(), self.type_of(other, sym))
                        {
                            if self.enum_has_char_variant(id, *ch) {
                                continue;
                            }
                        }
                        let t = self.type_of(operand, sym);
                        // A literal is a bit-mask that coerces to the other
                        // operand's width (`b and 31`); a non-literal number
                        // (`integer`/`real`) or a `Char` is not bit-derived.
                        let is_lit = matches!(
                            operand.as_ref(),
                            Expr::Int { .. } | Expr::SuffixLit { .. } | Expr::BitStrLit { .. }
                        );
                        // Two literals have no bits to count: `1 and 2`.
                        let bad = matches!(t, Ty::Real | Ty::Char)
                            || (matches!(t, Ty::Integer)
                                && (!is_lit || matches!(self.type_of(other, sym), Ty::Integer)));
                        if bad {
                            self.error(
                                codes::TYPE_MISMATCH,
                                *span,
                                format!(
                                    "`{op_str}` needs bit-derived operands (Bit/Logic/Bool/unsigned/signed); `{}` is {}",
                                    self.ty_display(&t),
                                    if matches!(t, Ty::Char) { "a character" } else { "a number" }
                                ),
                            );
                            break;
                        }
                    }
                }
                // Comparing an enum-valued operand (`Bit`/`Logic`/`Bool` or a
                // user `enum`) to a bare integer literal is almost always a
                // mistake: its values are written as char/variant literals
                // (`'1'`, `Idle`), and an integer silently compares the raw
                // discriminant (`b == 1` instead of `b == '1'`). Numeric
                // vectors (`unsigned`/`signed`) legitimately compare to integers, so
                // they are excluded. (W-P008)
                if matches!(op_str, "==" | "!=") {
                    for (lit, other) in [(lhs, rhs), (rhs, lhs)] {
                        let is_int_lit =
                            matches!(lit.as_ref(), Expr::Int { text, .. } if !text.contains('.'));
                        if is_int_lit {
                            if let Some(name) = self.enum_operand_name(&self.type_of(other, sym)) {
                                let hint = match name.as_str() {
                                    "Bit" | "Logic" => {
                                        "compare against a value literal, e.g. `== '1'`"
                                    }
                                    "Bool" => {
                                        "compare against `true`/`false`, or use the value directly"
                                    }
                                    _ => "compare against a variant, e.g. `== Idle`",
                                };
                                self.warn(
                                    codes::SUSPICIOUS_LOGIC_COMPARE,
                                    *span,
                                    format!("comparing `{name}` to an integer literal"),
                                    hint,
                                );
                            }
                        }
                    }
                }
                // A user struct/enum or nominal vector operand needs an exact
                // operator-trait overload (spec 3.25); overload resolution
                // includes the right operand, not merely the impl owner.
                // Equality on enums alone stays intrinsic (a discriminant
                // compare); structs need an `Eq` impl, as ordering needs `Ord`.
                if !matches!(op, BinOp::Custom { .. }) {
                    if let Some(name) = self.named_operand_name(lhs, sym) {
                        let intrinsic_enum_equality = matches!(op_str, "==" | "!=")
                            && (self.enum_operand_name(&self.type_of(lhs, sym)).is_some()
                                // Text compares by its characters: a `String`
                                // with a `String` or fixed text.
                                || self.is_string(&self.type_of(lhs, sym)));
                        let intrinsic_vector_operator = (is_comparison(op)
                            || matches!(
                                op,
                                BinOp::Add
                                    | BinOp::Sub
                                    | BinOp::Mul
                                    | BinOp::Div
                                    | BinOp::Rem
                                    | BinOp::Shl
                                    | BinOp::Shr
                            ))
                            && self.is_packed_array_newtype(&self.type_of(lhs, sym))
                            && self.newtype_of(&self.type_of(lhs, sym)).is_none();
                        if !intrinsic_enum_equality && !intrinsic_vector_operator {
                            let operator = if is_comparison(op) {
                                super::operators::comparison_symbol(op)
                            } else {
                                op_str
                            };
                            let left = self.type_of(lhs, sym);
                            let right = self.type_of(rhs, sym);
                            // `Error` is the recovery type for an expression this
                            // pass cannot yet model (generic constants, composite
                            // field calls, and similar forms). Never reinterpret
                            // it as a known mismatching overload argument.
                            let accepts = matches!(right, Ty::Error)
                                || self.operator_accepts_expr(operator, &left, &right, rhs, sym);
                            if !accepts && !comparison_handled {
                                let shown_name = self.key_leaf(&name);
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    *span,
                                    format!(
                                        "no `{op_str}` operator for `{shown_name}` with a right operand of type `{}`",
                                        self.ty_display(&right)
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            Expr::Call {
                callee,
                type_args,
                args,
                bang,
                span,
                qualifier,
                ..
            } => {
                // `Box<integer>::make()` instantiates `impl<T> Box<T>` as a
                // `let b: Box<integer>` does (#482).
                if let Some(qualifier) = qualifier {
                    self.check_entity_instantiation(qualifier);
                }
                // A C `void` function runs for its effect, which only a
                // testbench (or a function it calls) can order; hardware has
                // no place to put the call. A call from hardware to a function
                // is checked once every body is seen, for whether the function
                // reaches such an operation.
                // A method call (`c.next()`) joins the call graph too, so a
                // method that reaches a testbench-only operation is reported
                // when hardware calls it (#384).
                if let Expr::Field { base, field, .. } = callee.as_ref() {
                    let receiver = self.type_of(base, sym);
                    // The `[T; N]` of a generic entity or function has an open
                    // length here, as a runtime array does; hardware has fixed
                    // arrays only, whose methods are these.
                    let array = matches!(
                        receiver,
                        Ty::Array {
                            len: 0,
                            family: None,
                            ..
                        }
                    )
                    .then(|| self.array_owner())
                    .flatten()
                    .filter(|owner| self.has_method(*owner, &field.text));
                    let ids = array
                        .or_else(|| self.receiver_method_head(base, &receiver))
                        .and_then(|head| {
                            self.method_overloads.get(&(Some(head), field.text.clone()))
                        })
                        .or_else(|| {
                            let (_, head) = self.receiver_method_backing(base, &receiver)?;
                            self.method_overloads.get(&(Some(head), field.text.clone()))
                        })
                        .into_iter()
                        .flatten()
                        .filter_map(|method| self.resolved.declared(method.function.name.span))
                        .collect::<Vec<_>>();
                    for id in ids {
                        if self.in_fn_body.get() {
                            if let Some(current) = self.current_fn.get() {
                                self.record_callee(current, id);
                            }
                        } else if !self.in_testbench.get() && !self.in_initializer.get() {
                            self.hardware_fn_calls.borrow_mut().push((
                                id,
                                expr_span(callee),
                                crate::syntax::pretty::expr_string(callee),
                                self.in_initializer.get(),
                            ));
                        }
                    }
                }
                self.check_written_arguments(callee, args, sym);
                if let Expr::Path(path) = callee.as_ref() {
                    let callee_id = self
                        .resolved
                        .resolved(path.span)
                        .filter(|id| self.resolved.kind_of(*id) == Some(DefKind::Fn));
                    let aggregate =
                        callee_id.is_some_and(|id| self.aggregate_extern_fns.contains(&id));
                    let runtime = callee_id.is_some_and(|id| self.runtime_fns.contains(&id));
                    let void = callee_id.is_some_and(|id| self.void_extern_fns.contains(&id))
                        || aggregate
                        || runtime;
                    match (callee_id, self.current_fn.get()) {
                        (Some(id), Some(current)) if self.in_fn_body.get() => {
                            if void {
                                self.testbench_only_fns
                                    .borrow_mut()
                                    .insert(current, crate::syntax::pretty::expr_string(callee));
                            }
                            self.record_callee(current, id);
                        }
                        // A signal initializer runs at elaboration, where a
                        // function's `read` is compile-time file I/O.
                        // It cannot ask the simulator there either.
                        (Some(id), _)
                            if !void && !self.in_testbench.get() && !self.in_fn_body.get() =>
                        {
                            self.hardware_fn_calls.borrow_mut().push((
                                id,
                                expr_span(callee),
                                crate::syntax::pretty::expr_string(callee),
                                self.in_initializer.get(),
                            ));
                        }
                        _ => {}
                    }
                    if void && !self.in_testbench.get() && !self.in_fn_body.get() {
                        let name = crate::syntax::pretty::expr_string(callee);
                        let (message, help) = if runtime {
                            (
                                format!("`{name}` is only available in a testbench"),
                                "the simulator answers it, which hardware does not have; call it from a `#[test]` entity",
                            )
                        } else if aggregate {
                            (
                                format!("`{name}` passes a struct or array to or from C, so it can only be called in a testbench"),
                                "hardware holds a struct or array as separate signals; pass C scalars instead",
                            )
                        } else {
                            (
                                format!("`{name}` returns nothing, so it can only be called in a testbench"),
                                "give the C function a scalar result to use it in hardware",
                            )
                        };
                        self.error_with_help(
                            codes::INVALID_METHOD_CALL,
                            expr_span(callee),
                            message,
                            help.to_string(),
                        );
                    }
                }
                // The runtime's random numbers and file queries run in a
                // testbench; in hardware they lowered to an intrinsic the
                // scheduler could not evaluate (#252). A signal initializer's
                // `read`/`exists` is compile-time I/O, elaborated.
                if let Expr::Path(path) = callee.as_ref() {
                    // `rand::randint`, `std::fs::read`: a qualified runtime
                    // call is the same call, and passed this check to crash
                    // hardware lowering (#524).
                    let qualified = match path.segments.as_slice() {
                        [segment] => Some(segment),
                        [module, segment] if matches!(module.text.as_str(), "rand" | "fs") => {
                            Some(segment)
                        }
                        [root, module, segment]
                            if root.text == "std"
                                && matches!(module.text.as_str(), "rand" | "fs") =>
                        {
                            Some(segment)
                        }
                        _ => None,
                    };
                    if let Some(segment) = qualified {
                        let runtime = self
                            .resolved
                            .resolved(path.span)
                            .is_none_or(|id| self.resolved.kind_of(id) == Some(DefKind::Builtin));
                        let name = segment.text.as_str();
                        let random = matches!(name, "rand" | "randint" | "uniform" | "seed");
                        let file = matches!(name, "read" | "exists") && !self.in_initializer.get();
                        if runtime && (random || file) && self.in_fn_body.get() {
                            if let Some(current) = self.current_fn.get() {
                                self.testbench_only_fns
                                    .borrow_mut()
                                    .insert(current, name.to_string());
                            }
                        }
                        if runtime
                            && (random || file)
                            && !self.in_testbench.get()
                            && !self.in_fn_body.get()
                        {
                            self.error_with_help(
                                codes::INVALID_METHOD_CALL,
                                segment.span,
                                format!("`{name}` is only available in a testbench"),
                                if file {
                                    "a hardware signal reads a file only where it is declared: \
                                     `let rom: T = read<T>(\"file\");`"
                                        .to_string()
                                } else {
                                    "hardware has no random source; drive the value from a \
                                     `#[test]` entity"
                                        .to_string()
                                },
                            );
                        }
                    }
                }
                // A method callee is a `Field` node, but its name is a method,
                // not a field — check the receiver and let `check_method_exists`
                // judge the name, so one mistake yields one diagnostic.
                let default = args.is_empty()
                    && consteval::Source::new(&self.declarations)
                        .default_target(callee, type_args)
                        .is_some();
                let alias_default = default
                    && matches!(callee.as_ref(), Expr::Path(path)
                        if self.resolved.resolved(path.span)
                            .is_some_and(|id| self.resolved.kind_of(id) == Some(DefKind::TypeAlias)));
                match callee.as_ref() {
                    Expr::Field { base, field, .. } => {
                        self.check_expr(base, sym);
                        if self.reads_change(base, field, sym) {
                            self.change_reads.insert(*span, ());
                            self.report_variable_edge(
                                base,
                                &format!("`.{}()`", field.text),
                                field.span,
                            );
                        }
                        // `f.ping()` with `ping` from two traits: lowering
                        // took whichever impl came last (#192). As in rustc,
                        // the call must name its trait.
                        let receiver = self.type_of(base, sym);
                        if let Some(owner) = self.receiver_method_head(base, &receiver) {
                            let mut seen = HashSet::new();
                            let traits: Vec<_> = self
                                .method_trait_ids(owner, &field.text)
                                .filter(|id| seen.insert(*id))
                                .collect();
                            if traits.len() > 1 {
                                let mut names: Vec<_> = traits
                                    .into_iter()
                                    .filter_map(|id| self.resolved.qualified_name(id))
                                    .map(|name| format!("`{name}::{}(..)`", field.text))
                                    .collect();
                                names.sort_unstable();
                                self.error_with_help(
                                    codes::UNKNOWN_NAME,
                                    field.span,
                                    format!(
                                        "`{}` is defined by more than one trait for `{}`",
                                        field.text,
                                        self.method_owner_name(Some(owner))
                                    ),
                                    format!("name the trait: {}", names.join(" or ")),
                                );
                            }
                        }
                    }
                    // A bare path in callee position is checked by
                    // `check_known_call` below. Treating it as an ordinary
                    // value here would double-report unknown functions and
                    // reject runtime/compiler-provided primitives that have
                    // no source declaration.
                    Expr::Path(_) => {}
                    // A sized or ranged type constructor (`unsigned<8>(x)`,
                    // `unsigned<2..0>(x)`) names a type in `base`, not a value;
                    // `check_known_call` validates the constructor family, so
                    // check only the width/range index expression here.
                    Expr::Index { base, index, .. } if matches!(base.as_ref(), Expr::Path(_)) => {
                        // `[integer; 2](x)`: a sized constructor is a packed
                        // family's; an array of scalars or structs has none,
                        // and the call did not lower (#223).
                        if let Expr::Path(path) = base.as_ref() {
                            let kernel = self.names_kernel_scalar(path)
                                || matches!(self.path_ty(path), Ty::Named(id, _)
                                    if self.resolved.lang_of(id) == Some("bool"));
                            let record = self
                                .resolved
                                .resolved(path.span)
                                .and_then(|owner| self.declarations.structure(owner))
                                .is_some_and(|structure| !structure.fields.is_empty());
                            // `[Bit; 4](x)`: an array of an enum has no
                            // constructor either (#324), unless a `From` makes
                            // one: `[Logic; 4](u)` (`check_array_conversion`).
                            let enumeration = self.is_enum_ty(&self.path_ty(path));
                            if !default
                                && (kernel || record || enumeration)
                                && !self.check_array_conversion(callee, args, sym)
                            {
                                let help =
                                    "slice the array (`x[0..1]`) or build one from its elements \
                                     (`[x[0], x[1]]`)"
                                        .to_string();
                                self.error_with_help(
                                    codes::TYPE_MISMATCH,
                                    expr_span(callee),
                                    format!(
                                        "`[{}; {}]` is an array, not a vector family, and has no constructor",
                                        crate::syntax::pretty::expr_string(base),
                                        crate::syntax::pretty::expr_string(index)
                                    ),
                                    help,
                                );
                            }
                        }
                        match index.as_ref() {
                            Expr::Range { lo, hi, .. } => {
                                self.check_index_value(lo, sym, "range bound");
                                self.check_index_value(hi, sym, "range bound");
                            }
                            Expr::PartialRange { lo, hi, .. } => {
                                if let Some(lo) = lo {
                                    self.check_index_value(lo, sym, "range bound");
                                }
                                if let Some(hi) = hi {
                                    self.check_index_value(hi, sym, "range bound");
                                }
                            }
                            _ => {}
                        }
                        self.check_expr(index, sym);
                    }
                    // `(integer, integer)(1, 2)` and `([unsigned<8>; 2])([..])`
                    // name no conversion: `T(x)` is for a named type. Typed
                    // as an error, they passed silently and did not lower
                    // (#180).
                    Expr::Tuple { .. } if !default => self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(callee),
                        "a tuple type cannot be called: write the tuple itself, `(a, b)`"
                            .to_string(),
                    ),
                    Expr::Index { base, .. }
                        if !default && matches!(base.as_ref(), Expr::Index { .. }) =>
                    {
                        self.error(
                            codes::TYPE_MISMATCH,
                            expr_span(callee),
                            "an array type cannot be called: write the array itself, `[a, b]`"
                                .to_string(),
                        )
                    }
                    Expr::Tuple { .. } | Expr::Index { .. } if default => {}
                    // `[Logic](u)`: the array as long as `u`.
                    Expr::Array { .. } if self.array_conversion(callee, args, sym).is_some() => {
                        if !self.check_array_conversion(callee, args, sym) {
                            self.error_with_help(
                                codes::TYPE_MISMATCH,
                                expr_span(callee),
                                format!(
                                    "`{}` is an array, not a vector family, and has no constructor",
                                    crate::syntax::pretty::expr_string(callee)
                                ),
                                "write the array itself, `[a, b]`".to_string(),
                            );
                        }
                    }
                    _ => self.check_expr(callee, sym),
                }
                for a in args {
                    self.check_expr(a, sym);
                    // A macro (`print!`) takes a value as it is; a call's
                    // parameter, where known, decides below.
                    if !*bang {
                        self.type_literals(&Ty::Error, a, LiteralSite::Unknown, sym);
                    }
                }
                // A kernel conversion's argument is typed too: `real(x)` and
                // `signed<16>(x)` dispatch to `impl From<S> for T` by `x`'s type.
                let kernel =
                    matches!(callee.as_ref(), Expr::Path(path) if self.names_kernel_scalar(path));
                if kernel || matches!(callee.as_ref(), Expr::Index { .. }) {
                    for a in args {
                        self.type_of(a, sym);
                        // `natural(x)` and `real(x)` convert an `integer`.
                        if kernel {
                            self.type_literals(&Ty::Integer, a, LiteralSite::Typed, sym);
                        }
                    }
                }
                if *bang {
                    self.check_format_arity(callee, args, sym);
                } else if matches!(callee.as_ref(), Expr::Field { .. }) {
                    self.check_method_call(callee, args, sym);
                } else if !alias_default
                    && matches!(callee.as_ref(), Expr::Path(path) if path.segments.len() > 1)
                {
                    self.check_associated_call(callee, qualifier.as_deref(), args, sym);
                }
                // Reset assertion is normally level-sensitive inside the
                // design clock's event block. Edge-detecting a conventionally
                // named reset creates an accidental second clock domain.
                if let Expr::Field { base, field, .. } = callee.as_ref() {
                    let reset_name = path_string(base).is_some_and(|name| {
                        let leaf = name.rsplit('.').next().unwrap_or(&name);
                        leaf.eq_ignore_ascii_case("rst")
                            || leaf.eq_ignore_ascii_case("reset")
                            || leaf.ends_with("_rst")
                            || leaf.ends_with("_reset")
                    });
                    if reset_name && self.change_reads.contains_key(span) {
                        self.sink.emit(
                            Diagnostic::warning(format!(
                                "reset signal is edge-detected with `.{}`",
                                field.text
                            ))
                            .with_code(codes::SUSPICIOUS_RESET)
                            .at(*span)
                            .help("test the reset level inside the design's clocked block instead"),
                        );
                    }
                }
                // A constant conversion argument must FIT the target
                // (spec 3.17/3.26): `unsigned<4>(300)` is a compile-time error,
                // like `let b: Byte = 300`. Dynamic values get simulation
                // range checks later (with the S3 reporting machinery).
                self.check_conversion_fit(callee, args, e);
                self.check_conversion_arity(callee, args);
                self.check_spelled_argument(callee, args, sym);
                self.check_joined_argument(callee, args, sym);
                self.check_applied_array_from(e, sym);
                self.check_conversion_route(callee, args, sym);
                self.check_composite_conversion(callee, args, sym);
                self.check_generic_bounds(callee, args, sym);
                // A `name!(..)` still here is a macro expansion already
                // reported (no matching form, or no such macro): it also
                // read as "unknown function `name`".
                let failed_macro = *bang
                    && matches!(callee.as_ref(), Expr::Path(path)
                        if !self.callee_is_declared(path));
                if !failed_macro && !alias_default {
                    self.check_call_arity(callee, args, sym);
                }
                if !alias_default {
                    self.check_runtime_call_contract(callee, type_args, args, *bang, sym);
                }
            }
            Expr::Construct {
                ty, args, spread, ..
            } => {
                // An explicitly typed literal is self-describing even when it
                // is nested inside another expression (`Packet { .. }.get()`).
                // Contextual checks cover name-less literals, but relying only
                // on those consumers let nested constructions bypass private
                // representation and field-shape validation.
                if let Some(ty) = ty {
                    let expected = self.ast_ty(ty);
                    if let Some(head) = self.type_key(ty) {
                        if self.struct_type_id(ty).is_some() {
                            self.check_struct_literal_for_head(&expected, &head, e, sym);
                        }
                    }
                }
                for c in args {
                    if let Some(v) = &c.value {
                        self.check_expr(v, sym);
                        self.type_literals(&Ty::Error, v, LiteralSite::Unknown, sym);
                    }
                }
                if let Some(base) = spread {
                    self.check_expr(base, sym);
                }
                // `{ .a = '1', .a = '0' }` silently kept one of them.
                let mut seen: HashSet<&str> = HashSet::new();
                for c in args {
                    let Some(f) = &c.field else { continue };
                    if !seen.insert(f.text.as_str()) {
                        self.error(
                            codes::DUPLICATE_ITEM,
                            f.span,
                            format!("field `{}` is given twice in this literal", f.text),
                        );
                    }
                }
            }
            Expr::Concat { parts, .. } => {
                for p in parts {
                    self.check_expr(p, sym);
                    self.type_literals(&Ty::Error, p, LiteralSite::Unknown, sym);
                }
            }
            Expr::Tuple { elems: parts, .. } => {
                for p in parts {
                    self.check_expr(p, sym);
                }
            }
            Expr::Array { elems, .. } => {
                for e in elems {
                    self.check_expr(e, sym);
                }
            }
            Expr::Repeat { value, count, .. } => {
                self.check_expr(value, sym);
                self.check_expr(count, sym);
            }
            Expr::SuffixLit {
                text, suffix, span, ..
            } => {
                // A fraction of an integer suffix is a value only when its
                // unit makes it whole (`1.5ns` is 1500000 fs); `1.5fs` has
                // none, and read as 0 in hardware (#612).
                let integer_input = self
                    .suffix_types
                    .get(&suffix.text)
                    .and_then(|contracts| match contracts.as_slice() {
                        [implementation] => Some(*implementation),
                        _ => None,
                    })
                    .is_some_and(|implementation| self.suffix_requires_integer(implementation));
                let time = self.time_literal(text, suffix, *span);
                let whole = match time {
                    Some(count) => count != TimeCount::Fraction,
                    None => {
                        !text.contains('.')
                            || !integer_input
                            || consteval::evaluate_value(e, &self.constant_environment(), None, 0)
                                .is_ok()
                    }
                };
                if !whole {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!(
                            "`{text}{}` is not a whole number of the unit `{}` counts in",
                            suffix.text, suffix.text
                        ),
                        "write it in a smaller unit (`1500fs` for `1.5ps`)".to_string(),
                    );
                }
                let problem = match time {
                    // Its number alone, or only once it is scaled.
                    Some(TimeCount::PastDelay) => match text.replace('_', "").parse::<u64>() {
                        Err(_) if !text.contains('.') => {
                            Some("does not fit the native 64-bit femtosecond timeline")
                        }
                        _ => Some("exceeds the native 64-bit femtosecond timeline"),
                    },
                    Some(TimeCount::PastTime) => Some("is longer than a `time` holds"),
                    _ => None,
                };
                if let Some(problem) = problem {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("`{text}{}` {problem}", suffix.text),
                        format!(
                            "the largest `time` is {}fs, about 9223 seconds; a literal that is the \
                             whole delay of `await` or `after` may be up to {}fs",
                            i64::MAX,
                            u64::MAX
                        ),
                    );
                }
                match self.suffix_types.get(&suffix.text).map(|v| v.as_slice()) {
                    Some([_]) => {} // one `impl Suffix` fn defines it
                    Some(tys) => {
                        let list = tys
                            .iter()
                            .map(|implementation| {
                                let ty = self.ast_ty(&implementation.target);
                                let name =
                                    self.ty_head(&ty).unwrap_or_else(|| self.ty_display(&ty));
                                format!("{name}::{}", suffix.text)
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        self.error(
                            codes::UNKNOWN_NAME,
                            *span,
                            format!("literal suffix `{}` is ambiguous: {list}", suffix.text),
                        );
                    }
                    None => {
                        self.error(
                            codes::UNKNOWN_NAME,
                            *span,
                            format!("unknown literal suffix `{}`", suffix.text),
                        );
                    }
                }
            }
            Expr::BitStrLit { base, digits, span } => {
                let target = match self.prefix_types.get(&base.to_string()).map(Vec::as_slice) {
                    Some([target]) => *target,
                    Some(targets) if targets.len() > 1 => {
                        let names = targets
                            .iter()
                            .map(|target| self.ty_display(&self.ast_ty(target)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!("bit-string prefix `{base}` is ambiguous: {names}"),
                        );
                        return;
                    }
                    _ => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            *span,
                            format!(
                                "unknown bit-string prefix `{base}` — no `impl Prefix` declares it"
                            ),
                        );
                        return;
                    }
                };
                // Evaluation is a compiler intrinsic until const string ops
                // exist, so only the known radix prefixes carry an alphabet.
                // The alphabet follows from the radix rather than being listed
                // again: a digit is well-formed exactly when `to_digit`
                // accepts it there.
                if !crate::syntax::is_radix_prefix(*base) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("bit-string prefix `{base}` has no compiler evaluation yet"),
                    );
                    return;
                }
                let radix = crate::syntax::radix_of(*base);
                // `_` separates digits (`x"AB_CD"`) as it does in `0xAB_CD`;
                // a literal of nothing but separators is still empty.
                let significant: String = crate::syntax::radix_digits(digits).collect();
                let ok = !significant.is_empty() && significant.chars().all(|c| c.is_digit(radix));
                let kind = if radix == 16 { "hex" } else { "octal" };
                if !ok {
                    self.error(
                        codes::TYPE_MISMATCH,
                        *span,
                        format!("invalid {kind} bit-string literal `{base}\"{digits}\"`"),
                    );
                    return;
                }
                if self.radix_literal_type(*base, digits) == Ty::Error
                    && self.ast_ty(target) != Ty::Error
                {
                    self.sink.emit(Diagnostic::error(format!(
                        "bit-string prefix `{base}` target cannot represent this literal's width and element shape"
                    )).with_code(codes::TYPE_MISMATCH).at(*span)
                        .label(type_span(target), "prefix result type declared here"));
                }
            }
            Expr::Path(path) => {
                if path.is_boolean_literal() && self.resolved.resolved(path.span).is_none() {
                    return; // Resolution already diagnosed the missing provider/variant.
                }
                let local = path
                    .segments
                    .first()
                    .is_some_and(|name| path.segments.len() == 1 && sym.contains_key(&name.text));
                let kind = (self.resolved.resolved(path.span).filter(|_| !local))
                    .and_then(|id| self.resolved.kind_of(id));
                let (what, help) = match kind {
                    Some(DefKind::Fn) => ("a function", "call it: `f(..)`"),
                    Some(DefKind::Entity) => ("an entity", "`let` an instance, and read a port"),
                    Some(DefKind::Trait) => ("a trait", "name a value whose type implements it"),
                    Some(DefKind::Struct | DefKind::Enum | DefKind::TypeAlias) => {
                        ("a type", "write a value of it, or `T::default()`")
                    }
                    Some(DefKind::Builtin) if self.names_kernel_scalar(path) => {
                        ("a type", "write a value of it, or `T::default()`")
                    }
                    _ => ("", ""),
                };
                if !what.is_empty() {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        path.span,
                        format!(
                            "`{}` is {what}, not a value",
                            crate::syntax::pretty::expr_string(e)
                        ),
                        help.to_string(),
                    );
                    return;
                }
                // Enum variants may be used unqualified (`return Equal;`).
                // Resolution intentionally leaves those to type context, so
                // they are known values even without a span -> DefId entry.
                let unqualified_variant = || {
                    path.segments.first().is_some_and(|name| {
                        path.segments.len() == 1
                            && self.enum_values.owners().any(|owner| {
                                self.enum_member_names(owner).is_some_and(|mut variants| {
                                    variants.any(|variant| variant == name.text)
                                })
                            })
                    })
                };
                if !local
                    && self.resolved.resolved(path.span).is_none()
                    && self.declarations.enum_owner(path).is_none()
                    && !unqualified_variant()
                {
                    self.error(
                        codes::UNKNOWN_NAME,
                        path.span,
                        format!(
                            "unknown value `{}`",
                            path.segments
                                .iter()
                                .map(|segment| segment.text.as_str())
                                .collect::<Vec<_>>()
                                .join("::")
                        ),
                    );
                }
            }
            Expr::Int { .. } => {
                self.type_literals(&Ty::Integer, e, LiteralSite::Default, sym);
            }
            Expr::CharLit { .. } | Expr::StrLit { .. } => {}
        }
    }

    /// Record that a function calls another one, or does in the instantiation of it
    /// that is being checked.
    fn record_callee(&self, function: DefId, callee: DefId) {
        let table = match self.expr_types.borrow().instantiating() {
            true => &self.instantiated_callees,
            false => &self.fn_callees,
        };
        let mut table = table.borrow_mut();
        let callees = table.entry(function).or_default();
        if !callees.contains(&callee) {
            callees.push(callee);
        }
    }

    /// Whether `function` itself calls an `extern "runtime"` function.
    fn asks_simulator(&self, function: DefId) -> bool {
        [&self.fn_callees, &self.instantiated_callees]
            .iter()
            .any(|callees| {
                (callees.borrow().get(&function).into_iter().flatten())
                    .any(|id| self.runtime_fns.contains(id))
            })
    }

    /// Report each call from hardware to a function that reaches, through
    /// any chain of calls, an operation only a testbench can run. It used to
    /// fail in lowering, with no word of which call was at fault.
    pub(super) fn check_hardware_fn_calls(&mut self) {
        let calls = std::mem::take(&mut *self.hardware_fn_calls.borrow_mut());
        for (id, span, name, initializer) in calls {
            let mut seen = HashSet::new();
            let mut stack = vec![id];
            let mut found = None;
            while let Some(next) = stack.pop() {
                if !seen.insert(next) {
                    continue;
                }
                if initializer && !self.asks_simulator(next) {
                    // Elaboration runs what the function does.
                } else if let Some(operation) = self.testbench_only_fns.borrow().get(&next) {
                    found = Some(operation.clone());
                    break;
                }
                for callees in [&self.fn_callees, &self.instantiated_callees] {
                    stack.extend(callees.borrow().get(&next).into_iter().flatten());
                }
            }
            if let Some(operation) = found {
                self.error_with_help(
                    codes::INVALID_METHOD_CALL,
                    span,
                    format!("`{name}` reaches `{operation}`, which only a testbench can run"),
                    format!(
                        "call `{name}` from a `#[test]` entity, or keep `{operation}` out of it"
                    ),
                );
            }
        }
    }

    /// Remember a literal written as the delay of `await` or `after`: it may
    /// take all 64 bits of the timeline, which a `time` is half of.
    pub(super) fn note_delay(&mut self, delay: &Expr) {
        if let Expr::SuffixLit { text, suffix, span } = delay {
            // One in parentheses has them in its span.
            if (span.end - span.start) as usize == text.len() + suffix.text.len() {
                self.time_limits.insert(*span, u64::MAX.into());
            }
        }
    }

    /// What the literal `text` counts, where `suffix` makes it a `time`.
    fn time_literal(&self, text: &str, suffix: &Ident, span: Span) -> Option<TimeCount> {
        let [implementation] = self.suffix_types.get(&suffix.text)?.as_slice() else {
            return None;
        };
        let target = self
            .declarations
            .scalar_type_id(&implementation.target)
            .filter(|target| Some(*target) == self.resolved.lang("time"))?;
        let function = implementation.items.iter().find_map(|item| match item {
            ImplItem::Fn(function) if function.name.text == "suffix" => Some(function),
            _ => None,
        })?;
        let source = consteval::Source::new(&self.declarations).on_timeline();
        let limit = self.time_limits.get(&span).copied();
        let past = limit.unwrap_or(i64::MAX.into());
        let count = |text: &str| {
            let at = function.name.span;
            match consteval::evaluate_suffix(text, function, implementation, &source, at) {
                Ok(consteval::Value::Record { owner, fields }) if owner == target => {
                    match fields.as_ref() {
                        [consteval::Value::Integer(count)] if *count > past => {
                            Some(TimeCount::PastTime)
                        }
                        _ => Some(TimeCount::Fits),
                    }
                }
                Ok(_) => Some(TimeCount::Fits),
                Err(_) => None,
            }
        };
        Some(match (count(text), text.split_once('.')) {
            (Some(count), _) => count,
            (None, None) => TimeCount::PastDelay,
            // Too long, unless its fraction alone is not whole.
            (None, Some((_, fraction))) => match count(&format!("0.{fraction}")) {
                Some(_) => TimeCount::PastDelay,
                None => TimeCount::Fraction,
            },
        })
    }

    /// Read the input domain from the selected declaration, not a second suffix registry.
    fn suffix_requires_integer(&self, implementation: &ImplDecl) -> bool {
        let Some(contract) = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            // std's `Suffix` resolves to the builtin fallback; its role names
            // the declared core trait (#612).
            .map(|id| self.resolved.canonical_lang_item(id))
            .and_then(|id| self.declarations.trait_decl(id))
        else {
            return false;
        };
        let Some(input) = contract
            .params
            .params
            .get(1)
            .and_then(|parameter| self.resolved.declared(parameter.name.span))
        else {
            return false;
        };
        let Ok(arguments) = self
            .declarations
            .arguments(&contract.params, &implementation.trait_args)
        else {
            return false;
        };
        arguments
            .type_argument(input)
            .is_some_and(|ty| matches!(self.ast_ty(ty), Ty::Integer))
    }
}

impl Checker<'_> {
    /// `v[..4]`: an omitted bound is the object's `'left` or `'right`, and
    /// the slice keeps the object's own order, so `v[..]` is `v`. On a
    /// packed vector declared ascending (a width: `unsigned<8>` is `0..7`)
    /// that is written high to low, as significance runs: `v[..4]` is bits
    /// 4 down to 0. Read in written order it came out bit-reversed (#496).
    /// An unpacked array keeps its declared element order.
    /// A slice chain's constants (`arr[LO..HI][OOB]`, named or folded) and
    /// whether its sliced array is a packed vector, for
    /// [`super::flatten_slice_chains`] (#695, #714).
    fn record_slice_chain(&mut self, base: &Expr, index: &Expr, sym: &HashMap<String, Ty>) {
        let Expr::Index {
            base: array,
            index: range,
            ..
        } = base
        else {
            return;
        };
        let Expr::Range { lo, hi, span } = range.as_ref() else {
            return;
        };
        if matches!(
            self.type_of(array, sym),
            Ty::Array {
                family: Some(_),
                ..
            }
        ) {
            self.packed_slices.insert(*span, ());
        }
        let mut parts = vec![lo.as_ref(), hi.as_ref()];
        match index {
            Expr::Range { lo, hi, .. } => parts.extend([lo.as_ref(), hi.as_ref()]),
            single => parts.push(single),
        }
        for part in parts {
            if let Some(value) = self.constant_value(part) {
                self.slice_constants.insert(expr_span(part), value);
            }
        }
    }

    fn record_partial_range(&mut self, base: &Expr, index: &Expr, sym: &HashMap<String, Ty>) {
        let Expr::PartialRange { lo, hi, span } = index else {
            return;
        };
        let Ty::Array {
            family, len, low, ..
        } = self.type_of(base, sym)
        else {
            return;
        };
        if len == 0 {
            return;
        }
        // A named object's declared labels give its direction; a type does
        // not record one, so an element (`v[i][..4]`) is left to lowering,
        // which reads the element's declared range.
        // ponytail: an ascending element's partial slice keeps the written
        // reading; record element labels if that matters.
        let (left, right) = match self.declared_array_labels(base) {
            Some(labels) => labels,
            None if family.is_none() && matches!(base, Expr::Path(_)) => {
                let Some(right) = low.checked_add(i64::from(len) - 1) else {
                    return;
                };
                (low, right)
            }
            None => return,
        };
        let bound = |given: &Option<Box<Expr>>, default: i64| match given {
            Some(given) => self.constant_value(given),
            None => Some(default),
        };
        let (Some(a), Some(b)) = (bound(lo, left), bound(hi, right)) else {
            return;
        };
        let range = if family.is_some() && left < right {
            (b, a)
        } else {
            (a, b)
        };
        self.partial_ranges.insert(*span, range);
    }
}
