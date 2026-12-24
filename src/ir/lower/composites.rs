//! Arrays of vectors and structs in one signal, each element in a field
//! (`docs/proposals/packed-storage.md`, step 6).
//!
//! An element holds its leaves side by side, as `storage::stored_leaves` lays
//! them out: a vector its value plane and then its companion, a scalar its
//! bits. Reading a leaf gives the vector a signal of its own would give, its
//! codes being the bits from its value plane on. Writing one puts the codes of
//! the written value there.

use super::*;
use crate::ir::storage::{codes_held, stored_leaves, StoredLeaf};

impl Lowering<'_> {
    /// The leaves of an element of an array of vectors or structs.
    pub(super) fn element_leaves(&self, element: &SourceLayout) -> Vec<StoredLeaf> {
        let holds = codes_held(&self.out.logic_encodings);
        stored_leaves(element, &holds).unwrap_or_default()
    }

    /// The element of the packed `signal`, if it is an array of vectors or
    /// structs.
    pub(super) fn signal_composite(&self, signal: SignalId) -> Option<&SourceLayout> {
        self.composite_elements
            .get(&signal.0)
            .map(|(element, _)| element)
    }

    /// `place` followed by `suffix` (`.sel`, `[1].x`), if that is in an
    /// element of an array of vectors or structs in one signal: a leaf with no
    /// signal of its own.
    pub(super) fn composite_place(&self, place: &ast::Expr, suffix: &str) -> Option<ast::Expr> {
        let span = ast::expr_span(place);
        let mut extended = place.clone();
        let mut rest = suffix;
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('.') {
                let end = after.find(['.', '[']).unwrap_or(after.len());
                let text = after[..end].to_owned();
                extended = ast::Expr::Field {
                    base: Box::new(extended),
                    field: ast::Ident { text, span },
                    span,
                };
                rest = &after[end..];
            } else {
                let (label, after) = rest.strip_prefix('[')?.split_once(']')?;
                let label: i64 = label.parse().ok()?;
                let magnitude = ast::Expr::Int {
                    text: label.unsigned_abs().to_string(),
                    span,
                };
                let index = match label < 0 {
                    true => ast::Expr::Unary {
                        op: ast::UnOp::Neg,
                        rhs: Box::new(magnitude),
                        span,
                    },
                    false => magnitude,
                };
                extended = ast::Expr::Index {
                    base: Box::new(extended),
                    index: Box::new(index),
                    span,
                };
                rest = after;
            }
        }
        self.composite_root(&extended).map(|_| extended)
    }

    /// The array of vectors or structs in one signal that `expression` reads
    /// a part of (`ps[i].x`, `s.ps[i]`), with its path and how many of the
    /// expression's steps lead to it.
    pub(super) fn composite_root(
        &self,
        expression: &ast::Expr,
    ) -> Option<(SignalId, String, usize)> {
        let (root, steps) = access_steps(expression)?;
        let mut path = root;
        for (at, step) in steps.iter().enumerate() {
            if let Some(&signal) = self.locals.get(&path) {
                return self.signal_composite(signal).map(|_| (signal, path, at));
            }
            path = match step {
                AccessStep::Field(name) => format!("{path}.{name}"),
                AccessStep::Index(index) => {
                    format!("{path}[{}]", self.eval_const(index, &self.cur_env)?)
                }
            };
        }
        None
    }

    /// The stored bits of an element whose value is `value`. A vector leaf
    /// holds its value plane until [`Self::store_leaf_codes`] puts its codes
    /// there.
    pub(super) fn element_stored(
        &self,
        value: &Val,
        element: &SourceLayout,
        span: crate::diag::Span,
    ) -> Expr {
        let leaves = self.element_leaves(element);
        let mut stored = Expr::Const(0);
        for leaf in &leaves {
            let name = leaf.path.trim_start_matches('.');
            let part = match value {
                Val::Scalar(expression) if name.is_empty() => Some(expression.clone()),
                Val::Fields(fields) => (fields.iter())
                    .find(|(field, _)| field == name)
                    .map(|(_, expression)| expression.clone()),
                Val::Scalar(_) => None,
            };
            let Some(part) = part else {
                continue;
            };
            let part = self.leaf_stored(&part, leaf, span);
            let mut arena = self.source_values.borrow_mut();
            let placed = match leaf.offset {
                0 => part,
                at => arena.binary(BinOp::Shl, &part, &Expr::Const(u64::from(at)), span),
            };
            stored = match stored {
                Expr::Const(0) => placed,
                lower => arena.binary(BinOp::Or, &lower, &placed, span),
            };
        }
        stored
    }

    /// The stored bits of one leaf whose value is `value`.
    /// `value` as a scalar of `layout` holds it, as a write of a signal of it
    /// would coerce it: a character a `Char`'s code point or an enum's
    /// variant, a number a `real`'s bits.
    fn coerce_to_leaf(&self, value: Expr, layout: &SourceLayout, span: crate::diag::Span) -> Expr {
        let LayoutKind::Scalar { domain, owner, .. } = &layout.kind else {
            return value;
        };
        match (domain, value) {
            (crate::ir::ScalarDomain::Enum(_), Expr::Logic(character)) => owner
                .and_then(|owner| self.char_disc_of(character, (owner, None)))
                .map_or(Expr::Logic(character), Expr::Const),
            (crate::ir::ScalarDomain::Character, Expr::Logic(character)) => {
                Expr::Const(u64::from(u32::from(character)))
            }
            (crate::ir::ScalarDomain::Real, value) => self.coerce_real(value, span),
            (_, value) => value,
        }
    }

    pub(super) fn leaf_stored(
        &self,
        value: &Expr,
        leaf: &StoredLeaf,
        span: crate::diag::Span,
    ) -> Expr {
        let value = &self.coerce_to_leaf(value.clone(), &leaf.layout, span);
        let mut arena = self.source_values.borrow_mut();
        let plane = arena.at_width(value, leaf.value, span);
        if !leaf.codes {
            return plane;
        }
        // A vector whose codes are known already, a literal's, stores them.
        let known = match value {
            Expr::Canonical { value: id, .. } => (arena.explicit_meta.get(id))
                .filter(|explicit| explicit.elements == leaf.value)
                .map(|explicit| explicit.meta.clone()),
            _ => None,
        };
        arena.at_width(&known.unwrap_or(plane), leaf.bits(), span)
    }

    /// The stored bits of `leaf` whose constant is `value`, as a table's
    /// leaves are folded (`TABLE[0].v`), and how many they are: its value
    /// plane, and where it keeps codes, its codes, which a read of it has
    /// as they are stored. `None` when it is not constant.
    pub(super) fn folded_leaf(&self, value: &Expr, leaf: &StoredLeaf) -> Option<(Vec<u64>, u32)> {
        let codes = match value {
            Expr::Canonical { value: id, .. } if leaf.codes => self.leaf_codes_of(*id, leaf.value),
            _ => None,
        };
        match codes.and_then(|codes| self.constant_bits(&codes, leaf.bits())) {
            Some(words) => Some((words, leaf.bits())),
            None => Some((self.constant_bits(value, leaf.value)?, leaf.value)),
        }
    }

    /// The codes of `id`, a vector of `elements` read from a leaf, where the
    /// read recorded them: on it, or on what it was fitted from at its width.
    pub(super) fn leaf_codes_of(&self, mut id: ProcessValueId, elements: u32) -> Option<Expr> {
        let arena = self.source_values.borrow();
        loop {
            let codes = arena.explicit_meta.get(&id);
            if let Some(codes) = codes.filter(|codes| codes.elements == elements) {
                return Some(codes.meta.clone());
            }
            let node = &arena.ir.values[id.0 as usize];
            match node.kind {
                ProcessValueKind::RawResize { operand }
                    if arena.ir.values[operand.0 as usize].bit_width == node.bit_width =>
                {
                    id = operand;
                }
                _ => return None,
            }
        }
    }

    /// Seed the elements of the array of vectors `id` from the numbers
    /// `elements` give, each at its position.
    pub(super) fn seed_composite_numbers(&mut self, id: SignalId, elements: &[(u32, u64)]) {
        let planes: Vec<(u32, Vec<u64>)> = (elements.iter())
            .map(|&(position, number)| (position, vec![number]))
            .collect();
        self.seed_composite_planes(id, &planes);
    }

    /// Seed the elements of the array of vectors `id` from the value planes
    /// `elements` give, each at its position.
    pub(super) fn seed_composite_planes(&mut self, id: SignalId, elements: &[(u32, Vec<u64>)]) {
        let Some(element) = self.signal_composite(id) else {
            return;
        };
        let leaves = self.element_leaves(element);
        let [leaf] = leaves.as_slice() else {
            return;
        };
        let mut placed = Vec::new();
        for (position, plane) in elements {
            let mut stored = vec![0; leaf.bits().div_ceil(64).max(1) as usize];
            place_bits(&mut stored, leaf.offset, plane, leaf.value);
            placed.push((*position, stored));
        }
        self.seed_composite_words(id, &placed);
    }

    /// The width of the vector each element of the array `id` is, when it is
    /// an array of vectors in one signal.
    pub(super) fn composite_vector_bits(&self, id: SignalId) -> Option<u32> {
        let leaves = self.element_leaves(self.signal_composite(id)?);
        match leaves.as_slice() {
            [leaf] => Some(leaf.value),
            _ => None,
        }
    }

    /// The stored bits of the array of vectors or structs that `member` of the
    /// constant `owner` is, of `layout`, from its folded leaves.
    /// `None` when a leaf is not folded.
    pub(super) fn stored_const_array(
        &self,
        owner: DefId,
        member: &str,
        layout: &SourceLayout,
    ) -> Option<Vec<u64>> {
        let leaves = self.element_leaves(layout.composite_element()?);
        let range = layout.index_range()?;
        let labels = loop_range(range.left, range.right);
        let mut words = vec![0; layout.packed_width()?.div_ceil(64).max(1) as usize];
        for (label, position) in labels.iter().zip((0..labels.len() as u32).rev()) {
            for leaf in &leaves {
                let key = (owner, format!("{member}[{label}]{}", leaf.path));
                let value = self.const_values.get(&key)?;
                let (bits, width) = self.folded_leaf(value, leaf)?;
                let at = position * layout.field() + leaf.offset;
                place_bits(&mut words, at, &bits, width);
            }
        }
        Some(words)
    }

    /// Seed the array of vectors `id` with `words`, its stored bits.
    pub(super) fn seed_composite_stored(&mut self, id: SignalId, words: Vec<u64>) {
        if self.signal_composite(id).is_some() {
            self.out.signals[id.0 as usize].init = words;
        }
    }

    /// Put each element's stored bits in the field at its position.
    fn seed_composite_words(&mut self, id: SignalId, elements: &[(u32, Vec<u64>)]) {
        if self.signal_composite(id).is_none() {
            return;
        }
        let field = self.signal_field(id);
        let signal = &mut self.out.signals[id.0 as usize];
        signal
            .init
            .resize(signal.width.div_ceil(64).max(1) as usize, 0);
        for (position, stored) in elements {
            place_bits(&mut signal.init, position * field, stored, field);
        }
    }

    /// The default value of an array of vectors or structs: each element's
    /// leaves at their defaults.
    pub(super) fn composite_default(&self, layout: &SourceLayout) -> Vec<u64> {
        let (Some(element), Some(length)) = (layout.composite_element(), layout.length()) else {
            return vec![0];
        };
        let field = layout.field();
        let mut one = Vec::new();
        for leaf in self.element_leaves(element) {
            let words = self.leaf_default(&leaf.layout);
            for bit in 0..leaf.value {
                if words
                    .get(bit as usize / 64)
                    .is_some_and(|w| w >> (bit % 64) & 1 == 1)
                {
                    one.push(leaf.offset + bit);
                }
            }
        }
        if one.is_empty() {
            return vec![0];
        }
        let total = (length as usize) * field as usize;
        let mut words = vec![0u64; total.div_ceil(64)];
        for position in 0..length as u32 {
            for &bit in &one {
                let at = (position * field + bit) as usize;
                words[at / 64] |= 1 << (at % 64);
            }
        }
        words
    }

    /// The words a signal of `layout` alone starts at.
    fn leaf_default(&self, layout: &SourceLayout) -> Vec<u64> {
        match &layout.kind {
            LayoutKind::Packed { family, width, .. } if !family.is_empty() => {
                match self.out.new_defaults.get(family) {
                    Some(&default) if *width <= 64 => vec![default],
                    _ => self.packed_default(layout),
                }
            }
            LayoutKind::Packed { .. } => match layout.composite_element() {
                Some(_) => self.composite_default(layout),
                None => self.packed_default(layout),
            },
            LayoutKind::Scalar {
                domain: ScalarDomain::Enum(name),
                ..
            } => {
                vec![self.out.new_defaults.get(name).copied().unwrap_or(0)]
            }
            LayoutKind::Scalar {
                nominal: Some(name),
                ..
            } => vec![self.out.new_defaults.get(name).copied().unwrap_or(0)],
            _ => vec![0],
        }
    }
}

/// Put the low `width` bits of `bits` into `words` from bit `at` on.
pub(super) fn place_bits(words: &mut Vec<u64>, at: u32, bits: &[u64], width: u32) {
    for bit in 0..width {
        let set = bits
            .get(bit as usize / 64)
            .is_some_and(|word| word >> (bit % 64) & 1 == 1);
        let to = (at + bit) as usize;
        if to / 64 >= words.len() {
            words.resize(to / 64 + 1, 0);
        }
        match set {
            true => words[to / 64] |= 1 << (to % 64),
            false => words[to / 64] &= !(1 << (to % 64)),
        }
    }
}
