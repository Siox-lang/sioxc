//! The value arena's side of [`logic_planes`](crate::ir::logic_planes).

use super::*;
use crate::ir::logic_planes::{self, every_code, Elementwise, Packed, PlaneOps};
use crate::ir::storage::companion_width;

/// Plane operations as arena nodes, over `width` bits.
struct ArenaPlanes<'a> {
    values: &'a mut SourceValues,
    width: u32,
    span: crate::diag::Span,
}

impl ArenaPlanes<'_> {
    fn binary(&mut self, operation: BinOp, left: &Expr, right: &Expr) -> Expr {
        self.values.binary(operation, left, right, self.span)
    }
}

impl PlaneOps for ArenaPlanes<'_> {
    type Value = Expr;

    /// A plane's natural width grows with every shift that built it, and a
    /// node is emitted once per width it is read at: planes left to drift
    /// from 446 to 449 bits emitted each product five times over.
    fn fit(&mut self, value: &Expr) -> Expr {
        self.values.at_width(value, self.width, self.span)
    }

    fn constant(&mut self, words: Vec<u64>) -> Expr {
        words_const(words)
    }

    fn words(&self, value: &Expr) -> Option<Vec<u64>> {
        self.values.words(value)
    }

    fn and(&mut self, left: &Expr, right: &Expr) -> Expr {
        self.binary(BinOp::And, left, right)
    }

    fn or(&mut self, left: &Expr, right: &Expr) -> Expr {
        self.binary(BinOp::Or, left, right)
    }

    fn xor(&mut self, left: &Expr, right: &Expr) -> Expr {
        self.binary(BinOp::Xor, left, right)
    }

    /// A left shift reads its operand at the width it shifts into, one more
    /// build of it for each amount, unless that is fixed.
    fn shl(&mut self, value: &Expr, amount: u32) -> Expr {
        let value = self.fit(value);
        let shifted = self.binary(BinOp::Shl, &value, &Expr::Const(u64::from(amount)));
        self.fit(&shifted)
    }

    fn shr(&mut self, value: &Expr, amount: u32) -> Expr {
        self.binary(BinOp::Shr, value, &Expr::Const(u64::from(amount)))
    }
}

impl SourceValues {
    /// The words of a constant.
    pub(in crate::ir::lower) fn words(&self, value: &Expr) -> Option<Vec<u64>> {
        match value {
            Expr::Const(value) => Some(vec![*value]),
            Expr::WideConst(words) => Some(words.clone()),
            Expr::Canonical { value, .. } => match &self.ir.values[value.0 as usize].kind {
                ProcessValueKind::Number(ProcessNumber::Integer(words)) => Some(words.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    fn planes(&mut self, elements: u32, span: crate::diag::Span) -> ArenaPlanes<'_> {
        ArenaPlanes {
            values: self,
            width: companion_width(elements).unwrap_or(u32::MAX),
            span,
        }
    }

    /// Whether any of `elements` elements of `meta` holds an unknown.
    pub(in crate::ir::lower) fn unknown_elements(
        &mut self,
        meta: &Expr,
        elements: u32,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        let mut planes = self.planes(elements, span);
        match logic_planes::unknown_plane(
            &mut planes,
            meta,
            every_code(encoding),
            elements,
            encoding,
        ) {
            Some(unknown) => self.binary(BinOp::Ne, &unknown, &Expr::Const(0), span),
            None => Expr::Const(0),
        }
    }

    /// The read as a number of `elements` with the value plane `value` and
    /// the companion `meta`.
    pub(in crate::ir::lower) fn number_plane(
        &mut self,
        value: &Expr,
        meta: &Expr,
        elements: u32,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        let mut planes = self.planes(elements, span);
        let input = Packed { value, meta };
        let holds = every_code(encoding);
        let number = logic_planes::number_plane(&mut planes, input, holds, elements, encoding);
        self.at_width(&number, elements, span)
    }

    /// The codes of `expression` over `elements` elements, given each
    /// input's value plane and companion.
    pub(in crate::ir::lower) fn elementwise_planes(
        &mut self,
        expression: &Elementwise<ElementInput>,
        inputs: &[(Expr, Expr)],
        elements: u32,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let inputs = inputs.iter().map(|(value, meta)| Packed { value, meta });
        let inputs = inputs.collect::<Vec<_>>();
        let mut planes = self.planes(elements, span);
        let meta = logic_planes::companion(&mut planes, expression, &inputs, elements, encoding)?;
        let value = logic_planes::value_plane(&mut planes, expression, &inputs, elements, encoding);
        Some(match value {
            Some(value) => self.codes_of(&value, &meta, elements, span),
            None => meta,
        })
    }

    /// The codes `expression` gives where its `inputs`, values of `width`
    /// bits, hold interleaved codes as `layout` places them: at the same
    /// places. `None` when a result is no code the layout holds.
    pub(in crate::ir::lower) fn interleaved_codes(
        &mut self,
        expression: &Elementwise<ElementInput>,
        inputs: &[Expr],
        width: u32,
        layout: &logic_planes::Interleaved,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let mut planes = ArenaPlanes {
            values: self,
            width,
            span,
        };
        let inputs = inputs.iter().collect::<Vec<_>>();
        let codes = logic_planes::interleaved_codes(&mut planes, expression, &inputs, layout)?;
        Some(self.at_width(&codes, width, span))
    }

    /// What `value` is known to give per element; its own whole value if its
    /// companion is its own rather than its operands'.
    pub(in crate::ir::lower) fn known_elementwise(
        &self,
        value: ProcessValueId,
        elements: u32,
        encoding: &LogicEncoding,
    ) -> Option<Elementwise<ElementInput>> {
        if self.explicit_meta.contains_key(&value)
            || self.merge_meta.contains_key(&value)
            || self.slice_merges.contains_key(&value)
            || self.dynamic_merges.contains_key(&value)
            || self.disjoint_joins.contains(&value)
        {
            let input = ElementInput(self.reference(value));
            return Some(Elementwise::input(input, every_code(encoding)));
        }
        self.elementwise.get(&(value, elements)).cloned()
    }
}

/// An input of an element-wise expression, equal to another that reads the
/// same place or is the same value.
#[derive(Clone)]
pub(in crate::ir::lower) struct ElementInput(pub(in crate::ir::lower) Expr);

impl PartialEq for ElementInput {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Expr::Canonical { value, .. }, Expr::Canonical { value: other, .. }) => value == other,
            (Expr::Current(signal), Expr::Current(other))
            | (Expr::Old(signal), Expr::Old(other)) => signal == other,
            (Expr::Const(value), Expr::Const(other)) => value == other,
            (Expr::WideConst(words), Expr::WideConst(other)) => words == other,
            _ => false,
        }
    }
}
