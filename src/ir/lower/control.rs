//! The assignment a connection to a place is lowered as, and the match of a
//! value. A process or a statement of an entity is not lowered here: it is an
//! item of the process lowering (`source_processes`).

use super::*;

impl<'a> Lowering<'a> {
    /// Lower the assignment a connection to a place is, with `cur_span`
    /// pinned to it for the duration so the drivers it pushes carry their
    /// source line.
    pub(super) fn lower_stmt(&mut self, stmt: &ast::Stmt) {
        let outer = self.cur_span.replace(ast::stmt_span(stmt));
        self.lower_stmt_at(stmt);
        self.cur_span = outer;
    }

    /// Lower one assignment. A connection holds always: its drivers have no
    /// guard but the one a run-time index of its place makes.
    pub(super) fn lower_stmt_at(&mut self, stmt: &ast::Stmt) {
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
                return self.lower_stmt_at(&chain);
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
                return self.lower_stmt_at(&full);
            }
        }
        // A constant index outside its range.
        let mut bad = Vec::new();
        self.collect_stmt_bad_indices(stmt, &mut bad);
        self.report_bad_indices(bad);
        match stmt {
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
                    self.lower_stmt_at(&element);
                }
            }
            ast::Stmt::Assign {
                target,
                value,
                span,
                ..
            } => {
                // Strict assignment width: a scalar signal target and a direct
                // signal-reference value must have equal, both-known widths
                // (spec 3.17 — no implicit resize). Arithmetic and conversions
                // are exempt (see `ref_width`), and so are arrays, whose parts
                // have widths of their own; other aggregate targets aren't in
                // `locals`.
                if let Some(tpath) = expr_path(target) {
                    let signal = self.locals.get(&tpath).copied();
                    // An array of vectors or structs is as wide as its fields,
                    // not its type; the type checker matched those.
                    let packed = |id: &SignalId| {
                        self.code_elements.contains_key(&id.0)
                            || self.composite_elements.contains_key(&id.0)
                    };
                    if let Some(tid) = signal.filter(|id| !packed(id)) {
                        let tw = self.out.signals[tid.0 as usize].width;
                        if let Some(sw) = self.ref_width(value) {
                            // Ranged kernel integers are constraints/subtypes
                            // of one numeric type, not packed-vector families.
                            // Their storage widths may differ across a normal
                            // assignment; range checking (static for constants,
                            // runtime for dynamic values) governs validity.
                            // An element of an array of them (`s[k]`) is one too.
                            let integer_to_integer = self.out.signals[tid.0 as usize].integer
                                && (expr_path(value)
                                    .and_then(|path| self.locals.get(&path))
                                    .is_some_and(|id| self.out.signals[id.0 as usize].integer)
                                    || matches!(value, ast::Expr::Index { .. })
                                        && matches!(
                                            self.expr_types.get(&ast::expr_span(value)),
                                            Some(
                                                crate::types::Ty::Integer
                                                    | crate::types::Ty::Natural
                                            )
                                        ));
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
                            cond: None,
                            expr: expression,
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
                    let expr = self.coerce_to_target(target, self.lower_for_signal(value, target));
                    self.hardware.drivers.push(Driver {
                        span: self.cur_span,
                        target,
                        cond: None,
                        expr,
                        ctx: self.cur_ctx,
                        part: Vec::new(),
                    });
                } else if let Some(ups) = self.dynamic_write(target, value) {
                    for u in ups {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: u.target,
                            cond: u.cond,
                            expr: u.expr,
                            ctx: self.cur_ctx,
                            part: u.part,
                        });
                    }
                } else if let Some(ups) = self.dynamic_aggregate_write(target, value) {
                    for u in ups {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: u.target,
                            cond: u.cond,
                            expr: u.expr,
                            ctx: self.cur_ctx,
                            part: u.part,
                        });
                    }
                } else if let Some((sig, merged, bits)) = self.slice_write(target, value, *span) {
                    // Partial write: merged over what this context has already
                    // driven (`y = base; y[3..0] = a;`). A resolved signal's
                    // first write starts from `Z` on the unnamed elements.
                    // `merged` already folds in every driver this context has
                    // for `sig`, so it may *replace* the last one — but only
                    // when that one is unconditional. Otherwise it has to be a
                    // new driver, or a guarded write would be applied
                    // unconditionally.
                    let last = self
                        .hardware
                        .drivers
                        .iter()
                        .rposition(|d| d.target == sig && d.ctx == self.cur_ctx);
                    match last {
                        Some(i) if self.hardware.drivers[i].cond.is_none() => {
                            let last = &mut self.hardware.drivers[i];
                            last.expr = merged;
                            if !last.part.is_empty() {
                                element_writers::add_bits(&mut last.part, bits);
                            }
                        }
                        _ => self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: sig,
                            cond: None,
                            expr: merged,
                            ctx: self.cur_ctx,
                            part: vec![bits],
                        }),
                    }
                } else if let Some(elements) = self.concat_from_array(target, value) {
                    for element in elements {
                        self.lower_stmt_at(&element);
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
                            cond: None,
                            expr,
                            ctx: self.cur_ctx,
                            part: Vec::new(),
                        });
                        off -= w;
                    }
                } else {
                    self.report_bad_assign_target(target);
                }
            }
            // Only a connection's assignment is lowered here: a process or a
            // statement of an entity is an item of the process lowering.
            _ => {}
        }
    }

    /// Record the signals an untaken generate-`if` branch names, and every
    /// leaf of them, as unbuilt.
    pub(super) fn mark_unbuilt(&mut self, block: &ast::Block) {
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
                    .operand_type(scrutinee)
                    .and_then(|family| self.family_element(family))
                    .and_then(|element| self.find_method(element, "matches", None))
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
                    use crate::types::consteval::RangeOrder;
                    let owner = self
                        .expr_types
                        .get(&ast::expr_span(scrutinee))
                        .and_then(|ty| match ty {
                            crate::types::Ty::Named(owner, _)
                                if self.resolved.kind_of(*owner)
                                    == Some(crate::resolve::DefKind::Enum) =>
                            {
                                Some(*owner)
                            }
                            _ => None,
                        });
                    match eval_range_order_fns(l, h, &self.cur_env, &self.free_fns, owner) {
                        Some(RangeOrder::Forward) => {}
                        Some(RangeOrder::Reversed) => std::mem::swap(&mut low, &mut high),
                        Some(RangeOrder::Unordered) => return Some(Expr::Const(0)),
                        None => {
                            // Bounds that are not scalar constants still use
                            // their source order, including partial orders.
                            let interval = |lower, upper| {
                                let above = self.pattern_bound_compare(
                                    ast::BinOp::Ge,
                                    scrutinee,
                                    scrut,
                                    lower,
                                    env,
                                    *span,
                                );
                                let below = self.pattern_bound_compare(
                                    ast::BinOp::Le,
                                    scrutinee,
                                    scrut,
                                    upper,
                                    env,
                                    *span,
                                );
                                self.source_binary(BinOp::And, &above, &below, *span)
                            };
                            let left = self.lower_scalar_env(l, env);
                            let right = self.lower_scalar_env(h, env);
                            let forward =
                                self.pattern_bound_compare(ast::BinOp::Le, l, &left, h, env, *span);
                            let reversed = self.pattern_bound_compare(
                                ast::BinOp::Le,
                                h,
                                &right,
                                l,
                                env,
                                *span,
                            );
                            let forward =
                                self.source_binary(BinOp::And, &forward, &interval(l, h), *span);
                            let reversed =
                                self.source_binary(BinOp::And, &reversed, &interval(h, l), *span);
                            return Some(self.source_binary(BinOp::Or, &forward, &reversed, *span));
                        }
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
                            let at = crate::diag::Span {
                                start: at,
                                end: at,
                                ..*span
                            };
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
                ) || self.is_kernel(self.operand_type(scrutinee), "Char") =>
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
