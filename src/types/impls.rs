//! Trait contracts, impl bodies and their process blocks, and the
//! environment an impl is checked in.

use super::*;

impl<'a> Checker<'a> {
    /// Spec 3.20: a trait is a compile-time contract, so an implementation
    /// must provide every method the trait declares without a default body.
    /// A partial impl used to pass, leaving the missing method to fail much
    /// later (or silently do nothing).
    pub(super) fn check_trait_contract(&mut self, im: &ImplDecl) {
        let Some(trait_path) = im.trait_.as_ref() else {
            return;
        };
        let Some(trait_key) = self.trait_key(trait_path) else {
            return;
        };
        let Some(required) = self.trait_required.get(&trait_key) else {
            return;
        };
        let trait_name = trait_path
            .segments
            .last()
            .map(|segment| segment.text.as_str())
            .unwrap_or("<trait>");
        let provided: HashSet<&str> = im
            .items
            .iter()
            .filter_map(|it| match it {
                ImplItem::Fn(f) => Some(f.name.text.as_str()),
                _ => None,
            })
            .collect();
        let missing: Vec<String> = required
            .iter()
            .filter(|m| !provided.contains(m.as_str()))
            .map(|m| format!("`{m}`"))
            .collect();
        self.check_trait_signatures(im, &trait_key, trait_name);
        if !missing.is_empty() {
            let target = type_head_name(&im.target).unwrap_or("this type");
            self.error(
                codes::TYPE_MISMATCH,
                im.span,
                format!(
                    "`impl {} for {target}` is missing {}",
                    trait_name,
                    missing.join(", ")
                ),
            );
        }
    }

    /// Each method an impl provides takes the parameter types and returns the
    /// type its trait declares, the trait's parameters read as the impl's
    /// arguments and `Self` as its target. Only arity was compared, so a
    /// call through a bound checked against the trait and lowered the impl's
    /// mismatched body, which failed in lowering or at run time (#615). A
    /// type that does not resolve here, and a generic impl, are left alone;
    /// an unsized vector (`-> signed`) takes any width.
    fn check_trait_signatures(&mut self, im: &ImplDecl, trait_key: &str, trait_name: &str) {
        if !im.params.params.is_empty() {
            return;
        }
        let Some((names, declared)) = self.trait_signatures.get(trait_key).cloned() else {
            return;
        };
        // A trait whose impls name more than it declares is read by the
        // compiler, not by its written signature.
        if names.len() != im.trait_args.len() {
            return;
        }
        let mut bindings = HashMap::new();
        for (name, arg) in names.iter().zip(&im.trait_args) {
            if let Some(ty) = arg.as_type().map(|ty| self.ast_ty(&ty)) {
                if !matches!(ty, Ty::Error) {
                    bindings.insert(name.clone(), ty);
                }
            }
        }
        let target = self.ast_ty(&im.target);
        if !matches!(target, Ty::Error) {
            bindings.insert("Self".to_string(), target);
        }
        let saved = self.type_bindings.replace(bindings);
        let fits = |want: &Ty, got: &Ty| match (want, got) {
            (Ty::Error, _) | (_, Ty::Error) => true,
            (
                Ty::Array {
                    elem: want_elem,
                    len: want_len,
                    family: want_family,
                    ..
                },
                Ty::Array {
                    elem: got_elem,
                    len: got_len,
                    family: got_family,
                    ..
                },
            ) => {
                want_elem == got_elem
                    && want_family == got_family
                    && (*want_len == 0 || *got_len == 0 || want_len == got_len)
            }
            _ => want == got,
        };
        let mut mismatches = Vec::new();
        for item in &im.items {
            let ImplItem::Fn(function) = item else {
                continue;
            };
            let Some(contract) = declared.iter().find(|f| f.name.text == function.name.text) else {
                continue;
            };
            let given = function.params.iter().filter(|p| !p.is_self);
            let wanted = contract.params.iter().filter(|p| !p.is_self);
            for (got, want) in given.zip(wanted) {
                let (Some(got_ty), Some(want_ty)) = (&got.ty, &want.ty) else {
                    continue;
                };
                let (got_ty, want_ty) = (self.ast_ty(got_ty), self.ast_ty(want_ty));
                if !fits(&want_ty, &got_ty) {
                    mismatches.push((
                        got.span,
                        format!(
                            "`{}` takes `{}` in `{trait_name}`, not `{}`",
                            function.name.text,
                            self.ty_display(&want_ty),
                            self.ty_display(&got_ty)
                        ),
                    ));
                }
            }
            let (want_ret, got_ret) = (
                contract.ret.as_ref().map(|ty| self.ast_ty(ty)),
                function.ret.as_ref().map(|ty| self.ast_ty(ty)),
            );
            let returns_differ = match (&want_ret, &got_ret) {
                (Some(want), Some(got)) => !fits(want, got),
                (None, None) => false,
                _ => true,
            };
            if returns_differ {
                let shown = |ty: &Option<Ty>| {
                    ty.as_ref().map_or("nothing".to_string(), |ty| {
                        format!("`{}`", self.ty_display(ty))
                    })
                };
                mismatches.push((
                    function.name.span,
                    format!(
                        "`{}` returns {} in `{trait_name}`, not {}",
                        function.name.text,
                        shown(&want_ret),
                        shown(&got_ret)
                    ),
                ));
            }
        }
        self.type_bindings.replace(saved);
        for (span, message) in mismatches {
            self.error(codes::TYPE_MISMATCH, span, message);
        }
    }

