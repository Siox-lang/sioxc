//! Literal, operator, coercion, and derived-type expression lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// Declare `name` as a `[Char; n]` array (string-literal inference).
    pub(super) fn add_char_array(
        &mut self,
        entity: &str,
        name: &str,
        n: usize,
        declaration_span: crate::diag::Span,
    ) {
        self.local_array
            .insert(name.to_string(), (0..n as i64).collect());
        for i in 0..n {
            let elem = format!("{name}[{i}]");
            self.add_signal(entity, &elem, 32, declaration_span);
            if let Some(&id) = self.locals.get(&elem) {
                self.out.signals[id.0 as usize].char = true;
            }
            self.local_char.insert(elem);
        }
    }

    /// A literal beside an operand of another type takes that type's value: a
    /// character through the Unicode table for a `Char` (code point) and as the
    /// matching variant for an enum, a number (`l == 3`) as the variant the
    /// source gives it. `None` keeps the default literal form.
    pub(super) fn typed_literal(&self, literal: &ast::Expr, other: &ast::Expr) -> Option<Expr> {
        match literal {
            ast::Expr::CharLit { ch, .. } => {
                let t = self.operand_type(other)?;
                if self.is_kernel(Some(t), "Char") {
                    return Some(Expr::Const(*ch as u32 as u64));
                }
                self.char_disc_of(*ch, t).map(Expr::Const)
            }
            ast::Expr::Int { text, .. } => {
                let enumeration = self.stored_enum(other, &HashMap::new())?;
                let code = self.out.enum_code(&enumeration, parse_int(text)?)?;
                Some(Expr::Const(code))
            }
            _ => None,
        }
    }

    /// The enum of `operand`, where it is stored as other codes than its
    /// source numbers, as [`Design::enum_numbers`] keys it.
    fn stored_enum(&self, operand: &ast::Expr, env: &HashMap<String, Val>) -> Option<String> {
        if matches!(operand, ast::Expr::CharLit { .. } | ast::Expr::Int { .. }) {
            return None;
        }
        let stored = |owner: DefId| {
            self.free_fns
                .enum_id_key(owner)
                .filter(|name| self.out.enum_numbers.contains_key(name))
        };
        let layout = || match self.source_operand_layout(operand, env)?.kind {
            LayoutKind::Scalar {
                domain: ScalarDomain::Enum(_),
                owner,
                ..
            } => owner,
            _ => None,
        };
        let checked = || match self.expr_types.get(&ast::expr_span(operand))? {
            crate::types::Ty::Named(definition, ..) => Some(*definition),
            _ => None,
        };
        (self.operand_type(operand))
            .filter(|ty| self.is_enum(*ty))
            .and_then(|(owner, _)| stored(owner))
            .or_else(|| layout().and_then(stored))
            .or_else(|| {
                checked()
                    .filter(|owner| self.is_enum((*owner, None)))
                    .and_then(stored)
            })
    }

    /// `operand`'s lowered `value` as a number: an enum's is the one its
    /// source gives the variant, not the code it is stored as.
    pub(super) fn numeric_value(
        &self,
        operand: &ast::Expr,
        value: Expr,
        env: &HashMap<String, Val>,
    ) -> Expr {
        match self.stored_enum(operand, env) {
            Some(name) => self.source_values.borrow_mut().source_number(
                &value,
                &self.out.enum_numbers[&name],
                ast::expr_span(operand),
            ),
            None => value,
        }
    }

    /// The enum an otherwise-untyped logic literal takes: std's
    /// `default_logic` lang item (`ULogic`). A typed context (an enum
    /// signal/local or a comparison counterpart) overrides it.
    pub(super) fn default_logic(&self) -> Option<DefId> {
        self.resolved.lang("default_logic")
    }

    /// [`Self::char_disc_of`] in the default logic type.
    pub(super) fn default_logic_disc(&self, ch: char) -> Option<u64> {
        self.char_disc_of(ch, (self.default_logic()?, None))
    }

    /// The default logic type's std-derived encoding.
    pub(super) fn default_logic_encoding(&self) -> Option<&LogicEncoding> {
        self.logic_encoding(self.default_logic_key.as_deref()?)
    }

    /// A char literal's value in enum `en` — its position in that enum's own
    /// declaration (VHDL `T'pos`), from shared enum facts. Char variants are keyed
    /// with quotes (`'g'`). `None` if `en` has no such variant.
    #[cfg(test)]
    pub(super) fn char_disc(&self, ch: char, en: &str) -> Option<u64> {
        self.enum_variant(en, &format!("'{ch}'"))
    }

    /// The enum a signal holds, by the declaration its layout recorded.
    pub(super) fn signal_enum(&self, signal: SignalId) -> Option<DefId> {
        self.sig_type
            .get(&signal.0)
            .filter(|&&ty| self.is_enum(ty))
            .map(|&(owner, _)| owner)
    }

    /// [`Self::char_disc`] in the enum a signal holds.
    pub(super) fn signal_char_disc(&self, signal: SignalId, ch: char) -> Option<u64> {
        self.char_disc_of(ch, (self.signal_enum(signal)?, None))
    }

    /// [`Self::char_disc`] in the enum an operand type is.
    pub(super) fn char_disc_of(&self, ch: char, ty: ImplOwner) -> Option<u64> {
        self.enum_variant_of(ty, &format!("'{ch}'"))
    }

    /// [`Self::enum_variant`] in the enum an operand type is.
    pub(super) fn enum_variant_of(&self, ty: ImplOwner, variant: &str) -> Option<u64> {
        self.enum_members_of(ty)?
            .find_map(|(name, value)| (name == variant).then_some(value))
    }

    /// The discriminant of `variant` in enum `en`, from std's declaration —
    /// the one place enum values come from. `None` if either is unknown.
    #[cfg(test)]
    pub(super) fn enum_variant(&self, en: &str, variant: &str) -> Option<u64> {
        self.enum_members(en)?
            .find_map(|(name, value)| (name == variant).then_some(value))
    }

    /// [`Self::enum_members_of`] for the enum a layout's enum domain names.
    #[cfg(test)]
    pub(super) fn enum_members(
        &self,
        en: &str,
    ) -> Option<impl Iterator<Item = (&str, u64)> + Clone> {
        self.enum_members_of((self.free_fns.enum_key_id(en)?, None))
    }

    /// Each variant and the code it is stored as. Only known representable
    /// discriminants enter native consumers; unknown members remain unknown,
    /// rather than acquiring guessed positions.
    pub(super) fn enum_members_of(
        &self,
        (owner, view): ImplOwner,
    ) -> Option<impl Iterator<Item = (&str, u64)> + Clone> {
        view.is_none().then_some(())?;
        Some(
            self.free_fns
                .enum_members(owner)?
                .iter()
                .filter_map(move |(variant, _)| {
                    let number = self.free_fns.enum_value(owner, *variant)?;
                    Some((
                        self.resolved.def(*variant)?.name.as_str(),
                        self.code_of(owner, number)?,
                    ))
                }),
        )
    }

    /// The code of the variant an `Enum::Variant` path names.
    pub(super) fn enum_variant_path(&self, path: &ast::Path) -> Option<u64> {
        let (owner, variant) = self.free_fns.declarations().enum_variant(path)?;
        self.code_of(owner, self.free_fns.enum_value(owner, variant)?)
    }

    /// The logic enum a string literal's characters name: the element of the
    /// vector it is stored into, as the type checker found it, else std's
    /// default.
    fn literal_element(&self, span: crate::diag::Span) -> Option<DefId> {
        (self.literal_elements.get(&span).copied())
            .filter(|element| self.encoded_enum_owners.contains(element))
            .or_else(|| self.default_logic())
    }

    /// A logic string (`"1X0Z"`) of `element` as the words of its value bits
    /// and, where it spells a metavalue, its elements' codes, lowest first.
    pub(super) fn logic_string_words(
        &self,
        text: &str,
        element: Option<DefId>,
    ) -> (Vec<u64>, Option<Vec<u64>>) {
        let encoding = element.and_then(|element| self.enum_encoding(element));
        let elements = text.chars().count();
        let mut value = vec![0u64; elements.div_ceil(64).max(1)];
        let mut codes = Vec::with_capacity(elements);
        let mut metavalue = false;
        for (pos, ch) in text.chars().rev().enumerate() {
            let code = element
                .and_then(|element| self.char_disc_of(ch, (element, None)))
                .unwrap_or(0);
            let bit = encoding.and_then(|encoding| encoding.value_bit(code));
            value[pos / 64] |= bit.unwrap_or(0) << (pos % 64);
            codes.push(code);
            metavalue |= encoding.is_some_and(|encoding| !encoding.binary.contains(&code));
        }
        (value, metavalue.then_some(codes))
    }

    /// A bit string (`x"AB"`, `"1X0Z"`) as the words of its value bits, element
    /// *i* at bit *i*, and, where it spells a metavalue, its elements' codes,
    /// the lowest first. `None` for any other expression.
    pub(super) fn bit_string_words(&self, e: &ast::Expr) -> Option<(Vec<u64>, Option<Vec<u64>>)> {
        let words = |bits: usize| vec![0u64; bits.div_ceil(64).max(1)];
        match e {
            ast::Expr::StrLit { text, span } => {
                Some(self.logic_string_words(text, self.literal_element(*span)))
            }
            ast::Expr::BitStrLit { base, digits, .. } => {
                // `_` is a separator, not a digit: it contributes no bits and
                // must not shift the ones after it.
                let digits = crate::syntax::radix_digits(digits);
                let bits = crate::syntax::bits_per_digit(*base) as usize;
                let mut value = words(digits.clone().count() * bits);
                for (index, ch) in digits.rev().enumerate() {
                    let digit = ch.to_digit(crate::syntax::radix_of(*base)).unwrap_or(0);
                    for bit in 0..bits {
                        let pos = index * bits + bit;
                        value[pos / 64] |= u64::from(digit >> bit & 1) << (pos % 64);
                    }
                }
                Some((value, None))
            }
            _ => None,
        }
    }

    /// Preserve the discriminant plane of a metavalue-carrying bit string
    /// alongside its value driver until [`Self::propagate_metavalues`] creates
    /// the target's companion. A raw `Const`/`WideConst` retains only the low
    /// value bit of each element and cannot recover whether that bit was `X`,
    /// `Z`, or another nine-value symbol.
    /// A logic-vector literal's value carrying its metavalues as the explicit
    /// companion, wherever it is read: an `if` branch (`if oe { d } else {
    /// "ZZZZ" }`) lost them, and a disabled tristate driver read `0000`.
    pub(super) fn literal_with_metavalues(&self, e: &ast::Expr, value: Expr) -> Expr {
        let Some(explicit) = self.bit_string_meta(e) else {
            return value;
        };
        self.with_metavalues(&value, explicit, ast::expr_span(e))
    }

    /// `value` with a companion of its own.
    pub(super) fn with_metavalues(
        &self,
        value: &Expr,
        explicit: source_values::ExplicitMeta,
        span: crate::diag::Span,
    ) -> Expr {
        // Its own arena node, which the companion is recorded on: a bound
        // constant stays a bare constant.
        let mut arena = self.source_values.borrow_mut();
        let id = arena.append(value, span, None);
        arena.set_explicit_meta(id, explicit);
        arena.reference(id)
    }

    /// Whether `e` is typed as a scalar logic enum (`Logic`), whose read is
    /// its discriminant rather than one value bit.
    pub(super) fn is_logic_scalar(&self, e: &ast::Expr) -> bool {
        self.logic_scalar(e).is_some()
    }

    /// The logic enum `e` is a scalar of, if it is one.
    pub(super) fn logic_scalar(&self, e: &ast::Expr) -> Option<DefId> {
        let logic = |owner: &DefId| self.encoded_enum_owners.contains(owner);
        // Hardware bodies carry no checked types: a signal says it itself.
        if let Some(id) = expr_path(e).and_then(|path| self.locals.get(&path)) {
            let signal = &self.out.signals[id.0 as usize];
            if !self.out.meta_of.contains_key(&id.0)
                && !self.out.array_element_enums.contains_key(&id.0)
            {
                let element = (signal.enum_type.is_some())
                    .then(|| self.signal_enum(*id))
                    .flatten()
                    .filter(logic);
                if element.is_some() {
                    return element;
                }
            }
        }
        match self.expr_types.get(&ast::expr_span(e)) {
            Some(crate::types::Ty::Named(definition, ..)) => Some(*definition).filter(logic),
            _ => None,
        }
    }

    /// The encoding of the logic enum `element`.
    pub(super) fn enum_encoding(&self, element: DefId) -> Option<&LogicEncoding> {
        self.logic_encoding(&self.free_fns.enum_id_key(element)?)
    }

    /// A discriminant of the logic enum `element`'s value-plane bit: the
    /// encoding's for it (`'X'` reads 0, as a literal's does), not its low
    /// bit.
    pub(super) fn logic_value_bit(
        &self,
        element: DefId,
        discriminant: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let Some(encoding) = self.enum_encoding(element) else {
            return discriminant.clone();
        };
        let mut ones = encoding
            .value_bits
            .iter()
            .filter(|(_, one)| **one)
            .map(|(discriminant, _)| *discriminant)
            .collect::<Vec<_>>();
        ones.sort_unstable();
        ones.into_iter()
            .map(|one| self.source_binary(BinOp::Eq, discriminant, &Expr::Const(one), span))
            .reduce(|any, next| self.source_binary(BinOp::Or, &any, &next, span))
            .unwrap_or(Expr::Const(0))
    }

    /// One concatenation part's width: a `Logic` scalar is one element, not
    /// its 4-bit discriminant (`{l, n}` of an `unsigned<3>` was 7 bits).
    pub(super) fn concat_part_width(&self, part: &ast::Expr) -> u32 {
        if self.is_logic_scalar(part) {
            1
        } else {
            self.ast_width(part)
        }
    }

    /// The companion of a bit string that spells a metavalue.
    pub(super) fn bit_string_meta(&self, e: &ast::Expr) -> Option<source_values::ExplicitMeta> {
        let codes = self.bit_string_words(e)?.1?;
        Some(source_values::ExplicitMeta::of(&codes))
    }

    /// The std-derived encoding for a logic type, which owns the value table
    /// rather than the backend.
    pub(super) fn logic_encoding(&self, ty: &str) -> Option<&LogicEncoding> {
        self.out.logic_encodings.get(ty)
    }

    /// Rewrite every `Expr::Logic(c)` left in the design — those a typed context
    /// (enum signal, comparison counterpart) did not already resolve — to its
    /// position in std's [`Self::default_logic`]. After this the backends see
    /// only `Const`s, so no engine hardcodes what `'0'`/`'Z'`/… mean.
    pub(super) fn normalize_logic_literals(&mut self) {
        let lut = self
            .default_logic()
            .and_then(|owner| self.enum_members_of((owner, None)))
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let arena = self.source_values.get_mut();
        arena.normalize_logic_literals(&lut);
    }

    /// Coerce a driven value to the target's representation: integer
    /// constants become f64 bits when the target signal is `real`.
    /// Resolve a character-literal placeholder against the declared type that
    /// consumes it. A literal has no type of its own, so it lowers to
    /// `Expr::Logic(c)` and whoever uses it decides: `Char` reads it through
    /// the Unicode table (its code point), and an enum with that character as
    /// a variant takes the variant's position. Anything else is left for the
    /// default logic-literal resolution.
    pub(super) fn resolve_char_literal(&self, ty: Option<ImplOwner>, v: Expr) -> Expr {
        let Expr::Logic(c) = v else { return v };
        match ty {
            Some(_) if self.is_kernel(ty, "Char") => Expr::Const(c as u32 as u64),
            Some(en) => self.char_disc_of(c, en).map_or(Expr::Logic(c), Expr::Const),
            None => Expr::Logic(c),
        }
    }

    pub(super) fn coerce_to_target(&self, target: SignalId, expr: Expr) -> Expr {
        let sig = &self.out.signals[target.0 as usize];
        // A char literal assigned to an enum-typed signal takes that variant's
        // position in the enum's *own* declaration (VHDL `T'pos`) — data-driven
        // from shared enum facts, not a hardcoded Logic map, so a user char enum
        // (`enum Color { 'r','g','b' }`) resolves correctly.
        if let (Some(_), Expr::Logic(c)) = (&sig.enum_type, &expr) {
            if let Some(d) = self.signal_char_disc(target, *c) {
                return Expr::Const(d);
            }
        }
        if sig.char {
            if let Expr::Logic(c) = expr {
                return Expr::Const(c as u32 as u64);
            }
        }
        if sig.real {
            self.coerce_real(expr, self.cur_span.unwrap_or(sig.declaration_span))
        } else {
            expr
        }
    }

    /// Whether a lowered expression produces f64-bit (`real`) values.
    /// The type `e` widens to as an operand of a mixed numeric operation
    /// (spec 3.17), unless it is being widened right now.
    pub(super) fn promotion_of(&self, e: &ast::Expr) -> Option<&crate::types::Ty> {
        let span = ast::expr_span(e);
        if self.widening.borrow().contains(&span) {
            return None;
        }
        self.promotions.get(&span)
    }

    /// `e` widened to its promoted type through std's `From<Source>` impl
    /// for that type, inlined with `Self` as the promoted format: a format
    /// that holds every value of `e`'s, so the impl only aligns and extends.
    /// `None` when `e` does not widen.
    pub(super) fn promoted_operand(
        &self,
        e: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let crate::types::Ty::Array {
            len,
            family: Some(family),
            low,
            ..
        } = self.promotion_of(e)?.clone()
        else {
            return None;
        };
        let span = ast::expr_span(e);
        self.widening.borrow_mut().insert(span);
        let result = (|| {
            let source = self.operand_type(e)?;
            let function = self.conversion_impl((family, None), &self.operand_input(source))?;
            let number = |value: i64| {
                let literal = ast::Expr::Int {
                    text: value.unsigned_abs().to_string(),
                    span,
                };
                if value < 0 {
                    ast::Expr::Unary {
                        op: ast::UnOp::Neg,
                        rhs: Box::new(literal),
                        span,
                    }
                } else {
                    literal
                }
            };
            let index = ast::Expr::Range {
                lo: Box::new(number(low + i64::from(len) - 1)),
                hi: Box::new(number(low)),
                span,
            };
            let value = self.inline_in_format(
                function,
                Some(family),
                &index,
                e,
                std::slice::from_ref(e),
                env,
            )?;
            // A word of the format: a sign-extended source carries no bits
            // above it.
            Some(if len < 64 {
                self.source_slice(&value, len - 1, 0, span)
            } else {
                value
            })
        })();
        self.widening.borrow_mut().remove(&span);
        result
    }

    pub(super) fn is_real_expr(&self, e: &Expr) -> bool {
        match e {
            Expr::Canonical { value, .. } => {
                if let Some(real) = self.source_values.borrow().real.get(value).copied() {
                    return real;
                }
                let real = self.is_real_expr(&self.source_node(*value));
                self.source_values.borrow_mut().real.insert(*value, real);
                real
            }
            Expr::Real(_) => true,
            Expr::Current(id) | Expr::Old(id) => self.out.signals[id.0 as usize].real,
            Expr::Binary { op, .. } => {
                matches!(
                    op,
                    BinOp::FAdd
                        | BinOp::FSub
                        | BinOp::FMul
                        | BinOp::FDiv
                        | BinOp::FRem
                        | BinOp::FPow
                )
            }
            Expr::Select { then, els, .. } => self.is_real_expr(then) || self.is_real_expr(els),
            Expr::CCall { f64_ret, .. } => *f64_ret,
            // `real(n)`: an integer converted by value.
            Expr::Unary {
                op: UnOp::IntToReal | UnOp::Real(_),
                ..
            } => true,
            _ => false,
        }
    }

    /// Reinterpret an integer value flowing into a real context (`.re = 10`,
    /// `self.re + 3`, a constant-folded `10 + 0`) as its f64 form: constants
    /// convert, integer arithmetic becomes float arithmetic, selects recurse.
    pub(super) fn coerce_real(&self, e: Expr, span: crate::diag::Span) -> Expr {
        if self.is_real_expr(&e) {
            return e;
        }
        match e {
            Expr::Canonical { value, .. } => {
                if let Some(real) = self
                    .source_values
                    .borrow()
                    .coerced_real
                    .get(&value)
                    .cloned()
                {
                    return real;
                }
                let node = self.source_node(value);
                let span = self.source_values.borrow().ir.values[value.0 as usize].span;
                let real = match node {
                    Expr::Const(_)
                    | Expr::Unary { op: UnOp::Neg, .. }
                    | Expr::Select { .. }
                    | Expr::Binary {
                        op:
                            BinOp::Add
                            | BinOp::SAdd
                            | BinOp::Sub
                            | BinOp::SSub
                            | BinOp::Mul
                            | BinOp::SMul
                            | BinOp::Div
                            | BinOp::Rem
                            | BinOp::SDiv
                            | BinOp::SRem,
                        ..
                    } => self.coerce_real(node, span),
                    // An integer call/read/conversion/bit operation is already
                    // evaluated in its own format. Convert that exact value,
                    // never project/reimport it or reinterpret its bits.
                    _ => self.source_values.borrow_mut().unary(
                        ProcessUnaryOp::IntegerToReal,
                        &e,
                        span,
                    ),
                };
                let real = match self.bind_source_value(Val::Scalar(real), span, None) {
                    Val::Scalar(real) => real,
                    Val::Fields(_) => unreachable!(),
                };
                self.source_values
                    .borrow_mut()
                    .coerced_real
                    .insert(value, real.clone());
                real
            }
            Expr::Const(v) => Expr::Real(v as f64),
            Expr::Current(_) | Expr::Old(_) => {
                self.source_values
                    .borrow_mut()
                    .unary(ProcessUnaryOp::IntegerToReal, &e, span)
            }
            Expr::Unary { op: UnOp::Neg, rhs } => {
                let rhs = self.coerce_real(*rhs, span);
                self.source_binary(BinOp::FSub, &Expr::Real(0.0), &rhs, span)
            }
            Expr::Select { cond, then, els } => {
                let then = self.coerce_real(*then, span);
                let els = self.coerce_real(*els, span);
                self.source_select(&cond, &then, &els, span)
            }
            Expr::Binary { op, lhs, rhs } => {
                let fop = match op {
                    BinOp::Add | BinOp::SAdd => Some(BinOp::FAdd),
                    BinOp::Sub | BinOp::SSub => Some(BinOp::FSub),
                    BinOp::Mul | BinOp::SMul => Some(BinOp::FMul),
                    BinOp::Div | BinOp::SDiv => Some(BinOp::FDiv),
                    BinOp::Rem | BinOp::SRem => Some(BinOp::FRem),
                    _ => None,
                };
                match fop {
                    Some(f) => {
                        let lhs = self.coerce_real(*lhs, span);
                        let rhs = self.coerce_real(*rhs, span);
                        self.source_binary(f, &lhs, &rhs, span)
                    }
                    None => self.source_binary(op, &lhs, &rhs, span),
                }
            }
            e => e,
        }
    }

    /// A unary node, switching negation to float form when the operand is
    /// real. `UnOp::Neg` negates a *word*, and a real carries f64 bits, so
    /// `-2.5` produced the two's-complement of the bit pattern — a different
    /// number entirely, and one that compared unequal to `0.0 - 2.5`.
    pub(super) fn make_unary(&self, op: ast::UnOp, rhs: Expr, span: crate::diag::Span) -> Expr {
        if matches!(op, ast::UnOp::Neg) && self.is_real_expr(&rhs) {
            return self.source_values.borrow_mut().binary(
                BinOp::FSub,
                &Expr::Real(0.0),
                &rhs,
                span,
            );
        }
        let operation = match op {
            ast::UnOp::Neg => ProcessUnaryOp::Neg,
            ast::UnOp::Not => ProcessUnaryOp::Not,
            // A user operator lowers through its impl (`inline_unary`); one
            // that reaches here had none.
            ast::UnOp::Custom { .. } => return Expr::Unknown,
        };
        self.source_values.borrow_mut().unary(operation, &rhs, span)
    }

    /// Build a binary node, switching `+ - * /` to float arithmetic (and
    /// coercing integer constants) when either operand is real. `==`/`!=`
    /// compare f64 bits exactly, which is right once constants are coerced.
    /// Mark a comparison whose operands are metavalue-capable vectors, so the
    /// `numeric_std` rule can be applied once companions exist. Returns the
    /// value unchanged for anything else -- a scalar, an integer, a comparison
    /// on a type that has no metavalue plane.
    pub(super) fn mark_vector_compare(
        &self,
        op: &ast::BinOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        built: Expr,
        env: &HashMap<String, Val>,
    ) -> Expr {
        use ast::BinOp as A;
        if !matches!(op, A::Eq | A::Ne | A::Lt | A::Le | A::Gt | A::Ge) {
            return built;
        }
        let vector = |e: &ast::Expr| {
            self.operand_type(e)
                .is_some_and(|f| self.family_element(f).is_some())
        };
        if !vector(lhs) && !vector(rhs) {
            return built;
        }
        // The metavalue rule reads the operands as written: widening one for
        // a mixed comparison neither makes nor clears an unknown element.
        let spans = [ast::expr_span(lhs), ast::expr_span(rhs)];
        let guarded: Vec<_> = spans
            .into_iter()
            .filter(|span| self.widening.borrow_mut().insert(*span))
            .collect();
        let left = self.lower_scalar_env(lhs, env);
        let right = self.lower_scalar_env(rhs, env);
        for span in guarded {
            self.widening.borrow_mut().remove(&span);
        }
        let mut arena = self.source_values.borrow_mut();
        let left = arena.append(&left, ast::expr_span(lhs), None);
        let right = arena.append(&right, ast::expr_span(rhs), None);
        let span = ast::expr_span(lhs).to(ast::expr_span(rhs));
        let inner = arena.append(&built, span, None);
        let value = arena.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: None,
                kind: ProcessValueKind::MetaCompare {
                    not_equal: matches!(op, A::Ne),
                    operands: vec![left, right],
                    inner,
                },
            },
            None,
        );
        arena.reference(value)
    }

    /// Build a binary IR node, selecting the unsigned, signed or float form from
    /// the operand kinds.
    pub(super) fn make_binary(
        &self,
        op: ast::BinOp,
        lhs: Expr,
        rhs: Expr,
        integer: bool,
        declared: bool,
        span: crate::diag::Span,
    ) -> Expr {
        if self.is_real_expr(&lhs) || self.is_real_expr(&rhs) {
            let (lhs, rhs) = (self.coerce_real(lhs, span), self.coerce_real(rhs, span));
            let op = match op {
                ast::BinOp::Add => BinOp::FAdd,
                ast::BinOp::Sub => BinOp::FSub,
                ast::BinOp::Mul => BinOp::FMul,
                ast::BinOp::Div => BinOp::FDiv,
                ast::BinOp::Rem => BinOp::FRem,
                // Comparisons need ordered float semantics, not integer compare
                // on the bit patterns (which misorders negatives / `±0.0`).
                ast::BinOp::Eq => BinOp::FEq,
                ast::BinOp::Ne => BinOp::FNe,
                ast::BinOp::Lt => BinOp::FLt,
                ast::BinOp::Le => BinOp::FLe,
                ast::BinOp::Gt => BinOp::FGt,
                ast::BinOp::Ge => BinOp::FGe,
                other => match lower_binop(other) {
                    Some(op) => op,
                    None => return Expr::Unknown,
                },
            };
            return self.source_values.borrow_mut().binary(op, &lhs, &rhs, span);
        }
        // Generic/library impl bodies can leave their parameter expressions
        // typed as the kernel default even after substitution. The concrete
        // lowered signal is authoritative: a `signed<N>`, `unsigned<N>`, Bit,
        // enum, or user-newtype signal must keep the implementation's raw
        // vector operations rather than inherit kernel-integer signedness.
        // A declared kernel-integer operand overrides the signal test: what
        // its body happened to read does not change the type it returns.
        let integer = integer
            && (declared
                || !self.has_non_integer_signal(&lhs) && !self.has_non_integer_signal(&rhs));
        let kernel_xor = matches!(&op, ast::BinOp::Custom { symbol, .. } if symbol == "xor");
        match lower_binop(op) {
            Some(op) => {
                let op = if integer {
                    match op {
                        BinOp::Add => BinOp::SAdd,
                        BinOp::Sub => BinOp::SSub,
                        BinOp::Mul => BinOp::SMul,
                        BinOp::Div => BinOp::SDiv,
                        BinOp::Rem => BinOp::SRem,
                        BinOp::Shr => BinOp::AShr,
                        BinOp::Lt => BinOp::SLt,
                        BinOp::Le => BinOp::SLe,
                        BinOp::Gt => BinOp::SGt,
                        BinOp::Ge => BinOp::SGe,
                        op => op,
                    }
                } else {
                    op
                };
                self.source_values.borrow_mut().binary(op, &lhs, &rhs, span)
            }
            // `self xor rhs` in an operator's body: its operands are kernel
            // words there, and `xor`, a std custom operator, has no kernel
            // form, so a custom operator written with it lowered to nothing
            // in hardware (#541). On words it is the bitwise exclusive or.
            // ponytail: `nand`/`nor`/`xnor` need the operand width to
            // complement; they still lower only through their impls.
            None if kernel_xor => {
                self.source_values
                    .borrow_mut()
                    .binary(BinOp::Xor, &lhs, &rhs, span)
            }
            None => Expr::Unknown,
        }
    }

    /// Whether an expression reads a signal that is not a kernel `integer`,
    /// which decides whether signed operators apply.
    pub(super) fn has_non_integer_signal(&self, e: &Expr) -> bool {
        match e {
            Expr::Canonical { value, .. } => {
                if let Some(found) = self.source_values.borrow().non_integer.get(value).copied() {
                    return found;
                }
                let found = self.has_non_integer_signal(&self.source_node(*value));
                self.source_values
                    .borrow_mut()
                    .non_integer
                    .insert(*value, found);
                found
            }
            Expr::MetaCmp { inner, .. } => self.has_non_integer_signal(inner),
            Expr::Current(id) | Expr::Old(id) => !self.out.signals[id.0 as usize].integer,
            Expr::Event(_) => true,
            Expr::Unary { rhs, .. } | Expr::Slice { base: rhs, .. } => {
                self.has_non_integer_signal(rhs)
            }
            Expr::TableLookup { index, .. } => self.has_non_integer_signal(index),
            Expr::CheckedIndex { index, .. } => self.has_non_integer_signal(index),
            Expr::Binary { lhs, rhs, .. } => {
                self.has_non_integer_signal(lhs) || self.has_non_integer_signal(rhs)
            }
            // A select's condition controls which value flows but does not
            // participate in that value's numeric representation.
            Expr::Select { then, els, .. } => {
                self.has_non_integer_signal(then) || self.has_non_integer_signal(els)
            }
            // Argument representations do not determine a foreign call's
            // declared return type.
            Expr::CCall { .. } => false,
            Expr::Const(_)
            | Expr::WideConst(_)
            | Expr::Real(_)
            | Expr::Logic(_)
            | Expr::Unknown => false,
        }
    }

    /// Whether an operand *declares* itself a kernel integer, so the
    /// representation of the signals inside it says nothing about the
    /// operation's signedness.
    ///
    /// `sext(x)` exists to turn a `signed<8>` into a negative kernel value,
    /// and `integer(r)` to truncate a `real` to one. Both are inlined, so the
    /// `signed<8>` (or `real`) signal they read is still visible in the
    /// lowered tree — and the guard below, seeing a non-integer signal, forced
    /// the comparison unsigned. `if sext(x) < 0` was therefore false for every
    /// negative `x`, and `abs(sext(x))` returned 251 for -5.
    ///
    /// This is the reasoning the `CCall` arm of `has_non_integer_signal`
    /// already carries for a foreign call: argument representations do not
    /// determine a declared return type. An inlined siox call is no different.
    pub(super) fn declares_kernel_integer(&self, e: &ast::Expr) -> bool {
        if self.written_is_kernel(self.block_local_type(e).as_ref(), "integer") {
            return true;
        }
        // A parameter of the function being inlined, declared `integer`. The
        // value bound to it may read a `signed<N>` signal (`abs(sext(x))`),
        // and that must not decide the body's signedness either.
        if expr_path(e).is_some_and(|n| self.param_integers.borrow().contains(&n)) {
            return true;
        }
        let ast::Expr::Call { callee, .. } = e else {
            return false;
        };
        // The kernel conversion `integer(x)`, whose whole purpose is to produce
        // a signed kernel value (`integer(r)` truncates a `real`, which may be
        // negative). It reads the real/vector signal it converts, so the signal
        // scan would otherwise force the comparison unsigned. (This needs the
        // matching `fit_signed` on the LLVM side of `RealToInt`: the two are
        // interdependent — a signed compare that zero-extends its operand is no
        // better than an unsigned one.)
        if let ast::Expr::Path(p) = callee.as_ref() {
            if self.is_kernel(self.type_path_owner(p), "integer") {
                return true;
            }
        }
        // A module function whose declared return type is `integer`.
        self.written_is_kernel(
            self.free_fns.get(callee).and_then(|f| f.ret.as_ref()),
            "integer",
        )
    }

    /// Whether a binary operation uses kernel-`integer` semantics, from both
    /// operands.
    pub(super) fn binary_uses_kernel_integer(
        &self,
        lhs_ast: &ast::Expr,
        rhs_ast: &ast::Expr,
    ) -> bool {
        // An explicit kernel-integer declaration is authoritative. In
        // particular, the type table may describe `integer(real_value)` with
        // the source family after inlining; rejecting arrays first made a
        // direct negative comparison unsigned even though assigning the same
        // conversion to an integer local worked.
        if self.declares_kernel_integer(lhs_ast) || self.declares_kernel_integer(rhs_ast) {
            return true;
        }
        let lhs = self.expr_types.get(&ast::expr_span(lhs_ast));
        let rhs = self.expr_types.get(&ast::expr_span(rhs_ast));
        // Literals retain their default `integer` type even when they occur
        // inside an inlined library-vector implementation. A concrete
        // array/newtype operand owns that operation through std; it must not be
        // reinterpreted as a signed kernel-integer operation merely because
        // its other operand happens to be an integer literal.
        if matches!(lhs, Some(crate::types::Ty::Array { .. }))
            || matches!(rhs, Some(crate::types::Ty::Array { .. }))
        {
            return false;
        }
        // A parameter of the function being inlined, declared `integer`. Its
        // recorded type is `Error` (the body is checked without parameters in
        // scope), so without this the declaration is simply not consulted.
        let declared_integer =
            |e: &ast::Expr| expr_path(e).is_some_and(|n| self.param_integers.borrow().contains(&n));
        matches!(lhs, Some(crate::types::Ty::Integer))
            || matches!(rhs, Some(crate::types::Ty::Integer))
            || declared_integer(lhs_ast)
            || declared_integer(rhs_ast)
    }

    /// A comparison on a type with an `Eq`/`Ord` impl (spec 3.25) is a call
    /// of its method: `a == b` is `a.eq(b)`, `a < b` is `a.lt(b)`, and so on.
    /// `None` when the operand type has no such impl, or inside that method's
    /// own body, where the comparisons are the built-in ones.
    pub(super) fn inline_cmp(
        &self,
        op_str: &str,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let (trait_name, method) = comparison_method(op_str)?;
        // A literal on the left compares mirrored, against the other side's
        // impl: `100 < c` is `c > 100`. Read as an `integer` it found no
        // `Ord`, and the built-in compared signed `c` as unsigned.
        // Any constant, not just a bare literal (`(0 - 3) == (a >> 1)`).
        if self.eval_const(lhs, &self.cur_env).is_some()
            && self.is_kernel(self.operand_type(lhs), "integer")
            && self
                .operand_type(rhs)
                .is_some_and(|ty| self.operator_impls(trait_name, ty).is_some())
        {
            let mirrored = match op_str {
                "<" => ">",
                ">" => "<",
                "<=" => ">=",
                ">=" => "<=",
                other => other,
            };
            return self.inline_cmp(mirrored, rhs, lhs, env);
        }
        let ty = self.operand_type(lhs)?;
        self.operator_impls(trait_name, ty)?;
        if self
            .inlining_methods
            .borrow()
            .iter()
            .any(|(owner, name)| *owner == Some(ty) && name == method)
        {
            return None;
        }
        let span = ast::expr_span(lhs);
        let callee = ast::Expr::Field {
            base: Box::new(lhs.clone()),
            field: ast::Ident {
                text: method.to_string(),
                span,
            },
            span,
        };
        match self.lower_method_call(&callee, std::slice::from_ref(rhs), env)? {
            Val::Scalar(value) => Some(value),
            _ => None,
        }
    }

    /// Inline a unary operator impl (`not a`): binds only `self`.
    pub(super) fn inline_unary(
        &self,
        op: &str,
        rhs: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let checked = || match op {
            "-" | "not" => None,
            // A custom operator in an operator's body, as `inline_op`'s.
            _ => self.checked_family(rhs),
        };
        let family = self.operand_type(rhs).or_else(checked)?;
        let function = self.source_unary_operator(op, family)?;
        self.inline_source_operator(
            function,
            ast::expr_span(rhs),
            self.source_operator_operand(rhs, env, self.ast_width(rhs)),
            None,
            HashMap::new(),
        )
    }

    /// Synthesize a total derivation conversion `target(x)` when no explicit
    /// `From` impl exists (spec: derived types §14). Two total cases:
    ///  - enums connected by a derivation chain where every source variant
    ///    exists in the target — representation-identity (base-first
    ///    discriminants), so the value passes through unchanged;
    ///  - a source struct that derives (transitively) from the target struct
    ///    — project onto the inherited fields.
    pub(super) fn derived_conversion(
        &self,
        target: ImplOwner,
        src: Option<ImplOwner>,
        arg: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let src = src?;
        let (to, from) = (target.0, src.0);
        // A newtype over an enum unwrapped (`Mode(im)` of `struct
        // InnerMode(Mode)`) is the enum's own value: the newtype's signal is
        // laid out, and its operand typed, as the enum (#712).
        if src == target
            || self.resolved.kind_of(to) == Some(crate::resolve::DefKind::Enum)
                && self.struct_derives_from(from, to)
        {
            return Some(self.lower_val_env(arg, env));
        }
        // Enum case: chain-connected and source variants subset of target.
        if let (Some(mut sv), Some(tv)) = (self.enum_members_of(src), self.enum_members_of(target))
        {
            let connected = self.enum_ancestor(from, to) || self.enum_ancestor(to, from);
            let total = sv.all(|(name, _)| tv.clone().any(|(other, _)| name == other));
            if connected && total {
                return Some(self.lower_val_env(arg, env)); // identity
            }
            return None;
        }
        // Struct case: project a derived struct onto its base fields by
        // reading the source's per-field signals (a bare struct path isn't
        // itself a Val::Fields).
        if self.struct_derives_from(from, to) {
            let base = expr_path(arg)?;
            let fields = self
                .struct_field_names(to)
                .into_iter()
                .map(|n| {
                    let expr = self
                        .locals
                        .get(&format!("{base}.{n}"))
                        .map(|&id| Expr::Current(id))
                        .unwrap_or(Expr::Unknown);
                    (n, expr)
                })
                .collect();
            return Some(Val::Fields(fields));
        }
        // The other way, a newtype built from its base (`Outer(inner)` of
        // `struct Outer(Inner)`): with no fields of its own it is the
        // base's value, as an enum's is. It lowered to nothing and crashed
        // hardware (#604).
        if self.struct_derives_from(to, from)
            && self
                .structure_of(target)
                .is_some_and(|declaration| declaration.fields.is_empty())
        {
            return Some(self.lower_val_env(arg, env));
        }
        None
    }

    /// Whether enum `anc` is a (transitive) enum-derivation ancestor of `name`.
    pub(super) fn enum_ancestor(&self, ancestor: DefId, mut current: DefId) -> bool {
        let mut seen = HashSet::new();
        while seen.insert(current) {
            let Some(base) = self.free_fns.declarations().enum_base(current) else {
                break;
            };
            if base == ancestor {
                return true;
            }
            current = base;
        }
        false
    }

    /// Whether struct `name` (transitively) derives from `base`, by the
    /// declarations its written bases resolve to.
    pub(super) fn struct_derives_from(&self, name: DefId, base: DefId) -> bool {
        let mut current = name;
        let mut seen = HashSet::new();
        while let Some(s) = self.free_fns.declarations().structure(current) {
            if !seen.insert(current) {
                break;
            }
            let Some(b) = s
                .base
                .as_ref()
                .and_then(|ty| self.free_fns.type_head_id(ty))
            else {
                return false;
            };
            if b == base {
                return true;
            }
            current = b;
        }
        false
    }

    /// A struct type's full (inherited + own) field names, base chain first.
    pub(super) fn struct_field_names(&self, owner: DefId) -> Vec<String> {
        self.struct_field_names_at(owner, &mut HashSet::new())
    }

    /// Cycle-safe, like [`Self::struct_derives_from`]: a cyclic derivation is
    /// reported by resolve, but lowering still runs best-effort.
    pub(super) fn struct_field_names_at(
        &self,
        owner: DefId,
        seen: &mut HashSet<DefId>,
    ) -> Vec<String> {
        if !seen.insert(owner) {
            return Vec::new();
        }
        let Some(s) = self.free_fns.declarations().structure(owner) else {
            return Vec::new();
        };
        let mut out = match s
            .base
            .as_ref()
            .and_then(|ty| self.free_fns.type_head_id(ty))
        {
            Some(b) => self.struct_field_names_at(b, seen),
            None => Vec::new(),
        };
        out.extend(s.fields.iter().map(|f| f.name.text.clone()));
        seen.remove(&owner);
        out
    }
}

/// The comparison trait (`Eq`/`Ord`) and method a comparison operator calls.
pub(crate) fn comparison_method(op: &str) -> Option<(&'static str, &'static str)> {
    Some(match op {
        "==" => ("Eq", "eq"),
        "!=" => ("Eq", "ne"),
        "<" => ("Ord", "lt"),
        "<=" => ("Ord", "le"),
        ">" => ("Ord", "gt"),
        ">=" => ("Ord", "ge"),
        _ => return None,
    })
}
