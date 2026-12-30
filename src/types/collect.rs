//! Declaration collection: the registries `Checker` builds before the
//! checking walk, so it can answer questions about items it has not reached.

use super::*;

impl<'a> Checker<'a> {
    /// A checker over `modules`, seeded with the standard attribute targets so
    /// `std::attrs` validates like any other declaration.
    pub(super) fn new(
        sink: &'a mut DiagnosticSink,
        resolved: &'a Resolved,
        modules: &'a [Module],
        base: Typed,
    ) -> Self {
        let own = *base.outside;
        let marks = |marks: HashSet<Span>| marks.into_iter().map(|span| (span, ())).collect();
        // Seed the std::attrs targets so the standard attributes validate while
        // `std/` is still empty (mirrors the builtins seeded in siox-resolve).
        let mut attr_targets = HashMap::new();
        for (name, targets) in [
            ("test", &["entity"][..]),
            ("should_fail", &["entity"][..]),
            ("ignore", &["entity"][..]),
            ("keep", &["let", "port"][..]),
            ("library", &["entity"][..]),
            ("name", &["entity"][..]),
            ("precedence", &["impl"][..]),
            ("short_circuit", &["impl"][..]),
        ] {
            let Some(id) = resolved.builtin_attribute(name) else {
                continue;
            };
            attr_targets.insert(
                id,
                targets
                    .iter()
                    .map(|s| Ident {
                        text: s.to_string(),
                        span: Span::new(crate::diag::FileId(0), 0..0),
                    })
                    .collect(),
            );
        }
        let mut attr_value_kinds = HashMap::new();
        for (name, ty) in [
            ("test", AttrValueTy::Bool),
            ("should_fail", AttrValueTy::Bool),
            ("ignore", AttrValueTy::Bool),
            ("keep", AttrValueTy::Bool),
            ("library", AttrValueTy::Str),
            ("name", AttrValueTy::Str),
            ("precedence", AttrValueTy::Integer),
            ("short_circuit", AttrValueTy::Bool),
        ] {
            if let Some(id) = resolved.builtin_attribute(name) {
                attr_value_kinds.insert(id, ty);
            }
        }
        let file_modules = crate::resolve::file_modules(modules);
        let declarations = DeclarationIndex::collect(resolved, modules);
        let enum_values = enum_values::EnumValues::collect(&declarations);
        Checker {
            declarations,
            enum_values,
            type_bindings: std::cell::RefCell::new(HashMap::new()),
            value_bindings: std::cell::RefCell::new(HashMap::new()),
            invalid_type_layouts: HashSet::new(),
            stored_layout_parameters: HashMap::new(),
            instantiated: std::cell::RefCell::new(HashSet::new()),
            instantiating: std::cell::RefCell::new(Vec::new()),
            checked_impl_instances: HashSet::new(),
            checking_impls: HashSet::new(),
            test_entities: HashSet::new(),
            in_testbench: std::cell::Cell::new(false),
            in_initializer: std::cell::Cell::new(false),
            in_fn_body: std::cell::Cell::new(false),
            body_span: std::cell::Cell::new(None),
            in_match_arm: std::cell::Cell::new(false),
            unselected: std::cell::Cell::new(false),
            growable_arms: std::cell::Cell::new(None),
            in_process: std::cell::Cell::new(false),
            write_dirs: Default::default(),
            in_generic_scope: std::cell::Cell::new(false),
            sink,
            resolved,
            entities: HashMap::new(),
            attr_targets,
            attr_value_kinds,
            trait_impls: HashMap::new(),
            operator_sigs: HashMap::new(),
            index_sigs: HashMap::new(),
            operator_precedence: HashMap::new(),
            conversion_sigs: HashSet::new(),
            array_bounds: std::cell::RefCell::new(HashMap::new()),
            array_families: HashSet::new(),
            array_elements: HashMap::new(),
            blanket_array_impls: HashMap::new(),
            void_extern_fns: HashSet::new(),
            aggregate_extern_fns: HashSet::new(),
            runtime_fns: HashSet::new(),
            time_limits: HashMap::new(),
            current_fn: std::cell::Cell::new(None),
            testbench_only_fns: base.testbench_only_fns.into(),
            fn_callees: base.fn_callees.into(),
            instantiated_callees: base.instantiated_callees.into(),
            hardware_fn_calls: Default::default(),
            suffix_types: HashMap::new(),
            prefix_types: HashMap::new(),
            methods: HashMap::new(),
            array_methods: HashSet::new(),
            method_overloads: HashMap::new(),
            private_entity_members: HashMap::new(),
            expr_types: Recorded::from_parts(base.expr_types, own.expr_types).into(),
            type_cache: std::cell::RefCell::new(HashMap::new()),
            covered_tuple_matches: Recorded::from_parts(
                marks(base.covered_tuple_matches),
                own.covered_tuple_matches,
            ),
            stored_numbers: Recorded::from_parts(marks(base.stored_numbers), own.stored_numbers),
            checked_struct_literals: std::cell::RefCell::new(HashSet::new()),
            current_self_ty: std::cell::RefCell::new(None),
            current_impl_owner: std::cell::RefCell::new(None),
            current_impl_target: std::cell::RefCell::new(None),
            in_entity_impl: std::cell::Cell::new(false),
            file_modules,
            type_attrs: HashMap::new(),
            type_attr_reads: Recorded::from_parts(base.type_attr_reads, own.type_attr_reads),
            metadata_constants: Recorded::from_parts(
                base.metadata_constants,
                own.metadata_constants,
            ),
            constructor_formats: Recorded::from_parts(
                base.constructor_formats,
                own.constructor_formats,
            ),
            partial_ranges: Recorded::from_parts(base.partial_ranges, own.partial_ranges),
            change_reads: Recorded::from_parts(marks(base.change_reads), own.change_reads),
            slice_constants: Recorded::from_parts(base.slice_constants, own.slice_constants),
            packed_slices: Recorded::from_parts(marks(base.packed_slices), own.packed_slices),
            literal_elements: Recorded::from_parts(
                (base.literal_elements.into_iter())
                    .map(|(span, element)| (span, Some(element)))
                    .collect(),
                (own.literal_elements.into_iter())
                    .map(|(span, element)| (span, element.map(Some)))
                    .collect(),
            )
            .into(),
            oversized_literals: HashMap::new(),
            promotions: Recorded::from_parts(base.promotions, own.promotions),
            assign_sigs: HashMap::new(),
            array_from_sigs: HashMap::new(),
            conversions: Recorded::from_parts(base.conversions, own.conversions),
            array_from_calls: Recorded::from_parts(base.array_from_calls, own.array_from_calls),
            specialized_calls: Recorded::from_parts(base.specialized_calls, own.specialized_calls),
        }
    }

