//! Statements and blocks: return guarantees, dead assignments, effects,
//! stimulus context, and conditions.

use super::*;
use crate::types::assignments::is_synthetic_local;

impl<'a> Checker<'a> {
    /// Two *unconditional* assignments to one target in the same block: the
    /// first can never be observed, because within a driver context a later
    /// assignment overrides (spec 3.14). Almost always a typo or leftover.
    /// Conservative — any conditional/looping statement in between resets the
    /// scan, so the common `default then override` shapes never trip it.
    pub(super) fn lint_dead_assignments<'s>(&mut self, stmts: impl Iterator<Item = &'s Stmt>) {
        // Testbench assignments are sequential stimulus, not declarative
        // drivers. The native runtime settles after every connected-signal
        // write, so even adjacent `clk = '1'; clk = '0';` assignments can be
        // observed by an edge-triggered process. Applying the hardware
        // source-order override rule here is therefore a false positive.
        // A function body is sequential too: `n = 0; n = n + 1;` reads the
        // first value.
        if self.in_testbench.get() || self.in_fn_body.get() {
            return;
        }
        let mut seen: HashMap<String, (Span, bool)> = HashMap::new();
        for s in stmts {
            match s {
                Stmt::Assign {
                    target,
                    value,
                    span,
                    ..
                } => {
                    // A variable has its new value at once, so a write that
                    // is read has an effect. A signal's is read by nobody.
                    let mut read = crate::syntax::pretty::expr_string(value);
                    if let Expr::Index { index, .. } = target {
                        read.push(' ');
                        read.push_str(&crate::syntax::pretty::expr_string(index));
                    }
                    seen.retain(|key, (_, variable)| {
                        let root = key.split(['.', '[']).next().unwrap_or(key);
                        !*variable || !crate::ir::mentions_name(&read, root)
                    });
                    let key = crate::syntax::pretty::expr_string(target);
                    let mut root = target;
                    while let Expr::Index { base, .. } | Expr::Field { base, .. } = root {
                        root = base;
                    }
                    let variable = matches!(root, Expr::Path(path) if self.is_body_variable(path));
                    if let Some((prev, _)) = seen.insert(key.clone(), (*span, variable)) {
                        // Nothing reads it at all, which is said already.
                        let declared = match target {
                            Expr::Path(path) => self.resolved.resolved(path.span),
                            _ => None,
                        }
                        .and_then(|id| self.resolved.def(id)?.span);
                        if declared.is_some_and(|at| self.sink.is_unused_variable(at)) {
                            continue;
                        }
                        self.sink.emit(
                            Diagnostic::warning(format!(
                                "`{key}` is assigned again here; the earlier \
                                 assignment has no effect"
                            ))
                            .with_code(codes::DEAD_ASSIGNMENT)
                            .at(*span)
                            .label(prev, "this assignment is overridden")
                            .help(
                                "remove the dead assignment, or make one of them \
                                 conditional if you meant a default",
                            ),
                        );
                    }
                }
                // Anything that may write conditionally ends the run.
                _ => seen.clear(),
            }
        }
    }

    /// Check a free function or trait-default body with its declared value
    /// parameters in scope. Previously these bodies were checked against an
    /// empty symbol table, so every parameter expression became `Ty::Error`
    /// and suppressed the very type diagnostics Stage 4 was meant to provide.
    pub(super) fn check_function_block(
        &mut self,
        function: &FnDecl,
        body: &Block,
        self_ty: Option<&Type>,
        require_complete_return: bool,
    ) {
        let mut names = HashMap::new();
        let mut ranged = HashMap::new();
        let mut index_bounds = HashMap::new();
        for parameter in &function.params {
            if parameter.is_self {
                names.insert(
                    "self".to_string(),
                    self_ty.map(|ty| self.ast_ty(ty)).unwrap_or(Ty::Error),
                );
            } else if let (Some(name), Some(ty)) = (&parameter.name, &parameter.ty) {
                names.insert(name.text.clone(), self.ast_ty(ty));
                if let Some(range) = self.declared_range(ty) {
                    ranged.insert(name.text.clone(), range);
                }
                if let Some(range) = self.declared_index_bounds(ty) {
                    index_bounds.insert(name.text.clone(), range);
                }
            }
        }
        let expected = function.ret.as_ref().map(|ty| self.ast_ty(ty));
        if require_complete_return {
            self.check_function_fallthrough(function, body, &names);
        }
        let saved = self
            .current_fn
            .replace(self.resolved.declared(function.name.span));
        // The block, not the signature: a parameter aliases the caller's
        // place and may be delayed.
        let saved_body = self.body_span.replace(Some(body.span));
        self.check_block_with(
            body,
            &PortDirs::default(),
            &ranged,
            &names,
            &index_bounds,
            expected.as_ref(),
        );
        self.body_span.set(saved_body);
        self.current_fn.set(saved);
    }

    /// A value-returning function is an expression once inlined, so every
    /// reachable path must produce a value. Letting one fall off the end made
    /// lowering return `None`; callers then failed later as an opaque unknown
    /// driver instead of receiving a diagnostic at the function declaration.
    pub(super) fn check_function_fallthrough(
        &mut self,
        function: &FnDecl,
        body: &Block,
        names: &HashMap<String, Ty>,
    ) {
        let Some(ret) = &function.ret else { return };
        if self.block_guarantees_return(body, names) {
            return;
        }
        let expected = crate::syntax::pretty::type_str(ret);
        self.error_with_help(
            codes::TYPE_MISMATCH,
            function.name.span,
            format!(
                "function `{}` can reach the end without returning {}",
                function.name.text, expected
            ),
            "return a value on every branch, or remove the declared return type".to_string(),
        );
    }

    /// Whether every path through a block returns, so a function with a declared
    /// result cannot fall off its end.
    pub(super) fn block_guarantees_return(
        &self,
        body: &Block,
        outer: &HashMap<String, Ty>,
    ) -> bool {
        // Locals are block-scoped from the start during resolution. Mirror
        // that here so a `match` on a local can prove its domain exhaustive.
        let mut names = outer.clone();
        for statement in &body.stmts {
            if let Stmt::Let(declaration) = statement {
                names.insert(
                    declaration.name.text.clone(),
                    declaration
                        .ty
                        .as_ref()
                        .map(|ty| self.ast_ty(ty))
                        .unwrap_or(Ty::Error),
                );
            }
        }
        body.stmts
            .iter()
            .any(|statement| self.statement_guarantees_return(statement, &names))
    }

    /// Whether one statement guarantees a return on every path.
    pub(super) fn statement_guarantees_return(
        &self,
        statement: &Stmt,
        names: &HashMap<String, Ty>,
    ) -> bool {
        match statement {
            Stmt::Use(_) | Stmt::Process(_) => false,
            Stmt::Return { .. } => true,
            Stmt::If(if_) => {
                self.block_guarantees_return(&if_.then, names)
                    && match if_.else_.as_deref() {
                        Some(ElseBranch::Block(block)) => {
                            self.block_guarantees_return(block, names)
                        }
                        Some(ElseBranch::If(inner)) => self.if_guarantees_return(inner, names),
                        None => false,
                    }
            }
            Stmt::Match(match_) => {
                !match_.arms.is_empty()
                    && match_
                        .arms
                        .iter()
                        .all(|arm| self.block_guarantees_return(&arm.body, names))
                    && self.match_is_exhaustive(&match_.scrutinee, &match_.arms, names)
            }
            Stmt::Let(_)
            | Stmt::Assign { .. }
            | Stmt::For { .. }
            | Stmt::While { .. }
            | Stmt::Expr(_) => false,
        }
    }

    /// Whether an `if` chain returns on every path, which requires an `else`.
    pub(super) fn if_guarantees_return(&self, if_: &IfStmt, names: &HashMap<String, Ty>) -> bool {
        self.block_guarantees_return(&if_.then, names)
            && match if_.else_.as_deref() {
                Some(ElseBranch::Block(block)) => self.block_guarantees_return(block, names),
                Some(ElseBranch::If(inner)) => self.if_guarantees_return(inner, names),
                None => false,
            }
    }

    /// Whether a match covers its scrutinee's type. A wildcard, including one
    /// inside an or-pattern, is sufficient on its own.
    pub(super) fn match_is_exhaustive(
        &self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        names: &HashMap<String, Ty>,
    ) -> bool {
        // A wildcard (including one inside an or-pattern) is sufficient for
        // every scrutinee type.
        if arms.iter().any(|arm| pattern_covers(&arm.pattern).1) {
            return true;
        }
        match self.type_of(scrutinee, names) {
            Ty::Tuple(elems) => self.tuple_arms_missing(&elems, arms).is_none(),
            Ty::Named(id, _) => {
                let Some(mut variants) = self.enum_member_names(id) else {
                    return false;
                };
                let covered: HashSet<String> = arms
                    .iter()
                    .flat_map(|arm| pattern_covers(&arm.pattern).0)
                    .collect();
                variants.all(|variant| covered.contains(variant))
            }
            ty => self.numeric_match_is_exhaustive(&ty, arms),
        }
    }

    /// Whether numeric arms cover the scrutinee's whole value domain.
    pub(super) fn numeric_match_is_exhaustive(&self, ty: &Ty, arms: &[MatchArm]) -> bool {
        let Some((lo, hi)) = self.numeric_domain(ty) else {
            return false;
        };
        let mut covered = Vec::new();
        arms.iter()
            .all(|arm| self.pattern_intervals(&arm.pattern, &mut covered))
            && covered_by(lo, hi, &covered)
    }

    /// A method body whose `self` carries directions — an impl on a view
    /// (`impl Stream StreamSource`) — must respect them. Writing an `in` leaf
    /// is rejected inline (`bus.ready = '1'` is `E-P004`), but method bodies
    /// were checked with no directions at all, so the same write hidden in
    /// `fn bad(self) { self.ready = '1'; }` was accepted *and driven*, which
    /// defeats the point of a view.
    pub(super) fn check_block_with(
        &mut self,
        b: &Block,
        view_dirs: &PortDirs,
        bounds: &HashMap<String, (i64, i64)>,
        names: &HashMap<String, Ty>,
        index_bounds: &HashMap<String, (i64, i64)>,
        expected_return: Option<&Ty>,
    ) {
        // Every caller of this is a function body — a trait method, a free
        // function, or an impl method — so `return` is legal inside it.
        let saved = self.in_fn_body.replace(true);
        let saved_index_bounds = self.array_bounds.replace(index_bounds.clone());
        self.check_stmt_sequence(&b.stmts, view_dirs, names, bounds, expected_return);
        self.array_bounds.replace(saved_index_bounds);
        self.in_fn_body.set(saved);
    }

    /// Check one lexical statement sequence with every block-local declaration
    /// in scope, matching resolution's block semantics. Each nested block gets
    /// a cloned environment; its locals shadow outer names but do not leak out.
    pub(super) fn check_stmt_sequence(
        &mut self,
        stmts: &[Stmt],
        outer_dirs: &PortDirs,
        outer_names: &HashMap<String, Ty>,
        outer_ranges: &HashMap<String, (i64, i64)>,
        expected_return: Option<&Ty>,
    ) {
        let saved_index_bounds = self.array_bounds.borrow().clone();
        let mut dirs = outer_dirs.clone();
        let mut names = outer_names.clone();
        let mut ranges = outer_ranges.clone();
        let mut locals = HashSet::new();

        // Resolution binds every local for the whole block before resolving
        // expressions, so collect their declared types first as well. A second
        // pass fills unconstrained array lengths from initializers once every
        // local name is known.
        for statement in stmts {
            let Stmt::Let(declaration) = statement else {
                continue;
            };
            if !locals.insert(declaration.name.text.clone()) {
                self.error_with_help(
                    codes::DUPLICATE_ITEM,
                    declaration.name.span,
                    format!(
                        "`{}` is declared more than once in this block",
                        declaration.name.text
                    ),
                    "rename one local, or assign to the first declaration instead".to_string(),
                );
            }
            let ty = match (&declaration.ty, &declaration.value) {
                (Some(ty), _) => self.ast_ty(ty),
                (None, Some(value)) if is_synthetic_local(&declaration.name.text) => {
                    self.close_type(value, &names);
                    self.type_of(value, &names)
                }
                _ => Ty::Error,
            };
            if let Some(written) = &declaration.ty {
                self.report_bare_generic(written);
                let mut named = Vec::new();
                crate::syntax::visit::read::ty(written, &mut |_| {}, &mut |part| {
                    if let Expr::Path(path) = part {
                        named.push(path.clone());
                    }
                });
                for path in named {
                    self.report_unknown_value(&path, &names);
                }
            }
            if let (Some(written), None) = (&declaration.ty, &declaration.value) {
                self.report_unsized_vector(written, &declaration.name, false);
            }
            names.insert(declaration.name.text.clone(), ty);
            if let Some(range) = declaration
                .ty
                .as_ref()
                .and_then(|ty| self.declared_range(ty))
            {
                ranges.insert(declaration.name.text.clone(), range);
            } else {
                ranges.remove(&declaration.name.text);
            }
            self.array_bounds
                .borrow_mut()
                .remove(&declaration.name.text);
            if let Some(range) = declaration
                .ty
                .as_ref()
                .and_then(|ty| self.declared_index_bounds(ty))
            {
                self.array_bounds
                    .borrow_mut()
                    .insert(declaration.name.text.clone(), range);
            }

            let root = declaration.name.text.as_str();
            let shadowed = |candidate: &String| {
                candidate.split(['.', '[']).next().unwrap_or(candidate) == root
            };
            dirs.illegal.retain(|name| !shadowed(name));
            dirs.plain_in_roots.retain(|name| !shadowed(name));
            dirs.consts.retain(|name| !shadowed(name));
        }
        for statement in stmts {
            let Stmt::Let(declaration) = statement else {
                continue;
            };
            let Some(declared @ Ty::Array { len: 0, .. }) = names.get(&declaration.name.text)
            else {
                continue;
            };
            let Some(value) = declaration.value.as_ref() else {
                continue;
            };
            // Every unconstrained level takes its value's length:
            // `[[integer]] = [[1, 2], [3, 4]]` is an `[[integer; 2]; 2]` (#423).
            let mut sized = declared.clone();
            if let Some(labels) = self.value_labels(declared, value, &names) {
                (self.array_bounds.borrow_mut()).insert(declaration.name.text.clone(), labels);
            }
            if self.fill_lengths(&mut sized, value, &names) {
                names.insert(declaration.name.text.clone(), sized);
                self.type_cache.borrow_mut().clear();
            }
        }

        self.lint_dead_assignments(stmts.iter());
        let saved_dirs = self.write_dirs.replace(dirs.clone());
        for statement in stmts {
            self.check_stmt(statement, &dirs, &names, &ranges, expected_return);
        }
        self.write_dirs.replace(saved_dirs);
        self.array_bounds.replace(saved_index_bounds);
    }

    /// Type-check one statement.
    pub(super) fn check_stmt(
        &mut self,
        s: &Stmt,
        dirs: &PortDirs,
        sym: &HashMap<String, Ty>,
        ranged: &HashMap<String, (i64, i64)>,
        expected_return: Option<&Ty>,
    ) {
        self.type_cache.borrow_mut().clear();
        match s {
            Stmt::Use(_) => {}
            // A process a generate block builds, once per iteration.
            Stmt::Process(process) => {
                if !self.in_entity_impl.get() {
                    self.error_with_help(
                        codes::PROCESS_PLACEMENT,
                        process.span,
                        "`process` is only allowed in an inherent entity implementation"
                            .to_string(),
                        "use a function body for sequential software/type behavior".to_string(),
                    );
                }
                if self.in_testbench.get() {
                    self.error(
                        codes::UNSUPPORTED_EXPR,
                        process.span,
                        "a process inside a generate block is not supported in a testbench yet"
                            .to_string(),
                    );
                }
                let bounds = self.array_bounds.borrow().clone();
                self.check_process_block(&process.body, dirs, ranged, sym, &bounds);
            }
            Stmt::Let(l) => {
                self.check_instance_placement(l);
                self.require_let_annotation(l);
                if let Some(ty) = &l.ty {
                    self.check_entity_instantiation(ty);
                }
                if l.is_static {
                    self.check_static_let(l);
                }
                // A local's type has the same layout rules as a port's: a
                // negative or zero width reached code generation (#157).
                if let Some(ty) = &l.ty {
                    self.record_type_attr_reads_in(ty, sym);
                    if !self.in_fn_body.get() {
                        self.check_storable(ty);
                    }
                }
                // `let xs: [integer];` has no value to take a length from:
                // growth belongs to `Vec<T>` (vec phase 5).
                if let (
                    None,
                    Some(Type::Indexed {
                        base, index: None, ..
                    }),
                ) = (&l.value, &l.ty)
                {
                    if !l.is_static {
                        let element = self.ast_ty(base);
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            l.name.span,
                            format!(
                                "`[{}]` takes its length from its value, and `{}` has none",
                                self.ty_display(&element),
                                l.name.text
                            ),
                            format!(
                                "give it a value (`= [..]`), a length (`[{}; N]`), or declare it `Vec<{}>` to grow it",
                                self.ty_display(&element),
                                self.ty_display(&element)
                            ),
                        );
                    }
                }
                self.check_struct_literal_fields(l, sym);
                if let Some(v) = &l.value {
                    self.check_driven_connections(l.ty.as_ref(), v, dirs);
                    self.check_init(l.ty.as_ref(), v, sym);
                    // `let s: String = match k { 1 => "one", _ => "two!" }`:
                    // each arm is a `String`, whatever its length (#900).
                    let growable =
                        l.ty.as_ref()
                            .is_some_and(|ty| self.growable_in(ty).is_some());
                    let arms: Vec<&Expr> = match v {
                        Expr::IfExpr { then, els, .. } if growable => vec![then, els],
                        Expr::Match { arms, .. } if growable => {
                            arms.iter().filter_map(MatchArm::value_expr).collect()
                        }
                        _ => Vec::new(),
                    };
                    for arm in &arms {
                        self.check_init(l.ty.as_ref(), arm, sym);
                    }
                    let saved = self
                        .growable_arms
                        .replace((!arms.is_empty()).then(|| expr_span(v)));
                    self.check_expr(v, sym);
                    self.growable_arms.set(saved);
                }
            }
            // `(q, r) = e;` writes each named position; `_` writes nothing.
            Stmt::Assign {
                target: target @ Expr::Tuple { .. },
                value,
                after,
                span,
                ..
            } => {
                for leaf in tuple_target_leaves(target) {
                    self.check_write_target(leaf, dirs);
                    self.check_instance_output_write(leaf, sym);
                    self.check_expr(leaf, sym);
                }
                self.check_assignment(target, value, sym);
                self.check_expr(value, sym);
                if let Some(delay) = after {
                    self.note_delay(delay);
                    self.check_expr(delay, sym);
                    self.check_delay_context(*span);
                }
            }
            Stmt::Assign {
                target,
                value,
                after,
                span,
                ..
            } => {
                self.check_write_target(target, dirs);
                self.check_instance_output_write(target, sym);
                self.check_assign_range(target, value, ranged);
                self.check_compound_target(target, value);
                if matches!(value, Expr::Construct { .. }) {
                    self.check_driven_connections(None, value, dirs);
                    let instance = self.type_of(target, sym);
                    self.check_instance_connections(&instance, value, sym);
                }
                let custom_index = self.check_index_assign(target, value, sym);
                if !custom_index {
                    self.check_assignment(target, value, sym);
                    self.check_expr(target, sym);
                } else if let Expr::Index { base, index, .. } = target {
                    self.check_expr(base, sym);
                    if let Expr::PartialRange { lo, hi, .. } = index.as_ref() {
                        if let Some(lo) = lo {
                            self.check_expr(lo, sym);
                        }
                        if let Some(hi) = hi {
                            self.check_expr(hi, sym);
                        }
                    } else {
                        self.check_expr(index, sym);
                    }
                }
                self.check_expr(value, sym);
                if let Some(delay) = after {
                    self.note_delay(delay);
                    self.check_expr(delay, sym);
                    self.check_delayed_target(target);
                    self.check_delay_context(*span);
                }
            }
            Stmt::If(i) => {
                if !self.in_testbench.get() && !self.in_fn_body.get() && !self.in_process.get() {
                    self.check_folds(&i.cond, constants::Use::Condition);
                }
                self.check_if(i, dirs, sym, ranged, expected_return)
            }
            Stmt::Match(m) => {
                self.check_match_exhaustive(m, sym);
                self.check_unreachable_arms(&m.arms);
                for arm in &m.arms {
                    self.check_pattern_form(&arm.pattern);
                }
                self.check_expr(&m.scrutinee, sym);
                let saved = self.in_match_arm.replace(true);
                for arm in &m.arms {
                    self.check_stmt_sequence(&arm.body.stmts, dirs, sym, ranged, expected_return);
                }
                self.in_match_arm.set(saved);
            }
            Stmt::For {
                var,
                range,
                body,
                span: for_span,
                ..
            } => {
                self.check_expr(range, sym);
                // A generate loop's index is a constant of any size; only a
                // process or function holds it in an `integer`.
                if !self.in_process.get() && !self.in_fn_body.get() {
                    self.type_literals(&Ty::Error, range, LiteralSite::Unknown, sym);
                }
                let loop_ty = match range {
                    Expr::Range { lo, hi, .. } => {
                        self.check_index_value(lo, sym, "range bound");
                        self.check_index_value(hi, sym, "range bound");
                        if !self.in_testbench.get() && !self.in_fn_body.get() {
                            self.check_folds(lo, constants::Use::Loop);
                            self.check_folds(hi, constants::Use::Loop);
                        }
                        Ty::Integer
                    }
                    // `check_expr` already reports that a partial range needs
                    // an indexed receiver; do not add a second iterable error.
                    Expr::PartialRange { .. } => Ty::Error,
                    _ => match self.loop_iterable(range, sym) {
                        Ty::Array { elem, .. } => *elem,
                        // `for c in s`: a `String`'s characters.
                        string if self.is_string(&string) => Ty::Char,
                        Ty::Error => Ty::Error,
                        // `for x in q`: an `IntoIterator` (a std collection,
                        // a `Range` value) or an `Iterator` yields its
                        // `next()`'s items. Lowering reads the iterator type at
                        // the loop and the item type at the variable.
                        iterable if self.iteration(&iterable).is_some() => {
                            let (iterator, item) =
                                self.iteration(&iterable).unwrap_or((Ty::Error, Ty::Error));
                            let mut types = self.expr_types.borrow_mut();
                            types.insert(*for_span, iterator);
                            types.insert(var.span, item.clone());
                            item
                        }
                        found => {
                            self.error_with_help(
                                codes::TYPE_MISMATCH,
                                expr_span(range),
                                format!(
                                    "a `for` loop needs a range or array, found {}",
                                    self.ty_display(&found)
                                ),
                                "use `left..right`, or iterate an array value".to_string(),
                            );
                            Ty::Error
                        }
                    },
                };
                let mut loop_sym = sym.clone();
                loop_sym.insert(var.text.clone(), loop_ty);
                // A body-level `let` of the same name shadows it.
                let mut loop_dirs = dirs.clone();
                if !body
                    .stmts
                    .iter()
                    .any(|s| matches!(s, Stmt::Let(l) if l.name.text == var.text))
                {
                    loop_dirs.loop_vars.insert(var.text.clone());
                }
                self.check_stmt_sequence(
                    &body.stmts,
                    &loop_dirs,
                    &loop_sym,
                    ranged,
                    expected_return,
                );
            }
            Stmt::While { cond, body, span } => {
                // A loop of run-time length: hardware loops unroll at
                // elaboration, so only a testbench (or a function it calls)
                // can run one.
                if self.in_fn_body.get() {
                    if let Some(current) = self.current_fn.get() {
                        self.testbench_only_fns
                            .borrow_mut()
                            .insert(current, "while".to_string());
                    }
                } else if !self.in_testbench.get() {
                    self.error_with_help(
                        codes::INVALID_METHOD_CALL,
                        *span,
                        "`while` is only available in a testbench".to_string(),
                        "hardware loops unroll at elaboration: use `for i in 0..N` with constant \
                         bounds, or move the loop into a `#[test]` entity"
                            .to_string(),
                    );
                }
                self.check_condition(cond, sym);
                self.check_expr(cond, sym);
                self.check_stmt_sequence(&body.stmts, dirs, sym, ranged, expected_return);
            }
            Stmt::Expr(e) => {
                self.check_no_effect(e);
                if matches!(
                    e,
                    Expr::Path(path)
                        if path.segments.len() == 1
                            && matches!(path.segments[0].text.as_str(), "continue" | "break")
                ) {
                    return;
                }
                self.check_stimulus_context(e);
                // The literal of `await 5ns;`, or of `await c for 5ns;`.
                if let Expr::Call { callee, args, .. } = e {
                    let awaits = matches!(callee.as_ref(), Expr::Path(path)
                        if path.segments.len() == 1 && path.segments[0].text == "await");
                    if let Some(delay) = args.last().filter(|_| awaits) {
                        self.note_delay(delay);
                    }
                }
                self.check_expr(e, sym);
                // `write!(s, "..");` assigns the `String` it appends to
                // (`lower_tuples` makes it that): `s` must be a place that
                // takes one.
                if let Some(target) = write_target(e) {
                    if self.is_string(&self.type_of(target, sym)) {
                        let appended = Stmt::Assign {
                            label: None,
                            target: target.clone(),
                            value: format_call(expr_span(e), String::new(), Vec::new()),
                            after: None,
                            span: expr_span(e),
                        };
                        self.check_stmt(&appended, dirs, sym, ranged, expected_return);
                    }
                }
            }
            Stmt::Return { value, span } => {
                if let Some(v) = value {
                    self.check_expr(v, sym);
                }
                if !self.in_fn_body.get() {
                    self.error_with_help(
                        codes::INVALID_METHOD_CALL,
                        *span,
                        "`return` outside a function".to_string(),
                        "an entity body describes hardware that is always active, so there \
                         is nothing to return from — lowering used to drop this statement \
                         silently"
                            .to_string(),
                    );
                } else {
                    if let (Some(expected), Some(value)) = (expected_return, value) {
                        self.type_literals(expected, value, LiteralSite::Typed, sym);
                        let declared = (self.current_fn.get())
                            .and_then(|id| self.declarations.module_function(id))
                            .and_then(|function| function.ret.as_ref());
                        if let Some(declared) = declared {
                            self.check_value_range(declared, value);
                        }
                        if self.check_struct_literal_for_ty(expected, value, sym)
                            || self.report_bitless_concat(expected, value, sym)
                        {
                            return;
                        }
                    }
                    match (expected_return, value) {
                        (Some(expected), Some(value))
                            if !matches!(expected, Ty::Error)
                                && !self.site_assignable(expected, value, sym) =>
                        {
                            let actual = self.stored_type(expected, value, sym);
                            let message = format!(
                                "cannot return {} from a function declared to return {}",
                                self.ty_display(&actual),
                                self.ty_display(expected)
                            );
                            let help = format!(
                                "return a {}, or convert the value explicitly",
                                self.ty_display(expected)
                            );
                            self.report_store_mismatch(message, expected, value, Some(help), sym);
                        }
                        (Some(expected), None) if !matches!(expected, Ty::Error) => {
                            self.error(
                                codes::TYPE_MISMATCH,
                                *span,
                                format!(
                                    "this function must return a {} value",
                                    self.ty_display(expected)
                                ),
                            );
                        }
                        (None, Some(value)) => {
                            self.error(
                                codes::TYPE_MISMATCH,
                                expr_span(value),
                                "this function has no declared return type".to_string(),
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// A statement expression that is not a call cannot do anything: siox has
    /// no side-effecting operators, so `x;` and `a + 1;` compute a value and
    /// discard it. Lowering's catch-all dropped every non-call shape without a
    /// word, so a misspelled name compiled clean — and `continue;`, a Rust
    /// habit siox does not have, looked accepted while a `for` body ran every
    /// iteration anyway. (`break;` was at least a parse error.)
    pub(super) fn check_no_effect(&mut self, e: &Expr) {
        if matches!(e, Expr::Call { .. }) {
            return;
        }
        let loop_keyword = matches!(e, Expr::Path(p) if p.segments.len() == 1
            && matches!(p.segments[0].text.as_str(), "continue" | "break"));
        let help = if loop_keyword {
            "siox has no loop control — a `for` is unrolled at elaboration, so \
             every iteration exists in the hardware. Guard the body with an \
             `if` instead"
        } else {
            "a statement has an effect only if it assigns (`y = ...`) or calls \
             something (`assert!(...)`, `s.send(v)`)"
        };
        self.error_with_help(
            codes::NO_EFFECT_STATEMENT,
            crate::syntax::ast::expr_span(e),
            "this statement has no effect".to_string(),
            help.to_string(),
        );
    }

    /// One copy per specialization is not built yet; a shared copy would mix
    /// specializations of different widths.
    pub(super) fn reject_generic_static(&mut self, l: &LetDecl) {
        self.error_with_help(
            codes::UNSUPPORTED_EXPR,
            l.span,
            "`static let` in a generic function is not supported yet".to_string(),
            "each specialization needs its own copy; move the state into a non-generic \
             function or a process"
                .to_string(),
        );
    }

    /// A `static let` keeps its value between activations and calls, so its
    /// initializer runs once and must be a constant. One copy per function
    /// is not yet split per generic specialization, and a hardware function's
    /// register (one for the whole design) is not built yet: both are
    /// reported rather than miscompiled. A hardware process's becomes its
    /// register before resolution (`syntax::macros::hardware_statics`).
    pub(super) fn check_static_let(&mut self, l: &LetDecl) {
        if self.in_fn_body.get() {
            if self.in_generic_scope.get() {
                self.reject_generic_static(l);
            }
            // Until hardware lowering builds its register, a hardware call
            // reports `f reaches static let`.
            if let Some(current) = self.current_fn.get() {
                self.testbench_only_fns
                    .borrow_mut()
                    .insert(current, "static let".to_string());
            }
        } else if !self.in_testbench.get() {
            self.error_with_help(
                codes::UNSUPPORTED_EXPR,
                l.span,
                "`static let` in a process inside a generate block is not supported yet"
                    .to_string(),
                "keep the state in an entity-body `let` written from a clocked process".to_string(),
            );
        }
        let Some(value) = &l.value else {
            return;
        };
        let mut offending = None;
        let resolved = self.resolved;
        crate::syntax::walk::walk_expr(&mut value.clone(), &mut |e| {
            if offending.is_some() {
                return false;
            }
            match e {
                Expr::Path(path) => {
                    if resolved
                        .resolved(path.span)
                        .and_then(|id| resolved.kind_of(id))
                        == Some(DefKind::Local)
                    {
                        offending = Some(path.span);
                    }
                }
                Expr::Call { callee, span, .. } => {
                    if let Expr::Path(path) = callee.as_ref() {
                        if let [segment] = path.segments.as_slice() {
                            if matches!(
                                segment.text.as_str(),
                                "rand" | "randint" | "uniform" | "read" | "exists" | "seed"
                            ) && self.function_id(path).is_none()
                            {
                                offending = Some(*span);
                            }
                        }
                    }
                }
                _ => {}
            }
            true
        });
        if let Some(span) = offending {
            self.error_with_help(
                codes::NON_CONSTANT_INITIALIZER,
                span,
                "a `static let` initializer must be a constant".to_string(),
                "it runs once, before the first activation or call: use a literal or a \
                 `const`, and assign the run-time value in the body"
                    .to_string(),
            );
        }
    }

    /// `await`, `assert!`, `print!` and `warn!` drive and observe a simulation;
    /// an entity body describes hardware that is always active and has no
    /// stimulus to run. Lowering handles them only in a testbench and its
    /// catch-all dropped them elsewhere, so an assertion written into a design
    /// silently never ran.
    /// `x = v after 1ns;` schedules a signal's update; a `let` declared in
    /// the process or function has no update to delay. It passed the checker
    /// and failed native codegen (#473). A parameter aliases the caller's
    /// place, which may be a signal, so it may be delayed.
    /// `x op= e` is parsed as `x = x op e` with the target copied, spans and
    /// all, so a call inside the target (`arr[next()] += 1`) ran twice:
    /// once for the read and once for the write, with any side effect
    /// doubled and possibly two different places (#458). It is reported.
    // ponytail: binding the place once would need a typed temporary the
    // parser cannot name; bind the index to a `let` first.
    fn check_compound_target(&mut self, target: &Expr, value: &Expr) {
        let Expr::Binary { lhs, .. } = value else {
            return;
        };
        if expr_span(lhs) != expr_span(target) {
            return;
        }
        fn has_call(e: &Expr) -> bool {
            match e {
                Expr::Call { .. } => true,
                Expr::Index { base, index, .. } => has_call(base) || has_call(index),
                Expr::Field { base, .. } => has_call(base),
                Expr::Binary { lhs, rhs, .. } => has_call(lhs) || has_call(rhs),
                Expr::Unary { rhs, .. } => has_call(rhs),
                _ => false,
            }
        }
        if has_call(target) {
            self.error_with_help(
                codes::UNSUPPORTED_EXPR,
                expr_span(target),
                format!(
                    "`{}` calls a function in a compound assignment's target, which \
                     would run it twice",
                    crate::syntax::pretty::expr_string(target)
                ),
                "bind the index first: `let i: integer = f(); arr[i] += 1;`".to_string(),
            );
        }
    }

    fn check_delayed_target(&mut self, target: &Expr) {
        let mut root = target;
        while let Expr::Field { base, .. } | Expr::Index { base, .. } = root {
            root = base;
        }
        let Expr::Path(path) = root else {
            return;
        };
        if self.is_body_variable(path) {
            self.error_with_help(
                codes::INVALID_ASSIGN_TARGET,
                expr_span(target),
                format!(
                    "`{}` is a variable of this body, so `after` has no update to delay",
                    crate::syntax::pretty::expr_string(target)
                ),
                "assign it directly, or delay a signal: `after` schedules a signal's update"
                    .to_string(),
            );
        }
    }

    /// `after` schedules stimulus: hardware has no delayed assignment, so
    /// only a testbench, or a function it calls, writes one.
    fn check_delay_context(&mut self, span: Span) {
        if self.in_testbench.get() {
            return;
        }
        if self.in_fn_body.get() {
            if let Some(current) = self.current_fn.get() {
                self.testbench_only_fns
                    .borrow_mut()
                    .insert(current, "after".to_string());
            }
            return;
        }
        self.error(
            codes::TYPE_MISMATCH,
            span,
            "`after` delays are only allowed in #[test] testbenches (Phase 1)".to_string(),
        );
    }

    pub(super) fn check_stimulus_context(&mut self, e: &Expr) {
        if self.in_testbench.get() {
            return;
        }
        let Expr::Call { callee, span, .. } = e else {
            return;
        };
        let Expr::Path(p) = callee.as_ref() else {
            return;
        };
        let name = match p.segments.as_slice() {
            [seg] => seg.text.as_str(),
            _ => return,
        };
        if !matches!(
            name,
            "await"
                | "wait"
                | "assert"
                | "assert_eq"
                | "assert_ne"
                | "print"
                | "warn"
                | "stop"
                | "finish"
        ) || self.function_id(p).is_some()
        {
            return;
        }
        // In a function, the stimulus makes the function testbench-only: a
        // hardware call to it is reported where it is made (#384).
        if self.in_fn_body.get() {
            if let Some(current) = self.current_fn.get() {
                self.testbench_only_fns
                    .borrow_mut()
                    .insert(current, name.to_string());
            }
            return;
        }
        self.error_with_help(
            codes::INVALID_METHOD_CALL,
            *span,
            format!("`{name}` is only available in a testbench"),
            "an entity body describes hardware that is always active — put stimulus and \
             checks in a `#[test]` entity, which drives this one"
                .to_string(),
        );
    }

    /// Type-check an `if` chain and its branches.
    pub(super) fn check_if(
        &mut self,
        i: &IfStmt,
        dirs: &PortDirs,
        sym: &HashMap<String, Ty>,
        ranged: &HashMap<String, (i64, i64)>,
        expected_return: Option<&Ty>,
    ) {
        self.check_condition(&i.cond, sym);
        self.check_expr(&i.cond, sym);
        self.check_branch(&i.cond, false, |checker| {
            checker.check_stmt_sequence(&i.then.stmts, dirs, sym, ranged, expected_return)
        });
        self.check_branch(&i.cond, true, |checker| match i.else_.as_deref() {
            Some(ElseBranch::Block(b)) => {
                checker.check_stmt_sequence(&b.stmts, dirs, sym, ranged, expected_return)
            }
            Some(ElseBranch::If(inner)) => {
                checker.check_if(inner, dirs, sym, ranged, expected_return)
            }
            None => {}
        });
    }

    /// A condition's type must implement `Boolean` (spec 3.16, generalized).
    /// `Bit`/`Bool` have built-in impls; user types opt in with `impl Boolean
    /// for T`; `Logic` has none, so it still requires an explicit comparison.
    /// An unknown (`Error`) condition type is skipped to avoid false positives.
    pub(super) fn check_condition(&mut self, cond: &Expr, sym: &HashMap<String, Ty>) {
        let ty = self.type_of(cond, sym);
        if matches!(ty, Ty::Void) {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(cond),
                "a procedure call has no value and cannot be used as a condition".to_string(),
            );
            return;
        }
        let Some(name) = self.type_kind_name(&ty) else {
            return;
        };
        if !self.implements_role(&ty, "boolean") {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(cond),
                format!(
                    "`{name}` cannot be used directly as a condition; \
                     compare it explicitly (e.g. `== '1'`) or `impl Boolean for {name}`"
                ),
            );
        }
    }
}

/// The places a tuple assignment target writes, nested tuples flattened and
/// `_` positions left out.
pub(super) fn tuple_target_leaves(target: &Expr) -> Vec<&Expr> {
    match target {
        Expr::Tuple { elems, .. } => elems.iter().flat_map(tuple_target_leaves).collect(),
        Expr::Path(path) if path.segments.len() == 1 && path.segments[0].text == "_" => Vec::new(),
        place => vec![place],
    }
}

impl Checker<'_> {
    /// `let u: unsigned;`: a vector family with no width and no initializer
    /// to take one from has no storage; it failed in native lowering (#570).
    /// A `signal` (an entity's `let`) needs its width written even with an
    /// initializer: a process local takes its initializer's, but a signal
    /// with one failed in native lowering and was "not a constant" in
    /// hardware (#581).
    pub(super) fn report_unsized_vector(
        &mut self,
        written: &crate::syntax::ast::Type,
        name: &crate::syntax::ast::Ident,
        signal: bool,
    ) {
        // Only a bare name: a width written as a constant or a generic
        // argument (`unsigned<N>`, `Word<8>`) is settled later.
        if !matches!(written, crate::syntax::ast::Type::Path(_)) {
            return;
        }
        // An alias of a sized application (`type T8 = Tagged<8>;`) has its
        // width written there.
        if self
            .declarations
            .normalize_type(written)
            .is_some_and(|aliased| !matches!(aliased.as_ref(), crate::syntax::ast::Type::Path(_)))
        {
            return;
        }
        // A family itself (`unsigned`, over `[Logic]`), or an alias of one,
        // has no width; a newtype of a sized one (`struct Outer(Inner)`)
        // has its base's, which its checked type carries (#604, #711).
        let ty = &self.ast_ty(written);
        if let Ty::Array {
            len: 0,
            family: Some(_),
            ..
        } = ty
        {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                name.span,
                format!(
                    "unconstrained vector type for `{}`: its width must be set{}",
                    name.text,
                    if signal {
                        " in a signal's declaration"
                    } else {
                        ""
                    }
                ),
                format!(
                    "give it a width, e.g. `{}: {}<8>`{}",
                    name.text,
                    self.ty_name(ty),
                    if signal { "" } else { ", or an initializer" }
                ),
            );
        }
    }
}

impl Checker<'_> {
    /// `let v: Sink;` for `view Sink for Stream`: the applied type writes the
    /// struct first, `Stream Sink`. Alone, the view passed as a type and had
    /// no layout (#960).
    fn report_bare_view(&mut self, written: &crate::syntax::ast::Type) {
        let head = match written {
            crate::syntax::ast::Type::Generic { base, .. } => base.as_ref(),
            crate::syntax::ast::Type::Indexed { base, .. } => return self.report_bare_view(base),
            other => other,
        };
        let crate::syntax::ast::Type::Path(path) = head else {
            return;
        };
        let Some(view) = self
            .resolved
            .resolved(path.span)
            .and_then(|id| self.declarations.view(id))
        else {
            return;
        };
        let name = &view.name.text;
        let backing = crate::syntax::pretty::type_str(&view.target);
        self.error_with_help(
            codes::TYPE_MISMATCH,
            path.span,
            format!("`{name}` is a view, not a type of its own"),
            format!("write the struct it is a view of first: `{backing} {name}`"),
        );
    }

    /// `let b: Box;` or `b: Box in` for `struct Box<T>`: a declared type
    /// names its arguments; bare, the struct had no layout and native code
    /// generation failed (#575).
    pub(super) fn report_bare_generic(&mut self, written: &crate::syntax::ast::Type) {
        self.report_bare_view(written);
        let crate::syntax::ast::Type::Path(path) = written else {
            return;
        };
        let Some(normalized) = self.declarations.normalize_type(written) else {
            return;
        };
        if !matches!(normalized.as_ref(), crate::syntax::ast::Type::Path(_)) {
            return;
        }
        let Some((_, structure)) = self.declarations.structure_for_type(normalized.as_ref()) else {
            return;
        };
        let count = structure.params.params.len();
        if count == 0 {
            return;
        }
        let name = path.segments.last().map_or("", |s| s.text.as_str());
        self.error(
            codes::TYPE_MISMATCH,
            path.span,
            format!("`{name}` takes {count} generic argument(s), but 0 were given"),
        );
    }
}

