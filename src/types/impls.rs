//! Trait contracts, impl bodies and their process blocks, and the
//! environment an impl is checked in.

use super::*;

impl<'a> Checker<'a> {
    /// Recheck a generic inherent body under its original receiver/impl bindings.
    pub(super) fn check_entity_instantiation(&mut self, ty: &Type) {
        let Some(normalized) = self.declarations.normalize_type(ty) else {
            return;
        };
        if !matches!(normalized.as_ref(), Type::Generic { .. }) {
            return;
        }
        let owner_id = self.declarations.entity_type_id(&normalized).or_else(|| {
            self.declarations
                .structure_for_type(&normalized)
                .map(|(owner, _)| owner)
        });
        let Some(owner_id) = owner_id else { return };
        let owner = self.ast_ty(&normalized);
        let implementations: Vec<_> = self
            .declarations
            .implementations_for(owner_id)
            .filter(|implementation| {
                implementation.trait_.is_none() && !implementation.params.params.is_empty()
            })
            .collect();
        for implementation in implementations {
            // The immutable AST is stable for this checker; pointer identity
            // separates generated impls that happen to share source spans.
            let identity = implementation as *const ImplDecl as usize;
            if self.checking_impls.contains(&identity)
                || self
                    .checked_impl_instances
                    .contains(&(identity, owner.clone()))
            {
                continue;
            }
            let bindings = self
                .with_impl_scope(&owner, implementation, || {
                    let mut bindings = match &owner {
                        Ty::Named(_, Some(arguments)) => arguments.to_vec(),
                        _ => Vec::new(),
                    };
                    for parameter in &implementation.params.params {
                        let id = self.resolved.declared(parameter.name.span)?;
                        let value = match self.resolved.parameter_kind(id)? {
                            crate::resolve::ParameterKind::Type => TypeArgument::Type(
                                self.type_bindings
                                    .borrow()
                                    .get(&id)
                                    .cloned()
                                    .unwrap_or(Ty::Error),
                            ),
                            crate::resolve::ParameterKind::Value => {
                                TypeArgument::Value(self.value_bindings.borrow().get(&id).cloned())
                            }
                        };
                        bindings.push((id, value));
                    }
                    Some(bindings)
                })
                .flatten();
            let Some(bindings) = bindings else { continue };
            if bindings
                .iter()
                .all(|(_, argument)| argument.contains_error())
            {
                continue;
            }
            let unmet = implementation.params.params.iter().any(|parameter| {
                let Some(trait_id) = parameter
                    .bound
                    .as_ref()
                    .and_then(|bound| self.trait_type_id(bound))
                else {
                    return false;
                };
                let Some(id) = self.resolved.declared(parameter.name.span) else {
                    return false;
                };
                let Some((_, TypeArgument::Type(given))) =
                    bindings.iter().find(|(parameter, _)| *parameter == id)
                else {
                    return false;
                };
                !given.contains_error() && !self.satisfies(given, trait_id)
            });
            if unmet {
                continue;
            }
            self.checked_impl_instances
                .insert((identity, owner.clone()));
            self.checking_impls.insert(identity);
            self.enter_instantiation();
            let cache = std::mem::take(self.type_cache.get_mut());
            let saved = self.bind_arguments(Some(&bindings));
            let literals = self.checked_struct_literals.replace(HashSet::new());
            let start = self.sink.diagnostics().len();
            self.check_impl(implementation);
            self.sink.dedup_from(start);
            self.restore_arguments(saved);
            self.checked_struct_literals.replace(literals);
            self.checking_impls.remove(&identity);
            *self.type_cache.get_mut() = cache;
            let from_library = self
                .file_modules
                .get(&type_span(ty).file)
                .is_some_and(|module| crate::resolve::is_library_module(module));
            self.leave_instantiation(!from_library);
        }
    }
    /// The type of `self` in an `impl`. Methods of the `array` lang item have
    /// the array they are called on, of a length the body does not know.
    fn impl_self_ty(&self, im: &ImplDecl) -> Ty {
        runtime_view(&self.ast_ty(self_ty(im)), self.resolved.lang("array"))
    }