    /// Finish checking and hand back the recorded expression types.
    pub(super) fn finish(self) -> Typed {
        // Lowering stores a `String` as the runtime string it already knows:
        // the nominal type is the checker's (alloc proposal).
        let string = self.resolved.lang("String");
        let vec = self.resolved.lang("vec");
        let runtime = |ty: &mut Ty| {
            if let Some(runtime) = runtime_representation(ty, vec, string) {
                *ty = runtime;
            }
        };
        let (mut expr_types, mut own_types) = self.expr_types.into_inner().into_parts();
        expr_types.values_mut().for_each(runtime);
        own_types.values_mut().flatten().for_each(runtime);
        let (literal_elements, own_elements) = self.literal_elements.into_inner().into_parts();
        let (type_attr_reads, own_reads) = self.type_attr_reads.into_parts();
        let (metadata_constants, own_metadata) = self.metadata_constants.into_parts();
        let (promotions, own_promotions) = self.promotions.into_parts();
        let (conversions, own_conversions) = self.conversions.into_parts();
        let (array_from_calls, own_array_calls) = self.array_from_calls.into_parts();
        let (specialized_calls, own_calls) = self.specialized_calls.into_parts();
        let (covered, own_covered) = self.covered_tuple_matches.into_parts();
        let (stored, own_stored) = self.stored_numbers.into_parts();
        let (constructor_formats, own_formats) = self.constructor_formats.into_parts();
        let (partial_ranges, own_ranges) = self.partial_ranges.into_parts();
        let (change_reads, own_changes) = self.change_reads.into_parts();
        let (slice_constants, own_slices) = self.slice_constants.into_parts();
        let (packed_slices, own_packed) = self.packed_slices.into_parts();
        Typed {
            array_families: self
                .array_families
                .into_iter()
                .filter_map(|id| Some((id, self.resolved.persistent_id(id)?.clone())))
                .collect(),
            enum_values: std::sync::Arc::new(self.enum_values),
            fn_callees: self.fn_callees.into_inner(),
            instantiated_callees: self.instantiated_callees.into_inner(),
            testbench_only_fns: self.testbench_only_fns.into_inner(),
            expr_types,
            type_attr_reads,
            metadata_constants,
            promotions,
            conversions,
            array_from_calls,
            specialized_calls,
            covered_tuple_matches: covered.into_keys().collect(),
            stored_numbers: stored.into_keys().collect(),
            constructor_formats,
            partial_ranges,
            change_reads: change_reads.into_keys().collect(),
            shared_calls: std::collections::HashSet::new(),
            slice_constants,
            packed_slices: packed_slices.into_keys().collect(),
            literal_elements: (literal_elements.into_iter())
                .filter_map(|(span, element)| Some((span, element?)))
                .collect(),
            outside: Box::new(Outside {
                expr_types: own_types,
                literal_elements: (own_elements.into_iter())
                    .map(|(span, element)| (span, element.flatten()))
                    .collect(),
                type_attr_reads: own_reads,
                metadata_constants: own_metadata,
                promotions: own_promotions,
                conversions: own_conversions,
                array_from_calls: own_array_calls,
                specialized_calls: own_calls,
                covered_tuple_matches: own_covered,
                stored_numbers: own_stored,
                constructor_formats: own_formats,
                partial_ranges: own_ranges,
                change_reads: own_changes,
                slice_constants: own_slices,
                packed_slices: own_packed,
            }),
        }
    }

