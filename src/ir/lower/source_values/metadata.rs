//! Canonical companion-plane construction from source-owned logic encodings.

use super::super::element_order::bits_of;
use super::*;
use crate::ir::storage::{group_mask, group_parts, CODE_BITS, CODE_GROUPS, GROUPED, GROUP_BITS};

impl SourceValues {
    /// Project storage bits without turning a physical 0/1 into an enum value.
    pub(in crate::ir::lower) fn raw_slice(
        &mut self,
        base: &Expr,
        high: u32,
        low: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let result = self.slice(base, high, low, span);
        if high == low {
            let Expr::Canonical { value, .. } = result else {
                unreachable!()
            };
            self.raw_bits.insert(value);
        }
        result
    }

    pub(in crate::ir::lower) fn disc_in(
        &mut self,
        discriminant: &Expr,
        members: &HashSet<u64>,
        span: crate::diag::Span,
    ) -> Expr {
        let value = self.append(discriminant, span, None);
        let discriminant = self.reference(value);
        let mut members = members.iter().copied().collect::<Vec<_>>();
        members.sort_unstable();
        let mut result = None;
        for member in members {
            let equal = self.binary(BinOp::Eq, &discriminant, &Expr::Const(member), span);
            result = Some(match result {
                Some(previous) => self.binary(BinOp::Or, &previous, &equal, span),
                None => equal,
            });
        }
        result.unwrap_or(Expr::Const(0))
    }

    pub(in crate::ir::lower) fn value_bit(
        &mut self,
        discriminant: &Expr,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        let value = self.append(discriminant, span, None);
        let discriminant = self.reference(value);
        let mut result = Expr::Const(0);
        let mut entries = encoding.value_bits.iter().collect::<Vec<_>>();
        entries.sort_by_key(|(disc, _)| **disc);
        for (&disc, &value) in entries.into_iter().rev() {
            let equal = self.binary(BinOp::Eq, &discriminant, &Expr::Const(disc), span);
            result = self.select(&equal, &Expr::Const(u64::from(value)), &result, span);
        }
        result
    }

    pub(in crate::ir::lower) fn binary_table(
        &mut self,
        left: &Expr,
        right: &Expr,
        table: &HashMap<(u64, u64), u64>,
        span: crate::diag::Span,
    ) -> Expr {
        let (words, side) = packed_logic_binary_table(table);
        let row = self.binary(BinOp::Mul, left, &Expr::Const(side), span);
        let cell = self.binary(BinOp::Add, &row, right, span);
        let offset = self.binary(BinOp::Mul, &cell, &Expr::Const(u64::from(CODE_BITS)), span);
        let shifted = self.binary(BinOp::Shr, &words_const(words), &offset, span);
        self.raw_slice(&shifted, CODE_BITS - 1, 0, span)
    }

    /// The number the source gives the variant that `code` holds.
    pub(in crate::ir::lower) fn source_number(
        &mut self,
        code: &Expr,
        numbers: &HashMap<u64, u64>,
        span: crate::diag::Span,
    ) -> Expr {
        if let Expr::Const(code) = code {
            return Expr::Const(numbers.get(code).copied().unwrap_or(*code));
        }
        let (words, bits) = crate::ir::storage::number_table(numbers);
        let offset = self.binary(BinOp::Mul, code, &Expr::Const(u64::from(bits)), span);
        let shifted = self.binary(BinOp::Shr, &words_const(words), &offset, span);
        self.raw_slice(&shifted, bits - 1, 0, span)
    }

    /// The code of element `index` of `elements` that have the codes `codes`
    /// and the value plane `value`.
    pub(in crate::ir::lower) fn code_element(
        &mut self,
        value: &Expr,
        codes: &Expr,
        (elements, index): (u32, u32),
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        let element = self.companion_slice(codes, CODE_GROUPS, elements, (index, index), span);
        if GROUPED {
            return element;
        }
        let bit = self.raw_slice(value, index, index, span);
        self.element_code(&bit, &element, encoding, span)
    }

    /// The code of an element from its bit of the value plane and its
    /// companion.
    pub(in crate::ir::lower) fn element_code(
        &mut self,
        bit: &Expr,
        meta: &Expr,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        if GROUPED {
            return self.side_by_side(vec![(bit.clone(), 0), (meta.clone(), 1)], span);
        }
        let binary = self.disc_in(meta, &encoding.binary, span);
        let is_meta = self.binary(BinOp::Eq, &binary, &Expr::Const(0), span);
        let low = encoding.binary_value(false).unwrap_or(0);
        let high = encoding.binary_value(true).unwrap_or(low);
        let binary_value = self.select(bit, &Expr::Const(high), &Expr::Const(low), span);
        self.select(&is_meta, meta, &binary_value, span)
    }

