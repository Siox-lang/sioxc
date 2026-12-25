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
                    // Nothing reads it at all, which is said already.
                    let declared = match target {
                        ast::Expr::Path(path) => self.resolved.resolved(path.span),
                        _ => None,
                    }
                    .and_then(|id| self.resolved.def(id)?.span);
                    let unused = declared.is_some_and(|at| self.sink.is_unused_variable(at));
                    if !frontend_reported
                        && !unused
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
                let Some(selected) = self.eval_condition(&conditional.cond, &self.cur_env) else {
                    seen.clear();
                    return;
                };
                if selected {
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
}

/// Whether `text` holds `name` as a whole identifier.
pub(super) fn mentions_name(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(word)
            && !text[at + name.len()..].chars().next().is_some_and(word)
    })
}