    /// First pass: record entity port types and declared attribute targets.
    pub(super) fn collect(&mut self, modules: &'a [Module]) {
        // Two passes: gather type declarations (structs, enums, aliases,
        // attrs, impls) first, so entity-port typing below can already see
        // e.g. `struct unsigned : [Logic]` regardless of module/item order.
        for m in modules {
            for item in &m.items {
                if matches!(item, Item::Entity(_)) {
                    continue;
                }
                self.collect_decl(item);
            }
        }
        // All explicit impls are known; defaults never replace their contracts.
        for implementation in modules
            .iter()
            .flat_map(|module| &module.items)
            .filter_map(|item| match item {
                Item::Impl(implementation) => Some(implementation),
                _ => None,
            })
        {
            let Some(owner) = self.type_owner(&implementation.target) else {
                continue;
            };
            let Some(contract) = implementation
                .trait_
                .as_ref()
                .and_then(|path| self.resolved.resolved(path.span))
                .and_then(|id| self.declarations.trait_decl(id))
            else {
                continue;
            };
            for function in contract.items.iter().filter(|method| method.body.is_some()) {
                self.methods
                    .entry((Some(owner), function.name.text.clone()))
                    .or_insert(MethodContract {
                        function,
                        implementation,
                    });
            }
        }
        // Resolve nominal array derivation before typing entity ports.
        self.resolve_array_families();
        self.resolve_array_elements();
        self.check_duplicate_impls(modules);
        // Checked contracts need every array family and element resolved,
        // independent of where the implementation appeared in the source.
        for item in modules.iter().flat_map(|module| &module.items) {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let of = (implementation.trait_.as_ref()).and_then(|path| self.trait_key(path));
            let array = matches!(implementation.target, Type::Indexed { vector: false, .. });
            let (named, signatures) = match of.as_deref() {
                Some("Assign") => ("assign", &mut self.assign_sigs),
                Some("From") if array => ("from", &mut self.array_from_sigs),
                _ => continue,
            };
            let function = implementation.items.iter().find_map(|item| match item {
                ImplItem::Fn(function) if function.name.text == named => {
                    self.resolved.declared(function.name.span)
                }
                _ => None,
            });
            if let Some(function) = function {
                signatures.insert(function, implementation);
            }
        }
        for m in modules {
            for item in &m.items {
                if let Item::Entity(e) = item {
                    let Some(entity_id) = self.resolved.declared(e.name.span) else {
                        continue;
                    };
                    let ports = e
                        .ports
                        .iter()
                        .map(|p| PortInfo {
                            name: p.name.text.clone(),
                            ty: self.ast_ty(&p.ty),
                            declared: p.ty.clone(),
                            dir: p.dir,
                            // An array of views applies the view per element.
                            view: self
                                .declarations
                                .applied_view(array_element(&p.ty))
                                .map(|(id, _)| id),
                            range: self.declared_range(&p.ty),
                            index_bounds: self.declared_index_bounds(&p.ty),
                        })
                        .collect();
                    if e.attrs.iter().any(|attribute| {
                        crate::resolve::is_enabled_std_test_attribute(self.resolved, attribute)
                    }) {
                        self.test_entities.insert(entity_id);
                    }
                    self.entities.insert(entity_id, ports);
                }
            }
        }
    }

