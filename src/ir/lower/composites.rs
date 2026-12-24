//! Arrays of vectors and structs in one signal, each element in a field
//! (`docs/proposals/packed-storage.md`, step 6).
//!
//! An element holds its leaves side by side, as `storage::stored_leaves` lays
//! them out: a vector its value plane and then its companion, a scalar its
//! bits. Reading a leaf gives the vector a signal of its own would give, its
//! codes being the bits from its value plane on. Writing one puts the codes of
//! the written value there; those are known once metavalues are propagated,
//! so a write first holds the value plane and [`Lowering::store_leaf_codes`]
//! puts the codes in later.

use super::source_values::{ExplicitMeta, LeafCodes};
use super::*;
use crate::ir::storage::{codes_held, companion_spans, stored_leaves, StoredLeaf};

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

    /// Whether `base[index]` is an element of an array of vectors or structs,
    /// or a part of a vector that is one.
    pub(super) fn composite_index(&self, base: &ast::Expr, index: &ast::Expr) -> bool {
        let range = matches!(
            index,
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        );
        if self.composite_operand(base).is_some() {
            return !range;
        }
        match base {
            ast::Expr::Index {
                base: inner,
                index: selected,
                ..
            } => {
                self.composite_index(inner, selected)
                    && (self.source_operand_layout(base, &HashMap::new()))
                        .is_some_and(|layout| matches!(layout.kind, LayoutKind::Packed { .. }))
            }
            _ => false,
        }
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

    /// The part of an element of `element` that the field `steps` name
    /// (`.x`, `.inner.y`): its layout, and its lowest bit in the element's
    /// field, as `storage::stored_leaves` lays them out.
    pub(super) fn element_part(
        &self,
        element: &SourceLayout,
        steps: &[AccessStep<'_>],
    ) -> Option<(SourceLayout, u32)> {
        let mut layout = element;
        let mut offset = 0;
        for step in steps {
            let AccessStep::Field(name) = step else {
                return None;
            };
            let LayoutKind::Struct { fields, .. } = &layout.kind else {
                return None;
            };
            let at = fields.iter().position(|field| field.name == *name)?;
            for before in &fields[..at] {
                let leaves = self.element_leaves(&before.layout);
                offset += leaves.iter().map(StoredLeaf::bits).sum::<u32>();
            }
            layout = &fields[at].layout;
        }
        Some((layout.clone(), offset))
    }

    /// What `source` writes to an element, or a part of one, of `layout`: a
    /// struct its fields, anything else one value, `lowered` once.
    pub(super) fn element_written(
        &self,
        source: &ast::Expr,
        lowered: &std::cell::OnceCell<Expr>,
        layout: &SourceLayout,
    ) -> Val {
        match layout.kind {
            LayoutKind::Struct { .. } => self.lower_shaped_source(source, &HashMap::new(), layout),
            _ => Val::Scalar(lowered.get_or_init(|| self.lower_expr(source)).clone()),
        }
    }

    /// The width of a part of an element of an array of vectors or structs
    /// in one signal (`ps[i].x`): its type's, not its field's.
    pub(super) fn composite_part_width(&self, expression: &ast::Expr) -> Option<u32> {
        self.composite_root(expression)?;
        let layout = self.source_operand_layout(expression, &HashMap::new())?;
        u32::try_from(layout.bit_width()?).ok()
    }

    /// An output port `child` driving `place` in its own context, as
    /// `place = child;` would.
    pub(super) fn connect_output_place(&mut self, place: &ast::Expr, child: SignalId) {
        let span = ast::expr_span(place);
        let name = format!("$port{}", child.0);
        self.locals.insert(name.clone(), child);
        let saved = self.cur_ctx;
        self.next_ctx();
        self.ctx_span.insert(self.cur_ctx, span);
        let statement = ast::Stmt::Assign {
            label: None,
            target: place.clone(),
            value: ast::Expr::Path(ast::Path {
                segments: vec![ast::Ident { text: name, span }],
                span,
            }),
            after: None,
            span,
        };
        self.lower_stmt(&statement, None);
        self.cur_ctx = saved;
    }

    /// Whether the packed `signal` is an array of vectors or structs whose
    /// vectors can hold metavalues, an array's in one of its fields too.
    pub(super) fn composite_holds_codes(&self, signal: SignalId) -> bool {
        let holds = codes_held(&self.out.logic_encodings);
        (self.signal_composite(signal))
            .is_some_and(|element| !companion_spans(element, &holds).is_empty())
    }

    /// The layout of `expression`, if it is an array of vectors or structs.
    pub(super) fn composite_operand(&self, expression: &ast::Expr) -> Option<SourceLayout> {
        let layout = self.source_operand_layout(expression, &HashMap::new())?;
        layout.composite_element().is_some().then_some(layout)
    }

    /// What an element holds, read from its stored bits `field`: a vector's
    /// value, with its codes as its companion, or a struct's fields.
    pub(super) fn element_value(
        &self,
        field: &Expr,
        element: &SourceLayout,
        span: crate::diag::Span,
    ) -> Val {
        let leaves = self.element_leaves(element);
        if let [leaf] = leaves.as_slice() {
            if leaf.path.is_empty() {
                return Val::Scalar(self.leaf_value(field, leaf, span));
            }
        }
        Val::Fields(
            leaves
                .iter()
                .map(|leaf| {
                    let name = leaf.path.trim_start_matches('.').to_owned();
                    (name, self.leaf_value(field, leaf, span))
                })
                .collect(),
        )
    }

    /// The stored bits of the element of the packed `value` of `layout` that
    /// `index` selects: a run-time index shifts it down, so that it touches
    /// that field alone.
    pub(super) fn composite_field_at(
        &self,
        value: &Expr,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let span = ast::expr_span(index);
        if let Some(part) = self.constant_packed_index(layout, index, env) {
            return Some(self.packed_elements(value, part, span));
        }
        let field = layout.field();
        let position = self.composite_position(layout, index, env)?;
        let shifted = self.source_binary(BinOp::Shr, value, &position, span);
        Some(self.source_slice(&shifted, field - 1, 0, span))
    }

    /// The lowest bit of the field a run-time `index` selects in a value of
    /// the array of vectors or structs `layout`.
    fn composite_position(
        &self,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let span = ast::expr_span(index);
        let range = layout.index_range()?;
        let labels = loop_range(range.left, range.right);
        let lowered = self.bind_source_expression(self.lower_scalar_env(index, env), span);
        let checked =
            self.checked_lowered_index(lowered, span, &labels, range.left, range.right)?;
        // Counted from the right label, the lowest field (#853).
        let right = self.source_index_label(range.right, span);
        let position = if range.left <= range.right {
            self.source_binary(BinOp::Sub, &right, &checked, span)
        } else {
            self.source_binary(BinOp::Sub, &checked, &right, span)
        };
        Some(self.field_position(position, layout.field(), span))
    }

    /// `old`, a value of the array of vectors or structs `layout`, with the
    /// element `index` names holding the bits `stored`.
    pub(super) fn composite_replace_stored(
        &self,
        old: &Expr,
        layout: &SourceLayout,
        index: &ast::Expr,
        stored: Expr,
        env: &HashMap<String, Val>,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let width = layout.packed_width()?;
        if let Some(part) = self.constant_packed_index(layout, index, env) {
            return Some(self.merge_elements(old.clone(), part, stored, width, span));
        }
        let position = self.composite_position(layout, index, env)?;
        let field = layout.field();
        Some(self.merge_dynamic_slice(old.clone(), position, field, stored, width, span))
    }

    /// `old`, a value of the array of structs `layout`, with the part
    /// `fields` names of its element at `index` replaced by what `value`
    /// stores there: `pts[i].x = v`, or the element where `fields` is empty.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn composite_replace_part(
        &self,
        old: &Expr,
        layout: &SourceLayout,
        index: &ast::Expr,
        fields: &[AccessStep<'_>],
        value: &ast::Expr,
        env: &HashMap<String, Val>,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let element = layout.composite_element()?;
        if fields.is_empty() {
            let whole = self.lower_shaped_source(value, env, element);
            let stored = self.element_stored(&whole, element, span);
            return self.composite_replace_stored(old, layout, index, stored, env, span);
        }
        let (written, offset) = self.element_part(element, fields)?;
        let whole = self.lower_shaped_source(value, env, &written);
        let bits: u32 = (self.element_leaves(&written).iter())
            .map(StoredLeaf::bits)
            .sum();
        let stored = self.element_stored(&whole, &written, span);
        let field = self.composite_field_at(old, layout, index, env)?;
        let (hi, lo) = (offset + bits - 1, offset);
        let stored = self.merge_slice(field, hi, lo, stored, layout.field(), span);
        self.composite_replace_stored(old, layout, index, stored, env, span)
    }

    /// `base[index] = value` where `base` is, or is in, a block local and an
    /// array of vectors or structs: its field replaced in the local's value.
    /// `false` when the target is no such element.
    pub(super) fn assign_block_composite(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        cond: &Option<Expr>,
    ) -> bool {
        // `pairs[i].value = v`: a field of an element, whose bits are read,
        // have it replaced and are written back.
        let mut fields = Vec::new();
        let mut target = target;
        while let ast::Expr::Field { base, field, .. } = target {
            fields.push(AccessStep::Field(&field.text));
            target = base;
        }
        fields.reverse();
        let ast::Expr::Index { base, index, .. } = target else {
            return false;
        };
        let ranged = |index: &ast::Expr| {
            matches!(
                index,
                ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
            )
        };
        // `tarr[1][7..4] = x`: bits of an element, which is read, has them
        // replaced and is written back.
        let (base, index, part) = match base.as_ref() {
            ast::Expr::Index {
                base: inner,
                index: element,
                ..
            } if ranged(index) && !ranged(element) => (inner, element, Some(index.as_ref())),
            _ if ranged(index) => return false,
            _ => (base, index, None),
        };
        if part.is_some() && !fields.is_empty() {
            return false;
        }
        let Some((root, steps)) = access_steps(base) else {
            return false;
        };
        let Some((scope, previous)) = self.block_local_named(&root) else {
            return false;
        };
        let Some(layout) = self.source_operand_layout(base, &HashMap::new()) else {
            return false;
        };
        let Some(element) = layout.composite_element() else {
            return false;
        };
        let span = ast::expr_span(target);
        let env = HashMap::new();
        // Bits of a vector, not of an array in a field.
        let vector = match element.kind {
            LayoutKind::Packed { width, .. } if element.composite_element().is_none() => {
                Some(width)
            }
            _ => None,
        };
        if part.is_some() && vector.is_none() {
            return false;
        }
        let within = match fields.is_empty() {
            true => None,
            false => match self.element_part(element, &fields) {
                Some(within) => Some(within),
                None => return false,
            },
        };
        let whole = (part.is_none() && within.is_none())
            .then(|| self.lower_shaped_source(value, &env, element));
        let replace = |old: &Expr, hit: Option<Expr>| -> Option<Expr> {
            let stored = match (&whole, part, vector, &within) {
                (_, _, _, Some(_)) => None,
                (Some(whole), ..) => Some(self.element_stored(whole, element, span)),
                (None, Some(part), Some(width), _) => {
                    let bits = self.source_packed_slice_bounds(element, part, &env)?;
                    let field = self.composite_field_at(old, &layout, index, &env)?;
                    let Val::Scalar(before) = self.element_value(&field, element, span) else {
                        return None;
                    };
                    let replacement = self.lower_part_value(value, element, part, &env);
                    let written =
                        Val::Scalar(self.merge_elements(before, bits, replacement, width, span));
                    Some(self.element_stored(&written, element, span))
                }
                _ => return None,
            };
            let new = match stored {
                Some(stored) => {
                    self.composite_replace_stored(old, &layout, index, stored, &env, span)?
                }
                None => {
                    self.composite_replace_part(old, &layout, index, &fields, value, &env, span)?
                }
            };
            let fire = match hit {
                Some(hit) => self.source_and(cond.clone(), hit, span),
                None => match cond {
                    Some(cond) => cond.clone(),
                    None => return Some(new),
                },
            };
            Some(self.source_select(&fire, &new, old, span))
        };
        let next = match (previous.value.clone(), steps.is_empty()) {
            (Val::Scalar(old), true) => replace(&old, None).map(Val::Scalar),
            (Val::Fields(mut fields), false) => {
                let mut targets = Vec::new();
                if self
                    .block_dynamic_targets(&previous.ty, "", &steps, None, &mut targets)
                    .is_none()
                {
                    return false;
                }
                for (prefix, hit) in targets {
                    let Some((_, old)) = fields.iter_mut().find(|(name, _)| *name == prefix) else {
                        return false;
                    };
                    let Some(next) = replace(old, Some(hit)) else {
                        return false;
                    };
                    *old = next;
                }
                Some(Val::Fields(fields))
            }
            _ => None,
        };
        let Some(next) = next else {
            return false;
        };
        self.store_block_local(scope, root, next, previous.ty.clone(), span);
        true
    }

    /// One leaf read from the stored bits of its element. A vector's codes
    /// are the bits from its value plane on, once something can write a
    /// metavalue there ([`Self::find_composite_codes`]).
    pub(super) fn leaf_value(
        &self,
        field: &Expr,
        leaf: &StoredLeaf,
        span: crate::diag::Span,
    ) -> Expr {
        let mut arena = self.source_values.borrow_mut();
        let bits = arena.slice(field, leaf.offset + leaf.value - 1, leaf.offset, span);
        // A node of its own, so that what reads its elements finds its codes.
        let value = arena.at_width(&bits, leaf.value, span);
        if !leaf.codes {
            if let Expr::Canonical { value: id, .. } = &value {
                arena.set_leaf_plain(*id);
            }
        }
        if leaf.codes {
            let top = leaf.offset + leaf.bits() - 1;
            let plane = arena.raw_slice(field, leaf.offset + leaf.value - 1, leaf.offset, span);
            let meta = arena.raw_slice(field, top, leaf.offset + leaf.value, span);
            let codes = arena.paired(plane, meta, leaf.value, span);
            if let Expr::Canonical { value: id, .. } = &value {
                let meta = ExplicitMeta {
                    elements: leaf.value,
                    meta: codes,
                };
                arena.leaf_reads.insert(*id, meta);
            }
        }
        value
    }

    /// Give the leaves read from arrays of vectors that something can write
    /// a metavalue to their codes; whether it can is found as companions are,
    /// so this is one step of [`Self::discover_companions`]. An array holds
    /// one if a write of it stores a vector that has one, or copies an array
    /// that holds one. Whether any read was given its codes.
    pub(super) fn find_composite_codes(&self) -> bool {
        let mut presence = HashMap::new();
        // What each write of an array, and each leaf read, depends on: the
        // arrays it reads and whether a vector it stores can hold metavalues.
        let mut sources = |expression: &Expr| -> (Vec<u32>, bool) {
            let (signals, written, known) = {
                let arena = self.source_values.borrow();
                let mut signals = Vec::new();
                let mut written = Vec::new();
                let mut known = false;
                for id in arena.reachable(expression) {
                    known |= arena.leaf_known.contains(&id);
                    match &arena.ir.values[id.0 as usize].kind {
                        ProcessValueKind::Signal { signals: read, .. } => signals.extend(
                            (read.iter().map(|signal| signal.0))
                                .filter(|signal| self.composite_elements.contains_key(signal)),
                        ),
                        _ => written
                            .extend(arena.leaf_codes.get(&id).map(|(value, ..)| value.clone())),
                    }
                }
                (signals, written, known)
            };
            let dirty = known
                || (written.iter()).any(|value| self.source_meta_exists(value, &mut presence));
            (signals, dirty)
        };
        let writes: Vec<(u32, (Vec<u32>, bool))> = (self.hardware.drivers.iter())
            .map(|driver| (driver.target, &driver.expr))
            .chain(self.hardware.event_blocks.iter().flat_map(|block| {
                (block.updates.iter()).map(|update| (update.target, &update.expr))
            }))
            .filter(|(target, _)| self.composite_elements.contains_key(&target.0))
            .map(|(target, expression)| (target.0, sources(expression)))
            .collect();
        let mut holding: HashSet<u32> = self.composite_inputs.clone();
        loop {
            let before = holding.len();
            for (target, (signals, dirty)) in &writes {
                if *dirty || signals.iter().any(|signal| holding.contains(signal)) {
                    holding.insert(*target);
                }
            }
            if holding.len() == before {
                break;
            }
        }
        let reads: Vec<ProcessValueId> = {
            let mut reads: Vec<_> = self
                .source_values
                .borrow()
                .leaf_reads
                .keys()
                .copied()
                .collect();
            reads.sort_unstable_by_key(|id| id.0);
            reads
        };
        let mut given = false;
        for read in reads {
            let reference = self.source_values.borrow().reference(read);
            let (signals, dirty) = sources(&reference);
            if dirty || signals.iter().any(|signal| holding.contains(signal)) {
                let mut arena = self.source_values.borrow_mut();
                let meta = arena.leaf_reads.remove(&read).expect("a leaf read");
                arena.set_explicit_meta(read, meta);
                arena.leaf_given.push(read);
                given = true;
            }
        }
        given
    }

    /// Put the codes of each vector written into a value of an array of
    /// vectors, a local's rather than a signal's, where a leaf read of it
    /// reads them: in its order, so a read of one written from another reads
    /// that one's codes as they are.
    pub(super) fn store_read_codes(&self) {
        let mut given = std::mem::take(&mut self.source_values.borrow_mut().leaf_given);
        given.sort_unstable_by_key(|id| id.0);
        let mut temps = MetaTemps::inline_only();
        for read in given {
            let explicit = self
                .source_values
                .borrow()
                .explicit_meta
                .get(&read)
                .cloned();
            let Some(mut explicit) = explicit else {
                continue;
            };
            self.store_leaf_codes(&mut explicit.meta, &mut temps);
            (self.source_values.borrow_mut()).set_explicit_meta(read, explicit);
        }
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
                lower => {
                    let joined = arena.binary(BinOp::Or, &lower, &placed, span);
                    if let Expr::Canonical { value, .. } = &joined {
                        arena.disjoint_joins.insert(*value);
                    }
                    joined
                }
            };
        }
        stored
    }

    /// An array of vectors or structs of `layout` whose elements are
    /// `values`, the first one leftmost, each in its field as it is stored.
    pub(super) fn composite_value(
        &self,
        values: &[Val],
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let element = layout.composite_element()?;
        let count = layout.index_range()?.len()?;
        if values.len() as u64 != count {
            return None;
        }
        let stored = (values.iter())
            .map(|value| self.element_stored(value, element, span))
            .collect();
        Some(self.join_stored(stored, layout.field(), span))
    }

    /// The array of vectors or structs of `layout` whose elements `value`
    /// holds apart, each named by its label (`[2]`, `[2].x`).
    pub(super) fn fields_composite(
        &self,
        value: Val,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let Val::Fields(fields) = value else {
            return None;
        };
        let range = layout.index_range()?;
        let mut values = Vec::new();
        for label in loop_range(range.left, range.right) {
            let prefix = format!("[{label}]");
            let mut element = Vec::new();
            for (name, expression) in &fields {
                let Some(rest) = name.strip_prefix(&prefix) else {
                    continue;
                };
                match rest {
                    "" => element.push((String::new(), expression.clone())),
                    rest => {
                        let rest = rest.strip_prefix('.').unwrap_or(rest);
                        element.push((rest.to_string(), expression.clone()));
                    }
                }
            }
            values.push(match element.as_slice() {
                [(name, expression)] if name.is_empty() => Val::Scalar(expression.clone()),
                [] => return None,
                _ => Val::Fields(element),
            });
        }
        self.composite_value(&values, layout, span)
    }

    /// The packed `value` of an array of vectors or structs of `layout`, each
    /// element apart and named by its label (`[2]`, `[2].x`).
    pub(super) fn composite_apart(
        &self,
        value: &Expr,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> Option<Val> {
        let element = layout.composite_element()?;
        let range = layout.index_range()?;
        let labels = loop_range(range.left, range.right);
        let field = layout.field();
        let mut fields = Vec::new();
        for (label, position) in labels.iter().zip((0..labels.len() as u32).rev()) {
            let stored = self.packed_elements(value, ElementSpan::one(position, field), span);
            Self::prefix_block_value(
                &format!("[{label}]"),
                self.element_value(&stored, element, span),
                &mut fields,
            );
        }
        Some(Val::Fields(fields))
    }

    /// `value`, of `layout`, with each array of vectors or structs in it as
    /// its elements apart (`.v` as `.v[0]`, `.v[1]`): leaves a path names.
    pub(super) fn spread_composites(
        &self,
        value: Val,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> Val {
        fn leaves<'l>(
            layout: &'l SourceLayout,
            prefix: String,
            out: &mut HashMap<String, &'l SourceLayout>,
        ) {
            match &layout.kind {
                LayoutKind::Struct { fields, .. } => {
                    for field in fields {
                        let path = match prefix.is_empty() {
                            true => field.name.clone(),
                            false => format!("{prefix}.{}", field.name),
                        };
                        leaves(&field.layout, path, out);
                    }
                }
                LayoutKind::Array {
                    range: Some(range),
                    element,
                } => {
                    for index in loop_range(range.left, range.right) {
                        leaves(element, format!("{prefix}[{index}]"), out);
                    }
                }
                _ => {
                    out.insert(prefix, layout);
                }
            }
        }
        let mut layouts = HashMap::new();
        leaves(layout, String::new(), &mut layouts);
        let apart = |name: &str, expression: Expr| -> Val {
            (layouts.get(name))
                .filter(|layout| layout.composite_element().is_some())
                .and_then(|layout| self.composite_apart(&expression, layout, span))
                .unwrap_or(Val::Scalar(expression))
        };
        match value {
            Val::Scalar(expression) => apart("", expression),
            Val::Fields(fields) => {
                let mut out = Vec::new();
                for (name, expression) in fields {
                    match apart(&name, expression) {
                        Val::Scalar(expression) => out.push((name, expression)),
                        apart => Self::prefix_block_value(&name, apart, &mut out),
                    }
                }
                Val::Fields(out)
            }
        }
    }

    /// What a write of `source` to the element `index` names of the array of
    /// vectors or structs `signal` stores; a slice of it stores the bits of
    /// one as they are.
    pub(super) fn composite_part(
        &self,
        source: &ast::Expr,
        signal: SignalId,
        index: &ast::Expr,
    ) -> Option<Expr> {
        let element = self.signal_composite(signal)?;
        if matches!(
            index,
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) {
            return None;
        }
        let value = self.lower_val_env(source, &HashMap::new());
        Some(self.element_stored(&value, element, ast::expr_span(source)))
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
        if let Some(codes) = known {
            let stored = arena.at_width(&codes, leaf.bits(), span);
            if let Expr::Canonical { value: id, .. } = &stored {
                arena.leaf_known.insert(*id);
            }
            return stored;
        }
        let stored = arena.at_width(&plane, leaf.bits(), span);
        if let Expr::Canonical { value: id, .. } = &stored {
            let element = match &leaf.layout.kind {
                LayoutKind::Packed { element_enum, .. } => element_enum.clone(),
                _ => None,
            };
            (arena.leaf_codes).insert(*id, (value.clone(), leaf.value, element));
        }
        stored
    }

    /// Put the codes of each vector written into a leaf of `expression`, a
    /// value of an array of vectors or structs, where its value plane is.
    pub(super) fn store_leaf_codes(&self, expression: &mut Expr, temps: &mut MetaTemps) {
        let pending: Vec<(ProcessValueId, LeafCodes)> = {
            let arena = self.source_values.borrow();
            let reachable = arena.reachable(expression);
            (reachable.into_iter())
                .filter_map(|id| Some((id, arena.leaf_codes.get(&id)?.clone())))
                .collect()
        };
        let mut replacements = HashMap::new();
        let outer = temps.element.clone();
        for (id, (value, elements, element)) in pending {
            temps.element = element;
            if let Some(codes) = self.lower_meta_ir(&value, elements, temps) {
                replacements.insert(id, codes);
            }
        }
        temps.element = outer;
        if !replacements.is_empty() {
            let mut arena = self.source_values.borrow_mut();
            *expression = arena.substitute(expression, &replacements);
        }
    }

    /// The stored bits of an element whose value is the constant `value`: a
    /// vector's value plane, with its codes above it where it holds
    /// metavalues; a struct's leaves, each from the field of the literal that
    /// names it, or at its default. `None` when it is not constant.
    pub(super) fn element_constant(
        &self,
        value: &ast::Expr,
        element: &SourceLayout,
    ) -> Option<Vec<u64>> {
        let leaves = self.element_leaves(element);
        let bits: u32 = leaves.iter().map(StoredLeaf::bits).sum();
        let mut sources = HashMap::new();
        self.literal_leaves(value, element, String::new(), &mut sources)?;
        let mut stored = vec![0; bits.div_ceil(64).max(1) as usize];
        for leaf in &leaves {
            match sources.get(&leaf.path) {
                Some(source) => self.place_leaf_constant(&mut stored, source, leaf)?,
                None => {
                    let default = self.leaf_default(&leaf.layout);
                    place_bits(&mut stored, leaf.offset, &default, leaf.value);
                }
            }
        }
        Some(stored)
    }

    /// The expression each leaf of a value of `layout` takes from the literal
    /// `value`, by its path from the element (`.p.x`); a struct literal names
    /// its fields, by name or in order.
    fn literal_leaves(
        &self,
        value: &ast::Expr,
        layout: &SourceLayout,
        path: String,
        out: &mut HashMap<String, ast::Expr>,
    ) -> Option<()> {
        let LayoutKind::Struct { owner, fields, .. } = &layout.kind else {
            out.insert(path, value.clone());
            return Some(());
        };
        let folded = self.call_as_struct_literal(value);
        let value = folded.as_ref().unwrap_or(value);
        let positional = owner.and_then(|owner| self.positional_struct_args(owner, value));
        let args = match (value, &positional) {
            (_, Some(args)) => args.as_slice(),
            (ast::Expr::Construct { args, spread, .. }, None) if spread.is_none() => {
                args.as_slice()
            }
            _ => return None,
        };
        let declared = owner.and_then(|owner| self.structure_of(owner));
        for (k, arg) in args.iter().enumerate() {
            let field = match &arg.field {
                Some(field) => Some(field.text.clone()),
                None => (fields.get(k)).map(|field| field.name.clone()),
            };
            let (Some(field), Some(value)) = (field, arg.value.as_ref()) else {
                continue;
            };
            let Some(layout) = fields.iter().find(|known| known.name == field) else {
                continue;
            };
            let ty = (declared.and_then(|declared| {
                (declared.fields.iter()).find(|known| known.name.text == field)
            }))
            .map(|known| &known.ty);
            let value = self.as_struct_literal(ty, value);
            self.literal_leaves(&value, &layout.layout, format!("{path}.{field}"), out)?;
        }
        Some(())
    }

    /// Put the constant `value` of `leaf` where it is stored. `None` when it
    /// is not constant.
    fn place_leaf_constant(
        &self,
        stored: &mut Vec<u64>,
        value: &ast::Expr,
        leaf: &StoredLeaf,
    ) -> Option<()> {
        match &leaf.layout.kind {
            // An array of vectors or structs in a struct: each element in
            // its field, the first highest.
            LayoutKind::Packed {
                element: Some(element),
                field,
                ..
            } => {
                let ast::Expr::Array { elems, .. } = value else {
                    return None;
                };
                let count = leaf.layout.length()? as u32;
                for (k, elem) in (0u32..).zip(elems) {
                    let inner = self.element_constant(elem, element)?;
                    let at = leaf.offset + (count.checked_sub(k + 1)?) * field;
                    place_bits(stored, at, &inner, *field);
                }
            }
            // A plain array of codes, `[Logic; 4]`: each element's code.
            LayoutKind::Packed { family, field, .. } if family.is_empty() => {
                let element = self.element_owner(&leaf.layout);
                let words = match value {
                    ast::Expr::Array { elems, .. } => {
                        let codes: Option<Vec<u64>> = (elems.iter())
                            .map(|elem| self.const_init_value(elem, element, false))
                            .collect();
                        crate::ir::storage::joined(&codes?, *field)
                    }
                    _ => match self.const_array_for(value) {
                        Some(table) => {
                            let codes = (table.values.iter())
                                .map(|code| self.constant_expr(code).map(|code| code as u64));
                            crate::ir::storage::joined(&codes.collect::<Option<Vec<_>>>()?, *field)
                        }
                        None => self.const_init_words(value, None, element, false)?.0,
                    },
                };
                place_bits(stored, leaf.offset, &words, leaf.value);
            }
            LayoutKind::Packed { element_enum, .. } => {
                let (plane, codes) = self.const_init_words(value, None, None, false)?;
                place_bits(stored, leaf.offset, &plane, leaf.value);
                let encoding = element_enum.as_deref().and_then(|e| self.logic_encoding(e));
                if let (true, Some(encoding), false) = (leaf.codes, encoding, codes.is_empty()) {
                    let (plane, companion) = encoding.packed(&codes);
                    place_bits(stored, leaf.offset, &plane, leaf.value);
                    let groups = leaf.bits() - leaf.value;
                    place_bits(stored, leaf.offset + leaf.value, &companion, groups);
                }
            }
            LayoutKind::Scalar { domain, owner, .. } => {
                let number = match domain {
                    ScalarDomain::Enum(_) => self.const_init_value(value, *owner, false)?,
                    ScalarDomain::Character => self.const_init_value(value, None, true)?,
                    _ => self.const_init_value(value, None, false)?,
                };
                place_bits(stored, leaf.offset, &[number], leaf.value);
            }
            _ => return None,
        }
        Some(())
    }

    /// Seed the elements of the array of vectors or structs `id`, each at
    /// its position, from constants. `false` when one is not constant.
    pub(super) fn seed_composite(&mut self, id: SignalId, elements: &[(u32, &ast::Expr)]) -> bool {
        let Some(element) = self.signal_composite(id).cloned() else {
            return false;
        };
        let mut placed = Vec::new();
        for &(position, value) in elements {
            let Some(stored) = self.element_constant(value, &element) else {
                return false;
            };
            placed.push((position, stored));
        }
        self.seed_composite_words(id, &placed);
        true
    }

    /// Seed the array of vectors or structs `id`, the signal `name`, from the
    /// constant table `table`, which is folded leaf by leaf (`TABLE[0].a`).
    /// `false` when `id` is no such array or a leaf of it is not folded.
    pub(super) fn seed_composite_leaves(
        &mut self,
        name: &str,
        id: SignalId,
        table: &ConstMember,
    ) -> bool {
        let Some(element) = self.signal_composite(id) else {
            return false;
        };
        let Some(positions) = self.packed_positions(name) else {
            return false;
        };
        let leaves = self.element_leaves(element);
        let bits: u32 = leaves.iter().map(StoredLeaf::bits).sum();
        let mut placed = Vec::new();
        for (label, position) in positions {
            let mut stored = vec![0; bits.div_ceil(64).max(1) as usize];
            for leaf in &leaves {
                let value = self
                    .const_values
                    .get(&(table.0, format!("{}[{label}]{}", table.1, leaf.path)));
                let Some((words, width)) = value.and_then(|value| self.folded_leaf(value, leaf))
                else {
                    return false;
                };
                place_bits(&mut stored, leaf.offset, &words, width);
            }
            placed.push((position, stored));
        }
        self.seed_composite_words(id, &placed);
        true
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
            let codes = (arena.explicit_meta.get(&id)).or_else(|| arena.leaf_reads.get(&id));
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

    /// Seed the array of vectors `id` from the constant `value` names: a
    /// table of vectors (`values`, when part of one), or one value of the
    /// array whole. `false` when `id` is no such array or `value` no such
    /// constant.
    pub(super) fn seed_composite_constant(
        &mut self,
        id: SignalId,
        value: &ast::Expr,
        values: Option<Vec<Expr>>,
    ) -> bool {
        let Some(element) = self.signal_composite(id) else {
            return false;
        };
        let leaves = self.element_leaves(element);
        let [leaf] = leaves.as_slice() else {
            return false;
        };
        let key = self.free_fns.constant_member(value);
        let table = (self.const_array_for(value))
            .map(|table| table.values.clone())
            .or(values);
        // Each element as a table of structs' leaves are: its codes too, where
        // it has metavalues (`["X1", 2]`), which its value plane alone lost.
        if let Some(table) = table {
            let count = table.len() as u32;
            let mut placed = Vec::new();
            for (k, value) in (0..count).zip(&table) {
                let Some((words, width)) = self.folded_leaf(value, leaf) else {
                    return false;
                };
                let mut stored = vec![0; leaf.bits().div_ceil(64).max(1) as usize];
                place_bits(&mut stored, leaf.offset, &words, width);
                placed.push((count - 1 - k, stored));
            }
            self.seed_composite_words(id, &placed);
            return true;
        }
        let width = self.out.signals[id.0 as usize].width;
        let whole = (key.as_ref())
            .and_then(|key| self.const_values.get(key))
            .and_then(|whole| self.constant_bits(whole, width));
        match whole {
            Some(words) => {
                self.seed_composite_stored(id, words);
                true
            }
            None => false,
        }
    }

    /// The stored bits of the array of vectors or structs that `member` of the
    /// constant `owner` is, of `layout`, from its folded leaves; and its
    /// elements, where each is one value. `None` when a leaf is not folded.
    pub(super) fn stored_const_array(
        &self,
        owner: DefId,
        member: &str,
        layout: &SourceLayout,
    ) -> Option<(Option<Vec<Expr>>, Vec<u64>)> {
        let leaves = self.element_leaves(layout.composite_element()?);
        let range = layout.index_range()?;
        let labels = loop_range(range.left, range.right);
        let mut words = vec![0; layout.packed_width()?.div_ceil(64).max(1) as usize];
        let mut values = Vec::new();
        for (label, position) in labels.iter().zip((0..labels.len() as u32).rev()) {
            for leaf in &leaves {
                let key = (owner, format!("{member}[{label}]{}", leaf.path));
                let value = self.const_values.get(&key)?;
                let (bits, width) = self.folded_leaf(value, leaf)?;
                let at = position * layout.field() + leaf.offset;
                place_bits(&mut words, at, &bits, width);
                values.push(value.clone());
            }
        }
        let whole = matches!(leaves.as_slice(), [leaf] if leaf.path.is_empty());
        Some((whole.then_some(values), words))
    }

    /// Seed the array of vectors `id` with `words`, its stored bits. A
    /// metavalue it starts with is read as one written would be.
    pub(super) fn seed_composite_stored(&mut self, id: SignalId, words: Vec<u64>) {
        let Some(element) = self.signal_composite(id) else {
            return;
        };
        if self.stored_codes(element, &words, self.signal_field(id)) {
            self.composite_inputs.insert(id.0);
        }
        self.out.signals[id.0 as usize].init = words;
    }

    /// Put each element's stored bits in the field at its position. A
    /// metavalue the array starts with is read as one written would be.
    fn seed_composite_words(&mut self, id: SignalId, elements: &[(u32, Vec<u64>)]) {
        let Some(element) = self.signal_composite(id) else {
            return;
        };
        if (elements.iter()).any(|(_, stored)| self.stored_codes(element, stored, 0)) {
            self.composite_inputs.insert(id.0);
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

    /// Whether `words`, elements of `element` side by side in fields of
    /// `field` bits (one element where that is 0), hold a code beyond a value
    /// plane: in a leaf, or in an element of an array in one.
    pub(super) fn stored_codes(&self, element: &SourceLayout, words: &[u64], field: u32) -> bool {
        let bit = |at: u32| (words.get(at as usize / 64)).is_some_and(|w| w >> (at % 64) & 1 == 1);
        let spans = companion_spans(element, &codes_held(&self.out.logic_encodings));
        let count = match field {
            0 => 1,
            field => (words.len() as u32 * 64).div_ceil(field),
        };
        (0..count).any(|position| {
            (spans.iter()).any(|&(offset, width)| {
                let start = position * field + offset;
                (start..start + width).any(bit)
            })
        })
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
