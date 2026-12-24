//! Expression, operator, conversion, call, and attribute lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// Lower an expression into IR.
    pub(super) fn lower_expr(&self, e: &ast::Expr) -> Expr {
        if let Some(projected) = self.newtype_index_projection(e) {
            return self.lower_expr(&projected);
        }
        // `Config<100>::f()` binds the impl's value parameters, which the
        // general call path below inlines without (#492).
        if let Some(value) = self.generic_qualified_call(e, &HashMap::new()) {
            return value;
        }
        if let Some(Val::Scalar(value)) = self.converted_value(e, &HashMap::new()) {
            return value;
        }
        if let Some(value) = self.computed_bit(e) {
            return value;
        }
        if let Some(value) = self.packed_array_value(e, &HashMap::new()) {
            return value;
        }
        if let Some(value) = self.promoted_operand(e, &HashMap::new()) {
            return value;
        }
        if let Some(Val::Scalar(value)) = self.source_call_value(e, &HashMap::new()) {
            return value;
        }
        match e {
            ast::Expr::Call {
                callee,
                args,
                qualifier,
                ..
            } => {
                if let Some(value) = qualifier.as_deref().and_then(|qualifier| {
                    self.lower_qualified_call(qualifier, callee, args, &HashMap::new())
                }) {
                    return value;
                }
                // `T()` — the nullary constructor — resolves to the type's
                // default before any free-fn/conversion lookup (scalar context).
                if let Some(Val::Scalar(v)) = self.lower_new(callee, args) {
                    return v;
                }
                self.lower_conversion(callee, args, &HashMap::new())
                    .or_else(
                        || match self.lower_free_call(callee, args, &HashMap::new()) {
                            Some(Val::Scalar(v)) => Some(v),
                            _ => None,
                        },
                    )
                    .or_else(
                        || match self.lower_method_call(callee, args, &HashMap::new()) {
                            Some(Val::Scalar(v)) => Some(v),
                            _ => None,
                        },
                    )
                    .or_else(|| match self.lower_from(callee, args, &HashMap::new()) {
                        Some(Val::Scalar(v)) => Some(v),
                        _ => None,
                    })
                    .unwrap_or(Expr::Unknown)
            }
            // `if c { a } else { b }` is a mux: lower to a select.
            ast::Expr::IfExpr {
                cond, then, els, ..
            } => {
                let condition = self.lower_expr(cond);
                let then_value = self.lower_expr(then);
                let else_value = self.lower_expr(els);
                let mut arena = self.source_values.borrow_mut();
                let condition = arena.append(&condition, ast::expr_span(cond), None);
                let then_value = arena.append(&then_value, ast::expr_span(then), None);
                let else_value = arena.append(&else_value, ast::expr_span(els), None);
                let condition = arena.reference(condition);
                let then_value = arena.reference(then_value);
                let else_value = arena.reference(else_value);
                arena.select(&condition, &then_value, &else_value, ast::expr_span(e))
            }
            // A match-expression is a first-match `Select` chain over the arms.
            ast::Expr::Match {
                scrutinee, arms, ..
            } => self.lower_match_expr(scrutinee, arms),
            // A decimal point makes it a `real` literal (`1.5`).
            ast::Expr::Int { text, .. } if text.contains('.') => {
                Expr::Real(text.replace('_', "").parse().unwrap_or(0.0))
            }
            ast::Expr::Int { text, .. } => integer_const(text).unwrap_or(Expr::Const(0)),
            // A suffix with an `impl Suffix` fn inlines it (scalar results
            // only here; struct results flow through `lower_val_env`).
            // Otherwise `1ns` / `10MHz` scale by the fixed fs/Hz table.
            ast::Expr::SuffixLit { text, suffix, .. } => match self.inline_suffix(e) {
                Some(Val::Scalar(v)) => v,
                Some(Val::Fields(_)) => Expr::Unknown,
                None => Expr::Const(
                    parse_int(text)
                        .map(|v| {
                            v.saturating_mul(ast::suffix_scale(&suffix.text).unwrap_or(1) as u64)
                        })
                        .unwrap_or(0),
                ),
            },
            // Every word: a literal past 64 bits keeps its top half. A plain
            // string in value position is a vector's elements (`out = "1X10"`);
            // char/enum arrays are filled element-wise before reaching here.
            ast::Expr::BitStrLit { .. } | ast::Expr::StrLit { .. } => {
                let value = self
                    .bit_string_words(e)
                    .map_or_else(Vec::new, |words| words.0);
                self.literal_with_metavalues(e, words_const(value))
            }
            ast::Expr::CharLit { ch, .. } => Expr::Logic(*ch),
            ast::Expr::Path(path) => {
                let leaf = path
                    .segments
                    .last()
                    .map(|name| name.text.as_str())
                    .unwrap_or("");
                if path.segments.len() == 1 {
                    if let Some(Val::Scalar(value)) = self.block_local_value(e) {
                        return value;
                    }
                    if let Some(id) = self.locals.get(leaf) {
                        return Expr::Current(*id);
                    }
                }
                // Module constants use their resolved qualified identity;
                // implementation constants and parameters retain a local leaf
                // key. This lookup intentionally precedes enum variants so
                // `a::VALUE` is not mistaken for `Enum::Variant`.
                if let Some(owner) = self.free_fns.constant_owner(path) {
                    if let Some(value) = self.const_values.get(&(owner, String::new())) {
                        return value.clone();
                    }
                    if let Some(v) = self.free_fns.constant_word(owner, "") {
                        return Expr::Const(v as u64);
                    }
                } else if let Some(&v) = self.cur_env.get(leaf).filter(|_| path.segments.len() == 1)
                {
                    // A parameter of an enum is bound to its number.
                    let code = self.parameter_enum(leaf).and_then(|owner| {
                        let code = Val::Scalar(Expr::Const(self.code_of(owner, v as u64)?));
                        let layout = self.named_source_layout((owner, None), path.span)?;
                        match self.bind_value_layout(code, layout, path.span) {
                            Val::Scalar(code) => Some(code),
                            Val::Fields(_) => None,
                        }
                    });
                    return code.unwrap_or(Expr::Const(v as u64));
                }
                if path.segments.len() >= 2 {
                    return self
                        .enum_variant_path(path)
                        .map(Expr::Const)
                        .unwrap_or(Expr::Unknown);
                }
                // A generic parameter of the entity being lowered has no
                // value when that entity is analysed on its own rather than
                // through an instantiation — `check` roots every
                // uninstantiated entity so library code is analysed too. That
                // is parametric, not unknown, and the same parameter in *type*
                // position (`unsigned<N>`) has always been tolerated this way;
                // only the value position reported the author's own parameter
                // as an undeclared name.
                let parametric = self
                    .lower_stack
                    .last()
                    .and_then(|entity| self.free_fns.entity(*entity))
                    .is_some_and(|decl| decl.params.params.iter().any(|q| q.name.text == leaf));
                if parametric {
                    self.parametric_unknown.set(true);
                } else {
                    // Nothing declares this name. Every signal, constant and
                    // in-scope parameter is known here, so record it rather
                    // than lowering to a silent `Unknown` that `check` called
                    // ok.
                    self.unresolved_names
                        .borrow_mut()
                        .push((leaf.to_string(), path.span));
                }
                Expr::Unknown
            }
            // An element of a constant lookup table (`TAB[2]`, `TAB[addr]`).
            // A signal array has had both forms since dynamic indexing landed;
            // a `const` array had neither, because constants are stored one
            // scalar per name. Both lowered to `Unknown` and were reported as
            // a driver index with no name attached.
            ast::Expr::Index { base, index, .. } if self.const_array_for(base).is_some() => {
                let table = self.const_array_for(base).unwrap();
                // An index is a label, from the table's `'left` in its
                // direction: `ROM[1]` of `[1..4]` is the first value (#619).
                if let Some(i) = self.eval_const(index, &HashMap::new()) {
                    return table
                        .get(i)
                        .cloned()
                        // Out of range reads 0, as a dynamic index does.
                        .unwrap_or(Expr::Const(0));
                }
                // A runtime index selects between the elements, the same mux
                // chain `lower_dynamic_read` builds over a signal array.
                let labels: Vec<i64> = table.labelled().map(|(label, _)| label).collect();
                // Past a few elements, one lookup in a table of them.
                if let Some(value) = self.const_array_lookup(base, table, index, &labels) {
                    return value;
                }
                let idx = self
                    .checked_runtime_index(index, &labels)
                    .unwrap_or_else(|| self.lower_expr(index));
                let mut acc = Expr::Const(0);
                for (label, value) in table.labelled().rev() {
                    let span = ast::expr_span(e);
                    let at = Expr::Const(label as u64);
                    let condition = self.source_binary(BinOp::Eq, &idx, &at, span);
                    acc = self.source_select(&condition, value, &acc, span);
                }
                acc
            }
            // An element of an array of vectors or structs, from its field,
            // and an element or a part of that.
            ast::Expr::Index { base, index, .. } if self.composite_index(base, index) => {
                let layout = self.source_operand_layout(base, &HashMap::new());
                let value = self.lower_expr(base);
                let access = layout.and_then(|layout| {
                    self.source_packed_access(value, &layout, index, &HashMap::new())
                });
                match access {
                    Some(Val::Scalar(value)) => value,
                    _ => Expr::Unknown,
                }
            }
            // A bit slice `base[a..b]` (constant bounds, possibly a named
            // range constant). Direction follows the written order: `7..4`
            // (descending) extracts MSB-first — the natural bit order —
            // while `4..7` (ascending) extracts with the bit order reversed.
            ast::Expr::Index { base, index, .. }
                if self.storage_slice_bounds(base, index).is_some() =>
            {
                let part = self.storage_slice_bounds(base, index).unwrap();
                let lowered = self.lower_expr(base);
                self.packed_elements(&lowered, part, ast::expr_span(e))
            }
            // A struct-field (`s.data`) or constant array-element (`a[2]`) access
            // resolves to its flattened signal; a *dynamic* array index
            // (`mem[addr]`) becomes a mux tree over the element signals.
            ast::Expr::Field { .. } | ast::Expr::Index { .. } => {
                if let Some(Val::Scalar(value)) = self.source_constant_access(e, &HashMap::new()) {
                    return value;
                }
                if let Some(Val::Scalar(value)) = self.block_local_value(e) {
                    return value;
                }
                if let Some(Val::Scalar(value)) = self.source_composite_access(e, &HashMap::new()) {
                    return value;
                }
                if let Some(Val::Scalar(value)) = self.computed_field(e, &HashMap::new()) {
                    return value;
                }
                // `p'old.valid` / `xs'old[0]`: a struct or array is stored as
                // leaf signals, so there is no one signal to take the previous
                // value of. The attribute belongs on the leaf, and
                // `p.valid'old` means the same thing (spec 3.9 writes the
                // first form).
                if let Some(sunk) = sunk_sysattr(e) {
                    return self.lower_expr(&sunk);
                }
                if let Some(id) = expr_path(e).and_then(|p| self.locals.get(&p).copied()) {
                    return Expr::Current(id);
                }
                // An index the parameters fold (`acc[C - 1]` in `G<C>`) is
                // that element, as a write to it is. Read as a run-time index,
                // it muxed every element, and a generate chain through such
                // reads became a combinational loop that never settled.
                if let Some(id) = self
                    .folded_elem_path(e)
                    .and_then(|path| self.locals.get(&path).copied())
                {
                    return Expr::Current(id);
                }
                // A struct constant's field (`K.a`). It has no signal — a
                // constant is a value, not storage — so the dotted path is
                // looked up in the constant table the same way a plain `N`
                // is, one entry per field.
                if let Some(value) = self
                    .free_fns
                    .constant_member(e)
                    .and_then(|member| self.const_values.get(&member))
                {
                    return value.clone();
                }
                // A constant index into an array literal (`[3, 4][0]`). This is
                // what an array-literal argument becomes once the parameter is
                // substituted, and it is a value with no storage behind it, so
                // there is no signal to find — the element is simply picked.
                if let ast::Expr::Index { base, index, .. } = e {
                    if let ast::Expr::Array { elems, .. } = base.as_ref() {
                        if let Some(element) = self
                            .eval_const(index, &self.cur_env)
                            .and_then(|i| usize::try_from(i).ok())
                            .and_then(|i| elems.get(i))
                        {
                            return self.lower_expr(element);
                        }
                    }
                }
                if let Some(v) = self.lower_block_dynamic_access(e) {
                    return v;
                }
                if let Some(v) = self.lower_dynamic_access(e) {
                    return v;
                }
                if let Some(v) = self.lower_const_table_access(e) {
                    return v;
                }
                if let ast::Expr::Index { base, index, .. } = e {
                    if let Some(v) = self.lower_custom_index(base, index) {
                        return v;
                    }
                }
                if self.is_unresolved_instance_array_reference(e) {
                    return Expr::Unknown;
                }
                // Analysed without its parameters, a generic entity's arrays
                // have no length yet: that is not a missing hardware form.
                if self.has_unbound_parameters() {
                    self.parametric_unknown.set(true);
                    return Expr::Unknown;
                }
                // No signal, no mux tree, no `Index` impl. Record the shape
                // while the source is still in hand: from the IR this was an
                // anonymous `Unknown`, and the reader was told only which
                // signal's driver contained one.
                self.unsupported_exprs
                    .borrow_mut()
                    .push((crate::syntax::pretty::expr_string(e), ast::expr_span(e)));
                Expr::Unknown
            }
            ast::Expr::SysAttr { base, attr, .. } => self
                .eval_const(e, &self.cur_env)
                .map(|value| self.source_index_label(value, ast::expr_span(e)))
                .unwrap_or_else(|| self.lower_sysattr(base, &attr.text)),
            ast::Expr::Unary { op, rhs, .. } => {
                // `flip x` inlines its `UnaryOperator<"flip", _>` impl.
                if let ast::UnOp::Custom { symbol, .. } = op {
                    if let Some(Val::Scalar(v)) = self.inline_unary(symbol, rhs, &HashMap::new()) {
                        return v;
                    }
                    self.unsupported_exprs
                        .borrow_mut()
                        .push((crate::syntax::pretty::expr_string(e), ast::expr_span(e)));
                    return Expr::Unknown;
                }
                // `-x` on a type with a `Neg` impl inlines it.
                if *op == ast::UnOp::Neg {
                    if let Some(Val::Scalar(v)) = self.inline_unary("-", rhs, &HashMap::new()) {
                        return v;
                    }
                }
                // `not` on an enum-typed operand inlines its impl (`impl
                // "not" for Logic`), like binary operators.
                if *op == ast::UnOp::Not {
                    if let Some(Val::Scalar(v)) = self.inline_unary("not", rhs, &HashMap::new()) {
                        return v;
                    }
                    // "Boolean per bit": `not` on a vector-valued signal
                    // reference (name, field, element, slice) inverts every
                    // bit — lower to `x xor mask` so the engines need no
                    // width knowledge. A 1-bit operand keeps the boolean
                    // form (same 0<->1 either way), as do compound
                    // expressions (`not (a == b)`) and enum-typed signals
                    // (their `not` is the impl above, or undefined).
                    let is_vector_ref = match rhs.as_ref() {
                        // A slice is always a bit vector.
                        ast::Expr::Index { base, index, .. }
                            if self.slice_bounds(base, index).is_some() =>
                        {
                            true
                        }
                        ast::Expr::Path(_) | ast::Expr::Field { .. } | ast::Expr::Index { .. } => {
                            expr_path(rhs)
                                .and_then(|p| self.locals.get(&p))
                                .map(|&id| self.out.signals[id.0 as usize].enum_type.is_none())
                                .unwrap_or(false)
                        }
                        _ => false,
                    };
                    let _ = is_vector_ref;
                    if let Some(v) = self.vector_not(rhs, |e| self.lower_expr(e)) {
                        return v;
                    }
                }
                self.make_unary(op.clone(), self.lower_expr(rhs), ast::expr_span(e))
            }
            ast::Expr::Binary { op, lhs, rhs, .. } => {
                // An operator on an enum/struct-typed operand inlines its
                // operator-trait impl body (spec 3.25); `==`/`!=` stay
                // built-in discriminant comparison unless an `Eq` impl takes them.
                // `real` with another number: both as `real` (the numeric
                // ladder's top), the other converted by its `From` impl.
                if let Some((l, r)) = self.promoted_real_operands(lhs, rhs, &HashMap::new()) {
                    let built = self.make_binary(op.clone(), l, r, false, false, ast::expr_span(e));
                    return built;
                }
                let op_str = crate::syntax::pretty::bin_op(op);
                if let Some(compared) = self.array_comparison(op, lhs, rhs, &HashMap::new()) {
                    return compared;
                }
                // Every route to a comparison is marked, because they all owe
                // the same answer: an operator impl, an `Eq`/`Ord` method,
                // and the built-in below.
                if !matches!(op_str, "==" | "!=") {
                    if let Some(Val::Scalar(inlined)) =
                        self.inline_op(op, lhs, rhs, &HashMap::new())
                    {
                        return self.mark_vector_compare(op, lhs, rhs, inlined, &HashMap::new());
                    }
                }
                if let Some(derived) = self.inline_cmp(op_str, lhs, rhs, &HashMap::new()) {
                    return self.mark_vector_compare(op, lhs, rhs, derived, &HashMap::new());
                }
                let (mut l, mut r) = (self.lower_expr(lhs), self.lower_expr(rhs));
                // A character literal's identity comes from its counterpart's
                // type (`c == 'x'` with c: Char reads 'x' as Unicode).
                if let Some(v) = self.typed_literal(lhs, rhs) {
                    l = v;
                }
                if let Some(v) = self.typed_literal(rhs, lhs) {
                    r = v;
                }
                let built = self.make_binary(
                    op.clone(),
                    l,
                    r,
                    self.binary_uses_kernel_integer(lhs, rhs),
                    self.declares_kernel_integer(lhs) || self.declares_kernel_integer(rhs),
                    ast::expr_span(e),
                );
                self.mark_vector_compare(op, lhs, rhs, built, &HashMap::new())
            }
            // `{a, b, c}`: fold into `(((0 << w_a) or a) << w_b) or b ...`.
            // First part is the MSBs.
            //
            // `or` rather than `+`: the parts do not overlap, so the two agree
            // bit for bit, but the metavalue companion reads a `+` as
            // arithmetic and poisons the whole result. Joining two fields is
            // not arithmetic, and `"X100" & "1101"` should keep its `'X'` in
            // place rather than turn eight elements unknown.
            ast::Expr::Concat { parts, .. } => {
                self.lower_concat_env(parts, &HashMap::new(), ast::expr_span(e))
            }
            _ => Expr::Unknown,
        }
    }

    pub(super) fn lower_concat_env(
        &self,
        parts: &[ast::Expr],
        env: &HashMap<String, Val>,
        span: crate::diag::Span,
    ) -> Expr {
        let mut acc = Expr::Const(0);
        for part in parts {
            let w = self.concat_part_width(part);
            let value = self.lower_scalar_env(part, env);
            // A `Logic` part joins as its value bit; the rest of its code is
            // the element's companion.
            let value = if let Some(element) = self.logic_scalar(part) {
                let bit = self.logic_value_bit(element, &value, ast::expr_span(part));
                let mut arena = self.source_values.borrow_mut();
                let id = arena.append(&bit, ast::expr_span(part), None);
                let explicit = source_values::ExplicitMeta {
                    elements: 1,
                    meta: value,
                };
                arena.set_explicit_meta(id, explicit);
                arena.reference(id)
            } else {
                let mut arena = self.source_values.borrow_mut();
                let id = arena.append(&value, ast::expr_span(part), None);
                arena.reference(id)
            };
            acc = self.join_elements(&acc, &value, w, span);
        }
        acc
    }

    /// The bit width of a source expression, for sizing concatenations. A nested
    /// concat sums its parts; a slice is its span; a signal/field/element is its
    /// declared width; a literal is its minimal width.
    /// The width of a *direct width-bearing reference* on the RHS of an
    /// assignment — a signal name, struct field, constant array element, bit
    /// slice, or concatenation — for the strict assignment-width check. Returns
    /// `None` for everything else (arithmetic, literals, conversions, muxes,
    /// calls): those are exempt because operator results are not auto-widened
    /// (overflow wraps at the operand width; a different width is an explicit
    /// `resize`), so only signal-to-signal width equality is enforced.
    /// A concat assignment target has an exact width (the sum of its parts),
    /// so the source must match it — the same strict rule scalar targets
    /// follow (spec 3.17). Without this the lowering just slices whatever it
    /// is given: an 8-bit `{y, z}` fed 4 bits silently zero-filled `y`.
    pub(super) fn check_concat_target_width(
        &mut self,
        parts: &[ast::Expr],
        value: &ast::Expr,
        span: crate::diag::Span,
    ) {
        // Parts of an array of codes are codes too.
        let codes = (self.source_operand_layout(value, &HashMap::new()))
            .is_some_and(|layout| layout.is_packed_array() && layout.field() > 1);
        let width = |part: &ast::Expr| match codes {
            true => self.ast_width(part),
            false => self.concat_part_width(part),
        };
        let want: u32 = parts.iter().map(width).sum();
        let Some(have) = self.ref_width(value) else {
            return;
        };
        if want > 0 && have > 0 && want != have {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "width mismatch: this concatenation target is {want} bits but the \
                     assigned value is {have} bits"
                ))
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(span)
                .help(
                    "widths must match; use a conversion (`unsigned<N>(x)` / \
                     `resize(x, N)`) to change width",
                ),
            );
        }
    }

    /// The width of the value an expression refers to, when it names storage.
    pub(super) fn ref_width(&self, e: &ast::Expr) -> Option<u32> {
        if let Some(ty) = self.block_local_type(e) {
            return Some(self.block_local_width(&ty));
        }
        // Indexing is precisely where syntax-only lowering cannot distinguish
        // a nominal array family from its scalar element. Literal and match types are
        // intentionally contextual, so their best-effort Stage-4 default
        // (`integer`) must not override the assignment target's width here.
        if matches!(e, ast::Expr::Index { .. }) {
            if let Some(width) = self
                .expr_types
                .get(&ast::expr_span(e))
                .and_then(crate::types::Ty::bit_width)
            {
                return Some(width);
            }
        }
        match e {
            ast::Expr::Path(_) | ast::Expr::Field { .. } => {
                let id = *self.locals.get(&expr_path(e)?)?;
                // An array that converts here (`u = v`) gives a value of the
                // target's type, not its own codes.
                let converts = self.conversions.contains_key(&ast::expr_span(e));
                (!converts || !self.code_elements.contains_key(&id.0))
                    .then(|| self.out.signals[id.0 as usize].width)
            }
            ast::Expr::Index { base, index, .. } if self.slice_bounds(base, index).is_some() => {
                let (a, b) = self.slice_bounds(base, index)?;
                // A single element of a `Logic`-vector *is* a `Logic` — its
                // width is the element's (a 4-bit disc), not one value bit — so
                // `s: Logic = v[i]` matches, and a metavalue reconstructs.
                // A range is a vector at any width: `v[0..0]` is one bit (#199).
                let signal = expr_path(base).and_then(|path| self.locals.get(&path).copied());
                // An element of an array of vectors is as wide as its vector,
                // not its field; a part of one is an array.
                if let Some(id) = signal.filter(|&id| self.signal_composite(id).is_some()) {
                    let ranged = matches!(
                        index.as_ref(),
                        ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                    );
                    return (a == b && !ranged)
                        .then(|| self.composite_vector_bits(id))
                        .flatten();
                }
                let field = signal.map_or(1, |signal| self.signal_field(signal));
                if a == b
                    && field == 1
                    && !matches!(
                        index.as_ref(),
                        ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                    )
                    && signal.is_some_and(|id| self.out.signals[id.0 as usize].width > 1)
                {
                    // The element enum's own width: a plain enum packed by a
                    // synthesized encoding (`State`, 2 bits) is narrower
                    // than `Logic`'s 4 (#561).
                    let element = signal
                        .and_then(|id| {
                            let path = &self.out.signals[id.0 as usize].path;
                            self.element_owner(self.out.source_layouts.get(path)?)
                        })
                        .and_then(|owner| self.free_fns.enum_width(owner));
                    return Some(element.unwrap_or(crate::ir::storage::CODE_BITS));
                }
                Some((a.max(b) - a.min(b) + 1) as u32 * field)
            }
            ast::Expr::Index { .. } => {
                // A constant element index (`v[2]`) reads its element signal.
                let p = expr_path(e)?;
                self.locals
                    .get(&p)
                    .map(|&id| self.out.signals[id.0 as usize].width)
            }
            ast::Expr::Concat { parts, .. } => {
                Some(parts.iter().map(|p| self.concat_part_width(p)).sum())
            }
            _ => None,
        }
    }

    /// The width to bind for an operand of an inlined impl. A bare integer
    /// literal has no width of its own — `2` is two bits, and its top bit is
    /// set — so `rhs'length` made every positive literal look negative:
    /// `s / 2` took signed division's both-operands-negative branch and
    /// returned |s| / |2| with the sign dropped, 28 where -28 was meant. A
    /// literal operand is as wide as the value it is used with, the same rule
    /// its *family* already follows.
    pub(super) fn literal_aware_width(&self, e: &ast::Expr, other: u32) -> u32 {
        // Any constant expression, not just a bare literal: `0 - 2` is two
        // bits by its operands' own reckoning, so a negative literal divisor
        // failed the sign test the same way a positive one passed it.
        if other > 0 && self.eval_const(e, &self.cur_env).is_some() {
            return other;
        }
        self.ast_width(e)
    }

    /// The width an expression produces, from its operands and context.
    pub(super) fn ast_width(&self, e: &ast::Expr) -> u32 {
        if let Some(crate::types::Ty::Array { len, .. }) = self.promotion_of(e) {
            return *len;
        }
        let layout = if matches!(e, ast::Expr::Field { .. }) {
            self.source_operand_layout(e, &HashMap::new())
        } else {
            self.source_call_layout(e)
        };
        if let Some(width) = layout
            .and_then(|layout| layout.bit_width())
            .and_then(|width| u32::try_from(width).ok())
        {
            return width;
        }
        if let Some(ty) = self.block_local_type(e) {
            return self.block_local_width(&ty);
        }
        // A bound parameter carries the caller's width, recorded at the
        // inline; without it a nested inline sees no width at all.
        if let Some(p) = expr_path(e) {
            if let Some(&w) = self.param_widths.borrow().get(&p) {
                return w;
            }
        }
        match e {
            ast::Expr::IfExpr { then, .. } => self.ast_width(then),
            ast::Expr::Match { arms, .. } => arms
                .iter()
                .filter_map(|a| a.value_expr())
                .map(|v| self.ast_width(v))
                .max()
                .unwrap_or(1),
            // `not x` is as wide as `x`. Without this the fallback gave 1, so
            // `sext(not s)` bound `x'length` to 1 and returned 0 where the
            // testbench — which does look through the unary — said 55.
            ast::Expr::Unary { rhs, .. } => self.ast_width(rhs),
            // Arithmetic and shifts are as wide as their operands. Without
            // this the fallback below gave 1, so `sext(s + 0)` bound
            // `x'length` to 1 and tested bit 0 for the sign: -56 came back
            // as 200, while `sext(s)` — the same value, named — was right.
            ast::Expr::Binary { op, lhs, rhs, .. } if op.keeps_operand_family() => {
                self.ast_width(lhs).max(self.ast_width(rhs))
            }
            // A custom operator is as wide as the checker typed it: a nested
            // `(b xnor 123) nand c` complemented within one bit, not eight.
            ast::Expr::Binary {
                op: ast::BinOp::Custom { .. },
                lhs,
                rhs,
                span,
            } => match self.expr_types.get(span) {
                Some(crate::types::Ty::Array {
                    len,
                    family: Some(_),
                    ..
                }) if *len > 0 => *len,
                _ => self.ast_width(lhs).max(self.ast_width(rhs)),
            },
            // A conversion is as wide as its target (64 for kernel integer).
            // A generic call is as wide as the argument its result takes.
            ast::Expr::Call { callee, args, .. }
                if self.generic_return_argument(callee, args).is_some() =>
            {
                self.ast_width(self.generic_return_argument(callee, args).unwrap())
            }
            ast::Expr::Call { callee, args, .. } => match callee.as_ref() {
                ast::Expr::Index { base, index, .. } if self.family_of_expr(base).is_some() => {
                    // A width (`unsigned<8>`) or a range (`sfixed[3..-4]`).
                    match index.as_ref() {
                        ast::Expr::Range { lo, hi, .. } => self
                            .eval_const(lo, &self.cur_env)
                            .zip(self.eval_const(hi, &self.cur_env))
                            .map(|(lo, hi)| (lo.abs_diff(hi) + 1) as u32)
                            .unwrap_or(64),
                        _ => self
                            .eval_const(index, &self.cur_env)
                            .map(|w| w as u32)
                            .unwrap_or(64),
                    }
                }
                // `unsigned(v)`: a packed family without a width keeps its
                // argument's.
                ast::Expr::Path(p) if args.len() == 1 && self.family_of_path(p).is_some() => {
                    self.ast_width(&args[0])
                }
                ast::Expr::Path(p) if p.segments.len() == 1 && p.segments[0].text == "resize" => {
                    args.get(1)
                        .and_then(|n| self.eval_const(n, &self.cur_env))
                        .map(|w| w as u32)
                        .unwrap_or(64)
                }
                // A method is as wide as its declared return type, or, when
                // that is unsized (`fn rem(self, m: signed) -> signed`), as
                // its receiver: the result keeps the receiver's format.
                ast::Expr::Field { base, field, .. } => {
                    let declared = self
                        .operand_type(base)
                        .and_then(|ty| self.find_method(ty, &field.text, None))
                        .and_then(|f| f.ret.as_ref())
                        .map(|ret| self.declared_width(ret));
                    match declared {
                        Some(0) => self.ast_width(base),
                        Some(width) => width,
                        None => 64,
                    }
                }
                // An ordinary call is as wide as its declared return type. The
                // 64 below is the kernel-integer default; taking it for a
                // `signed<8>` result made a nested inline read `self'length`
                // as 64 and test bit 63 for the sign.
                _ => self
                    .free_fns
                    .get(callee)
                    .and_then(|f| f.ret.as_ref())
                    .map(|ret| self.declared_width(ret))
                    .filter(|w| *w > 0)
                    .unwrap_or(64),
            },
            ast::Expr::Concat { parts, .. } => {
                parts.iter().map(|p| self.concat_part_width(p)).sum()
            }
            ast::Expr::Index { base, index, .. } if self.slice_bounds(base, index).is_some() => {
                let (a, b) = self.slice_bounds(base, index).unwrap();
                let layout = self.source_operand_layout(base, &HashMap::new());
                (a.max(b) - a.min(b) + 1) as u32 * layout.map_or(1, |layout| layout.field())
            }
            ast::Expr::Int { text, .. } => {
                (u64::BITS - parse_int(text).unwrap_or(0).leading_zeros()).max(1)
            }
            // `x'old` is as wide as `x`.
            ast::Expr::SysAttr { base, attr, .. } if attr.text == "old" => self.ast_width(base),
            // A bit-string literal has an explicit digit-count width.
            ast::Expr::BitStrLit { base, digits, .. } => (crate::syntax::radix_digits(digits)
                .count() as u32
                * crate::syntax::bits_per_digit(*base))
            .max(1),
            // A signal reference (name, struct field, constant array element),
            // or a part of an element of an array of structs in one signal.
            _ => expr_path(e)
                .and_then(|p| self.locals.get(&p))
                .map(|&id| self.out.signals[id.0 as usize].width)
                .or_else(|| self.composite_part_width(e))
                .unwrap_or(1),
        }
    }

    /// `a == b` and `a != b` on arrays (`[Logic; 3..0]` is one signal per
    /// element in hardware): element by element, identity on each element as
    /// VHDL's predefined `=` on `std_logic_vector`. A string literal beside an
    /// enum-element array is its symbols (`a == "10XZ"`).
    pub(super) fn array_comparison(
        &self,
        op: &ast::BinOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        if !matches!(op, ast::BinOp::Eq | ast::BinOp::Ne) {
            return None;
        }
        // Elements that share a register compare as it does.
        let codes = |expression: &ast::Expr| {
            (self.source_operand_layout(expression, env))
                .filter(|layout| layout.is_packed_array() && layout.field() > 1)
        };
        let (left, right) = (codes(lhs), codes(rhs));
        if let Some(layout) = left.as_ref().or(right.as_ref()) {
            let operand = |expression, own: &Option<SourceLayout>| {
                self.lower_element(expression, env, own.as_ref().unwrap_or(layout))
            };
            let op = lower_binop(op.clone())?;
            let span = ast::expr_span(lhs).to(ast::expr_span(rhs));
            let (left, right) = (operand(lhs, &left), operand(rhs, &right));
            return Some(self.source_binary(op, &left, &right, span));
        }
        // An array literal (`s == [3, 2]`) has the shape of what it is
        // compared with, each element of its type.
        let array = |expression: &ast::Expr, other: &ast::Expr| {
            let literal = matches!(expression, ast::Expr::Array { .. });
            let layout = match literal {
                true => self.source_operand_layout(other, env)?,
                false => self.source_operand_layout(expression, env)?,
            };
            let LayoutKind::Array {
                range: Some(range),
                element,
            } = &layout.kind
            else {
                return None;
            };
            let value = match literal {
                true => self.lower_shaped_source(expression, env, &layout),
                false => self.lower_val_env(expression, env),
            };
            let Val::Fields(fields) = value else {
                return None;
            };
            // Composite elements (`M[0][1]`, `P[0].x`) compare leaf by leaf;
            // both operands have the checked type's leaves, so name order
            // pairs them (#283).
            if matches!(
                element.kind,
                LayoutKind::Array { .. } | LayoutKind::Struct { .. }
            ) {
                let mut leaves = fields;
                leaves.sort_by(|a, b| a.0.cmp(&b.0));
                return Some((leaves.into_iter().map(|(_, value)| value).collect(), false));
            }
            let fields = fields.into_iter().collect::<HashMap<_, _>>();
            let elements = loop_range(range.left, range.right)
                .into_iter()
                .map(|label| fields.get(&format!("[{label}]")).cloned())
                .collect::<Option<Vec<_>>>()?;
            let symbols = matches!(
                element.kind,
                LayoutKind::Scalar {
                    domain: crate::ir::ScalarDomain::Enum(_),
                    ..
                }
            );
            Some((elements, symbols))
        };
        let literal = |expression: &ast::Expr| match expression {
            ast::Expr::StrLit { text, .. } => {
                Some(text.chars().map(Expr::Logic).collect::<Vec<_>>())
            }
            _ => None,
        };
        let (left, right) = match (literal(lhs), literal(rhs)) {
            (None, None) => (array(lhs, rhs)?.0, array(rhs, lhs)?.0),
            (None, Some(right)) => {
                let (left, symbols) = array(lhs, rhs)?;
                symbols.then_some((left, right))?
            }
            (Some(left), None) => {
                let (right, symbols) = array(rhs, lhs)?;
                symbols.then_some((left, right))?
            }
            (Some(_), Some(_)) => return None,
        };
        if left.len() != right.len() {
            return None;
        }
        let span = ast::expr_span(lhs).to(ast::expr_span(rhs));
        let (element, join) = match op {
            ast::BinOp::Eq => (BinOp::Eq, BinOp::And),
            _ => (BinOp::Ne, BinOp::Or),
        };
        left.iter()
            .zip(&right)
            .map(|(left, right)| self.source_binary(element, left, right, span))
            .reduce(|all, next| self.source_binary(join, &all, &next, span))
    }

    /// Inline an operator impl's body at the call site, since hardware has no
    /// calls: the body becomes nested selects.
    pub(super) fn inline_op(
        &self,
        op: &ast::BinOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        // An operator's body reads its operands as kernel words, so a kernel
        // operator in it is the kernel's. A custom one has no such meaning and
        // is found by their checked types (#625).
        let family = |operand: &ast::Expr| match op {
            ast::BinOp::Custom { .. } => self
                .operand_type(operand)
                .or_else(|| self.checked_family(operand)),
            _ => self.operand_type(operand),
        };
        let rhs_family = family(rhs);
        // A literal on the left takes the right operand's family: `102 / c`
        // with `c: signed<8>` divided as unsigned kernel words.
        let family = match (lhs, family(lhs), rhs_family) {
            (ast::Expr::Int { .. }, Some(left), Some(right))
                if self.is_kernel(Some(left), "integer")
                    && self.family_element(right).is_some() =>
            {
                right
            }
            (_, left, _) => left?,
        };
        let function = self.source_binary_operator(
            crate::syntax::pretty::bin_op(op),
            family,
            rhs_family,
            ast::expr_span(lhs).to(ast::expr_span(rhs)),
        )?;
        let instance = self.hardware_impl_instance(function, lhs, std::slice::from_ref(rhs));
        let written = self.inline_written_parameters(
            function,
            instance.as_ref(),
            lhs,
            std::slice::from_ref(rhs),
        );
        let function = instance.as_ref().unwrap_or(function);
        let width = if matches!(lhs, ast::Expr::Int { .. }) {
            self.ast_width(rhs)
        } else {
            self.ast_width(lhs)
        };
        let inlined = self.inline_source_operator(
            function,
            ast::expr_span(lhs).to(ast::expr_span(rhs)),
            self.source_operator_operand(lhs, env, width),
            Some(self.source_operator_operand(rhs, env, self.literal_aware_width(rhs, width))),
            written,
        )?;
        // An operator returning its own type returns it at the operand's
        // width, as a call returns its declared type in the testbench. A raw
        // kernel product is twice as wide (fixed-point bodies need those
        // bits), so `(c * d) / b` divided the unwrapped product.
        let own = self.free_fns.returns_owner(function, family.0);
        let result_width = function
            .ret
            .as_ref()
            .and_then(|ty| self.source_layout(ty, &self.cur_env).bit_width())
            .and_then(|width| u32::try_from(width).ok())
            .unwrap_or(width);
        // Real-backed values already have the declared width and must retain their domain.
        let real_backed = struct_derives_kernel(family.0, "real", &self.free_fns);
        match inlined {
            Val::Scalar(value) if own && result_width > 1 && !real_backed => {
                Some(Val::Scalar(self.source_slice(
                    &value,
                    result_width - 1,
                    0,
                    ast::expr_span(lhs).to(ast::expr_span(rhs)),
                )))
            }
            other => Some(other),
        }
    }

    /// The declared index range of an operand, when it has one: a local or
    /// signal declared `ufixed<8, 4>`, a parameter bound to such an operand,
    /// or an operator expression, whose result keeps its left operand's
    /// format (`(a + b) * c` reads `a`'s range).
    pub(super) fn operand_range(
        &self,
        e: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<(i64, i64)> {
        if let Some(crate::types::Ty::Array { len, low, .. }) = self.promotion_of(e) {
            return Some((low + i64::from(*len) - 1, *low));
        }
        if let ast::Expr::Binary {
            op: ast::BinOp::Custom { symbol, .. },
            lhs,
            rhs,
            ..
        } = e
        {
            // An operator's declared result owns its labels, not its operands.
            if let Some(range) = self
                .source_operand_layout(e, env)
                .and_then(|layout| layout.index_range())
                .map(|range| (range.left, range.right))
                .or_else(|| self.custom_operator_range(symbol, lhs, rhs))
            {
                return Some(range);
            }
        }
        match e {
            ast::Expr::Path(_) => {
                let path = expr_path(e)?;
                let bound = |attr: &str| {
                    let Val::Scalar(value) = env.get(&format!("{path}::{attr}"))? else {
                        return None;
                    };
                    let node = match value {
                        Expr::Canonical { value, .. } => self.source_node(*value),
                        value => value.clone(),
                    };
                    match node {
                        Expr::Const(value) => Some(value as i64),
                        Expr::Unary { op: UnOp::Neg, rhs } => match rhs.as_ref() {
                            Expr::Const(value) => i64::try_from(-i128::from(*value)).ok(),
                            _ => None,
                        },
                        Expr::Binary {
                            op: BinOp::SSub,
                            lhs,
                            rhs,
                        } if matches!(lhs.as_ref(), Expr::Const(0)) => match rhs.as_ref() {
                            Expr::Const(value) => i64::try_from(-i128::from(*value)).ok(),
                            _ => None,
                        },
                        _ => None,
                    }
                };
                if let (Some(left), Some(right)) = (bound("left"), bound("right")) {
                    return Some((left, right));
                }
                self.block_local_binding(e)
                    .and_then(|binding| self.declared_range(&binding.ty, &self.cur_env))
                    .or_else(|| self.persisted_range(&path))
            }
            ast::Expr::Field { .. } => self
                .source_operand_layout(e, env)
                .and_then(|layout| layout.index_range())
                .map(|range| (range.left, range.right)),
            // A literal operand has no range: `2 * a` is `a`'s format.
            ast::Expr::Binary { lhs, rhs, .. } => self
                .operand_range(lhs, env)
                .or_else(|| self.operand_range(rhs, env)),
            ast::Expr::Unary { rhs, .. } => self.operand_range(rhs, env),
            // Both branches have the checked type: `(if c { a } else { b }) * x`
            // read no `self'low` in the fixed-point body.
            ast::Expr::IfExpr { then, els, .. } => self
                .operand_range(then, env)
                .or_else(|| self.operand_range(els, env)),
            ast::Expr::Match { arms, .. } => arms
                .iter()
                .filter_map(|arm| arm.value_expr())
                .find_map(|value| self.operand_range(value, env)),
            ast::Expr::Index { index, .. } => match index.as_ref() {
                ast::Expr::Range { lo, hi, .. } => Some((
                    self.eval_const(lo, &self.cur_env)?,
                    self.eval_const(hi, &self.cur_env)?,
                )),
                _ => None,
            },
            // A constructor builds its written format: `sfixed[7..-8](x)`,
            // the expansion of `sfixed<16, 8>(x)`.
            // A width-only one (`unsigned<8>(x)`) is `7..0` (#853), and a
            // bare family (`unsigned(v)`) keeps its argument's range.
            ast::Expr::Call { callee, args, .. } => match callee.as_ref() {
                ast::Expr::Index { index, .. } => match index.as_ref() {
                    ast::Expr::Range { lo, hi, .. } => Some((
                        self.eval_const(lo, &self.cur_env)?,
                        self.eval_const(hi, &self.cur_env)?,
                    )),
                    width => Some((self.eval_const(width, &self.cur_env)? - 1, 0)),
                },
                ast::Expr::Path(path)
                    if args.len() == 1
                        && path.segments.len() == 1
                        && self.family_of_path(path).is_some() =>
                {
                    self.operand_range(&args[0], env)
                }
                _ => None,
            },
            _ => self
                .source_operand_layout(e, env)
                .and_then(|layout| layout.index_range())
                .map(|range| (range.left, range.right)),
        }
    }

    /// The range a custom operator's impl declares for its result, through
    /// aliases; `None` when it writes none (`-> unsigned`, `-> Self`).
    fn custom_operator_range(
        &self,
        symbol: &str,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
    ) -> Option<(i64, i64)> {
        let function = self.source_binary_operator(
            symbol,
            self.operand_type(lhs)?,
            self.operand_type(rhs),
            ast::expr_span(lhs).to(ast::expr_span(rhs)),
        )?;
        self.declared_range(self.resolve_alias(function.ret.as_ref()?), &self.cur_env)
    }

    /// Bind `name'left`/`'right`/`'high`/`'low` for an inlined body, beside
    /// the `name'length` its callers already bind, so a library body can read
    /// its operand's declared range (`self'low` in `std::fixed`).
    pub(super) fn bind_range_attrs(
        &self,
        fenv: &mut HashMap<String, Val>,
        name: &str,
        operand: &ast::Expr,
        env: &HashMap<String, Val>,
    ) {
        let Some((left, right)) = self.operand_range(operand, env) else {
            return;
        };
        self.bind_format_attrs(fenv, name, left, right, ast::expr_span(operand));
    }

    /// The written (left, right) constant bounds of a slice index: a range
    /// expression with const-evaluable bounds, or a named range constant.
    pub(super) fn slice_bounds(&self, base: &ast::Expr, index: &ast::Expr) -> Option<(i64, i64)> {
        let path = expr_path(base)?;
        let local = || matches!(self.block_local_value(base), Some(Val::Scalar(_)));
        let declared = self
            .block_local_type(base)
            .and_then(|ty| self.declared_range(&ty, &self.cur_env))
            .or_else(|| self.persisted_range(&path))?;
        match index {
            ast::Expr::PartialRange { lo, hi, .. } => {
                let (left, right) = declared;
                Some((
                    match lo {
                        Some(lo) => self.eval_const(lo, &self.cur_env)?,
                        None => left,
                    },
                    match hi {
                        Some(hi) => self.eval_const(hi, &self.cur_env)?,
                        None => right,
                    },
                ))
            }
            // A single constant index is the one-bit slice `w[n..n]`, but only
            // on a packed vector — which is one signal. An array's elements are
            // signals of their own and `a[2]` resolves through those, so the
            // base having its own entry in `locals` is what tells them apart.
            _ => match self.eval_index(index, &self.cur_env)? {
                EvaluatedIndex::Range(left, right) => Some((left, right)),
                EvaluatedIndex::Scalar(n) if self.locals.contains_key(&path) || local() => {
                    Some((n, n))
                }
                EvaluatedIndex::Scalar(_) => None,
            },
        }
    }

    /// Map a vector's declared index labels onto its zero-based positions.
    /// The right label is the lowest and the left the highest, whichever way the range
    /// runs: `unsigned<15..8>` stores label 8 in bit 0, `unsigned<0..7>`
    /// label 7 (VHDL; #853).
    pub(super) fn packed_positions(&self, path: &str) -> Option<Vec<(i64, u32)>> {
        if matches!(
            self.persisted_layout(path).map(|layout| &layout.kind),
            Some(LayoutKind::Array { .. })
        ) {
            return None;
        }
        let (left, right) = self.persisted_range(path)?;
        let low = left.min(right);
        let high = left.max(right);
        let signal = *self.locals.get(path)?;
        let count = self.out.signals[signal.0 as usize].width / self.signal_field(signal);
        let span = i128::from(high) - i128::from(low) + 1;
        if span != i128::from(count) {
            return None;
        }
        let range = crate::ir::LayoutRange { left, right };
        (low..=high)
            .map(|logical| {
                range
                    .bit_position(logical)
                    .map(|physical| (logical, physical))
            })
            .collect()
    }

    /// The `(index, offset)` positions of a packed type's elements.
    pub(super) fn block_packed_positions(&self, ty: &ast::Type) -> Option<Vec<(i64, u32)>> {
        let (left, right) = self.declared_range(ty, &self.cur_env)?;
        let low = left.min(right);
        let high = left.max(right);
        let count = self.block_local_width(ty) / self.source_layout(ty, &self.cur_env).field();
        let span = i128::from(high) - i128::from(low) + 1;
        if span != i128::from(count) {
            return None;
        }
        let range = crate::ir::LayoutRange { left, right };
        (low..=high)
            .map(|logical| {
                range
                    .bit_position(logical)
                    .map(|physical| (logical, physical))
            })
            .collect()
    }

    /// Constant source bounds translated from declared labels to packed
    /// storage positions. Arrays are excluded because their elements are
    /// separate signals rather than bits of one scalar.
    /// A runtime bit of a computed packed value (`(a + b)[i]`, `f()[i]`):
    /// the value shifted down to the bit, as a signal's runtime bit is
    /// (#316). A named vector reads through its own signal instead.
    pub(super) fn computed_bit(&self, e: &ast::Expr) -> Option<Expr> {
        let ast::Expr::Index { base, index, .. } = e else {
            return None;
        };
        if expr_path(base).is_some() {
            return None;
        }
        if let Some(element) = self.computed_element(base, index) {
            return Some(element);
        }
        if matches!(
            index.as_ref(),
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) || self.eval_const(index, &self.cur_env).is_some()
        {
            return None;
        }
        let Some(crate::types::Ty::Array {
            family: Some(_),
            len,
            low,
            ..
        }) = self.expr_types.get(&ast::expr_span(base))
        else {
            return None;
        };
        let labels: Vec<i64> = (0..i64::from(*len)).map(|offset| low + offset).collect();
        let span = ast::expr_span(index);
        let checked = self.checked_runtime_index_with_bounds(
            index,
            &labels,
            low + i64::from(*len) - 1,
            *low,
        )?;
        let position = self.source_binary(
            BinOp::Sub,
            &checked,
            &self.source_index_label(*low, span),
            span,
        );
        let position = self.bind_source_scalar(position, span, crate::types::Ty::Integer);
        let value = self.lower_expr(base);
        let shifted = self.source_binary(BinOp::Shr, &value, &position, span);
        Some(self.source_slice(&shifted, 0, 0, span))
    }

    /// An element or a slice of a computed array of codes (`f()[i]`).
    fn computed_element(&self, base: &ast::Expr, index: &ast::Expr) -> Option<Expr> {
        let env = HashMap::new();
        let layout = (self.source_operand_layout(base, &env))
            .filter(|layout| layout.is_packed_array() && layout.field() > 1)?;
        let value = self.lower_element(base, &env, &layout);
        match self.source_packed_access(value, &layout, index, &env)? {
            Val::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub(super) fn storage_slice_bounds(
        &self,
        base: &ast::Expr,
        index: &ast::Expr,
    ) -> Option<ElementSpan> {
        let mut field = 1;
        let path = self.folded_elem_path(base).or_else(|| expr_path(base));
        let named = path.and_then(|path| {
            // An unpacked array's elements are signals of their own, not
            // bits of one: `arr[0..1]` is no bit slice (#314).
            let unpacked = |layout: &SourceLayout| {
                matches!(
                    layout.kind,
                    LayoutKind::Array { .. } | LayoutKind::Struct { .. }
                )
            };
            let local = self.block_local_type(base);
            let layout = local.map(|ty| self.source_layout(&ty, &self.cur_env));
            let layout = layout.as_ref().or_else(|| self.persisted_layout(&path));
            if layout.is_some_and(unpacked) {
                return None;
            }
            let range = layout
                .and_then(SourceLayout::index_range)
                .map(|range| (range.left, range.right))
                .or_else(|| self.persisted_range(&path))?;
            field = layout.map_or(1, SourceLayout::field);
            Some((self.slice_bounds(base, index)?, range))
        });
        let ((a, b), (left, right)) = if let Some(named) = named {
            named
        } else {
            // A computed packed value has no declaration path from which to
            // recover labels. Its result uses the array family's canonical
            // zero-based storage labels, so an explicit/partial slice can still
            // select it (`(a + b)[3..0]`) instead of lowering to `Unknown`.
            // A constant or a field of one has its declared labels
            // (`Word<0..3>` ascends), which `source_constant_access` reads
            // it at.
            if self.free_fns.constant_member(base).is_some() {
                return None;
            }
            if !matches!(
                self.expr_types.get(&ast::expr_span(base)),
                Some(crate::types::Ty::Array {
                    family: Some(_),
                    ..
                })
            ) {
                return None;
            }
            let width = self.ast_width(base);
            if width == 0 {
                return None;
            }
            let declared = (i64::from(width - 1), 0);
            let bounds = match index {
                ast::Expr::Range { lo, hi, .. } => (
                    self.eval_const(lo, &self.cur_env)?,
                    self.eval_const(hi, &self.cur_env)?,
                ),
                ast::Expr::PartialRange { lo, hi, .. } => (
                    match lo.as_deref() {
                        Some(lo) => self.eval_const(lo, &self.cur_env)?,
                        None => declared.0,
                    },
                    match hi.as_deref() {
                        Some(hi) => self.eval_const(hi, &self.cur_env)?,
                        None => declared.1,
                    },
                ),
                ast::Expr::Path(_) => {
                    let value = self.eval_const(index, &self.cur_env)?;
                    (value, value)
                }
                _ => {
                    let value = self.eval_const(index, &self.cur_env)?;
                    (value, value)
                }
            };
            (bounds, declared)
        };
        let low = left.min(right);
        let high = left.max(right);
        if a < low || a > high || b < low || b > high {
            return None;
        }
        let range = crate::ir::LayoutRange { left, right };
        Some(ElementSpan {
            left: range.bit_position(a)?,
            right: range.bit_position(b)?,
            field,
        })
    }

    /// Preserve the backing array's shape for an index contract that
    /// directly forwards to the newtype's sole positional field.
    /// For example, `m[r][c]` can lower as `m.0[r][c]` for a newtype over
    /// `[[T; C]; R]` whose index body returns `self.0[index]`.
    pub(super) fn newtype_index_projection(&self, expression: &ast::Expr) -> Option<ast::Expr> {
        let ast::Expr::Index { base, index, span } = expression else {
            return None;
        };
        let projected = if let Some(projected) = self.newtype_index_projection(base) {
            // A row of a matrix can be indexed directly; a nested nominal
            // element still has its own contract to dispatch.
            if !matches!(
                self.expr_types.get(&ast::expr_span(base)),
                Some(crate::types::Ty::Array { .. })
            ) {
                return None;
            }
            projected
        } else {
            if matches!(base.as_ref(), ast::Expr::Field { field, .. } if field.text == "0") {
                return None;
            }
            let owner = self.operand_type(base)?;
            let declaration = self.structure_of(owner)?;
            let [field] = declaration.fields.as_slice() else {
                return None;
            };
            if field.name.text != "0"
                || !matches!(self.resolve_alias(&field.ty), ast::Type::Indexed { .. })
            {
                return None;
            }
            let input = self.operand_type(&self.index_argument(index)?);
            let function = self
                .free_fns
                .select_binary_operator(
                    "[]",
                    owner,
                    input.map(|input| self.operand_input(input)).as_ref(),
                )?
                .function;
            let parameter = function
                .params
                .iter()
                .find(|parameter| !parameter.is_self)?
                .name
                .as_ref()?;
            let parameter = self.resolved.declared(parameter.span)?;
            let [ast::Stmt::Return {
                value:
                    Some(ast::Expr::Index {
                        base: receiver,
                        index: argument,
                        ..
                    }),
                ..
            }] = function.body.as_ref()?.stmts.as_slice()
            else {
                return None;
            };
            let ast::Expr::Field {
                base: receiver,
                field: position,
                ..
            } = receiver.as_ref()
            else {
                return None;
            };
            if position.text != field.name.text
                || !matches!(receiver.as_ref(), ast::Expr::Path(path)
                    if matches!(path.segments.as_slice(), [name] if name.text == "self"))
                || !matches!(argument.as_ref(), ast::Expr::Path(path)
                    if self.resolved.resolved(path.span) == Some(parameter))
            {
                return None;
            }
            let at = ast::expr_span(base);
            ast::Expr::Field {
                base: base.clone(),
                field: ast::Ident {
                    text: field.name.text.clone(),
                    span: at,
                },
                span: at,
            }
        };
        Some(ast::Expr::Index {
            base: Box::new(projected),
            index: index.clone(),
            span: *span,
        })
    }

    /// Lower indexing through a type's own index contract rather than the
    /// built-in array form.
    pub(super) fn lower_custom_index(&self, base: &ast::Expr, index: &ast::Expr) -> Option<Expr> {
        let arg = self.index_argument(index)?;
        let span = ast::expr_span(index);
        let callee = ast::Expr::Field {
            base: Box::new(base.clone()),
            field: ast::Ident {
                text: "index".to_string(),
                span,
            },
            span,
        };
        match self.lower_method_call(&callee, &[arg], &HashMap::new())? {
            Val::Scalar(value) => Some(value),
            Val::Fields(_) => None,
        }
    }

    /// The argument a custom index passes to its contract.
    pub(super) fn index_argument(&self, index: &ast::Expr) -> Option<ast::Expr> {
        source_index_argument(index, self.resolved)
    }

    pub(super) fn alias_target(
        &self,
        path: &ast::Path,
    ) -> Option<(crate::resolve::DefId, &'a ast::Type)> {
        let owner = self
            .resolved
            .resolved(path.span)
            .or_else(|| self.resolved.declared(path.span))?;
        Some((owner, self.free_fns.declarations().alias_target(owner)?))
    }

    /// Resolve an exact `use` alias chain without looping on malformed
    /// cyclic declarations (which resolution diagnoses separately).
    pub(super) fn resolve_alias<'t>(&'t self, ty: &'t ast::Type) -> &'t ast::Type {
        let mut ty = ty;
        let mut seen = std::collections::HashSet::new();
        loop {
            let ast::Type::Path(path) = ty else {
                return ty;
            };
            let Some((owner, alias)) = self.alias_target(path) else {
                return ty;
            };
            if !seen.insert(owner) {
                return ty;
            };
            ty = alias;
        }
    }

    /// Whether a type resolves to the kernel builtin `expected` after alias
    /// expansion, by the declaration its head names: a user type spelled
    /// like the kernel is not it.
    pub(super) fn type_resolves_to(&self, ty: &ast::Type, expected: &str) -> bool {
        let Some(kernel) = self.resolved.builtin(expected) else {
            return false;
        };
        let mut ty = ty;
        let mut seen = std::collections::HashSet::new();
        loop {
            if self.free_fns.type_head_id(ty) == Some(kernel) {
                return true;
            }
            let ast::Type::Path(path) = ty else {
                return false;
            };
            let Some((owner, alias)) = self.alias_target(path) else {
                return false;
            };
            if !seen.insert(owner) {
                return false;
            };
            ty = alias;
        }
    }
    /// Bind `name'left`, `'right`, `'high` and `'low` for an index range.
    pub(super) fn bind_format_attrs(
        &self,
        fenv: &mut HashMap<String, Val>,
        name: &str,
        left: i64,
        right: i64,
        span: crate::diag::Span,
    ) {
        for (attr, value) in [
            ("left", left),
            ("right", right),
            ("high", left.max(right)),
            ("low", left.min(right)),
        ] {
            fenv.insert(
                format!("{name}::{attr}"),
                Val::Scalar(if value < 0 {
                    self.source_values.borrow_mut().unary(
                        ProcessUnaryOp::Neg,
                        &Expr::Const(value.unsigned_abs()),
                        span,
                    )
                } else {
                    Expr::Const(value as u64)
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowering_alias_queries_borrow_original_targets_and_keep_c_scalar_roles() {
        use std::fmt::Write as _;
        let mut provider =
            "module std::c_types; pub type Native = real; attr lang for Native = \"c_float\";"
                .to_string();
        for index in 0..96 {
            let target = if index == 0 {
                "Native".to_string()
            } else {
                format!("Link{}", index - 1)
            };
            writeln!(provider, "pub type Link{index} = {target};").unwrap();
        }
        let mut sources = [
            provider.as_str(),
            "module left; pub type Payload = std::c_types::Link95; pub type Chain = Payload;",
            "module right; pub type Payload = integer; pub type Chain = Payload;",
            "module client; use Imported = left::Chain;
             fn probe(a: Imported, b: right::Chain) {}",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(
                        crate::diag::FileId(index as u32),
                        source,
                        &mut sink,
                    )
                })
                .collect();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let alias = |module_name: &str, alias_name: &str| {
                modules
                    .iter()
                    .find(|module| {
                        module
                            .path
                            .segments
                            .iter()
                            .map(|part| part.text.as_str())
                            .collect::<Vec<_>>()
                            .join("::")
                            == module_name
                    })
                    .unwrap()
                    .items
                    .iter()
                    .find_map(|item| match item {
                        ast::Item::Using(using) => match &using.kind {
                            ast::UsingKind::Alias { name, ty, .. } if name.text == alias_name => {
                                Some((resolved.declared(name.span).unwrap(), ty))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .unwrap()
            };
            let function = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| match item {
                    ast::Item::Fn(function) => Some(function),
                    _ => None,
                })
                .unwrap();
            let mut lowering = Lowering::new(&mut sink, &resolved);
            lowering.collect(&modules);
            let (owner, target) = alias("left", "Chain");
            assert!(std::ptr::eq(
                lowering
                    .free_fns
                    .declarations()
                    .alias_target(owner)
                    .unwrap(),
                target
            ));
            let declaration_span = resolved.def(owner).unwrap().span.unwrap();
            let declaration_path = ast::Path {
                segments: vec![ast::Ident {
                    text: "Chain".into(),
                    span: declaration_span,
                }],
                span: declaration_span,
            };
            let (actual, borrowed) = lowering.alias_target(&declaration_path).unwrap();
            assert_eq!(actual, owner);
            assert!(std::ptr::eq(borrowed, target));
            assert!(lowering
                .free_fns
                .declarations()
                .alias_target(resolved.builtin("integer").unwrap())
                .is_none());
            for (parameter, module_name, terminal_module, terminal_name, scalar, width) in [
                (
                    &function.params[0],
                    "left",
                    "std::c_types",
                    "Native",
                    "real",
                    64,
                ),
                (
                    &function.params[1],
                    "right",
                    "right",
                    "Payload",
                    "integer",
                    64,
                ),
            ] {
                let ty = parameter.ty.as_ref().unwrap();
                let ast::Type::Path(path) = ty else {
                    panic!("source alias path")
                };
                let (actual, borrowed) = lowering.alias_target(path).unwrap();
                let (owner, target) = alias(module_name, "Chain");
                assert_eq!(actual, owner);
                assert!(std::ptr::eq(borrowed, target));
                assert!(std::ptr::eq(
                    lowering.resolve_alias(ty),
                    alias(terminal_module, terminal_name).1
                ));
                assert!(lowering.type_resolves_to(ty, scalar));
                assert!(!lowering
                    .type_resolves_to(ty, if scalar == "real" { "integer" } else { "real" }));
                let layout = lowering.source_layout(ty, &HashMap::new());
                assert_eq!(layout.packed_width(), Some(width));
                let LayoutKind::Scalar {
                    domain, nominal, ..
                } = &layout.kind
                else {
                    panic!("scalar alias layout");
                };
                assert_eq!(
                    domain,
                    if scalar == "real" {
                        &ScalarDomain::Real
                    } else {
                        &ScalarDomain::Integer
                    }
                );
                assert_eq!(
                    nominal.as_deref(),
                    (scalar == "real").then_some("std::ffi::c_float")
                );
                assert_eq!(
                    crate::ir::CScalar::of(ty, &resolved, |path| {
                        lowering.alias_target(path).map(|(_, target)| target)
                    }),
                    (scalar == "real").then_some(crate::ir::CScalar::Float)
                );
            }
            sources.reverse();
        }
    }

    #[test]
    fn lowering_alias_cycles_recover_without_hiding_unrelated_source_types() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module cycles; type A = B; type B = A; type Good = integer;
             fn probe(cycle: A, healthy: Good) {}",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering.collect(&modules);
        let function = modules[0]
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Fn(function) => Some(function),
                _ => None,
            })
            .unwrap();
        let cycle = function.params[0].ty.as_ref().unwrap();
        let recovered = lowering.resolve_alias(cycle);
        let ast::Type::Path(path) = recovered else {
            panic!("cycle recovery")
        };
        assert!(lowering.alias_target(path).is_some());
        assert!(!lowering.type_resolves_to(cycle, "integer"));
        assert_eq!(
            crate::ir::CScalar::of(cycle, &resolved, |path| lowering
                .alias_target(path)
                .map(|(_, target)| target)),
            None
        );
        assert!(lowering.type_resolves_to(function.params[1].ty.as_ref().unwrap(), "integer"));
        assert!(lowering
            .free_fns
            .declarations()
            .alias_cycle(cycle)
            .is_some());
    }
}
