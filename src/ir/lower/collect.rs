//! Design collection, entity traversal, and testbench layout persistence.

use super::*;

impl<'a> Lowering<'a> {
    /// Record the build facts of one instance array — its declared and
    /// populated extents — so IR diagnostics can report a partially
    /// populated array against its declaration rather than against the
    /// flattened leaves that survive elaboration.
    pub(super) fn collect_instance_array_facts(
        &mut self,
        hierarchy: &Hierarchy,
        id: crate::elab::InstanceId,
        path: &str,
    ) {
        let instance = hierarchy.instance(id);
        self.built_children.insert(
            path.to_string(),
            instance
                .children
                .iter()
                .map(|&child| hierarchy.instance(child).name.clone())
                .collect(),
        );
        if !instance.instance_arrays.is_empty() {
            self.instance_array_facts
                .insert(path.to_string(), instance.instance_arrays.clone());
        }
        for &child in &instance.children {
            let child_instance = hierarchy.instance(child);
            self.collect_instance_array_facts(
                hierarchy,
                child,
                &format!("{path}.{}", child_instance.name),
            );
        }
    }

    /// A lowering pass reporting into `sink`, over the given resolution.
    pub(super) fn new(sink: &'a mut DiagnosticSink, resolved: &'a Resolved) -> Self {
        Lowering {
            sink,
            resolved,
            expr_types: HashMap::new(),
            promotions: HashMap::new(),
            conversions: HashMap::new(),
            array_from_calls: None,
            specialized_calls: None,
            covered_matches: std::collections::HashSet::new(),
            widening: std::cell::RefCell::new(HashSet::new()),
            base_dir: std::path::PathBuf::new(),
            lint_defaulted: std::collections::HashSet::new(),
            impls: HashMap::new(),
            inherent_impls: HashMap::new(),
            implemented_traits: HashMap::new(),
            entity_params: HashMap::new(),
            explicit_defaults: HashMap::new(),
            encoded_enum_owners: Default::default(),
            op_impls: Default::default(),
            suffix_impls: HashMap::new(),
            free_fns: FunctionIndex::new(resolved),
            inline_depth: std::cell::Cell::new(0),
            inlining_methods: std::cell::RefCell::new(Vec::new()),
            meta_temps: std::cell::RefCell::new(MetaTemps::inline_only()),
            compare_companions: HashMap::new(),
            expanding_structs: std::cell::RefCell::new(std::collections::HashSet::new()),
            depth_exceeded: std::cell::RefCell::new(Vec::new()),
            procedural_loop: std::cell::Cell::new(None),
            parametric_unknown: std::cell::Cell::new(false),
            procedural_driven: HashSet::new(),
            procedural_bounds: HashSet::new(),
            source_values: std::cell::RefCell::new(source_values::SourceValues::default()),
            unresolved_names: std::cell::RefCell::new(Vec::new()),
            unfolded_constants: std::collections::HashSet::new(),
            edge_guard: std::cell::RefCell::new(None),
            block_scopes: std::cell::RefCell::new(Vec::new()),
            unsupported_exprs: std::cell::RefCell::new(Vec::new()),
            instance_array_facts: HashMap::new(),
            built_children: HashMap::new(),
            cur_instance_path: String::new(),
            self_signal: std::cell::Cell::new(None),
            param_types: std::cell::RefCell::new(HashMap::new()),
            param_integers: std::cell::RefCell::new(HashSet::new()),
            param_widths: std::cell::RefCell::new(HashMap::new()),
            local_type_saves: std::cell::RefCell::new(Vec::new()),
            source_shapes: std::cell::RefCell::new(Vec::new()),
            source_calls: Vec::new(),
            const_values: HashMap::new(),
            const_arrays: HashMap::new(),
            cur_env: HashMap::new(),
            cur_type_env: HashMap::new(),
            lower_stack: Vec::new(),
            plain_out_ports: Vec::new(),
            undriven_lets: Vec::new(),
            unbuilt: std::collections::HashSet::new(),
            element_writes: HashMap::new(),
            unused_lets: Vec::new(),
            out: Design::default(),
            hardware: HardwareDraft::default(),
            locals: HashMap::new(),
            local_enum: HashMap::new(),
            local_struct: HashMap::new(),
            local_struct_repr: HashMap::new(),
            local_char: std::collections::HashSet::new(),
            local_array: HashMap::new(),
            bad_operators: std::cell::RefCell::new(Vec::new()),
            bad_conversions: std::cell::RefCell::new(Vec::new()),
            instance_arrays: HashSet::new(),
            cur_span: None,
            reported_oob: HashSet::new(),
            reported_generated_dead_assignments: HashSet::new(),
            local_numeric: HashMap::new(),
            array_families: std::collections::HashSet::new(),
            cur_ctx: 0,
            ctx_span: HashMap::new(),
            sig_type: HashMap::new(),
        }
    }