    /// Type-check an `impl` block.
    pub(super) fn check_impl(&mut self, im: &ImplDecl) {
        // Stimulus primitives are meaningful in a testbench; in an entity body
        // lowering dropped them without a word.
        let saved_tb = self.in_testbench.replace(
            self.declarations
                .entity_type_id(&im.target)
                .is_some_and(|id| self.test_entities.contains(&id)),
        );
        let saved_params = self.push_generic_scope(&im.params);
        let concrete_self = self.impl_self_ty(im);
        let saved_self = self.current_self_ty.replace(Some(concrete_self));
        let saved_impl_owner = self.current_impl_owner.replace(self.type_owner(&im.target));
        let saved_impl_target = self
            .current_impl_target
            .replace(Some(self.ast_ty(&im.target)));
        self.check_trait_signatures(im);
        let backing = self
            .type_key(self_ty(im))
            .unwrap_or_else(|| "<error>".to_string());
        let entity = self.declarations.entity_type_id(self_ty(im));
        let saved_entity_impl = self
            .in_entity_impl
            .replace(im.trait_.is_none() && entity.is_some());
        for item in &im.items {
            if let ImplItem::Attr(declaration) = item {
                self.check_type_attr_decl(declaration, im.trait_.is_some());
                continue;
            }
            if let ImplItem::Process(process) = item {
                if im.trait_.is_some() || entity.is_none() {
                    self.error_with_help(
                        codes::PROCESS_PLACEMENT,
                        process.span,
                        "`process` is only allowed in an inherent entity implementation"
                            .to_string(),
                        "use a function body for sequential software/type behavior".to_string(),
                    );
                }
                continue;
            }
            let ImplItem::Fn(function) = item else {
                continue;
            };
            if function.body.is_none() {
                let help = "write it below, or in place of the `;`".to_string();
                self.no_body(function, "method", help);
            }
            if function.is_pub && im.trait_.is_some() {
                self.error_with_help(
                    codes::PRIVATE_MEMBER,
                    function.name.span,
                    "trait implementation methods inherit the trait's visibility".to_string(),
                    "remove `pub` from this method".to_string(),
                );
            }
            if function.is_pub
                && entity.is_some()
                && function.params.iter().any(|parameter| parameter.is_self)
            {
                self.error_with_help(
                    codes::PRIVATE_MEMBER,
                    function.name.span,
                    format!(
                        "entity method `{}::{}` cannot be public yet",
                        self.key_leaf(&backing),
                        function.name.text
                    ),
                    "expose behavior through ports; cross-hierarchy method calls do not yet have defined hardware semantics".to_string(),
                );
            }
        }
        self.check_impl_inner(im);
        self.current_impl_target.replace(saved_impl_target);
        self.current_impl_owner.replace(saved_impl_owner);
        self.in_entity_impl.set(saved_entity_impl);
        self.current_self_ty.replace(saved_self);
        self.in_generic_scope.set(saved_params);
        self.in_testbench.set(saved_tb);
    }

