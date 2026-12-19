//! Operators and comparisons: operand domains, overload acceptance, and
//! assignability.

use super::*;

impl<'a> Checker<'a> {
    /// `sig == 600` with `sig: unsigned<8>`: the comparison masks both sides to the
    /// operand width, so the literal silently becomes 88 and the guard fires on
    /// the wrong value. The masking is right for a *wrapped* expression
    /// (`q == 0 - 3` really is 253), so reject the un-representable literal
    /// instead (spec 3.17/3.26).
    pub(super) fn check_comparison_fit(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        // A named constant or constant expression is a constant here too, as
        // the assignment and argument checks read it (#656).
        let constant = |this: &Self, e: &Expr| {
            this.constant_value(e)
                .map(i128::from)
                .or_else(|| Self::fit_literal(e))
        };
        for (operand, lit) in [(lhs, rhs), (rhs, lhs)] {
            // Only flag a bare constant against a sized runtime operand.
            if constant(self, operand).is_some() {
                continue;
            }
            let Some(v) = constant(self, lit) else {
                continue;
            };
            if let Ty::Array {
                len,
                family: Some(_),
                ..
            } = self.type_of(operand, sym)
            {
                self.check_fits_width(v, len, expr_span(lit));
            }
        }
    }

    /// Whether two expressions can inhabit one value domain without an
    /// explicit conversion. This is symmetric because contextual literals may
    /// take the other side's type, and integer/real choose the real domain.
    pub(super) fn value_expressions_compatible(
        &self,
        left: &Expr,
        right: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let left_ty = self.type_of(left, sym);
        let right_ty = self.type_of(right, sym);
        if matches!(left_ty, Ty::Error) || matches!(right_ty, Ty::Error) {
            return true;
        }
        if compatible(&left_ty, &right_ty) || compatible(&right_ty, &left_ty) {
            return true;
        }
        if matches!(
            (&left_ty, &right_ty),
            (Ty::Integer, Ty::Real) | (Ty::Real, Ty::Integer)
        ) {
            return true;
        }
        self.assignable(&right_ty, left, sym) || self.assignable(&left_ty, right, sym)
    }