    /// Collect one non-entity type declaration.
    pub(super) fn collect_decl(&mut self, item: &'a Item) {
        match item {
            Item::AttrDecl(a) => {
                let Some(id) = self.resolved.declared(a.name.span) else {
                    return;
                };
                self.attr_targets.insert(id, a.targets.clone());
                // The declared type's identity, through aliases: `[Char]` is
                // text, never a spelling (`type I = integer;` is an integer).
                let kind = match self.ast_ty(&a.ty) {
                    Ty::Named(id, _) if self.resolved.lang_of(id) == Some("bool") => {
                        AttrValueTy::Bool
                    }
                    Ty::Integer => AttrValueTy::Integer,
                    Ty::Array {
                        elem,
                        len: 0,
                        family: None,
                        ..
                    } if *elem == Ty::Char => AttrValueTy::Str,
                    _ => AttrValueTy::Other,
                };
                self.attr_value_kinds.insert(id, kind);
            }
            Item::Impl(im) => {
                if matches!(im.target, Type::Indexed { index: None, .. }) {
                    for it in &im.items {
                        if let ImplItem::Fn(f) = it {
                            self.array_methods.insert(f.name.text.clone());
                        }
                    }
                }
                // Record every impl method by (type head, name) with its
                // declared return type, so `recv.method(args)` types (spec 3.20).
                // A blanket impl's (`impl<T> ToString for T`) are every
                // type's, under `*`.
                let owner = if im.is_blanket() {
                    Some(None)
                } else {
                    self.type_owner(&im.target).map(Some)
                };
                if let Some(ty) = owner {
                    let entity = self.declarations.entity_type_id(&im.target);
                    let attribute_owner = self.type_attr_decl_owner(&im.target);
                    for it in &im.items {
                        let private = match it {
                            ImplItem::Let(declaration) => Some(&declaration.name),
                            ImplItem::Const(constant) => Some(&constant.name),
                            ImplItem::ModeField { name, .. } => Some(name),
                            _ => None,
                        };
                        if let (Some(id), Some(name)) = (entity, private) {
                            self.private_entity_members
                                .insert((id, name.text.clone()), name.span);
                        }
                        match it {
                            ImplItem::Fn(f) => {
                                let key = (ty, f.name.text.clone());
                                let method = MethodContract {
                                    function: f,
                                    implementation: im,
                                };
                                if method.has_receiver() && im.has_specialized_receiver() {
                                    self.method_overloads.entry(key).or_default().push(method);
                                    continue;
                                }
                                self.methods.insert(key.clone(), method);
                                self.method_overloads.entry(key).or_default().push(method);
                            }
                            ImplItem::Attr(declaration) => {
                                if let Some(owner) = attribute_owner {
                                    self.type_attrs
                                        .entry((owner, declaration.name.text.clone()))
                                        .or_default()
                                        .push(TypeAttributeContract {
                                            declaration,
                                            implementation: im,
                                        });
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(tr) = &im.trait_ {
                    self.register_index_contract(tr, im);
                    let Some(trait_id) = self.resolved.resolved(tr.span) else {
                        return;
                    };
                    let trait_name = self.trait_definition_key(trait_id);
                    let trait_id = self.trait_capability_id(trait_id);
                    // A conversion to or from a bare type parameter was
                    // dropped in silence, and every use of it then had no
                    // conversion (#777).
                    let parameter = |ty: &Type| {
                        matches!(ty, Type::Path(path) if matches!(
                            path.segments.as_slice(),
                            [only] if im.params.params.iter().any(|p| p.name.text == only.text && !p.is_value())
                        ))
                    };
                    if trait_name.as_deref() == Some("From") && parameter(&im.target) {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            crate::syntax::ast::type_span(&im.target),
                            "cannot implement `From` for a type parameter: the impl is for \
                             every type"
                                .to_string(),
                            "implement `Assign` for it instead, which converts where a value is stored".to_string(),
                        );
                    }
                    if let Some(mut t) = trait_name {
                        // A sized argument (`From<unsigned<8>>`) parses as an
                        // expression; `as_type` reads it as the type it spells,
                        // here and for the operator and comparison traits (#334).
                        if t == "From" {
                            let source = im
                                .trait_args
                                .first()
                                .and_then(GenericArg::as_type)
                                .and_then(|ty| self.written_conversion_head(&ty));
                            if let Some(pair) = self.written_conversion_head(&im.target).zip(source)
                            {
                                self.conversion_sigs.insert(pair);
                            }
                        }
                        // Operators key by symbol: a named trait (`impl Add<Rhs,
                        // Out> for T`) by its own, a `BinaryOperator<"sym", Rhs,
                        // Out>` by its first argument. A custom operator must
                        // declare `attr precedence = N;`; the standard symbols
                        // carry built-in precedence (spec 3.25).
                        // A prefix `UnaryOperator<"flip", Out>` keys apart
                        // from a binary operator of the same symbol.
                        let unary_custom = t == "UnaryOperator";
                        let custom = t == "BinaryOperator" || unary_custom;
                        let operator = if custom {
                            im.trait_args.first().and_then(|a| match a {
                                GenericArg::Positional(Expr::StrLit { text, .. }) => {
                                    Some(text.clone())
                                }
                                _ => None,
                            })
                        } else {
                            crate::syntax::ast::operator_trait_symbol(&t).map(str::to_string)
                        };
                        if let Some(symbol) = &operator {
                            t = if unary_custom {
                                crate::syntax::ast::unary_operator_key(symbol)
                            } else {
                                symbol.clone()
                            };
                            if let Some(named) =
                                crate::syntax::ast::operator_symbol_trait(symbol).filter(|_| custom)
                            {
                                let form = if named == "Not" {
                                    format!("{named}<Out>")
                                } else {
                                    format!("{named}<Rhs, Out>")
                                };
                                self.error_with_help(
                                    codes::TYPE_MISMATCH,
                                    im.span,
                                    format!("`{symbol}` is a standard operator, not a custom one"),
                                    format!("implement `{form}` instead"),
                                );
                            } else if !custom {
                                // A named trait's symbol is standard.
                            } else if symbol == "<=>" {
                                self.error_with_help(
                                    codes::TYPE_MISMATCH,
                                    im.span,
                                    "`<=>` is no longer an operator".to_string(),
                                    "implement `Eq<Rhs>` (`fn eq`) for `==`/`!=` and `Ord<Rhs>` (`fn lt`, `fn le`) for `<`/`<=`/`>`/`>=`".to_string(),
                                );
                            } else if crate::syntax::ast::is_reserved_operator(symbol) {
                                let hint = if crate::syntax::ast::is_comparison_operator(symbol) {
                                    " — implement `Eq` or `Ord` instead"
                                } else {
                                    " and cannot be overloaded"
                                };
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    im.span,
                                    format!("`{symbol}` is reserved by the language{hint}"),
                                );
                            } else if !crate::syntax::ast::is_builtin_operator(symbol) {
                                let precedence = im.attrs.iter().find_map(|a| {
                                    (self
                                        .attr_identity(a)
                                        .and_then(|id| self.resolved.lang_of(id))
                                        == Some("metadata_precedence"))
                                    .then_some(a)
                                    .and_then(|a| a.value.as_ref())
                                    .and_then(|v| match v {
                                        Expr::Int { text, span } => text
                                            .replace('_', "")
                                            .parse::<u8>()
                                            .ok()
                                            .map(|p| (p, *span)),
                                        _ => None,
                                    })
                                });
                                match precedence {
                                    Some((value, span)) => {
                                        if let Some((previous, previous_span)) =
                                            self.operator_precedence.get(&t).copied()
                                        {
                                            if previous != value {
                                                self.sink.emit(
                                                    Diagnostic::error(format!(
                                                        "custom operator `{symbol}` has precedence {value}, but another implementation uses {previous}"
                                                    ))
                                                    .with_code(codes::TYPE_MISMATCH)
                                                    .at(span)
                                                    .label(previous_span, "previous precedence declared here"),
                                                );
                                            }
                                        } else {
                                            self.operator_precedence
                                                .insert(t.clone(), (value, span));
                                        }
                                    }
                                    None => self.error(
                                        codes::TYPE_MISMATCH,
                                        im.span,
                                        format!(
                                            "custom operator `{symbol}` requires the core attribute binding `attr precedence = N;`"
                                        ),
                                    ),
                                }
                            }
                        }
                        // `impl Suffix<"ns", _> for T` / `impl Prefix<"x", _>
                        // for T`: the first trait argument is the affix symbol
                        // and the impl target `T` is what the literal produces
                        // (spec 3.24). std owns which affixes exist.
                        let prefix = self
                            .resolved
                            .resolved(tr.span)
                            .and_then(|id| self.resolved.lang_of(id))
                            == Some("prefix");
                        if t == "Suffix" || prefix {
                            if let Some(GenericArg::Positional(Expr::StrLit { text, .. })) =
                                im.trait_args.first()
                            {
                                if prefix {
                                    self.prefix_types
                                        .entry(text.clone())
                                        .or_default()
                                        .push(&im.target);
                                } else {
                                    self.suffix_types.entry(text.clone()).or_default().push(im);
                                }
                            }
                        }
                        // Keep original signatures: their scoped arguments determine
                        // operand and result types at each operator site.
                        // `impl Eq<Rhs> for T` / `impl Ord<Rhs> for T`: the
                        // comparisons, keyed by their representative symbol
                        // (`==` covers `!=`; `<` covers the other three).
                        let sig_symbol = match t.as_str() {
                            _ if operator.is_some() => Some(t.as_str()),
                            "Eq" => Some("=="),
                            "Ord" => Some("<"),
                            _ => None,
                        };
                        if let Some((symbol, owner)) = sig_symbol.and_then(|symbol| {
                            Some((symbol, self.written_nominal_owner(&im.target)?))
                        }) {
                            self.operator_sigs
                                .entry(symbol.to_owned())
                                .or_default()
                                .entry(owner)
                                .or_default()
                                .push(im);
                        }
                        if is_blanket_array_impl(im) {
                            let (required_trait, requirement) = self
                                .blanket_requirement(im)
                                .unwrap_or_else(|| (trait_id, t.clone()));
                            let supported = is_liftable_array_key(&t);
                            if !supported {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    im.span,
                                    format!(
                                        "element-wise array forwarding is not implemented for `{t}`"
                                    ),
                                );
                            }
                            let matching_bound = self.trait_capability_id(required_trait)
                                == trait_id
                                && requirement == t;
                            if supported && !matching_bound {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    im.span,
                                    format!(
                                        "element-wise `{t}` forwarding requires the element bound `{t}`, found `{requirement}`"
                                    ),
                                );
                            }
                            if supported && matching_bound {
                                self.blanket_array_impls.insert(t, trait_id);
                            }
                        } else if let Some(owner) = self.written_nominal_owner(&im.target) {
                            self.trait_impls.entry(trait_id).or_default().insert(owner);
                        }
                    }
                }
            }
            Item::ExternBlock { abi, fns, .. } => {
                for f in fns {
                    let Some(id) = self.resolved.declared(f.name.span) else {
                        continue;
                    };
                    if abi == "runtime" {
                        self.runtime_fns.insert(id);
                    } else if f.ret.is_none() {
                        self.void_extern_fns.insert(id);
                    }
                }
            }
            Item::View(v) => {
                let Some((id, target)) = self
                    .resolved
                    .declared(v.name.span)
                    .zip(self.declarations.view_target_id(&v.target))
                else {
                    return;
                };
                if self
                    .declarations
                    .view_for(id, target)
                    .is_some_and(|(first, _)| first != id)
                {
                    self.error(
                        codes::DUPLICATE_ITEM,
                        v.name.span,
                        format!(
                            "view `{}` is declared more than once for the same backing type",
                            v.name.text
                        ),
                    );
                }
            }
            _ => {}
        }
    }

    /// Derived-enum validation (spec 3.28): `enum B(A);` is a newtype over
    /// `A`'s variants, so `A` must itself be an enum. An enum carries no
    /// storage annotation — its width is derived from its variants and
    /// discriminants, and a specific wire width belongs to whatever carries
    /// the value (a port, a field, a function's return type), each of which
    /// already declares a type.
    ///
    /// Extension needs no check: the newtype form takes no body, so adding
    /// variants is not expressible. The older `enum B : A { … }` spelling is
    /// reported by the parser, which owns that message.
    pub(super) fn check_enum(&mut self, e: &EnumDecl) {
        let Some(repr) = &e.repr else { return };
        let Some(head) = self.type_key(repr) else {
            return;
        };
        if self
            .declarations
            .scalar_type_id(repr)
            .is_some_and(|id| self.declarations.enumeration(id).is_some())
        {
            return;
        }
        let name = &e.name.text;
        let shown = self.key_leaf(&head);
        self.error_with_help(
            codes::TYPE_MISMATCH,
            e.name.span,
            format!("`{shown}` is not an enum, so `{name}` cannot derive from it"),
            format!(
                "an enum's width is derived from its variants — write `enum {name} \
                 {{ … }}` and, where a specific width is needed, declare it at the \
                 boundary that carries the value (a port, a field, or a function's \
                 return type) and convert there"
            ),
        );
    }

    /// Fields retain their original declaration order and resolved owner.
    pub(super) fn base_struct_fields_of(&self, owner: DefId) -> Vec<String> {
        self.struct_field_declarations(owner)
            .map(|fields| fields.map(|(_, field)| field.name.text.clone()).collect())
            .unwrap_or_default()
    }

    /// How many fields a struct definition has, for positional construction.
    pub(super) fn struct_field_count(&self, id: crate::resolve::DefId) -> Option<usize> {
        let mut owner = id;
        let mut seen = HashSet::new();
        let mut count = 0usize;
        loop {
            if !seen.insert(owner) {
                return None;
            }
            let structure = self.declarations.structure(owner)?;
            count = count.checked_add(structure.fields.len())?;
            let Some(base) = self.struct_base_id(owner) else {
                return Some(count);
            };
            owner = base;
        }
    }

    /// Borrow layout fields without consulting the compatibility struct table.
    pub(super) fn struct_field_declarations(
        &self,
        mut owner: DefId,
    ) -> Option<impl Iterator<Item = (DefId, &'a Field)> + 'a> {
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(owner) {
                return None;
            }
            let structure = self.declarations.structure(owner)?;
            chain.push((owner, structure));
            let Some(base) = self.struct_base_id(owner) else {
                break;
            };
            owner = base;
        }
        Some(chain.into_iter().rev().flat_map(|(owner, structure)| {
            structure.fields.iter().map(move |field| (owner, field))
        }))
    }

    /// Borrow a field's full written type from its resolved owner or base.
    #[cfg(test)]
    pub(super) fn field_decl_ty(&self, owner: DefId, field: &str) -> Option<&'a Type> {
        Some(&self.field_declaration(owner, field)?.1.ty)
    }