    /// The codes of one element of this code.
    pub(in crate::ir::lower) fn element_companion(
        &mut self,
        code: &Expr,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        if GROUPED {
            return code.clone();
        }
        let binary = self.disc_in(code, &encoding.binary, span);
        self.select(&binary, &Expr::Const(0), code, span)
    }

    /// The codes of `elements` that have the value plane `value` and the
    /// companion `meta`.
    pub(in crate::ir::lower) fn codes_of(
        &mut self,
        value: &Expr,
        meta: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        if !GROUPED {
            return meta.clone();
        }
        let plane = self.stored_plane(value, elements, span);
        let codes = self.side_by_side(vec![(plane.clone(), 0), (meta.clone(), elements)], span);
        if let Expr::Canonical { value, .. } = &codes {
            self.stored_codes
                .insert(*value, (plane, meta.clone(), elements));
        }
        codes
    }

    /// `value` as the value plane of `elements` that is stored: not the number
    /// a read of it is.
    pub(in crate::ir::lower) fn stored_plane(
        &mut self,
        value: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let plane = self.at_width(value, elements, span);
        if let Expr::Canonical { value, .. } = plane {
            self.raw_bits.insert(value);
        }
        plane
    }

    /// The value plane and the companion that are stored for the codes `codes`
    /// of `elements`, `value` being their value plane.
    pub(in crate::ir::lower) fn stored_of(
        &mut self,
        value: &Expr,
        codes: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> (Expr, Expr) {
        if !GROUPED {
            return (value.clone(), codes.clone());
        }
        // Codes that were stored so are stored on as they are.
        if let Expr::Canonical { value, .. } = codes {
            if let Some((plane, meta, _)) =
                (self.stored_codes.get(value)).filter(|stored| stored.2 == elements)
            {
                return (plane.clone(), meta.clone());
            }
        }
        let bits = elements * CODE_GROUPS;
        if let Some(words) = self.words(codes).filter(|_| elements != 0) {
            let part = |high, low| words_const(bits_of(&words, high, low));
            return (part(elements - 1, 0), part(bits - 1, elements));
        }
        let codes = self.at_width(codes, bits, span);
        let meta = self.binary(BinOp::Shr, &codes, &Expr::Const(u64::from(elements)), span);
        (self.at_width(&codes, elements, span), meta)
    }

    /// Of `elements` in `groups`, what the elements `high..=low` have.
    pub(in crate::ir::lower) fn companion_slice(
        &mut self,
        meta: &Expr,
        groups: u32,
        elements: u32,
        (high, low): (u32, u32),
        span: crate::diag::Span,
    ) -> Expr {
        let parts = group_parts(groups, elements, low, high - low + 1);
        let parts: Vec<_> = parts
            .map(|part| {
                let bits = self.raw_slice(meta, part.whole + part.width - 1, part.whole, span);
                (bits, part.alone)
            })
            .collect();
        self.side_by_side(parts, span)
    }

    /// What `elements` in `groups` have, of which `width` have `meta` from
    /// `low` on and the rest are `'0'`.
    pub(in crate::ir::lower) fn companion_place(
        &mut self,
        meta: &Expr,
        groups: u32,
        width: u32,
        elements: u32,
        low: u32,
        span: crate::diag::Span,
    ) -> Expr {
        // Masked, not sliced: a slice of a signal reads as a part of it.
        let parts: Vec<_> = group_parts(groups, elements, low, width)
            .map(|part| {
                let bits = match part.alone {
                    0 => meta.clone(),
                    by => self.binary(BinOp::Shr, meta, &Expr::Const(u64::from(by)), span),
                };
                let ones = words_const(low_bits(part.width));
                (self.binary(BinOp::And, &bits, &ones, span), part.whole)
            })
            .collect();
        self.side_by_side(parts, span)
    }

    /// `base`, the codes of `elements`, with those of the `width` elements
    /// from `low` on replaced by `meta`.
    pub(in crate::ir::lower) fn companion_replace(
        &mut self,
        base: &Expr,
        meta: &Expr,
        width: u32,
        elements: u32,
        low: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let all = group_mask(CODE_GROUPS, elements, 0, elements);
        let written = group_mask(CODE_GROUPS, elements, low, width);
        let keep = all
            .iter()
            .zip(&written)
            .map(|(all, written)| all & !written);
        let kept = self.binary(BinOp::And, base, &words_const(keep.collect()), span);
        let placed = self.companion_place(meta, CODE_GROUPS, width, elements, low, span);
        self.binary(BinOp::Or, &kept, &placed, span)
    }

    /// The codes of `from` elements as those of `to`: the elements above are
    /// cut off, or `'0'`.
    pub(in crate::ir::lower) fn companion_resize(
        &mut self,
        meta: &Expr,
        from: u32,
        to: u32,
        span: crate::diag::Span,
    ) -> Expr {
        // Not grouped, the elements are in order whatever their count.
        if !GROUPED || from == to {
            meta.clone()
        } else if from > to {
            self.companion_slice(meta, CODE_GROUPS, from, (to - 1, 0), span)
        } else {
            self.companion_place(meta, CODE_GROUPS, from, to, 0, span)
        }
    }

    /// Each of the `groups` that `elements` have in `meta`.
    pub(in crate::ir::lower) fn companion_groups(
        &mut self,
        meta: &Expr,
        groups: u32,
        elements: u32,
        span: crate::diag::Span,
    ) -> Vec<Expr> {
        if groups == 1 {
            return vec![meta.clone()];
        }
        let width = elements * GROUP_BITS;
        (0..groups)
            .map(|group| self.raw_slice(meta, (group + 1) * width - 1, group * width, span))
            .collect()
    }

    /// What `elements` have in these groups.
    pub(in crate::ir::lower) fn companion_of_groups(
        &mut self,
        groups: Vec<Expr>,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let width = elements * GROUP_BITS;
        let cut = groups.len() > 1;
        let groups = (0..).zip(groups).map(|(group, bits)| match cut {
            true => (self.at_width(&bits, width, span), group * width),
            false => (bits, 0),
        });
        let groups = groups.collect();
        self.side_by_side(groups, span)
    }

    /// What `elements` have in `groups`, shifted by `amount` elements.
    pub(in crate::ir::lower) fn companion_shift(
        &mut self,
        operation: BinOp,
        meta: &Expr,
        (groups, elements): (u32, u32),
        amount: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let amount = self.companion_offset(amount, span);
        let groups = self.companion_groups(meta, groups, elements, span);
        let groups = groups.iter();
        let groups = groups.map(|group| self.binary(operation, group, &amount, span));
        let groups = groups.collect();
        self.companion_of_groups(groups, elements, span)
    }

    /// Where a group has the element at `position`.
    pub(in crate::ir::lower) fn companion_offset(
        &mut self,
        position: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        match GROUP_BITS {
            1 => position.clone(),
            bits => self.binary(BinOp::Mul, position, &Expr::Const(u64::from(bits)), span),
        }
    }

    /// Values that share no bit, each moved up to its place.
    fn side_by_side(&mut self, parts: Vec<(Expr, u32)>, span: crate::diag::Span) -> Expr {
        let mut joined = None;
        for (bits, at) in parts {
            let placed = match at {
                0 => bits,
                _ => self.binary(BinOp::Shl, &bits, &Expr::Const(u64::from(at)), span),
            };
            joined = Some(match joined {
                Some(lower) => self.binary(BinOp::Or, &lower, &placed, span),
                None => placed,
            });
        }
        joined.unwrap_or(Expr::Const(0))
    }
}

/// The words with the lowest `bits` set.
fn low_bits(bits: u32) -> Vec<u64> {
    let mut words = vec![u64::MAX; bits.div_ceil(64).max(1) as usize];
    if !bits.is_multiple_of(64) {
        *words.last_mut().expect("a word") = (1 << (bits % 64)) - 1;
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_logic_tables_keep_shared_operands_and_compact_without_projection() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 10..20);
        let mut arena = SourceValues::default();
        let input = arena.import_test_fragment(
            &Expr::CCall {
                name: "read_disc".into(),
                args: vec![],
                f64_args: vec![],
                integer_args: vec![],
                f64_ret: false,
                integer_ret: true,
                c_args: Vec::new(),
                c_ret: None,
            },
            span,
            Some(crate::types::Ty::Integer),
        );
        let operand = arena.reference(input);
        let binary = arena.binary_table(&operand, &operand, &[((4, 9), 6)].into(), span);
        let Expr::Canonical { value: binary, .. } = binary else {
            unreachable!()
        };
        let before = arena.ir.values[input.0 as usize].clone();
        let mut tables = Vec::new();
        arena.compact_lookups(&mut tables, &mut HashMap::new());
        let ProcessValueKind::TableLookup { table, index } =
            arena.ir.values[binary.0 as usize].kind
        else {
            panic!("binary table must become a canonical lookup");
        };
        assert_eq!(tables[table.0].values[49], 6);
        let ProcessValueKind::Binary {
            operation: ProcessBinaryOp::Add,
            left,
            right,
        } = arena.ir.values[index.0 as usize].kind
        else {
            unreachable!()
        };
        assert_eq!(right, input);
        assert!(matches!(arena.ir.values[left.0 as usize].kind,
            ProcessValueKind::Binary { operation: ProcessBinaryOp::Mul, left, .. } if left == input));
        assert_eq!(arena.ir.values[input.0 as usize], before);
        assert_eq!(
            arena
                .ir
                .values
                .iter()
                .filter(|value| matches!(value.kind, ProcessValueKind::ForeignCall { .. }))
                .count(),
            1
        );
        assert!(arena.ir.validate(0).is_empty());
    }
}