    /// The first of `values` that carries a domain of its own, which the
    /// contextual literals beside it then adopt.
    pub(super) fn value_domain_anchor<'b>(
        &self,
        values: &[&'b Expr],
        sym: &HashMap<String, Ty>,
    ) -> Option<&'b Expr> {
        values
            .iter()
            .copied()
            .find(|value| {
                !Self::is_contextual_literal(value)
                    && !matches!(self.type_of(value, sym), Ty::Error)
            })
            .or_else(|| values.first().copied())
    }

    /// Whether every value shares one domain, so a comparison or match over them
    /// is meaningful.
    pub(super) fn values_share_domain(&self, values: &[&Expr], sym: &HashMap<String, Ty>) -> bool {
        let Some(anchor) = self.value_domain_anchor(values, sym) else {
            return false;
        };
        values
            .iter()
            .all(|value| self.value_expressions_compatible(anchor, value, sym))
    }

    /// Infer the value domain selected by conditional arms rather than simply
    /// copying the first arm. In particular, integer/real joins are real and
    /// contextual literals take the concrete arm's type.
    pub(super) fn joined_value_type(&self, values: &[&Expr], sym: &HashMap<String, Ty>) -> Ty {
        if !self.values_share_domain(values, sym) {
            return Ty::Error;
        }
        let types: Vec<Ty> = values
            .iter()
            .map(|value| self.type_of(value, sym))
            .collect();
        if types.iter().any(|ty| matches!(ty, Ty::Real))
            && types.iter().all(|ty| matches!(ty, Ty::Integer | Ty::Real))
        {
            return Ty::Real;
        }
        self.value_domain_anchor(values, sym)
            .map(|value| self.type_of(value, sym))
            .unwrap_or(Ty::Error)
    }

    /// Comparisons may inspect two differently constrained arrays without
    /// assigning either into the other. Their element domains must agree, but
    /// unequal lengths are meaningful (`"abc" == "abcd"` is simply false)
    /// and must not be treated as an assignment-width error.
    pub(super) fn comparison_domains_compatible(
        &self,
        left: &Expr,
        right: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        if self.value_expressions_compatible(left, right, sym) {
            return true;
        }
        match (self.type_of(left, sym), self.type_of(right, sym)) {
            (Ty::Array { elem: left, .. }, Ty::Array { elem: right, .. }) => {
                compatible(&left, &right) || compatible(&right, &left)
            }
            _ => false,
        }
    }

    /// Find the output of the operator overload selected by these operands.
    /// `Self` is the impl owner, not a wildcard: it only matches the owner's
    /// type. A contextual literal may also take that type at the call site.
    /// An operator's operand type as a signature key: its type key, or for a
    /// tuple its written form, `(integer, integer)`, which no other type
    /// spells. A tuple had no key, so `impl Add<(integer, integer)> for
    /// Point` matched no right operand (#639).
    pub(super) fn operand_key(&self, ty: &Type) -> Option<String> {
        self.type_key(ty).or_else(|| match ty {
            Type::Tuple { .. } => self.tuple_key(&self.ast_ty(ty)),
            _ => None,
        })
    }

    /// The key of a tuple type, as [`Self::operand_key`] records it.
    pub(super) fn tuple_key(&self, ty: &Ty) -> Option<String> {
        matches!(ty, Ty::Tuple(_)).then(|| self.ty_display(ty))
    }

    pub(super) fn operator_output(
        &self,
        symbol: &str,
        left: &Ty,
        right: &Ty,
        coerces_to_owner: bool,
    ) -> Option<Option<OperatorOutput>> {
        let owner = self.ty_head(left)?;
        // A literal that coerces to the owner is the owner's, whatever its
        // own type: text (`[Char; 4]`) has no head, and `u and "1100"` found
        // no operator where `u + "0001"` and `u and 12` did.
        let input = self
            .ty_head(right)
            .or_else(|| self.tuple_key(right))
            .or_else(|| coerces_to_owner.then(|| owner.clone()))?;
        self.operator_sigs
            .get(&(symbol.to_string(), owner.clone()))
            .and_then(|signatures| {
                signatures.iter().find(|(declared, _)| {
                    declared.as_deref() == Some(input.as_str())
                        || declared
                            .as_deref()
                            .and_then(|declared| self.param_argument(left, declared))
                            .is_some_and(|argument| {
                                self.ty_head(&argument).as_deref() == Some(input.as_str())
                            })
                        || (declared.as_deref() == Some("Self") && input == owner)
                        || (coerces_to_owner
                            && (declared.as_deref() == Some("Self")
                                || declared.as_deref() == Some(owner.as_str())))
                })
            })
            .map(|(_, output)| output.clone())
            .or_else(|| {
                // A nominal array newtype inherits a blanket array
                // operator from its element. Keep this fallback separate from
                // ordinary impl ownership: an unrelated overload for the same
                // owner must not make every right-hand type match.
                let same_domain = input == owner || coerces_to_owner;
                let element = self.array_elements.get(&owner)?;
                let requirement = self.blanket_array_impls.get(symbol)?;
                (same_domain
                    && self
                        .trait_impls
                        .get(requirement)
                        .is_some_and(|types| types.contains(element)))
                .then_some(Some((owner, None)))
            })
    }

    /// The result an operator impl declares, when it is more than its head:
    /// `unsigned<3>` or an alias of one keeps its width, where the head alone
    /// fell back to an operand's type (#143, #144). `Self` is the owner; an
    /// unsized family (`-> unsigned`) says nothing more than its head.
    pub(super) fn declared_operator_output(
        &self,
        written: Option<&Type>,
        owner: &Ty,
    ) -> Option<Ty> {
        let ty = self.ast_ty_for_owner(written?, owner);
        (!matches!(ty, Ty::Error | Ty::Array { len: 0, .. })).then_some(ty)
    }

    /// Whether an operator impl accepts these operand types.
    pub(super) fn operator_accepts(
        &self,
        symbol: &str,
        left: &Ty,
        right: &Ty,
        coerces_to_owner: bool,
    ) -> bool {
        self.operator_output(symbol, left, right, coerces_to_owner)
            .is_some()
    }

    /// As [`Self::operator_accepts`], but allowing the right operand to be a
    /// contextual literal that adopts the left's type.
    /// Whether `left op right` mixes `real` with a number that converts to it
    /// (`impl From<T> for real`, as std declares for every numeric family):
    /// both operands then promote to `real`, the top of the numeric ladder.
    pub(super) fn promotes_to_real(&self, left: &Ty, right: &Ty) -> bool {
        let converts = |ty: &Ty| match ty {
            Ty::Real | Ty::Integer => true,
            _ => self
                .type_kind_name(&Ty::Real)
                .zip(self.type_kind_name(ty))
                .is_some_and(|key| self.conversion_sigs.contains(&key)),
        };
        (matches!(left, Ty::Real) && converts(right))
            || (matches!(right, Ty::Real) && converts(left))
    }

    /// The type a mixed numeric operation promotes to (spec 3.17), below
    /// `real`: the higher rung of `unsigned/signed → ufixed/sfixed → float`,
    /// in a format that holds every value of both operands (the larger
    /// integer and fraction parts; a `signed` result gives an `unsigned`
    /// operand one more bit). An `integer` beside a fixed or float format
    /// takes that format. `None` when the operands already share a type, or
    /// are not two such numbers.
    pub(super) fn numeric_promotion(&self, left: &Ty, right: &Ty) -> Option<Ty> {
        // (rung, signed, integer bits, fraction bits) of a sized family.
        let shape = |ty: &Ty| -> Option<(u8, bool, i64, i64, String, Ty)> {
            let Ty::Array {
                elem,
                len,
                family: Some(family),
                low,
            } = ty
            else {
                return None;
            };
            if *len == 0 {
                return None;
            }
            let (rung, signed) = match self.key_leaf(family) {
                "unsigned" => (1, false),
                "signed" => (1, true),
                "ufixed" => (2, false),
                "sfixed" => (2, true),
                "float" => (3, true),
                _ => return None,
            };
            let fraction = (-*low).max(0);
            Some((
                rung,
                signed,
                i64::from(*len) - fraction,
                fraction,
                family.clone(),
                elem.as_ref().clone(),
            ))
        };
        // An integer beside a fixed or float format takes it, by value.
        match (left, right) {
            (Ty::Integer, other) | (other, Ty::Integer) => {
                return shape(other)
                    .filter(|(rung, ..)| *rung >= 2)
                    .map(|_| other.clone());
            }
            _ => {}
        }
        let (a, b) = (shape(left)?, shape(right)?);
        if left == right {
            return None;
        }
        let sibling = |family: &str, leaf: &str| match family.rsplit_once("::") {
            Some((module, _)) => format!("{module}::{leaf}"),
            None => leaf.to_string(),
        };
        let elem = a.5.clone();
        if a.0 == 3 || b.0 == 3 {
            // Float: the wider exponent and mantissa of the float operands.
            let floats = [&a, &b].into_iter().filter(|shape| shape.0 == 3);
            let (exponent, mantissa) =
                floats.fold((0, 0), |(e, m), shape| (e.max(shape.2 - 1), m.max(shape.3)));
            let family = if a.0 == 3 { a.4.clone() } else { b.4.clone() };
            return Some(Ty::Array {
                elem: Box::new(elem),
                len: u32::try_from(exponent + mantissa + 1).ok()?,
                family: Some(family),
                low: -mantissa,
            });
        }
        let signed = a.1 || b.1;
        let integer =
            |shape: &(u8, bool, i64, i64, String, Ty)| shape.2 + i64::from(signed && !shape.1);
        let integer_bits = integer(&a).max(integer(&b));
        let fraction = a.3.max(b.3);
        let rung = a.0.max(b.0);
        let leaf = match (rung, signed) {
            (1, false) => "unsigned",
            (1, true) => "signed",
            (_, false) => "ufixed",
            (_, true) => "sfixed",
        };
        let base = if a.0 == rung { &a.4 } else { &b.4 };
        Some(Ty::Array {
            elem: Box::new(elem),
            len: u32::try_from(integer_bits + fraction).ok()?,
            family: Some(sibling(base, leaf)),
            low: -fraction,
        })
    }

    pub(super) fn operator_accepts_expr(
        &self,
        symbol: &str,
        left: &Ty,
        right: &Ty,
        rhs: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        if matches!(symbol, "+" | "-" | "*" | "/" | "%" | "<" | "==")
            && (self.promotes_to_real(left, right) || self.numeric_promotion(left, right).is_some())
        {
            return true;
        }
        let contextual_rhs = Self::is_contextual_literal(rhs) && self.assignable(left, rhs, sym);
        let numeric_kernel_coercion = matches!(
            (left, right),
            (
                Ty::Array {
                    family: Some(_),
                    ..
                },
                Ty::Integer
            )
        );
        self.operator_accepts(
            symbol,
            left,
            right,
            contextual_rhs || numeric_kernel_coercion,
        )
    }

    /// Check comparison operands, keeping the focused character and enum
    /// diagnostics rather than a generic mismatch.
    pub(super) fn check_comparison_operands(
        &mut self,
        op: &BinOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        // Keep the existing focused character/numeric error and enum/integer
        // suspicious-comparison warning as the sole diagnostics for those
        // deliberately recognized source forms.
        let char_numeric = [(lhs, rhs), (rhs, lhs)].iter().any(|(literal, other)| {
            matches!(literal, Expr::CharLit { .. })
                && matches!(
                    self.type_of(other, sym),
                    Ty::Array {
                        family: Some(_),
                        ..
                    } | Ty::Integer
                        | Ty::Real
                )
        });
        let enum_integer = [(lhs, rhs), (rhs, lhs)].iter().any(|(literal, other)| {
            matches!(literal, Expr::Int { text, .. } if !text.contains('.'))
                && self.enum_operand_name(&self.type_of(other, sym)).is_some()
        });
        // Equality against an enum discriminant is deliberately a lint (the
        // warning below points users to a variant). Ordering has no analogous
        // intrinsic meaning and must continue through normal `Ord` checking.
        let suspicious_enum_equality = enum_integer && matches!(op, BinOp::Eq | BinOp::Ne);
        if char_numeric || suspicious_enum_equality {
            return true;
        }
        // A generic comparison impl's bounds hold for the arguments the
        // operands carry, the same type on both sides or not (#403).
        if let Some((argument, bound)) = self.unmet_impl_bound(op, &self.type_of(lhs, sym)) {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                span,
                format!(
                    "cannot compare {} with `{}`: its type argument {} has no `{bound}`",
                    self.ty_display(&self.type_of(lhs, sym)),
                    crate::syntax::pretty::bin_op(op),
                    self.ty_display(&argument)
                ),
                format!(
                    "give {} an `{bound}` implementation",
                    self.ty_display(&argument)
                ),
            );
            return true;
        }
        // A plain array (`[integer; 2]`, `[Bit; 4]`) compares only for equality,
        // element by element (a struct element field by field, #290): it has
        // no ordering, as a vector family such as `unsigned<4>` does. `<`
        // passed, and failed to lower (#772).
        if let Ty::Array { family: None, .. } = self.type_of(lhs, sym) {
            if !matches!(op, BinOp::Eq | BinOp::Ne) {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    span,
                    format!(
                        "{} has no `{}`: a plain array has no ordering",
                        self.ty_display(&self.type_of(lhs, sym)),
                        crate::syntax::pretty::bin_op(op)
                    ),
                    "compare its elements, or use a vector family with an order \
                     (`unsigned<N>`, `signed<N>`)"
                        .to_string(),
                );
                return true;
            }
        }
        if self.comparison_domains_compatible(lhs, rhs, sym) {
            return false;
        }
        let left = self.type_of(lhs, sym);
        let right = self.type_of(rhs, sym);
        if self.operator_accepts_expr(comparison_symbol(op), &left, &right, rhs, sym) {
            let promoted = [lhs, rhs]
                .iter()
                .any(|operand| self.promotions.contains_key(&expr_span(operand)));
            return !promoted && self.check_defaulted_reverse_order(op, &left, &right, span);
        }
        self.error_with_help(
            codes::TYPE_MISMATCH,
            span,
            format!(
                "cannot compare {} and {} with `{}`",
                self.ty_display(&left),
                self.ty_display(&right),
                crate::syntax::pretty::bin_op(op)
            ),
            "convert one operand to the other's type, or implement `Eq<Input>`/`Ord<Input>`"
                .to_string(),
        );
        true
    }

    /// `a > b` / `a >= b` through an `Ord<Rhs>` impl that leaves `gt`/`ge`
    /// to their defaults, `rhs < self` / `rhs <= self`: right for a partial
    /// order (an IEEE NaN), but across types `Rhs` usually has no order
    /// against `Self`, and the comparison passed the checker and then had no
    /// form at all (#335). A vector `Self` falls back to the built-in
    /// comparison, and operands promoted up the numeric ladder (`sfixed >
    /// real`) compare as their promotion: neither needs anything.
    fn check_defaulted_reverse_order(
        &mut self,
        op: &BinOp,
        left: &Ty,
        right: &Ty,
        span: Span,
    ) -> bool {
        let method = match op {
            BinOp::Gt => "gt",
            BinOp::Ge => "ge",
            _ => return false,
        };
        let (Some(owner), Some(rhs)) = (self.ty_head(left), self.ty_head(right)) else {
            return false;
        };
        let nominal = self.structs.contains_key(&owner) || self.enum_variants.contains_key(&owner);
        if owner == rhs
            || !nominal
            || self
                .method_traits
                .contains_key(&(owner.clone(), method.to_string()))
            || self.operator_accepts("<", right, left, false)
            || self.promotes_to_real(left, right)
        {
            return false;
        }
        let leaf = |key: &str| key.rsplit("::").next().unwrap_or(key).to_string();
        self.error_with_help(
            codes::TYPE_MISMATCH,
            span,
            format!(
                "`{}` on `{}` and `{}` needs `{method}` in `impl Ord<{}> for {}`",
                crate::syntax::pretty::bin_op(op),
                self.ty_display(left),
                self.ty_display(right),
                leaf(&rhs),
                leaf(&owner),
            ),
            format!(
                "its default compares `rhs {} self`, and `{}` has no order against `{}`",
                if method == "gt" { "<" } else { "<=" },
                self.ty_display(right),
                self.ty_display(left),
            ),
        );
        true
    }

    /// Check the operands of a built-in arithmetic or shift operator.
    pub(super) fn check_intrinsic_binary_operands(
        &mut self,
        op: &BinOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
        sym: &HashMap<String, Ty>,
    ) {
        if !matches!(
            op,
            BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::Div
                | BinOp::Rem
                | BinOp::Shl
                | BinOp::Shr
        ) {
            return;
        }
        let left = self.type_of(lhs, sym);
        let right = self.type_of(rhs, sym);
        if matches!(left, Ty::Error) || matches!(right, Ty::Error) {
            return;
        }
        let symbol = crate::syntax::pretty::bin_op(op);
        if self.operator_accepts_expr(symbol, &left, &right, rhs, sym) {
            return;
        }
        // Nominal left operands are diagnosed by the trait-specific check
        // below, which can offer the exact impl spelling without duplicating
        // this intrinsic-domain diagnostic.
        if self.named_operand_name(lhs, sym).is_some() {
            return;
        }
        let packed = |ty: &Ty| {
            matches!(
                ty,
                Ty::Array {
                    family: Some(_),
                    ..
                }
            )
        };
        // `natural` mixes with itself and with a literal, which takes its
        // type; `integer`, `real` and vectors reach it only by conversion.
        if matches!(left, Ty::Natural) || matches!(right, Ty::Natural) {
            let natural = |ty: &Ty, operand: &Expr| {
                matches!(ty, Ty::Natural) || Self::is_contextual_literal(operand)
            };
            let shift_count = matches!(op, BinOp::Shl | BinOp::Shr)
                && matches!(left, Ty::Natural)
                && matches!(right, Ty::Integer);
            if !(natural(&left, lhs) && natural(&right, rhs) || shift_count) {
                let other = if matches!(left, Ty::Natural) {
                    &right
                } else {
                    &left
                };
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    span,
                    format!("`natural` and `{}` do not mix", self.ty_display(other)),
                    "convert one side: `natural(x)` or `integer(n)`".to_string(),
                );
            }
            return;
        }
        let valid = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                matches!(
                    (&left, &right),
                    (Ty::Integer, Ty::Integer)
                        | (Ty::Integer, Ty::Real)
                        | (Ty::Real, Ty::Integer)
                        | (Ty::Real, Ty::Real)
                ) || (matches!(left, Ty::Integer) && packed(&right))
                    || (packed(&left) && matches!(right, Ty::Integer))
            }
            BinOp::Shl | BinOp::Shr => {
                matches!((&left, &right), (Ty::Integer, Ty::Integer))
                    || (matches!(left, Ty::Integer) && packed(&right))
                    || (packed(&left) && matches!(right, Ty::Integer))
            }
            _ => true,
        };
        if !valid {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                span,
                format!(
                    "cannot apply `{symbol}` to {} and {}",
                    self.ty_display(&left),
                    self.ty_display(&right)
                ),
                format!(
                    "use numeric operands, convert explicitly, or implement `{}`",
                    crate::syntax::ast::operator_impl_form(symbol)
                ),
            );
        }
    }

    /// Whether `value` may be stored into `lhs` where a value is stored — a
    /// `let` initializer, an assignment, an argument, a returned value. A
    /// nominal vector family and a plain array over the same elements
    /// (`unsigned<8>`, `[Logic; 8]`) are different types there; an `impl Into`
    /// converts between them, and the site is recorded for lowering. A
    /// literal or constructor keeps reading through its target.
    /// Check a call to a generic constructor / static factory (such as
    /// `Some(v)`, `Ok(v)`, `Err(e)`) against the concrete type arguments of
    /// `lhs`: bind the return type's generic parameters from `lhs`, verify
    /// every argument with `site_assignable` (which also records `Into`
    /// conversions), and record `lhs` as the call's expression type (#841).
    fn check_generic_constructor_call(
        &mut self,
        lhs: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> Option<bool> {
        let Ty::Named(lhs_def, lhs_args) = lhs else {
            return None;
        };
        if lhs_args.is_empty() {
            return None;
        }
        let Expr::Call {
            callee,
            args,
            bang: false,
            ..
        } = value
        else {
            return None;
        };
        let Expr::Path(path) = callee.as_ref() else {
            return None;
        };
        let (declared_ret, params) = if let Some(function) = self.function_id(path) {
            let ret = self.fn_return_types.get(&function)?.as_ref()?.clone();
            let params = self.fn_param_types.get(&function)?.clone();
            (ret, params)
        } else {
            let method_name = &path.segments.last()?.text;
            let owner = self.associated_owner_key(path).or_else(|| {
                (path.segments.len() == 1)
                    .then(|| self.static_owners.get(method_name).cloned().flatten())
                    .flatten()
            })?;
            let key = (owner, method_name.clone());
            let ret = self.methods.get(&key)?.as_ref()?.clone();
            let params = self.static_method_params.get(&key)?.clone();
            (ret, params)
        };
        let Type::Generic {
            base,
            args: ret_args,
            ..
        } = &declared_ret
        else {
            return None;
        };
        if ret_args.len() != lhs_args.len() {
            return None;
        }
        let saved = self.type_bindings.replace(HashMap::new());
        let base_ty = self.ast_ty(base);
        self.type_bindings.replace(saved);
        if !matches!(base_ty, Ty::Named(def, _) if def == *lhs_def) {
            return None;
        }
        let mut bindings = HashMap::new();
        for (ret_arg, concrete) in ret_args.iter().zip(lhs_args.iter()) {
            if let Some(Type::Path(p)) = ret_arg.as_type() {
                if p.segments.len() == 1 {
                    bindings.insert(p.segments[0].text.clone(), concrete.clone());
                }
            }
        }
        if bindings.is_empty() {
            return None;
        }
        if params.len() != args.len() {
            return None;
        }
        let mut wanted = Vec::with_capacity(params.len());
        let saved = self.type_bindings.replace(bindings);
        for pty in &params {
            wanted.push(pty.as_ref().map(|t| self.ast_ty(t)));
        }
        self.type_bindings.replace(saved);
        for (arg, want) in args.iter().zip(wanted.iter()) {
            let Some(want) = want else { continue };
            if !matches!(want, Ty::Error) && !self.site_assignable(want, arg, sym) {
                return Some(false);
            }
        }
        self.expr_types
            .borrow_mut()
            .insert(expr_span(value), lhs.clone());
        Some(true)
    }

    pub(super) fn site_assignable(
        &mut self,
        lhs: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        if let Some(ok) = self.check_generic_constructor_call(lhs, value, sym) {
            return ok;
        }
        // A literal or constructor reads through its target, and typing it
        // alone here would record its standalone type for it.
        let contextual = matches!(
            value,
            Expr::StrLit { .. }
                | Expr::Array { .. }
                | Expr::Tuple { .. }
                | Expr::Construct { .. }
                | Expr::Concat { .. }
                | Expr::Int { .. }
                | Expr::CharLit { .. }
                | Expr::IfExpr { .. }
                | Expr::Match { .. }
        );
        if contextual {
            if self.assignable(lhs, value, sym) {
                return true;
            }
            // An array literal for a named type may convert into it
            // (`let m: Matrix<integer, 2, 2> = [[1, 2], [3, 4]];`).
            if !(matches!(value, Expr::Array { .. }) && matches!(lhs, Ty::Named(..))) {
                return false;
            }
        }
        let rhs = self.type_of(value, sym);
        let crosses = matches!(
            (lhs, &rhs),
            (
                Ty::Array { family: a, elem: ea, .. },
                Ty::Array { family: b, elem: eb, .. },
            ) if a.is_some() != b.is_some() && ea == eb
        );
        if !crosses && self.assignable(lhs, value, sym) {
            return true;
        }
        let same_length = match (lhs, &rhs) {
            (Ty::Array { len: a, .. }, Ty::Array { len: b, .. }) => a == b || *a == 0 || *b == 0,
            _ => true,
        };
        // The impl's declared types hold the conversion to its arguments: a
        // monomorphic `Into<Target<integer>> for Source<integer>` converts
        // only that pair, and a generic one over the same parameters on both
        // sides (`Into<Target<T>> for Source<T>`) only like arguments (#491).
        let arguments = |ty: &Ty| match ty {
            Ty::Named(_, arguments) => arguments.clone(),
            _ => Vec::new(),
        };
        let parameter = |id: crate::resolve::DefId| {
            self.resolved.kind_of(id) == Some(crate::resolve::DefKind::Param)
        };
        let fits = |(target, source, generic): &(Ty, Ty, bool)| {
            if *generic {
                // The impl's parameters bind from the source, and the target
                // must be what they then spell: `Into<Swapped<B, A>> for
                // Pair<A, B>` takes `Pair<integer, real>` to `Swapped<real,
                // integer>` only, and `Into<Target<integer>> for Source<T>`
                // to `Target<integer>` only. Arguments that differed on the
                // two sides let any target through (#779).
                let mut bindings = HashMap::new();
                unify(source, &rhs, true, &mut bindings, &parameter)
                    && unify(target, lhs, false, &mut bindings, &parameter)
            } else {
                // Only the type arguments are held: the keys already match,
                // and an array's declared length (`Into<[Logic]>`) is open.
                let agree = |declared: &Ty, actual: &Ty| {
                    let (declared, actual) = (arguments(declared), arguments(actual));
                    declared.is_empty()
                        || actual.is_empty()
                        || declared.len() == actual.len()
                            && declared.iter().zip(&actual).all(|(a, b)| compatible(a, b))
                };
                agree(target, lhs) && agree(source, &rhs)
            }
        };
        let keys = match (self.conversion_key(lhs), self.conversion_key(&rhs)) {
            (Some(target), Some(source)) if same_length => Some((target, source)),
            _ => None,
        }
        .filter(|keys| {
            self.into_sigs
                .get(keys)
                .is_some_and(|signatures| signatures.iter().any(fits))
        })
        // An array into an impl over any array (`Into<Vector<T, N>> for
        // [T; N]`), keyed `*[]`.
        .or_else(|| {
            if !matches!(rhs, Ty::Array { family: None, .. }) {
                return None;
            }
            let keys = (self.conversion_key(lhs)?, "*[]".to_string());
            self.into_sigs
                .get(&keys)
                .is_some_and(|signatures| signatures.iter().any(fits))
                .then_some(keys)
        })
        // An `Into` to the impl's own parameter (`impl<T> Into<T> for
        // Box<T>`) converts to whatever its parameter binds (#777).
        .or_else(|| {
            let source = self.conversion_key(&rhs)?;
            self.into_sigs
                .get(&("*".to_string(), source.clone()))
                .is_some_and(|signatures| signatures.iter().any(fits))
                .then(|| {
                    let target = self.conversion_key(lhs).unwrap_or_else(|| "*".to_string());
                    (target, source)
                })
        });
        let Some((target_key, source_key)) = keys else {
            return false;
        };
        self.conversions.insert(
            expr_span(value),
            Conversion {
                target: lhs.clone(),
                target_key,
                source_key,
            },
        );
        true
    }

    /// Whether `value` may be assigned to `lhs`. Widths are strict, but a
    /// contextual literal adopts the target's type.
    pub(super) fn assignable(&self, lhs: &Ty, value: &Expr, sym: &HashMap<String, Ty>) -> bool {
        // A `Vec<T>` takes what a runtime `[T]` does: `[]`, `[1, 2]`, a
        // slice, another `Vec<T>` (vec phase 2).
        if vec_element(lhs).is_some() {
            return self.assignable(&runtime_view(lhs), value, sym);
        }
        // A `String` takes fixed text (`[Char; N]`, a literal) or another
        // `String`; a `String` never becomes a `[Char; N]` (alloc proposal).
        if self.is_string(lhs) {
            let value_ty = self.type_of(value, sym);
            return self.is_string(&value_ty)
                || matches!(&value_ty, Ty::Array { elem, family: None, .. }
                    if matches!(elem.as_ref(), Ty::Char))
                || matches!(value_ty, Ty::Error);
        }
        // An unsized result (`slice_lo<W>(v) -> unsigned<W>`, `W` bound by
        // nothing else) takes the target's width, recorded for lowering to
        // bind `W` from (#564).
        if let (Expr::Call { span, .. }, Ty::Array { len: want, .. }) = (value, lhs) {
            if *want > 0 {
                if let Some(Ty::Array { len, .. }) = self.expr_types.borrow_mut().get_mut(span) {
                    if *len == 0 {
                        *len = *want;
                    }
                }
            }
        }
        match value {
            // A decimal literal is already `real`; narrowing it to integer or
            // packed bits requires an explicit conversion.
            Expr::Int { text, .. } if text.contains('.') => {
                matches!(lhs, Ty::Real | Ty::Error)
            }
            // An integer is a fixed-point format's word only at zero: `1`
            // stored 1/16 into `ufixed<8, 4>`. Storing stays explicit; the
            // constructor builds the value (`ufixed<8, 4>(1)`).
            Expr::Int { .. }
                if matches!(lhs, Ty::Array { family: Some(_), low, .. } if *low < 0)
                    && Self::const_literal(value) != Some(0) =>
            {
                false
            }
            // An integer literal also initialises `real` (`.re = 10` is 10.0)
            // and is contextual for packed numeric families.
            Expr::Int { .. } => {
                matches!(
                    lhs,
                    Ty::Array {
                        family: Some(_),
                        ..
                    } | Ty::Integer
                        | Ty::Natural
                        | Ty::Real
                        | Ty::Error
                )
            }
            Expr::CharLit { ch, .. } => {
                // A character literal reads through its context type (spec:
                // type kernel): builtin scalars, `Char`, or a user enum with
                // a matching character variant (e.g. ULogic's 'Z').
                if let Ty::Named(id, ..) = lhs {
                    return self.enum_has_char_variant(*id, *ch);
                }
                matches!(lhs, Ty::Char | Ty::Error)
            }
            // An if-expression is assignable if both branches are — so char
            // literals in the branches read through the target type
            // (`b: Bit = if c { '1' } else { '0' }`).
            Expr::IfExpr { then, els, .. } => {
                // The expression walk owns an incompatible-branch error. Once
                // it has done so, do not blame the enclosing assignment too.
                !self.value_expressions_compatible(then, els, sym)
                    || (self.assignable(lhs, then, sym) && self.assignable(lhs, els, sym))
            }
            // A match expression has the assignment context of its consumer
            // on every arm, just like an if-expression has it on both
            // branches. Looking only at `type_of` used the first arm and let a
            // later incompatible value be reinterpreted silently.
            Expr::Match { arms, .. } => {
                let values: Vec<&Expr> = arms.iter().filter_map(MatchArm::value_expr).collect();
                let common = self.values_share_domain(&values, sym);
                !values.is_empty()
                    && (!common || values.iter().all(|value| self.assignable(lhs, value, sym)))
            }
            // `[a, b, c]` fills an array target: length must match and every
            // element must be assignable to the element type (element literals
            // read through it, as in an initialiser).
            Expr::Array { elems, span } => match lhs {
                Ty::Array {
                    elem,
                    len,
                    family: None,
                    ..
                } => {
                    // An unconstrained `[T]` takes the literal's length.
                    let fits = (*len == 0 || elems.len() as u32 == *len)
                        && elems.iter().all(|e| self.assignable(elem, e, sym));
                    // Lowering stores the literal by its target's elements:
                    // `['1', a]` alone is an array of `Char`.
                    if fits && *len != 0 && matches!(elem.as_ref(), Ty::Named(..)) {
                        self.expr_types.borrow_mut().insert(*span, lhs.clone());
                    }
                    fits
                }
                Ty::Error => true,
                _ => false,
            },
            // `(a, b)` fills a tuple position by position, each element read
            // through its own target type (`('1', 3)` into `(Bit, unsigned<4>)`).
            Expr::Tuple { elems, .. } => match lhs {
                Ty::Tuple(types) => {
                    types.len() == elems.len()
                        && types
                            .iter()
                            .zip(elems)
                            .all(|(ty, elem)| self.assignable(ty, elem, sym))
                }
                Ty::Error => true,
                _ => false,
            },
            // A name-less positional struct literal lexes as concatenation.
            // It is structurally assignable to a named struct when its arity
            // matches; field-value checks are contextualized during lowering.
            Expr::Concat { parts, .. } => match lhs {
                Ty::Named(id, ..) => self.struct_field_count(*id) == Some(parts.len()),
                Ty::Error => true,
                // Bits concatenate into a plain bit vector too (`[Bit; 8] =
                // { v[3..0], v[7..4] }`) when every part holds its element.
                Ty::Array {
                    elem, family: None, ..
                } if matches!(elem.as_ref(), Ty::Named(..)) => {
                    parts.iter().all(|part| match (part, elem.as_ref()) {
                        (Expr::CharLit { ch, .. }, Ty::Named(id, ..)) => {
                            self.enum_has_char_variant(*id, *ch)
                        }
                        _ => match self.type_of(part, sym) {
                            Ty::Array {
                                elem: part_elem,
                                family: None,
                                ..
                            } => part_elem == *elem,
                            part => part == **elem || matches!(part, Ty::Error),
                        },
                    })
                }
                _ => compatible(lhs, &self.type_of(value, sym)),
            },
            // A string is a sequence of characters: assigned to a vector or an
            // array of a char enum, each is the element's variant (`'1'` of
            // `Logic`, `'r'` of `[Color; 3] = "rgb"`), no prefix needed.
            Expr::StrLit { text, span } => {
                let n = text.chars().count() as u32;
                match lhs {
                    Ty::Array {
                        elem, len, family, ..
                    } if matches!(elem.as_ref(), Ty::Named(..)) => {
                        let Ty::Named(id, ..) = elem.as_ref() else {
                            unreachable!()
                        };
                        let fits = (*len == 0 || n == *len)
                            && text.chars().all(|c| self.enum_has_char_variant(*id, c));
                        if fits && family.is_some() {
                            let mut elements = self.literal_elements.borrow_mut();
                            let element = elements.entry(*span).or_insert(Some(*id));
                            *element = element.filter(|element| element == id);
                        }
                        fits
                    }
                    // The element is an error reported where it is declared.
                    Ty::Array {
                        len,
                        family: Some(_),
                        ..
                    } => *len == 0 || n == *len,
                    // `[Char]` (a `string`) and everything else keep the existing
                    // structural check.
                    _ => compatible(lhs, &self.type_of(value, sym)),
                }
            }
            // Kernel integers widen exactly into the real domain. This is the
            // same promotion used by mixed real arithmetic and by std's
            // `Complex::from(integer)`; the reverse direction remains an
            // explicit `integer(value)` conversion because it truncates.
            _ if matches!(lhs, Ty::Real) && matches!(self.type_of(value, sym), Ty::Integer) => true,
            _ if matches!(lhs, Ty::Array { family: Some(_), low, .. } if *low < 0)
                && matches!(self.type_of(value, sym), Ty::Integer) =>
            {
                false
            }
            _ => compatible(lhs, &self.type_of(value, sym)),
        }
    }
}