    /// A field's privacy belongs to the declaration owner, not the derived type.
    pub(super) fn field_declaration(
        &self,
        owner: DefId,
        field: &str,
    ) -> Option<(DefId, &'a Field)> {
        self.declarations.field_declaration(owner, field)
    }

    fn struct_base_id(&self, owner: DefId) -> Option<DefId> {
        let structure = self.declarations.structure(owner)?;
        let base = self.declarations.normalize_type(structure.base.as_ref()?)?;
        match base.as_ref() {
            Type::Path(_) | Type::Generic { .. } => self.struct_type_id(&base),
            _ => None,
        }
    }

    pub(super) fn struct_type_id(&self, ty: &Type) -> Option<DefId> {
        let normalized = self.declarations.normalize_type(ty)?;
        let mut head = normalized.as_ref();
        while let Type::Generic { base, .. } | Type::Indexed { base, .. } = head {
            head = base;
        }
        let Type::Path(path) = head else { return None };
        let owner = self.resolved.resolved(path.span)?;
        self.declarations.structure(owner).map(|_| owner)
    }

    /// Whether `owner` is a vector family: declared `#[vector]`, or a newtype
    /// over another family. Signedness is no part of a family: it
    /// lives in its operator impls and, for std's words, a lang role.
    pub(super) fn is_array_family(&self, owner: DefId) -> bool {
        self.array_families.contains(&owner)
    }

