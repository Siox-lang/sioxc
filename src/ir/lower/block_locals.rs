//! Generated-statement diagnostics and process-local value lowering.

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

    /// Lower a top-level (combinational-context) statement. `cond` accumulates
    /// the enclosing combinational conditions.
    pub(super) fn lower_combinational_block(&mut self, block: &ast::Block, cond: Option<Expr>) {
        self.block_scopes.borrow_mut().push(HashMap::new());
        for statement in &block.stmts {
            self.lower_stmt(statement, cond.clone());
        }
        self.block_scopes.borrow_mut().pop();
    }

    /// Find the innermost block-local binding addressed by a source path.
    /// The suffix is empty for the whole value and is a flattened field name
    /// (`inner.valid`) for a struct leaf.
    pub(super) fn block_local_path(
        &self,
        expression: &ast::Expr,
    ) -> Option<(usize, String, String)> {
        let path = self
            .folded_elem_path(expression)
            .or_else(|| expr_path(expression))?;
        let scopes = self.block_scopes.borrow();
        for (scope_index, scope) in scopes
            .iter()
            .enumerate()
            .skip(self.source_call_block_base())
            .rev()
        {
            for name in scope.keys() {
                let suffix = if path == *name {
                    ""
                } else if let Some(rest) = path.strip_prefix(name) {
                    if rest.starts_with('.') || rest.starts_with('[') {
                        rest
                    } else {
                        continue;
                    }
                } else {
                    continue;
                };
                return Some((
                    scope_index,
                    name.clone(),
                    suffix.strip_prefix('.').unwrap_or(suffix).to_string(),
                ));
            }
        }
        None
    }

    /// The block-local binding an expression names, if it is one.
    pub(super) fn block_local_binding(&self, expression: &ast::Expr) -> Option<BlockLocal> {
        let (scope, name, _) = self.block_local_path(expression)?;
        self.block_scopes.borrow().get(scope)?.get(&name).cloned()
    }

    /// Find a block local by name, returning its scope depth so inner scopes
    /// shadow outer ones.
    pub(super) fn block_local_named(&self, name: &str) -> Option<(usize, BlockLocal)> {
        self.block_scopes
            .borrow()
            .iter()
            .enumerate()
            .skip(self.source_call_block_base())
            .rev()
            .find_map(|(scope, bindings)| {
                bindings.get(name).cloned().map(|binding| (scope, binding))
            })
    }

    /// The declared type at a local path. Aggregate roots retain their own
    /// type while a selected struct field or array element carries the leaf's
    /// type for width attributes and operator dispatch.
    pub(super) fn block_local_type(&self, expression: &ast::Expr) -> Option<ast::Type> {
        match expression {
            ast::Expr::Path(_) => self
                .block_local_binding(expression)
                .map(|binding| binding.ty),
            ast::Expr::Field { base, field, .. } => {
                let base_type = self.block_local_type(base)?;
                self.struct_fields(&base_type)?
                    .into_iter()
                    .find(|(name, _)| *name == field.text)
                    .map(|(_, ty)| ty)
            }
            ast::Expr::Index { base, .. } => {
                let base_type = self.block_local_type(base)?;
                array_of(
                    &base_type,
                    &self.cur_env,
                    &self.const_ranges,
                    &self.array_families,
                    &self.free_fns,
                )
                .map(|(element, _)| element.clone())
            }
            _ => None,
        }
    }

    /// The current value of a block local named by an expression.
    pub(super) fn block_local_value(&self, expression: &ast::Expr) -> Option<Val> {
        let (scope, name, suffix) = self.block_local_path(expression)?;
        let binding = self.block_scopes.borrow().get(scope)?.get(&name)?.clone();
        if suffix.is_empty() {
            return Some(binding.value);
        }
        let Val::Fields(fields) = binding.value else {
            return None;
        };
        fields
            .into_iter()
            .find(|(field, _)| *field == suffix)
            .map(|(_, value)| Val::Scalar(value))
    }

    /// `loc[1..2]`, `loc[1..]` of a block-local array: its elements, numbered
    /// from 0 as any slice's are. A block local has no signals for the
    /// signal-array slice paths to find (#354).
    pub(super) fn block_local_slice(&self, expression: &ast::Expr) -> Option<Val> {
        let ast::Expr::Index { base, index, .. } = expression else {
            return None;
        };
        let (lo, hi) = match index.as_ref() {
            ast::Expr::Range { lo, hi, .. } => (Some(lo), Some(hi)),
            ast::Expr::PartialRange { lo, hi, .. } => (lo.as_ref(), hi.as_ref()),
            _ => return None,
        };
        let (scope, name, suffix) = self.block_local_path(base)?;
        // ponytail: a whole local only; `loc.f[1..2]` would need the field's range.
        if !suffix.is_empty() {
            return None;
        }
        let binding = self.block_scopes.borrow().get(scope)?.get(&name)?.clone();
        let Val::Fields(fields) = binding.value else {
            return None;
        };
        let (left, right) = self.declared_range(&binding.ty, &self.cur_env)?;
        let bound = |given: Option<&Box<ast::Expr>>, open: i64| match given {
            Some(given) => self.eval_const(given, &self.cur_env),
            None => Some(open),
        };
        let (left, right) = (bound(lo, left)?, bound(hi, right)?);
        let mut elements = Vec::new();
        for (position, label) in loop_range(left, right).into_iter().enumerate() {
            let element = format!("[{label}]");
            for (field, value) in &fields {
                let Some(rest) = field.strip_prefix(&element) else {
                    continue;
                };
                if rest.is_empty() || rest.starts_with('.') || rest.starts_with('[') {
                    elements.push((format!("[{position}]{rest}"), value.clone()));
                }
            }
        }
        (!elements.is_empty()).then_some(Val::Fields(elements))
    }

    /// Runtime aggregate access into a storage-free block local. Its leaves
    /// use the same flattened suffixes as signals (`[0][1]`, `[0].data`), but
    /// live as expressions inside `Val::Fields` rather than `SignalId`s.
    pub(super) fn lower_block_dynamic_access(&self, expression: &ast::Expr) -> Option<Expr> {
        let (root, steps) = access_steps(expression)?;
        if !steps
            .iter()
            .any(|step| matches!(step, AccessStep::Index(_)))
        {
            return None;
        }
        let (_, binding) = self.block_local_named(&root)?;
        match binding.value {
            Val::Scalar(value) => self.lower_block_dynamic_access_from(
                &binding.ty,
                "",
                &steps,
                &[(String::new(), value)],
            ),
            Val::Fields(fields) => {
                self.lower_block_dynamic_access_from(&binding.ty, "", &steps, &fields)
            }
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

    /// Read one element out of a packed block local.
    pub(super) fn lower_block_packed_read(
        &self,
        ty: &ast::Type,
        value: Expr,
        index: &ast::Expr,
    ) -> Option<Expr> {
        if matches!(
            index,
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) {
            return None;
        }
        let positions = self.block_packed_positions(ty)?;
        let field = self.source_layout(ty, &self.cur_env).field();
        if let Some(logical) = self.eval_const(index, &self.cur_env) {
            let physical = positions
                .iter()
                .find_map(|&(label, position)| (label == logical).then_some(position))?;
            let part = ElementSpan::one(physical, field);
            return Some(self.packed_elements(&value, part, ast::expr_span(index)));
        }
        let labels: Vec<i64> = positions.iter().map(|(label, _)| *label).collect();
        let (left, right) = self.declared_range(ty, &self.cur_env)?;
        let lowered_index = self.checked_runtime_index_with_bounds(index, &labels, left, right)?;
        let mut result = Expr::Const(0);
        for (logical, physical) in positions.into_iter().rev() {
            let span = ast::expr_span(index);
            let condition = self.source_binary(
                BinOp::Eq,
                &lowered_index,
                &self.source_index_label(logical, ast::expr_span(index)),
                span,
            );
            let part = ElementSpan::one(physical, field);
            let selected = self.packed_elements(&value, part, span);
            result = self.source_select(&condition, &selected, &result, span);
        }
        Some(result)
    }

    /// Read through a walked access path into a block local.
    pub(super) fn lower_block_dynamic_access_from(
        &self,
        ty: &ast::Type,
        prefix: &str,
        steps: &[AccessStep<'_>],
        fields: &[(String, Expr)],
    ) -> Option<Expr> {
        let Some((step, rest)) = steps.split_first() else {
            return fields
                .iter()
                .find(|(name, _)| name == prefix)
                .map(|(_, value)| value.clone());
        };
        match step {
            AccessStep::Field(field) => {
                let field_ty = self
                    .struct_fields(ty)?
                    .into_iter()
                    .find(|(name, _)| name == field)
                    .map(|(_, field_ty)| field_ty)?;
                let separator = if prefix.is_empty() { "" } else { "." };
                self.lower_block_dynamic_access_from(
                    &field_ty,
                    &format!("{prefix}{separator}{field}"),
                    rest,
                    fields,
                )
            }
            AccessStep::Index(index) => {
                if let Some((element_ty, indices)) = self.separate_elements(ty) {
                    let (&last, earlier) = indices.split_last()?;
                    let lowered_index = self.checked_runtime_index(index, &indices)?;
                    let element = |position: i64| {
                        self.lower_block_dynamic_access_from(
                            element_ty,
                            &format!("{prefix}[{position}]"),
                            rest,
                            fields,
                        )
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
                let value = fields
                    .iter()
                    .find(|(name, _)| name == prefix)
                    .map(|(_, value)| value.clone())?;
                if rest.is_empty() {
                    return self.lower_block_packed_read(ty, value, index);
                }
                // An array of vectors or structs in one value (`t.ps[j].a`):
                // its element at the index, apart into its leaves, read on.
                let layout = self.source_layout(ty, &self.cur_env);
                let element = layout.composite_element()?;
                let (element_ty, _) = array_of(
                    ty,
                    &self.cur_env,
                    &self.const_ranges,
                    &self.array_families,
                    &self.free_fns,
                )?;
                let stored = self.composite_field_at(&value, &layout, index, &HashMap::new())?;
                let Val::Fields(leaves) =
                    self.element_value(&stored, element, ast::expr_span(index))
                else {
                    return None;
                };
                self.lower_block_dynamic_access_from(element_ty, "", rest, &leaves)
            }
        }
    }

    /// The bit width of a block local's type.
    pub(super) fn block_local_width(&self, ty: &ast::Type) -> u32 {
        self.enum_representation(ty)
            .map(|(width, _)| width)
            .or_else(|| self.ranged_numeric(ty).map(|(width, _, _)| width))
            .unwrap_or_else(|| self.declared_width(ty))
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

    /// The element type and labels of an array held as one value per element,
    /// so not of one whose elements share a register.
    fn separate_elements<'t>(&self, ty: &'t ast::Type) -> Option<(&'t ast::Type, Vec<i64>)> {
        let array = array_of(
            ty,
            &self.cur_env,
            &self.const_ranges,
            &self.array_families,
            &self.free_fns,
        )?;
        let layout = self.source_layout(ty, &self.cur_env);
        (!matches!(layout.kind, LayoutKind::Packed { .. })).then_some(array)
    }

    /// The structural default of a block local's type -- always initialized,
    /// even when undriven.
    pub(super) fn block_local_default(&self, ty: &ast::Type) -> Val {
        if let Some((element, indices)) = self.separate_elements(ty) {
            let mut fields = Vec::new();
            for index in indices {
                Self::prefix_block_value(
                    &format!("[{index}]"),
                    self.block_local_default(element),
                    &mut fields,
                );
            }
            return Val::Fields(fields);
        }
        let layout = self.source_layout(ty, &self.cur_env);
        if matches!(&layout.kind, LayoutKind::Packed { family, .. } if family.is_empty()) {
            return self.layout_default(&layout);
        }
        let Some(head) = self.free_fns.type_head_key(ty) else {
            return Val::Scalar(Expr::Const(0));
        };
        if let Some(fields) = self.struct_default_leaves(&head, "") {
            return Val::Fields(fields);
        }
        let value = self
            .new_defaults
            .get(&head)
            .or_else(|| self.enum_first_disc.get(&head))
            .copied()
            .unwrap_or(0);
        Val::Scalar(Expr::Const(value))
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

    /// Lower a value with the declaration's aggregate shape available. The
    /// general expression inliner deliberately has no contextual type, while
    /// an array literal needs exactly that context to name its flattened
    /// elements.
    pub(super) fn lower_block_value(&self, value: &ast::Expr, ty: &ast::Type) -> Val {
        let layout = self.source_layout(ty, &self.cur_env);
        if matches!(
            layout.kind,
            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
        ) || Self::reads_shape(value, &layout)
        {
            return self.lower_shaped_source(value, &HashMap::new(), &layout);
        }
        self.coerce_block_local(
            ty,
            self.lower_val_env(value, &HashMap::new()),
            ast::expr_span(value),
        )
    }

    /// Apply the representation boundary a signal store would provide. A
    /// block local has no storage of its own, so width, enum-character and
    /// real coercions must be made explicit in the substituted expression.
    pub(super) fn coerce_block_local(
        &self,
        ty: &ast::Type,
        value: Val,
        span: crate::diag::Span,
    ) -> Val {
        let Val::Scalar(mut expression) = value else {
            return value;
        };
        if let Some((_, enum_name)) = self.enum_representation(ty) {
            if let Expr::Logic(character) = expression {
                if let Some(discriminant) = self.char_disc(character, &enum_name) {
                    expression = Expr::Const(discriminant);
                } else {
                    expression = Expr::Logic(character);
                }
            }
        }
        let head = self.free_fns.type_head_key(ty).unwrap_or_default();
        if head == "Char" || struct_derives_kernel(&head, "Char", &self.structs, &self.free_fns) {
            if let Expr::Logic(character) = expression {
                expression = Expr::Const(character as u32 as u64);
            }
        }
        if head == "real" || struct_derives_kernel(&head, "real", &self.structs, &self.free_fns) {
            return Val::Scalar(self.coerce_real(expression, span));
        }
        let width = self.block_local_width(ty);
        if width > 0 {
            expression = self.source_slice(&expression, width - 1, 0, span);
        }
        Val::Scalar(expression)
    }

    /// Bring a block local into scope with its declared type and default.
    pub(super) fn declare_block_local(&self, declaration: &ast::LetDecl) {
        // An unannotated local (`match mk(a)`'s scrutinee, `syntax::sum`)
        // holding a call to a non-generic function has that function's
        // written result type.
        // A generic function's (`wrap<T>(x: T) -> Option<T>`) binds each
        // type parameter to the written type of the argument passed for it:
        // a block local's, or a port's of the entity being lowered.
        let returned = || {
            let ast::Expr::Call { callee, args, .. } = declaration.value.as_ref()? else {
                return None;
            };
            let function = self.free_fns.get(callee)?;
            let written = function.ret.clone()?;
            if function.generics.params.is_empty() {
                return Some(written);
            }
            let mut bound: HashMap<String, ast::Type> = HashMap::new();
            let parameters = function
                .params
                .iter()
                .filter(|parameter| !parameter.is_self);
            for (parameter, argument) in parameters.zip(args) {
                let Some(ast::Type::Path(path)) = &parameter.ty else {
                    continue;
                };
                let [name] = path.segments.as_slice() else {
                    continue;
                };
                if !function
                    .generics
                    .params
                    .iter()
                    .any(|g| g.name.text == name.text)
                {
                    continue;
                }
                bound.insert(name.text.clone(), self.argument_written_type(argument)?);
            }
            Some(subst_type_params(&written, &bound))
        };
        let Some(ty) = declaration.ty.clone().or_else(returned) else {
            return;
        };
        let value = declaration
            .value
            .as_ref()
            .map(|value| self.lower_block_value(value, &ty))
            .unwrap_or_else(|| self.block_local_default(&ty));
        let index = self.block_scopes.borrow().len().checked_sub(1);
        if let Some(index) = index {
            self.store_block_local(
                index,
                declaration.name.text.clone(),
                value,
                ty,
                declaration.span,
            );
        }
    }

    /// The written type of a call argument: a block local's, or a port's of
    /// the entity being lowered.
    pub(super) fn argument_written_type(&self, argument: &ast::Expr) -> Option<ast::Type> {
        self.block_local_type(argument).or_else(|| {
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
        })
    }

    pub(super) fn store_block_local(
        &self,
        scope_index: usize,
        name: String,
        value: Val,
        ty: ast::Type,
        span: crate::diag::Span,
    ) {
        let value = self.bind_block_value(value, &ty, span);
        // A local from outside an edge-only `if clk.rising()` takes what it
        // writes only with the edge (#605, #680), whichever statement writes
        // it: an assignment, a method or procedure call, a destructuring
        // (#689, #693). One guard here, not one per writer.
        let guard = self.edge_guard.borrow().clone();
        let value = match guard {
            Some((edge, depth)) if scope_index < depth => {
                let previous = self
                    .block_scopes
                    .borrow()
                    .get(scope_index)
                    .and_then(|scope| scope.get(&name))
                    .map(|local| local.value.clone());
                match previous {
                    Some(old) => self.source_select_value(edge, value, old, span),
                    None => value,
                }
            }
            _ => value,
        };
        if let Some(scope) = self.block_scopes.borrow_mut().get_mut(scope_index) {
            scope.insert(name, BlockLocal { value, ty });
        }
    }

    /// An assignment to a block-local value is an immediate expression
    /// rewrite, not a driver or next-state update. Return whether the target
    /// named such a local so signal lowering does not see it too.
    pub(super) fn assign_block_local(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        cond: &Option<Expr>,
    ) -> bool {
        if self.assign_block_composite(target, value, cond) {
            return true;
        }
        if self.assign_block_dynamic_access(target, value, cond) {
            return true;
        }
        // A packed local vector is one scalar expression (or one scalar leaf in
        // `Val::Fields` when nested inside a local struct/array). Its indexed
        // writes are immediate read-modify-writes over that expression, unlike
        // an unpacked array local whose elements live as separate fields below.
        if let ast::Expr::Index { base, index, .. } = target {
            if let Some((scope_index, name, suffix)) = self.block_local_path(base) {
                let previous = {
                    let scopes = self.block_scopes.borrow();
                    scopes
                        .get(scope_index)
                        .and_then(|scope| scope.get(&name))
                        .cloned()
                };
                if let Some(previous) = previous {
                    let leaf_ty = if suffix.is_empty() {
                        Some(previous.ty.clone())
                    } else {
                        self.block_local_type(base)
                    };
                    let old_scalar = match (&previous.value, suffix.is_empty()) {
                        (Val::Scalar(old), true) => Some(old.clone()),
                        (Val::Fields(fields), false) => fields
                            .iter()
                            .find(|(k, _)| *k == suffix)
                            .map(|(_, v)| v.clone()),
                        _ => None,
                    };
                    let store_leaf = |this: &Self, next: Expr| {
                        let value = if suffix.is_empty() {
                            Val::Scalar(next)
                        } else if let Val::Fields(mut fields) = previous.value.clone() {
                            if let Some((_, slot)) = fields.iter_mut().find(|(k, _)| *k == suffix) {
                                *slot = next;
                            }
                            Val::Fields(fields)
                        } else {
                            return;
                        };
                        this.store_block_local(
                            scope_index,
                            name.clone(),
                            value,
                            previous.ty.clone(),
                            ast::expr_span(target),
                        );
                    };
                    if let (Some(old), Some(leaf_ty), Some(part)) = (
                        old_scalar.clone(),
                        leaf_ty.as_ref(),
                        self.storage_slice_bounds(base, index),
                    ) {
                        let layout = self.source_layout(leaf_ty, &self.cur_env);
                        let next = self.merge_elements(
                            old.clone(),
                            part,
                            self.lower_part_value(value, &layout, index, &HashMap::new()),
                            self.block_local_width(leaf_ty),
                            ast::expr_span(target),
                        );
                        let next = match cond {
                            Some(condition) => {
                                self.source_select(condition, &next, &old, ast::expr_span(target))
                            }
                            None => next,
                        };
                        store_leaf(self, next);
                        return true;
                    }
                    if let (Some(old), Some(leaf_ty)) = (old_scalar, leaf_ty.as_ref()) {
                        if !matches!(
                            index.as_ref(),
                            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                        ) && self.eval_const(index, &self.cur_env).is_none()
                        {
                            if let Some(positions) = self.block_packed_positions(leaf_ty) {
                                let labels: Vec<i64> =
                                    positions.iter().map(|(label, _)| *label).collect();
                                let Some((left, right)) =
                                    self.declared_range(leaf_ty, &self.cur_env)
                                else {
                                    return false;
                                };
                                let Some(lowered_index) = self
                                    .checked_runtime_index_with_bounds(index, &labels, left, right)
                                else {
                                    return false;
                                };
                                let layout = self.source_layout(leaf_ty, &self.cur_env);
                                let replacement =
                                    self.lower_part_value(value, &layout, index, &HashMap::new());
                                let width = self.block_local_width(leaf_ty);
                                let mut next = old.clone();
                                for (logical, physical) in positions.into_iter().rev() {
                                    let span = ast::expr_span(target);
                                    let hit = self.source_binary(
                                        BinOp::Eq,
                                        &lowered_index,
                                        &self.source_index_label(logical, ast::expr_span(index)),
                                        ast::expr_span(index),
                                    );
                                    let fire = self.source_and(cond.clone(), hit, span);
                                    let replacement = self.merge_elements(
                                        old.clone(),
                                        ElementSpan::one(physical, layout.field()),
                                        replacement.clone(),
                                        width,
                                        span,
                                    );
                                    next = self.source_select(
                                        &fire,
                                        &replacement,
                                        &next,
                                        ast::expr_span(target),
                                    );
                                }
                                store_leaf(self, next);
                                return true;
                            }
                        }
                    }
                    if suffix.is_empty() {
                        if let (Val::Fields(mut fields), Some((element_ty, indices))) =
                            (previous.value.clone(), self.separate_elements(&previous.ty))
                        {
                            let new_element = self.lower_block_value(value, element_ty);
                            let Some(lowered_index) = self.checked_runtime_index(index, &indices)
                            else {
                                return false;
                            };
                            for position in indices {
                                let prefix = format!("[{position}]");
                                let hit = self.source_binary(
                                    BinOp::Eq,
                                    &lowered_index,
                                    &self.source_index_label(position, ast::expr_span(index)),
                                    ast::expr_span(index),
                                );
                                let fire =
                                    self.source_and(cond.clone(), hit, ast::expr_span(target));
                                for (field, old) in &mut fields {
                                    let suffix = if *field == prefix {
                                        Some("")
                                    } else {
                                        field
                                            .strip_prefix(&prefix)
                                            .and_then(|rest| rest.strip_prefix('.'))
                                    };
                                    let Some(suffix) = suffix else {
                                        continue;
                                    };
                                    let replacement = match &new_element {
                                        Val::Scalar(value) if suffix.is_empty() => {
                                            Some(value.clone())
                                        }
                                        Val::Fields(values) => values
                                            .iter()
                                            .find(|(name, _)| *name == suffix)
                                            .map(|(_, value)| value.clone()),
                                        _ => None,
                                    };
                                    if let Some(replacement) = replacement {
                                        *old = self.source_select(
                                            &fire,
                                            &replacement,
                                            old,
                                            ast::expr_span(target),
                                        );
                                    }
                                }
                            }
                            self.store_block_local(
                                scope_index,
                                name,
                                Val::Fields(fields),
                                previous.ty,
                                ast::expr_span(target),
                            );
                            return true;
                        }
                    }
                }
            }
        }
        let Some((scope_index, name, suffix)) = self.block_local_path(target) else {
            return false;
        };
        let Some(previous) = self
            .block_scopes
            .borrow()
            .get(scope_index)
            .and_then(|scope| scope.get(&name))
            .cloned()
        else {
            return false;
        };

        let next = if suffix.is_empty() {
            self.lower_block_value(value, &previous.ty)
        } else {
            let Val::Fields(mut fields) = previous.value.clone() else {
                // A suffix on a scalar that was not recognized as a packed
                // bit/slice above has no place representation. Do not
                // misclassify it as a signal write.
                self.unsupported_exprs.borrow_mut().push((
                    crate::syntax::pretty::expr_string(target),
                    ast::expr_span(target),
                ));
                return true;
            };
            let Some((_, old)) = fields.iter_mut().find(|(field, _)| *field == suffix) else {
                self.unsupported_exprs.borrow_mut().push((
                    crate::syntax::pretty::expr_string(target),
                    ast::expr_span(target),
                ));
                return true;
            };
            let new = self
                .block_local_type(target)
                .map(|ty| self.lower_block_value(value, &ty))
                .and_then(|value| match value {
                    Val::Scalar(value) => Some(value),
                    Val::Fields(_) => None,
                })
                .unwrap_or_else(|| self.lower_expr(value));
            *old = match cond {
                Some(condition) => self.source_select(condition, &new, old, ast::expr_span(target)),
                None => new,
            };
            Val::Fields(fields)
        };
        let next = if suffix.is_empty() {
            match cond {
                Some(condition) => self.source_select_value(
                    condition.clone(),
                    next,
                    previous.value,
                    ast::expr_span(target),
                ),
                None => next,
            }
        } else {
            next
        };
        self.store_block_local(scope_index, name, next, previous.ty, ast::expr_span(target));
        true
    }

    /// Immediate assignment through one or more runtime indices of a block
    /// local. Each possible flattened target leaf becomes a `Select` guarded
    /// by the conjunction of its index matches.
    pub(super) fn assign_block_dynamic_access(
        &self,
        target: &ast::Expr,
        value: &ast::Expr,
        cond: &Option<Expr>,
    ) -> bool {
        let Some((root, steps)) = access_steps(target) else {
            return false;
        };
        if !steps
            .iter()
            .any(|step| matches!(step, AccessStep::Index(_)))
        {
            return false;
        }
        let Some((scope_index, previous)) = self.block_local_named(&root) else {
            return false;
        };
        let Val::Fields(mut fields) = previous.value.clone() else {
            return false;
        };
        let mut targets = Vec::new();
        let Some(target_ty) =
            self.block_dynamic_targets(&previous.ty, "", &steps, None, &mut targets)
        else {
            return false;
        };
        let replacement = self.lower_block_value(value, &target_ty);
        for (prefix, hit) in targets {
            let fire = self.source_and(cond.clone(), hit, ast::expr_span(target));
            for (field, old) in &mut fields {
                let suffix = if *field == prefix {
                    Some("")
                } else if let Some(rest) = field.strip_prefix(&prefix) {
                    if let Some(rest) = rest.strip_prefix('.') {
                        Some(rest)
                    } else if rest.starts_with('[') {
                        Some(rest)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let Some(suffix) = suffix else {
                    continue;
                };
                let new = match &replacement {
                    Val::Scalar(value) if suffix.is_empty() => Some(value.clone()),
                    Val::Fields(values) => values
                        .iter()
                        .find(|(name, _)| name == suffix)
                        .map(|(_, value)| value.clone()),
                    _ => None,
                };
                if let Some(new) = new {
                    *old = self.source_select(&fire, &new, old, ast::expr_span(target));
                }
            }
        }
        self.store_block_local(
            scope_index,
            root,
            Val::Fields(fields),
            previous.ty,
            ast::expr_span(target),
        );
        true
    }

    /// The leaves a dynamic write through `steps` may touch, with the guard that
    /// selects each.
    pub(super) fn block_dynamic_targets(
        &self,
        ty: &ast::Type,
        prefix: &str,
        steps: &[AccessStep<'_>],
        hit: Option<Expr>,
        out: &mut Vec<(String, Expr)>,
    ) -> Option<ast::Type> {
        let Some((step, rest)) = steps.split_first() else {
            out.push((prefix.to_string(), hit.unwrap_or(Expr::Const(1))));
            return Some(ty.clone());
        };
        match step {
            AccessStep::Field(field) => {
                let field_ty = self
                    .struct_fields(ty)?
                    .into_iter()
                    .find(|(name, _)| name == field)
                    .map(|(_, field_ty)| field_ty)?;
                let separator = if prefix.is_empty() { "" } else { "." };
                self.block_dynamic_targets(
                    &field_ty,
                    &format!("{prefix}{separator}{field}"),
                    rest,
                    hit,
                    out,
                )
            }
            AccessStep::Index(index) => {
                let (element_ty, indices) = self.separate_elements(ty)?;
                let lowered_index = self.checked_runtime_index(index, &indices)?;
                let mut target_ty = None;
                for position in indices {
                    let matches = self.source_binary(
                        BinOp::Eq,
                        &lowered_index,
                        &self.source_index_label(position, ast::expr_span(index)),
                        ast::expr_span(index),
                    );
                    let found = self.block_dynamic_targets(
                        element_ty,
                        &format!("{prefix}[{position}]"),
                        rest,
                        Some(self.source_and(hit.clone(), matches, ast::expr_span(index))),
                        out,
                    )?;
                    target_ty.get_or_insert(found);
                }
                target_ty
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