    /// Index every declaration the lowering needs -- entities, structs, enums,
    /// functions and impls -- so later lookups are by definition rather than by
    /// name.
    pub(super) fn collect(&mut self, modules: &'a [Module]) -> Vec<(DefId, &'a ast::ConstDecl)> {
        let mut constant_decls = Vec::new();
        for m in modules {
            for item in &m.items {
                self.free_fns.insert_declaration(item);
                match item {
                    ast::Item::ExternBlock { abi, fns, .. } => {
                        self.free_fns.insert_extern(abi, fns);
                    }
                    // Module constants join the width environment; range
                    // constants (`const BYTE: range = 7..0`) keep their
                    // written direction. Aliases substitute during lowering.
                    ast::Item::Const(c) => {
                        constant_decls
                            .extend(self.free_fns.constant_decl_owner(c).map(|id| (id, c)));
                    }
                    ast::Item::Impl(im) if im.trait_.is_none() => {
                        self.register_static_fns(im);
                        // A struct's or enum's impl constants are module
                        // constants scoped by name resolution; an entity's
                        // fold per instance (`fold_impl_constants`).
                        let target_kind = type_def_id(&im.target, self.resolved)
                            .and_then(|id| self.resolved.kind_of(id));
                        if target_kind != Some(crate::resolve::DefKind::Entity) {
                            for item in &im.items {
                                if let ast::ImplItem::Const(c) = item {
                                    constant_decls.extend(
                                        self.free_fns.constant_decl_owner(c).map(|id| (id, c)),
                                    );
                                }
                            }
                        }
                        if let Some(owner) = self.free_fns.impl_owner(&im.target) {
                            self.inherent_impls.entry(owner).or_default().push(im);
                        }
                        if let Some(id) = type_def_id(&im.target, self.resolved) {
                            self.impls.entry(id).or_default().push(im);
                        }
                    }
                    // A trait impl's first fn is the operator body for
                    // `impl "+" for T` (spec 3.25); an `impl Suffix<"ns", _>
                    // for T` defines the literal suffix named by its symbol
                    // argument, its `suffix` method inlined at the use site
                    // (spec 3.24).
                    ast::Item::Impl(im) => {
                        self.free_fns.insert_conversion_impl(im);
                        let trait_path = im.trait_.as_ref();
                        let trait_key =
                            trait_path.and_then(|path| self.free_fns.trait_path_key(path));
                        if matches!(trait_key.as_deref(), Some("Index" | "IndexAssign")) {
                            self.free_fns.insert_operator_impl(im);
                        }
                        let target = self.free_fns.type_head_key(&im.target);
                        if let (Some(tr), Some(owner)) = (
                            trait_path.and_then(|path| self.resolved.resolved(path.span)),
                            self.free_fns.impl_owner(&im.target),
                        ) {
                            self.implemented_traits.entry(owner).or_default().push(tr);
                        }
                        self.register_static_fns(im);
                        if let (Some(tr), Some(_)) = (trait_key.as_ref(), target.as_ref()) {
                            if tr == "Suffix" {
                                let symbol = im.trait_args.first().and_then(|a| match a {
                                    ast::GenericArg::Positional(ast::Expr::StrLit {
                                        text, ..
                                    }) => Some(text.clone()),
                                    _ => None,
                                });
                                if let Some(symbol) = symbol {
                                    for it in &im.items {
                                        if let ast::ImplItem::Fn(f) = it {
                                            if f.name.text == "suffix" {
                                                self.suffix_impls.insert(symbol.clone(), (im, f));
                                            }
                                        }
                                    }
                                }
                            } else {
                                // An operator keys by its symbol: a named trait
                                // (`impl Add<integer, _> for T`) by its own, a
                                // `BinaryOperator<"xor", _, _>` by its first
                                // argument, and the next argument names the rhs
                                // operand type. A non-operator trait
                                // (Resolve/New/From) keys by its own name and
                                // reads its first type arg.
                                // A prefix `UnaryOperator<"flip", Out>` files
                                // under its symbol too, with no rhs operand.
                                let unary_custom = tr == "UnaryOperator";
                                let custom = tr == "BinaryOperator" || unary_custom;
                                let op_symbol = if custom {
                                    im.trait_args.first().and_then(|a| match a {
                                        ast::GenericArg::Positional(ast::Expr::StrLit {
                                            text,
                                            ..
                                        }) => Some(text.clone()),
                                        _ => None,
                                    })
                                } else {
                                    crate::syntax::ast::operator_trait_symbol(tr)
                                        .map(str::to_string)
                                };
                                let input_index = usize::from(custom);
                                let rhs_arg = (!unary_custom)
                                    .then(|| im.trait_args.get(input_index))
                                    .flatten()
                                    .and_then(|a| match a {
                                        ast::GenericArg::Positional(ast::Expr::Path(p))
                                            if crate::ir::functions::impl_type_parameter(im, p) =>
                                        {
                                            Some("*".to_string())
                                        }
                                        ast::GenericArg::PositionalType(ast::Type::Path(p))
                                            if crate::ir::functions::impl_type_parameter(im, p) =>
                                        {
                                            Some("*".to_string())
                                        }
                                        ast::GenericArg::Positional(ast::Expr::Path(p)) => {
                                            self.free_fns.type_path_key(p)
                                        }
                                        ast::GenericArg::PositionalType(ty) => {
                                            self.free_fns.trait_arg_key(ty)
                                        }
                                        _ => None,
                                    });
                                let operator = op_symbol.unwrap_or_else(|| tr.clone());
                                if is_blanket_array_impl(im) {
                                    self.free_fns.insert_operator_impl(im);
                                    continue;
                                }
                                let Some(owner) = self.free_fns.impl_owner(&im.target) else {
                                    continue;
                                };
                                for it in &im.items {
                                    if let ast::ImplItem::Fn(f) = it {
                                        self.op_impls.entry(&operator, owner).push((
                                            f,
                                            rhs_arg.clone(),
                                            im,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // A trait's `self`-less defaults are associated functions the
        // implementing type inherits, callable as `Thing::tag()`. Registering
        // them needs every trait declaration, so it waits until collection is
        // done — a trait may be written after the impl that implements it.
        let inherited: Vec<(String, &'a ast::FnDecl)> = self
            .implemented_traits
            .iter()
            .filter_map(|(owner, traits)| Some((self.free_fns.owner_key(*owner)?, traits)))
            .flat_map(|(ty, traits)| traits.iter().map(move |tr| (ty.clone(), tr)))
            .filter_map(|(ty, tr)| {
                self.free_fns
                    .declarations()
                    .trait_decl(*tr)
                    .map(|t| (ty, t))
            })
            .flat_map(|(ty, t)| {
                t.items
                    .iter()
                    .filter(|f| f.body.is_some() && !f.params.iter().any(|p| p.is_self))
                    .map(move |f| (ty.clone(), f))
            })
            .collect();
        for (ty, f) in inherited {
            // The impl's own statics went in during collection, so this only
            // supplies what it omitted.
            self.free_fns
                .insert_associated_default(format!("{ty}::{}", f.name.text), f);
        }
        constant_decls
    }

    /// Evaluate only after declaration-derived representation facts are available.
    pub(super) fn fold_module_constants(&mut self, constant_decls: &[(DefId, &ast::ConstDecl)]) {
        // Constants are order-independent. Keep the narrow signed word table
        // for widths/generate conditions, and a separate exact literal table
        // for signal values so a 128-bit constant never passes through i64.
        // Both are read by identity, so a module scope binds no names.
        let scope = HashMap::new();
        for _ in 0..=constant_decls.len() {
            let mut progressed = false;
            for (owner, constant) in constant_decls {
                progressed |= self.fold_const(*owner, constant, &scope);
            }
            if !progressed {
                break;
            }
        }
        // A constant computed by a call that never folded (a recursion that
        // does not end, past the evaluator's depth) was dropped in silence:
        // a width read from it was "unresolved", and a test did not lower
        // (#174). Say so at the constant.
        for (owner, constant) in constant_decls {
            self.report_unfolded_constant(*owner, constant, &scope);
        }
    }

    /// Whether `value` calls a declared function anywhere in it. A type's
    /// constructor or conversion (`ufixed(3)`, `unsigned<8>(x)`) is no such
    /// call: a constant built by one may fold where the testbench reads it
    /// and not in these tables, and is not "a call that never returned".
    fn calls_a_function(&self, value: &ast::Expr) -> bool {
        let mut found = false;
        crate::syntax::visit::read::expr(value, &mut |_| {}, &mut |e| {
            if let ast::Expr::Call { callee, .. } = e {
                found |= self.free_fns.get(callee).is_some();
            }
        });
        found
    }

    /// A constant computed by a call that never folded (a recursion that
    /// does not end, past the evaluator's depth) was dropped in silence: a
    /// width read from it was "unresolved", a read of it "no value named",
    /// and a test did not lower (#174, #636). Say so at the constant, once,
    /// whatever its type, wherever the call sits in its value, and for an
    /// impl's constant too (#715). Folded means any table holds it or a leaf
    /// of it (`K.a`, `M[0]`).
    pub(super) fn report_unfolded_constant(
        &mut self,
        owner: DefId,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) {
        if self.has_const_leaves(owner)
            || !self.calls_a_function(&constant.value)
            || eval_declared_const(constant, scope, &self.free_fns).is_some_and(|value| {
                self.free_fns
                    .constant_source()
                    .range_bounds(&value)
                    .is_some()
            })
        {
            return;
        }
        if !self.unfolded_constants.insert(constant.name.span) {
            return;
        }
        self.sink.emit(
            crate::diag::Diagnostic::error(format!(
                "the value of `{}` could not be computed when the design is built",
                constant.name.text
            ))
            .with_code(crate::diag::codes::NON_CONSTANT_INITIALIZER)
            .at(ast::expr_span(&constant.value))
            .help(
                "a constant is folded at compile time: the call must return for \
                 these arguments, within the evaluator's depth (a recursion that \
                 never ends cannot)",
            ),
        );
    }

    /// Register an impl's *static* associated fns (those without a `self`
    /// parameter) under a `Type::name` key, so `Unicode::code(c)` is callable
    /// in expressions through the same const-folding/inlining path as a
    /// module-level `fn`. Methods take `self` and dispatch via the receiver.
    pub(super) fn register_static_fns(&mut self, im: &'a ast::ImplDecl) {
        let Some(ty) = self.free_fns.type_head_key(&im.target) else {
            return;
        };
        for it in &im.items {
            if let ast::ImplItem::Fn(f) = it {
                if !f.params.iter().any(|p| p.is_self) {
                    self.free_fns
                        .insert_associated(format!("{ty}::{}", f.name.text), f);
                }
            }
        }
    }

    /// Lower one entity instance: its ports, state and behavior, under
    /// `root_path`.
    pub(super) fn lower_entity(&mut self, entity_id: DefId, root_path: &str) {
        let Some(edecl) = self.free_fns.entity(entity_id) else {
            return;
        };
        // Extern entities are black boxes.
        if edecl.is_extern {
            return;
        }
        let env = self
            .entity_params
            .get(&entity_id)
            .cloned()
            .unwrap_or_default();
        if is_test_entity(edecl, self.resolved) {
            // A testbench: lower only its DUT instances, each per-instance under
            // the testbench path (`CounterTest.dut.*`), so two instances of one
            // entity are distinct. Stimulus statements are interpreted by the
            // runner, and testbench<->DUT connections go through the runner's
            // signal map — so no top-level connection drivers here. Its local
            // values still need concrete layouts: the native runner consumes
            // the finished IR rather than independently specializing AST
            // declarations.
            let saved_consts = self.free_fns.constant_words.clone();
            let saved_const_values = self.const_values.clone();
            let saved_const_arrays = self.const_arrays.clone();
            self.fold_impl_constants(entity_id, &env);
            self.persist_testbench_layouts(entity_id, root_path, &env);
            self.lower_testbench_duts(entity_id, root_path, &env);
            self.free_fns.constant_words = saved_consts;
            self.const_values = saved_const_values;
            self.const_arrays = saved_const_arrays;
            return;
        }
        // A top-level DUT: signals are entity-qualified (`Counter.count`), and
        // widths come from its first instance's parameters.
        self.lower_body(
            entity_id,
            root_path,
            &env,
            &HashMap::new(),
            &HashMap::new(),
            true,
        );
    }

    /// Persist concrete layouts for testbench-owned values without creating
    /// hardware signals for them. Native execution owns their storage, while
    /// `Design` remains the authoritative source for aggregate shape, ranges,
    /// scalar families, and widths.
    pub(super) fn persist_testbench_layouts(
        &mut self,
        entity_id: DefId,
        entity: &str,
        env: &HashMap<String, i64>,
    ) {
        let impls: Vec<&ast::ImplDecl> = self.impls.get(&entity_id).cloned().unwrap_or_default();
        for im in impls {
            for item in &im.items {
                let ast::ImplItem::Let(declaration) = item else {
                    continue;
                };
                if instance_let_parts(declaration, &self.free_fns).is_some() {
                    continue;
                }
                let Some(ty) = declaration.ty.as_ref() else {
                    continue;
                };
                let layout = self.source_layout(ty, env);
                self.persist_layout_tree(entity, &declaration.name.text, &layout);
            }
        }
    }

    /// Record the source layout for a value and, recursively, its fields, so
    /// consumers can rebuild the declared shape after flattening.
    pub(super) fn persist_layout_tree(&mut self, entity: &str, name: &str, layout: &SourceLayout) {
        self.out
            .source_layouts
            .insert(format!("{entity}.{name}"), layout.clone());
        match &layout.kind {
            LayoutKind::Struct { fields, .. } => {
                for field in fields {
                    self.persist_layout_tree(
                        entity,
                        &format!("{name}.{}", field.name),
                        &field.layout,
                    );
                }
            }
            LayoutKind::Array {
                range: Some(range),
                element,
            } => {
                for index in loop_range(range.left, range.right) {
                    self.persist_layout_tree(entity, &format!("{name}[{index}]"), element);
                }
            }
            LayoutKind::Array { range: None, .. }
            | LayoutKind::Packed { .. }
            | LayoutKind::Scalar { .. }
            | LayoutKind::Opaque { .. } => {}
        }
    }

    /// Lower each `let inst: Sub = { .. }` DUT of a testbench into its own
    /// namespace `<testbench>.<inst>.*` (with the DUT's internal logic and
    /// sub-instances). Testbench storage and statements remain in Process IR;
    /// direct constant input connections become canonical drivers here.
    pub(super) fn lower_testbench_duts(
        &mut self,
        entity_id: DefId,
        name: &str,
        env: &HashMap<String, i64>,
    ) {
        let impls: Vec<&ast::ImplDecl> = self.impls.get(&entity_id).cloned().unwrap_or_default();
        // Every port a testbench name is connected to, across all DUTs — when
        // one name binds an `out` and `in` ports (a DUT feeding another, or
        // its own input), the out drives the ins as real hardware, so the
        // value propagates on every settle without runner involvement.
        let mut bindings: HashMap<
            String,
            Vec<(SignalId, Option<ast::Direction>, crate::diag::Span)>,
        > = HashMap::new();
        let mut instances = Vec::new();
        for im in &impls {
            for item in &im.items {
                match item {
                    ast::ImplItem::Let(l) => {
                        // Declared array slots exist even before port wiring.
                        if let Some(ty) = l.ty.as_ref().filter(|_| l.value.is_none()) {
                            if let Some((base, slots)) = crate::elab::instance_array_slots(
                                ty,
                                env,
                                self.free_fns.constant_source(),
                            ) {
                                if self.free_fns.entity_type_id(base).is_some() {
                                    instances.extend(slots.into_iter().map(|slot| {
                                        (format!("{}{slot}", l.name.text), base.clone(), Vec::new())
                                    }));
                                    continue;
                                }
                            }
                        }
                        if let Some((ty, args)) = instance_let_parts(l, &self.free_fns) {
                            instances.push((l.name.text.clone(), ty, args));
                        }
                    }
                    ast::ImplItem::Stmt(statement) => gather_generate(
                        statement,
                        env,
                        &crate::elab::GenPath::default(),
                        &self.free_fns,
                        &mut instances,
                    ),
                    _ => {}
                }
            }
        }
        for (instance_name, cty, args) in instances {
            if let Some(sub) = self.free_fns.entity_type_id(&cty) {
                let sub_path = format!("{name}.{instance_name}");
                let sub_env = self.construct_params(&cty, sub, env);
                let sub_tenv = self.construct_type_params(&cty, sub);
                let sub_ports =
                    self.lower_body(sub, &sub_path, &sub_env, &sub_tenv, &HashMap::new(), false);
                for (port, value) in self.norm_conns(&args, sub) {
                    let mut children = sub_ports
                        .keys()
                        .filter_map(|name| name.strip_prefix(&port))
                        .filter(|rest| rest.starts_with(['.', '[']))
                        .peekable();
                    let wrapped = !sub_ports.contains_key(&port)
                        && children.peek().is_some()
                        && children.all(|rest| rest.starts_with(".0.") || rest.starts_with(".0["));
                    let inner = wrapped.then(|| self.newtype_connection(&value)).flatten();
                    let unwrap = inner.is_some();
                    let value = inner.unwrap_or(&value);
                    // A testbench place binds persistent storage
                    // to the port. A value that depends only on
                    // compile-time data is instead a canonical
                    // combinational driver. Keep expressions that
                    // read testbench storage with the stimulus
                    // adapter until Process IR owns that dataflow;
                    // attempting ordinary hardware lowering on
                    // `a + 1` here would report the testbench local
                    // `a` as an unknown hardware signal.
                    let tbname = expr_path(value);
                    if connection_value_is_static(value, self.resolved) {
                        // A scalar input connected directly to a
                        // value is a constant combinational driver,
                        // not testbench setup. Keeping it in the
                        // canonical driver graph gives Process IR
                        // the same normalized semantics as hardware
                        // lowering. Expressions that still depend
                        // on testbench-only state lower to Unknown
                        // here and remain with the stimulus adapter
                        // until that state is canonical Process IR.
                        if let Some(&(signal, direction)) = sub_ports.get(&port) {
                            if direction != Some(ast::Direction::Out) {
                                let expression = self.lower_expr(value);
                                if !matches!(expression, Expr::Unknown) {
                                    let ctx = self.next_ctx_at(ast::expr_span(value));
                                    self.hardware.drivers.push(Driver {
                                        span: Some(ast::expr_span(value)),
                                        target: signal,
                                        cond: None,
                                        expr: expression,
                                        meta: None,
                                        ctx,
                                    });
                                }
                            }
                            continue;
                        }

                        // Composite ports have no signal at the
                        // port root. A constant aggregate still
                        // belongs in the canonical hardware graph:
                        // flatten it against the child's retained
                        // leaves instead of silently dropping it.
                        let mut leaves: Vec<_> = sub_ports
                            .iter()
                            .filter(|(name, _)| {
                                name.strip_prefix(&port).is_some_and(|rest| {
                                    rest.starts_with('.') || rest.starts_with('[')
                                })
                            })
                            .map(|(name, &(signal, direction))| (name.clone(), signal, direction))
                            .collect();
                        leaves.sort_by(|a, b| a.0.cmp(&b.0));
                        if let Some(values) = self.port_literal_leaves(value, &leaves, &port) {
                            for (name, signal, direction) in &leaves {
                                if *direction == Some(ast::Direction::Out) {
                                    continue;
                                }
                                let Some(expression) = values.get(&name[port.len()..]) else {
                                    continue;
                                };
                                let ctx = self.next_ctx_at(ast::expr_span(value));
                                self.hardware.drivers.push(Driver {
                                    span: Some(ast::expr_span(value)),
                                    target: *signal,
                                    cond: None,
                                    expr: expression.clone(),
                                    meta: None,
                                    ctx,
                                });
                            }
                            continue;
                        }
                        if let ast::Expr::Construct {
                            args, spread: None, ..
                        } = &value
                        {
                            let mut fields = HashMap::new();
                            literal_leaves(args, "", &mut fields);
                            // `sub_ports` is a `HashMap`: drive the
                            // leaves in name order, as the entity
                            // path does, so builds are identical.
                            let mut ports: Vec<_> = sub_ports.iter().collect();
                            ports.sort_by(|a, b| a.0.cmp(b.0));
                            for (name, &(signal, direction)) in ports {
                                let Some(suffix) = name.strip_prefix(&port) else {
                                    continue;
                                };
                                if direction == Some(ast::Direction::Out) {
                                    continue;
                                }
                                let Some(field) = fields.get(suffix) else {
                                    continue;
                                };
                                let expression = self.lower_expr(field);
                                if matches!(expression, Expr::Unknown) {
                                    continue;
                                }
                                let ctx = self.next_ctx_at(ast::expr_span(field));
                                self.hardware.drivers.push(Driver {
                                    span: Some(ast::expr_span(field)),
                                    target: signal,
                                    cond: None,
                                    expr: expression,
                                    meta: None,
                                    ctx,
                                });
                            }
                        } else if let ast::Expr::Array { elems, .. } = &value {
                            let prefix = format!("{port}[");
                            let mut leaves = sub_ports
                                .iter()
                                .filter_map(|(name, &(signal, direction))| {
                                    let label = name
                                        .strip_prefix(&prefix)?
                                        .strip_suffix(']')?
                                        .parse::<i64>()
                                        .ok()?;
                                    Some((label, signal, direction))
                                })
                                .collect::<Vec<_>>();
                            leaves.sort_by_key(|(label, _, _)| *label);
                            for ((_, signal, direction), element) in leaves.into_iter().zip(elems) {
                                if direction == Some(ast::Direction::Out) {
                                    continue;
                                }
                                let expression = self.lower_expr(element);
                                if matches!(expression, Expr::Unknown) {
                                    continue;
                                }
                                let ctx = self.next_ctx_at(ast::expr_span(element));
                                self.hardware.drivers.push(Driver {
                                    span: Some(ast::expr_span(element)),
                                    target: signal,
                                    cond: None,
                                    expr: expression,
                                    meta: None,
                                    ctx,
                                });
                            }
                        }
                        continue;
                    }
                    // A testbench output into a slice has no storage
                    // write to make: it read as lowering left
                    // incomplete when the test ran.
                    if let ast::Expr::Index { index, .. } = &value {
                        if matches!(
                            index.as_ref(),
                            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                        ) {
                            if let Some(&(_, Some(ast::Direction::Out))) = sub_ports.get(&port) {
                                self.sink.emit(
                                                crate::diag::Diagnostic::error(format!(
                                                    "output `{port}` cannot drive a slice of a testbench signal"
                                                ))
                                                .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                                                .at(ast::expr_span(value))
                                                .help(
                                                    "connect a whole signal of the port's width and \
                                                     slice it where it is read",
                                                ),
                                            );
                            }
                            continue;
                        }
                    }
                    let Some(tbname) = tbname else {
                        continue;
                    };
                    if let Some(&(sig, dir)) = sub_ports.get(&port) {
                        bindings
                            .entry(tbname)
                            .or_default()
                            .push((sig, dir, ast::expr_span(value)));
                        continue;
                    }
                    // A struct/bus port is not one signal: it is
                    // flattened into leaves (`bus.valid`, ...), so
                    // the scalar lookup above finds nothing and the
                    // binding used to be dropped — two testbench
                    // DUTs sharing a struct local were left
                    // unconnected, silently. Bind each leaf to the
                    // matching leaf of the testbench name.
                    // An array port's leaves are indexed
                    // (`down[2].valid`), so match `[` as well.
                    for (pname, &(sig, dir)) in sub_ports.iter() {
                        let Some(leaf) = pname
                            .strip_prefix(&port)
                            .filter(|rest| rest.starts_with(['.', '[']))
                        else {
                            continue;
                        };
                        let leaf = if unwrap { &leaf[2..] } else { leaf };
                        bindings
                            .entry(format!("{tbname}{leaf}"))
                            .or_default()
                            .push((sig, dir, ast::expr_span(value)));
                    }
                }
            }
        }
        // `bindings` is a `HashMap`; link in name order so the drivers (and
        // every Process IR value numbered after them) come out the same in
        // every build.
        let mut bindings: Vec<_> = bindings.into_iter().collect();
        bindings.sort_by(|a, b| a.0.cmp(&b.0));
        // `let c: Consumer = { .data = p.data };`: a name that is another
        // instance's port (`Top.p.data`, or a leaf of one) drives the inputs
        // bound to it, as the connection does in an entity. No `out` binds
        // that name, so the inputs were left undriven (#419).
        let by_path: HashMap<&str, SignalId> = self
            .out
            .signals
            .iter()
            .enumerate()
            .filter_map(|(index, signal)| {
                Some((signal.path.as_str(), SignalId(u32::try_from(index).ok()?)))
            })
            .collect();
        let peers: Vec<Option<SignalId>> = bindings
            .iter()
            .map(|(tbname, ports)| {
                let driven = ports
                    .iter()
                    .any(|(_, d, _)| *d == Some(ast::Direction::Out));
                (!driven && tbname.contains('.'))
                    .then(|| by_path.get(format!("{name}.{tbname}").as_str()).copied())
                    .flatten()
            })
            .collect();
        drop(by_path);
        for ((_, ports), peer) in bindings.iter_mut().zip(peers) {
            if let Some(peer) = peer {
                let span = ports.first().map(|(_, _, span)| *span);
                if let Some(span) = span {
                    ports.push((peer, Some(ast::Direction::Out), span));
                }
            }
        }
        for (tbname, ports) in &bindings {
            // A tristate net needs one shared node that folds each driver's
            // *expression*; the entity path builds one, this path has no
            // testbench signal to build it on. Connecting an `inout` here used
            // to bind nothing at all and read back high-Z, as though no one
            // were driving — report it instead of simulating a lie.
            if ports
                .iter()
                .any(|(_, d, _)| *d == Some(ast::Direction::Inout))
            {
                let span = ports
                    .iter()
                    .find(|(_, d, _)| *d == Some(ast::Direction::Inout))
                    .map(|(_, _, span)| *span)
                    .expect("an inout binding has a source span");
                self.sink.emit(
                    crate::diag::Diagnostic::error(format!(
                        "`{tbname}` connects an `inout` port between testbench instances"
                    ))
                    .with_code(crate::diag::codes::INVALID_METHOD_CALL)
                    .at(span)
                    .help(
                        "a shared tristate net is built inside an entity — wire the \
                         instances there and drive that entity from the testbench",
                    ),
                );
                continue;
            }
            let outs: Vec<SignalId> = ports
                .iter()
                .filter(|(_, d, _)| *d == Some(ast::Direction::Out))
                .map(|&(s, _, _)| s)
                .collect();
            let ins: Vec<SignalId> = ports
                .iter()
                .filter(|(_, d, _)| *d == Some(ast::Direction::In))
                .map(|&(s, _, _)| s)
                .collect();
            // Several outputs onto one testbench name share a net, which the
            // testbench reads: bound to each output in turn, the storage held
            // whichever came last, so a disabled tristate driver's `'Z'`
            // hid an enabled one's `'1'`. Each output drives the net in its
            // own context, folding through the type's Resolve (or E-P014).
            if outs.len() >= 2 {
                let template = self.out.signals[outs[0].0 as usize].clone();
                let net = SignalId(self.out.signals.len() as u32);
                let path = format!("{name}.{tbname}");
                self.out.signals.push(Signal {
                    path: path.clone(),
                    ..template
                });
                // Its type, which decides how its drivers resolve.
                if let Some(ty) = self.sig_type.get(&outs[0].0).cloned() {
                    self.sig_type.insert(net.0, ty);
                }
                if let Some(element) = self.out.array_element_enums.get(&outs[0].0).cloned() {
                    self.out.array_element_enums.insert(net.0, element);
                }
                for &out in &outs {
                    let ctx = self.next_ctx();
                    self.hardware.drivers.push(Driver {
                        span: self.cur_span,
                        target: net,
                        cond: None,
                        expr: Expr::Current(out),
                        meta: None,
                        ctx,
                    });
                }
                self.out.testbench_nets.insert(path, net);
            }
            if outs.is_empty() || ins.is_empty() {
                continue;
            }
            // Each out contributes in its own context; several outs onto one
            // name then fold through the type's Resolve (or error), exactly
            // like parallel drivers anywhere else.
            for &o in &outs {
                let ctx = self.next_ctx();
                for &i in &ins {
                    self.hardware.drivers.push(Driver {
                        span: self.cur_span,
                        target: i,
                        cond: None,
                        expr: Expr::Current(o),
                        meta: None,
                        ctx,
                    });
                }
            }
        }
    }

    /// Lower entity `ename`'s body, naming signals under `path` (the instance
    /// path — `Counter.count` at the top, `Add2.s1.a` for a sub-instance) in the
    /// width environment `env`. Sub-instances (`let s: Sub = { .p = x, .. }`) are
    /// lowered recursively under `path.s` and their port connections become
    /// drivers. Returns each port's (signal, direction) so a parent can wire to
    /// it. Runs in a fresh name scope, restoring the caller's on return.
    /// Fold one constant declaration into the constant tables, returning
    /// whether it produced a value. `scope` is what integer expressions
    /// evaluate against: module constants see the constant table, an
    /// implementation's own constants also see the entity's parameters.
    ///
    /// Shared so the two callers cannot diverge by *kind* — the first version
    /// of implementation constants folded integers only, so a `const` holding
    /// a lookup table or a real reported its own name as unknown while the
    /// module-level spelling of it worked.
    pub(super) fn fold_const(
        &mut self,
        owner: DefId,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        if self.has_const_leaves(owner) {
            return false;
        }
        if self.fold_typed_constant(owner, constant, scope) {
            return true;
        }
        let declared = self.resolve_alias(&constant.ty);
        // A written extent that has not folded yet is not an inferred extent.
        if matches!(declared, ast::Type::Indexed { index: Some(_), .. })
            && self.declared_range(declared, scope).is_none()
        {
            return false;
        }
        self.fold_const_literal(owner, constant, scope)
            || (!self.has_const_leaves(owner) && self.fold_aggregate_const(owner, constant, scope))
    }

    /// Whether a constant is already folded, whole or as leaves (`K.a`,
    /// `M[0][1]`).
    pub(super) fn has_const_leaves(&self, owner: DefId) -> bool {
        self.const_arrays.contains_key(&owner)
            || self.const_values.keys().any(|(key, _)| *key == owner)
            || self
                .free_fns
                .constant_words
                .keys()
                .any(|(key, _)| *key == owner)
    }

    /// Remove every folded fact of one constant, before an instance refolds it.
    pub(super) fn forget_constant(&mut self, owner: DefId) {
        self.const_values.retain(|(key, _), _| *key != owner);
        self.free_fns
            .constant_words
            .retain(|(key, _), _| *key != owner);
        self.const_arrays.remove(&owner);
    }

    /// Record one folded member: its exact value and, when it has one, its word.
    fn insert_const_member(&mut self, owner: DefId, member: String, value: Expr) {
        if let Some(word) = self.constant_expr(&value) {
            self.free_fns
                .constant_words
                .insert((owner, member.clone()), word);
        }
        self.const_values.insert((owner, member), value);
    }

    /// Any other constant of an aggregate type: an alias (`P2 = P1`), a call
    /// that returns one, a nested table or a table of structs (#284, #286,
    /// #287). It is lowered as a value and kept when no leaf reads a signal.
    /// Each leaf goes where a read looks it up: `K.a` and `M[0][1]` in the
    /// value table, and every run of scalar elements (`A`, `M[0]`) also as a
    /// table, which a runtime index selects from.
    fn fold_aggregate_const(
        &mut self,
        owner: DefId,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let layout = self.source_layout(&constant.ty, scope);
        if !matches!(
            layout.kind,
            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
        ) {
            return false;
        }
        // An operand not folded yet defers to the next fixed-point round, so
        // what this attempt reports about it is dropped.
        let reported = (
            self.unresolved_names.borrow().len(),
            self.unsupported_exprs.borrow().len(),
            self.depth_exceeded.borrow().len(),
            self.bad_operators.borrow().len(),
            self.bad_conversions.borrow().len(),
        );
        let value = self.lower_shaped_source(&constant.value, &HashMap::new(), &layout);
        let leaves = match value {
            Val::Fields(leaves)
                if !leaves.is_empty() && leaves.iter().all(|(_, v)| is_constant_value(v)) =>
            {
                leaves
            }
            _ => {
                self.unresolved_names.borrow_mut().truncate(reported.0);
                self.unsupported_exprs.borrow_mut().truncate(reported.1);
                self.depth_exceeded.borrow_mut().truncate(reported.2);
                self.bad_operators.borrow_mut().truncate(reported.3);
                self.bad_conversions.borrow_mut().truncate(reported.4);
                return false;
            }
        };
        self.insert_const_leaves(owner, leaves)
    }

    pub(super) fn insert_const_leaves(
        &mut self,
        owner: DefId,
        leaves: Vec<(String, Expr)>,
    ) -> bool {
        let mut tables: HashMap<String, Vec<(i64, Expr)>> = HashMap::new();
        for (leaf, value) in leaves {
            let separator = if leaf.starts_with('[') { "" } else { "." };
            let member = format!("{separator}{leaf}");
            if let Some((table, label)) = leaf
                .strip_suffix(']')
                .and_then(|rest| rest.rsplit_once('['))
                .and_then(|(table, label)| Some((table, label.parse::<i64>().ok()?)))
            {
                tables
                    .entry(table.to_string())
                    .or_default()
                    .push((label, value.clone()));
            }
            // A leaf bound through its layout is canonical, not a bare
            // `Const`, and was left out: `M[0][1] + 1` named nothing (#701).
            self.insert_const_member(owner, member, value);
        }
        for (table, elements) in tables {
            let Some(((left, _), (right, _))) = elements.first().zip(elements.last()) else {
                continue;
            };
            let bounds = (*left, *right);
            let step = if left <= right { 1 } else { -1 };
            // Sparse projections keep their leaves, not a fabricated complete array.
            if elements
                .windows(2)
                .all(|pair| pair[0].0.checked_add(step) == Some(pair[1].0))
            {
                self.const_arrays.entry(owner).or_default().insert(
                    table,
                    ConstArray::new(
                        elements.into_iter().map(|(_, value)| value).collect(),
                        Some(bounds),
                    ),
                );
            }
        }
        true
    }

    /// A struct literal's fields, each a scalar constant, or nothing: a field
    /// that is itself an aggregate (`.payload = [7, 8, 9]`) leaves the whole
    /// constant to the aggregate fold (#293).
    fn insert_const_fields(
        &mut self,
        owner: DefId,
        fields: Vec<(String, ast::Expr)>,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let mut folded = Vec::new();
        for (field, value) in fields {
            let Some(lowered) = self.lower_const_value(&value, scope) else {
                return false;
            };
            folded.push((format!(".{field}"), self.eval_const(&value, scope), lowered));
        }
        self.insert_folded(owner, folded);
        true
    }

    /// Members folded as an exact value and, separately, a narrow word.
    fn insert_folded(&mut self, owner: DefId, folded: Vec<(String, Option<i64>, Expr)>) {
        for (member, narrow, lowered) in folded {
            if let Some(narrow) = narrow {
                self.free_fns
                    .constant_words
                    .insert((owner, member.clone()), narrow);
            }
            self.const_values.insert((owner, member), lowered);
        }
    }

    /// The constant forms written out in source: literals, tables, struct
    /// literals, aliases and table slices.
    fn fold_const_literal(
        &mut self,
        owner: DefId,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let whole = (owner, String::new());
        if self.free_fns.constant_words.contains_key(&whole)
            || self.const_values.contains_key(&whole)
            || self
                .const_arrays
                .get(&owner)
                .is_some_and(|tables| tables.contains_key(""))
        {
            return false;
        }
        // Keep aliases, helper return types and enum literals in their own
        // declaration context, as the metadata evaluator does.
        let scalar = super::constant_values::EnumConstants::new(self).constant(constant);
        let scalar = match scalar {
            Some(crate::types::consteval::Value::Enum { discriminant, .. }) => Some(discriminant),
            Some(crate::types::consteval::Value::Character(ch)) => Some(ch as u64),
            _ => None,
        };
        if let Some(value) = scalar {
            if let Ok(narrow) = i64::try_from(value) {
                self.free_fns.constant_words.insert(whole.clone(), narrow);
            }
            self.const_values.insert(whole, Expr::Const(value));
            return true;
        }
        if let ast::Expr::Array { elems, .. } = &constant.value {
            // A constant lookup table. Every element has to fold, or the table
            // is left for a later round of the fixed point (an element may
            // name a constant not yet resolved).
            // Each element by the declared element type: a `Char` literal is
            // its code point, an enum's (`Logic`'s `'1'`, `Color::Red`,
            // `true`) its discriminant. Only numbers folded, and a table of
            // characters or enums had no hardware form (#243).
            let element = match &constant.ty {
                ast::Type::Indexed { base, .. } => Some(base.as_ref()),
                _ => None,
            };
            let character = element.and_then(type_head_name) == Some("Char");
            let enumeration = element.and_then(|ty| self.free_fns.type_head_key(ty));
            let values: Option<Vec<Expr>> = elems
                .iter()
                .map(|e| match e {
                    ast::Expr::CharLit { ch, .. } if character => Some(Expr::Const(*ch as u64)),
                    ast::Expr::CharLit { ch, .. } => enumeration
                        .as_deref()
                        .and_then(|en| {
                            self.enum_variant(en, &format!("'{ch}'"))
                                .or_else(|| self.enum_variant(en, &ch.to_string()))
                        })
                        .map(Expr::Const),
                    ast::Expr::Path(path) => self
                        .enum_variant_path(path)
                        .map(Expr::Const)
                        .or_else(|| self.lower_const_value(e, scope)),
                    _ => self.lower_const_value(e, scope),
                })
                .collect();
            if let Some(values) = values {
                // Each element by its label too, `WIDTHS[0]`, so a width or
                // bound written as one is a constant (#459).
                // The values run from `'left`: `[3..0]` holds 3 first, and
                // read as `0..3` its elements were reversed (#619).
                let table = self.constant_array(constant, values, scope);
                self.insert_const_array(owner, table);
                return true;
            }
            // A table of structs (`const SA: [S; 2] = [S { .a = 1 }, ..]`):
            // one value per element field, keyed as `SA[0].a` reads it.
            // Nothing folded it, and the read had no hardware form (#229).
            // All or nothing: leaves kept from a table that then failed
            // marked it folded, and the general path never ran for the rest
            // (#700). A spread (`..BASE`) is the general path's (#699).
            if let ast::Type::Indexed { base: element, .. } = &constant.ty {
                let range = self
                    .declared_range(&constant.ty, scope)
                    .map(|(left, right)| LayoutRange { left, right });
                if range.is_some_and(|range| range.len() != u64::try_from(elems.len()).ok()) {
                    return false;
                }
                let mut folded = Vec::new();
                for (position, elem) in elems.iter().enumerate() {
                    let label = match range {
                        Some(range) => range.label_at(position),
                        None => i64::try_from(position).ok(),
                    };
                    let Some(label) = label else {
                        return false;
                    };
                    let ast::Expr::Construct {
                        args, spread: None, ..
                    } = elem
                    else {
                        return false;
                    };
                    let Some(fields) = self.const_struct_fields(element, args) else {
                        return false;
                    };
                    for (field, value) in fields {
                        let Some(lowered) = self.lower_const_value(&value, scope) else {
                            return false;
                        };
                        folded.push((
                            format!("[{label}].{field}"),
                            self.eval_const(&value, scope),
                            lowered,
                        ));
                    }
                }
                if !folded.is_empty() {
                    self.insert_folded(owner, folded);
                    return true;
                }
            }
        } else if let (ast::Expr::StrLit { text, .. }, ast::Type::Indexed { base, .. }) =
            (&constant.value, &constant.ty)
        {
            // `const S: [Char; 5] = "hello"`: a table of its characters (#243).
            if type_head_name(base) == Some("Char") {
                let values = text.chars().map(|ch| Expr::Const(ch as u64)).collect();
                let table = self.constant_array(constant, values, scope);
                self.insert_const_array(owner, table);
                return true;
            }
        } else if let Some(args) = self
            .free_fns
            .type_head_key(&constant.ty)
            .and_then(|head| self.positional_struct_args(&head, &constant.value))
        {
            // `const P: Pair = { 6, 7 };` — the same constant written without
            // field names. The declared type says these braces are a struct
            // literal, so they bind by declaration order.
            let Some(fields) = self.const_struct_fields(&constant.ty, &args) else {
                return false;
            };
            return self.insert_const_fields(owner, fields, scope);
        } else if let ast::Expr::Construct {
            args, spread: None, ..
        } = &constant.value
        {
            // `const K: Pair = { .a = 4, .b = 5 };` — a struct constant is one
            // folded value per field, keyed by the dotted path a read spells.
            // Nothing folded it before, so the constant never entered any
            // table: `K.a` reported "has no hardware form" (a message about
            // runtime indices, on a source with no index) and `p = K` reported
            // `K` as an unknown name — both after stage 4 had accepted the
            // declaration with no diagnostic at all.
            let Some(fields) = self.const_struct_fields(&constant.ty, args) else {
                return false;
            };
            return self.insert_const_fields(owner, fields, scope);
        } else if let ast::Expr::Int { text, .. } = &constant.value {
            if text.contains('.') {
                if let Ok(value) = text.replace('_', "").parse::<f64>() {
                    self.const_values.insert(whole, Expr::Real(value));
                    return true;
                }
            } else if let Some(value) = integer_const(text) {
                if let Expr::Const(word) = value {
                    if let Ok(narrow) = i64::try_from(word) {
                        self.free_fns.constant_words.insert(whole.clone(), narrow);
                    }
                }
                self.const_values.insert(whole, value);
                return true;
            }
        } else if let ast::Expr::Path(path) = &constant.value {
            // `const M: Mode = Mode::Fast;` — an enum variant is a value like
            // any other. Only a single-segment path was folded, so the
            // constant never entered the tables and every read of it reported
            // the name as unknown; binding it to a signal first happened to
            // work, which is what made it look supported.
            if path.segments.len() >= 2 {
                if let Some(disc) = self.enum_variant_path(path) {
                    self.free_fns
                        .constant_words
                        .insert(whole.clone(), disc as i64);
                    self.const_values.insert(whole, Expr::Const(disc));
                    return true;
                }
            }
            if let Some(source) = self.free_fns.constant_owner(path) {
                let source = (source, String::new());
                // `const COPY: [T; 4] = TABLE`: the same table (#261).
                if let Some(table) = self.const_array_for(&constant.value) {
                    let table = self.constant_array(constant, table.values.clone(), scope);
                    self.insert_const_array(owner, table);
                    return true;
                }
                if let Some(value) = self.const_values.get(&source).cloned() {
                    self.const_values.insert(whole, value);
                    return true;
                } else if let Some(&value) = self.free_fns.constant_words.get(&source) {
                    self.free_fns.constant_words.insert(whole, value);
                    return true;
                }
            }
        } else if let Some(folded) = self.const_table_index(&constant.value, scope) {
            // `const SUB: [T; 2] = TABLE[1..2]` / `const X: T = TABLE[1]`: part
            // of a table, which was no constant at all (#261).
            match folded {
                Ok(values) => {
                    let table = self.constant_array(constant, values, scope);
                    self.insert_const_array(owner, table);
                }
                Err(value) => {
                    if let Expr::Const(word) = &value {
                        if let Ok(narrow) = i64::try_from(*word) {
                            self.free_fns.constant_words.insert(whole.clone(), narrow);
                        }
                    }
                    self.const_values.insert(whole, value);
                }
            }
            return true;
        } else if let Some(value) = self.lower_const_value(&constant.value, scope) {
            if let Some(narrow) = self.eval_const(&constant.value, scope) {
                self.free_fns.constant_words.insert(whole.clone(), narrow);
            }
            self.const_values.insert(whole, value);
            return true;
        } else if let Some(value) = self.eval_const(&constant.value, scope) {
            self.free_fns.constant_words.insert(whole, value);
            return true;
        }
        false
    }

    fn constant_array(
        &self,
        declaration: &ast::ConstDecl,
        values: Vec<Expr>,
        scope: &HashMap<String, i64>,
    ) -> ConstArray {
        let bounds = self.declared_range(self.resolve_alias(&declaration.ty), scope);
        ConstArray::new(values, bounds)
    }

    /// Width evaluation can read a labelled element regardless of how its table folded.
    fn insert_const_array(&mut self, owner: DefId, table: ConstArray) {
        for (label, value) in table.labelled() {
            if let Expr::Const(word) = value {
                if let Ok(narrow) = i64::try_from(*word) {
                    self.free_fns
                        .constant_words
                        .insert((owner, format!("[{label}]")), narrow);
                }
            }
        }
        self.const_arrays
            .entry(owner)
            .or_default()
            .insert(String::new(), table);
    }

    /// Resolve the table's source owner once; field names and labels are
    /// projections inside that specific declaration, not declaration keys.
    pub(super) fn const_array_for(&self, expression: &ast::Expr) -> Option<&ConstArray> {
        fn projection(e: &ast::Expr, resolved: &Resolved, path: &mut String) -> Option<DefId> {
            match e {
                ast::Expr::Path(root) => {
                    let owner = resolved.resolved(root.span)?;
                    (resolved.kind_of(owner) == Some(crate::resolve::DefKind::Const))
                        .then_some(owner)
                }
                ast::Expr::Field { base, field, .. } => {
                    let owner = projection(base, resolved, path)?;
                    if !path.is_empty() {
                        path.push('.');
                    }
                    path.push_str(&field.text);
                    Some(owner)
                }
                ast::Expr::Index { base, index, .. } => {
                    use std::fmt::Write as _;
                    let owner = projection(base, resolved, path)?;
                    let label = crate::types::consteval::integer(index, |_| None).ok()?;
                    write!(path, "[{label}]").ok()?;
                    Some(owner)
                }
                _ => None,
            }
        }
        let mut path = String::new();
        let owner = projection(expression, self.resolved, &mut path)?;
        self.const_arrays.get(&owner)?.get(&path)
    }

    /// A constant table indexed by constants: the elements a slice selects,
    /// in written order (`Ok`), or the one element an index picks (`Err`).
    pub(super) fn const_table_index(
        &self,
        expression: &ast::Expr,
        scope: &HashMap<String, i64>,
    ) -> Option<Result<Vec<Expr>, Expr>> {
        let ast::Expr::Index { base, index, .. } = expression else {
            return None;
        };
        let table = self.const_array_for(base)?;
        let slice = |left, right| {
            table.get(left)?;
            table.get(right)?;
            loop_range(left, right)
                .into_iter()
                .map(|label| table.get(label).cloned())
                .collect::<Option<Vec<_>>>()
                .map(Ok)
        };
        match index.as_ref() {
            ast::Expr::Range { lo, hi, .. } => {
                slice(self.eval_const(lo, scope)?, self.eval_const(hi, scope)?)
            }
            // `TABLE[2..]`: an open end is the table's own (#357).
            ast::Expr::PartialRange { lo, hi, .. } => {
                let bound = |given: &Option<Box<ast::Expr>>, open: i64| match given {
                    Some(given) => self.eval_const(given, scope),
                    None => Some(open),
                };
                let range = table.range?;
                slice(bound(lo, range.left)?, bound(hi, range.right)?)
            }
            single => table.get(self.eval_const(single, scope)?).cloned().map(Err),
        }
    }

    /// Fold control flow through the source Boolean contract, not an integer flag.
    pub(super) fn eval_condition(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<bool> {
        if let Some(env) = self.source_call_constants(env) {
            return eval_condition_fns(expression, &env, &self.free_fns, 0);
        }
        eval_condition_fns(expression, env, &self.free_fns, 0)
    }

    /// Fold a constant expression in `env`, or `None` when it is not constant.
    pub(super) fn eval_const(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<i64> {
        if let Some(env) = self.source_call_constants(env) {
            return eval_const_fns(expression, &env, &self.free_fns, 0);
        }
        eval_const_fns(expression, env, &self.free_fns, 0)
    }

    /// Bounds use the same resolved declarations and the same active instance
    /// bindings as scalar constant evaluation.
    pub(super) fn eval_index(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<EvaluatedIndex> {
        if let Some(env) = self.source_call_constants(env) {
            return eval_index_fns(expression, &env, &self.free_fns);
        }
        eval_index_fns(expression, env, &self.free_fns)
    }
}

/// Whether a testbench connection can enter the hardware driver graph without
/// reading testbench-owned runtime storage. This is deliberately conservative:
/// calls and aggregate construction remain with the Process adapter until
/// their purity and value shape are explicit in canonical IR.
fn connection_value_is_static(expression: &ast::Expr, resolved: &Resolved) -> bool {
    match expression {
        ast::Expr::Int { .. }
        | ast::Expr::SuffixLit { .. }
        | ast::Expr::BitStrLit { .. }
        | ast::Expr::CharLit { .. }
        | ast::Expr::StrLit { .. } => true,
        ast::Expr::Path(path) => resolved
            .resolved(path.span)
            .and_then(|id| resolved.kind_of(id))
            .is_some_and(|kind| {
                matches!(
                    kind,
                    crate::resolve::DefKind::Const
                        | crate::resolve::DefKind::EnumVariant
                        | crate::resolve::DefKind::Param
                )
            }),
        ast::Expr::Field { base, .. } | ast::Expr::SysAttr { base, .. } => {
            connection_value_is_static(base, resolved)
        }
        ast::Expr::Index { base, index, .. } => {
            connection_value_is_static(base, resolved)
                && connection_value_is_static(index, resolved)
        }
        ast::Expr::Range { lo, hi, .. } => {
            connection_value_is_static(lo, resolved) && connection_value_is_static(hi, resolved)
        }
        ast::Expr::PartialRange { lo, hi, .. } => {
            lo.as_deref()
                .is_none_or(|bound| connection_value_is_static(bound, resolved))
                && hi
                    .as_deref()
                    .is_none_or(|bound| connection_value_is_static(bound, resolved))
        }
        ast::Expr::Unary { rhs, .. } => connection_value_is_static(rhs, resolved),
        ast::Expr::Binary { lhs, rhs, .. } => {
            connection_value_is_static(lhs, resolved) && connection_value_is_static(rhs, resolved)
        }
        ast::Expr::IfExpr {
            cond, then, els, ..
        } => {
            connection_value_is_static(cond, resolved)
                && connection_value_is_static(then, resolved)
                && connection_value_is_static(els, resolved)
        }
        ast::Expr::Match {
            scrutinee, arms, ..
        } => {
            connection_value_is_static(scrutinee, resolved)
                && arms.iter().all(|arm| {
                    arm.value_expr()
                        .is_some_and(|value| connection_value_is_static(value, resolved))
                })
        }
        ast::Expr::Concat { parts, .. } | ast::Expr::Tuple { elems: parts, .. } => parts
            .iter()
            .all(|part| connection_value_is_static(part, resolved)),
        ast::Expr::Array { elems, .. } => elems
            .iter()
            .all(|element| connection_value_is_static(element, resolved)),
        ast::Expr::Construct {
            args, spread: None, ..
        } => args.iter().all(|field| {
            field
                .value
                .as_ref()
                .is_some_and(|value| connection_value_is_static(value, resolved))
        }),
        ast::Expr::Call { .. }
        | ast::Expr::Construct {
            spread: Some(_), ..
        } => false,
    }
}

/// Whether a lowered value needs no signal: built from literals, and from
/// canonical values that read none.
fn is_constant_value(value: &Expr) -> bool {
    match value {
        Expr::Const(_) | Expr::WideConst(_) | Expr::Real(_) | Expr::Logic(_) => true,
        Expr::Canonical { reads, .. } => reads.is_empty(),
        Expr::Unary { rhs, .. } => is_constant_value(rhs),
        Expr::Binary { lhs, rhs, .. } => is_constant_value(lhs) && is_constant_value(rhs),
        Expr::Slice { base, .. } => is_constant_value(base),
        Expr::Select { cond, then, els } => {
            is_constant_value(cond) && is_constant_value(then) && is_constant_value(els)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_array_waits_for_written_labels() {
        let mut sink = DiagnosticSink::default();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module bounds; extern \"C\" { fn endpoint() -> integer; }
             const EDGE: integer = endpoint();
             const TABLE: [integer; EDGE..1] = [3, 5];",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let ast::Item::Const(table) = modules[0].items.last().unwrap() else {
            panic!("expected a constant");
        };
        let owner = resolved.declared(table.name.span).unwrap();
        let mut lowering = Lowering::new(&mut sink, &resolved);
        let _ = lowering.collect(&modules);
        assert!(!lowering.fold_const(owner, table, &HashMap::new()));
        assert!(!lowering.has_const_leaves(owner));
    }

    #[test]
    fn constant_array_labels_keep_direction_and_reject_invalid_extents() {
        for (left, right, outside) in [
            (i64::MIN, i64::MIN + 1, i64::MAX),
            (i64::MAX, i64::MAX - 1, i64::MIN),
        ] {
            let table = ConstArray::new(vec![Expr::Const(3), Expr::Const(7)], Some((left, right)));
            assert_eq!(
                table.labelled().map(|(label, _)| label).collect::<Vec<_>>(),
                [left, right]
            );
            assert!(matches!(table.get(left), Some(Expr::Const(3))));
            assert!(matches!(table.get(right), Some(Expr::Const(7))));
            assert!(table.get(outside).is_none());
        }
        let empty = ConstArray::new(Vec::new(), None);
        assert!(empty.labelled().next().is_none());
        assert!(empty.get(0).is_none());
        let malformed = ConstArray::new(vec![Expr::Const(3)], Some((0, 1)));
        assert!(malformed.labelled().next().is_none());
        assert!(malformed.get(0).is_none());

        let mut sink = DiagnosticSink::default();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module bounds; const widths: [integer; 8..7] = [12, 6];",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let ast::Item::Const(widths) = &modules[0].items[0] else {
            panic!("expected a constant");
        };
        let owner = resolved.declared(widths.name.span).unwrap();
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering.insert_const_array(
            owner,
            ConstArray::new(vec![Expr::Const(12), Expr::Const(6)], Some((8, 7))),
        );
        assert_eq!(lowering.free_fns.constant_word(owner, "[8]"), Some(12));
        assert_eq!(lowering.free_fns.constant_word(owner, "[7]"), Some(6));
        assert_eq!(lowering.free_fns.constant_word(owner, "[0]"), None);
    }

    #[test]
    fn literal_array_of_records_fallback_uses_written_labels() {
        let source = "module records; struct Entry { pub value: integer }
            const Desc: [Entry; 5..4] = [Entry { .value = 19 }, Entry { .value = 23 }];
            const Asc: [Entry; -2..-1] = [Entry { .value = 31 }, Entry { .value = 37 }];";
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            source,
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut lowering = Lowering::new(&mut sink, &resolved);
        let constants = lowering.collect(&modules);
        for (key, declaration) in constants {
            // Deliberately enter the compatibility path, not the typed interpreter.
            assert!(lowering.fold_const_literal(key, declaration, &HashMap::new()));
            let expected = if declaration.name.text == "Desc" {
                [(5, 19), (4, 23)]
            } else {
                [(-2, 31), (-1, 37)]
            };
            for (label, value) in expected {
                assert_eq!(
                    lowering
                        .free_fns
                        .constant_word(key, &format!("[{label}].value")),
                    Some(value)
                );
            }
            assert_eq!(lowering.free_fns.constant_word(key, "[0].value"), None);
        }
    }

    #[test]
    fn constant_array_rows_follow_the_resolved_owner_and_projection() {
        let left = "module left; pub const Table: [[integer; 2]; 2] = [[1, 2], [3, 4]];";
        let right = "module right; pub const Table: [[integer; 2]; 2] = [[5, 6], [7, 8]];";
        let caller = "module caller; use Alias = right::Table;
            const A: integer = left::Table[1][0];
            const B: integer = Alias[1][0];";
        for (first, second) in [(left, right), (right, left)] {
            let mut sink = DiagnosticSink::new();
            let mut modules = [first, second, caller]
                .into_iter()
                .enumerate()
                .map(|(i, source)| {
                    crate::syntax::parse_module(crate::diag::FileId(i as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut lowering = Lowering::new(&mut sink, &resolved);
            let constants = lowering.collect(&modules);
            lowering.fold_module_constants(&constants);
            for (item, expected) in modules[2]
                .items
                .iter()
                .filter_map(|item| match item {
                    ast::Item::Const(declaration) => Some(declaration),
                    _ => None,
                })
                .zip([3, 7])
            {
                let ast::Expr::Index { base, .. } = &item.value else {
                    panic!("table read")
                };
                let row = lowering.const_array_for(base).expect("resolved table row");
                let value = row.get(0).expect("first row element");
                assert_eq!(
                    lowering.constant_expr(value),
                    Some(expected),
                    "{}",
                    item.name.text
                );
            }
        }
    }

    #[test]
    fn scalar_constant_values_keep_real_owners_aliases_and_literal_fallbacks() {
        fn real_value(lowering: &Lowering<'_>, expression: &Expr) -> Option<f64> {
            match expression {
                Expr::Real(value) => Some(*value),
                Expr::Canonical { value, .. } => {
                    let arena = lowering.source_values.borrow();
                    let mut id = *value;
                    for _ in 0..arena.ir.values.len() {
                        match &arena.ir.values.get(id.0 as usize)?.kind {
                            ProcessValueKind::Number(ProcessNumber::Real(bits)) => {
                                return Some(f64::from_bits(*bits))
                            }
                            ProcessValueKind::RawResize { operand } => id = *operand,
                            _ => return None,
                        }
                    }
                    None
                }
                _ => None,
            }
        }

        let sources = [
            "module left; pub const VALUE: real = 1.25; pub const COPY: real = VALUE;
             pub const NEG: real = -0.5; fn read() -> real { return COPY; }",
            "module right; pub const VALUE: real = 2.5; pub const COPY: real = VALUE;
             fn read() -> real { return COPY; }",
        ];
        for reverse in [false, true] {
            let mut sink = DiagnosticSink::default();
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
            if reverse {
                modules.reverse();
                for module in &mut modules {
                    module.items.reverse();
                }
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut lowering = Lowering::new(&mut sink, &resolved);
            let constants = lowering.collect(&modules);
            assert_eq!(constants.len(), 5);
            lowering.fold_module_constants(&constants);
            assert!(
                !lowering.sink.has_errors(),
                "{:?}",
                lowering.sink.diagnostics()
            );
            for module in &modules {
                let value = if module.path.segments[0].text == "left" {
                    1.25f64
                } else {
                    2.5
                };
                for item in &module.items {
                    match item {
                        ast::Item::Const(constant) => {
                            let owner = lowering.free_fns.constant_decl_owner(constant).unwrap();
                            let key = (owner, String::new());
                            assert!(lowering.has_const_leaves(owner));
                            let expected = if constant.name.text == "NEG" {
                                -0.5
                            } else {
                                value
                            };
                            assert_eq!(
                                real_value(&lowering, &lowering.const_values[&key]),
                                Some(expected)
                            );
                            if constant.name.text == "VALUE" {
                                lowering.const_values.remove(&key);
                                assert!(lowering.fold_const_literal(
                                    owner,
                                    constant,
                                    &HashMap::new()
                                ));
                                assert_eq!(
                                    real_value(&lowering, &lowering.const_values[&key]),
                                    Some(expected)
                                );
                            }
                        }
                        ast::Item::Fn(function) => {
                            let Some(ast::Stmt::Return {
                                value: Some(expression),
                                ..
                            }) = function.body.as_ref().and_then(|body| body.stmts.first())
                            else {
                                panic!("return");
                            };
                            assert_eq!(
                                real_value(&lowering, &lowering.lower_expr(expression)),
                                Some(value)
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn trait_defaults_borrow_resolved_owners_without_a_trait_name_registry() {
        let mut sources = [
            "module left;
             pub struct Token { pub value: integer }
             impl Meter for Token {}
             pub trait Meter {
                 static fn tag() -> integer { return 11; }
                 fn measure() -> integer { return 31; }
             }",
            "module right;
             pub struct Token { pub value: integer }
             impl Meter for Token {
                 static fn tag() -> integer { return 22; }
                 fn measure() -> integer { return 42; }
             }
             pub trait Meter {
                 static fn tag() -> integer { return 99; }
                 fn measure() -> integer { return 99; }
             }",
            "module client;
             use Meter = left::Meter;
             pub struct Foreign { pub value: integer }
             impl Meter for Foreign {}",
        ];
        for reversed in [false, true] {
            let mut sink = DiagnosticSink::default();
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
            crate::syntax::imports::desugar(&mut modules, &mut sink);
            if reversed {
                for module in &mut modules {
                    module.items.reverse();
                }
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut lowering = Lowering::new(&mut sink, &resolved);
            assert!(lowering.collect(&modules).is_empty());
            let mut trait_owners = Vec::new();
            for module in &modules {
                let name = module.path.segments[0].text.as_str();
                let implementation = module
                    .items
                    .iter()
                    .find_map(|item| match item {
                        ast::Item::Impl(implementation) => Some(implementation),
                        _ => None,
                    })
                    .unwrap();
                let trait_id = resolved
                    .resolved(implementation.trait_.as_ref().unwrap().span)
                    .unwrap();
                let trait_declaration = modules
                    .iter()
                    .flat_map(|module| &module.items)
                    .find_map(|item| match item {
                        ast::Item::Trait(declaration)
                            if resolved.declared(declaration.name.span) == Some(trait_id) =>
                        {
                            Some(declaration)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(std::ptr::eq(
                    lowering
                        .free_fns
                        .declarations()
                        .trait_decl(trait_id)
                        .unwrap(),
                    trait_declaration,
                ));
                trait_owners.push(trait_id);
                let key = lowering
                    .free_fns
                    .type_head_key(&implementation.target)
                    .unwrap();
                let owner = lowering
                    .free_fns
                    .impl_owner(&implementation.target)
                    .unwrap();
                assert_eq!(lowering.implemented_traits[&owner], vec![trait_id]);
                let function = |member: &str| {
                    if name == "right" {
                        implementation
                            .items
                            .iter()
                            .find_map(|item| match item {
                                ast::ImplItem::Fn(function) if function.name.text == member => {
                                    Some(function)
                                }
                                _ => None,
                            })
                            .unwrap()
                    } else {
                        trait_declaration
                            .items
                            .iter()
                            .find(|function| function.name.text == member)
                            .unwrap()
                    }
                };
                assert!(std::ptr::eq(
                    lowering.find_method(&key, "measure", None).unwrap(),
                    function("measure")
                ));
                assert!(std::ptr::eq(
                    lowering.free_fns.get_associated(&key, "tag").unwrap(),
                    function("tag")
                ));
                assert!(lowering.find_method(&key, "absent", None).is_none());
            }
            assert_eq!(trait_owners.into_iter().collect::<HashSet<_>>().len(), 2);
            drop(lowering);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            sources.reverse();
        }
    }
}