    /// `let add: Adder<integer> = ..;` instantiates `impl<T> Adder<T>`: its
    /// body is checked again with `T` bound to `integer`, as a generic
    /// function's is for each call. Unbound, a type parameter is unknown and
    /// silenced every check that touched it (`a * "some string"`, #481). A
    /// generic struct's methods are checked the same way for each
    /// `let b: Box<integer>` (`val = 3.14` with `val: T`, #482).
    /// Diagnostics the generic check already gave are not repeated.
    // ponytail: when the instance is checked before the generic impl itself,
    // a diagnostic independent of `T` is reported twice.
    pub(super) fn check_entity_instantiation(&mut self, ty: &Type) {
        let Type::Generic { args, .. } = ty else {
            return;
        };
        let Some(key) = self.type_key(ty) else {
            return;
        };
        if !self.entities.contains_key(&key) && !self.structs.contains_key(&key) {
            return;
        }
        let impls: Vec<&'a ImplDecl> = self
            .generic_impls
            .iter()
            .copied()
            .filter(|im| self.type_key(&im.target).as_deref() == Some(key.as_str()))
            .collect();
        for im in impls {
            let Type::Generic { args: written, .. } = &im.target else {
                continue;
            };
            let mut bindings = HashMap::new();
            for (written, given) in written.iter().zip(args) {
                let Some(Type::Path(path)) = written.as_type() else {
                    continue;
                };
                let [name] = path.segments.as_slice() else {
                    continue;
                };
                let type_param = im.params.params.iter().any(|p| {
                    p.name.text == name.text
                        && p.bound.as_ref().and_then(type_head_name) != Some("integer")
                });
                let Some(given) = given.as_type().filter(|_| type_param) else {
                    continue;
                };
                let given = self.ast_ty(&given);
                if !matches!(given, Ty::Error) {
                    bindings.insert(name.text.clone(), given);
                }
            }
            if bindings.is_empty() {
                continue;
            }
            // `impl<T: Eq<T>> Vec<T>` is only the methods of a `Vec` whose
            // elements compare, as Rust's `contains` needs `T: PartialEq`:
            // a `Vec<S>` of a struct without `==` does not check its body.
            let unmet = im.params.params.iter().any(|parameter| {
                let (Some(bound), Some(given)) =
                    (parameter.bound.as_ref(), bindings.get(&parameter.name.text))
                else {
                    return false;
                };
                self.trait_type_key(bound)
                    .is_some_and(|key| !self.satisfies(given, &key))
            });
            if unmet {
                continue;
            }
            let mut shown: Vec<String> = bindings
                .iter()
                .map(|(name, ty)| format!("{name}={}", self.ty_display(ty)))
                .collect();
            shown.sort();
            if !self.instantiated.borrow_mut().insert(format!(
                "{key}:{:?}:{}",
                im.span,
                shown.join(",")
            )) {
                continue;
            }
            let expr_types = self.expr_types.borrow().clone();
            let promotions = self.promotions.clone();
            let type_attr_reads = self.type_attr_reads.clone();
            let covered = self.covered_tuple_matches.clone();
            let saved = self.type_bindings.replace(bindings);
            let start = self.sink.diagnostics().len();
            self.check_impl(im);
            self.sink.dedup_from(start);
            self.type_bindings.replace(saved);
            // An instance std itself writes (`split`'s `Vec<String>`) is
            // checked, but its types are not kept: two instances of one body
            // conflict and leave its spans untyped, and a user's
            // `Vec<integer>` then lowered without them.
            let from_std = self
                .file_modules
                .get(&type_span(ty).file)
                .is_some_and(|module| crate::resolve::is_library_module(module));
            if from_std {
                self.expr_types.replace(expr_types);
            } else {
                self.keep_instantiation_types(expr_types);
            }
            self.promotions = promotions;
            self.keep_instantiation_tables(type_attr_reads, covered);
        }
    }

