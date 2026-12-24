//! Contextual aggregate construction and canonical whole-value writes.

use super::*;

impl Lowering<'_> {
    /// Literal aggregates need a contextual layout, unlike ordinary scalar
    /// expressions. Flatten them in written order and retain each leaf's
    /// representation before an argument or return crosses its boundary.
    pub(super) fn lower_shaped_source(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
        layout: &SourceLayout,
    ) -> Val {
        if let Some(slice) = self.block_local_slice(expression) {
            return slice;
        }
        if let LayoutKind::Array {
            range: Some(range), ..
        } = &layout.kind
        {
            if let Some(table) = self.const_array_for(expression) {
                let fields = loop_range(range.left, range.right)
                    .into_iter()
                    .zip(&table.values)
                    .map(|(index, value)| (format!("[{index}]"), value.clone()))
                    .collect();
                return self.bind_value_layout(
                    Val::Fields(fields),
                    layout.clone(),
                    ast::expr_span(expression),
                );
            }
        }
        if layout.is_packed_array() {
            // A table, or a part of one (`TABLE[1..2]`).
            let part = match self.const_table_index(expression, &self.cur_env) {
                Some(Ok(values)) if layout.composite_element().is_some() => Some(values),
                _ => None,
            };
            let constant = (self.const_array_for(expression))
                .map(|table| &table.values)
                .or(part.as_ref());
            if let Some(values) = constant {
                let span = ast::expr_span(expression);
                let values: Vec<Val> = values.iter().cloned().map(Val::Scalar).collect();
                let joined = match self.composite_value(&values, layout, span) {
                    Some(joined) => joined,
                    None => {
                        let values = values.into_iter().map(|value| match value {
                            Val::Scalar(value) => value,
                            Val::Fields(_) => Expr::Unknown,
                        });
                        self.join_all(values.collect(), layout.field(), span)
                    }
                };
                return self.bind_value_layout(Val::Scalar(joined), layout.clone(), span);
            }
        }
        // Elements that are whole codes have no operator on all of them at once.
        if layout.field() > 1
            && matches!(
                expression,
                ast::Expr::Binary { .. } | ast::Expr::Unary { .. }
            )
        {
            return self.lower_source_array_operator(expression, env, layout);
        }
        match (expression, &layout.kind) {
            // An array of vectors or structs: each element as its field
            // stores it.
            (
                ast::Expr::Array { elems, span },
                LayoutKind::Packed {
                    element: Some(element),
                    ..
                },
            ) => {
                let values: Vec<Val> = (elems.iter())
                    .map(|value| self.lower_shaped_source(value, env, element))
                    .collect();
                let value = self
                    .composite_value(&values, layout, *span)
                    .unwrap_or_else(|| {
                        (self.unsupported_exprs.borrow_mut())
                            .push((crate::syntax::pretty::expr_string(expression), *span));
                        Expr::Unknown
                    });
                self.bind_value_layout(Val::Scalar(value), layout.clone(), *span)
            }
            (
                ast::Expr::StrLit { .. } | ast::Expr::BitStrLit { .. },
                LayoutKind::Packed {
                    width,
                    field: field @ 2..,
                    element_enum: Some(_),
                    ..
                },
            ) => {
                let codes = self.literal_codes(expression, layout, width / field);
                let words = words_const(crate::ir::storage::joined(&codes, *field));
                self.bind_value_layout(
                    Val::Scalar(words),
                    layout.clone(),
                    ast::expr_span(expression),
                )
            }
            (
                ast::Expr::Concat { parts, span },
                LayoutKind::Packed {
                    field: field @ 2..,
                    element_enum: Some(_),
                    ..
                },
            ) => {
                let value = self.packed_concat(parts, env, layout, *field, *span);
                self.bind_value_layout(Val::Scalar(value), layout.clone(), *span)
            }
            (ast::Expr::StrLit { .. } | ast::Expr::BitStrLit { .. }, LayoutKind::Packed { .. }) => {
                let value = self.bind_value_layout(
                    self.lower_val_env(expression, env),
                    layout.clone(),
                    ast::expr_span(expression),
                );
                if let (Val::Scalar(Expr::Canonical { value, .. }), Some(meta)) =
                    (&value, self.bit_string_meta(expression))
                {
                    self.source_values
                        .borrow_mut()
                        .set_explicit_meta(*value, meta);
                }
                value
            }
            (
                ast::Expr::Array { elems, span },
                LayoutKind::Packed {
                    family,
                    width,
                    field,
                    element_enum: Some(_),
                    ..
                },
            ) if family.is_empty() => {
                let element = self
                    .element_owner(layout)
                    .and_then(|element| self.named_source_layout((element, None), *span))
                    .filter(|_| elems.len() == (width / field) as usize);
                let value = match element {
                    Some(element) => self.packed_literal(elems, env, &element, *span),
                    None => {
                        (self.unsupported_exprs.borrow_mut())
                            .push((crate::syntax::pretty::expr_string(expression), *span));
                        Expr::Unknown
                    }
                };
                self.bind_value_layout(Val::Scalar(value), layout.clone(), *span)
            }
            (
                ast::Expr::Array { elems, .. },
                LayoutKind::Array {
                    range: Some(range),
                    element,
                },
            ) => {
                let mut fields = Vec::new();
                for (index, expression) in
                    loop_range(range.left, range.right).into_iter().zip(elems)
                {
                    Self::prefix_block_value(
                        &format!("[{index}]"),
                        self.lower_shaped_source(expression, env, element),
                        &mut fields,
                    );
                }
                self.bind_value_layout(
                    Val::Fields(fields),
                    layout.clone(),
                    ast::expr_span(expression),
                )
            }
            (
                ast::Expr::StrLit { text, .. },
                LayoutKind::Array {
                    range: Some(range),
                    element,
                },
            ) => {
                let mut fields = Vec::new();
                for (index, character) in loop_range(range.left, range.right)
                    .into_iter()
                    .zip(text.chars())
                {
                    let literal = ast::Expr::CharLit {
                        ch: character,
                        span: ast::expr_span(expression),
                    };
                    let value = self.lower_shaped_source(&literal, env, element);
                    Self::prefix_block_value(&format!("[{index}]"), value, &mut fields);
                }
                self.bind_value_layout(
                    Val::Fields(fields),
                    layout.clone(),
                    ast::expr_span(expression),
                )
            }
            (ast::Expr::Concat { parts, .. }, LayoutKind::Struct { fields, .. }) => {
                let mut values = Vec::new();
                for (field, value) in fields.iter().zip(parts) {
                    Self::prefix_block_value(
                        &field.name,
                        self.lower_shaped_source(value, env, &field.layout),
                        &mut values,
                    );
                }
                self.bind_value_layout(
                    Val::Fields(values),
                    layout.clone(),
                    ast::expr_span(expression),
                )
            }
            (ast::Expr::Construct { args, spread, .. }, LayoutKind::Struct { fields, .. }) => {
                let mut values = match spread {
                    Some(base) => match self.lower_shaped_source(base, env, layout) {
                        Val::Fields(fields) => fields,
                        Val::Scalar(_) => Vec::new(),
                    },
                    // A payload enum's constructor sets only its own
                    // variant (`syntax::sum`): the others start at their
                    // defaults, or branches returning different variants
                    // merge mismatched leaves and have no hardware form.
                    None if layout.is_overlay() => match self.layout_default(layout) {
                        Val::Fields(fields) => fields,
                        Val::Scalar(_) => Vec::new(),
                    },
                    None => Vec::new(),
                };
                for (position, argument) in args.iter().enumerate() {
                    let field = match &argument.field {
                        Some(name) => fields.iter().find(|field| field.name == name.text),
                        None => fields.get(position),
                    };
                    let (Some(field), Some(value)) = (field, &argument.value) else {
                        continue;
                    };
                    // An override replaces the complete field subtree, not
                    // just a same-spelled scalar or the first duplicate leaf.
                    values.retain(|(name, _)| {
                        name != &field.name
                            && !name.starts_with(&format!("{}.", field.name))
                            && !name.starts_with(&format!("{}[", field.name))
                    });
                    Self::prefix_block_value(
                        &field.name,
                        self.lower_shaped_source(value, env, &field.layout),
                        &mut values,
                    );
                }
                self.bind_value_layout(
                    Val::Fields(values),
                    layout.clone(),
                    ast::expr_span(expression),
                )
            }
            (
                ast::Expr::IfExpr {
                    cond, then, els, ..
                },
                LayoutKind::Array { .. }
                | LayoutKind::Struct { .. }
                | LayoutKind::Packed { field: 2.., .. },
            ) => {
                let condition = self
                    .bind_source_expression(self.lower_scalar_env(cond, env), ast::expr_span(cond));
                let value = self.source_select_value(
                    condition,
                    self.lower_shaped_source(then, env, layout),
                    self.lower_shaped_source(els, env, layout),
                    ast::expr_span(expression),
                );
                self.bind_source_value(value, ast::expr_span(expression), None)
            }
            (
                ast::Expr::Match {
                    scrutinee, arms, ..
                },
                LayoutKind::Array { .. }
                | LayoutKind::Struct { .. }
                | LayoutKind::Packed { field: 2.., .. },
            ) => {
                let scrutinee_value = self.bind_source_expression(
                    if self.is_tuple_scrutinee(scrutinee) {
                        Expr::Const(0)
                    } else {
                        self.lower_scalar_env(scrutinee, env)
                    },
                    ast::expr_span(scrutinee),
                );
                let exhaustive = !arms.iter().any(|arm| pattern_has_wildcard(&arm.pattern));
                let mut result = None;
                for (position, arm) in arms.iter().enumerate().rev() {
                    let value = arm
                        .value_expr()
                        .map(|value| self.lower_shaped_source(value, env, layout))
                        .unwrap_or(Val::Scalar(Expr::Unknown));
                    result = Some(
                        match self.arm_match_cond(&arm.pattern, scrutinee, &scrutinee_value, env) {
                            None => value,
                            Some(_) if exhaustive && position + 1 == arms.len() => value,
                            Some(condition) => self.source_select_value(
                                self.bind_source_expression(condition, arm.span),
                                value,
                                result.unwrap_or(Val::Scalar(Expr::Unknown)),
                                arm.span,
                            ),
                        },
                    );
                    result = result.map(|value| self.bind_source_value(value, arm.span, None));
                }
                result.unwrap_or(Val::Scalar(Expr::Unknown))
            }
            (
                ast::Expr::Binary { .. } | ast::Expr::Unary { .. },
                LayoutKind::Array { range: Some(_), .. },
            ) => self.lower_source_array_operator(expression, env, layout),
            _ => {
                let value = match expression {
                    ast::Expr::Call {
                        callee,
                        args,
                        bang: false,
                        ..
                    } if matches!(callee.as_ref(), ast::Expr::Field { .. })
                        && (layout.field() > 1
                            || matches!(
                                layout.kind,
                                LayoutKind::Array { .. } | LayoutKind::Struct { .. }
                            )) =>
                    {
                        self.lower_method_call_with_layout(callee, args, env, Some(layout.clone()))
                            .unwrap_or_else(|| self.lower_val_env(expression, env))
                    }
                    _ => self.lower_val_env(expression, env),
                };
                // Elements apart (a slice of a literal, a call's elements)
                // into an array of vectors or structs: each in its field.
                if let (Some(_), Val::Fields(_)) = (layout.composite_element(), &value) {
                    let span = ast::expr_span(expression);
                    let spread = layout.spread();
                    let value = match self
                        .source_operand_layout(expression, env)
                        .filter(|source| !has_open_parameter(source))
                    {
                        Some(source) => reindex_aggregate_value(value, &source.spread(), &spread)
                            .unwrap_or(Val::Scalar(Expr::Unknown)),
                        None => value,
                    };
                    let value = self.bind_value_layout(value, spread, span);
                    let joined = self
                        .fields_composite(value, layout, span)
                        .unwrap_or_else(|| {
                            (self.unsupported_exprs.borrow_mut())
                                .push((crate::syntax::pretty::expr_string(expression), span));
                            Expr::Unknown
                        });
                    return self.bind_value_layout(Val::Scalar(joined), layout.clone(), span);
                }
                if matches!(
                    layout.kind,
                    LayoutKind::Array { .. } | LayoutKind::Struct { .. }
                ) {
                    let converted = self.conversions.contains_key(&ast::expr_span(expression));
                    let value = match self
                        .source_operand_layout(expression, env)
                        .filter(|source| {
                            !converted
                                && !has_open_parameter(source)
                                && !matches!(source.kind, LayoutKind::Array { range: None, .. })
                        }) {
                        // A constant keeps a packed array's elements apart.
                        Some(source) => {
                            let span = ast::expr_span(expression);
                            let value = self.fit_packed_leaves(value, &source, span);
                            reindex_aggregate_value(value, &source, layout)
                                .unwrap_or(Val::Scalar(Expr::Unknown))
                        }
                        None => value,
                    };
                    self.bind_value_layout(value, layout.clone(), ast::expr_span(expression))
                } else {
                    // Keep general scalar call arguments' existing evaluation
                    // format. Only contextual literal leaves require coercion.
                    self.bind_source_value(value, ast::expr_span(expression), None)
                }
            }
        }
    }

    /// A whole aggregate store maps written source positions onto written
    /// target positions recursively. Fields retain names; arrays need not
    /// share labels or direction. No caller AST is substituted into a return.
    pub(super) fn aggregate_assign_leaves(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
    ) -> Option<Vec<(SignalId, Expr)>> {
        if let Some(full) = self.full_range_slice(value) {
            return self.aggregate_assign_leaves(target, &full);
        }
        if let Some(projected) = self.newtype_index_projection(value) {
            return self.aggregate_assign_leaves(target, &projected);
        }
        // `v = [a, b]`, `v = Vector<..>([a, b])` on a newtype over an array
        // store the array in its position: `v.0 = [a, b]`. The literal lowers
        // unconverted, as it does inside its own `into`.
        if let Some(LayoutKind::Struct {
            owner: Some(owner), ..
        }) = self
            .folded_elem_path(target)
            .or_else(|| expr_path(target))
            .and_then(|path| self.persisted_layout(&path))
            .map(|layout| &layout.kind)
        {
            if let Some(
                [ast::ConnectArg {
                    field: Some(field),
                    value: Some(array),
                    ..
                }],
            ) = self
                .newtype_array_args((owner.1.unwrap_or(owner.0), None), value)
                .as_deref()
            {
                let at = ast::expr_span(target);
                let position = ast::Expr::Field {
                    base: Box::new(target.clone()),
                    field: field.clone(),
                    span: at,
                };
                let span = ast::expr_span(array);
                let fresh = self.widening.borrow_mut().insert(span);
                let leaves = self.aggregate_assign_leaves(&position, array);
                if fresh {
                    self.widening.borrow_mut().remove(&span);
                }
                return leaves;
            }
        }
        // `dout[0..1] = din`: a constant slice of an unpacked array as the
        // target, filled position by position from the value (#319).
        if let ast::Expr::Index { base, index, .. } = target {
            if matches!(
                index.as_ref(),
                ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
            ) {
                let path = self.folded_elem_path(base).or_else(|| expr_path(base))?;
                let base_layout = self.persisted_layout(&path)?;
                if matches!(base_layout.kind, LayoutKind::Array { .. }) {
                    let labels = self.slice_labels(base_layout, index)?;
                    let slice_layout = self.array_step_layout(base_layout, index)?;
                    let env = HashMap::new();
                    let source_layout = self
                        .source_operand_layout(value, &env)
                        .filter(|layout| !has_open_parameter(layout))
                        .unwrap_or_else(|| slice_layout.clone());
                    let Val::Fields(fields) = self.lower_shaped_source(value, &env, &source_layout)
                    else {
                        return None;
                    };
                    let values = fields.into_iter().collect::<HashMap<_, _>>();
                    return aggregate_leaf_pairs(&source_layout, &slice_layout)?
                        .into_iter()
                        .map(|(source, destination)| {
                            // `[p]rest` of the slice is `[labels[p]]rest` of `base`.
                            let (position, rest) =
                                destination.strip_prefix('[')?.split_once(']')?;
                            let label = labels.get(position.parse::<usize>().ok()?)?;
                            let signal = *self.locals.get(&format!("{path}[{label}]{rest}"))?;
                            let value = values.get(&source)?.clone();
                            Some((signal, self.coerce_to_target(signal, value)))
                        })
                        .collect();
                }
            }
        }
        let path = self
            .folded_elem_path(target)
            .or_else(|| expr_path(target))?;
        let target_layout = self.persisted_layout(&path)?;
        // An array of vectors or structs is one signal, its value one value.
        if target_layout.composite_element().is_some() {
            let signal = *self.locals.get(&path)?;
            return Some(vec![(signal, self.lower_for_signal(value, signal))]);
        }
        if !matches!(
            target_layout.kind,
            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
        ) {
            return None;
        }
        // `{ hi, lo }` into an element-wise bit array: the parts' elements,
        // in order, fill the labels from `'left`, as VHDL's `&` does. A bare
        // slice of such an array (`x = a[0..3]`) is a concatenation of one:
        // alone it had no aggregate value form.
        let single = std::slice::from_ref(value);
        let parts = match value {
            ast::Expr::Concat { parts, .. } => Some(parts.as_slice()),
            ast::Expr::Index { base, index, .. }
                if matches!(
                    index.as_ref(),
                    ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                ) && (expr_path(base)
                    .and_then(|path| self.persisted_layout(&path))
                    .is_some_and(|layout| matches!(layout.kind, LayoutKind::Array { .. }))
                    || self.call_array(base)) =>
            {
                Some(single)
            }
            _ => None,
        };
        if let (
            Some(parts),
            LayoutKind::Array {
                range: Some(range),
                element,
            },
        ) = (parts, &target_layout.kind)
        {
            if !matches!(element.kind, LayoutKind::Scalar { .. }) {
                return None;
            }
            let mut elements = Vec::new();
            for part in parts {
                elements.extend(self.concat_part_elements(part)?);
            }
            let labels = loop_range(range.left, range.right);
            if elements.len() != labels.len() {
                return None;
            }
            return labels
                .into_iter()
                .zip(elements)
                .map(|(label, element)| {
                    let signal = *self.locals.get(&format!("{path}[{label}]"))?;
                    Some((signal, self.coerce_to_target(signal, element)))
                })
                .collect();
        }
        let env = HashMap::new();
        let value_expression = value;
        // A generic's layout with a parameter left open (`Box<T>` from
        // `Box<integer>::make`) is the target's: the checker matched the
        // types (#294).
        // A converted value (`impl Into`) arrives in the target's shape.
        let converted = self.conversions.contains_key(&ast::expr_span(value));
        let source_layout = self
            .source_operand_layout(value, &env)
            .filter(|layout| {
                !converted
                    && !has_open_parameter(layout)
                    && !matches!(layout.kind, LayoutKind::Array { range: None, .. })
            })
            .unwrap_or_else(|| target_layout.clone());
        let value = self.lower_shaped_source(value, &env, &source_layout);
        let Val::Fields(fields) = value else {
            return None;
        };
        let pairs = aggregate_leaf_pairs(&source_layout, target_layout)?;
        let values = fields.into_iter().collect::<HashMap<_, _>>();
        pairs
            .into_iter()
            .map(|(source, destination)| {
                let suffix = if destination.starts_with('[') {
                    destination
                } else {
                    format!(".{destination}")
                };
                let signal = *self.locals.get(&format!("{path}{suffix}"))?;
                // A field the literal leaves out (`{ .x = 3 }`, warned as
                // W-P016) takes its default, the signal's initial value.
                let value = match values.get(&source) {
                    Some(value) => value.clone(),
                    None if matches!(
                        value_expression,
                        ast::Expr::Construct { .. } | ast::Expr::Concat { .. }
                    ) =>
                    {
                        match self.out.signals[signal.0 as usize].init.as_slice() {
                            [] => Expr::Const(0),
                            [word] => Expr::Const(*word),
                            words => Expr::WideConst(words.to_vec()),
                        }
                    }
                    None => return None,
                };
                Some((signal, self.coerce_to_target(signal, value)))
            })
            .collect()
    }
}

