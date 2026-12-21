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
            literal_elements: HashMap::new(),
            promotions: HashMap::new(),
            conversions: HashMap::new(),
            covered_matches: std::collections::HashSet::new(),
            widening: std::cell::RefCell::new(HashSet::new()),
            base_dir: std::path::PathBuf::new(),
            lint_defaulted: std::collections::HashSet::new(),
            entities: HashMap::new(),
            impls: HashMap::new(),
            inherent_impls: HashMap::new(),
            trait_decls: HashMap::new(),
            implemented_traits: HashMap::new(),
            entity_params: HashMap::new(),
            enum_variants: HashMap::new(),
            enum_first_disc: HashMap::new(),
            new_defaults: HashMap::new(),
            logic_encodings: HashMap::new(),
            structs: HashMap::new(),
            views: HashMap::new(),
            view_dirs: HashMap::new(),
            enum_reprs: HashMap::new(),
            enum_bases: HashMap::new(),
            op_impls: Default::default(),
            blanket_array_impls: HashMap::new(),
            suffix_impls: HashMap::new(),
            free_fns: FunctionIndex::new(resolved),
            inline_depth: std::cell::Cell::new(0),
            inlining_methods: std::cell::RefCell::new(Vec::new()),
            meta_temps: std::cell::RefCell::new(MetaTemps::inline_only()),
            code_elements: HashMap::new(),
            composite_elements: HashMap::new(),
            composite_inputs: std::collections::HashSet::new(),
            compare_companions: HashMap::new(),
            expanding_structs: std::cell::RefCell::new(std::collections::HashSet::new()),
            depth_exceeded: std::cell::RefCell::new(Vec::new()),
            procedural_loop: std::cell::Cell::new(None),
            parametric_unknown: std::cell::Cell::new(false),
            procedural_driven: HashSet::new(),
            item_contexts: Vec::new(),
            item_facts: Vec::new(),
            standin_contexts: HashSet::new(),
            combined: HardwareDraft::default(),
            combined_contexts: HashSet::new(),
            port_aliases: HashMap::new(),
            procedural_bounds: HashSet::new(),
            endless_calls: HashSet::new(),
            source_values: std::cell::RefCell::new(source_values::SourceValues::default()),
            unresolved_names: std::cell::RefCell::new(Vec::new()),
            unfolded_constants: std::collections::HashSet::new(),
            edge_guard: std::cell::RefCell::new(None),
            block_scopes: std::cell::RefCell::new(Vec::new()),
            unsupported_exprs: std::cell::RefCell::new(Vec::new()),
            instance_array_facts: HashMap::new(),
            built_children: HashMap::new(),
            cur_instance_path: String::new(),
            unelaborated_instance_uses: std::cell::RefCell::new(Vec::new()),
            self_signal: std::cell::Cell::new(None),
            self_part: std::cell::Cell::new(None),
            param_types: std::cell::RefCell::new(HashMap::new()),
            param_integers: std::cell::RefCell::new(HashSet::new()),
            param_widths: std::cell::RefCell::new(HashMap::new()),
            local_type_saves: std::cell::RefCell::new(Vec::new()),
            source_shapes: std::cell::RefCell::new(Vec::new()),
            source_calls: Vec::new(),
            consts: HashMap::new(),
            const_values: HashMap::new(),
            const_arrays: HashMap::new(),
            const_layouts: HashMap::new(),
            folded_bits: std::cell::RefCell::new(None),
            const_array_bounds: HashMap::new(),
            consts_real: HashMap::new(),
            const_ranges: HashMap::new(),
            aliases: HashMap::new(),
            cur_env: HashMap::new(),
            cur_type_env: HashMap::new(),
            lower_stack: Vec::new(),
            plain_out_ports: Vec::new(),
            undriven_lets: Vec::new(),
            unbuilt: std::collections::HashSet::new(),
            element_of: HashMap::new(),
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
            last_ctx: 0,
            ctx_span: HashMap::new(),
            sig_type: HashMap::new(),
        }
    }

    /// Index every declaration the lowering needs -- entities, structs, enums,
    /// functions and impls -- so later lookups are by definition rather than by
    /// name.
    pub(super) fn collect(&mut self, modules: &'a [Module]) {
        let mut constant_decls = Vec::new();
        for m in modules {
            for item in &m.items {
                match item {
                    ast::Item::Entity(e) => {
                        if let Some(id) = self.resolved.declared(e.name.span) {
                            self.entities.insert(id, e);
                        }
                    }
                    ast::Item::Fn(f) => {
                        self.free_fns.insert_free(f);
                    }
                    ast::Item::ExternBlock { abi, fns, .. } => {
                        self.free_fns.insert_extern(abi, fns);
                    }
                    ast::Item::Struct(s) => {
                        self.structs
                            .insert(self.free_fns.struct_decl_key(&s.name), s);
                    }
                    ast::Item::View(v) => {
                        let target = self
                            .free_fns
                            .type_head_key(&v.target)
                            .unwrap_or_else(|| "<error>".to_string());
                        let key = format!("{}@{target}", self.free_fns.view_decl_key(&v.name));
                        self.views.insert(key.clone(), v);
                        self.view_dirs.insert(
                            key,
                            v.fields
                                .iter()
                                .map(|f| (f.name.text.clone(), f.dir))
                                .collect(),
                        );
                    }
                    // Module constants join the width environment; range
                    // constants (`const BYTE: range = 7..0`) keep their
                    // written direction. Aliases substitute during lowering.
                    ast::Item::Const(c) => {
                        constant_decls.push((self.free_fns.constant_decl_key(c), c));
                    }
                    ast::Item::Using(u) => {
                        if let ast::UsingKind::Alias { name, ty, .. } = &u.kind {
                            self.aliases
                                .insert(self.free_fns.type_alias_decl_key(name), ty.clone());
                        }
                    }
                    ast::Item::Trait(t) => {
                        self.trait_decls
                            .insert(self.free_fns.trait_decl_key(&t.name), t);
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
                                    constant_decls.push((self.free_fns.constant_decl_key(c), c));
                                }
                            }
                        }
                        if let Some(key) = self.free_fns.type_head_key(&im.target) {
                            self.inherent_impls.entry(key).or_default().push(im);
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
                        let target = self.free_fns.type_head_key(&im.target);
                        if let (Some(tr), Some(ty)) = (trait_key.as_ref(), target.as_ref()) {
                            self.implemented_traits
                                .entry(ty.clone())
                                .or_default()
                                .push(tr.clone());
                        }
                        self.register_static_fns(im);
                        if let (Some(tr), Some(ty)) = (trait_key.as_ref(), target.as_ref()) {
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
                                            self.suffix_impls
                                                .insert(symbol.clone(), (ty.clone(), f));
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
                                    let requirement = blanket_requirement(im, &self.free_fns)
                                        .unwrap_or_else(|| operator.clone());
                                    self.blanket_array_impls.insert(operator, requirement);
                                    continue;
                                }
                                for it in &im.items {
                                    if let ast::ImplItem::Fn(f) = it {
                                        self.op_impls
                                            .entry(&operator, ty.clone())
                                            .push((f, rhs_arg.clone()));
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
            .flat_map(|(ty, traits)| traits.iter().map(move |tr| (ty.clone(), tr)))
            .filter_map(|(ty, tr)| self.trait_decls.get(tr.as_str()).map(|t| (ty, *t)))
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
        self.store_codes();
        // Constants are order-independent. Keep the narrow signed value table
        // for widths/generate conditions, and a separate exact literal table
        // for signal values so a 128-bit constant never passes through i64.
        for _ in 0..=constant_decls.len() {
            let mut progressed = false;
            for (key, constant) in &constant_decls {
                let scope = self.consts.clone();
                progressed |= self.fold_const(key, constant, &scope);
            }
            if !progressed {
                break;
            }
        }
        // A constant computed by a call that never folded (a recursion that
        // does not end, past the evaluator's depth) was dropped in silence:
        // a width read from it was "unresolved", and a test did not lower
        // (#174). Say so at the constant.
        for (key, constant) in &constant_decls {
            self.report_unfolded_constant(key, constant);
        }
    }

    /// Whether `value` calls a declared function anywhere in it. A type's
    /// constructor or conversion (`ufixed(3)`, `unsigned<8>(x)`) is no such
    /// call: a constant built by one may fold where the testbench reads it
    /// and not in these tables, and is not "a call that never returned".
    fn calls_a_function(&self, value: &ast::Expr) -> bool {
        let mut found = false;
        crate::syntax::walk::walk_expr(&mut value.clone(), &mut |e: &mut ast::Expr| {
            if let ast::Expr::Call { callee, .. } = e {
                found |= self.free_fns.get(callee).is_some();
            }
            !found
        });
        found
    }

    /// A constant computed by a call that never folded (a recursion that
    /// does not end, past the evaluator's depth) was dropped in silence: a
    /// width read from it was "unresolved", a read of it "no value named",
    /// and a test did not lower (#174, #636). Say so at the constant, once,
    /// whatever its type, wherever the call sits in its value, and for an
    /// impl's constant too (#715). Folded means any table holds it or a leaf
    /// of it (`K.a`, `[M; 0]`).
    pub(super) fn report_unfolded_constant(&mut self, key: &str, constant: &ast::ConstDecl) {
        if self.has_const_leaves(key) || !self.calls_a_function(&constant.value) {
            return;
        }
        if !self.unfolded_constants.insert(constant.name.text.clone()) {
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
                // Every function knows its impl, whose parameters a method's
                // body may name (`N` of `impl<T, N: integer> Vector<T, N>`).
                self.free_fns.insert_owner(f, im);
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
        let Some(edecl) = self.entities.get(&entity_id).copied() else {
            return;
        };
        // Extern entities are black boxes.
        if edecl.is_extern {
            return;
        }
        let mut env = self.consts.clone();
        env.extend(
            self.entity_params
                .get(&entity_id)
                .cloned()
                .unwrap_or_default(),
        );
        if is_test_entity(edecl, self.resolved) {
            // A testbench: lower only its DUT instances, each per-instance under
            // the testbench path (`CounterTest.dut.*`), so two instances of one
            // entity are distinct. Stimulus statements are interpreted by the
            // runner, and testbench<->DUT connections go through the runner's
            // signal map — so no top-level connection drivers here. Its local
            // values still need concrete layouts: the native runner consumes
            // the finished IR rather than independently specializing AST
            // declarations.
            let saved_consts = self.consts.clone();
            let saved_const_values = self.const_values.clone();
            let saved_const_arrays = self.const_arrays.clone();
            let saved_consts_real = self.consts_real.clone();
            let saved_const_ranges = self.const_ranges.clone();
            self.fold_impl_constants(entity_id, &mut env);
            self.persist_testbench_layouts(entity_id, root_path, &env);
            self.lower_testbench_duts(entity_id, root_path, &env);
            self.consts = saved_consts;
            self.const_values = saved_const_values;
            self.const_arrays = saved_const_arrays;
            self.consts_real = saved_consts_real;
            self.const_ranges = saved_const_ranges;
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
                if instance_let_parts(declaration, &self.entities, self.resolved).is_some() {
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
        for im in &impls {
            for item in &im.items {
                // `let stage: [Cell; N];` in a testbench: N unconnected DUTs,
                // driven by later port writes (#290).
                if let ast::ImplItem::Let(l) = item {
                    let slots =
                        l.ty.as_ref()
                            .filter(|_| l.value.is_none())
                            .and_then(|ty| crate::elab::instance_array_slots(ty, env));
                    if let Some((base, slots)) = slots {
                        if let Some(sub) = type_def_id(base, self.resolved)
                            .filter(|id| self.entities.contains_key(id))
                        {
                            for slot in slots {
                                let sub_path = format!("{name}.{}{slot}", l.name.text);
                                let mut sub_env = self.consts.clone();
                                sub_env.extend(self.construct_params(base, sub, env));
                                let sub_tenv = self.construct_type_params(base, sub);
                                self.lower_body(
                                    sub,
                                    &sub_path,
                                    &sub_env,
                                    &sub_tenv,
                                    &HashMap::new(),
                                    false,
                                );
                            }
                            continue;
                        }
                    }
                }
                if let ast::ImplItem::Let(l) = item {
                    if let Some((cty, args)) = instance_let_parts(l, &self.entities, self.resolved)
                    {
                        if let Some(sub) = type_def_id(&cty, self.resolved) {
                            let sub_path = format!("{name}.{}", l.name.text);
                            let mut sub_env = self.consts.clone();
                            sub_env.extend(self.construct_params(&cty, sub, env));
                            let sub_tenv = self.construct_type_params(&cty, sub);
                            let sub_ports = self.lower_body(
                                sub,
                                &sub_path,
                                &sub_env,
                                &sub_tenv,
                                &HashMap::new(),
                                false,
                            );
                            for (port, value) in self.norm_conns(&args, sub) {
                                // A newtype port (`a.0[i]` leaves) wired to
                                // the value it wraps binds that value's leaves.
                                let leaf_names: Vec<&str> = sub_ports
                                    .keys()
                                    .filter_map(|name| name.strip_prefix(port.as_str()))
                                    .filter(|rest| rest.starts_with(['.', '[']))
                                    .collect();
                                let wrapped = !leaf_names.is_empty()
                                    && leaf_names.iter().all(|rest| {
                                        rest.starts_with(".0.") || rest.starts_with(".0[")
                                    });
                                let inner = wrapped
                                    .then(|| self.newtype_connection(&value).cloned())
                                    .flatten();
                                let unwrap = inner.is_some();
                                let value = inner.unwrap_or(value);
                                // A testbench place binds persistent storage
                                // to the port. A value that depends only on
                                // compile-time data is instead a canonical
                                // combinational driver. Keep expressions that
                                // read testbench storage with the stimulus
                                // adapter until Process IR owns that dataflow;
                                // attempting ordinary hardware lowering on
                                // `a + 1` here would report the testbench local
                                // `a` as an unknown hardware signal.
                                let tbname = expr_path(&value);
                                if connection_value_is_static(&value, self.resolved) {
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
                                            let expression = self.lower_for_signal(&value, signal);
                                            if !matches!(expression, Expr::Unknown) {
                                                let ctx = self.next_ctx_at(ast::expr_span(&value));
                                                self.hardware.drivers.push(Driver {
                                                    span: Some(ast::expr_span(&value)),
                                                    target: signal,
                                                    cond: None,
                                                    expr: expression,
                                                    ctx,
                                                    part: Vec::new(),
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
                                    // Read through the port's layout, any
                                    // nesting of arrays and structs (#355).
                                    let mut leaves: Vec<_> = sub_ports
                                        .iter()
                                        .filter(|(name, _)| {
                                            name.strip_prefix(&port).is_some_and(|rest| {
                                                rest.starts_with('.') || rest.starts_with('[')
                                            })
                                        })
                                        .map(|(name, &(signal, direction))| {
                                            (name.clone(), signal, direction)
                                        })
                                        .collect();
                                    leaves.sort_by(|a, b| a.0.cmp(&b.0));
                                    if let Some(values) =
                                        self.port_literal_leaves(&value, &leaves, &port)
                                    {
                                        for (name, signal, direction) in &leaves {
                                            if *direction == Some(ast::Direction::Out) {
                                                continue;
                                            }
                                            let Some(expression) = values.get(&name[port.len()..])
                                            else {
                                                continue;
                                            };
                                            let ctx = self.next_ctx_at(ast::expr_span(&value));
                                            self.hardware.drivers.push(Driver {
                                                span: Some(ast::expr_span(&value)),
                                                target: *signal,
                                                cond: None,
                                                expr: expression.clone(),
                                                ctx,
                                                part: Vec::new(),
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
                                                ctx,
                                                part: Vec::new(),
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
                                        for ((_, signal, direction), element) in
                                            leaves.into_iter().zip(elems)
                                        {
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
                                                ctx,
                                                part: Vec::new(),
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
                                        if let Some(&(_, Some(ast::Direction::Out))) =
                                            sub_ports.get(&port)
                                        {
                                            self.sink.emit(
                                                crate::diag::Diagnostic::error(format!(
                                                    "output `{port}` cannot drive a slice of a testbench signal"
                                                ))
                                                .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                                                .at(ast::expr_span(&value))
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
                                    bindings.entry(tbname).or_default().push((
                                        sig,
                                        dir,
                                        ast::expr_span(&value),
                                    ));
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
                                        .push((sig, dir, ast::expr_span(&value)));
                                }
                            }
                        }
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
                if let Some(elements) = self.code_elements.get(&outs[0].0).cloned() {
                    self.code_elements.insert(net.0, elements);
                }
                if let Some(elements) = self.composite_elements.get(&outs[0].0).cloned() {
                    self.composite_elements.insert(net.0, elements);
                }
                for &out in &outs {
                    let ctx = self.next_ctx();
                    self.hardware.drivers.push(Driver {
                        span: self.cur_span,
                        target: net,
                        cond: None,
                        expr: Expr::Current(out),
                        ctx,
                        part: Vec::new(),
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
                        ctx,
                        part: Vec::new(),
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
        name: &str,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let folded = self.fold_const_literal(name, constant, scope)
            || (!self.has_const_leaves(name) && self.fold_aggregate_const(name, constant, scope));
        if folded {
            self.insert_const_elements(name, constant, scope);
        }
        folded
    }

    /// The elements of each array of vectors or structs among a folded
    /// constant's leaves, as leaves of their own (`TABLE[0].arr[1]` beside
    /// `TABLE[0].arr`): a read of one, at a constant index or a run-time one,
    /// looks them up. They are folded whole, one leaf each.
    fn insert_const_elements(
        &mut self,
        name: &str,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) {
        /// The arrays of vectors or structs in `layout`, outer ones first,
        /// by the paths their leaves have.
        fn arrays<'l>(
            layout: &'l SourceLayout,
            path: String,
            out: &mut Vec<(String, &'l SourceLayout)>,
        ) {
            let labels = |layout: &SourceLayout| {
                (layout.index_range())
                    .map_or_else(Vec::new, |range| loop_range(range.left, range.right))
            };
            match &layout.kind {
                LayoutKind::Struct { fields, .. } => {
                    for field in fields {
                        let path = match path.is_empty() {
                            true => field.name.clone(),
                            false => format!("{path}.{}", field.name),
                        };
                        arrays(&field.layout, path, out);
                    }
                }
                LayoutKind::Array { element, .. } => {
                    for label in labels(layout) {
                        arrays(element, format!("{path}[{label}]"), out);
                    }
                }
                _ => {
                    let Some(element) = layout.composite_element() else {
                        return;
                    };
                    if !path.is_empty() {
                        out.push((path.clone(), layout));
                    }
                    for label in labels(layout) {
                        arrays(element, format!("{path}[{label}]"), out);
                    }
                }
            }
        }
        let layout = self.source_layout(&constant.ty, scope);
        let mut found = Vec::new();
        arrays(&layout, String::new(), &mut found);
        self.const_layouts.insert(name.to_owned(), layout.clone());
        let span = ast::expr_span(&constant.value);
        for (path, array) in found {
            let separator = if path.starts_with('[') { "" } else { "." };
            let key = format!("{name}{separator}{path}");
            let Some(value) = self.const_values.get(&key).cloned() else {
                continue;
            };
            let Some(Val::Fields(elements)) = self.composite_apart(&value, array, span) else {
                continue;
            };
            for (element, value) in elements {
                let separator = if element.starts_with('[') { "" } else { "." };
                self.const_values
                    .entry(format!("{key}{separator}{element}"))
                    .or_insert(value);
            }
        }
    }

    /// Whether a constant is already folded, whole or as leaves (`K.a`,
    /// `[[M; 0]; 1]`).
    pub(super) fn has_const_leaves(&self, name: &str) -> bool {
        let member = |key: &String| {
            key.strip_prefix(name).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with('.') || rest.starts_with('[')
            })
        };
        if self.consts.contains_key(name)
            || self.consts_real.contains_key(name)
            || self.const_ranges.contains_key(name)
        {
            return true;
        }
        self.const_values.keys().any(member) || self.const_arrays.keys().any(member)
    }

    /// Any other constant of an aggregate type: an alias (`P2 = P1`), a call
    /// that returns one, a nested table or a table of structs (#284, #286,
    /// #287). It is lowered as a value and kept when no leaf reads a signal.
    /// Each leaf goes where a read looks it up: `K.a` and `[[M; 0]; 1]` in the
    /// value table, and every run of scalar elements (`A`, `[M; 0]`) also as a
    /// table, which a runtime index selects from.
    fn fold_aggregate_const(
        &mut self,
        name: &str,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let stored = self.source_layout(&constant.ty, scope);
        let layout = stored.spread();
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
        let span = ast::expr_span(&constant.value);
        let value = match self.lower_shaped_source(&constant.value, &HashMap::new(), &stored) {
            // An array of vectors in one value: its elements apart.
            Val::Scalar(packed) if stored.composite_element().is_some() => self
                .composite_apart(&packed, &stored, span)
                .unwrap_or(Val::Scalar(packed)),
            value => value,
        };
        let value = self.bind_value_layout(value, layout, span);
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
        let mut tables: HashMap<String, Vec<(i64, Expr)>> = HashMap::new();
        for (leaf, value) in leaves {
            let separator = if leaf.starts_with('[') { "" } else { "." };
            let key = format!("{name}{separator}{leaf}");
            if let Some((table, label)) = key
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
            // `Const`, and was left out: `[[M; 0]; 1] + 1` named nothing (#701).
            let enumeration = self.source_values.borrow().enum_of(&value);
            let narrow = self.constant_expr(&value).and_then(|code| {
                let Some(enumeration) = enumeration else {
                    return Some(code);
                };
                self.constant_number(Some(&enumeration), code as u64)
            });
            if let Some(narrow) = narrow {
                self.consts.insert(key.clone(), narrow);
            }
            self.const_values.insert(key, value);
        }
        for (table, mut elements) in tables {
            elements.sort_by_key(|(label, _)| *label);
            // ponytail: zero-based tables only, as the table reads index by
            // position; a table over another range keeps its leaves alone.
            if elements
                .iter()
                .enumerate()
                .all(|(position, (label, _))| usize::try_from(*label) == Ok(position))
            {
                self.const_arrays.insert(
                    table,
                    elements.into_iter().map(|(_, value)| value).collect(),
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
        name: &str,
        fields: Vec<(String, ast::Expr)>,
        scope: &HashMap<String, i64>,
    ) -> bool {
        let mut folded = Vec::new();
        for (field, value) in fields {
            let Some(lowered) = self.lower_const_value(&value, scope) else {
                return false;
            };
            folded.push((
                format!("{name}.{field}"),
                self.eval_const(&value, scope),
                lowered,
            ));
        }
        for (key, narrow, lowered) in folded {
            if let Some(narrow) = narrow {
                self.consts.insert(key.clone(), narrow);
            }
            self.const_values.insert(key, lowered);
        }
        true
    }

    /// A constant of `enumeration` as the number its source gives it, which is
    /// what `consts` holds for `integer(X)`; `const_values` holds its code.
    fn constant_number(&self, enumeration: Option<&str>, code: u64) -> Option<i64> {
        let number = enumeration.map_or(code, |name| self.out.enum_number(name, code));
        i64::try_from(number).ok()
    }

    /// The constant forms written out in source: literals, tables, struct
    /// literals, aliases and table slices.
    fn fold_const_literal(
        &mut self,
        name: &str,
        constant: &ast::ConstDecl,
        scope: &HashMap<String, i64>,
    ) -> bool {
        if self.const_ranges.contains_key(name)
            || self.consts.contains_key(name)
            || self.consts_real.contains_key(name)
            || self.const_values.contains_key(name)
            || self.const_arrays.contains_key(name)
        {
            return false;
        }
        // `const OK: Bit = '1';` — a character literal is a variant of its
        // declared character-valued enum, resolved like any other variant.
        if let ast::Expr::CharLit { ch, .. } = &constant.value {
            let ty = self.free_fns.type_head_key(&constant.ty);
            if let Expr::Const(disc) = self.resolve_char_literal(ty.as_deref(), Expr::Logic(*ch)) {
                if let Some(narrow) = self.constant_number(ty.as_deref(), disc) {
                    self.consts.insert(name.to_string(), narrow);
                }
                self.const_values
                    .insert(name.to_string(), Expr::Const(disc));
                return true;
            }
        }
        if let ast::Expr::Range { lo, hi, .. } = &constant.value {
            if let (Some(left), Some(right)) =
                (self.eval_const(lo, scope), self.eval_const(hi, scope))
            {
                self.const_ranges.insert(name.to_string(), (left, right));
                return true;
            }
        } else if let ast::Expr::Array { elems, .. } = &constant.value {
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
                let (left, ascending) = match &constant.ty {
                    ast::Type::Indexed {
                        index: Some(index), ..
                    } => match index.as_ref() {
                        ast::Expr::Range { lo, hi, .. } => self
                            .eval_const(lo, scope)
                            .zip(self.eval_const(hi, scope))
                            .map(|(lo, hi)| (lo, lo <= hi))
                            .unwrap_or((0, true)),
                        _ => (0, true),
                    },
                    _ => (0, true),
                };
                for (offset, value) in values.iter().enumerate() {
                    if let (Expr::Const(word), Ok(offset)) = (value, i64::try_from(offset)) {
                        if let Some(narrow) = self.constant_number(enumeration.as_deref(), *word) {
                            let label = if ascending {
                                left + offset
                            } else {
                                left - offset
                            };
                            self.consts.insert(format!("{name}[{label}]"), narrow);
                        }
                    }
                }
                self.const_array_bounds
                    .insert(name.to_string(), (left, ascending));
                self.const_arrays.insert(name.to_string(), values);
                return true;
            }
            // A table of structs (`const SA: [S; 2] = [S { .a = 1 }, ..]`):
            // one value per element field, keyed as `SA[0].a` reads it.
            // Nothing folded it, and the read had no hardware form (#229).
            // All or nothing: leaves kept from a table that then failed
            // marked it folded, and the general path never ran for the rest
            // (#700). A spread (`..BASE`) is the general path's (#699).
            if let ast::Type::Indexed { base: element, .. } = &constant.ty {
                let mut folded = Vec::new();
                for (position, elem) in elems.iter().enumerate() {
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
                            format!("{name}[{position}].{field}"),
                            self.eval_const(&value, scope),
                            lowered,
                        ));
                    }
                }
                if !folded.is_empty() {
                    for (key, narrow, lowered) in folded {
                        if let Some(narrow) = narrow {
                            self.consts.insert(key.clone(), narrow);
                        }
                        self.const_values.insert(key, lowered);
                    }
                    return true;
                }
            }
        } else if let (ast::Expr::StrLit { text, .. }, ast::Type::Indexed { base, .. }) =
            (&constant.value, &constant.ty)
        {
            // `const S: [Char; 5] = "hello"`: a table of its characters (#243).
            if type_head_name(base) == Some("Char") {
                self.const_arrays.insert(
                    name.to_string(),
                    text.chars().map(|ch| Expr::Const(ch as u64)).collect(),
                );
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
            return self.insert_const_fields(name, fields, scope);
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
            return self.insert_const_fields(name, fields, scope);
        } else if let ast::Expr::Int { text, .. } = &constant.value {
            if text.contains('.') {
                if let Ok(value) = text.replace('_', "").parse::<f64>() {
                    self.consts_real.insert(name.to_string(), value);
                    return true;
                }
            } else if let Some(value) = integer_const(text) {
                if let Expr::Const(word) = value {
                    if let Ok(narrow) = i64::try_from(word) {
                        self.consts.insert(name.to_string(), narrow);
                    }
                    self.const_values
                        .insert(name.to_string(), Expr::Const(word));
                } else {
                    self.const_values.insert(name.to_string(), value);
                }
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
                    let ty = self.free_fns.type_head_key(&constant.ty);
                    if let Some(narrow) = self.constant_number(ty.as_deref(), disc) {
                        self.consts.insert(name.to_string(), narrow);
                    }
                    self.const_values
                        .insert(name.to_string(), Expr::Const(disc));
                    return true;
                }
            }
            if let Some(source) = self.free_fns.constant_path_key(path) {
                // `const COPY: [T; 4] = TABLE`: the same table (#261).
                if let Some(values) = self.const_arrays.get(&source).cloned() {
                    self.const_arrays.insert(name.to_string(), values);
                    return true;
                }
                if let Some(value) = self.const_values.get(&source).cloned() {
                    self.const_values.insert(name.to_string(), value);
                    return true;
                } else if let Some(&value) = self.consts.get(&source) {
                    self.consts.insert(name.to_string(), value);
                    return true;
                }
            }
        } else if let Some(folded) = self.const_table_index(&constant.value, scope) {
            // `const SUB: [T; 2] = TABLE[1..2]` / `const X: T = TABLE[1]`: part
            // of a table, which was no constant at all (#261).
            match folded {
                Ok(values) => {
                    self.const_arrays.insert(name.to_string(), values);
                }
                Err(value) => {
                    if let Expr::Const(word) = &value {
                        let ty = self.free_fns.type_head_key(&constant.ty);
                        if let Some(narrow) = self.constant_number(ty.as_deref(), *word) {
                            self.consts.insert(name.to_string(), narrow);
                        }
                    }
                    self.const_values.insert(name.to_string(), value);
                }
            }
            return true;
        } else if let Some(value) = self.lower_const_value(&constant.value, scope) {
            self.const_values.insert(name.to_string(), value);
            if let Some(narrow) = self.eval_const(&constant.value, scope) {
                self.consts.insert(name.to_string(), narrow);
            }
            return true;
        } else if let Some(value) = self.eval_const(&constant.value, scope) {
            self.consts.insert(name.to_string(), value);
            return true;
        }
        false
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
        let table = self
            .const_arrays
            .get(&self.free_fns.constant_expr_key(base)?)?;
        let element = |label: i64| table.get(usize::try_from(label).ok()?).cloned();
        match index.as_ref() {
            ast::Expr::Range { lo, hi, .. } => {
                loop_range(self.eval_const(lo, scope)?, self.eval_const(hi, scope)?)
                    .into_iter()
                    .map(element)
                    .collect::<Option<Vec<_>>>()
                    .map(Ok)
            }
            // `TABLE[2..]`: an open end is the table's own (#357).
            ast::Expr::PartialRange { lo, hi, .. } => {
                let bound = |given: &Option<Box<ast::Expr>>, open: i64| match given {
                    Some(given) => self.eval_const(given, scope),
                    None => Some(open),
                };
                let last = i64::try_from(table.len()).ok()? - 1;
                loop_range(bound(lo, 0)?, bound(hi, last)?)
                    .into_iter()
                    .map(element)
                    .collect::<Option<Vec<_>>>()
                    .map(Ok)
            }
            single => element(self.eval_const(single, scope)?).map(Err),
        }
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

    /// As [`Self::eval_const`], where plain integers give what the types do.
    pub(super) fn eval_const_exact(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<i64> {
        let call = self.source_call_constants(env);
        eval_const_exact(expression, call.as_ref().unwrap_or(env), &self.free_fns)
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
