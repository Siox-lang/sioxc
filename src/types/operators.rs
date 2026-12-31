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
        op: &BinOp,
        lhs: &Expr,
        rhs: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let divides = matches!(op, BinOp::Div | BinOp::Rem);
        // A named constant or constant expression is a constant here too, as
        // the assignment and argument checks read it (#656).
        let constant = |this: &Self, e: &Expr| {
            this.constant_value(e)
                .map(i128::from)
                .or_else(|| Self::fit_literal(e))
        };
        for (operand, lit) in [(lhs, rhs), (rhs, lhs)] {
            let Some(v) = constant(self, lit).filter(|_| !self.packed_value(lit)) else {
                continue;
            };
            if let Ty::Array {
                len,
                family: Some(family),
                ..
            } = self.type_of(operand, sym)
            {
                // Beside an `unsigned` a number divides as a `natural`.
                if v < 0 && divides && numeric_rung(self.resolved, family) == Some((1, false)) {
                    if !self.unselected.get() {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            expr_span(lit),
                            format!("`{v}` is negative, and an `unsigned` divides only by, or into, a number from 0"),
                            "convert the vector first: `integer(x)`".to_string(),
                        );
                    }
                    continue;
                }
                self.check_fits_width(v, len, expr_span(lit));
            }
        }
    }

    /// Give an operand that is chosen among literals the type of the other one:
    /// `a == if c { '1' } else { '0' }` compares two of `a`'s type. It is recorded, since
    /// lowering reads such an operand by the type it has here; a literal alone it types
    /// itself.
    pub(super) fn type_chosen_operands(&self, lhs: &Expr, rhs: &Expr, sym: &HashMap<String, Ty>) {
        for (operand, other) in [(lhs, rhs), (rhs, lhs)] {
            if matches!(operand, Expr::StrLit { .. } | Expr::BitStrLit { .. }) {
                if let Some(ty) = self.literal_type(operand, &self.type_of(other, sym)) {
                    self.record_type(operand, ty, sym);
                }
                continue;
            }
            if !Self::chooses_text(operand) {
                continue;
            }
            let (own, ty) = (self.type_of(operand, sym), self.type_of(other, sym));
            if own != ty && self.assignable(&ty, operand, sym) {
                self.record_chosen(&ty, operand, sym);
            }
        }
    }

    /// Bits that are combined one by one are as many on both sides: VHDL's `or`
    /// fails on others when it runs. A literal of another length never equals a
    /// plain array either; numbers are compared and added at any length.
    pub(super) fn report_unequal_bits(
        &mut self,
        op: &BinOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let is_literal = |e: &Expr| matches!(e, Expr::StrLit { .. } | Expr::BitStrLit { .. });
        let literal = is_literal(lhs) || is_literal(rhs);
        let symbol = crate::syntax::pretty::bin_op(op);
        let bitwise = matches!(symbol, "and" | "or" | "xor" | "nand" | "nor" | "xnor");
        let (
            Ty::Array {
                elem,
                len: left,
                family,
                ..
            },
            Ty::Array {
                elem: other,
                len: right,
                family: other_family,
                ..
            },
        ) = (self.type_of(lhs, sym), self.type_of(rhs, sym))
        else {
            return false;
        };
        let plain = family.is_none() && other_family.is_none();
        let bits = elem == other && self.implements_role(&elem, "logic_encoding");
        let refused = match bitwise {
            true => literal || family == other_family,
            false => literal && plain && is_comparison(op),
        };
        if !bits || !refused || left == 0 || right == 0 || left == right {
            return false;
        }
        self.sink.emit(unequal_bits(symbol, left, right, span));
        true
    }

    /// The vector a text or radix literal is beside a value of type `ty`, or as
    /// what makes one: `"0101"` and `x"5"` have no type of their own. It has the
    /// length it spells, whatever the other's is. `None` where `ty` is no
    /// vector whose elements it spells.
    pub(super) fn literal_type(&self, literal: &Expr, ty: &Ty) -> Option<Ty> {
        let bits = consteval::literal_bits(literal)?;
        let Ty::Array {
            elem, len, family, ..
        } = ty
        else {
            return None;
        };
        let length = u32::try_from(bits.chars().count()).ok()?;
        // `x"FB"` is an `unsigned` of its own, but -5 beside a `signed<8>`.
        let radix = matches!(literal, Expr::BitStrLit { .. })
            && family.is_some_and(|family| !is_signed_word(self.resolved, family));
        if length == 0 || radix || !self.spells(elem, &bits) {
            return None;
        }
        if *len == length {
            return Some(ty.clone());
        }
        // A format or a named vector says what its bits are at one length.
        let integer =
            |family| numeric_rung(self.resolved, family).is_some_and(|(rung, _)| rung == 1);
        family.is_none_or(integer).then(|| Ty::Array {
            elem: elem.clone(),
            len: length,
            family: *family,
            low: 0,
        })
    }

    /// Record `ty` for a value that [`Self::chooses_text`], and for the parts of it that
    /// do. A `String` takes text as it is, and an array without a length has it from the
    /// value.
    pub(super) fn record_chosen(&self, ty: &Ty, value: &Expr, sym: &HashMap<String, Ty>) {
        let open = self.is_string(ty) || matches!(ty, Ty::Array { len: 0, .. });
        if open || ty.contains_error() || !Self::chooses_text(value) {
            return;
        }
        self.record_type(value, ty.clone(), sym);
        match (ty, value) {
            (Ty::Tuple(types), Expr::Tuple { elems, .. }) => {
                for (ty, part) in types.iter().zip(elems) {
                    self.record_chosen(ty, part, sym);
                }
            }
            (Ty::Array { elem, .. }, Expr::Array { elems, .. }) => {
                for part in elems {
                    self.record_chosen(elem, part, sym);
                }
            }
            (Ty::Array { elem, .. }, Expr::Repeat { value, .. }) => {
                self.record_chosen(elem, value, sym);
            }
            _ => {}
        }
    }

    /// Whether the value has a character or text literal as an outcome of an `if` or a
    /// `match`, itself or in one of its parts.
    fn chooses_text(value: &Expr) -> bool {
        fn text(value: &Expr) -> bool {
            match value {
                Expr::CharLit { .. } | Expr::StrLit { .. } => true,
                Expr::Array { elems, .. } | Expr::Tuple { elems, .. } => elems.iter().any(text),
                Expr::Repeat { value, .. } => text(value),
                Expr::IfExpr { then, els, .. } => text(then) || text(els),
                Expr::Match { arms, .. } => arms.iter().filter_map(MatchArm::value_expr).any(text),
                _ => false,
            }
        }
        match value {
            Expr::IfExpr { .. } | Expr::Match { .. } => text(value),
            Expr::Array { elems, .. } | Expr::Tuple { elems, .. } => {
                elems.iter().any(Self::chooses_text)
            }
            Expr::Repeat { value, .. } => Self::chooses_text(value),
            _ => false,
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
        if compatible(&left_ty, &right_ty, self.resolved.lang("vec"))
            || compatible(&right_ty, &left_ty, self.resolved.lang("vec"))
        {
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
                compatible(&left, &right, self.resolved.lang("vec"))
                    || compatible(&right, &left, self.resolved.lang("vec"))
            }
            _ => false,
        }
    }

    /// Borrow the source signature, then instantiate its original impl/trait binders.
    pub(super) fn operator_signature(
        &self,
        implementation: &ImplDecl,
        owner: &Ty,
    ) -> (Option<Ty>, Option<Ty>) {
        self.operator_operand_signature(implementation, owner, None)
            .unwrap_or_default()
    }

    fn operator_operand_signature(
        &self,
        implementation: &ImplDecl,
        owner: &Ty,
        operand: Option<&Ty>,
    ) -> Option<(Option<Ty>, Option<Ty>)> {
        let contract = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .and_then(|id| self.declarations.trait_decl(id));
        let function = contract
            .and_then(|contract| contract.items.first())
            .or_else(|| {
                implementation.items.iter().find_map(|item| match item {
                    ImplItem::Fn(function) => Some(function),
                    _ => None,
                })
            })?;
        let input = function
            .params
            .iter()
            .find(|parameter| !parameter.is_self)
            .and_then(|parameter| parameter.ty.as_ref());
        // The trait's Rhs binder points to the original impl operand pattern.
        // For example, Mul<Matrix<T, K, C>, ...> binds C only from the right.
        let applied = contract.and_then(|contract| {
            self.declarations
                .arguments(&contract.params, &implementation.trait_args)
                .ok()
        });
        let pattern = match (input, &applied) {
            (Some(Type::Path(path)), Some(applied)) => self
                .resolved
                .resolved(path.span)
                .and_then(|id| applied.type_argument(id))
                .or(input),
            _ => input,
        };
        self.with_impl_operand_scope(owner, implementation, pattern.zip(operand), || {
            (
                input.map(|ty| self.ast_ty_for_owner(ty, owner)),
                function
                    .ret
                    .as_ref()
                    .map(|ty| self.ast_ty_for_owner(ty, owner)),
            )
        })
    }

    pub(super) fn operator_contracts(&self, symbol: &str, owner: &Ty) -> &[&'a ImplDecl] {
        self.checked_nominal_owner(owner)
            .and_then(|owner| self.operator_sigs.get(symbol)?.get(&owner))
            .map_or(&[], Vec::as_slice)
    }

    /// The selected overload retains complete nominal, value, tuple and width facts.
    pub(super) fn operator_output(
        &self,
        symbol: &str,
        left: &Ty,
        right: &Ty,
        coerces_to_owner: bool,
    ) -> Option<Option<Ty>> {
        self.operator_contracts(symbol, left)
            .iter()
            .find_map(|implementation| {
                let fits = super::trait_contracts::signature_types_match;
                let try_operand = |actual: &Ty| {
                    // An unknown operand selects no overload: `r * C` with an
                    // unmodelled generic `C` matched `impl Mul<time> for integer`.
                    if matches!(actual, Ty::Error) {
                        return None;
                    }
                    let (input, output) =
                        self.operator_operand_signature(implementation, left, Some(actual))?;
                    fits(&input?, actual).then(|| {
                        output.map(|output| self.operator_result_type(output, left, actual))
                    })
                };
                try_operand(right).or_else(|| coerces_to_owner.then(|| try_operand(left)).flatten())
            })
            // No exact overload: an `integer` adopts an overload's operand
            // that is the impl's own type parameter, bound from the receiver
            // to a sized vector (`m * 2` on a `Matrix<unsigned<8>, ..>` is its
            // `Mul<T, ..>`). A concrete operand type still needs that type
            // (`Vec2 * 3` against `Mul<unsigned<8>, Vec2>` stays an error).
            .or_else(|| {
                if !matches!(right, Ty::Integer) {
                    return None;
                }
                self.operator_contracts(symbol, left)
                    .iter()
                    .filter(|implementation| {
                        // The operand argument: first for the named traits,
                        // after the symbol for `BinaryOperator<"op", Rhs, ..>`.
                        let index = usize::from(matches!(
                            implementation.trait_args.first(),
                            Some(GenericArg::Positional(Expr::StrLit { .. }))
                        ));
                        let path = match implementation.trait_args.get(index) {
                            Some(GenericArg::PositionalType(Type::Path(path))) => path,
                            Some(GenericArg::Positional(Expr::Path(path))) => path,
                            _ => return false,
                        };
                        matches!(path.segments.as_slice(), [only] if implementation
                            .params
                            .params
                            .iter()
                            .any(|parameter| parameter.name.text == only.text && !parameter.is_value()))
                    })
                    .find_map(|implementation| {
                        // Bound from the receiver alone: the `integer` binds no
                        // parameter of the operand pattern.
                        let (input, output) =
                            self.operator_operand_signature(implementation, left, None)?;
                        let input = input?;
                        // The kernel coercion `integer` has beside any sized
                        // family vector (`numeric_kernel_coercion`); no family
                        // is named here.
                        let sized_family = matches!(&input, Ty::Array { len, family: Some(_), .. } if *len > 0);
                        sized_family.then(|| {
                            output.map(|output| self.operator_result_type(output, left, &input))
                        })
                    })
            })
            .or_else(|| {
                let owner = self.checked_nominal_owner(left)?;
                let same_domain =
                    self.checked_nominal_owner(right) == Some(owner) || coerces_to_owner;
                (same_domain && self.array_forwards(owner, symbol)).then(|| Some(left.clone()))
            })
    }

    pub(super) fn unary_operator_output(&self, symbol: &str, owner: &Ty) -> Option<Ty> {
        let implementation = self.operator_contracts(symbol, owner).first()?;
        self.operator_signature(implementation, owner)
            .1
            .map(|output| self.operator_result_type(output, owner, owner))
    }

    fn operator_result_type(&self, output: Ty, owner: &Ty, other: &Ty) -> Ty {
        // An open family result keeps the matching operand's concrete format;
        // an explicitly sized result always wins.
        if matches!(
            &output,
            Ty::Array {
                len: 0,
                family: Some(_),
                ..
            }
        ) {
            for operand in [owner, other] {
                if self.ty_head(&output) == self.ty_head(operand) {
                    return operand.clone();
                }
            }
        }
        output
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
            _ => self.has_explicit_conversion(&Ty::Real, ty, false),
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
        // (rung, signed, integer bits, fraction bits, element) of a sized
        // family; its lang role, never its name, places it on the ladder.
        let shape = |ty: &Ty| -> Option<(u8, bool, i64, i64, Ty)> {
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
            let (rung, signed) = numeric_rung(self.resolved, *family)?;
            let fraction = (-*low).max(0);
            Some((
                rung,
                signed,
                i64::from(*len) - fraction,
                fraction,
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
        let elem = a.4.clone();
        if a.0 == 3 || b.0 == 3 {
            // Float: the wider exponent and mantissa of the float operands.
            let floats = [&a, &b].into_iter().filter(|shape| shape.0 == 3);
            let (exponent, mantissa) =
                floats.fold((0, 0), |(e, m), shape| (e.max(shape.2 - 1), m.max(shape.3)));
            return Some(Ty::Array {
                elem: Box::new(elem),
                len: u32::try_from(exponent + mantissa + 1).ok()?,
                family: Some(numeric_family(self.resolved, 3, true)?),
                low: -mantissa,
            });
        }
        let signed = a.1 || b.1;
        let integer = |shape: &(u8, bool, i64, i64, Ty)| shape.2 + i64::from(signed && !shape.1);
        let integer_bits = integer(&a).max(integer(&b));
        let fraction = a.3.max(b.3);
        let rung = a.0.max(b.0);
        Some(Ty::Array {
            elem: Box::new(elem),
            len: u32::try_from(integer_bits + fraction).ok()?,
            family: Some(numeric_family(self.resolved, rung, signed)?),
            low: -fraction,
        })
    }

    /// A vector beside an `integer` in a comparison is compared as the number
    /// it holds: `u < n` compares the numbers, as numeric_std does, so 200 in
    /// an `unsigned<8>` is less than 300 and is not 456. The vector is marked
    /// as promoted to `integer`; lowering reads its number, or for one longer
    /// than an `integer` widens both sides. A constant that is a number of the
    /// vector is compared in its bits, and one that does not fit them is an
    /// error ([`Self::check_comparison_fit`]); arithmetic wraps in the vector.
    pub(super) fn compared_integer_promotion(
        &self,
        lhs: &Expr,
        rhs: &Expr,
        left: &Ty,
        right: &Ty,
    ) -> Option<Ty> {
        let (number, vector) = match (left, right) {
            (Ty::Integer, vector) => (lhs, vector),
            (vector, Ty::Integer) => (rhs, vector),
            _ => return None,
        };
        let Ty::Array {
            family: Some(family),
            low: 0,
            len,
            ..
        } = vector
        else {
            return None;
        };
        let (1, signed) = numeric_rung(self.resolved, *family)? else {
            return None;
        };
        let bits = is_radix_literal(number);
        // A literal of any length is a constant, one past an `integer` too.
        let literal = |e: &Expr| matches!(e, Expr::Int { .. });
        match self.const_int(number) {
            // No `unsigned` is -5 and no `signed<8>` is 200.
            Some(value) if !bits && (1..=64).contains(len) => {
                let above = 1i128 << (len - u32::from(signed));
                let least = if signed { -above } else { 0 };
                (!(least..above).contains(&value)).then_some(Ty::Integer)
            }
            // Of a longer one, only an `unsigned` can miss an `integer`.
            Some(value) => (*len > 0 && !signed && value < 0).then_some(Ty::Integer),
            None if literal(number)
                || matches!(number, Expr::Unary { rhs, .. } if literal(rhs)) =>
            {
                None
            }
            None => Some(Ty::Integer),
        }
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
        // `a == Some(3)`, `a == None`: what a constructor leaves open is the
        // other operand's.
        if matches!((left, right), (Ty::Named(a, applied), Ty::Named(b, written))
            if a == b && applied != written && written.as_ref().is_none_or(|_| right.contains_error()))
            && self.assignable(left, rhs, sym)
        {
            return self.operator_accepts(symbol, left, left, false);
        }
        let contextual_rhs = self.is_literal_of(left, rhs, sym);
        let numeric_kernel_coercion = matches!(
            (left, right),
            (
                Ty::Array {
                    family: Some(_),
                    ..
                },
                Ty::Integer
            )
        ) && self.newtype_of(left).is_none();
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
            // Its elements are compared by their own `==`.
            let bare = self.first_without_equality(&self.type_of(lhs, sym));
            if bare.is_some_and(|element| self.report_missing_operator("==", "==", &element, span))
            {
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
        let nominal = self.is_struct_ty(left) || self.is_enum_ty(left);
        if owner == rhs
            || !nominal
            || self.checked_nominal_owner(left).is_some_and(|owner| {
                self.method_trait_ids((owner, None), method)
                    .next()
                    .is_some()
            })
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
        // A vector's shift has a count: `a << 1.5` was 0.
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        if shift && matches!(right, Ty::Real) && self.is_packed_array_newtype(&left) {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(rhs),
                "a shift's count is a whole number, not a `real`".to_string(),
                "convert it: `integer(x)`".to_string(),
            );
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
    /// (`unsigned<8>`, `[Logic; 8]`) are different types there; an `impl Assign`
    /// converts between them, and the site is recorded for lowering. A
    /// literal or constructor keeps reading through its target.
    /// Check a call to a generic constructor / static factory (such as
    /// `Some(v)`, `Ok(v)`, `Err(e)`) against the concrete type arguments of
    /// `lhs`: bind the return type's generic parameters from `lhs`, verify
    /// every argument with `site_assignable` (which also records `Assign`
    /// conversions), and record `lhs` as the call's expression type (#841).
    fn check_generic_constructor_call(
        &mut self,
        lhs: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> Option<bool> {
        let Ty::Named(_, Some(lhs_args)) = lhs else {
            return None;
        };
        if lhs_args.is_empty() {
            return None;
        }
        let Expr::Call {
            callee,
            args,
            type_args,
            qualifier: None,
            bang: false,
            ..
        } = value
        else {
            return None;
        };
        if !type_args.is_empty() {
            return None;
        }
        let Expr::Path(path) = callee.as_ref() else {
            return None;
        };
        let (function, implementation) = if let Some(function) = self.function_id(path) {
            (self.callee_declaration(function)?, None)
        } else {
            let method_name = &path.segments.last()?.text;
            let method = match self.associated_owner_key(path) {
                Some(owner) => self.method(owner, method_name)?,
                None if path.segments.len() == 1 => self.static_method_owner(method_name)??.1,
                None => return None,
            };
            if !method.function.is_static || method.has_receiver() {
                return None;
            }
            (method.function, Some(method.implementation))
        };
        if function.params.len() != args.len() {
            return None;
        }
        let wanted = self.expected_factory_parameters(function, implementation, lhs)?;
        for (arg, want) in args.iter().zip(wanted.iter()) {
            self.type_literals(want, arg, LiteralSite::Typed, sym);
            if !matches!(want, Ty::Error) && !self.site_assignable(want, arg, sym) {
                return Some(false);
            }
        }
        self.expr_types
            .borrow_mut()
            .insert(expr_span(value), lhs.clone());
        Some(true)
    }

    /// Whether `value` may be stored in a `lhs`: assigned, passed, returned or
    /// given to a field.
    pub(super) fn site_assignable(
        &mut self,
        lhs: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let accepted = self.site_accepts(lhs, value, sym);
        if accepted {
            self.record_chosen(lhs, value, sym);
            self.note_stored_numbers(lhs, value, sym);
        }
        accepted
    }

    /// Note each number in `value` that a vector in `lhs` takes as it is.
    /// And each array or text that a `Vec` or a `String` in it takes.
    fn note_stored_numbers(&mut self, lhs: &Ty, value: &Expr, sym: &HashMap<String, Ty>) {
        let counted = vec_element(lhs, self.resolved.lang("vec")).is_some() || self.is_string(lhs);
        let written = matches!(value, Expr::Array { .. } | Expr::StrLit { .. });
        if counted && !written && matches!(self.type_of(value, sym), Ty::Array { .. }) {
            self.stored_numbers.insert(expr_span(value), ());
        }
        match (lhs, value) {
            (_, Expr::IfExpr { then, els, .. }) => {
                self.note_stored_numbers(lhs, then, sym);
                self.note_stored_numbers(lhs, els, sym);
            }
            (_, Expr::Match { arms, .. }) => {
                for value in arms.iter().filter_map(MatchArm::value_expr) {
                    self.note_stored_numbers(lhs, value, sym);
                }
            }
            (
                Ty::Array {
                    elem, family: None, ..
                },
                Expr::Array { elems, .. },
            ) => {
                for value in elems {
                    self.note_stored_numbers(elem, value, sym);
                }
            }
            (
                Ty::Array {
                    elem, family: None, ..
                },
                Expr::Repeat { value, .. },
            ) => self.note_stored_numbers(elem, value, sym),
            (Ty::Tuple(types), Expr::Tuple { elems, .. }) => {
                for (ty, value) in types.iter().zip(elems) {
                    self.note_stored_numbers(ty, value, sym);
                }
            }
            (
                Ty::Array {
                    family: Some(family),
                    ..
                },
                _,
            ) if numeric_rung(self.resolved, *family).is_some_and(|(rung, _)| rung == 1) => {
                // A literal is checked where it is written.
                if Self::fit_literal(value).is_none()
                    && matches!(self.type_of(value, sym), Ty::Integer | Ty::Natural)
                {
                    self.stored_numbers.insert(expr_span(value), ());
                }
            }
            _ => {}
        }
    }

    fn site_accepts(&mut self, lhs: &Ty, value: &Expr, sym: &HashMap<String, Ty>) -> bool {
        if let Some(ok) = self.check_generic_constructor_call(lhs, value, sym) {
            return ok;
        }
        // A literal or constructor reads through its target, and typing it
        // alone here would record its standalone type for it.
        let contextual = matches!(
            value,
            Expr::StrLit { .. }
                | Expr::BitStrLit { .. }
                | Expr::Array { .. }
                | Expr::Repeat { .. }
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
            let array = matches!(value, Expr::Array { .. } | Expr::Repeat { .. });
            if !(array && matches!(lhs, Ty::Named(..))) {
                return false;
            }
        }
        let rhs = self.type_of(value, sym);
        if self.assignable(lhs, value, sym) {
            return true;
        }
        let same_length = match (lhs, &rhs) {
            (Ty::Array { len: a, .. }, Ty::Array { len: b, .. }) => a == b || *a == 0 || *b == 0,
            _ => true,
        };
        if !same_length {
            return false;
        }
        let mut candidates = self
            .assign_sigs
            .iter()
            .filter_map(|(function, implementation)| {
                let source = self.assigned_source(implementation)?;
                let fits = self
                    .with_impl_operand_scope(lhs, implementation, Some((&source, &rhs)), || {
                        Self::assign_type_matches(&self.ast_ty(&source), &rhs)
                            && Self::assign_type_matches(&self.ast_ty(&implementation.target), lhs)
                    })
                    .unwrap_or(false);
                fits.then_some(*function)
            });
        let (function, source) = if let Some(function) = candidates.next() {
            if candidates.next().is_some() {
                return false;
            }
            (function, rhs)
        } else if matches!(
            (value, lhs),
            (Expr::Array { .. } | Expr::Repeat { .. }, Ty::Named(_, _))
        ) {
            let mut contextual =
                self.assign_sigs
                    .iter()
                    .filter_map(|(function, implementation)| {
                        let (source, target) = self.contextual_impl_source(
                            implementation,
                            &self.assigned_source(implementation)?,
                            lhs,
                        )?;
                        (matches!(source, Ty::Array { family: None, .. })
                            && Self::assign_type_matches(&target, lhs)
                            && self.assignable(&source, value, sym))
                        .then_some((*function, source))
                    });
            let Some(selected) = contextual.next() else {
                return false;
            };
            if contextual.next().is_some() {
                return false;
            }
            selected
        } else {
            return false;
        };
        self.type_literals(&source, value, LiteralSite::Typed, sym);
        let (Some(target_key), Some(source_key)) =
            (self.conversion_key(lhs), self.conversion_key(&source))
        else {
            return false;
        };
        self.conversions.insert(
            expr_span(value),
            Conversion {
                source,
                target: lhs.clone(),
                function,
                target_key,
                source_key,
            },
        );
        true
    }

    /// `S` of an `impl Assign<S> for T`.
    fn assigned_source(&self, implementation: &ImplDecl) -> Option<Type> {
        let contract = (self.resolved)
            .resolved(implementation.trait_.as_ref()?.span)
            .and_then(|id| self.declarations.trait_decl(id))?;
        let [source] = contract.params.params.as_slice() else {
            return None;
        };
        let id = self.resolved.declared(source.name.span)?;
        self.declarations
            .arguments(&contract.params, &implementation.trait_args)
            .ok()?
            .type_argument(id)
            .cloned()
    }

    /// An unconstrained array contract accepts the site's concrete shape,
    /// but never another nominal family or another element declaration.
    pub(super) fn assign_type_matches(declared: &Ty, actual: &Ty) -> bool {
        match (declared, actual) {
            (
                Ty::Array {
                    elem: a,
                    len,
                    family,
                    low,
                },
                Ty::Array {
                    elem: b,
                    len: actual_len,
                    family: actual_family,
                    low: actual_low,
                },
            ) => {
                family == actual_family
                    && Self::assign_type_matches(a, b)
                    && (*len == 0
                        || *actual_len == 0
                        || (*len == *actual_len
                            && (family.is_none()
                                || (*low >= 0 && *actual_low >= 0)
                                || low == actual_low)))
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|(a, b)| Self::assign_type_matches(a, b))
            }
            (Ty::Error, _) | (_, Ty::Error) => false,
            _ => declared == actual,
        }
    }

    /// Whether `value` may be assigned to `lhs`. Widths are strict, but a
    /// contextual literal adopts the target's type.
    pub(super) fn assignable(&self, lhs: &Ty, value: &Expr, sym: &HashMap<String, Ty>) -> bool {
        // A `Vec<T>` takes what a runtime `[T]` does: `[]`, `[1, 2]`, a
        // slice, another `Vec<T>` (vec phase 2).
        if vec_element(lhs, self.resolved.lang("vec")).is_some() {
            return self.assignable(&runtime_view(lhs, self.resolved.lang("vec")), value, sym);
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
                self.expr_types.borrow_mut().update(*span, |ty| {
                    let mut ty = ty.cloned();
                    if let Some(Ty::Array { len, .. }) = &mut ty {
                        if *len == 0 {
                            *len = *want;
                        }
                    }
                    ty
                });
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
                if let Ty::Named(id, _) = lhs {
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
            // `[v; N]` as an array of `v`s; into a vector `v` is one bit.
            Expr::Repeat {
                value: one,
                count,
                span,
            } => match lhs {
                Ty::Array {
                    elem, len, family, ..
                } => {
                    let (own, _) = self.index_shape(count);
                    let fits = (*len == 0 || own == 0 || own == *len)
                        && match family {
                            None => self.assignable(elem, one, sym),
                            Some(_) => self.is_bit_of(elem, one, sym),
                        };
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
                Ty::Named(id, _) => self.struct_field_count(*id) == Some(parts.len()),
                Ty::Error => true,
                Ty::Array { len, .. } if self.joined_element(lhs).is_some() => {
                    let elem = self.joined_element(lhs).expect("just matched");
                    let counts = (parts.iter())
                        .map(|part| self.joined_count(elem, part, sym))
                        .collect::<Option<Vec<_>>>();
                    counts.is_some_and(|counts| {
                        *len == 0 || counts.contains(&0) || counts.iter().sum::<u32>() == *len
                    })
                }
                // Bits concatenate into a plain bit vector too (`[Bit; 8] =
                // { v[3..0], v[7..4] }`) when every part holds its element.
                Ty::Array {
                    elem,
                    len,
                    family: None,
                    ..
                } if matches!(elem.as_ref(), Ty::Named(_, _)) => {
                    let bits = self.joined_bits(value, sym);
                    let fits = *len == 0 || bits.is_none_or(|bits| bits == *len);
                    fits && parts.iter().all(|part| match (part, elem.as_ref()) {
                        (Expr::CharLit { ch, .. }, Ty::Named(id, _)) => {
                            self.enum_has_char_variant(*id, *ch)
                        }
                        (Expr::StrLit { .. } | Expr::BitStrLit { .. }, _) => {
                            consteval::literal_bits(part)
                                .is_some_and(|text| self.spells(elem, &text))
                        }
                        (Expr::Concat { .. } | Expr::Repeat { .. }, _) => {
                            let open = Ty::Array {
                                elem: elem.clone(),
                                len: 0,
                                family: None,
                                low: 0,
                            };
                            self.assignable(&open, part, sym)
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
                _ => {
                    // Its bits have no labels: those of `lhs` place the point
                    // of a format (`ufixed<4, 2> = { a, b }`).
                    let mut own = self.type_of(value, sym);
                    if let (Ty::Array { low, .. }, Ty::Array { low: of, .. }) = (&mut own, lhs) {
                        *low = *of;
                    }
                    compatible(lhs, &own, self.resolved.lang("vec"))
                        && self.family_conflicts(lhs, value, sym).is_empty()
                }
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
                            self.literal_elements.borrow_mut().update(*span, |element| {
                                let element = element.copied().unwrap_or(Some(*id));
                                Some(element.filter(|element| element == id))
                            });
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
                    _ => compatible(lhs, &self.type_of(value, sym), self.resolved.lang("vec")),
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
            // `x"F6"` is the bits it spells, of either sign.
            Expr::BitStrLit { .. } => match (lhs, consteval::literal_bits(value)) {
                (
                    Ty::Array {
                        elem,
                        len,
                        family: None,
                        ..
                    },
                    Some(bits),
                ) => (*len == 0 || bits.len() as u32 == *len) && self.spells(elem, &bits),
                _ => compatible(lhs, &self.type_of(value, sym), self.resolved.lang("vec")),
            },
            _ => {
                compatible(lhs, &self.type_of(value, sym), self.resolved.lang("vec"))
                    && !self.of_another_family(lhs, value, sym)
            }
        }
    }

    /// Whether every character of `text` is a value of the element type.
    pub(super) fn spells(&self, element: &Ty, text: &str) -> bool {
        matches!(element, Ty::Named(id, _)
            if text.chars().all(|ch| self.enum_has_char_variant(*id, ch)))
    }

    /// Whether a `value` is of another vector type than the `lhs` that takes it.
    /// A resized number (`resize(n, 8)`) is of none yet, as `n` itself.
    fn of_another_family(&self, lhs: &Ty, value: &Expr, sym: &HashMap<String, Ty>) -> bool {
        let resized = matches!(value, Expr::Call { callee, args, .. }
        if matches!(callee.as_ref(), Expr::Path(path)
            if path.segments.last().is_some_and(|name| name.text == "resize")
                && self.function_id(path).is_none())
            && args.first().is_some_and(|resized| {
                !matches!(self.type_of(resized, sym), Ty::Array { .. } | Ty::Error)
            }));
        !resized && Self::families_differ(lhs, &self.type_of(value, sym))
    }

    /// Whether two types are vectors of different families, or one is a plain
    /// array of the bits the other is a vector of, also in an array or a
    /// tuple: they become one another only by a conversion that is written
    /// (owner, 2026-12-26), or by an `Assign`, which permits it everywhere.
    pub(super) fn families_differ(one: &Ty, other: &Ty) -> bool {
        match (one, other) {
            (
                Ty::Array {
                    elem: one,
                    family: None,
                    ..
                },
                Ty::Array {
                    elem: other,
                    family: None,
                    ..
                },
            ) => Self::families_differ(one, other),
            (Ty::Array { family: one, .. }, Ty::Array { family: other, .. }) => one != other,
            (Ty::Tuple(one), Ty::Tuple(other)) => {
                (one.iter().zip(other)).any(|(one, other)| Self::families_differ(one, other))
            }
            _ => false,
        }
    }

    /// The expressions `value` is made of whose family is not that of the
    /// `lhs` that takes them, each with the type it has to be converted to. A
    /// concatenation has the family of its parts.
    pub(super) fn family_conflicts<'e>(
        &self,
        lhs: &Ty,
        value: &'e Expr,
        sym: &HashMap<String, Ty>,
    ) -> Vec<(&'e Expr, Ty)> {
        let each = |parts: Vec<(&Ty, &'e Expr)>| {
            (parts.into_iter())
                .flat_map(|(ty, part)| self.family_conflicts(ty, part, sym))
                .collect()
        };
        match (value, lhs) {
            (literal, _) if Self::is_literal(literal) => Vec::new(),
            (Expr::IfExpr { then, els, .. }, _) => each(vec![(lhs, then), (lhs, els)]),
            (Expr::Match { arms, .. }, _) => {
                let values = arms.iter().filter_map(MatchArm::value_expr);
                each(values.map(|value| (lhs, value)).collect())
            }
            (
                Expr::Array { elems, .. },
                Ty::Array {
                    elem, family: None, ..
                },
            ) => each(elems.iter().map(|value| (&**elem, value)).collect()),
            (Expr::Repeat { value, .. }, Ty::Array { elem, family, .. }) => match family {
                None => self.family_conflicts(elem, value, sym),
                // Single bits are of any vector.
                Some(_) => Vec::new(),
            },
            (Expr::Tuple { elems, .. }, Ty::Tuple(types)) => {
                each(types.iter().zip(elems).collect())
            }
            // Whole elements join, and arrays of them: `{ a, x }`.
            (Expr::Concat { parts, .. }, _) if self.joined_element(lhs).is_some() => (parts.iter())
                .flat_map(|part| {
                    let element = self.joined_element(lhs).unwrap_or(&Ty::Error);
                    match self.assignable(element, part, sym) {
                        true => self.family_conflicts(element, part, sym),
                        false => self.family_conflicts(lhs, part, sym),
                    }
                })
                .collect(),
            (Expr::Concat { parts, .. }, Ty::Array { elem, family, .. }) => (parts.iter())
                .flat_map(|part| {
                    let len = match self.type_of(part, sym) {
                        Ty::Array { len, .. } => len,
                        _ => return Vec::new(),
                    };
                    let part_type = Ty::Array {
                        elem: elem.clone(),
                        len,
                        family: *family,
                        low: 0,
                    };
                    self.family_conflicts(&part_type, part, sym)
                })
                .collect(),
            _ if self.of_another_family(lhs, value, sym) => {
                vec![(value, lhs.clone())]
            }
            _ => Vec::new(),
        }
    }

    /// The type `value` is reported to have where `lhs` does not take it: a
    /// concatenation of another family is one, though it is typed as the bits.
    pub(super) fn stored_type(&self, lhs: &Ty, value: &Expr, sym: &HashMap<String, Ty>) -> Ty {
        if let (Expr::Concat { parts, .. }, Some(elem)) = (value, self.joined_element(lhs)) {
            let counts = parts.iter().map(|part| self.joined_count(elem, part, sym));
            if let Some(counts) = counts.collect::<Option<Vec<_>>>() {
                return Ty::Array {
                    elem: Box::new(elem.clone()),
                    len: counts.iter().sum(),
                    family: None,
                    low: 0,
                };
            }
        }
        let mut own = self.type_of(value, sym);
        // `['1'; 3]` into an `unsigned<4>` is three of its bits.
        if let (
            Expr::Repeat { value: bit, .. },
            Ty::Array {
                elem,
                family: family @ Some(_),
                ..
            },
            Ty::Array { len, .. },
        ) = (value, lhs, &own)
        {
            if self.is_bit_of(elem, bit, sym) {
                return Ty::Array {
                    elem: elem.clone(),
                    len: *len,
                    family: *family,
                    low: 0,
                };
            }
        }
        if let (
            Expr::Concat { .. },
            Ty::Array {
                elem, family: None, ..
            },
        ) = (value, lhs)
        {
            if let Some(len) = self.joined_bits(value, sym) {
                return Ty::Array {
                    elem: elem.clone(),
                    len,
                    family: None,
                    low: 0,
                };
            }
        }
        if let (Expr::Concat { .. }, Ty::Array { family, .. }) = (value, &mut own) {
            if let Some((part, _)) = self.family_conflicts(lhs, value, sym).first() {
                if let Ty::Array { family: of, .. } = self.type_of(part, sym) {
                    *family = of;
                }
            }
        }
        own
    }

    /// Whether a vector of the type `from` is sure to keep its bits when it is
    /// converted to the type `to`. A fixed-point format converts the number,
    /// which may be another word, or out of its reach.
    fn conversion_keeps(&self, to: &Ty, from: &Ty) -> bool {
        let number = |ty: &Ty| match ty {
            Ty::Array {
                family: Some(family),
                low,
                ..
            } => numeric_rung(self.resolved, *family).map(|(rung, signed)| (rung, signed, *low)),
            _ => None,
        };
        match (number(to), number(from)) {
            (Some((1, ..)), Some((1, ..))) => true,
            (Some((_, one, 0)), Some((_, other, 0))) => one == other,
            (Some(_), Some(_)) => false,
            _ => true,
        }
    }

    /// `message` and its place, unless it names one type twice: `[1, '1']` is a
    /// `[integer; 2]` by its length, and an `Option` hides what it is of.
    fn told_apart(
        &self,
        message: String,
        target: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> (String, Span) {
        let own = self.type_of(value, sym);
        if self.ty_display(target) != self.ty_display(&own) {
            return (message, expr_span(value));
        }
        if let (Ty::Array { elem, .. }, Expr::Array { elems, .. }) = (target, value) {
            let wrong = elems.iter().find(|part| !self.assignable(elem, part, sym));
            if let Some(part) = wrong {
                let of = self.type_of(part, sym);
                let message = match self.ty_display(elem) == self.ty_display(&of) {
                    true => return self.told_apart(message, elem, part, sym),
                    false => format!(
                        "this element is {}, and the array holds {}",
                        self.ty_display(&of),
                        self.ty_display(elem)
                    ),
                };
                return (message, expr_span(part));
            }
        }
        let [wanted, given] = [target, &own].map(|ty| self.applied_display(ty));
        let message = match wanted == given || message.contains(&wanted) {
            true => message,
            false => format!("{wanted} is wanted here, and this is {given}"),
        };
        (message, expr_span(value))
    }

    /// Report that `value` does not go into a `target` as it is: with `help`,
    /// or, between vector families, with the conversion to write.
    pub(super) fn report_store_mismatch(
        &mut self,
        message: String,
        target: &Ty,
        value: &Expr,
        help: Option<String>,
        sym: &HashMap<String, Ty>,
    ) {
        let (message, at) = self.told_apart(message, target, value, sym);
        let mut error = Diagnostic::error(message)
            .with_code(codes::TYPE_MISMATCH)
            .at(at);
        let conflicts: Vec<_> = (self.family_conflicts(target, value, sym).into_iter())
            .map(|(part, to)| (part, to, self.type_of(part, sym)))
            .collect();
        // Of another width too, a conversion would cut or fill it. An array
        // of them, or a tuple, is built from converted parts.
        let bits = |ty: &Ty| match ty {
            Ty::Array { len, elem, .. } if self.implements_role(elem, "logic_encoding") => {
                Some(*len)
            }
            _ => None,
        };
        let alike = (conflicts.iter()).all(|(_, to, from)| match (bits(to), bits(from)) {
            (Some(to), Some(from)) => to == from || to == 0 || from == 0,
            _ => false,
        });
        match conflicts.first() {
            Some((part, to, from)) if alike => {
                let family = |ty: &Ty| match ty {
                    Ty::Array {
                        family: Some(family),
                        ..
                    } => self.family_name(*family).to_string(),
                    ty => self.ty_display(ty),
                };
                let mut written = crate::syntax::pretty::expr_string(part);
                // `Bit` and `Logic` meet as arrays: `unsigned<8>([Logic](b))`.
                if let (
                    Ty::Array { elem, .. },
                    Ty::Array {
                        elem: own,
                        family: None,
                        ..
                    },
                ) = (to, from)
                {
                    if elem != own {
                        written = format!("[{}]({written})", self.ty_display(elem));
                    }
                }
                error = error.help(format!(
                    "`{}` and `{}` convert only where it is written: `{}({written})`",
                    family(to),
                    family(from),
                    self.applied_display(to),
                ));
                let known = |(_, to, from): &(&Expr, Ty, Ty)| {
                    bits(to) == bits(from) && bits(from) != Some(0)
                };
                if conflicts.iter().all(known) {
                    let (mut edits, mut keeps) = (Vec::new(), true);
                    for (part, to, from) in &conflicts {
                        let span = expr_span(part);
                        let before = format!("{}(", self.applied_display(to));
                        keeps &= self.conversion_keeps(to, from);
                        for (at, replacement) in [(span.start, before), (span.end, ")".into())] {
                            let (start, end) = (at, at);
                            let span = Span { start, end, ..span };
                            edits.push(crate::diag::SuggestionEdit { span, replacement });
                        }
                    }
                    let sure = match keeps {
                        true => crate::diag::Applicability::MachineApplicable,
                        false => crate::diag::Applicability::MaybeIncorrect,
                    };
                    error = error.suggest_edits(edits, sure);
                }
            }
            _ => error.help = help,
        }
        self.sink.emit(error);
    }
}

impl Checker<'_> {
    /// Report `left op right` where a newtype operand has no such operator:
    /// it is of another type than its base, and has only those it defines or
    /// derives.
    pub(super) fn report_newtype_operator(
        &mut self,
        op: &BinOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let symbol = crate::syntax::pretty::bin_op(op);
        let key = match crate::syntax::ast::is_comparison_operator(symbol) {
            true => comparison_symbol(op),
            false => symbol,
        };
        let (left, right) = (self.type_of(lhs, sym), self.type_of(rhs, sym));
        if matches!(left, Ty::Error) {
            return false;
        }
        if self.newtype_of(&left).is_some() {
            // One for another right operand is reported as that.
            return self.operator_contracts(key, &left).is_empty()
                && self.report_missing_operator(symbol, key, &left, span);
        }
        // `1 + s` is `S`'s own, the literal being one; `k + s` is `integer`'s.
        if self.newtype_of(&right).is_none() || !self.is_packed_array_newtype(&right) {
            return false;
        }
        let accepted = match self.is_literal_of(&right, lhs, sym) {
            true => self.operator_accepts(key, &right, &right, false),
            false => self.operator_accepts(key, &left, &right, false),
        };
        if accepted {
            return false;
        }
        if self.operator_contracts(key, &right).is_empty()
            && self.report_missing_operator(symbol, key, &right, span)
        {
            return true;
        }
        self.error(
            codes::TYPE_MISMATCH,
            span,
            format!(
                "no `{symbol}` operator for `{}` with a right operand of type `{}`",
                self.ty_display(&left),
                self.ty_display(&right)
            ),
        );
        true
    }

    /// Report that the newtype `ty` has no `symbol`, filed under `key`.
    pub(super) fn report_missing_operator(
        &mut self,
        symbol: &str,
        key: &str,
        ty: &Ty,
        span: Span,
    ) -> bool {
        let Some(structure) =
            (self.newtype_of(ty)).and_then(|owner| self.declarations.structure(owner))
        else {
            return false;
        };
        // The library's types are not the program's to add operators to.
        let library = self
            .file_modules
            .get(&structure.span.file)
            .is_some_and(|module| crate::resolve::is_library_module(module));
        if library {
            return false;
        }
        let name = &structure.name.text;
        let base = super::keys::newtype_base(structure)
            .map(crate::syntax::pretty::type_str)
            .unwrap_or_default();
        let parameters = crate::syntax::pretty::params(&structure.params);
        let alias = format!("`type {name}{parameters} = {base};` if it is to behave as `{base}`");
        let mut error = Diagnostic::error(format!("no `{symbol}` for `{name}`"))
            .with_code(codes::TYPE_MISMATCH)
            .at(span)
            .label(
                structure.name.span,
                "a type of its own, without the operators of its base",
            );
        error = match super::keys::operator_derive(key) {
            Some(derive) => {
                let (at, text) = match structure.derives.last() {
                    Some(last) => (last.span.end, format!(", {derive}")),
                    None => (structure.span.start, format!("#[derive({derive})]\n")),
                };
                error
                    .help(format!(
                        "derive it with `#[derive({derive})]` on `{name}`, or write {alias}"
                    ))
                    .suggest(
                        Span::new(structure.span.file, at..at),
                        text,
                        crate::diag::Applicability::MaybeIncorrect,
                    )
            }
            None => error.help(format!("implement it for `{name}`, or write {alias}")),
        };
        self.sink.emit(error);
        true
    }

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
        let Ty::Named(..) = ty else {
            return None;
        };
        self.operator_contracts(comparison_symbol(op), ty)
            .iter()
            .find_map(|implementation| {
                self.with_impl_scope(ty, implementation, || {
                    implementation.params.params.iter().find_map(|parameter| {
                        let bound = parameter.bound.as_ref()?;
                        let trait_id = self.trait_type_id(bound)?;
                        let id = self.resolved.declared(parameter.name.span)?;
                        let argument = self.type_bindings.borrow().get(&id).cloned()?;
                        if argument.contains_error() {
                            return None;
                        }
                        let met = self.satisfies(&argument, trait_id)
                            || self.resolved.lang_of(trait_id) == Some("eq")
                                && (self.enum_operand_name(&argument).is_some()
                                    || self.is_string(&argument));
                        (!met).then(|| {
                            (
                                argument,
                                self.trait_definition_key(trait_id).unwrap_or_default(),
                            )
                        })
                    })
                })
                .flatten()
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
            } => (self.newtype_of(ty).is_some() && !self.implements_role(ty, "eq"))
                .then(|| ty.clone()),
            // A plain array compares element by element (#772).
            Ty::Array {
                elem, family: None, ..
            } => self.first_without_equality(elem),
            Ty::Named(..) if self.enum_operand_name(ty).is_some() => None,
            Ty::Named(def, _) if self.resolved.lang("String") == Some(*def) => None,
            Ty::Named(..) if self.implements_role(ty, "eq") => None,
            other => Some(other.clone()),
        }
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

/// `a and b` of two lengths, found by the checker or, where a generic body
/// leaves them open, when it is built.
pub(crate) fn unequal_bits(symbol: &str, left: u32, right: u32, span: Span) -> Diagnostic {
    Diagnostic::error(format!(
        "`{symbol}` takes bits of one length, found {left} and {right}"
    ))
    .with_code(codes::TYPE_MISMATCH)
    .at(span)
    .help("write every bit of a literal, slice the longer side, or `resize` the shorter one")
}
