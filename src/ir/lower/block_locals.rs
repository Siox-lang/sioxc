//! Generated-statement diagnostics, checked run-time indices and the written
//! types of arguments.

use super::*;

impl<'a> Lowering<'a> {
    /// Warn when specialization makes two unconditional assignments target
    /// the same concrete signal. The type checker handles direct source
    /// sequences, but cannot know a generic entity's parameter values or
    /// substitute generate-loop variables. Do that here, beside the actual
    /// unroller, and emit only when at least one assignment was generated so
    /// ordinary source warnings are not duplicated.
    pub(super) fn lint_generated_dead_assignments<'s>(
        &mut self,
        statements: impl Iterator<Item = &'s ast::Stmt>,
    ) {
        let mut seen = HashMap::new();
        for statement in statements {
            self.lint_generated_dead_statement(statement, false, &mut seen);
        }
    }

    /// Report a generated statement that can have no effect (E-P019), so a
    /// misspelled name does not compile clean.
    pub(super) fn lint_generated_dead_statement(
        &mut self,
        statement: &ast::Stmt,
        generated: bool,
        seen: &mut HashMap<String, (crate::diag::Span, bool)>,
    ) {
        match statement {
            ast::Stmt::Assign {
                target,
                value,
                span,
                ..
            } => {
                // A write read before it is overwritten has its effect: an
                // unrolled `sum = sum + i` reads the previous iteration's
                // `sum` (#161). Forget every earlier write this one reads.
                let mut read = crate::syntax::pretty::expr_string(value);
                if let ast::Expr::Index { index, .. } = target {
                    read.push(' ');
                    read.push_str(&crate::syntax::pretty::expr_string(index));
                }
                seen.retain(|key, _| {
                    let root = key.split(['.', '[']).next().unwrap_or(key);
                    !mentions_name(&read, root)
                });
                let key = crate::syntax::pretty::expr_string(target);
                if let Some((previous, previous_generated)) =
                    seen.insert(key.clone(), (*span, generated))
                {
                    let frontend_reported = self.sink.diagnostics().iter().any(|diagnostic| {
                        diagnostic.code == Some(crate::diag::codes::DEAD_ASSIGNMENT)
                            && diagnostic.primary == Some(*span)
                            && diagnostic.labels.iter().any(|label| label.span == previous)
                    });
                    if !frontend_reported
                        && (generated || previous_generated)
                        && self.reported_generated_dead_assignments.insert((
                            previous,
                            *span,
                            key.clone(),
                        ))
                    {
                        self.sink.emit(
                            crate::diag::Diagnostic::warning(format!(
                                "`{key}` is assigned again here; the earlier assignment has no effect"
                            ))
                            .with_code(crate::diag::codes::DEAD_ASSIGNMENT)
                            .at(*span)
                            .label(previous, "this generated assignment is overridden")
                            .help(
                                "remove the overlapping generated assignment, or make one of them conditional",
                            ),
                        );
                    }
                }
            }
            ast::Stmt::For {
                var,
                range: ast::Expr::Range { lo, hi, .. },
                body,
                ..
            } => {
                let (Some(left), Some(right)) = (
                    self.eval_const(lo, &self.cur_env),
                    self.eval_const(hi, &self.cur_env),
                ) else {
                    seen.clear();
                    return;
                };
                for index in loop_range(left, right) {
                    for nested in &body.stmts {
                        let nested = subst_stmt(nested, &var.text, index);
                        self.lint_generated_dead_statement(&nested, true, seen);
                    }
                }
            }
            ast::Stmt::If(conditional) => {
                let Some(selected) = self.eval_const(&conditional.cond, &self.cur_env) else {
                    seen.clear();
                    return;
                };
                if selected != 0 {
                    for nested in &conditional.then.stmts {
                        self.lint_generated_dead_statement(nested, true, seen);
                    }
                } else {
                    match conditional.else_.as_deref() {
                        Some(ast::ElseBranch::Block(block)) => {
                            for nested in &block.stmts {
                                self.lint_generated_dead_statement(nested, true, seen);
                            }
                        }
                        Some(ast::ElseBranch::If(nested)) => self.lint_generated_dead_statement(
                            &ast::Stmt::If(nested.clone()),
                            true,
                            seen,
                        ),
                        None => {}
                    }
                }
            }
            // Any runtime control flow or statement with effects we do not
            // flatten ends the unconditional run, matching the frontend lint.
            _ => seen.clear(),
        }
    }

    /// Lower a non-constant index while retaining the declared index domain
    /// for simulation. Nonnegative contiguous domains use unsigned bounds:
    /// negative integer indices also fail the upper bound. Other domains keep
    /// equality predicates to preserve their source representation semantics.
    pub(super) fn checked_runtime_index(&self, index: &ast::Expr, labels: &[i64]) -> Option<Expr> {
        let &left = labels.first()?;
        let right = labels.last().copied().unwrap_or(left);
        self.checked_runtime_index_with_bounds(index, labels, left, right)
    }

    /// Wrap a runtime index in its declared-domain predicate, so an
    /// out-of-range access fails with the offending value and range.
    pub(super) fn checked_runtime_index_with_bounds(
        &self,
        index: &ast::Expr,
        labels: &[i64],
        left: i64,
        right: i64,
    ) -> Option<Expr> {
        let span = ast::expr_span(index);
        let lowered = self.bind_source_expression(self.lower_expr(index), span);
        self.checked_lowered_index(lowered, span, labels, left, right)
    }

    /// [`Self::checked_runtime_index_with_bounds`] for an index already
    /// lowered (against a function's bindings, say).
    pub(super) fn checked_lowered_index(
        &self,
        lowered: Expr,
        span: crate::diag::Span,
        labels: &[i64],
        left: i64,
        right: i64,
    ) -> Option<Expr> {
        let (&first, rest) = labels.split_first()?;
        let low = left.min(right);
        let high = left.max(right);
        let step = if first <= *labels.last()? { 1 } else { -1 };
        let contiguous = low >= 0
            && first.min(*labels.last()?) == low
            && first.max(*labels.last()?) == high
            && labels
                .windows(2)
                .all(|pair| i128::from(pair[1]) - i128::from(pair[0]) == step);
        if contiguous {
            let bound = |op, label| {
                self.source_binary(op, &lowered, &self.source_index_label(label, span), span)
            };
            let valid = self.source_binary(
                BinOp::And,
                &bound(BinOp::Ge, low),
                &bound(BinOp::Le, high),
                span,
            );
            return Some(
                self.source_values
                    .borrow_mut()
                    .checked_index(&lowered, &valid, left, right, span),
            );
        }
        let mut valid = self.source_binary(
            BinOp::Eq,
            &lowered,
            &self.source_index_label(first, span),
            span,
        );
        for &label in rest {
            let equal = self.source_binary(
                BinOp::Eq,
                &lowered,
                &self.source_index_label(label, span),
                span,
            );
            valid = self.source_binary(BinOp::Or, &valid, &equal, span);
        }
        Some(
            self.source_values
                .borrow_mut()
                .checked_index(&lowered, &valid, left, right, span),
        )
    }

    /// The bits a value of a declared type takes. A plain array of enums takes
    /// its elements' fields, which are more than it has elements.
    pub(super) fn declared_width(&self, ty: &ast::Type) -> u32 {
        if matches!(ty, ast::Type::Indexed { .. } | ast::Type::Path(_)) {
            let layout = self.source_layout(ty, &self.cur_env);
            if layout.is_packed_array() {
                return layout.packed_width().unwrap_or(0);
            }
        }
        type_width(
            ty,
            &self.cur_env,
            &self.free_fns,
            &self.structs,
            &self.const_ranges,
        )
    }

    /// Prefix a value's leaf names with `prefix` and append them to `out`.
    pub(super) fn prefix_block_value(prefix: &str, value: Val, out: &mut Vec<(String, Expr)>) {
        match value {
            Val::Scalar(value) => out.push((prefix.to_string(), value)),
            Val::Fields(fields) => {
                for (field, value) in fields {
                    let separator = if field.starts_with('[') { "" } else { "." };
                    out.push((format!("{prefix}{separator}{field}"), value));
                }
            }
        }
    }

    /// The written type of a call argument: a block local's, or a port's of
    /// the entity being lowered.
    pub(super) fn argument_written_type(&self, argument: &ast::Expr) -> Option<ast::Type> {
        // A compound operand (`(a + b).scale(2)`) is written as its
        // operator's or method's result, the impl's parameters bound
        // from its own operands (#888).
        let result = |function: &ast::FnDecl, base: &ast::Expr, args: &[ast::Expr]| {
            self.impl_instance(function, base, args)
                .and_then(|instance| instance.ret)
                .or_else(|| function.ret.clone())
        };
        let path = match argument {
            ast::Expr::Path(path) => path,
            ast::Expr::Binary { op, lhs, rhs, span } => {
                let family = self.operand_type_name(lhs)?;
                let function = self.source_binary_operator(
                    crate::syntax::pretty::bin_op(op),
                    &family,
                    self.operand_type_name(rhs).as_deref(),
                    *span,
                )?;
                return result(function, lhs, std::slice::from_ref(rhs));
            }
            ast::Expr::Call { callee, args, .. } => {
                let ast::Expr::Field { base, field, .. } = callee.as_ref() else {
                    return None;
                };
                let ty = self.operand_type_name(base)?;
                let function = self.find_method(&ty, &field.text, None)?;
                return result(function, base, args);
            }
            _ => return None,
        };
        let [name] = path.segments.as_slice() else {
            return None;
        };
        let id = self.lower_stack.last()?;
        let entity = self.entities.get(id)?;
        entity
            .ports
            .iter()
            .find(|port| port.name.text == name.text)
            .map(|port| port.ty.clone())
            // An entity body's own `let swap: Matrix<..> = ..`.
            .or_else(|| {
                self.impls.get(id)?.iter().find_map(|im| {
                    im.items.iter().find_map(|item| match item {
                        ast::ImplItem::Let(l) if l.name.text == name.text => l.ty.clone(),
                        _ => None,
                    })
                })
            })
    }
}

/// Whether `text` holds `name` as a whole identifier.
pub(super) fn mentions_name(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(word)
            && !text[at + name.len()..].chars().next().is_some_and(word)
    })
}