    /// The body of [`Self::check_impl`], separated so the stimulus-context guard can
    /// wrap it.
    pub(super) fn check_impl_inner(&mut self, im: &ImplDecl) {
        // The supported constrained array implementations are lowered by the
        // element-wise vector machinery. Still validate their metadata here;
        // abstract `[T]` has no standalone runtime representation for the
        // ordinary body checker.
        if is_blanket_array_impl(im) {
            let sym = HashMap::new();
            for attr in &im.attrs {
                self.check_attr_target(
                    attr,
                    "impl",
                    crate::resolve::attributes::type_identity(&im.target, self.resolved),
                );
                self.check_attr_value(attr);
                if let Some(value) = &attr.value {
                    self.check_expr(value, &sym);
                }
            }
            return;
        }
        let (dirs, sym, ranged) = self.impl_env(im);
        let index_bounds = self.array_bounds.borrow().clone();
        for a in &im.attrs {
            self.check_attr_target(
                a,
                "impl",
                crate::resolve::attributes::type_identity(&im.target, self.resolved),
            );
            self.check_attr_value(a);
            if let Some(v) = &a.value {
                self.check_expr(v, &sym);
            }
        }
        self.check_port_names(im);
        self.write_dirs.replace(dirs.clone());
        for item in &im.items {
            match item {
                ImplItem::Type { .. } => {}
                ImplItem::Const(c) => {
                    self.check_const_not_entity(c);
                    self.check_constant_value(c, &sym);
                    self.check_init(Some(&c.ty), &c.value, &sym);
                }
                ImplItem::Let(l) => {
                    if let Some(ty) = &l.ty {
                        self.check_entity_instantiation(ty);
                        self.record_type_attr_reads_in(ty, &sym);
                        self.report_bare_generic(ty);
                        self.report_unsized_vector(ty, &l.name, true);
                    }
                    self.require_let_annotation(l);
                    self.check_struct_literal_fields(l, &sym);
                    self.check_port_connections(l, &sym);
                    if let Some(value) = &l.value {
                        self.check_driven_connections(l.ty.as_ref(), value, &dirs);
                    }
                    self.check_signal_reset_value(l);
                    // Resolution owns implementation-member coherence across
                    // this block and every split inherent impl of the type.
                    // Per-instance attributes: valid for `let` targets or when
                    // a named target matches the declaration's type (the
                    // instance's entity, or the annotated type head).
                    let type_id = match &l.value {
                        Some(Expr::Construct { ty: Some(t), .. }) => {
                            crate::resolve::attributes::type_identity(t, self.resolved)
                        }
                        _ => l.ty.as_ref().and_then(|ty| {
                            crate::resolve::attributes::type_identity(ty, self.resolved)
                        }),
                    };
                    for a in &l.attrs {
                        if !self
                            .attr_identity(a)
                            .is_some_and(|id| self.attr_targets.contains_key(&id))
                        {
                            // Resolution already reported the unknown attribute.
                            continue;
                        }
                        self.check_attr_target(a, "let", type_id);
                        self.check_attr_value(a);
                    }
                    if let Some(v) = &l.value {
                        self.check_init(l.ty.as_ref(), v, &sym);
                        // A signal's initializer is elaborated: compile-time
                        // `read`/`exists` belong there.
                        let saved = self.in_initializer.replace(true);
                        self.check_expr(v, &sym);
                        self.in_initializer.set(saved);
                    }
                }
                ImplItem::Fn(f) => {
                    if let Some(b) = &f.body {
                        let saved = self.push_generic_scope(&f.generics);
                        // A method inlines into the body it is called from,
                        // so everything that body may not drive, it may not
                        // drive either: the entity's `in` ports and its
                        // `const`s, plus the `in` leaves of a view's role.
                        // Method bodies were checked with no restrictions at
                        // all, so each of those was accepted inside a method
                        // and rejected three lines away, written inline.
                        let mut body_dirs = self.self_view_dirs(&im.target);
                        body_dirs.illegal.extend(dirs.illegal.iter().cloned());
                        body_dirs
                            .plain_in_roots
                            .extend(dirs.plain_in_roots.iter().cloned());
                        body_dirs.consts.extend(dirs.consts.iter().cloned());
                        let mut body_ranged = ranged.clone();
                        // A parameter shadows the impl-level name it repeats,
                        // so `fn twice(a: unsigned<8>) { a = a + a; }` writes
                        // its own argument, not the entity's `in` port `a`.
                        let params: HashSet<&str> = f
                            .params
                            .iter()
                            .filter_map(|p| p.name.as_ref())
                            .map(|n| n.text.as_str())
                            .collect();
                        let shadowed = |name: &String| {
                            params.contains(name.split(['.', '[']).next().unwrap_or(name))
                        };
                        body_dirs.illegal.retain(|n| !shadowed(n));
                        body_dirs.plain_in_roots.retain(|n| !shadowed(n));
                        body_dirs.consts.retain(|n| !shadowed(n));
                        body_ranged.retain(|n, _| !shadowed(n));
                        // Types for what the function itself declares: its
                        // parameters, and `self` as the impl's target. Without
                        // them the body had no types at all, so the strict
                        // assignment-width rule never fired inside a method —
                        // `self.data = wide` silently truncated a 16-bit
                        // argument into an 8-bit field.
                        let mut body_sym: HashMap<String, Ty> = HashMap::new();
                        let mut body_index_bounds: HashMap<String, (i64, i64)> =
                            self.array_bounds.borrow().clone();
                        for param in &f.params {
                            if param.is_self {
                                body_sym.insert("self".to_string(), self.impl_self_ty(im));
                            } else if let (Some(n), Some(t)) = (&param.name, &param.ty) {
                                body_sym.insert(n.text.clone(), self.ast_ty(t));
                                if let Some(range) = self.declared_range(t) {
                                    body_ranged.insert(n.text.clone(), range);
                                }
                                body_index_bounds.remove(&n.text);
                                if let Some(range) = self.declared_index_bounds(t) {
                                    body_index_bounds.insert(n.text.clone(), range);
                                }
                            }
                        }
                        let expected = f.ret.as_ref().map(|ty| self.ast_ty(ty));
                        self.check_function_fallthrough(f, b, &body_sym);
                        let saved_fn = self.current_fn.replace(self.resolved.declared(f.name.span));
                        self.check_block_with(
                            b,
                            &body_dirs,
                            &body_ranged,
                            &body_sym,
                            &body_index_bounds,
                            expected.as_ref(),
                        );
                        self.current_fn.set(saved_fn);
                        self.in_generic_scope.set(saved);
                    }
                }
                ImplItem::ModeField { .. }
                | ImplItem::AttrBinding(_)
                | ImplItem::Attr(_)
                | ImplItem::Block(_) => {}
                ImplItem::Process(process) => {
                    self.check_process_block(&process.body, &dirs, &ranged, &sym, &index_bounds)
                }
                ImplItem::Stmt(s) => self.check_stmt(s, &dirs, &sym, &ranged, None),
            }
        }
        self.write_dirs.take();
    }