impl Checker<'_> {
    /// Whether `path` names a variable of the process or function body being
    /// checked: declared inside it, so it has no driver, event or history.
    pub(super) fn is_body_variable(&self, path: &Path) -> bool {
        let (Some(body), Some(declared)) = (
            self.body_span.get(),
            self.resolved
                .resolved(path.span)
                .and_then(|id| self.resolved.def(id))
                .and_then(|definition| definition.span),
        ) else {
            return false;
        };
        declared.file == body.file && body.start <= declared.start && declared.end <= body.end
    }

    /// `a::event`, `a::old` or `a.rising()` on a body variable: a variable has
    /// no change in a delta cycle to read. It passed and failed native
    /// lowering (#563).
    pub(super) fn report_variable_edge(&mut self, base: &Expr, what: &str, span: Span) {
        let Expr::Path(path) = base else {
            return;
        };
        if !self.is_body_variable(path) {
            return;
        }
        self.error_with_help(
            codes::INVALID_ATTR_TARGET,
            span,
            format!(
                "`{}` is a variable of this body, so {what} has no change to read",
                crate::syntax::pretty::expr_string(base)
            ),
            "edges and history belong to signals and ports: declare it as a signal".to_string(),
        );
    }
}

impl Checker<'_> {
    /// Whether the method `base.field()` calls reads a signal's change.
    pub(super) fn reads_change(
        &self,
        base: &Expr,
        field: &Ident,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let reads = |method: &MethodContract<'_>| {
            let mut found = false;
            crate::syntax::visit::read::function(method.function, &mut |_| {}, &mut |part| {
                found |= matches!(part, Expr::SysAttr { attr, .. } if attr.text == "event");
            });
            found
        };
        let receiver = self.type_of(base, sym);
        match self
            .receiver_method_head(base, &receiver)
            .and_then(|owner| self.method(owner, &field.text))
        {
            Some(method) => reads(&method),
            // A generic's own type: known by its instances.
            None => (self.methods.iter())
                .any(|((_, name), method)| *name == field.text && reads(method)),
        }
    }

    /// Gives each unconstrained (`[T]`) level of `ty` the length of `value`
    /// at that level, from a literal or the value's own type. Whether
    /// anything was filled.
    fn fill_lengths(&mut self, ty: &mut Ty, value: &Expr, names: &HashMap<String, Ty>) -> bool {
        let Ty::Array {
            elem,
            len,
            family: None,
            ..
        } = ty
        else {
            return false;
        };
        let mut filled = false;
        if *len == 0 {
            let inferred = match value {
                Expr::StrLit { text, .. } => text.chars().count(),
                Expr::Array { elems, .. } => elems.len(),
                Expr::Repeat { count, .. } => self.index_shape(count).0 as usize,
                _ => match self.type_of(value, names) {
                    Ty::Array { len, .. } => len as usize,
                    _ => 0,
                },
            };
            if inferred != 0 {
                *len = u32::try_from(inferred).unwrap_or(u32::MAX);
                filled = true;
            }
        }
        match value {
            Expr::Repeat { value, .. } => filled |= self.fill_lengths(elem, value, names),
            Expr::Array { elems, .. } => {
                if let Some(first) = elems.first() {
                    let unconstrained = matches!(
                        elem.as_ref(),
                        Ty::Array {
                            len: 0,
                            family: None,
                            ..
                        }
                    );
                    filled |= self.fill_lengths(elem, first, names);
                    // The first row sizes the rest: `[[1, 2], [3]]` is
                    // ragged, which an array of arrays cannot be.
                    let length = |checker: &Self, e: &Expr| match e {
                        Expr::Array { elems, .. } => Some(elems.len()),
                        Expr::Repeat { count, .. } => Some(checker.index_shape(count).0 as usize),
                        Expr::StrLit { text, .. } => Some(text.chars().count()),
                        _ => None,
                    };
                    if unconstrained {
                        if let Some(expected) = length(self, first) {
                            for row in &elems[1..] {
                                if let Some(found) =
                                    length(self, row).filter(|found| *found != expected)
                                {
                                    self.error(
                                        codes::TYPE_MISMATCH,
                                        expr_span(row),
                                        format!(
                                            "this row has {found} element(s), the first has {expected}: the rows of an array of arrays are one length"
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Expr::StrLit { .. } => {}
            _ => {
                if let Ty::Array { elem: inner, .. } = self.type_of(value, names) {
                    filled |= Self::fill_from_type(elem, &inner);
                }
            }
        }
        filled
    }

    /// `fill_lengths` from a value's type alone.
    fn fill_from_type(ty: &mut Ty, value: &Ty) -> bool {
        match (ty, value) {
            (
                Ty::Array {
                    elem,
                    len,
                    family: None,
                    ..
                },
                Ty::Array {
                    elem: inner,
                    len: value_len,
                    ..
                },
            ) => {
                let mut filled = false;
                if *len == 0 && *value_len != 0 {
                    *len = *value_len;
                    filled = true;
                }
                Self::fill_from_type(elem, inner) || filled
            }
            _ => false,
        }
    }
}

impl Checker<'_> {
    /// The type a `for` goes over, a `Vec` as the array it is stored as. A
    /// hardware loop unrolls, so its iterable has a length fixed by its type;
    /// one that builds a scope per iteration (a generate) goes over constants,
    /// which became index loops before resolution (`syntax::generate`).
    fn loop_iterable(&mut self, iterable: &Expr, sym: &HashMap<String, Ty>) -> Ty {
        let ty = self.type_of(iterable, sym);
        let view = runtime_view(&ty, self.resolved.lang("vec"));
        if self.in_testbench.get() || self.in_fn_body.get() || ty == Ty::Error {
            return view;
        }
        let grows = view != ty || self.is_string(&ty) || self.iteration(&ty).is_some();
        if !grows && (self.in_process.get() || !matches!(view, Ty::Array { .. })) {
            return view;
        }
        let text = crate::syntax::pretty::expr_string(iterable);
        let (message, help) = if !self.in_process.get() {
            (
                format!(
                    "a hardware `for` outside a process runs over a constant range or array, \
                     not `{text}`"
                ),
                "it builds hardware for each iteration: loop over the indices and use each \
                 (`for k in 0..N - 1 { .. ARR[k] .. }`), or put the loop in a `process`",
            )
        } else {
            (
                format!(
                    "a hardware `for` runs a fixed number of times, and `{text}` (a {}) decides \
                     its length at run time",
                    self.ty_display(&ty)
                ),
                "loop over an array of fixed length (`[T; N]`) or a constant range",
            )
        };
        self.error_with_help(
            codes::UNSUPPORTED_EXPR,
            expr_span(iterable),
            message,
            help.to_string(),
        );
        Ty::Error
    }

    /// `for x in value` over a non-array `ty`: the iterator it gives
    /// (`into_iter()`'s type, or `ty` itself when it is an `Iterator`) and
    /// the item of the `Option` that iterator's `next()` returns.
    pub(super) fn iteration(&self, ty: &Ty) -> Option<(Ty, Ty)> {
        if !matches!(ty, Ty::Named(..)) {
            return None;
        }
        let returns = |ty: &Ty, method: &str| {
            let head = self.method_head(ty)?;
            let contract = self.method(head, method)?;
            Some(self.ast_ty_for_method(contract.function.ret.as_ref()?, ty, contract))
        };
        let iterator = if self.implements_role(ty, "iterator") {
            ty.clone()
        } else if self.implements_role(ty, "into_iterator") {
            returns(ty, "into_iter")?
        } else {
            return None;
        };
        // `next()` returns an `Option` of the item, as the trait demands; the
        // impl's own check reports another.
        let item = match returns(&iterator, "next")? {
            Ty::Named(_, Some(arguments)) => match arguments.as_ref() {
                [(_, TypeArgument::Type(item))] => item.clone(),
                _ => Ty::Error,
            },
            _ => Ty::Error,
        };
        Some((iterator, item))
    }
}
