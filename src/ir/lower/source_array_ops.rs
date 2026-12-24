//! Element operators consume canonical aggregate operands in written order.

use super::source_operators::OperatorOperand;
use super::source_values::ElementInput;
use super::*;
use crate::ir::logic_planes::{every_code, ArrayCodes, Elementwise};

#[derive(Clone, Copy)]
enum ArrayOperator<'a> {
    Binary(&'a ast::BinOp),
    Unary(&'a ast::UnOp),
}

impl Lowering<'_> {
    pub(super) fn lower_source_array_operator(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
        target: &SourceLayout,
    ) -> Val {
        let (operator, lhs, rhs) = match expression {
            ast::Expr::Binary { op, lhs, rhs, .. } => {
                (ArrayOperator::Binary(op), lhs.as_ref(), Some(rhs.as_ref()))
            }
            ast::Expr::Unary { op, rhs, .. } => (ArrayOperator::Unary(op), rhs.as_ref(), None),
            _ => return Val::Scalar(Expr::Unknown),
        };
        // A literal of vectors or structs is taken by its elements, as the
        // operator takes it: stored in fields first, a metavalue it spells
        // would be read back from codes not yet stored.
        let literal = |operand: &ast::Expr, layout: SourceLayout| match operand {
            ast::Expr::Array { .. } if layout.composite_element().is_some() => layout.spread(),
            _ => layout,
        };
        let lhs_layout = self
            .source_operand_layout(lhs, env)
            .unwrap_or_else(|| target.clone());
        let lhs_layout = literal(lhs, lhs_layout);
        let lhs_value = self.lower_shaped_source(lhs, env, &lhs_layout);
        let rhs = rhs.map(|rhs| {
            let layout = self
                .source_operand_layout(rhs, env)
                .unwrap_or_else(|| target.clone());
            let layout = literal(rhs, layout);
            let value = self.lower_shaped_source(rhs, env, &layout);
            (value, layout)
        });
        self.source_array_operator_value(
            operator,
            lhs_value,
            &lhs_layout,
            rhs,
            target,
            ast::expr_span(expression),
        )
        .unwrap_or(Val::Scalar(Expr::Unknown))
    }

    fn source_array_operator_value(
        &self,
        operator: ArrayOperator<'_>,
        lhs: Val,
        lhs_layout: &SourceLayout,
        rhs: Option<(Val, SourceLayout)>,
        target: &SourceLayout,
        span: crate::diag::Span,
    ) -> Option<Val> {
        let rhs_ref = rhs.as_ref().map(|(value, layout)| (value, layout));
        if let Some(value) =
            self.source_array_operator_table(operator, (&lhs, lhs_layout), rhs_ref, target, span)
        {
            return Some(value);
        }
        // An operator takes one element at a time, so those that share a
        // register come apart for it.
        if target.is_packed_array() && target.field() > 1 {
            let apart = |value, layout: &SourceLayout| {
                let spread = layout.spread();
                // An array of vectors or structs comes apart by its fields.
                let value = match (&value, layout.composite_element()) {
                    (Val::Scalar(whole), Some(_)) => (self.composite_apart(whole, layout, span))
                        .unwrap_or(Val::Scalar(Expr::Unknown)),
                    _ => value,
                };
                (self.bind_value_layout(value, spread.clone(), span), spread)
            };
            let (lhs, lhs_layout) = apart(lhs, lhs_layout);
            let rhs = rhs.map(|(value, layout)| apart(value, &layout));
            let elements = target.spread();
            let value =
                self.source_array_operator_value(operator, lhs, &lhs_layout, rhs, &elements, span)?;
            return Some(self.bind_value_layout(value, target.clone(), span));
        }
        if let LayoutKind::Array {
            range: Some(range),
            element,
        } = &target.kind
        {
            let LayoutKind::Array {
                range: Some(lhs_range),
                element: lhs_element,
            } = &lhs_layout.kind
            else {
                return None;
            };
            if range.len()? != lhs_range.len()? {
                return None;
            }
            let lhs = array_elements(lhs, *lhs_range)?;
            let rhs = match rhs {
                Some((value, layout)) => {
                    let LayoutKind::Array {
                        range: Some(rhs_range),
                        element: rhs_element,
                    } = layout.kind
                    else {
                        return None;
                    };
                    if range.len()? != rhs_range.len()? {
                        return None;
                    }
                    Some((array_elements(value, rhs_range)?, *rhs_element))
                }
                None => None,
            };
            let mut rhs_values = rhs.as_ref().map(|(values, _)| values.iter());
            let mut fields = Vec::new();
            for (label, lhs) in loop_range(range.left, range.right).into_iter().zip(lhs) {
                let rhs = match (&rhs, &mut rhs_values) {
                    (Some((_, layout)), Some(values)) => {
                        Some((values.next()?.clone(), layout.clone()))
                    }
                    _ => None,
                };
                let value = self.source_array_operator_value(
                    operator,
                    lhs,
                    lhs_element,
                    rhs,
                    element,
                    span,
                )?;
                Self::prefix_block_value(&format!("[{label}]"), value, &mut fields);
            }
            return Some(self.bind_value_layout(Val::Fields(fields), target.clone(), span));
        }
        let operand = |value, layout: &SourceLayout| OperatorOperand {
            value,
            family: self.source_layout_family(layout),
            width: layout
                .bit_width()
                .and_then(|width| u32::try_from(width).ok())
                .unwrap_or(1),
            range: layout.index_range().map(|range| (range.left, range.right)),
            layout: Some(layout.clone()),
        };
        let lhs = operand(lhs, lhs_layout);
        let value = match operator {
            ArrayOperator::Binary(op) => {
                let (rhs, layout) = rhs?;
                let rhs = operand(rhs, &layout);
                let spelling = crate::syntax::pretty::bin_op(op);
                if let Some(function) = lhs.family.and_then(|family| {
                    self.source_binary_operator(spelling, family, rhs.family, span)
                }) {
                    self.inline_source_operator(function, span, lhs, Some(rhs), HashMap::new())?
                } else {
                    let integer = self.is_kernel(lhs.family, "integer")
                        || self.is_kernel(rhs.family, "integer");
                    let (Val::Scalar(lhs), Val::Scalar(rhs)) = (lhs.value, rhs.value) else {
                        return None;
                    };
                    Val::Scalar(self.make_binary(op.clone(), lhs, rhs, integer, integer, span))
                }
            }
            ArrayOperator::Unary(op) => {
                let spelling = match op {
                    ast::UnOp::Neg => "-",
                    ast::UnOp::Not => "not",
                    ast::UnOp::Custom { symbol, .. } => symbol.as_str(),
                };
                if let Some(function) = lhs
                    .family
                    .and_then(|family| self.source_unary_operator(spelling, family))
                {
                    self.inline_source_operator(function, span, lhs, None, HashMap::new())?
                } else {
                    let Val::Scalar(value) = lhs.value else {
                        return None;
                    };
                    let value = if *op == ast::UnOp::Not
                        && matches!(lhs_layout.kind, LayoutKind::Packed { .. })
                    {
                        let mut ones = vec![0u64; (lhs.width as usize).max(1).div_ceil(64)];
                        for bit in 0..lhs.width {
                            ones[bit as usize / 64] |= 1u64 << (bit % 64);
                        }
                        self.source_values.borrow_mut().binary(
                            BinOp::Xor,
                            &value,
                            &words_const(ones),
                            span,
                        )
                    } else {
                        self.make_unary(op.clone(), value, span)
                    };
                    Val::Scalar(value)
                }
            }
        };
        Some(self.bind_value_layout(value, target.clone(), span))
    }
}

