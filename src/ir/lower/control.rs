//! Statement dispatch, conditional control flow, and event-process lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// Lower one statement, with `cur_span` pinned to it for the duration so
    /// the drivers it pushes carry their source line. It is restored on the
    /// way out because `if`/`match` recurse through here: without that, a
    /// driver pushed by the outer statement after an inner one returned would
    /// be attributed to the inner statement's line.
    pub(super) fn lower_stmt(&mut self, stmt: &ast::Stmt, cond: Option<Expr>) {
        let outer = self.cur_span.replace(ast::stmt_span(stmt));
        self.lower_stmt_at(stmt, cond);
        self.cur_span = outer;
    }

    /// Lower one statement under an optional guard, which accumulates as
    /// branches nest.
    pub(super) fn lower_stmt_at(&mut self, stmt: &ast::Stmt, cond: Option<Expr>) {
        // `dout[i][0..1] = v`: a slice of a row a runtime index selects is
        // written row by row, each a constant-row slice write (#320).
        if let ast::Stmt::Assign {
            target,
            value,
            after: None,
            span,
            ..
        } = stmt
        {
            if let Some(chain) = self.runtime_row_slice_write(target, value, *span) {
                return self.lower_stmt_at(&chain, cond);
            }
        }
        // `sub = arr[2..]` is `sub = arr[2..3]` (#296).
        if let ast::Stmt::Assign {
            label,
            target,
            value,
            after,
            span,
        } = stmt
        {
            if let Some(value) = self.full_range_slice(value) {
                let full = ast::Stmt::Assign {
                    label: label.clone(),
                    target: target.clone(),
                    value,
                    after: after.clone(),
                    span: *span,
                };
                return self.lower_stmt_at(&full, cond);
            }
        }
        // Every index in this statement is as constant as it will ever be: a
        // generate `for` substitutes its variable before re-dispatching here.
        //
        // Only unconditioned statements are walked. A statement arriving with
        // a condition is one branch of an `if` this walk already visited, and
        // visiting it again reports it out of context: the walk applies branch
        // selection, so the dead half of `if i == 0 { s[0] = d } else { s[i] =
        // s[i - 1] }` is skipped at `i = 0`, but on re-entry that `s[i - 1]`
        // arrives as a bare statement with nothing left to skip it.
        if cond.is_none() {
            let mut bad = Vec::new();
            self.collect_stmt_bad_indices(stmt, &mut bad);
            self.report_bad_indices(bad);
        }
        // A sub-instance declared inside a generate block (`for i in .. { let
        // s: Sub = { .. } }`) is lowered structurally by `gather_generate`, so
        // this walk must leave it alone. Only the *assignment* spelling was
        // skipped below, and a connection value with no scalar form -- an
        // element of a struct array, `w[i]` where `w: [Beat; N]` -- was then
        // lowered as an ordinary expression and reported "`w[0]` has no
        // hardware form". The same instance written at the entity's root
        // worked, and so did a scalar connection in a loop, which merely
        // lowered to a value nobody used.
        if let ast::Stmt::Let(l) = stmt {
            if instance_let_parts(l, &self.entities, self.resolved).is_some() {
                return;
            }
        }
        // An instance-array element (`stage[i] = Sub { .. }`, Sub an entity) is
        // lowered structurally by `gather_generate`, not as a behavioral driver
        // — skip it so unrolling a `for` doesn't mistake it for an assignment. A
        // struct-construct assignment (`y = Point { .. }`) is real data and
        // flows through normally.
        if let ast::Stmt::Assign {
            value: ast::Expr::Construct { ty: Some(t), .. },
            ..
        } = stmt
        {
            if type_def_id(t, self.resolved).is_some_and(|id| self.entities.contains_key(&id)) {
                return;
            }
        }
        match stmt {
            // `for i in left..right { .. }`: a generate loop — unroll over the static
            // range, substituting the index, so per-iteration drivers (and
            // nested generate-`if`s) are lowered concretely.
            ast::Stmt::For {
                var,
                range: ast::Expr::Range { lo, hi, .. },
                body,
                ..
            } => {
                let bounds = (
                    self.eval_const(lo, &self.cur_env),
                    self.eval_const(hi, &self.cur_env),
                );
                if bounds.0.is_none() {
                    self.procedural_loop.set(Some(ast::expr_span(lo)));
                } else if bounds.1.is_none() {
                    self.procedural_loop.set(Some(ast::expr_span(hi)));
                }
                if let (Some(a), Some(b)) = bounds {
                    let saved = self.cur_env.get(&var.text).copied();
                    for i in loop_range(a, b) {
                        self.cur_env.insert(var.text.clone(), i);
                        let unrolled = ast::Block {
                            stmts: body
                                .stmts
                                .iter()
                                .map(|statement| subst_stmt(statement, &var.text, i))
                                .collect(),
                            span: body.span,
                        };
                        self.lower_combinational_block(&unrolled, cond.clone());
                    }
                    match saved {
                        Some(v) => {
                            self.cur_env.insert(var.text.clone(), v);
                        }
                        None => {
                            self.cur_env.remove(&var.text);
                        }
                    }
                }
            }
            // `for v in ARR` unrolls nothing: hardware loops are generated
            // over a constant range, and the body was dropped (#207).
            ast::Stmt::For { range, .. } => {
                self.sink.emit(
                    crate::diag::Diagnostic::error(format!(
                        "a hardware `for` runs over a constant range, not `{}`",
                        crate::syntax::pretty::expr_string(range)
                    ))
                    .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                    .at(ast::expr_span(range))
                    .help(
                        "loop over its indices and index it: `for k in 0..N - 1 { .. ARR[k] .. }`",
                    ),
                );
            }
            // `s = States([a, b, c]);`: the elements, written one by one in
            // this context, as `s[0] = a; ..` (#774).
            ast::Stmt::Assign {
                target,
                value,
                after: None,
                span,
                ..
            } if self.family_literal(value).is_some() => {
                let elements = self.family_literal(value).unwrap_or_default().to_vec();
                let low = expr_path(target)
                    .and_then(|path| self.persisted_range(&path))
                    .map_or(0, |(left, right)| left.min(right));
                for (k, element) in elements.iter().enumerate() {
                    let at = ast::expr_span(element);
                    let label = low + k as i64;
                    let magnitude = ast::Expr::Int {
                        text: label.unsigned_abs().to_string(),
                        span: at,
                    };
                    let index = if label < 0 {
                        ast::Expr::Unary {
                            op: ast::UnOp::Neg,
                            rhs: Box::new(magnitude),
                            span: at,
                        }
                    } else {
                        magnitude
                    };
                    let write = ast::Stmt::Assign {
                        label: None,
                        target: ast::Expr::Index {
                            base: Box::new(target.clone()),
                            index: Box::new(index),
                            span: *span,
                        },
                        value: element.clone(),
                        after: None,
                        span: *span,
                    };
                    self.lower_stmt_at(&write, cond.clone());
                }
            }
            ast::Stmt::Assign {
                target,
                value,
                after: None,
                span,
                ..
            } if self.array_slice_statements(target, value, *span).is_some() => {
                for element in self
                    .array_slice_statements(target, value, *span)
                    .unwrap_or_default()
                {
                    self.lower_stmt_at(&element, cond.clone());
                }
            }
            ast::Stmt::Assign {
                target,
                value,
                after,
                span,
                ..
            } => {
                // `after` delays are testbench stimulus, not synthesizable
                // hardware (Phase 1): reject rather than silently drop.
                if after.is_some() {
                    self.sink.emit(
                        crate::diag::Diagnostic::error(
                            "`after` delays are only allowed in #[test] testbenches (Phase 1)"
                                .to_string(),
                        )
                        .with_code(crate::diag::codes::TYPE_MISMATCH)
                        .at(*span),
                    );
                }
                // `(y1, _) = (a, b)`: position by position, `_` binding
                // nothing. A wildcard has no layout to read the tuple
                // through, and the assignment did not lower (#263).
                if let Some(parts) = tuple_literal_parts(target, value) {
                    for part in parts {
                        self.lower_stmt_at(&part, cond.clone());
                    }
                    return;
                }
                if matches!(target, ast::Expr::Tuple { .. }) {
                    match self.tuple_assign_leaves(target, value, &cond) {
                        Some(leaves) => {
                            for (target, expression) in leaves {
                                self.hardware.drivers.push(Driver {
                                    span: self.cur_span,
                                    target,
                                    cond: cond.clone(),
                                    expr: expression,
                                    meta: None,
                                    ctx: self.cur_ctx,
                                    part: Vec::new(),
                                });
                            }
                        }
                        None => self.report_bad_assign_target(target),
                    }
                    return;
                }
                if self.lower_source_index_assign(target, value, cond.clone(), None) {
                    return;
                }
                if let Some(updates) =
                    self.assign_source_call_place(target, value, &cond, false, &[])
                {
                    for update in updates {
                        self.hardware.drivers.push(Driver {
                            span: update.span,
                            target: update.target,
                            cond: update.cond,
                            expr: update.expr,
                            meta: update.meta,
                            ctx: self.cur_ctx,
                            part: update.part,
                        });
                    }
                    return;
                }
                if self.assign_block_local(target, value, &cond) {
                    return;
                }
                // Strict assignment width: a scalar signal target and a direct
                // signal-reference value must have equal, both-known widths
                // (spec 3.17 — no implicit resize). Arithmetic and conversions
                // are exempt (see `ref_width`); array/struct targets aren't in
                // `locals` so they fall through untouched.
                if let Some(tpath) = expr_path(target) {
                    if let Some(&tid) = self.locals.get(&tpath) {
                        let tw = self.out.signals[tid.0 as usize].width;
                        if let Some(sw) = self.ref_width(value) {
                            // Ranged kernel integers are constraints/subtypes
                            // of one numeric type, not packed-vector families.
                            // Their storage widths may differ across a normal
                            // assignment; range checking (static for constants,
                            // runtime for dynamic values) governs validity.
                            let integer_to_integer = self.out.signals[tid.0 as usize].integer
                                && expr_path(value)
                                    .and_then(|path| self.locals.get(&path))
                                    .is_some_and(|id| self.out.signals[id.0 as usize].integer);
                            if tw > 0 && sw > 0 && tw != sw && !integer_to_integer {
                                self.sink.emit(
                                    crate::diag::Diagnostic::error(format!(
                                        "width mismatch: `{tpath}` is {tw} bits but the \
                                         assigned value is {sw} bits"
                                    ))
                                    .with_code(crate::diag::codes::TYPE_MISMATCH)
                                    .at(*span)
                                    .help(
                                        "widths must match; use a conversion \
                                           (`unsigned<N>(x)` / `resize(x, N)`) to change width",
                                    ),
                                );
                            }
                        }
                    }
                }
                let range_struct = self.range_struct_value(target, value);
                let value = range_struct.as_ref().unwrap_or(value);
                // Array and struct stores share one recursive canonical
                // value path, including nested and returned aggregates.
                if let Some(leaves) = self.aggregate_assign_leaves(target, value) {
                    for (target, expression) in leaves {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target,
                            cond: cond.clone(),
                            expr: expression,
                            meta: None,
                            ctx: self.cur_ctx,
                            part: Vec::new(),
                        });
                    }
                    return;
                }
                if self
                    .folded_elem_path(target)
                    .or_else(|| expr_path(target))
                    .and_then(|path| self.persisted_layout(&path))
                    .is_some_and(|layout| {
                        matches!(
                            layout.kind,
                            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
                        )
                    })
                {
                    self.sink.emit(
                        crate::diag::Diagnostic::error(format!(
                            "\x60{}\x60 has no compatible aggregate value form",
                            crate::syntax::pretty::expr_string(value)
                        ))
                        .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                        .at(ast::expr_span(value)),
                    );
                    return;
                }
                if let Some(target) = self.target_signal(target) {
                    let expr = self.coerce_to_target(target, self.lower_expr(value));
                    self.hardware.drivers.push(Driver {
                        span: self.cur_span,
                        target,
                        cond,
                        expr,
                        meta: self.bit_string_meta(value),
                        ctx: self.cur_ctx,
                        part: Vec::new(),
                    });
                } else if let Some(ups) = self.dynamic_write(target, value, &cond, false, &[]) {
                    for u in ups {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: u.target,
                            cond: u.cond,
                            expr: u.expr,
                            meta: u.meta,
                            ctx: self.cur_ctx,
                            part: u.part,
                        });
                    }
                } else if let Some(ups) = self.dynamic_aggregate_write(target, value, &cond) {
                    for u in ups {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: u.target,
                            cond: u.cond,
                            expr: u.expr,
                            meta: u.meta,
                            ctx: self.cur_ctx,
                            part: u.part,
                        });
                    }
                } else if let Some((sig, hi, lo)) = self.slice_target(target) {
                    // Partial write: merge over what this context has already
                    // driven (`y = base; y[3..0] = a;`). A resolved signal's
                    // first write starts from `Z` on the unnamed elements.
                    let v = self.lower_packed_part(value, sig);
                    let width = self.out.signals[sig.0 as usize].width;
                    let base = self.slice_write_base(sig, false, &[]);
                    let merged = self.merge_slice(base, hi, lo, v.clone(), width, *span);
                    let meta = if self.holds_metavalues(sig) {
                        let companion = SignalId(self.driven_companion(sig));
                        let meta_width = self.out.signals[companion.0 as usize].width;
                        // Armed after `driven_companion`, which creates a
                        // signal: the ids these hoists are promised start at
                        // the current signal count.
                        self.arm_meta_temps(
                            self.cur_ctx,
                            self.out.signals[sig.0 as usize].declaration_span,
                            cond.clone(),
                        );
                        let meta_base = self.slice_meta_write_base(sig, companion, false, &[]);
                        let slice_width = hi.saturating_sub(lo) + 1;
                        let meta_value = self.partial_write_meta(value, &v, slice_width, sig);
                        self.flush_meta_temps();
                        Some(self.merge_slice(
                            meta_base,
                            hi * 4 + 3,
                            lo * 4,
                            meta_value,
                            meta_width,
                            *span,
                        ))
                    } else {
                        None
                    };
                    // `merged` already folds in every driver this context has
                    // for `sig`, so it may *replace* the last one — but only
                    // when that one is unconditional and this write is too.
                    // Otherwise it has to be a new driver, or a guarded write
                    // would be applied unconditionally.
                    let last = self
                        .hardware
                        .drivers
                        .iter()
                        .rposition(|d| d.target == sig && d.ctx == self.cur_ctx);
                    match last {
                        Some(i) if cond.is_none() && self.hardware.drivers[i].cond.is_none() => {
                            let last = &mut self.hardware.drivers[i];
                            last.expr = merged;
                            last.meta = meta;
                            if !last.part.is_empty() {
                                element_writers::add_bits(&mut last.part, (hi, lo));
                            }
                        }
                        _ => self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: sig,
                            cond,
                            expr: merged,
                            meta,
                            ctx: self.cur_ctx,
                            part: vec![(hi, lo)],
                        }),
                    }
                } else if let Some(elements) = self.concat_from_array(target, value) {
                    for element in elements {
                        self.lower_stmt_at(&element, cond.clone());
                    }
                } else if let ast::Expr::Concat { parts, span: cspan } = target {
                    // `{hi, lo} = w;` unpacks the value MSB-first: each part
                    // takes its width's slice of the RHS.
                    self.check_concat_target_width(parts, value, *cspan);
                    let v = self.lower_expr(value);
                    let mut off: u32 = parts.iter().map(|p| self.ast_width(p)).sum();
                    for part in parts {
                        let w = self.ast_width(part);
                        let Some(t) = self.target_signal(part) else {
                            self.sink.emit(
                                crate::diag::Diagnostic::error(
                                    "each part of a concat assignment target must be a signal"
                                        .to_string(),
                                )
                                .with_code(crate::diag::codes::INVALID_ASSIGN_TARGET)
                                .at(ast::expr_span(part)),
                            );
                            continue;
                        };
                        let expr = self.source_slice(&v, off - 1, off - w, ast::expr_span(part));
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: t,
                            cond: cond.clone(),
                            expr,
                            meta: None,
                            ctx: self.cur_ctx,
                            part: Vec::new(),
                        });
                        off -= w;
                    }
                } else if self.record_unelaborated_instance_use(target) {
                    // The concrete child does not exist, so there is no port
                    // signal to drive. The queued E-P022 names the real cause.
                } else {
                    self.report_bad_assign_target(target);
                }
            }
            ast::Stmt::If(iff) => {
                if expr_is_event(&iff.cond) {
                    // Event-controlled block (spec 3.11): the body's assignments
                    // become next-state updates (spec 3.13). It holds only where
                    // its enclosing branch does: in the asynchronous reset
                    // `if rst == '1' { .. } else if clk.rising() { .. }` the
                    // edge counted while the reset was held.
                    let span = ast::expr_span(&iff.cond);
                    let event = self.lower_expr(&iff.cond);
                    let mut updates = Vec::new();
                    let condition = match iff.else_.as_deref() {
                        // The edge guards the body's values too: a process
                        // local written here (`x = 42`) and read after the
                        // block took the new value whether or not the edge
                        // came (#605, #680), as the `else` form below does not.
                        None => {
                            // The edge holds only where the enclosing
                            // branch does (`if en == '1' { if clk.rising()
                            // { x = 42; } }`, #690).
                            let guard = self.source_and(cond.clone(), event.clone(), span);
                            let depth = self.block_scopes.borrow().len();
                            let outer = self.edge_guard.replace(Some((guard, depth)));
                            self.lower_event_block(&iff.then, None, &mut updates);
                            self.edge_guard.replace(outer);
                            self.source_and(cond.clone(), event.clone(), span)
                        }
                        // `if clk.rising() { .. } else { .. }` runs its `else`
                        // whenever the process wakes without the edge, as a
                        // normal process does (spec 3.15). Activated by the
                        // edge alone, the `else` could never run (#189): the
                        // block wakes on any signal the statement reads, and
                        // each branch is guarded by the edge or its absence.
                        Some(otherwise) => {
                            // Each branch's outer locals also need the
                            // enclosing condition (`if en == '1' { if
                            // clk.rising() { .. } else { y = 99; } }`, #690).
                            let depth = self.block_scopes.borrow().len();
                            let guard = self.source_and(cond.clone(), event.clone(), span);
                            let outer = self.edge_guard.replace(Some((guard, depth)));
                            self.lower_event_block(&iff.then, Some(event.clone()), &mut updates);
                            let absent = self.source_not(&event, span);
                            let guard = self.source_and(cond.clone(), absent.clone(), span);
                            self.edge_guard.replace(Some((guard, depth)));
                            self.lower_event_else(otherwise, Some(absent), &mut updates);
                            self.edge_guard.replace(outer);
                            let mut reads = Vec::new();
                            crate::ir::read_set(&event, &mut reads);
                            for update in &updates {
                                if let Some(guard) = &update.cond {
                                    crate::ir::read_set(guard, &mut reads);
                                }
                                crate::ir::read_set(&update.expr, &mut reads);
                            }
                            reads.sort_by_key(|signal| signal.0);
                            reads.dedup();
                            let woken = reads
                                .into_iter()
                                .map(|signal| {
                                    self.bind_source_expression(Expr::Event(signal), span)
                                })
                                .reduce(|any, next| {
                                    self.source_binary(BinOp::Or, &any, &next, span)
                                })
                                .unwrap_or_else(|| event.clone());
                            self.source_and(cond.clone(), woken, span)
                        }
                    };
                    self.hardware.event_blocks.push(EventBlock {
                        condition,
                        updates,
                        ctx: self.cur_ctx,
                    });
                } else if let Some(k) = self.eval_const(&iff.cond, &self.cur_env) {
                    // A generate-if: the condition is a compile-time constant
                    // (a parameter/const), so only the taken branch is lowered.
                    // Its instances were gathered structurally; lowering the
                    // untaken branch too would add a spurious driver that
                    // collides with a conditionally-instantiated block.
                    if k != 0 {
                        self.lower_combinational_block(&iff.then, cond.clone());
                        let mut untaken = iff.else_.as_deref();
                        while let Some(branch) = untaken {
                            untaken = match branch {
                                ast::ElseBranch::Block(block) => {
                                    self.mark_unbuilt(block);
                                    None
                                }
                                ast::ElseBranch::If(inner) => {
                                    self.mark_unbuilt(&inner.then);
                                    inner.else_.as_deref()
                                }
                            };
                        }
                    } else {
                        self.mark_unbuilt(&iff.then);
                        match iff.else_.as_deref() {
                            Some(ast::ElseBranch::Block(b)) => {
                                self.lower_combinational_block(b, cond.clone());
                            }
                            Some(ast::ElseBranch::If(inner)) => {
                                self.lower_stmt(&ast::Stmt::If(inner.clone()), cond.clone());
                            }
                            None => {}
                        }
                    }
                } else {
                    // A signal assigned on every path through this if/else (a
                    // terminal `else` supplies the complement) is fully covered
                    // — not a latch — even though each driver is conditional.
                    // Mark it like a wildcard match arm so the possible-latch
                    // lint skips it.
                    for id in self.if_covered_targets(iff) {
                        self.lint_defaulted.insert(id);
                    }
                    // Combinational conditional: assignments become conditional
                    // drivers; the `else` adds the negated condition.
                    let c = self.lower_expr(&iff.cond);
                    let span = ast::expr_span(&iff.cond);
                    let then_cond = Some(self.source_and(cond.clone(), c.clone(), span));
                    self.lower_combinational_block(&iff.then, then_cond);
                    if let Some(eb) = iff.else_.as_deref() {
                        let else_cond =
                            Some(self.source_and(cond, self.source_not(&c, span), span));
                        self.lower_combinational_else(eb, else_cond);
                    }
                }
            }
            ast::Stmt::Match(m) => {
                // Combinational match: each arm becomes conditional drivers
                // guarded by `scrutinee == variant` with first-match priority.
                let scrut = if self.is_tuple_scrutinee(&m.scrutinee) {
                    Expr::Const(0)
                } else {
                    self.lower_expr(&m.scrutinee)
                };
                // A match naming every variant of its scrutinee's enum is as
                // complete as one ending in `_`, so a signal every arm assigns
                // is driven on every path and is not a latch. Only the wildcard
                // half was implemented, so the natural spelling of an
                // exhaustive FSM decode drew an inferred-latch warning and the
                // fix people apply to it is a redundant `_` arm. The `if`
                // walker has had the general form all along
                // (`if_covered_targets`).
                for id in self.match_covered_targets(m) {
                    self.lint_defaulted.insert(id);
                }
                let mut remaining = cond;
                for arm in &m.arms {
                    let mc =
                        self.arm_match_cond(&arm.pattern, &m.scrutinee, &scrut, &HashMap::new());
                    let fire = match &mc {
                        Some(c) => Some(self.source_and(remaining.clone(), c.clone(), arm.span)),
                        None => remaining.clone(),
                    };
                    self.lower_combinational_block(&arm.body, fire);
                    remaining = match mc {
                        Some(c) => Some(self.source_and(
                            remaining,
                            self.source_not(&c, arm.span),
                            arm.span,
                        )),
                        None => Some(Expr::Const(0)),
                    };
                }
            }
            // A method call used as a statement (`s.send(v)`): inline the
            // method body as drivers on the receiver's signals (spec 3.20).
            ast::Stmt::Expr(ast::Expr::Call { callee, args, .. })
                if matches!(callee.as_ref(), ast::Expr::Field { .. }) =>
            {
                if let ast::Expr::Field { base, field, .. } = callee.as_ref() {
                    self.lower_method_stmt(base, &field.text, args, cond);
                }
            }
            // A free function used as a statement (`write(bus, value)`) may
            // itself contain method calls or assignments. Inline its body with
            // the concrete arguments just like a value-returning free call.
            ast::Stmt::Expr(ast::Expr::Call { callee, args, .. }) => {
                self.lower_free_stmt(callee, args, cond);
            }
            ast::Stmt::Let(declaration) => self.declare_block_local(declaration),
            // A process a generate block builds, the loop value already written
            // in: its own driver context, as a process at implementation level.
            ast::Stmt::Process(process) => {
                let saved = self.cur_ctx;
                self.next_ctx();
                self.ctx_span.insert(self.cur_ctx, process.span);
                if let Some(label) = &process.label {
                    self.out.process_labels.insert(
                        self.cur_ctx,
                        format!("{}::{}", self.cur_instance_path, label.text),
                    );
                }
                // A process is its own context: the generate condition that built it
                // is structural, not a run-time guard.
                let _ = cond;
                self.lower_combinational_block(&process.body, None);
                self.cur_ctx = saved;
            }
            // Other statement forms (bare expr and return) are not hardware
            // statements; the frontend diagnoses them when applicable.
            _ => {}
        }
    }

    /// Record the signals an untaken generate-`if` branch names, and every
    /// leaf of them, as unbuilt.
    fn mark_unbuilt(&mut self, block: &ast::Block) {
        let mut paths = Vec::new();
        crate::syntax::walk::walk_block(&mut block.clone(), &mut |e| {
            if let Some(path) = expr_path(e) {
                paths.push(path);
            }
            true
        });
        for path in paths {
            let (dot, index) = (format!("{path}."), format!("{path}["));
            for (name, id) in &self.locals {
                if *name == path || name.starts_with(&dot) || name.starts_with(&index) {
                    self.unbuilt.insert(id.0);
                }
            }
        }
    }

    /// The condition under which a match arm fires: `scrut == <variant value>`
    /// for an enum path, `(scrut & mask) == value` for a bit pattern with `?`
    /// don't-cares (spec 3.22), or always (`None`) for a wildcard.
    /// Lower a match-*expression* to a first-match `Select` chain: the wildcard
    /// arm's value is the base `els`, and each earlier arm wraps it under its
    /// `scrutinee == pattern` guard.
    pub(super) fn lower_match_expr(&self, scrutinee: &ast::Expr, arms: &[ast::MatchArm]) -> Expr {
        let scrut = if self.is_tuple_scrutinee(scrutinee) {
            Expr::Const(0)
        } else {
            self.lower_expr(scrutinee)
        };
        // Every match needs a base case. With no `_`, the last arm is it: its
        // guard is redundant when the arms cover the scrutinee, and when they
        // do not this is at least a defined value rather than an `Unknown` no
        // engine can run. The checker warns about the uncovered case.
        //
        // This was computed from enum variants alone, so the exhaustive
        // spelling of a *numeric* match — `0 | 1 => a, 2..3 => b` on
        // `unsigned<2>`, and even `0..3 => a` — lowered to an expression that
        // could not execute, while the same shape over an enum was fine.
        let exhaustive = !arms.iter().any(|a| pattern_has_wildcard(&a.pattern));
        let mut result: Option<Expr> = None;
        for (i, arm) in arms.iter().enumerate().rev() {
            let val = arm
                .value_expr()
                .map(|v| self.lower_expr(v))
                .unwrap_or(Expr::Unknown);
            let last = i + 1 == arms.len();
            match self.arm_match_cond(&arm.pattern, scrutinee, &scrut, &HashMap::new()) {
                None => result = Some(val), // wildcard: the default branch
                Some(_) if exhaustive && last => result = Some(val),
                Some(cond) => {
                    let els = result.take().unwrap_or(Expr::Unknown);
                    result = Some(self.source_select(&cond, &val, &els, arm.span));
                }
            }
        }
        result.unwrap_or(Expr::Unknown)
    }

    /// [`Self::lower_match_expr`] at [`Val`] level: the same first-match
    /// chain and the same exhaustiveness rule, selecting canonical leaves so
    /// struct-valued arms combine field by field.
    pub(super) fn lower_match_val(
        &self,
        scrutinee: &ast::Expr,
        arms: &[ast::MatchArm],
        env: &HashMap<String, Val>,
    ) -> Val {
        let scrut = if self.is_tuple_scrutinee(scrutinee) {
            Expr::Const(0)
        } else {
            self.lower_scalar_env(scrutinee, env)
        };
        let exhaustive = !arms.iter().any(|a| pattern_has_wildcard(&a.pattern));
        let mut result: Option<Val> = None;
        for (i, arm) in arms.iter().enumerate().rev() {
            let val = arm
                .value_expr()
                .map(|v| self.lower_val_env(v, env))
                .unwrap_or(Val::Scalar(Expr::Unknown));
            let last = i + 1 == arms.len();
            match self.arm_match_cond(&arm.pattern, scrutinee, &scrut, env) {
                None => result = Some(val),
                Some(_) if exhaustive && last => result = Some(val),
                Some(cond) => {
                    let els = result.take().unwrap_or(Val::Scalar(Expr::Unknown));
                    result = Some(self.source_select_value(cond, val, els, arm.span));
                }
            }
        }
        result.unwrap_or(Val::Scalar(Expr::Unknown))
    }

    /// Whether a `match` scrutinee is a tuple, which is never lowered as one
    /// value: its arms read it position by position (`arm_match_cond`).
    pub(super) fn is_tuple_scrutinee(&self, scrutinee: &ast::Expr) -> bool {
        matches!(scrutinee, ast::Expr::Tuple { .. })
            || matches!(
                self.expr_types.get(&ast::expr_span(scrutinee)),
                Some(crate::types::Ty::Tuple(_))
            )
    }

    /// The condition selecting one match arm, built from its pattern and the
    /// scrutinee.
    pub(super) fn arm_match_cond(
        &self,
        pattern: &ast::Pattern,
        scrutinee: &ast::Expr,
        scrut: &Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        match pattern {
            ast::Pattern::Path(p) if p.segments.len() >= 2 => {
                let disc = self.enum_variant_path(p).unwrap_or(0);
                Some(self.source_binary(BinOp::Eq, scrut, &Expr::Const(disc), p.span))
            }
            ast::Pattern::BitPattern { text, span } => {
                let (mask, value) = crate::syntax::bit_pattern_mask(text)?;
                // An element type that says how it matches (`Match`,
                // `std_match` for `Logic`) decides each position the pattern
                // fixes: `scrutinee[k].matches('1')`, all of them together. A
                // `-` position matches anything and adds nothing.
                let element_matches = self
                    .operand_type_name(scrutinee)
                    .and_then(|family| self.array_element_enum(&family))
                    .and_then(|element| self.find_method(&element, "matches", None))
                    .is_some();
                if element_matches {
                    if let Some((left, right)) = self.operand_range(scrutinee, env) {
                        let target_base = match scrutinee {
                            ast::Expr::Index { base, index, .. }
                                if matches!(index.as_ref(), ast::Expr::Range { .. }) =>
                            {
                                base.as_ref().clone()
                            }
                            _ => scrutinee.clone(),
                        };
                        let width = left.abs_diff(right) as u32 + 1;
                        // Bit `position` counts from the right label (#853).
                        let label_at = |position: u32| {
                            if left <= right {
                                right - i64::from(position)
                            } else {
                                right + i64::from(position)
                            }
                        };
                        let bit = |words: &[u64], index: u32| {
                            words
                                .get(index as usize / 64)
                                .is_some_and(|word| word >> (index % 64) & 1 == 1)
                        };
                        let mut all: Option<Expr> = None;
                        for position in (0..width).filter(|position| bit(&mask, *position)) {
                            let symbol = if bit(&value, position) { '1' } else { '0' };
                            let call = ast::Expr::Call {
                                callee: Box::new(ast::Expr::Field {
                                    base: Box::new(ast::Expr::Index {
                                        base: Box::new(target_base.clone()),
                                        index: Box::new(ast::Expr::Int {
                                            text: label_at(position).to_string(),
                                            span: *span,
                                        }),
                                        span: *span,
                                    }),
                                    field: ast::Ident {
                                        text: "matches".to_string(),
                                        span: *span,
                                    },
                                    span: *span,
                                }),
                                type_args: Vec::new(),
                                qualifier: None,
                                args: vec![ast::Expr::CharLit {
                                    ch: symbol,
                                    span: *span,
                                }],
                                bang: false,
                                span: *span,
                            };
                            let condition = self.lower_scalar_env(&call, env);
                            all = Some(match all {
                                Some(all) => {
                                    self.source_binary(BinOp::And, &all, &condition, *span)
                                }
                                None => condition,
                            });
                        }
                        return Some(all.unwrap_or(Expr::Const(1)));
                    }
                }
                let masked = self.source_binary(BinOp::And, scrut, &words_const(mask), *span);
                Some(self.source_binary(BinOp::Eq, &masked, &words_const(value), *span))
            }
            // Expression bounds (`0..DEPTH - 1`, `10ns..20ns`, `..7`) compare
            // through the scrutinee's `Ord`; either order is one set.
            ast::Pattern::Bounds { lo, hi, span } => {
                let (mut low, mut high) = (lo.as_deref(), hi.as_deref());
                if let (Some(l), Some(h)) = (low, high) {
                    // An integer bound folds; a real, a time or a real
                    // constant (`2.0..1.0`, `20ns..10ns`) lowers to a
                    // constant to compare, as the testbench does (#572).
                    let number = |text: &str| text.replace('_', "").parse::<f64>().ok();
                    // A unit's value is its number times its scale, so
                    // `1us..500ns` orders as 1e9 fs against 5e8 fs (#617).
                    let scaled = |text: &str, suffix: &str| {
                        Some(number(text)? * crate::syntax::ast::suffix_scale(suffix)? as f64)
                    };
                    let same_unit = match (l, h) {
                        (
                            ast::Expr::SuffixLit {
                                text: a, suffix: x, ..
                            },
                            ast::Expr::SuffixLit {
                                text: b, suffix: y, ..
                            },
                        ) => {
                            let (a, b) = if x.text == y.text {
                                (number(a), number(b))
                            } else {
                                (scaled(a, &x.text), scaled(b, &y.text))
                            };
                            Some(matches!((a, b), (Some(a), Some(b)) if a > b))
                        }
                        _ => None,
                    };
                    let descending = match (
                        self.eval_const(l, &self.cur_env),
                        self.eval_const(h, &self.cur_env),
                    ) {
                        (Some(l), Some(h)) => l > h,
                        _ => same_unit.unwrap_or_else(|| {
                            match (self.lower_scalar_env(l, env), self.lower_scalar_env(h, env)) {
                                (Expr::Real(l), Expr::Real(h)) => l > h,
                                (Expr::Const(l), Expr::Const(h)) => l > h,
                                _ => false,
                            }
                        }),
                    };
                    if descending {
                        std::mem::swap(&mut low, &mut high);
                    }
                }
                let ge = low.map(|bound| {
                    self.pattern_bound_compare(ast::BinOp::Ge, scrutinee, scrut, bound, env, *span)
                });
                let le = high.map(|bound| {
                    self.pattern_bound_compare(ast::BinOp::Le, scrutinee, scrut, bound, env, *span)
                });
                Some(match (ge, le) {
                    (Some(ge), le) => {
                        self.source_and(Some(ge), le.unwrap_or(Expr::Const(1)), *span)
                    }
                    (None, Some(le)) => le,
                    (None, None) => Expr::Const(1),
                })
            }
            // `(p1, p2)`: every position matches its part of the scrutinee —
            // a tuple literal's own element, or `scrutinee.i`. A position
            // that is `_` adds nothing; all of them `_` is a wildcard.
            ast::Pattern::Tuple { elems, span } => {
                let mut all: Option<Expr> = None;
                for (index, position) in elems.iter().enumerate() {
                    let part = match scrutinee {
                        ast::Expr::Tuple { elems: parts, .. } => parts.get(index)?.clone(),
                        whole => {
                            // An empty span, one per position: no typed
                            // expression lives there, so the part is typed by
                            // its own path.
                            let at = (span.start + index as u32).min(span.end);
                            let at = crate::diag::Span::new(span.file, at..at);
                            ast::Expr::Field {
                                base: Box::new(whole.clone()),
                                field: ast::Ident {
                                    text: index.to_string(),
                                    span: at,
                                },
                                span: at,
                            }
                        }
                    };
                    let value = self.lower_scalar_env(&part, env);
                    if let Some(condition) = self.arm_match_cond(position, &part, &value, env) {
                        all = Some(match all {
                            Some(all) => self.source_binary(BinOp::And, &all, &condition, *span),
                            None => condition,
                        });
                    }
                }
                all
            }
            // `A | B`: matches if any alternative matches (their conditions
            // OR-ed; a wildcard alternative makes the whole arm unconditional).
            ast::Pattern::Or { alts, span } => {
                let mut acc: Option<Expr> = None;
                for a in alts {
                    match self.arm_match_cond(a, scrutinee, scrut, env) {
                        None => return None,
                        Some(c) => {
                            acc = Some(match acc {
                                Some(prev) => self.source_binary(BinOp::Or, &prev, &c, *span),
                                None => c,
                            })
                        }
                    }
                }
                acc
            }
            // An integer literal or inclusive range: `scrut == lo`, or
            // `lo <= scrut <= hi`. Reuse ordinary comparison selection so a
            // signed-vector `Ord` implementation, kernel-integer signedness,
            // and real coercion all remain identical to expression syntax.
            ast::Pattern::Range { lo, hi, span } => {
                let (low, high) = if lo <= hi { (*lo, *hi) } else { (*hi, *lo) };
                let compare = |op: ast::BinOp, value: i64| {
                    let magnitude = ast::Expr::Int {
                        text: value.unsigned_abs().to_string(),
                        span: *span,
                    };
                    let rhs = if value < 0 {
                        ast::Expr::Unary {
                            op: ast::UnOp::Neg,
                            rhs: Box::new(magnitude),
                            span: *span,
                        }
                    } else {
                        magnitude
                    };
                    let spelling = crate::syntax::pretty::bin_op(&op);
                    if let Some(derived) = self.inline_cmp(spelling, scrutinee, &rhs, env) {
                        return derived;
                    }
                    self.make_binary(
                        op,
                        scrut.clone(),
                        self.lower_scalar_env(&rhs, env),
                        self.binary_uses_kernel_integer(scrutinee, &rhs),
                        self.declares_kernel_integer(scrutinee),
                        *span,
                    )
                };
                if low == high {
                    Some(compare(ast::BinOp::Eq, low))
                } else {
                    let ge = compare(ast::BinOp::Ge, low);
                    let le = compare(ast::BinOp::Le, high);
                    Some(self.source_and(Some(ge), le, *span))
                }
            }
            // A character literal names a variant of a char-valued enum
            // (`Logic` above all). `Expr::Logic` carries the character and is
            // resolved against the scrutinee's type downstream — exactly what
            // `l == '0'` in expression position already lowers to, so the two
            // spellings cannot disagree.
            // On a `Char`, the literal is its code point: resolved as a
            // `Logic` it read 0 and no arm matched (#257).
            ast::Pattern::CharLit { ch, span }
                if matches!(
                    self.expr_types.get(&ast::expr_span(scrutinee)),
                    Some(crate::types::Ty::Char)
                ) || self.operand_type_name(scrutinee).as_deref() == Some("Char") =>
            {
                Some(self.source_binary(BinOp::Eq, scrut, &Expr::Const(*ch as u64), *span))
            }
            ast::Pattern::CharLit { ch, span } => {
                Some(self.source_binary(BinOp::Eq, scrut, &Expr::Logic(*ch), *span))
            }
            // A wildcard matches anything.
            _ => None,
        }
    }

    /// `scrutinee op bound` for a range pattern: the scrutinee's `Ord`, else
    /// the built-in comparison, as the expression form would.
    fn pattern_bound_compare(
        &self,
        op: ast::BinOp,
        scrutinee: &ast::Expr,
        scrut: &Expr,
        bound: &ast::Expr,
        env: &HashMap<String, Val>,
        span: crate::diag::Span,
    ) -> Expr {
        let spelling = crate::syntax::pretty::bin_op(&op);
        if let Some(derived) = self.inline_cmp(spelling, scrutinee, bound, env) {
            return derived;
        }
        self.make_binary(
            op,
            scrut.clone(),
            self.lower_scalar_env(bound, env),
            self.binary_uses_kernel_integer(scrutinee, bound),
            self.declares_kernel_integer(scrutinee),
            span,
        )
    }

    /// Lower the `else` side of a combinational `if`.
    pub(super) fn lower_combinational_else(&mut self, eb: &ast::ElseBranch, cond: Option<Expr>) {
        match eb {
            ast::ElseBranch::Block(b) => self.lower_combinational_block(b, cond),
            ast::ElseBranch::If(inner) => {
                self.lower_stmt(&ast::Stmt::If(inner.clone()), cond);
            }
        }
    }

    /// Lower the body of an event-controlled block into next-state updates,
    /// accumulating the priority condition through nested `if`/`else`.
    /// `r = 10..25` into a `Range` signal: the struct literal it stands for,
    /// `{ .left = 10, .right = 25 }` (#445), combinational or clocked (#692).
    fn range_struct_value(&self, target: &ast::Expr, value: &ast::Expr) -> Option<ast::Expr> {
        let ast::Expr::Range { lo, hi, span } = value else {
            return None;
        };
        let layout = self
            .folded_elem_path(target)
            .or_else(|| expr_path(target))
            .and_then(|path| self.persisted_layout(&path))?;
        if !matches!(layout.kind, LayoutKind::Struct { .. }) {
            return None;
        }
        let field = |name: &str, value: &ast::Expr| ast::ConnectArg {
            field: Some(ast::Ident {
                text: name.to_string(),
                span: *span,
            }),
            value: Some(value.clone()),
            span: *span,
        };
        Some(ast::Expr::Construct {
            ty: None,
            args: vec![field("left", lo), field("right", hi)],
            spread: None,
            span: *span,
        })
    }

    pub(super) fn lower_event_block(
        &mut self,
        block: &ast::Block,
        cond: Option<Expr>,
        out: &mut Vec<NextUpdate>,
    ) {
        let outer = self.cur_span;
        self.block_scopes.borrow_mut().push(HashMap::new());
        for s in &block.stmts {
            // Same reason as `lower_stmt`: pin the statement being lowered so
            // its next-state updates can name their source line.
            self.cur_span = Some(ast::stmt_span(s));
            // The clocked path unrolls its own `for` (below) rather than going
            // through `lower_stmt`, so the same check has to be made here —
            // under the same unconditioned-only rule, which on this path is
            // what keeps a clocked generate chain's dead `else` unreported.
            if cond.is_none() {
                let mut bad = Vec::new();
                self.collect_stmt_bad_indices(s, &mut bad);
                self.report_bad_indices(bad);
            }
            match s {
                // `sub = arr[2..]` is `sub = arr[2..3]` under a clock too (#353).
                ast::Stmt::Assign {
                    label,
                    target,
                    value,
                    after,
                    span,
                } if self.full_range_slice(value).is_some() => {
                    let full = ast::Block {
                        stmts: vec![ast::Stmt::Assign {
                            label: label.clone(),
                            target: target.clone(),
                            value: self
                                .full_range_slice(value)
                                .unwrap_or_else(|| value.clone()),
                            after: after.clone(),
                            span: *span,
                        }],
                        span: *span,
                    };
                    self.lower_event_block(&full, cond.clone(), out);
                }
                // `mem[i][0..1] = v` under a clock (#320).
                ast::Stmt::Assign {
                    target,
                    value,
                    after: None,
                    span,
                    ..
                } if self.runtime_row_slice_write(target, value, *span).is_some() => {
                    let chain = ast::Block {
                        stmts: self
                            .runtime_row_slice_write(target, value, *span)
                            .into_iter()
                            .collect(),
                        span: *span,
                    };
                    self.lower_event_block(&chain, cond.clone(), out);
                }
                // `rng = 10..25` and `{x, y} = arr` under a clock, as the
                // combinational path writes them (#692, #691).
                ast::Stmt::Assign {
                    target,
                    value,
                    after: None,
                    ..
                } if self.range_struct_value(target, value).is_some() => {
                    let mut statement = s.clone();
                    if let (ast::Stmt::Assign { value: written, .. }, Some(literal)) =
                        (&mut statement, self.range_struct_value(target, value))
                    {
                        *written = literal;
                    }
                    let block = ast::Block {
                        span: ast::stmt_span(s),
                        stmts: vec![statement],
                    };
                    self.lower_event_block(&block, cond.clone(), out);
                }
                ast::Stmt::Assign {
                    target,
                    value,
                    after: None,
                    span,
                    ..
                } if self.concat_from_array(target, value).is_some() => {
                    let elements = ast::Block {
                        stmts: self.concat_from_array(target, value).unwrap_or_default(),
                        span: *span,
                    };
                    self.lower_event_block(&elements, cond.clone(), out);
                }
                ast::Stmt::Assign {
                    target,
                    value,
                    after: None,
                    span,
                    ..
                } if self.array_slice_statements(target, value, *span).is_some() => {
                    let elements = ast::Block {
                        stmts: self
                            .array_slice_statements(target, value, *span)
                            .unwrap_or_default(),
                        span: *span,
                    };
                    self.lower_event_block(&elements, cond.clone(), out);
                }
                ast::Stmt::Assign {
                    target,
                    value,
                    after,
                    span,
                    ..
                } => {
                    if after.is_some() {
                        self.sink.emit(
                            crate::diag::Diagnostic::error(
                                "`after` delays are only allowed in #[test] testbenches (Phase 1)"
                                    .to_string(),
                            )
                            .with_code(crate::diag::codes::TYPE_MISMATCH)
                            .at(*span),
                        );
                    }
                    if let Some(parts) = tuple_literal_parts(target, value) {
                        let block = ast::Block {
                            stmts: parts,
                            span: *span,
                        };
                        self.lower_event_block(&block, cond.clone(), out);
                        continue;
                    }
                    if matches!(target, ast::Expr::Tuple { .. }) {
                        match self.tuple_assign_leaves(target, value, &cond) {
                            // A registered tuple: one next-state update per leaf.
                            Some(leaves) => {
                                out.extend(leaves.into_iter().map(|(sig, expr)| NextUpdate {
                                    span: self.cur_span,
                                    target: sig,
                                    cond: cond.clone(),
                                    expr,
                                    meta: None,
                                    part: Vec::new(),
                                }))
                            }
                            None => self.report_bad_assign_target(target),
                        }
                        continue;
                    }
                    if self.lower_source_index_assign(target, value, cond.clone(), Some(out)) {
                        continue;
                    }
                    if let Some(updates) =
                        self.assign_source_call_place(target, value, &cond, true, out)
                    {
                        out.extend(updates);
                        continue;
                    }
                    if self.assign_block_local(target, value, &cond) {
                        continue;
                    }
                    if let Some(leaves) = self.struct_assign_leaves(target, value) {
                        // A registered bus: one next-state update per leaf.
                        for (sig, expr) in leaves {
                            out.push(NextUpdate {
                                span: self.cur_span,
                                target: sig,
                                cond: cond.clone(),
                                expr,
                                meta: None,
                                part: Vec::new(),
                            });
                        }
                    } else if let Some(leaves) = self.array_assign_leaves(target, value) {
                        // A registered array: one next-state update per element.
                        for (sig, expr) in leaves {
                            out.push(NextUpdate {
                                span: self.cur_span,
                                target: sig,
                                cond: cond.clone(),
                                expr,
                                meta: None,
                                part: Vec::new(),
                            });
                        }
                    } else if let Some(target) = self.target_signal(target) {
                        // A character into an enum or `Char` register, an
                        // integer into a `real` one, as combinationally (#692).
                        let expr = self.coerce_to_target(target, self.lower_expr(value));
                        out.push(NextUpdate {
                            span: self.cur_span,
                            target,
                            cond: cond.clone(),
                            expr,
                            meta: self.bit_string_meta(value),
                            part: Vec::new(),
                        });
                    } else if let Some(ups) = self.dynamic_write(target, value, &cond, true, out) {
                        out.extend(ups);
                    } else if let Some(ups) = self.dynamic_aggregate_write(target, value, &cond) {
                        out.extend(ups);
                    } else if let Some((sig, hi, lo)) = self.slice_target(target) {
                        // Register bit-field update: next(y) holds the other
                        // bits (read-modify-write on the value this block has
                        // produced so far, which is `Current` until something
                        // in it writes the signal).
                        let v = self.lower_packed_part(value, sig);
                        let width = self.out.signals[sig.0 as usize].width;
                        let base = self.slice_write_base(sig, true, out);
                        let expr = self.merge_slice(base, hi, lo, v.clone(), width, *span);
                        let meta = if self.holds_metavalues(sig) {
                            let companion = SignalId(self.driven_companion(sig));
                            let meta_width = self.out.signals[companion.0 as usize].width;
                            self.arm_meta_temps(
                                self.cur_ctx,
                                self.out.signals[sig.0 as usize].declaration_span,
                                cond.clone(),
                            );
                            let meta_base = self.slice_meta_write_base(sig, companion, true, out);
                            let slice_width = hi.saturating_sub(lo) + 1;
                            let meta_value = self.partial_write_meta(value, &v, slice_width, sig);
                            self.flush_meta_temps();
                            Some(self.merge_slice(
                                meta_base,
                                hi * 4 + 3,
                                lo * 4,
                                meta_value,
                                meta_width,
                                *span,
                            ))
                        } else {
                            None
                        };
                        out.push(NextUpdate {
                            span: self.cur_span,
                            target: sig,
                            cond: cond.clone(),
                            expr,
                            meta,
                            part: vec![(hi, lo)],
                        });
                    } else if let ast::Expr::Concat { parts, span: cspan } = target {
                        // `{hi, lo} = w;` in a clocked block: each part takes
                        // its width's slice of the RHS, MSB-first.
                        self.check_concat_target_width(parts, value, *cspan);
                        let v = self.lower_expr(value);
                        let mut off: u32 = parts.iter().map(|p| self.ast_width(p)).sum();
                        for part in parts {
                            let w = self.ast_width(part);
                            let Some(t) = self.target_signal(part) else {
                                self.sink.emit(
                                    crate::diag::Diagnostic::error(
                                        "each part of a concat assignment target must be a signal"
                                            .to_string(),
                                    )
                                    .with_code(crate::diag::codes::INVALID_ASSIGN_TARGET)
                                    .at(ast::expr_span(part)),
                                );
                                continue;
                            };
                            let expr =
                                self.source_slice(&v, off - 1, off - w, ast::expr_span(part));
                            out.push(NextUpdate {
                                span: self.cur_span,
                                target: t,
                                cond: cond.clone(),
                                expr,
                                meta: None,
                                part: Vec::new(),
                            });
                            off -= w;
                        }
                    } else if self.record_unelaborated_instance_use(target) {
                        // As above, suppress the generic assign-target error;
                        // E-P022 identifies the absent concrete child.
                    } else {
                        self.report_bad_assign_target(target);
                    }
                }
                ast::Stmt::If(iff) => {
                    let c = self.lower_expr(&iff.cond);
                    let span = ast::expr_span(&iff.cond);
                    self.lower_event_block(
                        &iff.then,
                        Some(self.source_and(cond.clone(), c.clone(), span)),
                        out,
                    );
                    if let Some(eb) = iff.else_.as_deref() {
                        let neg =
                            Some(self.source_and(cond.clone(), self.source_not(&c, span), span));
                        self.lower_event_else(eb, neg, out);
                    }
                }
                ast::Stmt::Match(m) => {
                    let scrut = if self.is_tuple_scrutinee(&m.scrutinee) {
                        Expr::Const(0)
                    } else {
                        self.lower_expr(&m.scrutinee)
                    };
                    let mut remaining = cond.clone();
                    for arm in &m.arms {
                        let mc = self.arm_match_cond(
                            &arm.pattern,
                            &m.scrutinee,
                            &scrut,
                            &HashMap::new(),
                        );
                        let fire = match &mc {
                            Some(c) => {
                                Some(self.source_and(remaining.clone(), c.clone(), arm.span))
                            }
                            None => remaining.clone(),
                        };
                        self.lower_event_block(&arm.body, fire, out);
                        remaining = match mc {
                            Some(c) => Some(self.source_and(
                                remaining,
                                self.source_not(&c, arm.span),
                                arm.span,
                            )),
                            None => Some(Expr::Const(0)),
                        };
                    }
                }
                // A call in statement position — `a.bump(step)`, or a free
                // `write(bus, v)` — inlines its body under the edge condition,
                // so its assignments become register updates. The
                // combinational walker has always inlined these; the
                // sequential one dropped them, so `if clk.rising() {
                // a.bump(step); }` left the register at its reset value with
                // no diagnostic. The body itself is shared, so a call means
                // the same thing in both positions.
                ast::Stmt::Expr(ast::Expr::Call { callee, args, .. }) => match callee.as_ref() {
                    ast::Expr::Field { base, field, .. } => {
                        self.lower_source_procedure(
                            Some((base, &field.text)),
                            callee,
                            args,
                            cond.clone(),
                            Some(out),
                        );
                    }
                    _ => {
                        self.lower_source_procedure(None, callee, args, cond.clone(), Some(out));
                    }
                },
                // A generate `for` unrolls here exactly as it does in
                // combinational position (spec: a loop unrolls over a static
                // range, "instances *and* per-iteration drivers"). The
                // combinational walker has always done this; the sequential
                // one fell through its catch-all, so every driver a loop
                // wrote inside a clocked block was dropped in silence —
                // `if clk.rising() { for i in 0..2 { v = i; } }` left `v`
                // at its initial value with no diagnostic.
                ast::Stmt::For {
                    var,
                    range: ast::Expr::Range { lo, hi, .. },
                    body,
                    ..
                } => {
                    let (Some(a), Some(b)) = (
                        self.eval_const(lo, &self.cur_env),
                        self.eval_const(hi, &self.cur_env),
                    ) else {
                        let bound = if self.eval_const(lo, &self.cur_env).is_none() {
                            lo
                        } else {
                            hi
                        };
                        self.procedural_loop.set(Some(ast::expr_span(bound)));
                        continue;
                    };
                    let saved = self.cur_env.get(&var.text).copied();
                    for i in loop_range(a, b) {
                        self.cur_env.insert(var.text.clone(), i);
                        let unrolled = ast::Block {
                            stmts: body
                                .stmts
                                .iter()
                                .map(|st| subst_stmt(st, &var.text, i))
                                .collect(),
                            span: body.span,
                        };
                        self.lower_event_block(&unrolled, cond.clone(), out);
                    }
                    match saved {
                        Some(v) => {
                            self.cur_env.insert(var.text.clone(), v);
                        }
                        None => {
                            self.cur_env.remove(&var.text);
                        }
                    }
                }
                ast::Stmt::Let(declaration) => self.declare_block_local(declaration),
                _ => {}
            }
        }
        self.block_scopes.borrow_mut().pop();
        self.cur_span = outer;
    }

    /// Lower the `else` side of an event-controlled `if`.
    pub(super) fn lower_event_else(
        &mut self,
        eb: &ast::ElseBranch,
        cond: Option<Expr>,
        out: &mut Vec<NextUpdate>,
    ) {
        match eb {
            ast::ElseBranch::Block(b) => self.lower_event_block(b, cond, out),
            ast::ElseBranch::If(inner) => {
                let c = self.lower_expr(&inner.cond);
                let span = ast::expr_span(&inner.cond);
                self.lower_event_block(
                    &inner.then,
                    Some(self.source_and(cond.clone(), c.clone(), span)),
                    out,
                );
                if let Some(eb) = inner.else_.as_deref() {
                    self.lower_event_else(
                        eb,
                        Some(self.source_and(cond, self.source_not(&c, span), span)),
                        out,
                    );
                }
            }
        }
    }
}

