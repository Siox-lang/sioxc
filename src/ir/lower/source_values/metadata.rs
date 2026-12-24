//! Canonical companion-plane construction from source-owned logic encodings.

use super::*;
use crate::ir::storage::{group_mask, group_parts, CODE_BITS, CODE_GROUPS, GROUPS};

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

    /// The code of element `index` of `elements` that have the codes `codes`.
    pub(in crate::ir::lower) fn code_element(
        &mut self,
        codes: &Expr,
        (elements, index): (u32, u32),
        span: crate::diag::Span,
    ) -> Expr {
        self.companion_slice(codes, CODE_GROUPS, elements, (index, index), span)
    }

    /// The code of an element from its bit of the value plane and its
    /// companion.
    pub(in crate::ir::lower) fn element_code(
        &mut self,
        bit: &Expr,
        meta: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        self.side_by_side(vec![(bit.clone(), 0), (meta.clone(), 1)], span)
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
        let plane = self.stored_plane(value, elements, span);
        self.paired(plane, meta.clone(), elements, span)
    }

    /// The codes of a read of all `elements` of a signal, `meta` being the
    /// read of its companion: the read is the value plane as it is stored.
    pub(in crate::ir::lower) fn read_codes(
        &mut self,
        read: &Expr,
        meta: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let plane = self.stored_plane(read, elements, span);
        if let Expr::Canonical { value, .. } = &plane {
            self.read_planes.insert(*value);
        }
        self.paired(plane, meta.clone(), elements, span)
    }

    /// Codes of `elements` that are `then` where `condition` holds and
    /// `other` where it does not: chosen apart in their value plane and
    /// companion when both were put together from them.
    pub(in crate::ir::lower) fn codes_select(
        &mut self,
        condition: &Expr,
        then: &Expr,
        other: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let apart = (self.whole_codes(then, CODE_GROUPS, elements)).zip(self.whole_codes(
            other,
            CODE_GROUPS,
            elements,
        ));
        let Some(((then_plane, then_meta), (other_plane, other_meta))) = apart else {
            return self.select(condition, then, other, span);
        };
        let plane = self.select(condition, &then_plane, &other_plane, span);
        let meta = self.select(condition, &then_meta, &other_meta, span);
        self.paired(plane, meta, elements, span)
    }

    /// The codes of `elements` that have the value plane `value` and nothing
    /// in their companion.
    pub(in crate::ir::lower) fn plane_codes(
        &mut self,
        value: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let plane = self.stored_plane(value, elements, span);
        self.paired(plane, Expr::Const(0), elements, span)
    }

    /// The codes of `elements` that have the value plane of `value` and the
    /// companion of `codes`.
    pub(in crate::ir::lower) fn with_plane(
        &mut self,
        value: &Expr,
        codes: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let (_, meta) = self.stored_of(codes, elements, span);
        let plane = self.stored_plane(value, elements, span);
        self.paired(plane, meta, elements, span)
    }

    /// Codes of `elements` put together from a value plane as it is stored
    /// and a companion. What moves or cuts their elements does so to each
    /// of the two, so that a part of the codes of a signal is a part of the
    /// signal and of its companion.
    pub(in crate::ir::lower) fn paired(
        &mut self,
        plane: Expr,
        meta: Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let codes = self.side_by_side(vec![(plane.clone(), 0), (meta.clone(), elements)], span);
        if let Expr::Canonical { value, .. } = &codes {
            self.stored_codes.insert(*value, (plane, meta, elements));
        }
        codes
    }

    /// The value plane and the companion of codes of `elements` that were
    /// put together from them, or that are a constant.
    fn apart(&self, codes: &Expr, elements: u32) -> Option<(Expr, Expr)> {
        if let Expr::Canonical { value, .. } = codes {
            let stored = self.stored_codes.get(value);
            if let Some((plane, meta, _)) = stored.filter(|stored| stored.2 == elements) {
                return Some((plane.clone(), meta.clone()));
            }
        }
        let words = self.words(codes).filter(|_| elements != 0)?;
        let part = |high, low| words_const(bits_of(&words, high, low));
        Some((
            part(elements - 1, 0),
            part(elements * CODE_GROUPS - 1, elements),
        ))
    }

    /// Codes of `elements` whose value plane is that of `codes` as the result
    /// of the call `call`, now bound as `source` says.
    pub(in crate::ir::lower) fn called_codes(
        &mut self,
        call: ProcessValueId,
        codes: &Expr,
        source: ProcessValueInline,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let (plane, meta) = self.stored_of(codes, elements, span);
        let mut operand = self.append(&plane, span, None);
        // As wide as the call's result, which a constant or a zero-extended
        // plane need not be.
        let declared = (self.ir.value_layouts[call.0 as usize].as_ref())
            .and_then(crate::ir::SourceLayout::packed_width);
        if let Some(width) = declared {
            if self.ir.values[operand.0 as usize].bit_width != Some(width) {
                let fitted = self.at_width(&plane, width, span);
                operand = self.append(&fitted, span, None);
            }
        }
        let node = &self.ir.values[call.0 as usize];
        let value = ProcessValue {
            span: node.span,
            ty: node.ty.clone(),
            bit_width: self.ir.values[operand.0 as usize].bit_width,
            kind: ProcessValueKind::InlineCall {
                operand,
                source: Box::new(source),
            },
        };
        let layout = self.ir.value_layouts[call.0 as usize].clone();
        let plane = self.push_node(value, layout);
        self.paired(self.reference(plane), meta, elements, span)
    }

    /// Codes of `elements` that share no element, together.
    pub(in crate::ir::lower) fn codes_or(
        &mut self,
        left: &Expr,
        right: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let zero =
            |words: Option<Vec<u64>>| words.is_some_and(|words| words.iter().all(|w| *w == 0));
        if zero(self.words(left)) {
            return right.clone();
        }
        if zero(self.words(right)) {
            return left.clone();
        }
        let apart = (self.whole_codes(left, CODE_GROUPS, elements)).zip(self.whole_codes(
            right,
            CODE_GROUPS,
            elements,
        ));
        let Some(((left_plane, left_meta), (right_plane, right_meta))) = apart else {
            return self.binary(BinOp::Or, left, right, span);
        };
        let plane = self.codes_or(&left_plane, &right_plane, elements, span);
        let meta = self.codes_or(&left_meta, &right_meta, elements, span);
        self.paired(plane, meta, elements, span)
    }

    /// Whether `value` is a read of one signal as it is now or was.
    fn is_read(&self, value: &Expr) -> bool {
        match value {
            Expr::Current(_) | Expr::Old(_) => true,
            Expr::Canonical { value, .. } => matches!(
                &self.ir.values[value.0 as usize].kind,
                ProcessValueKind::Signal { signals, state: ProcessSignalState::Current | ProcessSignalState::Old }
                    if signals.len() == 1
            ),
            _ => false,
        }
    }

    /// Whether `value` is no more than some bits of a read of a signal, or a
    /// constant: what costs nothing to read again.
    pub(in crate::ir::lower) fn is_read_part(&self, value: &Expr) -> bool {
        match value {
            Expr::Const(_) | Expr::WideConst(_) => true,
            Expr::Canonical { value: id, .. } => match self.ir.values[id.0 as usize].kind {
                ProcessValueKind::Number(_) => true,
                ProcessValueKind::BitSlice { base, .. } => {
                    self.raw_bits.contains(id) && self.is_read(&self.reference(base))
                }
                ProcessValueKind::RawResize { .. } => self.read_planes.contains(id),
                ProcessValueKind::InlineCall { operand, .. } => {
                    self.is_read_part(&self.reference(operand))
                }
                _ => self.is_read(value),
            },
            value => self.is_read(value),
        }
    }

    /// Whether `value` is bits as they are stored, not elements read from a
    /// source vector.
    pub(in crate::ir::lower) fn is_raw(&self, value: ProcessValueId) -> bool {
        self.raw_bits.contains(&value)
    }

    /// The bits `high..=low` of codes, or of a part of them, as they are
    /// stored. Where they lie in the value plane or the companion that codes
    /// were put together from, or in a part of something, they are taken of
    /// that: so what reads some elements of a signal reads them of it.
    pub(in crate::ir::lower) fn code_slice(
        &mut self,
        codes: &Expr,
        high: u32,
        low: u32,
        span: crate::diag::Span,
    ) -> Expr {
        if let Some(words) = self.words(codes) {
            return words_const(bits_of(&words, high, low));
        }
        if let Expr::Canonical { value, .. } = codes {
            if let Some((plane, meta, elements)) = self.stored_codes.get(value).cloned() {
                if high < elements {
                    return self.code_slice(&plane, high, low, span);
                }
                if low >= elements {
                    return self.code_slice(&meta, high - elements, low - elements, span);
                }
            }
            let node = &self.ir.values[value.0 as usize];
            let inside = node.bit_width.is_some_and(|width| high < width);
            match node.kind {
                ProcessValueKind::BitSlice {
                    base,
                    high: top,
                    low: from,
                } if self.raw_bits.contains(value) && from + high <= top => {
                    let base = self.reference(base);
                    return self.code_slice(&base, from + high, from + low, span);
                }
                ProcessValueKind::RawResize { operand }
                    if inside && self.read_planes.contains(value) =>
                {
                    let read = self.reference(operand);
                    return self.code_slice(&read, high, low, span);
                }
                _ => {}
            }
        }
        let bits = self.slice(codes, high, low, span);
        if let Expr::Canonical { value, .. } = &bits {
            self.raw_bits.insert(*value);
        }
        bits
    }

    /// `value` as the value plane of `elements` that is stored: not the number
    /// a read of it is.
    fn stored_plane(&mut self, value: &Expr, elements: u32, span: crate::diag::Span) -> Expr {
        let plane = self.at_width(value, elements, span);
        if let Expr::Canonical { value, .. } = plane {
            self.raw_bits.insert(value);
        }
        plane
    }

    /// The value plane and the companion that are stored for the codes `codes`
    /// of `elements`.
    pub(in crate::ir::lower) fn stored_of(
        &mut self,
        codes: &Expr,
        elements: u32,
        span: crate::diag::Span,
    ) -> (Expr, Expr) {
        // Codes that were put together so are stored on as they are.
        if let Some(apart) = self.apart(codes, elements) {
            return apart;
        }
        let bits = elements * CODE_GROUPS;
        let codes = self.at_width(codes, bits, span);
        if elements == 0 {
            return (codes.clone(), codes);
        }
        let plane = self.code_slice(&codes, elements - 1, 0, span);
        (plane, self.code_slice(&codes, bits - 1, elements, span))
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
        let width = high - low + 1;
        if (low, width) == (0, elements) {
            return self.all_elements(meta, groups, elements, span);
        }
        if let Some((plane, companion)) = self.whole_codes(meta, groups, elements) {
            let plane = self.code_slice(&plane, high, low, span);
            let companion = self.companion_slice(&companion, GROUPS, elements, (high, low), span);
            return self.paired(plane, companion, width, span);
        }
        let parts: Vec<_> = group_parts(groups, elements, low, width)
            .map(|part| {
                let bits = self.code_slice(meta, part.whole + part.width - 1, part.whole, span);
                (bits, part.alone)
            })
            .collect();
        self.side_by_side(parts, span)
    }

    /// What all of `elements` in `groups` have: `meta` itself, its groups
    /// where they are, cut off above them.
    fn all_elements(
        &mut self,
        meta: &Expr,
        groups: u32,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let bits = groups * elements;
        if let Some(words) = self.words(meta) {
            return words_const(bits_of(&words, bits - 1, 0));
        }
        // Bits read of a signal are as many as it stores of them.
        if self.is_read_part(meta) || self.whole_codes(meta, groups, elements).is_some() {
            return meta.clone();
        }
        self.at_width(meta, bits, span)
    }

    /// The value plane and the companion of `meta`, if it is the codes of
    /// `elements` in `groups` and was put together from them.
    fn whole_codes(&self, meta: &Expr, groups: u32, elements: u32) -> Option<(Expr, Expr)> {
        (groups == CODE_GROUPS).then(|| self.apart(meta, elements))?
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
        if (low, width) == (0, elements) {
            return self.all_elements(meta, groups, elements, span);
        }
        if let Some((plane, companion)) = self.whole_codes(meta, groups, width) {
            let plane = self.companion_place(&plane, 1, width, elements, low, span);
            let companion = self.companion_place(&companion, GROUPS, width, elements, low, span);
            return self.paired(plane, companion, elements, span);
        }
        if let Some(words) = self.words(meta) {
            let mut placed = vec![0u64; (elements * groups).div_ceil(64).max(1) as usize];
            for part in group_parts(groups, elements, low, width) {
                for bit in 0..part.width {
                    let from = part.alone + bit;
                    let set =
                        words.get(from as usize / 64).copied().unwrap_or(0) >> (from % 64) & 1;
                    let to = part.whole + bit;
                    placed[to as usize / 64] |= set << (to % 64);
                }
            }
            return words_const(placed);
        }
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
        self.replace_groups(base, meta, CODE_GROUPS, (width, elements, low), span)
    }

    /// `base`, the codes of `elements`, with those of the `width` elements
    /// from `position` on, which only a run knows, replaced by `codes`: one
    /// masked write over every group at once, for an element's bits are a
    /// group apart in each. A position past the last element fails its
    /// bounds check, which ends the run.
    pub(in crate::ir::lower) fn codes_write(
        &mut self,
        base: &Expr,
        codes: &Expr,
        position: &Expr,
        (width, elements): (u32, u32),
        span: crate::diag::Span,
    ) -> Expr {
        let bits = elements.saturating_mul(CODE_GROUPS);
        let written = words_const(group_mask(CODE_GROUPS, elements, 0, width));
        let written = self.at_width(&written, bits, span);
        let written = self.binary(BinOp::Shl, &written, position, span);
        let kept = self.unary(ProcessUnaryOp::Not, &written, span);
        let kept = self.binary(BinOp::And, base, &kept, span);
        let placed = self.codes_spread(codes, width, elements, span);
        let placed = self.at_width(&placed, bits, span);
        let placed = self.binary(BinOp::Shl, &placed, position, span);
        self.binary(BinOp::Or, &kept, &placed, span)
    }

    /// The codes of `width` elements in the groups of `elements`, from the
    /// lowest element on.
    fn codes_spread(
        &mut self,
        codes: &Expr,
        width: u32,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        // One code, times a bit for each of its own: its bit `k` lands `k`
        // groups up, and where a group is wider than a code, no two
        // products meet.
        if width == 1 && elements > CODE_BITS && self.words(codes).is_none() {
            let code = self.at_width(codes, CODE_BITS, span);
            let mut multiple = vec![0u64; (elements * CODE_GROUPS).div_ceil(64) as usize];
            for bit in (0..CODE_BITS).map(|bit| bit * (elements - 1)) {
                multiple[bit as usize / 64] |= 1 << (bit % 64);
            }
            let product = self.binary(BinOp::Mul, &code, &words_const(multiple), span);
            let groups = words_const(group_mask(CODE_GROUPS, elements, 0, 1));
            return self.binary(BinOp::And, &product, &groups, span);
        }
        self.companion_place(codes, CODE_GROUPS, width, elements, 0, span)
    }

    /// [`Self::companion_replace`] of what `elements` have in `groups`.
    fn replace_groups(
        &mut self,
        base: &Expr,
        meta: &Expr,
        groups: u32,
        (width, elements, low): (u32, u32, u32),
        span: crate::diag::Span,
    ) -> Expr {
        let base_apart = self.whole_codes(base, groups, elements);
        if let (Some((base_plane, base_meta)), Some((plane, meta))) =
            (base_apart, self.whole_codes(meta, groups, width))
        {
            let place = (width, elements, low);
            let plane = self.replace_groups(&base_plane, &plane, 1, place, span);
            let meta = self.replace_groups(&base_meta, &meta, GROUPS, place, span);
            return self.paired(plane, meta, elements, span);
        }
        let all = group_mask(groups, elements, 0, elements);
        let written = group_mask(groups, elements, low, width);
        let keep = all
            .iter()
            .zip(&written)
            .map(|(all, written)| all & !written);
        let kept = self.binary(BinOp::And, base, &words_const(keep.collect()), span);
        let placed = self.companion_place(meta, groups, width, elements, low, span);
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
        if from == to {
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
        if let Some((plane, companion)) = self.whole_codes(meta, groups, elements) {
            let mut groups = vec![plane];
            groups.extend(self.companion_groups(&companion, GROUPS, elements, span));
            return groups;
        }
        (0..groups)
            .map(|group| {
                let low = group * elements;
                self.code_slice(meta, low + elements - 1, low, span)
            })
            .collect()
    }

    /// What `elements` have in these groups.
    pub(in crate::ir::lower) fn companion_of_groups(
        &mut self,
        groups: Vec<Expr>,
        elements: u32,
        span: crate::diag::Span,
    ) -> Expr {
        if groups.len() == CODE_GROUPS as usize {
            let mut groups = groups.into_iter();
            let plane = groups.next().expect("a value plane");
            let plane = self.at_width(&plane, elements, span);
            let companion = self.companion_of_groups(groups.collect(), elements, span);
            return self.paired(plane, companion, elements, span);
        }
        let cut = groups.len() > 1;
        let groups = (0..).zip(groups).map(|(group, bits)| match cut {
            true => (self.at_width(&bits, elements, span), group * elements),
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
        let groups = self.companion_groups(meta, groups, elements, span);
        let groups = groups.iter();
        let groups = groups.map(|group| self.binary(operation, group, amount, span));
        let groups = groups.collect();
        self.companion_of_groups(groups, elements, span)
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

/// The bits `hi..=lo` of little-endian words.
fn bits_of(words: &[u64], hi: u32, lo: u32) -> Vec<u64> {
    let word = |at: usize| words.get(at).copied().unwrap_or(0);
    let width = hi - lo + 1;
    (0..width.div_ceil(64))
        .map(|index| {
            let (at, shift) = ((lo / 64 + index) as usize, lo % 64);
            let mut bits = word(at) >> shift;
            if shift != 0 {
                bits |= word(at + 1) << (64 - shift);
            }
            match width - index * 64 {
                left @ 1..=63 => bits & ((1 << left) - 1),
                _ => bits,
            }
        })
        .collect()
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
        arena.compact_lookups(&mut tables, &mut HashMap::new(), &|_, _| None);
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
