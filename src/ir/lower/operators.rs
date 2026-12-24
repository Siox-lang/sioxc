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

    /// A char literal's value in enum `en` — its position in that enum's own
    /// declaration (VHDL `T'pos`), from shared enum facts. Char variants are keyed
    /// with quotes (`'g'`). `None` if `en` has no such variant.
    #[cfg(test)]
    pub(super) fn char_disc(&self, ch: char, en: &str) -> Option<u64> {
        self.enum_variant(en, &format!("'{ch}'"))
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
        let codes = (text.chars().rev())
            .map(|ch| {
                element
                    .and_then(|element| self.char_disc_of(ch, (element, None)))
                    .unwrap_or(0)
            })
            .collect();
        self.element_code_words(codes, element)
    }

    /// The words of the value bits of elements with these codes, the lowest
    /// first, and the codes where those bits do not tell them.
    pub(super) fn element_code_words(
        &self,
        codes: Vec<u64>,
        element: Option<DefId>,
    ) -> (Vec<u64>, Option<Vec<u64>>) {
        let encoding = element.and_then(|element| self.enum_encoding(element));
        let mut value = vec![0u64; codes.len().div_ceil(64).max(1)];
        let mut metavalue = false;
        for (position, code) in codes.iter().enumerate() {
            let bit = encoding.and_then(|encoding| encoding.value_bit(*code));
            value[position / 64] |= bit.unwrap_or(0) << (position % 64);
            metavalue |= encoding.is_some_and(|encoding| !encoding.binary.contains(code));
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

    /// The encoding of the logic enum `element`.
    pub(super) fn enum_encoding(&self, element: DefId) -> Option<&LogicEncoding> {
        self.logic_encoding(&self.free_fns.enum_id_key(element)?)
    }

    /// The std-derived encoding for a logic type, which owns the value table
    /// rather than the backend.
    pub(super) fn logic_encoding(&self, ty: &str) -> Option<&LogicEncoding> {
        self.out.logic_encodings.get(ty)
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
                        | BinOp::FCall(_)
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
}