    /// A member named like one of the entity's ports or parameters: reads went
    /// to one of the two, and a waveform held two `a`s in one scope.
    fn check_port_names(&mut self, im: &ImplDecl) {
        let Some(entity) = (self.declarations.entity_type_id(&im.target))
            .filter(|_| im.trait_.is_none())
            .and_then(|id| self.declarations.entity(id))
        else {
            return;
        };
        for item in &im.items {
            let (name, what) = match item {
                ImplItem::Let(it) => (&it.name, "signal"),
                ImplItem::Const(it) => (&it.name, "constant"),
                ImplItem::Fn(it) => (&it.name, "method"),
                ImplItem::Process(ProcessDecl {
                    label: Some(name), ..
                }) => (name, "process"),
                _ => continue,
            };
            let port = entity.ports.iter().any(|port| port.name.text == name.text);
            let parameter = (im.params.params.iter()).any(|it| it.name.text == name.text);
            let taken = match (port, parameter) {
                (true, _) => "a port of this entity",
                (_, true) => "a parameter of this entity",
                _ => continue,
            };
            self.error_with_help(
                codes::DUPLICATE_ITEM,
                name.span,
                format!("`{}` is already {taken}", name.text),
                format!("rename the {what}: ports, parameters and members share one namespace"),
            );
        }
    }

    /// Check a `process` body, with the index bounds and port directions in
    /// scope for its statements.
    pub(super) fn check_process_block(
        &mut self,
        block: &Block,
        view_dirs: &PortDirs,
        bounds: &HashMap<String, (i64, i64)>,
        names: &HashMap<String, Ty>,
        index_bounds: &HashMap<String, (i64, i64)>,
    ) {
        let saved_index_bounds = self.array_bounds.replace(index_bounds.clone());
        let saved_process = self.in_process.replace(true);
        let saved_body = self.body_span.replace(Some(block.span));
        self.check_stmt_sequence(&block.stmts, view_dirs, names, bounds, None);
        self.body_span.set(saved_body);
        self.in_process.set(saved_process);
        self.array_bounds.replace(saved_index_bounds);
    }