impl Lowering<'_> {
    /// `operator` on all elements of arrays in one signal at once, through
    /// the table their enum's impl of it folds to: each bit of a result's
    /// code is a sum of products over the bits of its operands' codes,
    /// interleaved as the array keeps them. Operators on its results are
    /// taken in as further steps of one table. `None` where the enum has no
    /// table for the operator, an operand is kept otherwise, or a vector's
    /// codes are not in its value yet.
    fn source_array_operator_table(
        &self,
        operator: ArrayOperator<'_>,
        (lhs, lhs_layout): (&Val, &SourceLayout),
        rhs: Option<(&Val, &SourceLayout)>,
        target: &SourceLayout,
        span: crate::diag::Span,
    ) -> Option<Val> {
        let layout = ArrayCodes::of(target, &self.out.logic_encodings)?;
        let encoding = self.logic_encoding(&layout.element)?;
        let mut stored = target;
        while let Some(element) = stored.composite_element() {
            stored = element;
        }
        let element = self.free_fns.impl_owner_of(self.element_owner(stored)?);
        // The table is of the impl the operator selects.
        let first = |name: &str| (self.op_impls.get(name, element)?.first()).map(|(f, ..)| *f);
        let same = |chosen: Option<&ast::FnDecl>, name: &str| {
            chosen
                .zip(first(name))
                .is_some_and(|(chosen, first)| std::ptr::eq(chosen, first))
        };
        // Operands kept as the target is, whose values hold their codes, or
        // a literal of vectors whose codes are known, stored so.
        let operand = |value: &Val, kept: &SourceLayout| {
            let value = match value {
                Val::Scalar(value) => {
                    let codes = ArrayCodes::of(kept, &self.out.logic_encodings);
                    (codes.as_ref() == Some(&layout)).then(|| value.clone())?
                }
                Val::Fields(_) => self.stored_literal(value, kept, target, span)?,
            };
            let value = &value;
            let arena = self.source_values.borrow();
            // The codes of a vector computed into an element go there later.
            let ids = arena.reachable(value);
            if ids.iter().any(|id| arena.leaf_codes.contains_key(id)) {
                return None;
            }
            let known = match value {
                Expr::Canonical { value: id, .. } => arena.interleaved.get(id).cloned(),
                _ => None,
            };
            let input = || Elementwise::input(ElementInput(value.clone()), every_code(encoding));
            Some((value.clone(), known.unwrap_or_else(input)))
        };
        let (left_value, left) = operand(lhs, lhs_layout)?;
        let expression = match (operator, rhs) {
            (ArrayOperator::Unary(ast::UnOp::Not), None) => {
                if !same(self.source_unary_operator("not", element), "not") {
                    return None;
                }
                Elementwise::unary(encoding.unary_ops.get("not")?, &left)
            }
            (ArrayOperator::Binary(op), Some((rhs, rhs_layout))) => {
                let spelling = crate::syntax::pretty::bin_op(op);
                let chosen = self.source_binary_operator(spelling, element, Some(element), span);
                if spelling == "resolve" || !same(chosen, spelling) {
                    return None;
                }
                let table = encoding.binary_ops.get(spelling)?;
                let (right_value, right) = operand(rhs, rhs_layout)?;
                let whole = [left_value, right_value].map(ElementInput);
                Elementwise::binary(table, [&left, &right], whole, encoding)
            }
            _ => return None,
        };
        let inputs: Vec<Expr> = expression.inputs().map(|input| input.0.clone()).collect();
        let mut arena = self.source_values.borrow_mut();
        let interleaved = layout.interleaved();
        let codes =
            arena.interleaved_codes(&expression, &inputs, layout.width, &interleaved, span)?;
        if let Expr::Canonical { value, .. } = &codes {
            arena.interleaved.insert(*value, expression);
        }
        drop(arena);
        Some(self.bind_value_layout(Val::Scalar(codes), target.clone(), span))
    }
}

