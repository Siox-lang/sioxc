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

    /// A dynamic aggregate write (`mem[addr] = v`, `m[row][col] = v`, or
    /// `pack[slot].data = v`): enumerate every concrete scalar leaf and gate it
    /// by all runtime index comparisons. An out-of-range write matches no leaf
    /// after its checked index has latched the simulation failure.
    pub(super) fn dynamic_write(
        &mut self,
        target: &ast::Expr,
        value: &ast::Expr,
        cond: &Option<Expr>,
        sequential: bool,
        pending: &[NextUpdate],
    ) -> Option<Vec<NextUpdate>> {
        let (root, steps) = access_steps(target)?;
        if !steps
            .iter()
            .any(|step| matches!(step, AccessStep::Index(_)))
        {
            return None;
        }
        let mut targets = Vec::new();
        self.dynamic_write_targets(&root, &steps, None, &mut targets)?;
        // Lowered once, where a target takes it as one value: a struct is
        // lowered by its fields.
        let lowered = std::cell::OnceCell::new();
        let target_span = ast::expr_span(target);
        let mut updates = Vec::new();
        for target in targets {
            match target {
                DynamicWriteTarget::Whole { signal, hit } => updates.push(NextUpdate {
                    span: self.cur_span,
                    target: signal,
                    cond: self.source_write_guard(cond, hit, target_span),
                    expr: self.coerce_to_target(
                        signal,
                        lowered.get_or_init(|| self.lower_expr(value)).clone(),
                    ),
                    part: Vec::new(),
                }),
                DynamicWriteTarget::PackedElement {
                    signal,
                    position,
                    hit,
                    within: Some(within),
                } => {
                    let (layout, offset) = *within;
                    let width = self.out.signals[signal.0 as usize].width;
                    let field = self.signal_field(signal);
                    let bits = self
                        .element_leaves(&layout)
                        .iter()
                        .map(|leaf| leaf.bits())
                        .sum();
                    let base = self.slice_write_base(signal, sequential, pending);
                    let written = self.element_written(value, &lowered, &layout);
                    let stored = self.element_stored(&written, &layout, target_span);
                    let (expr, part) = match position {
                        Expr::Const(position) => {
                            let lo = u32::try_from(position).ok()? * field + offset;
                            let hi = lo + bits - 1;
                            let merged = self.merge_slice(base, hi, lo, stored, width, target_span);
                            (merged, vec![(hi, lo)])
                        }
                        position => {
                            let lowest = self.field_position(position, field, target_span);
                            let lowest = match offset {
                                0 => lowest,
                                offset => self.source_binary(
                                    BinOp::Add,
                                    &lowest,
                                    &Expr::Const(u64::from(offset)),
                                    target_span,
                                ),
                            };
                            let merged = self.merge_dynamic_slice(
                                base,
                                lowest,
                                bits,
                                stored,
                                width,
                                target_span,
                            );
                            (merged, Vec::new())
                        }
                    };
                    updates.push(NextUpdate {
                        span: self.cur_span,
                        target: signal,
                        cond: self.source_write_guard(cond, hit.clone(), target_span),
                        expr,
                        part,
                    });
                }
                DynamicWriteTarget::PackedElement {
                    signal,
                    position,
                    hit,
                    within: None,
                } => {
                    let width = self.out.signals[signal.0 as usize].width;
                    let field = self.signal_field(signal);
                    let base = self.slice_write_base(signal, sequential, pending);
                    let fixed = match position {
                        Expr::Const(position) => u32::try_from(position).ok(),
                        _ => None,
                    };
                    let fixed = fixed.map(|position| ElementSpan::one(position, field));
                    let expr = if let Some(element) = self.signal_composite(signal) {
                        let written = self.element_written(value, &lowered, element);
                        self.element_stored(&written, element, target_span)
                    } else if self.code_elements.contains_key(&signal.0) {
                        self.lower_signal_element(value, signal)
                    } else {
                        let expr = lowered.get_or_init(|| self.lower_expr(value));
                        self.value_bit_element(value, expr, signal)
                    };
                    let expr = match fixed {
                        Some(part) => self.merge_elements(base, part, expr, width, target_span),
                        None => self.merge_dynamic_slice(
                            base,
                            self.field_position(position, field, target_span),
                            field,
                            expr,
                            width,
                            target_span,
                        ),
                    };
                    updates.push(NextUpdate {
                        span: self.cur_span,
                        target: signal,
                        cond: self.source_write_guard(cond, hit.clone(), target_span),
                        expr,
                        part: fixed.map(ElementSpan::bits).into_iter().collect(),
                    });
                }
            }
        }
        Some(updates)
    }

    /// `value`, lowered as `expr`, as an element of a packed `signal` that
    /// keeps a value bit for each: the element holds the code written, whatever
    /// it is.
    fn value_bit_element(&self, value: &ast::Expr, expr: &Expr, signal: SignalId) -> Expr {
        let element = self.out.array_element_enums.get(&signal.0);
        let expr = element
            .and_then(|element| self.element_code(value, element))
            .map_or_else(|| expr.clone(), Expr::Const);
        let Some(encoding) = element.and_then(|element| self.logic_encoding(element)) else {
            return expr;
        };
        let span = ast::expr_span(value);
        let mut arena = self.source_values.borrow_mut();
        let value_bit = arena.value_bit(&expr, encoding, span);
        if !self.holds_metavalues(signal) {
            return value_bit;
        }
        drop(arena);
        let explicit = source_values::ExplicitMeta {
            elements: 1,
            meta: expr,
        };
        self.with_metavalues(&value_bit, explicit, span)
    }

    /// A whole struct written to an array element chosen at runtime
    /// (`slots[i] = { .tag = t, .val = v }`).
    ///
    /// The element has no signal of its own — its fields are `slots[0].tag`,
    /// `slots[0].val` — so the leaf lookup that the runtime-index expansion
    /// depends on found nothing and the statement was reported as an
    /// unassignable target. Everything around it lowered: the same write at a
    /// *constant* index, a single *field* of it at a runtime index, and a
    /// runtime index into an array of scalars.
    ///
    /// One update per element per field, each gated on the index matching that
    /// element, which is the same shape the scalar expansion produces.
    pub(super) fn dynamic_aggregate_write(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        cond: &Option<Expr>,
    ) -> Option<Vec<NextUpdate>> {
        let ast::Expr::Index { base, index, .. } = target else {
            return None;
        };
        if matches!(
            index.as_ref(),
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) {
            return None;
        }
        // A constant index already resolves to one element's leaves.
        if self.eval_const(index, &self.cur_env).is_some() {
            return None;
        }
        let base_path = expr_path(base)?;
        let indices = self.local_array.get(&base_path)?.clone();
        // Scalars are the existing dynamic_write path's business. Aggregate
        // elements share the contextual value and recursive leaf mapping.
        let layout = self.persisted_layout(&format!("{base_path}[{}]", indices.first()?))?;
        if !matches!(
            layout.kind,
            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
        ) {
            return None;
        }
        let Val::Fields(fields) = self.lower_shaped_source(value, &HashMap::new(), layout) else {
            return None;
        };
        let lowered_index = self.checked_runtime_index(index, &indices)?;
        let mut updates = Vec::new();
        for position in indices {
            let hit = self.source_binary(
                BinOp::Eq,
                &lowered_index,
                &self.source_index_label(position, ast::expr_span(index)),
                ast::expr_span(index),
            );
            for (field, expr) in &fields {
                let separator = if field.starts_with('[') { "" } else { "." };
                let Some(&signal) = self
                    .locals
                    .get(&format!("{base_path}[{position}]{separator}{field}"))
                else {
                    continue;
                };
                updates.push(NextUpdate {
                    span: self.cur_span,
                    target: signal,
                    cond: Some(self.source_and(cond.clone(), hit.clone(), ast::expr_span(target))),
                    expr: self.coerce_to_target(signal, expr.clone()),
                    part: Vec::new(),
                });
            }
        }
        (!updates.is_empty()).then_some(updates)
    }

    /// What `signal` already holds where this write appears — the base a
    /// read-modify-write must merge over.
    ///
    /// It is not enough to start from the signal's *prior* value. Each write
    /// produces a whole new value for the signal, and lowering keeps only
    /// the last one that fires: event-block updates are all staged from the
    /// pre-commit state and committed in order, and combinational drivers fold
    /// as `val = cond ? expr : val`. So a second partial write that merged over
    /// `Current(sig)` (or over nothing) silently threw the first one away —
    /// `word[1] = '1'; word[3] = '1';` set bit 3 alone. Folding the writes
    /// already lowered in this context gives each one the value its
    /// predecessors left behind, which is what the source says.
    pub(super) fn slice_write_base(
        &self,
        signal: SignalId,
        sequential: bool,
        pending: &[NextUpdate],
    ) -> Expr {
        let span = self
            .cur_span
            .unwrap_or(self.out.signals[signal.0 as usize].declaration_span);
        if sequential {
            // A clocked block reads the pre-commit value, so an unwritten
            // signal keeps `Current`. Earlier *blocks* of the same driver
            // context count too: an impl may write one signal from several
            // events, and each of those blocks contributes only when its own
            // event fires. Their updates are staged from the same pre-commit
            // state, so folding them symbolically is exactly what the backend
            // computes.
            let seed = self
                .hardware
                .event_blocks
                .iter()
                .filter(|block| block.ctx == self.cur_ctx)
                .flat_map(|block| {
                    block
                        .updates
                        .iter()
                        .filter(|update| update.target == signal)
                        .map(move |update| {
                            let guard = match &update.cond {
                                Some(cond) => {
                                    let span = update.span.unwrap_or(span);
                                    let arena = &mut *self.source_values.borrow_mut();
                                    let kind = ProcessValueKind::Binary {
                                        operation: ProcessBinaryOp::And,
                                        left: arena.append(&block.condition, span, None),
                                        right: arena.append(cond, span, None),
                                    };
                                    arena.link(kind, span)
                                }
                                None => block.condition.clone(),
                            };
                            (guard, update.expr.clone())
                        })
                })
                .fold(self.write_seed(signal, true), |acc, (guard, expr)| {
                    self.write_link(&guard, &expr, &acc, span)
                });
            // Then this block's own updates: each expression is a complete
            // next value, so a later one supersedes exactly when it fires.
            return pending
                .iter()
                .filter(|update| update.target == signal)
                .fold(seed, |acc, update| match &update.cond {
                    Some(cond) => {
                        self.write_link(cond, &update.expr, &acc, update.span.unwrap_or(span))
                    }
                    None => update.expr.clone(),
                });
        }
        // A partial driver of a resolved packed signal contributes `Z` on the
        // elements it does not name. That is what lets independent concurrent
        // slice assignments compose instead of forcing zero against one
        // another. One of an unresolved signal leaves them as they are.
        let seed = self.write_seed(signal, false);
        self.hardware
            .drivers
            .iter()
            .filter(|driver| driver.target == signal && driver.ctx == self.cur_ctx)
            .fold(seed, |acc, driver| match &driver.cond {
                Some(cond) => {
                    self.write_link(cond, &driver.expr, &acc, driver.span.unwrap_or(span))
                }
                None => driver.expr.clone(),
            })
    }

    /// `value` where `cond` holds and what the writes `before` it left
    /// elsewhere, the same node for every later write that asks.
    fn write_link(
        &self,
        cond: &Expr,
        value: &Expr,
        before: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let arena = &mut *self.source_values.borrow_mut();
        let kind = ProcessValueKind::Select {
            condition: arena.append(cond, span, None),
            then_value: arena.append(value, span, None),
            else_value: arena.append(before, span, None),
        };
        arena.link(kind, span)
    }

    /// What `signal` holds before its first write in a clocked block
    /// (`sequential`) or a continuous one, as one node.
    fn write_seed(&self, signal: SignalId, sequential: bool) -> Expr {
        let key = (signal, sequential);
        if let Some(seed) = self.source_values.borrow().seeds.get(&key) {
            return seed.clone();
        }
        let seed = if sequential {
            Expr::Current(signal)
        } else {
            self.unwritten(signal)
        };
        let span = self.out.signals[signal.0 as usize].declaration_span;
        let arena = &mut *self.source_values.borrow_mut();
        let seed = arena.append(&seed, span, None);
        let seed = arena.reference(seed);
        arena.seeds.insert(key, seed.clone());
        seed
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

    /// `source` as one element of the packed `signal`, whose elements are whole
    /// codes.
    fn lower_signal_element(&self, source: &ast::Expr, signal: SignalId) -> Expr {
        let element = self.code_elements.get(&signal.0).and_then(|&(element, _)| {
            self.named_source_layout((element, None), ast::expr_span(source))
        });
        match element {
            Some(element) => self.lower_element(source, &HashMap::new(), &element),
            None => Expr::Unknown,
        }
    }

    /// The value written into the elements `index` names of the packed
    /// `signal`: a character is its element's, with the companion a metavalue
    /// needs.
    pub(super) fn lower_packed_part(
        &self,
        source: &ast::Expr,
        signal: SignalId,
        index: &ast::Expr,
    ) -> Expr {
        if let Some(stored) = self.composite_part(source, signal, index) {
            return stored;
        }
        if self.code_elements.contains_key(&signal.0) {
            let path = &self.out.signals[signal.0 as usize].path;
            return match self.out.source_layouts.get(path) {
                Some(layout) => self.lower_part_value(source, layout, index, &HashMap::new()),
                None => Expr::Unknown,
            };
        }
        let code = (self.out.array_element_enums.get(&signal.0)).and_then(|element| {
            let code = self.element_code(source, element)?;
            let encoding = self.logic_encoding(element)?;
            Some((code, encoding.value_bit(code)?, encoding))
        });
        match code {
            None => self.lower_expr(source),
            Some((code, bit, encoding)) if encoding.binary.contains(&code) => Expr::Const(bit),
            Some((code, bit, _)) => {
                let explicit = source_values::ExplicitMeta::of(&[code]);
                self.with_metavalues(&Expr::Const(bit), explicit, ast::expr_span(source))
            }
        }
    }

    /// The signals a dynamic write may target, with the guard selecting each.
    pub(super) fn dynamic_write_targets(
        &self,
        path: &str,
        steps: &[AccessStep<'_>],
        hit: Option<Expr>,
        out: &mut Vec<DynamicWriteTarget>,
    ) -> Option<()> {
        let Some((step, rest)) = steps.split_first() else {
            let signal = *self.locals.get(path)?;
            out.push(DynamicWriteTarget::Whole {
                signal,
                hit: hit.unwrap_or(Expr::Const(1)),
            });
            return Some(());
        };
        match step {
            AccessStep::Field(field) => {
                self.dynamic_write_targets(&format!("{path}.{field}"), rest, hit, out)
            }
            AccessStep::Index(index) => {
                if let Some(indices) = self.local_array.get(path) {
                    // A constant one (a generate loop's) names one element.
                    let constant = self.eval_const(index, &self.cur_env);
                    if let Some(label) = constant.filter(|label| indices.contains(label)) {
                        return self.dynamic_write_targets(
                            &format!("{path}[{label}]"),
                            rest,
                            hit,
                            out,
                        );
                    }
                    let lowered_index = self.checked_runtime_index(index, indices)?;
                    for &position in indices {
                        let matches = self.source_binary(
                            BinOp::Eq,
                            &lowered_index,
                            &self.source_index_label(position, ast::expr_span(index)),
                            ast::expr_span(index),
                        );
                        self.dynamic_write_targets(
                            &format!("{path}[{position}]"),
                            rest,
                            Some(self.source_and(hit.clone(), matches, ast::expr_span(index))),
                            out,
                        )?;
                    }
                    return Some(());
                }
                if matches!(
                    index,
                    ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                ) {
                    return None;
                }
                let signal = *self.locals.get(path)?;
                // A field of an element of an array of structs, in place.
                let within = match rest {
                    [] => None,
                    steps => Some(Box::new(
                        self.element_part(self.signal_composite(signal)?, steps)?,
                    )),
                };
                let positions = self.packed_positions(path)?;
                if let Some(logical) = self.eval_const(index, &self.cur_env) {
                    let position = positions
                        .into_iter()
                        .find_map(|(label, position)| (label == logical).then_some(position))?;
                    out.push(DynamicWriteTarget::PackedElement {
                        signal,
                        position: Expr::Const(u64::from(position)),
                        hit: hit.unwrap_or(Expr::Const(1)),
                        within,
                    });
                    return Some(());
                }
                let labels: Vec<i64> = positions.iter().map(|(label, _)| *label).collect();
                let (left, right) = self.persisted_range(path)?;
                let lowered_index =
                    self.checked_runtime_index_with_bounds(index, &labels, left, right)?;
                // A packed signal is one storage leaf. Compute its physical
                // position once rather than generating a full-frame write for
                // every possible bit. Freeze label arithmetic as a kernel
                // integer before wide value/companion consumers widen it.
                let span = ast::expr_span(index);
                // Counted from the right label, the LSB (#853).
                let right_label = self.source_index_label(right, ast::expr_span(index));
                let position = if left <= right {
                    self.source_binary(BinOp::Sub, &right_label, &lowered_index, span)
                } else {
                    self.source_binary(BinOp::Sub, &lowered_index, &right_label, span)
                };
                let position = self.bind_source_scalar(position, span, crate::types::Ty::Integer);
                out.push(DynamicWriteTarget::PackedElement {
                    signal,
                    position,
                    hit: hit.unwrap_or(Expr::Const(1)),
                    within,
                });
                Some(())
            }
        }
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

    /// What a write of a slice (`y[3..0] = a;`) leaves in its signal, and the
    /// bits it covers.
    pub(super) fn slice_write(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        sequential: bool,
        pending: &[NextUpdate],
        span: crate::diag::Span,
    ) -> Option<(SignalId, Expr, (u32, u32))> {
        let (signal, part) = self.slice_target(target)?;
        let ast::Expr::Index { index, .. } = target else {
            return None;
        };
        let value = self.lower_packed_part(value, signal, index);
        let width = self.out.signals[signal.0 as usize].width;
        let base = self.slice_write_base(signal, sequential, pending);
        let merged = self.merge_elements(base, part, value, width, span);
        Some((signal, merged, part.bits()))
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

    /// Expand a whole-struct assignment (`bus = Bus { .. }`, `mem[0] = E { .. }`)
    /// into one write per leaf field.
    ///
    /// A struct signal is many leaves and no single id, so `target_signal`
    /// returns `None` for it. The combinational path had this expansion and
    /// the clocked path did not, so registering a bus — the ordinary way to
    /// write a pipeline stage — failed with "`e` cannot be assigned to",
    /// which reads as though the signal were an input.
    ///
    /// `Some` whenever the target *is* a struct path, so the caller stops
    /// rather than falling through to a diagnostic about a different problem.
    pub(super) fn struct_assign_leaves(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
    ) -> Option<Vec<(SignalId, Expr)>> {
        let path = self
            .folded_elem_path(target)
            .or_else(|| expr_path(target))?;
        if !matches!(
            self.persisted_layout(&path)?.kind,
            LayoutKind::Struct { .. }
        ) {
            return None;
        }
        self.aggregate_assign_leaves(target, value)
    }

    /// Expand a whole-array assignment (`g = src`, `g = [3, 4]`, `g = f()`)
    /// into one write per element.
    ///
    /// An array signal is many element signals and no single id, so
    /// `target_signal` returns `None` for it. The combinational path has had
    /// this expansion; the clocked path had none, so *every* array assignment
    /// in an event block — from another array, from a literal, from a call —
    /// fell through to the target check and reported `g` as something that
    /// cannot be assigned to. Registering an array is the ordinary way to
    /// write a pipeline, and it named the innocent half of the statement.
    /// `y[0..1] = [a, b]` on an unpacked array: one element write per
    /// position, from an array literal, a constant slice, or a whole array.
    /// Lowered as one write, it had no form and reported a scheduler error
    /// (#185). `None` when this is not such a write.
    pub(super) fn array_slice_statements(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        span: crate::diag::Span,
    ) -> Option<Vec<ast::Stmt>> {
        let stored = |e: &ast::Expr| {
            (self.folded_elem_path(e).or_else(|| expr_path(e)))
                .and_then(|path| self.persisted_layout(&path))
        };
        let layout = |e: &ast::Expr| stored(e).map(|layout| layout.kind.clone());
        // An array of vectors or structs in one signal, written element by
        // element as an array stored apart is.
        let composite =
            |e: &ast::Expr| stored(e).is_some_and(|layout| layout.composite_element().is_some());
        // A constant table (`TABLE[1..2]`, `COPY`) is an array of values,
        // with no storage layout; read whole or sliced it had no hardware
        // form (#261).
        let table = |e: &ast::Expr| self.const_array_for(e);
        let array = |e: &ast::Expr| {
            matches!(layout(e), Some(LayoutKind::Array { .. }))
                || composite(e)
                || table(e).is_some()
        };
        let bounds = |lo: &ast::Expr, hi: &ast::Expr| {
            Some(loop_range(
                self.eval_const(lo, &self.cur_env)?,
                self.eval_const(hi, &self.cur_env)?,
            ))
        };
        let sliced = |e: &ast::Expr| {
            matches!(e, ast::Expr::Index { index, .. }
                if matches!(index.as_ref(), ast::Expr::Range { .. }))
        };
        let (base, targets) = match target {
            ast::Expr::Index { base, index, .. } if sliced(target) && array(base) => {
                let ast::Expr::Range { lo, hi, .. } = index.as_ref() else {
                    return None;
                };
                (base.as_ref(), bounds(lo, hi)?)
            }
            // A whole array from a slice (`sub = matrix[1..2]`, #182) or a
            // table: its own indices, in order.
            _ if sliced(value) || table(value).is_some() => {
                let range = match layout(target) {
                    Some(LayoutKind::Array {
                        range: Some(range), ..
                    }) => range,
                    // A table into an array of vectors, element by element.
                    _ if table(value).is_some() && composite(target) => {
                        stored(target)?.index_range()?
                    }
                    _ => return None,
                };
                (target, loop_range(range.left, range.right))
            }
            _ => return None,
        };
        let label = |n: i64| ast::Expr::Int {
            text: n.to_string(),
            span,
        };
        let at = |source: &ast::Expr, n: i64| ast::Expr::Index {
            base: Box::new(source.clone()),
            index: Box::new(label(n)),
            span,
        };
        let elements: Vec<ast::Expr> = match value {
            ast::Expr::Array { elems, .. } => elems.clone(),
            ast::Expr::Index {
                base: source,
                index,
                ..
            } if array(source) => {
                let ast::Expr::Range { lo, hi, .. } = index.as_ref() else {
                    return None;
                };
                bounds(lo, hi)?.into_iter().map(|n| at(source, n)).collect()
            }
            whole if table(whole).is_some() => table(whole)?
                .labelled()
                .map(|(label, _)| at(whole, label))
                .collect(),
            _ => return None,
        };
        if elements.len() != targets.len() {
            return None;
        }
        Some(
            targets
                .into_iter()
                .zip(elements)
                .map(|(to, element)| ast::Stmt::Assign {
                    label: None,
                    target: at(base, to),
                    value: element,
                    after: None,
                    span,
                })
                .collect(),
        )
    }

    /// `{x, y} = c` with `c: [Logic; 2]`, an array stored per element: one
    /// element per part, most significant (highest label) first, as the
    /// spec orders a concatenation. Read as one signal, `c` was "not in
    /// scope" (#249). `None` unless the parts match the elements one to one.
    pub(super) fn concat_from_array(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
    ) -> Option<Vec<ast::Stmt>> {
        let ast::Expr::Concat { parts, span } = target else {
            return None;
        };
        let path = self.folded_elem_path(value).or_else(|| expr_path(value))?;
        // A packed vector of enum elements (`[Logic; 2]`) too: its parts are
        // elements, not raw bits, and sliced bitwise a `Logic` part read
        // one value bit as a whole discriminant.
        let range = match &self.persisted_layout(&path)?.kind {
            LayoutKind::Array {
                range: Some(range), ..
            }
            | LayoutKind::Packed {
                range: Some(range),
                element_enum: Some(_),
                ..
            } => *range,
            _ => return None,
        };
        let mut labels = loop_range(range.left, range.right);
        if labels.len() != parts.len() {
            return None;
        }
        labels.sort_unstable_by(|a, b| b.cmp(a));
        // An empty span carries no checked type: the concatenation's own
        // span is typed as the whole vector.
        let span = &crate::diag::Span {
            start: span.end,
            ..*span
        };
        // Nor does the value convert, as it does to be read as that vector.
        let mut value = value.clone();
        match &mut value {
            ast::Expr::Path(path) => path.span = *span,
            ast::Expr::Field { span: at, .. } | ast::Expr::Index { span: at, .. } => *at = *span,
            _ => {}
        }
        Some(
            parts
                .iter()
                .zip(labels)
                .map(|(part, label)| ast::Stmt::Assign {
                    label: None,
                    target: part.clone(),
                    value: ast::Expr::Index {
                        base: Box::new(value.clone()),
                        index: Box::new(ast::Expr::Int {
                            text: label.to_string(),
                            span: *span,
                        }),
                        span: *span,
                    },
                    after: None,
                    span: *span,
                })
                .collect(),
        )
    }

    pub(super) fn array_assign_leaves(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
    ) -> Option<Vec<(SignalId, Expr)>> {
        // `dout[0..1] = din` under a clock: a slice of an array (#319).
        if let ast::Expr::Index { base, index, .. } = target {
            if matches!(
                index.as_ref(),
                ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
            ) && self
                .folded_elem_path(base)
                .or_else(|| expr_path(base))
                .and_then(|path| self.persisted_layout(&path))
                .is_some_and(|layout| matches!(layout.kind, LayoutKind::Array { .. }))
            {
                return self.aggregate_assign_leaves(target, value);
            }
        }
        let path = self
            .folded_elem_path(target)
            .or_else(|| expr_path(target))?;
        if !matches!(self.persisted_layout(&path)?.kind, LayoutKind::Array { .. }) {
            return None;
        }
        self.aggregate_assign_leaves(target, value)
    }

    /// The signal an assignment target names, or `None` when it is not a simple
    /// place.
    pub(super) fn target_signal(&self, target: &ast::Expr) -> Option<SignalId> {
        if let Some(signal) = self.source_call_signal(target) {
            return signal;
        }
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

    /// Signals assigned on *every* path through an if/else — a terminal `else`
    /// supplies the complement, so these are fully covered and are not latches
    /// even though each driver is conditional. Without a terminal `else` the
    /// fall-through path assigns nothing, so nothing is covered. An
    /// event-controlled branch is sequential (not a combinational latch).
    pub(super) fn if_covered_targets(&self, iff: &ast::IfStmt) -> std::collections::BTreeSet<u32> {
        use std::collections::BTreeSet;
        if expr_is_event(&iff.cond) {
            return BTreeSet::new();
        }
        let then = self.block_covered_targets(&iff.then);
        let els = match iff.else_.as_deref() {
            Some(ast::ElseBranch::Block(b)) => self.block_covered_targets(b),
            Some(ast::ElseBranch::If(inner)) => self.if_covered_targets(inner),
            None => return BTreeSet::new(),
        };
        then.intersection(&els).copied().collect()
    }

    /// Signals assigned by *every* arm of a match that names every variant of
    /// its scrutinee's enum — the match equivalent of a terminal `else`. Empty
    /// when the scrutinee is not an enum, when a variant is unmatched, or when
    /// the match already has a wildcard (which the caller handles).
    pub(super) fn match_covered_targets(
        &self,
        m: &ast::MatchStmt,
    ) -> std::collections::BTreeSet<u32> {
        use std::collections::BTreeSet;
        // A catch-all arm (`_`, `(_, _)`, `A | _`) completes any match; so
        // does naming every variant of an enum scrutinee. Either way a
        // target is covered only when every arm assigns it: the `_` arm's
        // targets alone were taken as covered, so `0 => {}` / `_ => y = 1`
        // drew no latch warning, and an aggregate the `_` arm wrote whole
        // drew one per element (#331).
        if !m.arms.iter().any(|arm| catches_all(&arm.pattern))
            && !self.covered_matches.contains(&m.span)
            && !self.names_every_value(m)
        {
            return BTreeSet::new();
        }
        let mut covered: Option<BTreeSet<u32>> = None;
        for arm in &m.arms {
            let here = self.block_covered_targets(&arm.body);
            covered = Some(match covered {
                Some(prev) => prev.intersection(&here).copied().collect(),
                None => here,
            });
        }
        covered.unwrap_or_default()
    }

    /// Whether a match's arms name every value of its enum scrutinee, or
    /// every combination of a tuple of enums (`match (s, m)` over
    /// `(A, X)`..`(B, Y)`, #342), with `_` standing for a whole position.
    fn names_every_value(&self, m: &ast::MatchStmt) -> bool {
        use std::collections::HashSet;
        let positions = match &m.scrutinee {
            ast::Expr::Tuple { elems, .. } => elems.iter().collect::<Vec<_>>(),
            scrutinee => vec![scrutinee],
        };
        let Some(domains) = positions
            .iter()
            .map(|position| {
                let ty = self.operand_type(position)?;
                Some(
                    self.enum_members_of(ty)?
                        .map(|(name, _)| name.to_owned())
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        // ponytail: enumerates the combinations; a wide tuple of big enums
        // is not proved and keeps its latch warning.
        let total = domains
            .iter()
            .map(Vec::len)
            .try_fold(1usize, usize::checked_mul);
        if total.is_none_or(|total| total > 4096) {
            return false;
        }
        let names = |pattern: &ast::Pattern, domain: &[String]| -> Vec<String> {
            if catches_all(pattern) {
                return domain.to_vec();
            }
            let mut named = HashSet::new();
            collect_named_variants(pattern, &mut named);
            named.into_iter().collect()
        };
        let mut covered: HashSet<Vec<String>> = HashSet::new();
        for arm in &m.arms {
            let per_position = match (&arm.pattern, positions.len()) {
                (ast::Pattern::Tuple { elems, .. }, n) if elems.len() == n && n > 1 => elems
                    .iter()
                    .zip(&domains)
                    .map(|(pattern, domain)| names(pattern, domain))
                    .collect::<Vec<_>>(),
                (pattern, 1) => vec![names(pattern, &domains[0])],
                _ => continue,
            };
            let mut combinations = vec![Vec::new()];
            for choices in per_position {
                combinations = combinations
                    .into_iter()
                    .flat_map(|prefix: Vec<String>| {
                        choices.iter().map(move |choice| {
                            let mut next = prefix.clone();
                            next.push(choice.clone());
                            next
                        })
                    })
                    .collect();
            }
            covered.extend(combinations);
        }
        total == Some(covered.len())
    }

    /// Signals a block assigns on every path: its direct assignment targets,
    /// plus any target fully covered by a nested if/else.
    pub(super) fn block_covered_targets(&self, b: &ast::Block) -> std::collections::BTreeSet<u32> {
        let mut out = std::collections::BTreeSet::new();
        let mut local_names = std::collections::HashSet::new();
        for s in &b.stmts {
            match s {
                ast::Stmt::Let(declaration) => {
                    local_names.insert(declaration.name.text.as_str());
                }
                ast::Stmt::Assign { target, .. } => {
                    let root = access_steps(target).map(|(root, _)| root);
                    if root.as_deref().is_some_and(|root| {
                        local_names.contains(root) || self.block_local_named(root).is_some()
                    }) {
                        continue;
                    }
                    if let Some(covered) = self.source_call_covered_targets(target) {
                        out.extend(covered);
                        continue;
                    }
                    if let Some(id) = self.target_signal(target) {
                        out.insert(id.0);
                    } else if let Some(path) =
                        self.folded_elem_path(target).or_else(|| expr_path(target))
                    {
                        if self.persisted_layout(&path).is_some_and(|layout| {
                            matches!(
                                layout.kind,
                                LayoutKind::Array { .. } | LayoutKind::Struct { .. }
                            )
                        }) {
                            let fields = format!("{path}.");
                            let elements = format!("{path}[");
                            out.extend(self.locals.iter().filter_map(|(name, signal)| {
                                (name.starts_with(&fields) || name.starts_with(&elements))
                                    .then_some(signal.0)
                            }));
                        }
                    }
                }
                ast::Stmt::If(inner) => out.extend(self.if_covered_targets(inner)),
                _ => {}
            }
        }
        out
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