impl Lowering<'_> {
    /// One concatenation part's scalar elements in order: a slice of an
    /// element-wise array as written, a whole one from `'left`, or one bit.
    /// `arr[2..]` on an unpacked array as the written slice `arr[2..3]`,
    /// its open bound taken from the declaration (#296).
    pub(super) fn full_range_slice(&self, expression: &ast::Expr) -> Option<ast::Expr> {
        let ast::Expr::Index { base, index, span } = expression else {
            return None;
        };
        let ast::Expr::PartialRange {
            lo,
            hi,
            span: range_span,
        } = index.as_ref()
        else {
            return None;
        };
        let path = self.folded_elem_path(base).or_else(|| expr_path(base))?;
        // A local's labels, or a port's declared range: `a[..1]` of a port
        // had neither end to fill (#353).
        let (first, last) = match self.local_array.get(&path) {
            Some(labels) => (*labels.first()?, *labels.last()?),
            None => match &self.persisted_layout(&path)?.kind {
                LayoutKind::Array {
                    range: Some(range), ..
                } => (range.left, range.right),
                _ => return None,
            },
        };
        let bound = |given: &Option<Box<ast::Expr>>, open: i64| match given {
            Some(given) => self.eval_const(given, &self.cur_env),
            None => Some(open),
        };
        let left = bound(lo, first)?;
        let right = bound(hi, last)?;
        let bound = |value: i64| {
            Box::new(ast::Expr::Int {
                text: value.to_string(),
                span: *range_span,
            })
        };
        Some(ast::Expr::Index {
            base: base.clone(),
            index: Box::new(ast::Expr::Range {
                lo: bound(left),
                hi: bound(right),
                span: *range_span,
            }),
            span: *span,
        })
    }

    /// The elements of a packed array literal joined, the first one highest.
    fn packed_literal(
        &self,
        elements: &[ast::Expr],
        env: &HashMap<String, Val>,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> Expr {
        let field = layout.packed_width().unwrap_or(1);
        let lower = |element| self.lower_element(element, env, layout);
        self.join_all(elements.iter().map(lower).collect(), field, span)
    }

    /// A value read as one of `layout`, a character literal included.
    pub(super) fn lower_element(
        &self,
        value: &ast::Expr,
        env: &HashMap<String, Val>,
        layout: &SourceLayout,
    ) -> Expr {
        match self.lower_shaped_source(value, env, layout) {
            Val::Scalar(value) => {
                self.resolve_char_literal(self.source_layout_family(layout), value)
            }
            Val::Fields(_) => Expr::Unknown,
        }
    }

    /// The codes a string (`"10XZ"`) or a bit string (`x"A5"`) names as `count`
    /// elements of the packed `layout`, the first one first.
    fn literal_codes(&self, literal: &ast::Expr, layout: &SourceLayout, count: u32) -> Vec<u64> {
        let element = self.element_owner(layout);
        let mut codes: Vec<u64> = match literal {
            ast::Expr::StrLit { text, .. } => text
                .chars()
                .map(|ch| {
                    element
                        .and_then(|element| self.char_disc_of(ch, (element, None)))
                        .unwrap_or(0)
                })
                .collect(),
            _ => {
                let words = self.bit_string_words(literal).map(|words| words.0);
                let words = words.unwrap_or_default();
                let key = element.and_then(|element| self.free_fns.enum_id_key(element));
                let encoding = key.and_then(|key| self.logic_encoding(&key));
                let bit = |at: u32| {
                    let word = words.get(at as usize / 64).copied().unwrap_or(0);
                    let one = word >> (at % 64) & 1 == 1;
                    (encoding.and_then(|encoding| encoding.binary_value(one)))
                        .unwrap_or(u64::from(one))
                };
                (0..count).rev().map(bit).collect()
            }
        };
        codes.truncate(count as usize);
        codes
    }

    /// `{a, b}` as the packed array `layout`: each part is an element, or an array.
    fn packed_concat(
        &self,
        parts: &[ast::Expr],
        env: &HashMap<String, Val>,
        layout: &SourceLayout,
        field: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let Some(element) = self
            .element_owner(layout)
            .and_then(|element| self.named_source_layout((element, None), span))
        else {
            return Expr::Unknown;
        };
        let part = |part| {
            let array = self
                .source_operand_layout(part, env)
                .filter(|layout| layout.is_packed_array() && layout.field() == field);
            let layout = array.as_ref().unwrap_or(&element);
            (
                self.lower_element(part, env, layout),
                layout.packed_width().unwrap_or(field),
            )
        };
        parts
            .iter()
            .map(part)
            .reduce(|(higher, above), (lower, width)| {
                (
                    self.join_elements(&higher, &lower, width, span),
                    above + width,
                )
            })
            .map_or(Expr::Unknown, |(value, _)| value)
    }

    /// Whether what `value` is depends on the elements of the array `layout`
    /// it is stored in: a literal, an expression that may hold one, or a method
    /// whose result has no length of its own (`u.into()`).
    pub(super) fn reads_shape(value: &ast::Expr, layout: &SourceLayout) -> bool {
        let contextual = matches!(
            value,
            ast::Expr::StrLit { .. }
                | ast::Expr::BitStrLit { .. }
                | ast::Expr::Concat { .. }
                | ast::Expr::IfExpr { .. }
                | ast::Expr::Match { .. }
                | ast::Expr::Binary { .. }
                | ast::Expr::Unary { .. }
        );
        match value {
            // An array of vectors or structs stores every value in its fields.
            _ if layout.composite_element().is_some() => true,
            ast::Expr::Array { .. } => matches!(layout.kind, LayoutKind::Packed { .. }),
            ast::Expr::Call { callee, .. } if matches!(**callee, ast::Expr::Field { .. }) => {
                layout.field() > 1
            }
            _ => contextual && layout.field() > 1,
        }
    }

    /// The value of the whole of `signal`: a literal is read by the signal's
    /// own elements.
    pub(super) fn lower_for_signal(&self, value: &ast::Expr, signal: SignalId) -> Expr {
        let path = &self.out.signals[signal.0 as usize].path;
        let layout = self.out.source_layouts.get(path);
        if let Some(layout) = layout.filter(|layout| Self::reads_shape(value, layout)) {
            let shaped = self.lower_shaped_source(value, &HashMap::new(), layout);
            if let Val::Scalar(value) = shaped {
                return value;
            }
        }
        self.lower_expr(value)
    }

    /// What a write of `value` to the elements `index` names of an array of
    /// `layout` puts there.
    pub(super) fn lower_part_value(
        &self,
        value: &ast::Expr,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Expr {
        let part = Some(layout)
            .filter(|layout| layout.is_packed_array())
            .and_then(|layout| self.source_packed_result_layout(layout, index, env));
        match part {
            Some(part) => self.lower_element(value, env, &part),
            None => self.lower_scalar_env(value, env),
        }
    }

    /// An array literal or a constant table whose checked type has elements
    /// that share a register, as that one value.
    pub(super) fn packed_array_value(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let constant = || self.const_array_for(expression);
        let literal = matches!(
            expression,
            ast::Expr::Array { .. }
                | ast::Expr::StrLit { .. }
                | ast::Expr::BitStrLit { .. }
                | ast::Expr::Concat { .. }
                | ast::Expr::Binary { .. }
                | ast::Expr::Unary { .. }
        );
        if !literal && constant().is_none() {
            return None;
        }
        let span = ast::expr_span(expression);
        let Some(crate::types::Ty::Array {
            elem,
            len,
            family: None,
            ..
        }) = self.expr_types.get(&span)
        else {
            return None;
        };
        let crate::types::Ty::Named(element, ..) = elem.as_ref() else {
            return None;
        };
        let element = self.named_source_layout(self.free_fns.impl_owner_of(*element), span)?;
        let range = crate::ir::LayoutRange {
            left: 0,
            right: i64::from(*len) - 1,
        };
        let holds = crate::ir::storage::codes_held(&self.out.logic_encodings);
        let layout = SourceLayout::array(span, Some(range), element, &holds);
        // Anything else of one-bit elements is worked out on their bits.
        let array = matches!(expression, ast::Expr::Array { .. }) || constant().is_some();
        if !layout.is_packed_array() || !array && layout.field() == 1 {
            return None;
        }
        match self.lower_shaped_source(expression, env, &layout) {
            Val::Scalar(value) => Some(value),
            Val::Fields(_) => None,
        }
    }

    /// A composite literal on a child's composite port (`.m = [[1, 2], [3,
    /// 4]]`, `.b = Bundle { .arr = [1, 2] }`), read through the port's own
    /// layout as a stored value is: its leaves by suffix (`[1][0]`, `.arr[1]`).
    /// `leaves` are the port's `(name, signal, direction)`, named from `port`.
    /// Only one level of struct or array literal was matched, and a nested
    /// one drove nothing (#355). Any other value that is not a signal path
    /// (`.x = a.transpose().apply(v)`) is shaped the same way; only literals
    /// were, and a call result left the port at its default.
    pub(super) fn port_literal_leaves(
        &self,
        value: &ast::Expr,
        leaves: &[(String, SignalId, Option<ast::Direction>)],
        port: &str,
    ) -> Option<HashMap<String, Expr>> {
        if matches!(value, ast::Expr::Path(_)) {
            return None;
        }
        let (name, signal, _) = leaves.first()?;
        let full = &self.out.signals.get(signal.0 as usize)?.path;
        let root = full.strip_suffix(name.strip_prefix(port)?)?;
        let layout = self.out.source_layouts.get(root)?.clone();
        // `.a = [1, 2, 3]` on a newtype port (`Vector<integer, 3>`): the
        // implicit `Into` puts the array in the newtype's one field, `a.0`.
        // Shaped against the struct, no leaf matched and the port read zero.
        if let (ast::Expr::Array { .. }, Some(field)) = (value, layout.newtype_field()) {
            let Val::Fields(inner) = self.lower_shaped_source(value, &HashMap::new(), field) else {
                return None;
            };
            return Some(
                inner
                    .into_iter()
                    .map(|(leaf, expression)| {
                        let suffix = if leaf.starts_with('[') {
                            format!(".0{leaf}")
                        } else {
                            format!(".0.{leaf}")
                        };
                        (suffix, expression)
                    })
                    .collect(),
            );
        }
        let Val::Fields(fields) = self.lower_shaped_source(value, &HashMap::new(), &layout) else {
            return None;
        };
        Some(
            fields
                .into_iter()
                .map(|(leaf, expression)| {
                    let suffix = if leaf.starts_with('[') {
                        leaf
                    } else {
                        format!(".{leaf}")
                    };
                    (suffix, expression)
                })
                .collect(),
        )
    }

    /// A value wrapped into a newtype port (`a: Vector<integer, 3>`), by
    /// the implicit `Into` (`.a = arr`) or the newtype's constructor
    /// (`.a = Vector<integer, 3>(arr)`): the wrapped value. It is the
    /// newtype's field `0`, so the port's leaf `a.0[i]` reads its `[i]`.
    pub(super) fn newtype_connection<'a>(&self, value: &'a ast::Expr) -> Option<&'a ast::Expr> {
        if self.conversions.contains_key(&ast::expr_span(value)) {
            return Some(value);
        }
        let ast::Expr::Call { callee, args, .. } = value else {
            return None;
        };
        let ast::Expr::Path(path) = callee.as_ref() else {
            return None;
        };
        let constructor = self
            .resolved
            .resolved(path.span)
            .and_then(|id| self.resolved.kind_of(id))
            == Some(crate::resolve::DefKind::Struct);
        match args.as_slice() {
            [inner] if constructor => Some(inner),
            _ => None,
        }
    }

    /// A port connected to a constant slice of an array signal (`.inp =
    /// arr[1..2]`, `arr[2..]`): the array's path, and each of the port's
    /// labels mapped to the array label it reads, by position.
    pub(super) fn slice_connection(
        &self,
        value: &ast::Expr,
        leaves: &[(String, SignalId, Option<ast::Direction>)],
        port: &str,
    ) -> Option<(String, HashMap<i64, i64>)> {
        let full = self.full_range_slice(value);
        let ast::Expr::Index { base, index, .. } = full.as_ref().unwrap_or(value) else {
            return None;
        };
        if !matches!(index.as_ref(), ast::Expr::Range { .. }) {
            return None;
        }
        let path = self.folded_elem_path(base).or_else(|| expr_path(base))?;
        let array = self.persisted_layout(&path)?;
        if !matches!(array.kind, LayoutKind::Array { .. }) {
            return None;
        }
        let selected = self.slice_labels(array, index)?;
        let own = self.port_labels(leaves, port)?;
        (own.len() == selected.len()).then(|| (path, own.into_iter().zip(selected).collect()))
    }

    /// A composite port's own labels in declared order, read off one of its
    /// leaves' signals: the port's layout is kept under its full path.
    fn port_labels(
        &self,
        leaves: &[(String, SignalId, Option<ast::Direction>)],
        port: &str,
    ) -> Option<Vec<i64>> {
        let (name, signal, _) = leaves.first()?;
        let full_name = &self.out.signals.get(signal.0 as usize)?.path;
        let root = full_name.strip_suffix(name.strip_prefix(port)?)?;
        let range = self.out.source_layouts.get(root)?.index_range()?;
        Some(loop_range(range.left, range.right))
    }

    /// Whether `expression` is a call returning an unpacked array.
    fn call_array(&self, expression: &ast::Expr) -> bool {
        matches!(expression, ast::Expr::Call { .. })
            && self
                .source_call_layout(expression)
                .is_some_and(|layout| matches!(layout.kind, LayoutKind::Array { .. }))
    }

    fn concat_part_elements(&self, part: &ast::Expr) -> Option<Vec<Expr>> {
        let element = |path: &str, label: i64| {
            self.locals
                .get(&format!("{path}[{label}]"))
                .map(|signal| Expr::Current(*signal))
        };
        let array_path = |base: &ast::Expr| {
            let path = expr_path(base)?;
            matches!(self.persisted_layout(&path)?.kind, LayoutKind::Array { .. }).then_some(path)
        };
        if let ast::Expr::Index { base, index, .. } = part {
            if matches!(
                index.as_ref(),
                ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
            ) {
                // A slice of an array a call returns (`get_arr()[0..1]`):
                // the elements of its value (#289).
                if self.call_array(base) {
                    let ast::Expr::Range { lo, hi, .. } = index.as_ref() else {
                        return None;
                    };
                    let left = self.eval_const(lo, &self.cur_env)?;
                    let right = self.eval_const(hi, &self.cur_env)?;
                    let Val::Fields(fields) = self.lower_val_env(base, &HashMap::new()) else {
                        return None;
                    };
                    let fields = fields.into_iter().collect::<HashMap<_, _>>();
                    return loop_range(left, right)
                        .into_iter()
                        .map(|label| fields.get(&format!("[{label}]")).cloned())
                        .collect();
                }
                let path = array_path(base)?;
                let (left, right) = self.slice_bounds(base, index)?;
                return loop_range(left, right)
                    .into_iter()
                    .map(|label| element(&path, label))
                    .collect();
            }
        }
        if let Some(path) = array_path(part) {
            let (left, right) = self.persisted_range(&path)?;
            return loop_range(left, right)
                .into_iter()
                .map(|label| element(&path, label))
                .collect();
        }
        Some(vec![self.lower_expr(part)])
    }

    /// `(q, r) = e;`: each named position of the target takes its part of the
    /// value, leaf by leaf; `_` takes nothing. A position that is a block
    /// local is stored at once (under `cond`); the signal leaves are returned
    /// for the caller to drive. `None` when a position is no place or the
    /// value has no tuple shape here.
    pub(super) fn tuple_assign_leaves(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        cond: &Option<Expr>,
    ) -> Option<Vec<(SignalId, Expr)>> {
        let env = HashMap::new();
        // A generic's result with a parameter left open (`(B, A)` of
        // `swap<A, B>`) is the target's, as for a whole-value store (#330).
        let source_layout = self
            .source_operand_layout(value, &env)
            .filter(|layout| !has_open_parameter(layout))
            .or_else(|| self.tuple_target_layout(target))?;
        let Val::Fields(fields) = self.lower_shaped_source(value, &env, &source_layout) else {
            return None;
        };
        let mut leaves = Vec::new();
        self.tuple_target_leaves(target, &source_layout, "", &fields, cond, &mut leaves)?;
        Some(leaves)
    }

    /// The layout a tuple target stands for, built from its positions; the
    /// shape a tuple literal on the right is read through.
    fn tuple_target_layout(&self, target: &ast::Expr) -> Option<SourceLayout> {
        let ast::Expr::Tuple { elems, span } = target else {
            if let Some((scope_index, name, suffix)) = self.block_local_path(target) {
                if suffix.is_empty() {
                    let ty = self
                        .block_scopes
                        .borrow()
                        .get(scope_index)?
                        .get(&name)?
                        .ty
                        .clone();
                    return Some(self.source_layout(&ty, &self.cur_env));
                }
            }
            let path = self
                .folded_elem_path(target)
                .or_else(|| expr_path(target))?;
            return self.persisted_layout(&path).cloned();
        };
        Some(SourceLayout {
            span: *span,
            kind: LayoutKind::Struct {
                name: crate::types::tuple_struct_name(elems.len()),
                view: None,
                owner: self.free_fns.tuple_owner(elems.len()),
                fields: elems
                    .iter()
                    .enumerate()
                    .map(|(index, elem)| {
                        Some(crate::ir::LayoutField {
                            name: index.to_string(),
                            direction: None,
                            layout: self.tuple_target_layout(elem)?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
                overlay: false,
            },
        })
    }

    /// Pair each leaf of a tuple target with its value, `source` being the
    /// layout of the part of the value at `prefix`.
    fn tuple_target_leaves(
        &self,
        target: &ast::Expr,
        source: &SourceLayout,
        prefix: &str,
        values: &[(String, Expr)],
        cond: &Option<Expr>,
        out: &mut Vec<(SignalId, Expr)>,
    ) -> Option<()> {
        match target {
            ast::Expr::Tuple { elems, .. } => {
                let LayoutKind::Struct { fields, .. } = &source.kind else {
                    return None;
                };
                for (index, elem) in elems.iter().enumerate() {
                    let name = index.to_string();
                    let field = fields.iter().find(|field| field.name == name)?;
                    self.tuple_target_leaves(
                        elem,
                        &field.layout,
                        &join_leaf(prefix, &name),
                        values,
                        cond,
                        out,
                    )?;
                }
            }
            ast::Expr::Path(path) if matches!(path.segments.as_slice(), [only] if only.text == "_") =>
                {}
            place => {
                if let Some((scope_index, name, suffix)) = self.block_local_path(place) {
                    if suffix.is_empty() {
                        return self.store_tuple_part(
                            scope_index,
                            name,
                            place,
                            prefix,
                            values,
                            cond,
                        );
                    }
                }
                let path = self.folded_elem_path(place).or_else(|| expr_path(place))?;
                let layout = self.persisted_layout(&path)?;
                let values = values.iter().cloned().collect::<HashMap<_, _>>();
                for (from, to) in aggregate_leaf_pairs(source, layout)? {
                    let signal = *self.locals.get(&join_leaf(&path, &to))?;
                    let value = values.get(&join_leaf(prefix, &from))?.clone();
                    out.push((signal, self.coerce_to_target(signal, value)));
                }
            }
        }
        Some(())
    }

    /// Store the part of a tuple value at `prefix` into a block local.
    fn store_tuple_part(
        &self,
        scope_index: usize,
        name: String,
        place: &ast::Expr,
        prefix: &str,
        values: &[(String, Expr)],
        cond: &Option<Expr>,
    ) -> Option<()> {
        let previous = self
            .block_scopes
            .borrow()
            .get(scope_index)?
            .get(&name)?
            .clone();
        let part = match values.iter().find(|(path, _)| path == prefix) {
            Some((_, value)) => Val::Scalar(value.clone()),
            None => Val::Fields(
                values
                    .iter()
                    .filter_map(|(path, value)| {
                        let rest = path.strip_prefix(prefix)?;
                        let rest = match rest.strip_prefix('.') {
                            Some(field) => field,
                            None if rest.starts_with('[') => rest,
                            None => return None,
                        };
                        Some((rest.to_string(), value.clone()))
                    })
                    .collect(),
            ),
        };
        let span = ast::expr_span(place);
        let next = match cond {
            Some(condition) => {
                self.source_select_value(condition.clone(), part, previous.value, span)
            }
            None => part,
        };
        self.store_block_local(scope_index, name, next, previous.ty, span);
        Some(())
    }
}

/// `prefix` and `rest` as one leaf path: `0.a`, `0[1]`.
fn join_leaf(prefix: &str, rest: &str) -> String {
    match (prefix.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (false, true) => prefix.to_string(),
        (false, false) if rest.starts_with('[') => format!("{prefix}{rest}"),
        (false, false) => format!("{prefix}.{rest}"),
    }
}

fn reindex_aggregate_value(
    value: Val,
    source: &SourceLayout,
    target: &SourceLayout,
) -> Option<Val> {
    let Val::Fields(fields) = value else {
        return None;
    };
    let values = fields.into_iter().collect::<HashMap<_, _>>();
    let fields = aggregate_leaf_pairs(source, target)?
        .into_iter()
        .map(|(from, to)| Some((to, values.get(&from)?.clone())))
        .collect::<Option<Vec<_>>>()?;
    Some(Val::Fields(fields))
}

fn aggregate_leaf_pairs(
    source: &SourceLayout,
    target: &SourceLayout,
) -> Option<Vec<(String, String)>> {
    fn field_path(prefix: &str, field: &str) -> String {
        if prefix.is_empty() {
            field.to_owned()
        } else {
            format!("{prefix}.{field}")
        }
    }
    fn walk(
        source: &SourceLayout,
        target: &SourceLayout,
        from: String,
        to: String,
        pairs: &mut Vec<(String, String)>,
    ) -> Option<()> {
        match (&source.kind, &target.kind) {
            (
                LayoutKind::Array {
                    range: Some(source_range),
                    element: source_element,
                },
                LayoutKind::Array {
                    range: Some(target_range),
                    element: target_element,
                },
            ) => {
                if source_range.len()? != target_range.len()? {
                    return None;
                }
                for (source_index, target_index) in
                    loop_range(source_range.left, source_range.right)
                        .into_iter()
                        .zip(loop_range(target_range.left, target_range.right))
                {
                    walk(
                        source_element,
                        target_element,
                        format!("{from}[{source_index}]"),
                        format!("{to}[{target_index}]"),
                        pairs,
                    )?;
                }
            }
            (
                LayoutKind::Struct {
                    fields: source_fields,
                    ..
                },
                LayoutKind::Struct {
                    fields: target_fields,
                    ..
                },
            ) => {
                for target_field in target_fields {
                    let source_field = source_fields
                        .iter()
                        .find(|field| field.name == target_field.name)?;
                    walk(
                        &source_field.layout,
                        &target_field.layout,
                        field_path(&from, &source_field.name),
                        field_path(&to, &target_field.name),
                        pairs,
                    )?;
                }
            }
            (
                LayoutKind::Scalar { .. } | LayoutKind::Packed { .. },
                LayoutKind::Scalar { .. } | LayoutKind::Packed { .. },
            ) => pairs.push((from, to)),
            _ => return None,
        }
        Some(())
    }
    let mut pairs = Vec::new();
    walk(source, target, String::new(), String::new(), &mut pairs)?;
    Some(pairs)
}

/// Whether a layout still holds a generic parameter no width fixes.
fn has_open_parameter(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Opaque { width: None, .. } => true,
        LayoutKind::Struct { fields, .. } => {
            fields.iter().any(|field| has_open_parameter(&field.layout))
        }
        LayoutKind::Array { element, .. } => has_open_parameter(element),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> crate::diag::Span {
        crate::diag::Span::new(crate::diag::FileId(0), 0..1)
    }

    fn scalar() -> SourceLayout {
        SourceLayout {
            span: span(),
            kind: LayoutKind::Scalar {
                width: 8,
                domain: ScalarDomain::Bits,
                nominal: None,
                owner: None,
                value_range: None,
            },
        }
    }

    fn array(element: SourceLayout, left: i64, right: i64) -> SourceLayout {
        SourceLayout {
            span: span(),
            kind: LayoutKind::Array {
                range: Some(LayoutRange { left, right }),
                element: Box::new(element),
            },
        }
    }

    #[test]
    fn nested_reindexing_keeps_written_position_order_and_canonical_ids() {
        let source = array(array(scalar(), -1, 0), 3, 2);
        let target = array(array(scalar(), 7, 6), 4, 5);
        let pairs = aggregate_leaf_pairs(&source, &target).unwrap();
        assert_eq!(
            pairs,
            vec![
                ("[3][-1]".to_owned(), "[4][7]".to_owned()),
                ("[3][0]".to_owned(), "[4][6]".to_owned()),
                ("[2][-1]".to_owned(), "[5][7]".to_owned()),
                ("[2][0]".to_owned(), "[5][6]".to_owned()),
            ]
        );
        let value = Val::Fields(
            pairs
                .iter()
                .enumerate()
                .map(|(index, (name, _))| {
                    (
                        name.clone(),
                        Expr::Canonical {
                            value: ProcessValueId(index as u32),
                            reads: std::sync::Arc::from([]),
                        },
                    )
                })
                .collect(),
        );
        let Val::Fields(fields) = reindex_aggregate_value(value, &source, &target).unwrap() else {
            panic!("aggregate expected");
        };
        for (index, (name, value)) in fields.into_iter().enumerate() {
            assert_eq!(name, pairs[index].1);
            assert!(
                matches!(value, Expr::Canonical { value, .. } if value == ProcessValueId(index as u32))
            );
        }
    }

    #[test]
    fn reindexing_does_not_truncate_a_mismatched_shape_or_missing_leaf() {
        let source = array(scalar(), 0, 1);
        let target = array(scalar(), 4, 6);
        assert!(aggregate_leaf_pairs(&source, &target).is_none());
        assert!(reindex_aggregate_value(
            Val::Fields(vec![("[0]".into(), Expr::Const(1))]),
            &source,
            &source
        )
        .is_none());
    }
}