    /// Build the value environment for an impl body: the `in` ports (for the
    /// write check) and a name -> type table (ports + impl-level lets/consts).
    pub(super) fn impl_env(&self, im: &ImplDecl) -> ImplEnvironment {
        let mut illegal = HashSet::new();
        let mut consts: HashSet<String> = HashSet::new();
        let mut plain_in_roots = HashSet::new();
        let mut sym = HashMap::new();
        let mut ranged: HashMap<String, (i64, i64)> = HashMap::new();
        // Names are impl-local, so this starts empty for each one.
        self.array_bounds.borrow_mut().clear();
        if im.trait_.is_none() {
            if let Some(ports) = self
                .declarations
                .entity_type_id(&im.target)
                .and_then(|id| self.entities.get(&id))
            {
                let instantiated = !self.type_bindings.borrow().is_empty();
                for p in ports {
                    let ty = if instantiated {
                        self.ast_ty(&p.declared)
                    } else {
                        p.ty.clone()
                    };
                    sym.insert(p.name.clone(), ty);
                    if let Some(r) = p.range {
                        ranged.insert(p.name.clone(), r);
                    }
                    if let Some(bounds) = p.index_bounds {
                        self.array_bounds
                            .borrow_mut()
                            .insert(p.name.clone(), bounds);
                    }
                    if p.dir == Some(Direction::In) {
                        illegal.insert(p.name.clone());
                        // A *plain* (non-bus-mode) `in` port has no writable
                        // parts: driving a field/index of it is illegal too.
                        if p.view.is_none() {
                            plain_in_roots.insert(p.name.clone());
                        }
                    }
                    // A bus-mode port contributes each `in` leaf (`bus.ready`),
                    // so driving it inside the entity is rejected (spec 3.19).
                    if let Some(view) = p.view.and_then(|id| self.declarations.view(id)) {
                        for field in &view.fields {
                            if field.dir == Direction::In {
                                illegal.insert(format!("{}.{}", p.name, field.name.text));
                            }
                        }
                    }
                }
            }
        }
        for it in &im.items {
            match it {
                ImplItem::Let(l) => {
                    let mut ty = l.ty.as_ref().map(|t| self.ast_ty(t)).unwrap_or(Ty::Error);
                    // An unconstrained local still acquires fixed storage in a
                    // native test executable. Retain the initializer's known
                    // shape in the statement environment so later writes are
                    // checked against that storage instead of treating `len=0`
                    // as a wildcard forever.
                    let labels = (l.value.as_ref())
                        .and_then(|value| self.value_labels(&ty, value, &sym))
                        .filter(|_| l.ty.is_some());
                    if let Some(labels) = labels {
                        self.open_labels.borrow_mut().insert(l.span, labels);
                    }
                    if let Ty::Array { len, .. } = &mut ty {
                        if *len == 0 {
                            *len = match l.value.as_ref() {
                                Some(Expr::StrLit { text, .. }) => {
                                    u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
                                }
                                Some(Expr::Array { elems, .. }) => {
                                    u32::try_from(elems.len()).unwrap_or(u32::MAX)
                                }
                                Some(value) => match self.type_of(value, &sym) {
                                    Ty::Array { len, .. } => len,
                                    _ => 0,
                                },
                                None => 0,
                            };
                        }
                    }
                    sym.insert(l.name.text.clone(), ty);
                    self.type_cache.borrow_mut().clear();
                    if let Some(r) = l.ty.as_ref().and_then(|t| self.declared_range(t)) {
                        ranged.insert(l.name.text.clone(), r);
                    }
                    let declared = l.ty.as_ref().and_then(|t| self.declared_index_bounds(t));
                    if let Some(b) = declared.or(labels) {
                        self.array_bounds
                            .borrow_mut()
                            .insert(l.name.text.clone(), b);
                    }
                }
                ImplItem::Const(c) => {
                    sym.insert(c.name.text.clone(), self.ast_ty(&c.ty));
                    self.type_cache.borrow_mut().clear();
                    consts.insert(c.name.text.clone());
                }
                _ => {}
            }
        }
        (
            PortDirs {
                illegal,
                plain_in_roots,
                consts,
                loop_vars: HashSet::new(),
            },
            sym,
            ranged,
        )
    }
}
