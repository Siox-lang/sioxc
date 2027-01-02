//! Design collection, entity traversal, and testbench layout persistence.

use super::*;
use crate::types::consteval::Reason;

/// A port's leaf: its signal and direction.
type Port = (SignalId, Option<ast::Direction>);

impl<'a> Lowering<'a> {
    /// Record which children of the instance at `path`, and of those in it,
    /// elaboration built.
    pub(super) fn collect_built_children(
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
        for &child in &instance.children {
            let child_instance = hierarchy.instance(child);
            self.collect_built_children(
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
            conversions: HashMap::new(),
            specialized_calls: None,
            base_dir: std::path::PathBuf::new(),
            impls: HashMap::new(),
            implemented_traits: HashMap::new(),
            entity_params: HashMap::new(),
            start_codes: Default::default(),
            process_contexts: HashSet::new(),
            explicit_defaults: HashMap::new(),
            encoded_enum_owners: Default::default(),
            op_impls: Default::default(),
            free_fns: FunctionIndex::new(resolved),
            code_elements: HashMap::new(),
            composite_elements: HashMap::new(),
            expanding_structs: std::cell::RefCell::new(std::collections::HashSet::new()),
            parametric_unknown: std::cell::Cell::new(false),
            procedural_driven: HashSet::new(),
            item_contexts: Vec::new(),
            item_places: HashSet::new(),
            item_facts: Vec::new(),
            port_aliases: HashMap::new(),
            part_ports: Vec::new(),
            port_drivers: Default::default(),
            instance_ports: HashMap::new(),
            connected_outputs: HashMap::new(),
            procedural_bounds: HashSet::new(),
            endless_calls: HashSet::new(),
            source_values: std::cell::RefCell::new(source_values::SourceValues::default()),
            unresolved_names: std::cell::RefCell::new(Vec::new()),
            unfolded_constants: std::collections::HashSet::new(),
            unsupported_exprs: std::cell::RefCell::new(Vec::new()),
            built_children: HashMap::new(),
            cur_instance_path: String::new(),
            test_wiring: false,
            const_values: HashMap::new(),
            folded_bits: std::cell::RefCell::new(None),
            cur_env: HashMap::new(),
            cur_type_env: HashMap::new(),
            lower_stack: Vec::new(),
            plain_out_ports: Vec::new(),
            undriven_lets: Vec::new(),
            unbuilt: std::collections::HashSet::new(),
            unused_lets: Vec::new(),
            out: Design::default(),
            locals: HashMap::new(),
            local_array: HashMap::new(),
            instance_arrays: HashSet::new(),
            reported_oob: HashSet::new(),
            reported_generated_dead_assignments: HashSet::new(),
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
                            if tr != "Suffix" {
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
                                let operator = op_symbol.unwrap_or_else(|| tr.clone());
                                if is_blanket_array_impl(im) {
                                    self.free_fns.insert_operator_impl(im);
                                    continue;
                                }
                                let Some(owner) = self.free_fns.impl_owner(&im.target) else {
                                    continue;
                                };
                                let rhs_arg = (!unary_custom)
                                    .then(|| im.trait_args.get(usize::from(custom)))
                                    .flatten()
                                    .and_then(|a| self.free_fns.operator_input(im, a, owner));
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
        let inherited: Vec<(super::super::ImplOwner, &'a ast::FnDecl)> = self
            .implemented_traits
            .iter()
            .flat_map(|(ty, traits)| traits.iter().map(move |tr| (*ty, tr)))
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
                    .map(move |f| (ty, f))
            })
            .collect();
        for (ty, f) in inherited {
            // The impl's own statics went in during collection, so this only
            // supplies what it omitted.
            self.free_fns.insert_associated_default((Some(ty), None), f);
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

    /// Whether a constant that `value` names fails itself.
    fn reads_a_failed_constant(&self, value: &ast::Expr, scope: &HashMap<String, i64>) -> bool {
        let mut found = false;
        crate::syntax::visit::read::expr(value, &mut |_| {}, &mut |e| {
            if let ast::Expr::Path(path) = e {
                found |= (self.free_fns.resolved().resolved(path.span))
                    .and_then(|id| self.free_fns.declarations().constant(id))
                    .and_then(|named| declared_const_failure(named, scope, &self.free_fns))
                    .is_some_and(|reason| reason.failure().is_some());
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
        if self.has_const_leaves(owner) {
            return;
        }
        // `const FAR: integer = 1 << 64`: a kernel number errors on
        // overflow (language.md, "mathematical numbers"), never wraps.
        let reason = declared_const_failure(constant, scope, &self.free_fns);
        if matches!(reason, Some(Reason::Overflow | Reason::InvalidShift)) {
            if self.unfolded_constants.insert(constant.name.span) {
                self.sink.emit(
                    crate::diag::Diagnostic::error(format!(
                        "the value of `{}` overflows its type `{}`",
                        constant.name.text,
                        crate::syntax::pretty::type_str(&constant.ty)
                    ))
                    .with_code(crate::diag::codes::NON_CONSTANT_INITIALIZER)
                    .at(ast::expr_span(&constant.value))
                    .help(
                        "an `integer` or `natural` is an exact number: a value past \
                         its range, or a shift by its width or more, is an error. A \
                         packed word wraps at its width",
                    ),
                );
            }
            return;
        }
        if let Some(failure) = reason.and_then(Reason::failure) {
            // Not again for a constant computed from it.
            if !self.reads_a_failed_constant(&constant.value, scope)
                && self.unfolded_constants.insert(constant.name.span)
            {
                self.sink.emit(
                    crate::diag::Diagnostic::error(format!(
                        "the value of `{}` could not be computed when the design is built: {}",
                        constant.name.text, failure
                    ))
                    .with_code(crate::diag::codes::NON_CONSTANT_INITIALIZER)
                    .at(ast::expr_span(&constant.value)),
                );
            }
            return;
        }
        if !self.calls_a_function(&constant.value)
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
        let Some(owner) = self.free_fns.impl_owner(&im.target) else {
            return;
        };
        for it in &im.items {
            if let ast::ImplItem::Fn(f) = it {
                if !f.params.iter().any(|p| p.is_self) {
                    self.free_fns.insert_associated((Some(owner), None), f);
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
            self.fold_impl_constants(entity_id, &env);
            self.persist_testbench_layouts(entity_id, root_path, &env);
            self.lower_testbench_duts(entity_id, root_path, &env);
            self.free_fns.constant_words = saved_consts;
            self.const_values = saved_const_values;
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
        // Which of them are slots an array declares, by position.
        let mut declared = HashSet::new();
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
                                    declared.extend((instances.len()..).take(slots.len()));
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
        // A slot that a construction fills is that instance, not one more.
        let filled: HashSet<String> = (instances.iter().enumerate())
            .filter(|(position, _)| !declared.contains(position))
            .map(|(_, (name, _, _))| name.clone())
            .collect();
        let mut positions = 0..;
        instances.retain(|(name, _, _)| {
            let slot = positions.next().is_some_and(|at| declared.contains(&at));
            !slot || !filled.contains(name)
        });
        // The parts of the test's vectors that outputs and `inout` ports drive.
        let mut parts = Vec::new();
        for (instance_name, cty, args) in instances {
            if let Some(sub) = self.free_fns.entity_type_id(&cty) {
                let sub_path = format!("{name}.{instance_name}");
                let sub_env = self.construct_params(&cty, sub, env);
                let sub_tenv = self.construct_type_params(&cty, sub);
                let sub_ports =
                    self.lower_body(sub, &sub_path, &sub_env, &sub_tenv, &HashMap::new(), false);
                for (port, value) in self.norm_conns(&args, sub) {
                    self.connect_where_built(&sub_path, &port);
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
                    let written = &value;
                    let value = inner.unwrap_or(&value);
                    if let Some(elements) = self.sliced_numbers(name, &port, value, &sub_ports) {
                        for (tbname, (signal, direction)) in elements {
                            let binding = (signal, direction, ast::expr_span(value));
                            bindings.entry(tbname).or_default().push(binding);
                        }
                        continue;
                    }
                    // A place binds the test's storage to the port. Any other
                    // value is an assignment to the port, simulated as an
                    // entity's connection is: lowered with the test where it
                    // reads what the test declares.
                    if connection_value_is_static(value, self.resolved)
                        || !connection_is_place(value)
                        || self.is_vector_element(name, value)
                    {
                        let mut leaves: Vec<_> = (sub_ports.iter())
                            .filter(|(name, _)| {
                                (name.strip_prefix(&port)).is_some_and(|rest| {
                                    rest.is_empty() || rest.starts_with(['.', '['])
                                })
                            })
                            .map(|(name, &(signal, direction))| (name.clone(), signal, direction))
                            .collect();
                        leaves.sort_by(|a, b| a.0.cmp(&b.0));
                        let drives = |leaf: &(_, _, _)| {
                            matches!(leaf.2, Some(ast::Direction::Out | ast::Direction::Inout))
                        };
                        if self.is_vector_element(name, value) && leaves.iter().any(drives) {
                            parts.push(inouts::TestPart {
                                instance: instance_name.clone(),
                                path: sub_path.clone(),
                                port,
                                leaves,
                                value: value.clone(),
                                span: ast::expr_span(written),
                            });
                            continue;
                        }
                        // The connection is an assignment of the test's.
                        let path = std::mem::replace(&mut self.cur_instance_path, name.into());
                        let outer = std::mem::replace(&mut self.cur_env, env.clone());
                        self.test_wiring = !connection_value_is_static(value, self.resolved);
                        let span = ast::expr_span(written);
                        let place = body::port_place(&instance_name, &port, span);
                        let output = |leaf: &(_, _, _)| leaf.2 == Some(ast::Direction::Out);
                        match leaves.iter().any(output) {
                            true if matches!(value, ast::Expr::Index { .. }) => {
                                self.connect(value.clone(), place, span)
                            }
                            true => self.connect_view(&instance_name, &port, &leaves, value),
                            false if leaves.is_empty() => {}
                            false => self.connect(place, written.clone(), span),
                        }
                        self.test_wiring = false;
                        (self.cur_instance_path, self.cur_env) = (path, outer);
                        continue;
                    }
                    let tbname = expr_path(value);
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
        self.split_test_inouts(name, &mut bindings);
        self.connect_bare_assignments(&impls, name, env);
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
        let path = std::mem::replace(&mut self.cur_instance_path, name.into());
        // What processes of the test drive too is a net with a driver each.
        let driven = self.drive_test_names(&impls, name, env, &bindings, &parts);
        self.connect_test_parts(&impls, name, env, parts);
        self.reject_second_drivers(&impls, name, env, &driven);
        let several = self.drive_test_ports(&impls, name, env, &bindings);
        for (tbname, ports) in &bindings {
            if driven.contains(tbname) {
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
            // A number whose range is not the port's changes on the way as in
            // any assignment (§3.26): the name is a net of its own type, and
            // the connection copies one to the other and checks the range.
            // So does an array of structs that is one signal, and an array of
            // `Logic` on a port of `Bit`s, and a port with other drivers.
            let layout = self.out.place_layout(&format!("{name}.{tbname}")).cloned();
            let kernels = ports.iter().map(|&(port, _, span)| (port, span));
            for (port, span) in kernels.collect::<Vec<_>>() {
                self.check_kernels(port, &format!("{name}.{tbname}"), tbname, span);
            }
            let converts = |signal: &&SignalId| {
                let port = &self.out.signals[signal.0 as usize].path;
                let port = self.out.source_layouts.get(port);
                several.contains(signal)
                    || (layout.as_ref().zip(port))
                        .is_some_and(|(own, port)| source_processes::converts(own, port))
            };
            let other: Vec<SignalId> = (outs.iter().chain(&ins))
                .filter(converts)
                .copied()
                .collect();
            if let Some(layout) = layout.filter(|_| !other.is_empty()) {
                // The testbench reads the net of an output by its name. It
                // writes its own storage, which drives the net of an input.
                let net = match outs.is_empty() {
                    true => format!("{tbname}#"),
                    false => tbname.clone(),
                };
                let net = self.testbench_net(name, &net, &layout, ports[0].2);
                for &out in &outs {
                    self.next_ctx_at(ports[0].2);
                    self.connect_whole(net, out);
                }
                match outs.is_empty() {
                    true => drop(self.out.metavalue_temps.insert(net.0)),
                    false => {
                        let path = format!("{name}.{tbname}");
                        self.out.testbench_nets.insert(path, net);
                    }
                }
                // An output drives each input; else the testbench does, those
                // of its own type directly.
                let driven = if outs.is_empty() { &other } else { &ins };
                for &(port, _, span) in ports.iter().filter(|port| driven.contains(&port.0)) {
                    self.next_ctx_at(span);
                    self.connect_whole(port, net);
                    let driver = outs.is_empty().then_some(net);
                    self.out.testbench_drives.insert(port.0, driver);
                }
                continue;
            }
            // An `inout` port of the test reads the net it is a source of.
            let both = (ports.iter()).find(|(port, ..)| self.reads_part(*port));
            if let Some(&(_, _, span)) = both {
                let base = tbname.split(['.', '[']).next().unwrap_or(tbname);
                if self.refuse_written_inout(&impls, base, span) {
                    continue;
                }
            }
            // Several outputs onto one testbench name share a net, which the
            // testbench reads: bound to each output in turn, the storage held
            // whichever came last, so a disabled tristate driver's `'Z'`
            // hid an enabled one's `'1'`. Each output drives the net in its
            // own context, folding through the type's Resolve (or E-P014).
            if outs.len() >= 2 || both.is_some() {
                let template = self.out.signals[outs[0].0 as usize].clone();
                let net = SignalId(self.out.signals.len() as u32);
                let path = format!("{name}.{tbname}");
                self.out.signals.push(Signal {
                    path: path.clone(),
                    ..template
                });
                self.type_like(net, outs[0]);
                for &out in &outs {
                    self.next_ctx();
                    self.connect_whole(net, out);
                }
                self.out.testbench_nets.insert(path, net);
                if both.is_some() {
                    for &input in &ins {
                        self.next_ctx();
                        self.connect_whole(input, net);
                        self.out.testbench_drives.insert(input.0, None);
                    }
                    continue;
                }
            }
            if outs.is_empty() || ins.is_empty() {
                continue;
            }
            // Each out contributes in its own context; several outs onto one
            // name then fold through the type's Resolve (or error), exactly
            // like parallel drivers anywhere else.
            for &o in &outs {
                self.next_ctx();
                for &i in &ins {
                    self.connect_whole(i, o);
                }
            }
        }
        self.cur_instance_path = path;
    }

    /// The layout of the place `place` of the test `test`, through the fields
    /// and the elements it names.
    fn test_place_layout(&self, test: &str, place: &ast::Expr) -> Option<&SourceLayout> {
        match place {
            ast::Expr::Path(path) if path.segments.len() == 1 => {
                let name = &path.segments[0].text;
                self.out.source_layouts.get(&format!("{test}.{name}"))
            }
            ast::Expr::Field { base, field, .. } => {
                match &self.test_place_layout(test, base)?.kind {
                    LayoutKind::Struct { fields, .. } => (fields.iter())
                        .find(|member| member.name == field.text)
                        .map(|member| &member.layout),
                    _ => None,
                }
            }
            ast::Expr::Index { base, .. } => match &self.test_place_layout(test, base)?.kind {
                LayoutKind::Array { element, .. }
                | LayoutKind::Packed {
                    element: Some(element),
                    ..
                } => Some(element),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether `value` is one element of a vector of the test `test` whose
    /// elements share one register (`v[2]` of a `[Bit; 4]` or of an
    /// `unsigned<4>`). It has no storage of its own for a port to be bound
    /// to, as a slice of the vector has none: the connection is an
    /// assignment between the port and that element.
    fn is_vector_element(&self, test: &str, value: &ast::Expr) -> bool {
        let ast::Expr::Index { base, .. } = value else {
            return false;
        };
        matches!(
            self.test_place_layout(test, base)
                .map(|layout| &layout.kind),
            Some(LayoutKind::Packed { element: None, .. })
        )
    }

    /// The elements that a slice of a test's array (`.p = xs[1..2]`) connects
    /// to those of `port`, where the two are numbers of different ranges, so
    /// that each is a connection of its own.
    fn sliced_numbers(
        &self,
        test: &str,
        port: &str,
        value: &ast::Expr,
        ports: &HashMap<String, Port>,
    ) -> Option<Vec<(String, Port)>> {
        let ast::Expr::Index { base, index, .. } = value else {
            return None;
        };
        let ast::Expr::Range { lo, hi, .. } = index.as_ref() else {
            return None;
        };
        let base = expr_path(base)?;
        let bound = |bound| self.eval_const(bound, &self.cur_env);
        let own = &self.out.signals[ports.iter().find_map(|(name, (signal, _))| {
            let first = name.strip_prefix(port)?.starts_with('[');
            first.then_some(signal.0 as usize)
        })?];
        let array = own.path.rsplit_once('[')?.0;
        let range = self.out.source_layouts.get(array)?.index_range()?;
        let labels = loop_range(range.left, range.right);
        let selected = loop_range(bound(lo)?, bound(hi)?);
        let elements = (labels.iter().zip(&selected))
            .map(|(label, selected)| {
                let element = ports.get(&format!("{port}[{label}]"))?;
                Some((format!("{base}[{selected}]"), *element))
            })
            .collect::<Option<Vec<_>>>()
            .filter(|elements| elements.len() == labels.len() && labels.len() == selected.len())?;
        let converts = |(name, (signal, _)): &(String, Port)| {
            let layout = self.out.source_layouts.get(&format!("{test}.{name}"));
            let port = &self.out.signals[signal.0 as usize];
            matches!(layout.map(|layout| &layout.kind),
                    Some(LayoutKind::Scalar {
                        width,
                        value_range,
                        domain: ScalarDomain::Integer | ScalarDomain::Natural,
                        ..
                    })
                        if (*width, *value_range) != (port.width, port.range))
        };
        elements.iter().any(converts).then_some(elements)
    }

    /// Report a connection between `integer` and `natural`, in whatever array
    /// or struct and with whatever range they are: only a conversion that is
    /// written changes one to the other.
    pub(super) fn check_kernels(
        &mut self,
        port: SignalId,
        path: &str,
        name: &str,
        span: crate::diag::Span,
    ) {
        let kernel = |path: &str| match self.out.source_layouts.get(path)?.kind {
            LayoutKind::Scalar {
                ref domain,
                nominal: None,
                ..
            } => match domain {
                ScalarDomain::Integer => Some("integer"),
                ScalarDomain::Natural => Some("natural"),
                ScalarDomain::Real => Some("real"),
                _ => None,
            },
            _ => None,
        };
        let port = &self.out.signals[port.0 as usize].path;
        let (Some(wanted), Some(own)) = (kernel(port), kernel(path)) else {
            return;
        };
        // Elaboration reports the types it sees, and one element stands for
        // the others.
        let reported = self.sink.diagnostics().iter().any(|error| {
            error.code == Some(crate::diag::codes::TYPE_MISMATCH)
                && error.primary.is_some_and(|at| {
                    at.file == span.file && at.start <= span.start && span.end <= at.end
                })
        });
        if wanted == own || reported {
            return;
        }
        let article = |kernel: &str| if kernel == "integer" { "an" } else { "a" };
        let message = format!(
            "type mismatch on port `{port}`: the port is {} `{wanted}`, but `{name}` is {} `{own}`",
            article(wanted),
            article(own)
        );
        self.sink.emit(
            crate::diag::Diagnostic::error(message)
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(span)
                .help(format!(
                    "convert it where it is connected, `{wanted}({name})`"
                )),
        );
    }

    /// A signal for the testbench's own `tbname`, laid out as it is declared.
    fn testbench_net(
        &mut self,
        test: &str,
        tbname: &str,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> SignalId {
        let net = SignalId(self.out.signals.len() as u32);
        let known = self.locals.remove(tbname);
        self.add_layout_signal(test, tbname, layout, span);
        self.locals.remove(tbname);
        if let Some(known) = known {
            self.locals.insert(tbname.to_string(), known);
        }
        net
    }

    /// Lower entity `ename`'s body, naming signals under `path` (the instance
    /// path — `Counter.count` at the top, `Add2.s1.a` for a sub-instance) in the
    /// width environment `env`. Sub-instances (`let s: Sub = { .p = x, .. }`) are
    /// lowered recursively under `path.s` and their port connections become
    /// drivers. Returns each port's (signal, direction) so a parent can wire to
    /// it. Runs in a fresh name scope, restoring the caller's on return.
    /// Fold one constant declaration into the constant tables, returning
    /// whether it produced a value. The shared evaluator folds it, as it does
    /// for the checker and elaboration: IR keeps no folder of its own.
    /// `scope` is what integer expressions evaluate against: module constants
    /// see the constant table, an implementation's own constants also see the
    /// entity's parameters.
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
        self.fold_typed_constant(owner, constant, scope)
    }

    /// Whether a constant is already folded, whole or as leaves (`K.a`,
    /// `M[0][1]`).
    pub(super) fn has_const_leaves(&self, owner: DefId) -> bool {
        self.const_values.keys().any(|(key, _)| *key == owner)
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
    }

    /// The arrays of vectors or structs among a folded constant's leaves, whole
    /// as they are stored (`TABLE[0].arr` beside `TABLE[0].arr[1]`): a read of
    /// one, at a constant index or a run-time one, looks them up.
    pub(super) fn insert_const_composites(
        &mut self,
        owner: DefId,
        layout: SourceLayout,
        span: crate::diag::Span,
    ) {
        /// The arrays of vectors or structs in `layout`, inner ones first, by
        /// the members they are.
        fn arrays<'l>(
            layout: &'l SourceLayout,
            member: String,
            out: &mut Vec<(String, &'l SourceLayout)>,
        ) {
            let elements = |element, out: &mut Vec<_>| {
                if let Some(range) = layout.index_range() {
                    for label in loop_range(range.left, range.right) {
                        arrays(element, format!("{member}[{label}]"), out);
                    }
                }
            };
            match (&layout.kind, layout.composite_element()) {
                (LayoutKind::Struct { fields, .. }, _) => {
                    for field in fields {
                        arrays(&field.layout, format!("{member}.{}", field.name), out);
                    }
                }
                (LayoutKind::Array { element, .. }, _) => elements(element, out),
                (_, Some(element)) => {
                    elements(element, out);
                    out.push((member, layout));
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        arrays(&layout, String::new(), &mut found);
        for (member, array) in found {
            // The constant itself is read element by element.
            if member.is_empty() {
                continue;
            }
            let Some(words) = self.stored_const_array(owner, &member, array) else {
                continue;
            };
            let whole = Val::Scalar(words_const(words));
            if let Val::Scalar(whole) = self.bind_value_layout(whole, array.clone(), span) {
                self.const_values.entry((owner, member)).or_insert(whole);
            }
        }
    }

    /// Record one folded member: its exact value and, when it has one, its
    /// word, which for an enum is the number its source gives it, not its code.
    fn insert_const_member(&mut self, owner: DefId, member: String, value: Expr) {
        if let Some(word) = self.constant_expr(&value) {
            let enumeration = self.source_values.borrow().enum_of(&value);
            let word =
                enumeration.map_or(word, |name| self.out.enum_number(&name, word as u64) as i64);
            self.free_fns
                .constant_words
                .insert((owner, member.clone()), word);
        }
        self.const_values.insert((owner, member), value);
    }

    pub(super) fn insert_const_leaves(
        &mut self,
        owner: DefId,
        leaves: Vec<(String, Expr)>,
    ) -> bool {
        for (leaf, value) in leaves {
            let separator = if leaf.starts_with('[') { "" } else { "." };
            let member = format!("{separator}{leaf}");
            // A leaf bound through its layout is canonical, not a bare
            // `Const`, and was left out: `M[0][1] + 1` named nothing (#701).
            self.insert_const_member(owner, member, value);
        }
        true
    }

    /// Fold control flow through the source Boolean contract, not an integer flag.
    pub(super) fn eval_condition(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<bool> {
        eval_condition_fns(expression, env, &self.free_fns, 0)
    }

    /// Fold a constant expression in `env`, or `None` when it is not constant.
    pub(super) fn eval_const(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<i64> {
        eval_const_fns(expression, env, &self.free_fns, 0)
    }

    /// Bounds use the same resolved declarations and the same active instance
    /// bindings as scalar constant evaluation.
    pub(super) fn eval_index(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, i64>,
    ) -> Option<EvaluatedIndex> {
        eval_index_fns(expression, env, &self.free_fns)
    }
}

/// Whether a connection names a place of the test's: a slice or computed index
/// (`x[3..0]`, `x[i]`) is a value.
fn connection_is_place(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Path(_) => true,
        ast::Expr::Index { index, .. } if !matches!(index.as_ref(), ast::Expr::Int { .. }) => false,
        ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => connection_is_place(base),
        _ => false,
    }
}

/// Whether a test's connection reads nothing the test declares, so that it can
/// be lowered with the hardware. This is deliberately conservative: a call or a
/// struct update is lowered with the test.
pub(super) fn connection_value_is_static(expression: &ast::Expr, resolved: &Resolved) -> bool {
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
        ast::Expr::Repeat { value, .. } => connection_value_is_static(value, resolved),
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
            assert!(lowering.fold_const(key, declaration, &HashMap::new()));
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
                let owner = lowering.free_fns.constant_decl_owner(item).unwrap();
                let words = &lowering.free_fns.constant_words;
                assert_eq!(
                    words.get(&(owner, String::new())),
                    Some(&expected),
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
                    let ast::Item::Const(constant) = item else {
                        continue;
                    };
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
                        assert!(lowering.fold_const(owner, constant, &HashMap::new()));
                        assert_eq!(
                            real_value(&lowering, &lowering.const_values[&key]),
                            Some(expected)
                        );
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
                    lowering
                        .free_fns
                        .get_associated_of(Some(owner), "tag")
                        .unwrap(),
                    function("tag")
                ));
            }
            assert_eq!(trait_owners.into_iter().collect::<HashSet<_>>().len(), 2);
            drop(lowering);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            sources.reverse();
        }
    }
}
