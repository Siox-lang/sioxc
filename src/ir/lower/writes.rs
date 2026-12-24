//! Dynamic, sliced, aggregate, and coverage-aware write lowering.

use super::composites::place_bits;
use super::*;
use crate::ir::storage::StoredLeaf;

impl<'a> Lowering<'a> {
    /// Lower a scalar leaf reached through one or more runtime array indices.
    /// Arrays and structs are flattened (`m[0][1]`, `pack[0].data`), so each
    /// index expands over the concrete paths registered in `local_array` and
    /// each field simply extends the path. A mux arm remains as backend
    /// recovery, but its checked index makes an active miss a simulation
    /// failure rather than a selected language value.
    pub(super) fn lower_dynamic_access(&self, access: &ast::Expr) -> Option<Expr> {
        let (root, steps) = access_steps(access)?;
        if !steps
            .iter()
            .any(|step| matches!(step, AccessStep::Index(_)))
        {
            return None;
        }
        self.lower_dynamic_access_from(&root, &steps)
    }

    /// Read through a walked access path into a signal.
    pub(super) fn lower_dynamic_access_from(
        &self,
        path: &str,
        steps: &[AccessStep<'_>],
    ) -> Option<Expr> {
        let Some((step, rest)) = steps.split_first() else {
            return self.locals.get(path).copied().map(Expr::Current);
        };
        match step {
            AccessStep::Field(field) => {
                self.lower_dynamic_access_from(&format!("{path}.{field}"), rest)
            }
            AccessStep::Index(index) => {
                if let Some(indices) = self.local_array.get(path) {
                    let (&last, earlier) = indices.split_last()?;
                    let lowered_index = self.checked_runtime_index(index, indices)?;
                    let element = |position: i64| {
                        self.lower_dynamic_access_from(&format!("{path}[{position}]"), rest)
                    };
                    let mut result = element(last)?;
                    for &position in earlier.iter().rev() {
                        let span = ast::expr_span(index);
                        let condition = self.source_binary(
                            BinOp::Eq,
                            &lowered_index,
                            &self.source_index_label(position, ast::expr_span(index)),
                            span,
                        );
                        result = self.source_select(&condition, &element(position)?, &result, span);
                    }
                    return Some(result);
                }
                if !rest.is_empty()
                    || matches!(
                        index,
                        ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                    )
                {
                    return None;
                }
                let signal = *self.locals.get(path)?;
                let positions = self.packed_positions(path)?;
                if let Some(logical) = self.eval_const(index, &self.cur_env) {
                    let physical = positions
                        .iter()
                        .find_map(|&(label, position)| (label == logical).then_some(position))?;
                    return Some(self.packed_elements(
                        &Expr::Current(signal),
                        ElementSpan::one(physical, self.signal_field(signal)),
                        ast::expr_span(index),
                    ));
                }
                let labels: Vec<i64> = positions.iter().map(|(label, _)| *label).collect();
                let (left, right) = self.persisted_range(path)?;
                let lowered_index =
                    self.checked_runtime_index_with_bounds(index, &labels, left, right)?;
                let span = ast::expr_span(index);
                // Counted from the right label, the LSB (#853).
                let right_label = self.source_index_label(right, ast::expr_span(index));
                let position = if left <= right {
                    self.source_binary(BinOp::Sub, &right_label, &lowered_index, span)
                } else {
                    self.source_binary(BinOp::Sub, &lowered_index, &right_label, span)
                };
                let field = self.signal_field(signal);
                let position = self.field_position(position, field, span);
                let shifted =
                    self.source_binary(BinOp::Shr, &Expr::Current(signal), &position, span);
                Some(self.source_slice(&shifted, field - 1, 0, span))
            }
        }
    }

    /// A part of a constant table read at a run-time index (`TABLE[i].v` of
    /// a table of structs): the mux over the elements' folded leaves that a
    /// read of a signal array is. A constant has no signal, so only a read
    /// through one (`tab[i].v` with `tab = TABLE`) had a hardware form.
    pub(super) fn lower_const_table_access(&self, access: &ast::Expr) -> Option<Expr> {
        match self.lower_const_table_val(access)? {
            Val::Scalar(value) => Some(value),
            Val::Fields(_) => None,
        }
    }

    /// A part of a constant table at a run-time index as a value: a leaf, or
    /// a whole element (`TABLE[i]`) as its leaves, each the mux over the
    /// elements' own.
    pub(super) fn lower_const_table_val(&self, access: &ast::Expr) -> Option<Val> {
        let mut steps = Vec::new();
        let mut base = access;
        let (owner, member) = loop {
            if let Some(known) = self.free_fns.constant_member(base) {
                break known;
            }
            match base {
                ast::Expr::Field {
                    base: inner, field, ..
                } => {
                    steps.push(AccessStep::Field(&field.text));
                    base = inner;
                }
                ast::Expr::Index {
                    base: inner, index, ..
                } => {
                    steps.push(AccessStep::Index(index));
                    base = inner;
                }
                _ => return None,
            }
        };
        steps.reverse();
        let layout = self.const_part_layout(base);
        self.lower_const_table_from(owner, &member, layout.as_ref(), &steps, &HashMap::new())
    }

    /// The constant `owner`, of `layout`, read through `steps` against the
    /// bindings `env`: down to a vector, one value, from the constant's folded
    /// members, and the rest of the steps from that value.
    pub(super) fn const_table_read(
        &self,
        owner: DefId,
        layout: &SourceLayout,
        steps: &[AccessStep<'_>],
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let mut shape = layout;
        let mut vector = None;
        for (at, step) in steps.iter().enumerate() {
            if matches!(&shape.kind, LayoutKind::Packed { family, .. } if !family.is_empty()) {
                vector = Some((at, shape.clone()));
                break;
            }
            match layout_step(shape, step) {
                Some(inner) => shape = inner,
                None => break,
            }
        }
        let Some((at, shape)) = vector else {
            return self.lower_const_table_from(owner, "", Some(layout), steps, env);
        };
        let value = self.lower_const_table_from(owner, "", Some(layout), &steps[..at], env)?;
        self.source_access_steps(&steps[at..], env, value, Some(shape), true)
    }

    /// The label a constant index into a constant names.
    fn const_table_label(&self, index: &ast::Expr, env: &HashMap<String, Val>) -> Option<i64> {
        self.eval_const(index, &self.cur_env)
            .filter(|_| env.is_empty())
            .or_else(|| self.constant_expr(&self.lower_scalar_env(index, env)))
    }

    /// The run-time `index` into a constant whose elements have `labels`,
    /// lowest first, within those of the declared `range`.
    fn const_table_position(
        &self,
        index: &ast::Expr,
        labels: &[i64],
        range: Option<crate::ir::LayoutRange>,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let (&first, &last) = labels.first().zip(labels.last())?;
        let (left, right) = range.map_or((first, last), |range| (range.left, range.right));
        let value = self.lower_scalar_env(index, env);
        let lowered = self.source_index_word(index, value, first >= 0);
        self.checked_lowered_index(lowered, ast::expr_span(index), labels, left, right)
    }

    /// The stored layout of the constant part `access` names: the
    /// constant's own, walked down the steps to it (`TABLE[1].arr`).
    fn const_part_layout(&self, access: &ast::Expr) -> Option<SourceLayout> {
        let mut steps = Vec::new();
        let mut base = access;
        while let ast::Expr::Field { base: inner, .. } | ast::Expr::Index { base: inner, .. } = base
        {
            steps.push(base);
            base = inner;
        }
        let (owner, _) = self.free_fns.constant_member(base)?;
        let mut layout = self.const_layouts.get(&owner)?;
        for step in steps.iter().rev() {
            let step = match step {
                ast::Expr::Field { field, .. } => AccessStep::Field(&field.text),
                ast::Expr::Index { index, .. } => AccessStep::Index(index),
                _ => return None,
            };
            layout = layout_step(layout, &step)?;
        }
        Some(layout.clone())
    }

    /// Read through a walked access path into the folded leaves of a
    /// constant `owner`, from its `member` on (`[0].v`).
    fn lower_const_table_from(
        &self,
        owner: DefId,
        member: &str,
        layout: Option<&SourceLayout>,
        steps: &[AccessStep<'_>],
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let Some((step, rest)) = steps.split_first() else {
            let known = (owner, member.to_owned());
            return (self.const_values.get(&known).cloned().map(Val::Scalar))
                .or_else(|| self.const_struct_value(&known).map(Val::Fields));
        };
        let inner = layout.and_then(|layout| layout_step(layout, step));
        match step {
            AccessStep::Field(field) => {
                self.lower_const_table_from(owner, &format!("{member}.{field}"), inner, rest, env)
            }
            AccessStep::Index(index) => {
                if let Some(label) = self.const_table_label(index, env) {
                    let member = format!("{member}[{label}]");
                    return self.lower_const_table_from(owner, &member, inner, rest, env);
                }
                let prefix = format!("{member}[");
                let labels = (self.const_values.keys())
                    .filter(|(known, _)| *known == owner)
                    .filter_map(|(_, known)| known.strip_prefix(&prefix)?.split_once(']'))
                    .filter_map(|(label, _)| label.parse::<i64>().ok())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                let range = layout.and_then(SourceLayout::index_range);
                // Past a few elements, one lookup in a table of them.
                if labels.len() > SELECTED_ELEMENTS {
                    if let Some(value) = inner.and_then(|element| {
                        self.const_table_lookup(
                            (owner, member),
                            (index, range),
                            &labels,
                            element,
                            rest,
                            env,
                        )
                    }) {
                        return Some(value);
                    }
                }
                let (&last, earlier) = labels.split_last()?;
                let lowered_index = self.const_table_position(index, &labels, range, env)?;
                let element = |label: i64| {
                    self.lower_const_table_from(
                        owner,
                        &format!("{member}[{label}]"),
                        inner,
                        rest,
                        env,
                    )
                };
                let mut result = element(last)?;
                for &label in earlier.iter().rev() {
                    let span = ast::expr_span(index);
                    let condition = self.source_binary(
                        BinOp::Eq,
                        &lowered_index,
                        &self.source_index_label(label, span),
                        span,
                    );
                    result = match (element(label)?, result) {
                        (Val::Scalar(value), Val::Scalar(other)) => {
                            Val::Scalar(self.source_select(&condition, &value, &other, span))
                        }
                        // An element whole: each leaf of it the mux over the
                        // elements' same leaf.
                        (Val::Fields(fields), Val::Fields(others)) => {
                            let others = others.into_iter().collect::<HashMap<_, _>>();
                            Val::Fields(
                                (fields.into_iter())
                                    .map(|(name, value)| {
                                        let other = others.get(&name)?;
                                        let value =
                                            self.source_select(&condition, &value, other, span);
                                        Some((name, value))
                                    })
                                    .collect::<Option<Vec<_>>>()?,
                            )
                        }
                        _ => return None,
                    };
                }
                Some(result)
            }
        }
    }

    /// A part of a constant table at a run-time index as lookups: each leaf
    /// of it, codes and all, the stored bits of that leaf of every element
    /// side by side in a constant, at the index's place. A ROM read is one
    /// indexed load; the select per element it was grew with the table.
    /// `None` where it does not fit one: a run-time index further on, labels
    /// that are not `0..`-based and contiguous, or a leaf wider than a word.
    fn const_table_lookup(
        &self,
        table: (DefId, &str),
        index: (&ast::Expr, Option<crate::ir::LayoutRange>),
        labels: &[i64],
        element: &SourceLayout,
        rest: &[AccessStep<'_>],
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        // Each fold kept while the table is folded, its leaves slices of one
        // value: folded anew for each, the table's cost grew as its cube.
        let outer = self.folded_bits.replace(Some(HashMap::new()));
        let lookup = self.table_lookup(table, index, labels, element, rest, env);
        self.folded_bits.replace(outer);
        lookup
    }

    fn table_lookup(
        &self,
        table: (DefId, &str),
        index: (&ast::Expr, Option<crate::ir::LayoutRange>),
        labels: &[i64],
        element: &SourceLayout,
        rest: &[AccessStep<'_>],
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let mut part = element;
        for step in rest {
            if let AccessStep::Index(index) = step {
                self.const_table_label(index, env)?;
            }
            part = layout_step(part, step)?;
        }
        let &first = labels.first()?;
        let contiguous = (0..).zip(labels).all(|(k, &label)| label == first + k);
        if first < 0 || !contiguous {
            return None;
        }
        let values = (labels.iter())
            .map(|label| {
                let member = format!("{}[{label}]", table.1);
                self.lower_const_table_from(table.0, &member, Some(element), rest, env)
            })
            .collect::<Option<Vec<_>>>()?;
        let span = ast::expr_span(index.0);
        let checked = self.const_table_position(index.0, labels, index.1, env)?;
        let position = match first {
            0 => checked,
            first => self.source_binary(BinOp::Sub, &checked, &Expr::Const(first as u64), span),
        };
        self.element_lookup(&values, part, &position, span)
    }

    /// An element of the constant array `base`, `table` (`ROM[addr]`, `[unsigned<8>;
    /// 64]`) at the run-time `index` as lookups, its values in order from
    /// `'left`, each a label of `labels`. `None` where it is no larger than
    /// the selects over its elements, or does not fit a lookup.
    pub(super) fn const_array_lookup(
        &self,
        base: &ast::Expr,
        table: &ConstArray,
        index: &ast::Expr,
        labels: &[i64],
    ) -> Option<Expr> {
        let values = &table.values;
        if values.len() <= SELECTED_ELEMENTS || labels.iter().any(|&label| label < 0) {
            return None;
        }
        let layout = &self.const_part_layout(base)?;
        // An element of a plain array (`[Logic; 6]`, `[Bool; 4]`) is a scalar
        // as wide as its field.
        let plain;
        let element = match (layout_step(layout, &AccessStep::Index(index)), &layout.kind) {
            (Some(element), _) => element,
            (
                None,
                LayoutKind::Packed {
                    field,
                    element_enum,
                    element: None,
                    element_owner,
                    ..
                },
            ) => {
                let domain = (element_enum.clone())
                    .map_or(crate::ir::ScalarDomain::Bits, crate::ir::ScalarDomain::Enum);
                plain = SourceLayout {
                    span: layout.span,
                    kind: LayoutKind::Scalar {
                        width: *field,
                        domain,
                        nominal: element_enum.clone(),
                        owner: *element_owner,
                        value_range: None,
                    },
                };
                &plain
            }
            _ => return None,
        };
        let values: Vec<Val> = values.iter().cloned().map(Val::Scalar).collect();
        let span = ast::expr_span(index);
        let checked = self.checked_runtime_index(index, labels)?;
        // A position from `'left`, in the table's direction.
        let (&left, ascending) = (
            labels.first()?,
            labels.windows(2).all(|pair| pair[0] < pair[1]),
        );
        let position = match (left, ascending) {
            (0, true) => checked,
            (left, true) => {
                self.source_binary(BinOp::Sub, &checked, &Expr::Const(left as u64), span)
            }
            (left, false) => {
                self.source_binary(BinOp::Sub, &Expr::Const(left as u64), &checked, span)
            }
        };
        let outer = self.folded_bits.replace(Some(HashMap::new()));
        let lookup = self.element_lookup(&values, element, &position, span);
        self.folded_bits.replace(outer);
        match lookup? {
            Val::Scalar(value) => Some(value),
            Val::Fields(_) => None,
        }
    }

    /// The constant elements `values` of a table, each `part` as stored, at
    /// `position` from the first: each leaf of it, codes and all, a lookup in
    /// the stored bits of that leaf of every element side by side. `None`
    /// where an element does not fold or a leaf is wider than a word.
    fn element_lookup(
        &self,
        values: &[Val],
        part: &SourceLayout,
        position: &Expr,
        span: crate::diag::Span,
    ) -> Option<Val> {
        // A leaf read from a lookup is its stored bits as they are: a signed
        // one narrower than a word would not be sign-extended.
        let signed = |leaf: &StoredLeaf| {
            matches!(&leaf.layout.kind, crate::ir::LayoutKind::Scalar {
                domain: crate::ir::ScalarDomain::Integer, width, value_range, ..
            } if *width < 64 && value_range.is_none_or(|(low, _)| low < 0))
        };
        let leaves = self.element_leaves(part);
        let fits = |leaf: &StoredLeaf| (1..=64).contains(&leaf.bits()) && !signed(leaf);
        if leaves.is_empty() || !leaves.iter().all(fits) {
            return None;
        }
        let mut tables = Vec::new();
        for leaf in &leaves {
            let name = leaf.path.trim_start_matches('.');
            let bits = leaf.bits();
            let mut table = Vec::new();
            let mut coded = false;
            for (k, value) in (0u32..).zip(values) {
                let value = match value {
                    Val::Scalar(value) if name.is_empty() => value,
                    Val::Fields(fields) => &fields.iter().find(|(field, _)| field == name)?.1,
                    Val::Scalar(_) => return None,
                };
                // A leaf without codes of its own has every element binary,
                // its companion clear.
                let (words, width) = self.folded_leaf(value, leaf)?;
                coded |= leaf.codes && width == bits;
                place_bits(&mut table, k * bits, &words, width);
            }
            tables.push((table, coded));
        }
        let mut fields = Vec::new();
        for (leaf, (table, coded)) in leaves.iter().zip(tables) {
            let bits = leaf.bits();
            let stored = {
                let mut arena = self.source_values.borrow_mut();
                let offset =
                    arena.binary(BinOp::Mul, position, &Expr::Const(u64::from(bits)), span);
                let shifted = arena.binary(BinOp::Shr, &words_const(table), &offset, span);
                let stored = arena.raw_slice(&shifted, bits - 1, 0, span);
                // Codes a literal gave are known, as a literal's stored are.
                if let (true, Expr::Canonical { value: id, .. }) = (coded, &stored) {
                    arena.leaf_known.insert(*id);
                }
                stored
            };
            let alone = StoredLeaf {
                offset: 0,
                ..leaf.clone()
            };
            let name = leaf.path.trim_start_matches('.').to_owned();
            fields.push((name, self.leaf_value(&stored, &alone, span)));
        }
        match fields.as_slice() {
            [(name, value)] if name.is_empty() => Some(Val::Scalar(value.clone())),
            _ => Some(Val::Fields(fields)),
        }
    }

    /// The lowest bit of the element at `position` in a packed value. Both are
    /// kernel integers, whatever the width of what they are used with.
    pub(super) fn field_position(
        &self,
        position: Expr,
        field: u32,
        span: crate::diag::Span,
    ) -> Expr {
        if let Expr::Const(position) = position {
            return Expr::Const(position * u64::from(field));
        }
        let position = self.bind_source_scalar(position, span, crate::types::Ty::Integer);
        if field == 1 {
            return position;
        }
        let field = Expr::Const(u64::from(field));
        let lowest = self.source_binary(BinOp::Mul, &position, &field, span);
        self.bind_source_scalar(lowest, span, crate::types::Ty::Integer)
    }

    /// Whether an element of the packed `signal` has values that its value bit
    /// does not tell apart, kept in a companion.
    pub(super) fn holds_metavalues(&self, signal: SignalId) -> bool {
        (self.out.array_element_enums.get(&signal.0))
            .and_then(|element| self.logic_encoding(element))
            .is_some_and(|encoding| {
                (encoding.value_bits.keys()).any(|code| !encoding.binary.contains(code))
            })
    }

    /// What a continuous driver leaves on the elements it does not write:
    /// nothing (`Z`) where drivers resolve, or else what the signal holds, as
    /// an element with a signal of its own keeps.
    pub(super) fn unwritten(&self, signal: SignalId) -> Expr {
        self.resolved_neutral(signal)
            .unwrap_or_else(|| self.held(signal))
    }

    /// What a signal holds, read where a continuous write leaves it.
    pub(super) fn held(&self, signal: SignalId) -> Expr {
        let span = self.out.signals[signal.0 as usize].declaration_span;
        let mut arena = self.source_values.borrow_mut();
        let value = arena.signal(signal, ProcessSignalState::Current, span);
        if let Expr::Canonical { value, .. } = &value {
            arena.holds.insert(*value);
        }
        value
    }

    /// A packed resolved signal's neutral driver contribution. The identity
    /// comes from the source-owned `LogicEncoding`/`Resolve` contracts; no
    /// logic symbol or enum position is hardcoded in the compiler.
    fn resolved_neutral(&self, signal: SignalId) -> Option<Expr> {
        let element = self.out.array_element_enums.get(&signal.0)?;
        let encoding = self.logic_encoding(element)?;
        encoding.binary_ops.get("resolve")?;
        let neutral = encoding.high_impedance_value()?;
        let width = self.out.signals.get(signal.0 as usize)?.width;
        let span = self.out.signals[signal.0 as usize].declaration_span;
        let codes = vec![neutral; width as usize];
        let value = words_const(encoding.packed(&codes).0);
        if encoding.binary.contains(&neutral) {
            return Some(value);
        }
        let explicit = source_values::ExplicitMeta::of(&codes);
        Some(self.with_metavalues(&value, explicit, span))
    }

    /// The code of a character literal as the enum whose output key is
    /// `element`, by the symbols recorded for its codes.
    pub(super) fn element_code(&self, source: &ast::Expr, element: &str) -> Option<u64> {
        let ast::Expr::CharLit { ch, .. } = source else {
            return None;
        };
        let symbol = format!("'{ch}'");
        (self.out.enum_syms.get(element)?.iter())
            .find_map(|(code, name)| (*name == symbol).then_some(*code))
    }

    /// A slice-assignment target `y[hi..lo]`: the base signal and the
    /// elements it names.
    pub(super) fn slice_target(&self, target: &ast::Expr) -> Option<(SignalId, ElementSpan)> {
        let ast::Expr::Index { base, index, .. } = target else {
            return None;
        };
        let part = self.storage_slice_bounds(base, index)?;
        // `o[i][j]` in a generate loop, whose `i` names one row.
        let path = self.folded_elem_path(base).or_else(|| expr_path(base))?;
        let signal = *self.locals.get(&path)?;
        Some((signal, part))
    }

    /// A partial (bit-slice) write as a read-modify-write over `base`:
    /// `(base & keep) | ((value & slice_mask) << lo)`, where `keep` clears the
    /// [hi..lo] window. `width` is the target signal's width.
    pub(super) fn merge_slice(
        &self,
        base: Expr,
        hi: u32,
        lo: u32,
        value: Expr,
        width: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let slice_w = hi - lo + 1;
        let ones = |bits: u32| {
            let mut words = vec![u64::MAX; (bits as usize).div_ceil(64)];
            if let Some(last) = words.last_mut() {
                let used = bits % 64;
                if used != 0 {
                    *last = (1u64 << used) - 1;
                }
            }
            words
        };
        let mut keep = ones(width);
        for bit in lo..=hi {
            if let Some(word) = keep.get_mut(bit as usize / 64) {
                *word &= !(1u64 << (bit % 64));
            }
        }
        let kept = self.source_binary(BinOp::And, &base.clone(), &words_const(keep), span);
        let masked = self.source_binary(
            BinOp::And,
            &value.clone(),
            &words_const(ones(slice_w)),
            span,
        );
        let shifted = self.source_binary(BinOp::Shl, &masked, &Expr::Const(lo as u64), span);
        let merged = self.source_binary(BinOp::Or, &kept, &shifted, span);
        // The masks are exact on the value plane, but read as `std_logic`
        // `and`/`or` they rewrote the untouched elements' metavalues (`'Z'
        // and '1'` is `'X'`, `'H'` came back `'1'`) and cost a table lookup
        // per element: a chain of 48 writes took 2.9 GB to compile (#148).
        // The companion is the base's with the written elements' replaced.
        if let Expr::Canonical { value: id, .. } = &merged {
            self.source_values.borrow_mut().slice_merges.insert(
                *id,
                source_values::SliceMerge {
                    base,
                    value,
                    hi,
                    lo,
                    width,
                },
            );
        }
        merged
    }

    /// Insert one runtime-selected region without enumerating packed bits.
    /// Masks are exact-width, including companion frames wider than one ABI
    /// word. The checked position retains the source access's bounds failure.
    pub(super) fn merge_dynamic_slice(
        &self,
        base: Expr,
        position: Expr,
        region_width: u32,
        value: Expr,
        width: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let ones = |bits: u32| {
            let mut words = vec![u64::MAX; bits.div_ceil(64) as usize];
            if !bits.is_multiple_of(64) {
                *words.last_mut().expect("nonempty mask") = (1u64 << (bits % 64)) - 1;
            }
            words_const(words)
        };
        let position = self.bind_source_expression(position, span);
        let mask = self.source_binary(BinOp::Shl, &ones(region_width), &position, span);
        let keep = self.source_binary(BinOp::Xor, &ones(width), &mask, span);
        let kept = self.source_binary(BinOp::And, &base, &keep, span);
        let masked = self.source_binary(BinOp::And, &value, &ones(region_width), span);
        let inserted = self.source_binary(BinOp::Shl, &masked, &position, span);
        let merged = self.source_binary(BinOp::Or, &kept, &inserted, span);
        // As in `merge_slice`: the companion is the base's, with the region's
        // replaced.
        if let Expr::Canonical { value: id, .. } = &merged {
            self.source_values.borrow_mut().dynamic_merges.insert(
                *id,
                source_values::DynamicMerge {
                    base,
                    value,
                    position,
                    region_width,
                    width,
                },
            );
        }
        merged
    }

    /// The signal an assignment target names, or `None` when it is not a simple
    /// place.
    pub(super) fn target_signal(&self, target: &ast::Expr) -> Option<SignalId> {
        // Prefer a constant-folded element path (`w[i+1]` with `i` bound in a
        // generate loop -> `w[3]`), so an unrolled constant index resolves to a
        // static element rather than falling through to a dynamic array write.
        if let Some(p) = self.folded_elem_path(target) {
            if let Some(&id) = self.locals.get(&p) {
                return Some(id);
            }
        }
        expr_path(target).and_then(|p| self.locals.get(&p).copied())
    }

    /// Render an element/field path with every index constant-folded through
    /// the current generate-loop environment (`w[i+1]` -> `w[3]`). `None` if any
    /// index is not a compile-time constant.
    pub(super) fn folded_elem_path(&self, e: &ast::Expr) -> Option<String> {
        match e {
            ast::Expr::Path(p) if p.segments.len() == 1 => Some(p.segments[0].text.clone()),
            ast::Expr::Field { base, field, .. } => {
                Some(format!("{}.{}", self.folded_elem_path(base)?, field.text))
            }
            ast::Expr::Index { base, index, .. } => {
                let i = self.eval_const(index, &self.cur_env)?;
                Some(format!("{}[{}]", self.folded_elem_path(base)?, i))
            }
            _ => None,
        }
    }
}

/// How many elements of a constant table a run-time index still selects
/// among one by one: no more instructions than a lookup takes.
const SELECTED_ELEMENTS: usize = 3;

/// The layout one step of an access path takes `layout` to: a field of a
/// struct, or an element of an array.
fn layout_step<'l>(layout: &'l SourceLayout, step: &AccessStep<'_>) -> Option<&'l SourceLayout> {
    match (step, &layout.kind) {
        (AccessStep::Field(name), LayoutKind::Struct { fields, .. }) => (fields.iter())
            .find(|field| field.name == *name)
            .map(|field| &field.layout),
        (AccessStep::Field(_), _) => None,
        (AccessStep::Index(_), LayoutKind::Array { element, .. }) => Some(element),
        (AccessStep::Index(_), _) => layout.composite_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_partial_writes_preserve_masks_and_share_dynamic_positions() {
        let span = crate::diag::Span::new(crate::diag::FileId(0), 20..29);
        let operand_span = crate::diag::Span::new(crate::diag::FileId(0), 11..18);
        let ones = |bits: u32| {
            if bits == 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            }
        };
        for width in [1, 64, 65, 128] {
            for region_width in [1, 4, 64, 65, 128]
                .into_iter()
                .filter(|region| *region <= width)
            {
                for position in [0, width - region_width] {
                    let mut sink = DiagnosticSink::new();
                    let resolved = Resolved::default();
                    let lowering = Lowering::new(&mut sink, &resolved);
                    let operand = |name: &str| {
                        let mut arena = lowering.source_values.borrow_mut();
                        let value = arena.import_test_fragment(
                            &Expr::CCall {
                                name: name.into(),
                                args: vec![],
                                f64_args: vec![],
                                integer_args: vec![],
                                f64_ret: false,
                                integer_ret: true,
                                c_args: Vec::new(),
                                c_ret: None,
                            },
                            operand_span,
                            None,
                        );
                        arena.reference(value)
                    };
                    let base = operand("base");
                    let value = operand("value");
                    let offset = operand("position");
                    let static_write = lowering.merge_slice(
                        base.clone(),
                        position + region_width - 1,
                        position,
                        value.clone(),
                        width,
                        span,
                    );
                    let dynamic_write = lowering.merge_dynamic_slice(
                        base,
                        offset,
                        region_width,
                        value,
                        width,
                        span,
                    );
                    let arena = lowering.source_values.borrow();
                    assert!(arena.ir.validate(0).is_empty());
                    assert_eq!(
                        arena
                            .ir
                            .values
                            .iter()
                            .filter(|node| matches!(
                                node.kind,
                                ProcessValueKind::ForeignCall { .. }
                            ))
                            .count(),
                        3
                    );
                    for base in [
                        0,
                        ones(width),
                        0x1234_5678_9abc_def0_9876_5432_1abc_def0 & ones(width),
                    ] {
                        for value in [0, u128::MAX, 0xaaaa_5555_aaaa_5555] {
                            // Evaluate the canonical DAG once in dependency order, including
                            // both words. This checks masks spanning the ABI-word boundary.
                            let mut values = Vec::<u128>::new();
                            for node in &arena.ir.values {
                                let result = match &node.kind {
                                    ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
                                        words.iter().enumerate().fold(0, |result, (index, word)| {
                                            result | (u128::from(*word) << (64 * index))
                                        })
                                    }
                                    ProcessValueKind::ForeignCall { name, .. } => {
                                        match name.as_str() {
                                            "base" => base,
                                            "value" => value,
                                            "position" => u128::from(position),
                                            _ => unreachable!(),
                                        }
                                    }
                                    ProcessValueKind::Binary {
                                        operation,
                                        left,
                                        right,
                                    } => {
                                        let (left, right) =
                                            (values[left.0 as usize], values[right.0 as usize]);
                                        match operation {
                                            ProcessBinaryOp::And => left & right,
                                            ProcessBinaryOp::Or => left | right,
                                            ProcessBinaryOp::Xor => left ^ right,
                                            ProcessBinaryOp::Shl => {
                                                left.checked_shl(right as u32).unwrap_or(0)
                                            }
                                            _ => panic!("unexpected merge operation"),
                                        }
                                    }
                                    _ => panic!("unexpected merge node"),
                                };
                                values.push(result);
                            }
                            let region = ones(region_width);
                            let expected = (base & (ones(width) ^ (region << position)))
                                | ((value & region) << position);
                            for expression in [&static_write, &dynamic_write] {
                                let Expr::Canonical { value: root, .. } = expression else {
                                    panic!("merge must be canonical")
                                };
                                assert_eq!(arena.ir.values[root.0 as usize].span, span);
                                assert_eq!(
                                    values[root.0 as usize], expected,
                                    "width={width} region={region_width} position={position}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