impl Checker<'_> {
    /// `l == r` on tuples: the same size, and each position comparable — the
    /// right one assignable to the left one (a literal reads through it, as
    /// `p == (4, '1')`), and the left one a type with equality.
    pub(super) fn check_tuple_equality(
        &mut self,
        left: &Ty,
        right: &Ty,
        rhs: &Expr,
        span: Span,
        sym: &HashMap<String, Ty>,
    ) {
        let comparable = matches!(left, Ty::Tuple(_)) && self.assignable(left, rhs, sym);
        if !comparable && !matches!(right, Ty::Error) {
            self.error(
                codes::TYPE_MISMATCH,
                span,
                format!(
                    "cannot compare {} with {}",
                    self.ty_display(left),
                    self.ty_display(right)
                ),
            );
            return;
        }
        if let Some(position) = self.first_without_equality(left) {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                span,
                format!(
                    "{} has no `==`: its position of type {} cannot be compared",
                    self.ty_display(left),
                    self.ty_display(&position)
                ),
                "give that type an `Eq` implementation, or compare the other positions".to_string(),
            );
        }
    }

    /// A type argument of `ty` that its comparison impl's bounds exclude:
    /// `Box<NoEq>` through `impl<T: Eq> Eq<Box<T>> for Box<T>` (#403).
    fn unmet_impl_bound(&self, op: &BinOp, ty: &Ty) -> Option<(Ty, String)> {
        let Ty::Named(_, arguments) = ty else {
            return None;
        };
        let trait_key = if comparison_symbol(op) == "==" {
            "Eq"
        } else {
            "Ord"
        };
        let owner = self.type_kind_name(ty)?;
        let bounds = self.impl_bounds.get(&(trait_key.to_string(), owner))?;
        bounds.iter().find_map(|(position, bound)| {
            let argument = arguments.get(*position)?;
            let Ty::Named(..) = argument else {
                return None;
            };
            let name = self.type_kind_name(argument)?;
            // A `String`'s equality is built in, as an enum's (#899).
            let builtin_eq = self.enum_operand_name(argument).is_some()
                || matches!(argument, Ty::Named(def, _) if self.resolved.lang("String") == Some(*def));
            let met = self.has_impl(bound, &name) || (bound == "Eq" && builtin_eq);
            (!met).then(|| (argument.clone(), bound.clone()))
        })
    }

    /// The first element type, through nested tuples, that has no equality.
    fn first_without_equality(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Tuple(elems) => elems
                .iter()
                .find_map(|elem| self.first_without_equality(elem)),
            Ty::Integer | Ty::Natural | Ty::Real | Ty::Char | Ty::Error => None,
            Ty::Array {
                family: Some(_), ..
            } => None,
            // A plain array compares element by element (#772).
            Ty::Array {
                elem, family: None, ..
            } => self.first_without_equality(elem),
            Ty::Named(..) if self.enum_operand_name(ty).is_some() => None,
            Ty::Named(def, _) if self.resolved.lang("String") == Some(*def) => None,
            Ty::Named(..)
                if self
                    .type_kind_name(ty)
                    .is_some_and(|name| self.has_impl("Eq", &name)) =>
            {
                None
            }
            other => Some(other.clone()),
        }
    }
}