/// `(x, _) = (a, b)` as one assignment per named position, `_` skipped;
/// `None` unless both sides are tuples of one arity.
pub(super) fn tuple_literal_parts(target: &ast::Expr, value: &ast::Expr) -> Option<Vec<ast::Stmt>> {
    let ast::Expr::Tuple { elems: targets, .. } = target else {
        return None;
    };
    // After tuple lowering the value is a positional construct of the tuple
    // struct; the target stays a tuple.
    let (values, span): (Vec<ast::Expr>, _) = match value {
        ast::Expr::Tuple { elems, span } => (elems.clone(), span),
        // `{ .0 = a, .1 = b }`: positions by their numeric field names.
        ast::Expr::Construct { args, span, .. } => {
            let mut positioned = args
                .iter()
                .enumerate()
                .map(|(order, arg)| {
                    let position = match &arg.field {
                        Some(name) => name.text.parse::<usize>().ok()?,
                        None => order,
                    };
                    Some((position, arg.value.clone()?))
                })
                .collect::<Option<Vec<_>>>()?;
            positioned.sort_by_key(|(position, _)| *position);
            (
                positioned.into_iter().map(|(_, value)| value).collect(),
                span,
            )
        }
        _ => return None,
    };
    if targets.len() != values.len() {
        return None;
    }
    let wildcard = |e: &ast::Expr| matches!(e, ast::Expr::Path(path) if matches!(path.segments.as_slice(), [only] if only.text == "_"));
    Some(
        targets
            .iter()
            .zip(&values)
            .filter(|(target, _)| !wildcard(target))
            .map(|(target, value)| ast::Stmt::Assign {
                label: None,
                target: target.clone(),
                value: value.clone(),
                after: None,
                span: *span,
            })
            .collect(),
    )
}

impl Lowering<'_> {
    /// `target = value` as a chain over the rows of the array a runtime index
    /// selects in, when what is written is a slice of that row (#320).
    fn runtime_row_slice_write(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        span: crate::diag::Span,
    ) -> Option<ast::Stmt> {
        let ast::Expr::Index {
            base: row,
            index: slice,
            ..
        } = target
        else {
            return None;
        };
        if !matches!(
            slice.as_ref(),
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) {
            return None;
        }
        // The first runtime index from the root.
        let mut steps = Vec::new();
        let mut walk = row.as_ref();
        loop {
            match walk {
                ast::Expr::Field { base, .. } => walk = base,
                ast::Expr::Index { base, index, .. } => {
                    steps.push((base.as_ref(), index.as_ref()));
                    walk = base;
                }
                _ => break,
            }
        }
        let (array, index) = steps.into_iter().rev().find(|(_, index)| {
            !matches!(
                index,
                ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
            ) && self.eval_const(index, &self.cur_env).is_none()
        })?;
        let path = self.folded_elem_path(array).or_else(|| expr_path(array))?;
        let labels = self.local_array.get(&path)?.clone();
        crate::ir::lower_helpers::label_chain(target, value, index, &labels, span)
    }
}
