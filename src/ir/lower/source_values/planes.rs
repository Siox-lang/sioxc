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

#[cfg(test)]
mod tests {
    use super::super::reconstruct::tests::evaluate;
    use super::*;

    const ZERO: u64 = 0;
    const ONE: u64 = 1;
    const X: u64 = 3;
    const U: u64 = 4;
    const L: u64 = 6;
    const H: u64 = 7;

    /// std's `Logic`: `'0' '1' 'Z' 'X' 'U' 'W' 'L' 'H' '-'`.
    fn logic() -> LogicEncoding {
        LogicEncoding {
            value_bits: (0..9)
                .map(|code| (code, code == ONE || code == H))
                .collect(),
            binary: [ZERO, ONE].into(),
            unknown: [2, X, U, 5, 8].into(),
            ..Default::default()
        }
    }

    fn std_table(op: BinOp) -> HashMap<(u64, u64), u64> {
        let read = |code| match code {
            ZERO | L => Some(ZERO),
            ONE | H => Some(ONE),
            _ => None,
        };
        let cell = |left: u64, right: u64| match (op, read(left), read(right)) {
            (BinOp::And, Some(ZERO), _) | (BinOp::And, _, Some(ZERO)) => ZERO,
            (BinOp::Or, Some(ONE), _) | (BinOp::Or, _, Some(ONE)) => ONE,
            (BinOp::And, Some(a), Some(b)) => a & b,
            (BinOp::Or, Some(a), Some(b)) => a | b,
            (_, Some(a), Some(b)) => a ^ b,
            _ if left == U || right == U => U,
            _ => X,
        };
        (0..9)
            .flat_map(|left| (0..9).map(move |right| (left, right)))
            .map(|(left, right)| ((left, right), cell(left, right)))
            .collect()
    }

    fn digital(arena: &SourceValues, expression: &Expr) -> Expr {
        match expression {
            Expr::Canonical { value, .. } => {
                crate::ir::derive::materialize_digital_expression(&arena.ir, *value).unwrap()
            }
            other => other.clone(),
        }
    }

    /// Codes as a value plane and a companion, a clean element's nibble zero.
    /// An unknown's value bit is arbitrary: `noise` picks it.
    fn packed(codes: &[u64], noise: bool) -> (u64, u64) {
        codes
            .iter()
            .enumerate()
            .fold((0, 0), |(value, meta), (index, &code)| {
                let bit = match code {
                    ZERO | L => 0,
                    ONE | H => 1,
                    _ => u64::from(noise),
                };
                let nibble = if code == ZERO || code == ONE { 0 } else { code };
                (value | bit << index, meta | nibble << (4 * index))
            })
    }

    /// The companion of `left op right`, `op` by its table.
    fn table_planes(
        arena: &mut SourceValues,
        operands: [(Expr, Expr); 2],
        elements: u32,
        table: &HashMap<(u64, u64), u64>,
    ) -> Expr {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let encoding = logic();
        let inputs = [0, 1].map(|side| ElementInput(Expr::Current(SignalId(side))));
        let [left, right] = inputs
            .clone()
            .map(|input| Elementwise::input(input, every_code(&encoding)));
        let expression = Elementwise::binary(table, [&left, &right], inputs, &encoding);
        let companion = arena
            .elementwise_planes(&expression, &operands, elements, &encoding, span)
            .expect("any four-bit encoding fits a plan");
        digital(arena, &companion)
    }