    /// `#[vector]` structs and newtypes over them borrow their array
    /// representation, independent of collection order.
    pub(super) fn resolve_array_families(&mut self) {
        let families: Vec<DefId> = self
            .declarations
            .structures()
            .filter(|&(owner, _)| self.declarations.vector_family(owner))
            .map(|(owner, _)| owner)
            .collect();
        self.array_families.extend(families);
    }

    /// Resolve each array family's element type, following newtype chains to the
    /// underlying element.
    pub(super) fn resolve_array_elements(&mut self) {
        for &owner in &self.array_families {
            let mut current = owner;
            let mut seen = HashSet::new();
            while seen.insert(current) {
                let Some(base) = self
                    .declarations
                    .structure(current)
                    .and_then(|structure| structure.base.as_ref())
                    .and_then(|base| self.declarations.array_representation(base))
                else {
                    break;
                };
                let element_type = array_element(&base);
                let head = match element_type {
                    Type::Generic { base, .. } => base.as_ref(),
                    other => other,
                };
                let Some(element) = self.declarations.scalar_type_id(head) else {
                    break;
                };
                if self.is_array_family(element) {
                    current = element;
                } else {
                    self.array_elements.insert(owner, element);
                    break;
                }
            }
        }
    }
}

/// The element type of a (possibly nested) array type; any other type is its
/// own element.
fn array_element(mut ty: &Type) -> &Type {
    while let Type::Indexed { base, .. } = ty {
        ty = base;
    }
    ty
}