impl Lowering<'_> {
    /// The literal `value` of vectors, its elements laid out as `kept`, as
    /// the array of them `target` stores it: each element's codes in its
    /// field. `None` where the codes of an element are known only once
    /// metavalues are propagated, as those of a signal it reads.
    fn stored_literal(
        &self,
        value: &Val,
        kept: &SourceLayout,
        target: &SourceLayout,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let LayoutKind::Array {
            range: Some(range),
            element,
        } = &kept.kind
        else {
            return None;
        };
        let vector = target.composite_element()?;
        let same = |layout: &SourceLayout| (layout.bit_width(), self.source_layout_family(layout));
        if same(element) != same(vector) || range.len()? != target.index_range()?.len()? {
            return None;
        }
        let [leaf] = <[_; 1]>::try_from(self.element_leaves(vector)).ok()?;
        if leaf.offset != 0 {
            return None;
        }
        let elements = array_elements(value.clone(), *range)?;
        let stored = (elements.into_iter())
            .map(|element| {
                let Val::Scalar(element) = element else {
                    return None;
                };
                // A literal's codes, or a number's, which has no metavalues.
                let explicit = match &element {
                    Expr::Canonical { value: id, .. } => (self.source_values.borrow())
                        .explicit_meta
                        .get(id)
                        .filter(|explicit| explicit.elements == leaf.value)
                        .map(|explicit| explicit.meta.clone()),
                    _ => None,
                };
                let codes = match explicit {
                    Some(codes) => codes,
                    None => {
                        let arena = self.source_values.borrow();
                        let ids = arena.reachable(&element);
                        let meta = |id| {
                            arena.explicit_meta.contains_key(id)
                                || arena.merge_meta.contains_key(id)
                        };
                        if ids.iter().any(meta) {
                            return None;
                        }
                        drop(arena);
                        words_const(self.constant_bits(&element, leaf.value)?)
                    }
                };
                Some(codes)
            })
            .collect::<Option<Vec<_>>>()?;
        // Constant codes, as a literal's mostly are, make one constant.
        let constant: Option<Vec<_>> = (stored.iter())
            .map(|codes| self.constant_bits(codes, leaf.bits()))
            .collect();
        if let Some(constant) = constant {
            let field = target.field();
            let mut words = vec![0u64; (stored.len() as u32 * field).div_ceil(64) as usize];
            // The first element is the highest.
            for (position, codes) in constant.iter().rev().enumerate() {
                for bit in
                    (0..leaf.bits()).filter(|bit| codes[*bit as usize / 64] >> (bit % 64) & 1 == 1)
                {
                    let at = position as u32 * field + bit;
                    words[at as usize / 64] |= 1 << (at % 64);
                }
            }
            return Some(words_const(words));
        }
        let stored = (stored.iter())
            .map(|codes| (self.source_values.borrow_mut()).at_width(codes, leaf.bits(), span))
            .collect();
        Some(self.join_stored(stored, target.field(), span))
    }
}