    /// Type-check an `impl` block.
    pub(super) fn check_impl(&mut self, im: &ImplDecl) {
        // Stimulus primitives are meaningful in a testbench; in an entity body
        // lowering dropped them without a word.
        let saved_tb = self.in_testbench.replace(
            self.type_key(&im.target)
                .is_some_and(|key| self.test_entities.contains(&key)),
        );
        let saved_params = self.push_type_params(im.params.params.iter().map(|p| &p.name.text));
        let concrete_self = self.ast_ty(self_ty(im));
        let saved_self = self.current_self_ty.replace(Some(concrete_self));
        let saved_impl_owner = self.current_impl_owner.replace(self.type_key(&im.target));
        let backing = self
            .type_key(self_ty(im))
            .unwrap_or_else(|| "<error>".to_string());
        let saved_entity_impl = self
            .in_entity_impl
            .replace(im.trait_.is_none() && self.entity_names.contains(&backing));
        for item in &im.items {
            if let ImplItem::Attr(declaration) = item {
                self.check_type_attr_decl(declaration, im.trait_.is_some());
                continue;
            }
            if let ImplItem::Process(process) = item {
                if im.trait_.is_some() || !self.entity_names.contains(&backing) {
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
            if function.is_pub && im.trait_.is_some() {
                self.error_with_help(
                    codes::PRIVATE_MEMBER,
                    function.name.span,
                    "trait implementation methods inherit the trait's visibility".to_string(),
                    "remove `pub` from this method".to_string(),
                );
            }
            if function.is_pub
                && self.entity_names.contains(&backing)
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
        self.current_impl_owner.replace(saved_impl_owner);
        self.in_entity_impl.set(saved_entity_impl);
        self.current_self_ty.replace(saved_self);
        *self.type_params.borrow_mut() = saved_params;
        self.in_testbench.set(saved_tb);
    }

    /// The body of [`Self::check_impl`], separated so the stimulus-context guard can
    /// wrap it.
    pub(super) fn check_impl_inner(&mut self, im: &ImplDecl) {
        self.check_trait_contract(im);
        // The supported constrained array implementations are lowered by the
        // element-wise vector machinery. Still validate their metadata here;
        // abstract `[T]` has no standalone runtime representation for the
        // ordinary body checker.
        if is_blanket_array_impl(im) {
            let sym = HashMap::new();
            for attr in &im.attrs {
                self.check_attr_target(attr, "impl", type_head_name(&im.target));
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
            self.check_attr_target(a, "impl", type_head_name(&im.target));
            self.check_attr_value(a);
            if let Some(v) = &a.value {
                self.check_expr(v, &sym);
            }
        }
        for item in &im.items {
            match item {
                ImplItem::Type { .. } => {}
                ImplItem::Const(c) => {
                    self.check_const_not_entity(c);
                    self.check_expr(&c.value, &sym);
                    self.check_init(Some(&c.ty), &c.value, &sym);
                }
                ImplItem::Let(l) => {
                    if let Some(ty) = &l.ty {
                        self.check_entity_instantiation(ty);
                        self.record_type_attr_reads_in(ty, &sym);
                        self.report_bare_generic(ty);
                        self.report_unsized_vector(ty, &l.name, true);
                    }
                    // A signal named like one of the entity's ports: reads
                    // went to the port, the `let` was ignored, and the
                    // waveform held two `a`s in one scope.
                    if im.trait_.is_none() {
                        let port = self
                            .type_key(&im.target)
                            .and_then(|key| self.entities.get(&key))
                            .is_some_and(|ports| ports.iter().any(|p| p.name == l.name.text));
                        if port {
                            self.error_with_help(
                                codes::DUPLICATE_ITEM,
                                l.name.span,
                                format!("`{}` is already a port of this entity", l.name.text),
                                "rename the signal; a port and a signal share one namespace"
                                    .to_string(),
                            );
                        }
                    }
                    self.require_let_annotation(l);
                    self.check_struct_literal_fields(l, &sym);
                    self.check_port_connections(l, &sym);
                    self.check_signal_reset_value(l);
                    // Resolution owns implementation-member coherence across
                    // this block and every split inherent impl of the type.
                    // Per-instance attributes: valid for `let` targets or when
                    // a named target matches the declaration's type (the
                    // instance's entity, or the annotated type head).
                    let type_name: Option<String> = match &l.value {
                        Some(Expr::Construct { ty: Some(t), .. }) => {
                            type_head_name(t).map(str::to_string)
                        }
                        _ => l.ty.as_ref().and_then(type_head_name).map(str::to_string),
                    };
                    for a in &l.attrs {
                        let name = a
                            .name
                            .segments
                            .last()
                            .map(|s| s.text.as_str())
                            .unwrap_or("");
                        if !self.attr_targets.contains_key(name) {
                            self.error(
                                codes::UNKNOWN_NAME,
                                a.name.span,
                                format!("unknown attribute `{name}`"),
                            );
                            continue;
                        }
                        self.check_attr_target(a, "let", type_name.as_deref());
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
                        let saved =
                            self.push_type_params(f.generics.params.iter().map(|p| &p.name.text));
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
                                body_sym.insert("self".to_string(), self.ast_ty(self_ty(im)));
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
                        *self.type_params.borrow_mut() = saved;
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
                .type_key(&im.target)
                .and_then(|key| self.entities.get(&key))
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
                    if let Some(dirs) = p.view.clone().and_then(|k| self.view_dirs.get(&k)) {
                        for (field, dir) in dirs {
                            if *dir == Direction::In {
                                illegal.insert(format!("{}.{field}", p.name));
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
                    if let Some(b) = l.ty.as_ref().and_then(|t| self.declared_index_bounds(t)) {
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