/// Return a replacement only where a registered runtime representation changes.
/// Canonical parameter IDs and value arguments survive the phase boundary.
fn runtime_representation(ty: &Ty, vec: Option<DefId>, string: Option<DefId>) -> Option<Ty> {
    if matches!(ty, Ty::Named(id, _) if Some(*id) == string) {
        return Some(Ty::Array {
            elem: Box::new(Ty::Char),
            len: 0,
            family: None,
            low: 0,
        });
    }
    if let Some(element) = vec_element(ty, vec) {
        return Some(Ty::Array {
            elem: Box::new(
                runtime_representation(element, vec, string).unwrap_or_else(|| element.clone()),
            ),
            len: 0,
            family: None,
            low: 0,
        });
    }
    match ty {
        Ty::Named(owner, Some(arguments)) => {
            let mut changed = None;
            for (position, (_, argument)) in arguments.iter().enumerate() {
                let TypeArgument::Type(argument) = argument else {
                    continue;
                };
                if let Some(runtime) = runtime_representation(argument, vec, string) {
                    let result = changed.get_or_insert_with(|| arguments.clone());
                    std::sync::Arc::make_mut(result)[position].1 = TypeArgument::Type(runtime);
                }
            }
            changed.map(|arguments| Ty::Named(*owner, Some(arguments)))
        }
        Ty::Array {
            elem,
            len,
            family,
            low,
        } => runtime_representation(elem, vec, string).map(|elem| Ty::Array {
            elem: Box::new(elem),
            len: *len,
            family: *family,
            low: *low,
        }),
        Ty::Tuple(elements) => {
            let mut changed = None;
            for (position, element) in elements.iter().enumerate() {
                if let Some(runtime) = runtime_representation(element, vec, string) {
                    changed.get_or_insert_with(|| elements.clone())[position] = runtime;
                }
            }
            changed.map(Ty::Tuple)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_representations_preserve_original_ids_values_and_shared_records() {
        use std::sync::Arc;
        let vec = DefId(10);
        let string = DefId(11);
        let count = (
            DefId(20),
            TypeArgument::Value(Some(ConstantArgument(consteval::Value::Integer(8)))),
        );
        let original = Ty::Named(
            DefId(1),
            Some(Arc::from([
                count.clone(),
                (
                    DefId(21),
                    TypeArgument::Type(Ty::Named(
                        vec,
                        Some(Arc::from([(
                            DefId(30),
                            TypeArgument::Type(Ty::named(string)),
                        )])),
                    )),
                ),
                (DefId(22), TypeArgument::Type(Ty::Natural)),
            ])),
        );
        let shared = original.clone();
        let runtime = runtime_representation(&original, Some(vec), Some(string)).unwrap();
        let Ty::Named(owner, Some(arguments)) = runtime else {
            panic!("outer owner")
        };
        assert_eq!(owner, DefId(1));
        assert_eq!(arguments[0], count);
        assert_eq!(arguments[1].0, DefId(21));
        assert_eq!(arguments[2], (DefId(22), TypeArgument::Type(Ty::Natural)));
        assert_eq!(
            arguments[1].1,
            TypeArgument::Type(Ty::Array {
                elem: Box::new(Ty::Array {
                    elem: Box::new(Ty::Char),
                    len: 0,
                    family: None,
                    low: 0
                }),
                len: 0,
                family: None,
                low: 0,
            })
        );
        assert_eq!(original, shared);
        let (Ty::Named(_, Some(original)), Ty::Named(_, Some(shared))) = (&original, &shared)
        else {
            panic!("shared arguments")
        };
        assert!(Arc::ptr_eq(original, shared));
    }

    #[test]
    fn runtime_representations_require_registered_roles_and_valid_type_slots() {
        use std::sync::Arc;
        let vec = DefId(10);
        let ty = Ty::Named(
            vec,
            Some(Arc::from([(DefId(20), TypeArgument::Type(Ty::Integer))])),
        );
        assert!(runtime_representation(&ty, None, None).is_none());
        assert!(runtime_representation(&ty, Some(DefId(99)), None).is_none());
        for arguments in [
            vec![(DefId(20), TypeArgument::Value(None))],
            vec![
                (DefId(20), TypeArgument::Type(Ty::Integer)),
                (DefId(21), TypeArgument::Type(Ty::Real)),
            ],
        ] {
            let invalid = Ty::Named(vec, Some(Arc::from(arguments)));
            assert!(runtime_representation(&invalid, Some(vec), None).is_none());
        }
        let unchanged = Ty::Named(
            DefId(1),
            Some(Arc::from([(DefId(2), TypeArgument::Type(Ty::Integer))])),
        );
        assert!(runtime_representation(&unchanged, Some(vec), None).is_none());
    }
}