/// Split a flattened aggregate once. Labels are source coordinates; pairing
/// across operands happens by position, never by matching numeric labels.
fn array_elements(value: Val, range: LayoutRange) -> Option<Vec<Val>> {
    let Val::Fields(fields) = value else {
        return None;
    };
    let mut groups: HashMap<i64, Vec<(String, Expr)>> = HashMap::new();
    for (name, value) in fields {
        let end = name.find(']')?;
        let label = name
            .strip_prefix('[')?
            .get(..end - 1)?
            .parse::<i64>()
            .ok()?;
        let suffix = name
            .get(end + 1..)?
            .strip_prefix('.')
            .unwrap_or(&name[end + 1..]);
        groups
            .entry(label)
            .or_default()
            .push((suffix.to_owned(), value));
    }
    let mut values = Vec::new();
    for label in loop_range(range.left, range.right) {
        let mut fields = groups.remove(&label)?;
        values.push(if fields.len() == 1 && fields[0].0.is_empty() {
            Val::Scalar(fields.pop()?.1)
        } else {
            if fields.iter().any(|(name, _)| name.is_empty()) {
                return None;
            }
            Val::Fields(fields)
        });
    }
    groups.is_empty().then_some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_negative_descending_nested_elements_without_rebuilding_values() {
        let value = Val::Fields(vec![
            (
                "[-2][4].a".to_owned(),
                Expr::Canonical {
                    value: ProcessValueId(7),
                    reads: std::sync::Arc::from([]),
                },
            ),
            (
                "[-1][4].a".to_owned(),
                Expr::Canonical {
                    value: ProcessValueId(3),
                    reads: std::sync::Arc::from([]),
                },
            ),
        ]);
        let values = array_elements(
            value,
            LayoutRange {
                left: -1,
                right: -2,
            },
        )
        .unwrap();
        for (value, expected) in values.into_iter().zip([3, 7]) {
            let Val::Fields(fields) = value else {
                panic!("nested element expected");
            };
            assert_eq!(fields[0].0, "[4].a");
            assert!(
                matches!(fields[0].1, Expr::Canonical { value: ProcessValueId(id), .. } if id == expected)
            );
        }
    }

    #[test]
    fn split_rejects_missing_extra_or_mixed_leaves() {
        let range = LayoutRange { left: 0, right: 1 };
        assert!(
            array_elements(Val::Fields(vec![("[0]".to_owned(), Expr::Const(1))]), range).is_none()
        );
        assert!(array_elements(
            Val::Fields(vec![
                ("[0]".to_owned(), Expr::Const(1)),
                ("[1]".to_owned(), Expr::Const(2)),
                ("[2]".to_owned(), Expr::Const(3))
            ]),
            range
        )
        .is_none());
        assert!(array_elements(
            Val::Fields(vec![
                ("[0]".to_owned(), Expr::Const(1)),
                ("[0].a".to_owned(), Expr::Const(2)),
                ("[1]".to_owned(), Expr::Const(3))
            ]),
            range
        )
        .is_none());
    }
}