/// Whether `actual` is what `pattern` spells, a bare impl type parameter in
/// it standing for whatever it binds: from `actual` while `binding`, else
/// what it bound already (an unbound one takes anything). Erased arguments
/// (none recorded) match. Assignability is directional: binding (the
/// source), the impl's declared type receives `actual`; checking (the
/// target), `actual` receives the impl's.
fn unify(
    pattern: &Ty,
    actual: &Ty,
    binding: bool,
    bindings: &mut HashMap<crate::resolve::DefId, Ty>,
    parameter: &dyn Fn(crate::resolve::DefId) -> bool,
) -> bool {
    match (pattern, actual) {
        (Ty::Named(id, arguments), _) if arguments.is_empty() && parameter(*id) => {
            match bindings.get(id) {
                Some(bound) if binding => compatible(bound, actual),
                Some(bound) => compatible(actual, bound),
                None => {
                    if binding {
                        bindings.insert(*id, actual.clone());
                    }
                    true
                }
            }
        }
        (Ty::Named(a, patterns), Ty::Named(b, actuals)) if a == b => {
            patterns.is_empty()
                || actuals.is_empty()
                || patterns.len() == actuals.len()
                    && patterns.iter().zip(actuals).all(|(pattern, actual)| {
                        unify(pattern, actual, binding, bindings, parameter)
                    })
        }
        _ if binding => compatible(pattern, actual),
        _ => compatible(actual, pattern),
    }
}

/// The `operator_sigs` key for a comparison: `Eq` impls register as `==`
/// (covering `!=`), `Ord` impls as `<` (covering `<=`, `>`, `>=`).
pub(super) fn comparison_symbol(op: &BinOp) -> &'static str {
    if matches!(op, BinOp::Eq | BinOp::Ne) {
        "=="
    } else {
        "<"
    }
}