    /// Every cell of every table, at each position of an odd element count,
    /// against any operand and against ones the plan can fold.
    #[test]
    fn table_planes_give_every_cell_of_std_tables() {
        // Its values are written out as a companion that is not grouped.
        if crate::ir::storage::GROUPED {
            return;
        }
        const ELEMENTS: u32 = 5;
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let signal = |id| Expr::Current(SignalId(id));
        for op in [BinOp::And, BinOp::Or, BinOp::Xor] {
            let table = std_table(op);
            let check = |right: Option<u64>| {
                let mut arena = SourceValues::default();
                // Signal 2 carries the right value in bits 0..5, its companion
                // from bit 8.
                let shifted = arena.binary(BinOp::Shr, &signal(2), &Expr::Const(8), span);
                let operand = match right {
                    Some(bits) => (Expr::Const(bits), Expr::Const(0)),
                    None => (signal(2), shifted),
                };
                let operands = [(signal(0), signal(1)), operand];
                let companion = table_planes(&mut arena, operands, ELEMENTS, &table);
                for left in 0..9 {
                    for other in 0..9 {
                        for noise in [false, true] {
                            let codes = |start: u64| {
                                (0..u64::from(ELEMENTS))
                                    .map(|index| (start + index) % 9)
                                    .collect::<Vec<_>>()
                            };
                            let lefts = codes(left);
                            let rights = match right {
                                Some(bits) => (0..ELEMENTS).map(|i| bits >> i & 1).collect(),
                                None => codes(other),
                            };
                            let (value, meta) = packed(&lefts, noise);
                            let (right_value, right_meta) = packed(&rights, !noise);
                            let frame = [value, meta, right_value | right_meta << 8];
                            let expected = (0..ELEMENTS as usize)
                                .map(|index| {
                                    let result = table[&(lefts[index], rights[index])];
                                    let nibble = if result <= ONE { 0 } else { result };
                                    nibble << (4 * index)
                                })
                                .sum::<u64>();
                            assert_eq!(
                                evaluate(&companion, &[frame; 2]),
                                expected,
                                "{op:?} {lefts:?} {rights:?}"
                            );
                        }
                    }
                }
            };
            for right in [None, Some(0), Some(0b11111), Some(0b01101)] {
                check(right);
            }
        }
    }

    #[test]
    fn unknown_elements_finds_each_unknown_code() {
        // Its values are written out as a companion that is not grouped.
        if crate::ir::storage::GROUPED {
            return;
        }
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let encoding = logic();
        let mut arena = SourceValues::default();
        let unknown = arena.unknown_elements(&Expr::Current(SignalId(1)), 5, &encoding, span);
        let unknown = digital(&arena, &unknown);
        for code in 0..9 {
            for index in 0..5 {
                let meta = 0x6_6666 & !(0xF << (4 * index)) | code << (4 * index);
                assert_eq!(
                    evaluate(&unknown, &[[0, meta, 0]; 2]),
                    u64::from(encoding.unknown.contains(&code)),
                    "{code} at {index}"
                );
            }
        }
    }

    /// More groups than a minimal cover is searched for: every unknown code
    /// is a case of its own.
    #[test]
    fn a_table_telling_every_code_apart_still_fits() {
        // Its values are written out as a companion that is not grouped.
        if crate::ir::storage::GROUPED {
            return;
        }
        let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
        let table = (0..9)
            .flat_map(|left| (0..9).map(move |right| (left, right)))
            .map(|(left, right)| ((left, right), if left <= ONE { right } else { left }))
            .collect::<HashMap<_, _>>();
        let mut arena = SourceValues::default();
        let right_meta = arena.binary(
            BinOp::Shr,
            &Expr::Current(SignalId(2)),
            &Expr::Const(8),
            span,
        );
        let signal = |id| Expr::Current(SignalId(id));
        let operands = [(signal(0), signal(1)), (signal(2), right_meta)];
        let companion = table_planes(&mut arena, operands, 1, &table);
        for (&(left, right), &result) in &table {
            let (value, meta) = packed(&[left], false);
            let (right_value, right_meta) = packed(&[right], true);
            let frame = [value, meta, right_value | right_meta << 8];
            let expected = if result <= ONE { 0 } else { result };
            assert_eq!(
                evaluate(&companion, &[frame; 2]),
                expected,
                "{left} {right}"
            );
        }
    }
}
