//! Declaration collection: the registries `Checker` builds before the
//! checking walk, so it can answer questions about items it has not reached.

use super::*;

impl<'a> Checker<'a> {
    /// A type in an impl's head as a pattern over the impl's parameters,
    /// type or value (`W` of `SrcPkt<W>`): each one a bare `Named` of its
    /// definition, the rest as `ast_ty` types them.
    fn impl_pattern(&self, ty: &Type, im: &crate::syntax::ast::ImplDecl) -> Ty {
        let parameter = |path: &crate::syntax::ast::Path| {
            matches!(path.segments.as_slice(), [only] if im
                .params
                .params
                .iter()
                .any(|p| p.name.text == only.text))
        };
        match ty {
            Type::Path(path) if parameter(path) => self
                .resolved
                .resolved(path.span)
                .map_or(Ty::Error, |id| Ty::Named(id, Vec::new())),
            Type::Generic { base, args, .. } => match self.ast_ty(base) {
                Ty::Named(id, _) if self.resolved.lang("vec") != Some(id) => Ty::Named(
                    id,
                    args.iter()
                        .map(|argument| {
                            argument
                                .as_type()
                                .map_or(Ty::Error, |ty| self.impl_pattern(&ty, im))
                        })
                        .collect(),
                ),
                _ => self.ast_ty(ty),
            },
            _ => self.ast_ty(ty),
        }
    }

    /// A checker over `modules`, seeded with the standard attribute targets so
    /// `std::attrs` validates like any other declaration.
    pub(super) fn new(
        sink: &'a mut DiagnosticSink,
        resolved: &'a Resolved,
        modules: &'a [Module],
    ) -> Self {
        VEC.with(|vec| vec.set(resolved.lang("vec")));
        let generic_bodies = modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Fn(f) if !f.generics.params.is_empty() && f.body.is_some() => {
                    Some((resolved.declared(f.name.span)?, f))
                }
                _ => None,
            })
            .collect();
        let generic_impls = modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Impl(im) if im.trait_.is_none() && !im.params.params.is_empty() => Some(im),
                _ => None,
            })
            .collect();
        // Seed the std::attrs targets so the standard attributes validate while
        // `std/` is still empty (mirrors the builtins seeded in siox-resolve).
        let mut attr_targets = HashMap::new();
        for (name, targets) in [
            ("test", &["entity"][..]),
            ("keep", &["let", "port"][..]),
            ("library", &["entity"][..]),
            ("name", &["entity"][..]),
            ("precedence", &["impl"][..]),
        ] {
            attr_targets.insert(
                name.to_string(),
                targets.iter().map(|s| s.to_string()).collect(),
            );
        }
        let mut attr_value_kinds = HashMap::new();
        for (name, ty) in [
            ("test", AttrValueTy::Bool),
            ("keep", AttrValueTy::Bool),
            ("library", AttrValueTy::Str),
            ("name", AttrValueTy::Str),
            ("precedence", AttrValueTy::Integer),
        ] {
            attr_value_kinds.insert(name.to_string(), ty);
        }
        let file_modules: HashMap<crate::diag::FileId, String> = modules
            .iter()
            .map(|module| {
                let name = module
                    .path
                    .segments
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                (module.span.file, name)
            })
            .collect();
        let entity_names = modules
            .iter()
            .flat_map(|module| module.items.iter())
            .filter_map(|item| match item {
                Item::Entity(entity) => resolved
                    .declared(entity.name.span)
                    .and_then(|id| resolved.qualified_name(id)),
                _ => None,
            })
            .collect();
        let trait_visibility = modules
            .iter()
            .flat_map(|module| module.items.iter())
            .filter_map(|item| match item {
                Item::Trait(trait_) => resolved
                    .declared(trait_.name.span)
                    .and_then(|id| {
                        let definition = resolved.def(id)?;
                        if is_compiler_trait(resolved, id) {
                            Some(definition.name.clone())
                        } else {
                            resolved.qualified_name(id)
                        }
                    })
                    .map(|key| {
                        (
                            key,
                            (
                                trait_.is_pub,
                                file_modules
                                    .get(&trait_.span.file)
                                    .cloned()
                                    .unwrap_or_else(|| format!("<file:{}>", trait_.span.file.0)),
                                trait_.name.span,
                            ),
                        )
                    }),
                _ => None,
            })
            .collect();
        Checker {
            generic_bodies,
            generic_impls,
            type_bindings: std::cell::RefCell::new(HashMap::new()),
            instantiated: std::cell::RefCell::new(HashSet::new()),
            instantiating: std::cell::RefCell::new(Vec::new()),
            test_entities: HashSet::new(),
            in_testbench: std::cell::Cell::new(false),
            in_initializer: std::cell::Cell::new(false),
            in_fn_body: std::cell::Cell::new(false),
            body_span: std::cell::Cell::new(None),
            in_match_arm: std::cell::Cell::new(false),
            growable_arms: std::cell::Cell::new(None),
            in_process: std::cell::Cell::new(false),
            type_params: std::cell::RefCell::new(HashSet::new()),
            sink,
            resolved,
            entities: HashMap::new(),
            attr_targets,
            attr_value_kinds,
            trait_impls: HashMap::new(),
            trait_defaults: HashMap::new(),
            trait_default_bodies: HashMap::new(),
            trait_impl_sites: HashSet::new(),
            trait_impls_by_type: HashMap::new(),
            impl_bounds: HashMap::new(),
            type_param_positions: HashMap::new(),
            trait_required: HashMap::new(),
            trait_signatures: HashMap::new(),
            trait_visibility,
            operator_sigs: HashMap::new(),
            index_sigs: HashMap::new(),
            operator_precedence: HashMap::new(),
            enum_variants: HashMap::new(),
            own_variants: HashMap::new(),
            own_numbers: HashMap::new(),
            enum_bases: HashMap::new(),
            conversion_sigs: HashSet::new(),
            structs: HashMap::new(),
            field_visibility: HashMap::new(),
            struct_field_types: HashMap::new(),
            field_decl_types: HashMap::new(),
            struct_params: HashMap::new(),
            literal_bindings: std::cell::RefCell::new(Vec::new()),
            array_bounds: std::cell::RefCell::new(HashMap::new()),
            views: HashMap::new(),
            array_families: HashSet::new(),
            trait_contracts: HashMap::new(),
            array_elements: HashMap::new(),
            blanket_array_impls: HashMap::new(),
            generic_fns: HashMap::new(),
            generic_methods: HashMap::new(),
            static_method_params: HashMap::new(),
            fn_arity: HashMap::new(),
            fn_param_types: HashMap::new(),
            fn_return_types: HashMap::new(),
            void_extern_fns: HashSet::new(),
            aggregate_extern_fns: HashSet::new(),
            current_fn: std::cell::Cell::new(None),
            testbench_only_fns: Default::default(),
            fn_callees: Default::default(),
            hardware_fn_calls: Default::default(),
            const_types: HashMap::new(),
            const_values: HashMap::new(),
            suffix_types: HashMap::new(),
            integer_suffixes: HashSet::new(),
            prefix_types: HashMap::new(),
            aliases: HashMap::new(),
            expanding: std::cell::RefCell::new(HashSet::new()),
            methods: HashMap::new(),
            method_ids: HashMap::new(),
            receiver_members: HashSet::new(),
            static_owners: HashMap::new(),
            method_traits: HashMap::new(),
            array_methods: HashSet::new(),
            method_param_types: HashMap::new(),
            method_overloads: HashMap::new(),
            method_has_self: HashMap::new(),
            method_visibility: HashMap::new(),
            private_entity_members: HashMap::new(),
            view_dirs: HashMap::new(),
            expr_types: std::cell::RefCell::new(HashMap::new()),
            type_cache: std::cell::RefCell::new(HashMap::new()),
            covered_tuple_matches: HashSet::new(),
            checked_struct_literals: std::cell::RefCell::new(HashSet::new()),
            current_self_ty: std::cell::RefCell::new(None),
            current_impl_owner: std::cell::RefCell::new(None),
            in_entity_impl: std::cell::Cell::new(false),
            file_modules,
            entity_names,
            type_attrs: HashMap::new(),
            type_attr_reads: HashMap::new(),
            constructor_formats: HashMap::new(),
            partial_ranges: HashMap::new(),
            slice_constants: HashMap::new(),
            packed_slices: HashSet::new(),
            literal_elements: Default::default(),
            specializations: HashMap::new(),
            specialized_methods: HashMap::new(),
            specialized_calls: std::cell::RefCell::new(HashMap::new()),
            conflicting_attr_reads: HashSet::new(),
            conflicting_expr_types: HashSet::new(),
            promotions: HashMap::new(),
            into_sigs: HashMap::new(),
            conversions: HashMap::new(),
        }
    }

    /// Finish checking and hand back the recorded expression types.
    pub(super) fn finish(self) -> Typed {
        let array_families = self
            .resolved
            .defs()
            .iter()
            .enumerate()
            .filter(|(_, definition)| definition.kind == crate::resolve::DefKind::Struct)
            .filter_map(|(index, _)| {
                let id = DefId(index as u32);
                let key = self.definition_key_str(id)?;
                self.array_families
                    .contains(key)
                    .then(|| (key.to_string(), id))
            })
            .collect();
        // Lowering stores a `String` as the runtime string it already knows:
        // the nominal type is the checker's (alloc proposal).
        let string = self.resolved.lang("String");
        let mut expr_types = self.expr_types.into_inner();
        if let Some(string) = string {
            for ty in expr_types.values_mut() {
                runtime_string(ty, string);
            }
        }
        // A `Vec<T>` is the runtime array of `T` (vec phase 2).
        if let Some(vec) = self.resolved.lang("vec") {
            for ty in expr_types.values_mut() {
                runtime_vec(ty, vec);
            }
        }
        Typed {
            array_families,
            trait_contracts: self.trait_contracts,
            expr_types,
            type_attr_reads: self.type_attr_reads,
            promotions: self.promotions,
            conversions: self.conversions,
            covered_tuple_matches: self.covered_tuple_matches,
            constructor_formats: self.constructor_formats,
            partial_ranges: self.partial_ranges,
            shared_calls: std::collections::HashSet::new(),
            slice_constants: self.slice_constants,
            packed_slices: self.packed_slices,
            literal_elements: (self.literal_elements.into_inner().into_iter())
                .filter_map(|(span, element)| Some((span, element?)))
                .collect(),
            specialized_calls: self.specialized_calls.into_inner(),
        }
    }

    /// First pass: record entity port types and declared attribute targets.
    pub(super) fn collect(&mut self, modules: &[Module]) {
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
        // A newtype deriving from another nominal array family is itself one
        // (`struct Byte : unsigned<8>`); resolve that transitively before typing
        // ports, so such a type is treated as a numeric vector.
        // A trait's defaulted methods belong to every type that implements it
        // and did not provide its own. Collection order is not guaranteed — a
        // trait may be declared after the impl — so this is a second pass.
        let mut inherited: Vec<InheritedMethodSignature> = Vec::new();
        for (ty, traits) in &self.trait_impls_by_type {
            for tr in traits {
                let Some(methods) = self.trait_defaults.get(tr) else {
                    continue;
                };
                for (name, ret, params, has_self) in methods {
                    inherited.push((
                        ty.clone(),
                        name.clone(),
                        ret.clone(),
                        params.clone(),
                        *has_self,
                    ));
                }
            }
        }
        for (ty, name, ret, params, has_self) in inherited {
            let key = (ty, name);
            self.methods.entry(key.clone()).or_insert(ret);
            self.method_param_types.entry(key.clone()).or_insert(params);
            self.method_has_self.entry(key).or_insert(has_self);
        }
        // A specialized impl's owner (`Vector<_, 3>`) has every method of the
        // general one (`Vector`) it does not declare itself.
        let specialized: Vec<(String, String)> = self
            .specializations
            .iter()
            .flat_map(|(head, specs)| specs.iter().map(|(_, key)| (head.clone(), key.clone())))
            .collect();
        macro_rules! inherit {
            ($($map:ident),*) => {$(
                let general: Vec<_> = self
                    .$map
                    .iter()
                    .filter(|((owner, _), _)| specialized.iter().any(|(head, _)| head == owner))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                for ((owner, name), value) in general {
                    for (head, key) in &specialized {
                        if *head == owner {
                            self.$map.entry((key.clone(), name.clone())).or_insert(value.clone());
                        }
                    }
                }
            )*};
        }
        inherit!(
            methods,
            method_ids,
            method_param_types,
            method_overloads,
            method_has_self,
            method_visibility,
            generic_methods,
            static_method_params,
            method_traits
        );
        self.resolve_array_families();
        // A sized index-contract argument names its vector family, or nothing
        // when it is an array of plain elements (#493).
        let families = self.array_families.clone();
        for signatures in self.index_sigs.values_mut() {
            for (index, value, _) in signatures.iter_mut() {
                for key in [index, value] {
                    if let Some(sized) = key.as_ref().and_then(|k| k.strip_suffix("[]")) {
                        *key = families.contains(sized).then(|| sized.to_string());
                    }
                }
            }
        }
        self.resolve_array_elements();
        for m in modules {
            for item in &m.items {
                if let Item::Entity(e) = item {
                    let Some(entity_key) = self.declaration_key(e.name.span) else {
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
                                .type_key(array_element(&p.ty))
                                .filter(|key| self.views.contains_key(key)),
                            range: self.declared_range(&p.ty),
                            index_bounds: self.declared_index_bounds(&p.ty),
                        })
                        .collect();
                    if e.attrs.iter().any(|attribute| {
                        crate::resolve::is_enabled_std_test_attribute(self.resolved, attribute)
                    }) {
                        self.test_entities.insert(entity_key.clone());
                    }
                    self.entities.insert(entity_key, ports);
                }
            }
        }
        // (inherited enum variants are expanded in collect_decl's tail)
        self.break_derivation_cycles();
        self.expand_inherited_variants();
    }

    /// Collect one non-entity type declaration.
    pub(super) fn collect_decl(&mut self, item: &Item) {
        match item {
            Item::AttrDecl(a) => {
                let targets = a.targets.iter().map(|t| t.text.clone()).collect();
                self.attr_targets.insert(a.name.text.clone(), targets);
                let kind = match type_head_name(&a.ty) {
                    Some("Bool") => AttrValueTy::Bool,
                    // Fixed text, `[Char]`.
                    Some("Char") if matches!(a.ty, Type::Indexed { index: None, .. }) => {
                        AttrValueTy::Str
                    }
                    Some("integer") => AttrValueTy::Integer,
                    _ => AttrValueTy::Other,
                };
                self.attr_value_kinds.insert(a.name.text.clone(), kind);
            }
            Item::Impl(im) => {
                // An impl's own constants are constants like a module's: a
                // value checked against a width (`let k: unsigned<4> =
                // LIMIT` with `LIMIT = 20`) passed and truncated (#657).
                for item in &im.items {
                    if let ImplItem::Const(constant) = item {
                        if let Some(id) = self.resolved.declared(constant.name.span) {
                            self.const_types.insert(id, constant.ty.clone());
                            self.const_values.insert(id, constant.value.clone());
                        }
                    }
                }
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
                    Some("*".to_string())
                } else {
                    self.type_key(&im.target)
                        .map(|head| self.specialized_owner(&head, im).unwrap_or(head))
                };
                if let Some(ty) = owner {
                    for it in &im.items {
                        match it {
                            ImplItem::Fn(f) => {
                                let key = (ty.clone(), f.name.text.clone());
                                self.methods.insert(key.clone(), f.ret.clone());
                                if f.is_static {
                                    let params = f
                                        .params
                                        .iter()
                                        .filter(|parameter| !parameter.is_self)
                                        .map(|parameter| parameter.ty.clone())
                                        .collect();
                                    self.static_method_params.insert(key.clone(), params);
                                    self.static_owners
                                        .entry(f.name.text.clone())
                                        .and_modify(|owner| {
                                            if owner.as_ref() != Some(&ty) {
                                                *owner = None;
                                            }
                                        })
                                        .or_insert_with(|| Some(ty.clone()));
                                }
                                if !f.generics.params.is_empty() {
                                    let params = f
                                        .params
                                        .iter()
                                        .filter(|parameter| !parameter.is_self)
                                        .map(|parameter| parameter.ty.clone())
                                        .collect();
                                    self.generic_methods
                                        .insert(key.clone(), (f.generics.params.clone(), params));
                                }
                                if let Some(id) = self.resolved.declared(f.name.span) {
                                    self.method_ids.entry(key.clone()).or_default().push(id);
                                    // A bare call from the impl's own body
                                    // (`sum_to(4)`) is checked like a free
                                    // function's (#391); a generic one is
                                    // left to its qualified calls.
                                    if im.params.params.is_empty() && f.generics.params.is_empty() {
                                        let params: Vec<_> = f
                                            .params
                                            .iter()
                                            .filter(|parameter| !parameter.is_self)
                                            .map(|parameter| parameter.ty.clone())
                                            .collect();
                                        self.fn_arity.insert(id, params.len());
                                        self.fn_param_types.insert(id, params);
                                        self.fn_return_types.insert(id, f.ret.clone());
                                    }
                                    if !f.is_static && !self.entity_names.contains(&ty) {
                                        self.receiver_members.insert(id);
                                    }
                                }
                                if let Some(name) =
                                    im.trait_.as_ref().and_then(|path| self.trait_key(path))
                                {
                                    let traits = self.method_traits.entry(key.clone()).or_default();
                                    if !traits.contains(&name) {
                                        traits.push(name);
                                    }
                                }
                                let params: MethodParams = f
                                    .params
                                    .iter()
                                    .filter(|parameter| !parameter.is_self)
                                    .map(|parameter| parameter.ty.clone())
                                    .collect();
                                self.method_overloads
                                    .entry(key.clone())
                                    .or_default()
                                    .push(params.clone());
                                self.method_param_types.insert(key.clone(), params);
                                self.method_has_self.insert(
                                    key,
                                    f.params.iter().any(|parameter| parameter.is_self),
                                );
                                let trait_contract = im
                                    .trait_
                                    .as_ref()
                                    .and_then(|path| self.trait_key(path))
                                    .and_then(|key| self.trait_visibility.get(&key).cloned());
                                self.method_visibility.insert(
                                    (ty.clone(), f.name.text.clone()),
                                    MemberVisibility {
                                        is_pub: trait_contract
                                            .as_ref()
                                            .map(|(is_pub, _, _)| *is_pub)
                                            .unwrap_or(f.is_pub || im.trait_.is_some()),
                                        type_private: im.trait_.is_none(),
                                        owner: ty.clone(),
                                        module: trait_contract
                                            .as_ref()
                                            .map(|(_, module, _)| module.clone())
                                            .unwrap_or_else(|| self.module_of(im.span)),
                                        span: trait_contract
                                            .map(|(_, _, span)| span)
                                            .unwrap_or(f.name.span),
                                    },
                                );
                            }
                            ImplItem::Let(declaration) if self.entity_names.contains(&ty) => {
                                self.private_entity_members.insert(
                                    (ty.clone(), declaration.name.text.clone()),
                                    declaration.name.span,
                                );
                            }
                            ImplItem::Const(constant) if self.entity_names.contains(&ty) => {
                                self.private_entity_members.insert(
                                    (ty.clone(), constant.name.text.clone()),
                                    constant.name.span,
                                );
                            }
                            ImplItem::ModeField { name, .. } if self.entity_names.contains(&ty) => {
                                self.private_entity_members
                                    .insert((ty.clone(), name.text.clone()), name.span);
                            }
                            ImplItem::Attr(declaration) => {
                                self.type_attrs.insert(
                                    (ty.clone(), declaration.name.text.clone()),
                                    declaration.clone(),
                                );
                            }
                            _ => {}
                        }
                    }
                }
                // Where each type parameter of `impl<K, V> M<K, V>` sits in
                // the target's arguments: a method's `-> V` on an
                // `M<integer, Bit>` is a `Bit` (`ast_ty_for_owner`).
                if let (None, Type::Generic { args, .. }, Some(ty)) =
                    (&im.trait_, &im.target, self.type_key(&im.target))
                {
                    for (position, argument) in args.iter().enumerate() {
                        if let Some(Type::Path(path)) = argument.as_type() {
                            if let [name] = path.segments.as_slice() {
                                if im
                                    .params
                                    .params
                                    .iter()
                                    .any(|p| p.name.text == name.text && !p.is_value())
                                {
                                    self.type_param_positions
                                        .entry(ty.clone())
                                        .or_default()
                                        .insert(name.text.clone(), position);
                                }
                            }
                        }
                    }
                }
                // Record `impl Trait for Type` so trait-driven checks (e.g.
                // conditions) can ask "does T implement Trait?".
                if let (Some(tr), Some(ty)) = (&im.trait_, self.type_key(&im.target)) {
                    if let Some(key) = self.trait_key(tr) {
                        // `impl Foo for S` twice: each call took whichever
                        // impl lowering met last (#603). Arguments tell
                        // impls apart (`Add<time, time>`, `Add<integer,
                        // time>`), so they are part of the identity.
                        use crate::syntax::pretty::{expr_string, type_str};
                        let arguments: Vec<String> = im
                            .trait_args
                            .iter()
                            .map(|argument| match argument {
                                GenericArg::Positional(value) => expr_string(value),
                                GenericArg::PositionalType(ty) => type_str(ty),
                                GenericArg::Named { name, value } => {
                                    format!("{} = {}", name.text, expr_string(value))
                                }
                                GenericArg::NamedType { name, ty } => {
                                    format!("{} = {}", name.text, type_str(ty))
                                }
                            })
                            .collect();
                        let identity = (key.clone(), arguments.join(", "), ty.clone());
                        if im.params.params.is_empty() && !self.trait_impl_sites.insert(identity) {
                            self.error_with_help(
                                codes::DUPLICATE_ITEM,
                                tr.span,
                                format!(
                                    "duplicate implementation of `{}` for `{}`",
                                    tr.segments
                                        .iter()
                                        .map(|s| s.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join("::"),
                                    self.key_leaf(&ty)
                                ),
                                "keep one `impl` block for this trait and type".to_string(),
                            );
                        }
                        if let Type::Generic { args, .. } = &im.target {
                            for (position, argument) in args.iter().enumerate() {
                                if let Some(Type::Path(path)) = argument.as_type() {
                                    if let [name] = path.segments.as_slice() {
                                        if im
                                            .params
                                            .params
                                            .iter()
                                            .any(|p| p.name.text == name.text && !p.is_value())
                                        {
                                            self.type_param_positions
                                                .entry(ty.clone())
                                                .or_default()
                                                .insert(name.text.clone(), position);
                                        }
                                    }
                                }
                            }
                            let bounds: Vec<(usize, String)> =
                                args.iter()
                                    .enumerate()
                                    .filter_map(|(position, argument)| {
                                        let Some(Type::Path(path)) = argument.as_type() else {
                                            return None;
                                        };
                                        let [name] = path.segments.as_slice() else {
                                            return None;
                                        };
                                        let parameter =
                                            im.params.params.iter().find(|p| {
                                                p.name.text == name.text && !p.is_value()
                                            })?;
                                        let Some(Type::Path(bound)) = &parameter.bound else {
                                            return None;
                                        };
                                        Some((position, self.trait_key(bound)?))
                                    })
                                    .collect();
                            if !bounds.is_empty() {
                                self.impl_bounds.insert((key.clone(), ty.clone()), bounds);
                            }
                        }
                        self.trait_impls_by_type.entry(ty).or_default().push(key);
                    }
                }
                if let Some(tr) = &im.trait_ {
                    let trait_name = self.trait_key(tr);
                    // A conversion to or from a bare type parameter was
                    // dropped in silence, and every use of it then had no
                    // conversion (#777).
                    let parameter = |ty: &Type| {
                        matches!(ty, Type::Path(path) if matches!(
                            path.segments.as_slice(),
                            [only] if im.params.params.iter().any(|p| p.name.text == only.text && !p.is_value())
                        ))
                    };
                    let trait_leaf = tr.segments.last().map(|s| s.text.as_str());
                    if trait_leaf == Some("From") && parameter(&im.target) {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            crate::syntax::ast::type_span(&im.target),
                            "cannot implement `From` for a type parameter: the impl is for \
                             every type"
                                .to_string(),
                            "implement `Into<T>` on the source type instead".to_string(),
                        );
                    }
                    // `impl Into<..> for [T; N]` has no head of its own.
                    let target = self.type_key(&im.target).or_else(|| {
                        generic_array_source(&im.target, im).then(|| "*[]".to_string())
                    });
                    if let (Some(mut t), Some(ty)) = (trait_name, target) {
                        if t == "Into" {
                            // Kept as patterns, each of the impl's type
                            // parameters an argument of its own, which a
                            // conversion binds (#779); `ast_ty` erased every
                            // argument for one it could not type. And
                            // `Into<Swapped<B, A>>` parses as a call (two
                            // arguments), which the two forms did not read.
                            let target =
                                im.trait_args.first().and_then(|argument| match argument {
                                    GenericArg::Positional(Expr::Path(path)) => Some(Ty::Named(
                                        self.resolved.resolved(path.span)?,
                                        Vec::new(),
                                    )),
                                    other => other.as_type().map(|ty| self.impl_pattern(&ty, im)),
                                });
                            let source = self.impl_pattern(&im.target, im);
                            // `impl<T> Into<T> for Box<T>`: its target is
                            // whatever `T` binds, keyed `*` (#777).
                            let parameter_target = target.as_ref().is_some_and(|t| {
                                matches!(t, Ty::Named(id, arguments)
                                    if arguments.is_empty()
                                        && self.resolved.kind_of(*id)
                                            == Some(crate::resolve::DefKind::Param))
                            });
                            let target_key = if parameter_target {
                                Some("*".to_string())
                            } else {
                                target.as_ref().and_then(|t| self.conversion_key(t))
                            };
                            // An array of the impl's own type parameter (`impl<T,
                            // N: integer> Into<Vector<T, N>> for [T; N]`) takes
                            // any array, keyed `*[]`.
                            let source_key = if generic_array_source(&im.target, im) {
                                Some("*[]".to_string())
                            } else {
                                self.conversion_key(&source)
                            };
                            if let (Some(target_ty), Some(target), Some(source_key)) =
                                (target.clone(), target_key, source_key)
                            {
                                self.into_sigs
                                    .entry((target, source_key))
                                    .or_default()
                                    .push((target_ty, source, !im.params.params.is_empty()));
                            }
                        }
                        // A sized argument (`From<unsigned<8>>`) parses as an
                        // expression; `as_type` reads it as the type it spells,
                        // here and for the operator and comparison traits (#334).
                        if t == "From" {
                            let source = im
                                .trait_args
                                .first()
                                .and_then(GenericArg::as_type)
                                .and_then(|ty| self.type_key(&ty));
                            // `impl<T> From<T> for Box<T>` takes any source,
                            // which becomes the argument (#608).
                            let generic = im
                                .trait_args
                                .first()
                                .and_then(GenericArg::as_type)
                                .is_some_and(|source| {
                                    matches!(&source, Type::Path(path)
                                    if path.segments.len() == 1
                                        && im.params.params.iter().any(|p| {
                                            p.name.text == path.segments[0].text && !p.is_value()
                                        }))
                                });
                            if generic {
                                self.conversion_sigs.insert((ty.clone(), "*".to_string()));
                            } else if let Some(source) = source {
                                self.conversion_sigs.insert((ty.clone(), source));
                            }
                        }
                        // Operators key by symbol: a named trait (`impl Add<Rhs,
                        // Out> for T`) by its own, a `BinaryOperator<"sym", Rhs,
                        // Out>` by its first argument. A custom operator must
                        // declare `attr precedence = N;`; the standard symbols
                        // carry built-in precedence (spec 3.25).
                        let trait_name = t.clone();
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
                                    (a.name
                                        .segments
                                        .last()
                                        .is_some_and(|n| n.text == "precedence"))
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
                                            "custom operator `{symbol}` requires `#[precedence = N]`"
                                        ),
                                    ),
                                }
                            }
                        }
                        // `impl Suffix<"ns", _> for T` / `impl Prefix<"x", _>
                        // for T`: the first trait argument is the affix symbol
                        // and the impl target `T` is what the literal produces
                        // (spec 3.24). std owns which affixes exist.
                        if t == "Suffix" || t == "Prefix" {
                            if let Some(GenericArg::Positional(Expr::StrLit { text, .. })) =
                                im.trait_args.first()
                            {
                                let table = if t == "Suffix" {
                                    &mut self.suffix_types
                                } else {
                                    &mut self.prefix_types
                                };
                                table.entry(text.clone()).or_default().push(ty.clone());
                                // `impl Suffix<"ns", integer>` takes whole
                                // numbers only (#612).
                                let integer = |name: &str| name == "integer";
                                let whole = match im.trait_args.get(1) {
                                    Some(GenericArg::Positional(Expr::Path(path))) => {
                                        path.segments.last().is_some_and(|s| integer(&s.text))
                                    }
                                    Some(GenericArg::PositionalType(Type::Path(path))) => {
                                        path.segments.last().is_some_and(|s| integer(&s.text))
                                    }
                                    _ => false,
                                };
                                if t == "Suffix" && whole {
                                    self.integer_suffixes.insert(text.clone());
                                }
                            }
                        }
                        // Operator overload signature: `input`/`output` are the
                        // trait's `Rhs`/`Out` arguments (after a custom
                        // operator's symbol; `Not<Out>` has no `Rhs`), falling
                        // back to the method's rhs-param / return types.
                        if operator.is_some() {
                            let unary =
                                matches!(trait_name.as_str(), "Not" | "Neg") || unary_custom;
                            let skip = usize::from(custom);
                            let arg_name = |index: usize| {
                                let index = if unary { index.checked_sub(1)? } else { index };
                                im.trait_args
                                    .get(index + skip)
                                    .and_then(GenericArg::as_type)
                                    .and_then(|ty| self.operand_key(&ty))
                            };
                            let input = arg_name(0).or_else(|| {
                                im.items.iter().find_map(|item| match item {
                                    ImplItem::Fn(f) => f
                                        .params
                                        .iter()
                                        .find(|p| !p.is_self)
                                        .and_then(|p| p.ty.as_ref())
                                        .and_then(|ty| self.operand_key(ty)),
                                    _ => None,
                                })
                            });
                            let output = arg_name(1).or_else(|| {
                                im.items.iter().find_map(|item| match item {
                                    ImplItem::Fn(f) => {
                                        f.ret.as_ref().and_then(|ty| self.type_key(ty))
                                    }
                                    _ => None,
                                })
                            });
                            let written = im
                                .trait_args
                                .get(usize::from(!unary) + skip)
                                .and_then(GenericArg::as_type)
                                .or_else(|| {
                                    im.items.iter().find_map(|item| match item {
                                        ImplItem::Fn(f) => f.ret.clone(),
                                        _ => None,
                                    })
                                });
                            // A tuple output has no key, and dropping it
                            // dropped its written type too: the result typed
                            // as the operand (#639). It keeps a head no type
                            // names; the written type gives the result.
                            let output = output.or_else(|| {
                                matches!(written, Some(Type::Tuple { .. }))
                                    .then(|| "(..)".to_string())
                            });
                            self.operator_sigs
                                .entry((t.clone(), ty.clone()))
                                .or_default()
                                .push((input, output.map(|head| (head, written))));
                        }
                        // `impl Eq<Rhs> for T` / `impl Ord<Rhs> for T`: the
                        // comparisons, keyed by their representative symbol
                        // (`==` covers `!=`; `<` covers the other three).
                        if t == "Eq" || t == "Ord" {
                            let input = im
                                .trait_args
                                .first()
                                .and_then(GenericArg::as_type)
                                .and_then(|ty| self.type_key(&ty));
                            let symbol = if t == "Eq" { "==" } else { "<" };
                            self.operator_sigs
                                .entry((symbol.to_string(), ty.clone()))
                                .or_default()
                                .push((input, Some(("Bool".to_string(), None))));
                        }
                        if matches!(t.as_str(), "Index" | "IndexAssign") {
                            let arg_name = |index: usize| {
                                im.trait_args.get(index).and_then(|a| match a {
                                    GenericArg::Positional(Expr::Path(p)) => self.path_key(p),
                                    // `unsigned<8>` in argument position parses as
                                    // an index of `unsigned`; it recorded nothing,
                                    // and the contract then accepted any value,
                                    // `m[0] = 3.14` included (#493).
                                    // ponytail: the family is recorded, not the
                                    // width; keep the full type if widths matter.
                                    GenericArg::Positional(Expr::Index { base, .. }) => {
                                        match base.as_ref() {
                                            // Marked `[]` until families are
                                            // known: an element array
                                            // (`[integer; 2]`) records none.
                                            Expr::Path(p) => self.path_key(p).map(|k| k + "[]"),
                                            _ => None,
                                        }
                                    }
                                    // An element array, `[integer; 2]`, records none.
                                    GenericArg::PositionalType(Type::Indexed {
                                        vector: false,
                                        ..
                                    }) => None,
                                    GenericArg::PositionalType(ty) => self.type_key(ty),
                                    _ => None,
                                })
                            };
                            let index_type = arg_name(0);
                            let value_type = arg_name(1);
                            let written = im.trait_args.get(1).and_then(GenericArg::as_type);
                            self.index_sigs
                                .entry((t.clone(), ty.clone()))
                                .or_default()
                                .push((index_type, value_type, written));
                        }
                        if is_blanket_array_impl(im) {
                            let requirement =
                                self.blanket_requirement(im).unwrap_or_else(|| t.clone());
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
                            let matching_bound = requirement == t;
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
                                self.blanket_array_impls.insert(t, requirement);
                            }
                        } else {
                            // A named operator trait is a bound by its own name
                            // (`T: Add<T, T>`) as well as by its symbol.
                            if operator.is_some() && !custom {
                                self.trait_impls
                                    .entry(trait_name)
                                    .or_default()
                                    .insert(ty.clone());
                            }
                            self.trait_impls.entry(t).or_default().insert(ty);
                        }
                    }
                }
            }
            Item::Trait(t) => {
                let Some(trait_key) = self
                    .resolved
                    .declared(t.name.span)
                    .and_then(|id| self.trait_definition_key(id))
                else {
                    return;
                };
                let required = t
                    .items
                    .iter()
                    .filter(|f| f.body.is_none())
                    .map(|f| f.name.text.clone())
                    .collect();
                self.trait_required.insert(trait_key.clone(), required);
                if let Some(id) = self.resolved.declared(t.name.span) {
                    let mut contract = TraitContract::default();
                    for method in &t.items {
                        if let Some(method_id) = self.resolved.declared(method.name.span) {
                            if method.body.is_some() {
                                contract.default_methods.push(method_id);
                            } else {
                                contract.required_methods.push(method_id);
                            }
                        }
                    }
                    self.trait_contracts.insert(id, contract);
                }
                // core's traits are the compiler's hooks, read by the compiler
                // and not by their written signatures (`From`'s `from(v:
                // Self)`, `Suffix`'s `suffix`): only the rest are contracts.
                let hook = self
                    .resolved
                    .declared(t.name.span)
                    .is_some_and(|id| is_compiler_trait(self.resolved, id))
                    || trait_key.starts_with("core::");
                if !hook {
                    self.trait_signatures.insert(
                        trait_key.clone(),
                        (
                            t.params
                                .params
                                .iter()
                                .map(|p| p.name.text.clone())
                                .collect(),
                            t.items.clone(),
                        ),
                    );
                }
                if t.params.params.is_empty() {
                    self.trait_default_bodies.insert(
                        trait_key.clone(),
                        t.items
                            .iter()
                            .filter(|f| f.body.is_some())
                            .cloned()
                            .collect(),
                    );
                }
                self.trait_defaults.insert(
                    trait_key,
                    t.items
                        .iter()
                        .filter(|f| f.body.is_some())
                        .map(|f| {
                            (
                                f.name.text.clone(),
                                f.ret.clone(),
                                f.params
                                    .iter()
                                    .filter(|parameter| !parameter.is_self)
                                    .map(|parameter| parameter.ty.clone())
                                    .collect(),
                                f.params.iter().any(|parameter| parameter.is_self),
                            )
                        })
                        .collect(),
                );
            }
            Item::Enum(e) => {
                let Some(enum_key) = self.declaration_key(e.name.span) else {
                    return;
                };
                let vars: Vec<String> = e.variants.iter().map(|v| v.name.text.clone()).collect();
                self.own_variants.insert(enum_key.clone(), vars.clone());
                let numbers = e.variants.iter().map(|v| v.value.clone()).collect();
                self.own_numbers.insert(enum_key.clone(), numbers);
                self.enum_variants.insert(enum_key.clone(), vars);
                if let Some(t) = &e.repr {
                    if let Some(base) = self.type_key(t) {
                        self.enum_bases.insert(enum_key, base);
                    }
                }
            }
            Item::ExternBlock { fns, .. } => {
                for f in fns {
                    let Some(id) = self.resolved.declared(f.name.span) else {
                        continue;
                    };
                    self.fn_arity
                        .insert(id, f.params.iter().filter(|p| !p.is_self).count());
                    self.fn_param_types.insert(
                        id,
                        f.params
                            .iter()
                            .filter(|p| !p.is_self)
                            .map(|p| p.ty.clone())
                            .collect(),
                    );
                    self.fn_return_types.insert(id, f.ret.clone());
                    if f.ret.is_none() {
                        self.void_extern_fns.insert(id);
                    }
                }
            }
            Item::Const(constant) => {
                if let Some(id) = self.resolved.declared(constant.name.span) {
                    self.const_types.insert(id, constant.ty.clone());
                    self.const_values.insert(id, constant.value.clone());
                }
            }
            Item::Fn(f) if !f.generics.params.is_empty() => {
                let Some(id) = self.resolved.declared(f.name.span) else {
                    return;
                };
                self.fn_arity
                    .insert(id, f.params.iter().filter(|p| !p.is_self).count());
                let params = f
                    .params
                    .iter()
                    .filter(|p| !p.is_self)
                    .map(|p| p.ty.clone())
                    .collect();
                self.generic_fns
                    .insert(id, (f.generics.params.clone(), params));
                self.fn_param_types.insert(
                    id,
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| p.ty.clone())
                        .collect(),
                );
                self.fn_return_types.insert(id, f.ret.clone());
            }
            Item::Fn(f) => {
                let Some(id) = self.resolved.declared(f.name.span) else {
                    return;
                };
                self.fn_arity
                    .insert(id, f.params.iter().filter(|p| !p.is_self).count());
                // Concrete functions can validate every parameter directly;
                // the generic arm above records the same shape and defers only
                // type-parameter substitution to each call site.
                self.fn_param_types.insert(
                    id,
                    f.params
                        .iter()
                        .filter(|p| !p.is_self)
                        .map(|p| p.ty.clone())
                        .collect(),
                );
                self.fn_return_types.insert(id, f.ret.clone());
            }
            Item::Struct(st) => {
                let Some(struct_key) = self.declaration_key(st.name.span) else {
                    return;
                };
                let fields = st.fields.iter().map(|f| f.name.text.clone()).collect();
                self.structs
                    .insert(struct_key.clone(), (st.base.clone(), fields));
                self.struct_params.insert(
                    struct_key.clone(),
                    st.params
                        .params
                        .iter()
                        .map(|p| p.name.text.clone())
                        .collect(),
                );
                self.field_decl_types.insert(
                    struct_key.clone(),
                    st.fields
                        .iter()
                        .map(|f| (f.name.text.clone(), f.ty.clone()))
                        .collect(),
                );
                let module = self.module_of(st.span);
                for field in &st.fields {
                    self.field_visibility.insert(
                        (struct_key.clone(), field.name.text.clone()),
                        MemberVisibility {
                            is_pub: field.is_pub,
                            type_private: true,
                            owner: struct_key.clone(),
                            module: module.clone(),
                            span: field.name.span,
                        },
                    );
                }
                // A tuple field holds each of its elements: one has no type key
                // of its own, and `next: (Node, integer)` escaped the cycle
                // check (#179).
                // ponytail: a generic field holds its type arguments too
                // (`a: A<B>` holds a `B`, #214); an argument the generic does
                // not store counts as held, a rare false cycle.
                // A `Vec<T>` holds a runtime handle, not its elements, so
                // `children: Vec<Tree>` is no cycle (#904); the `Vec` itself
                // stays, which the hardware-form check reads.
                let vec = self
                    .resolved
                    .lang("vec")
                    .and_then(|id| self.definition_key(id));
                let is_vec = |ty: &Type| vec.is_some() && self.type_key(ty) == vec;
                fn held(ty: &Type, out: &mut Vec<Type>, is_vec: &dyn Fn(&Type) -> bool) {
                    match ty {
                        Type::Tuple { elems, .. } => {
                            elems.iter().for_each(|elem| held(elem, out, is_vec))
                        }
                        Type::Generic { .. } if is_vec(ty) => out.push(ty.clone()),
                        Type::Generic { base, args, .. } => {
                            out.push(ty.clone());
                            held(base, out, is_vec);
                            for arg in args {
                                match arg {
                                    GenericArg::PositionalType(ty)
                                    | GenericArg::NamedType { ty, .. } => held(ty, out, is_vec),
                                    GenericArg::Positional(Expr::Path(path))
                                    | GenericArg::Named {
                                        value: Expr::Path(path),
                                        ..
                                    } => out.push(Type::Path(path.clone())),
                                    _ => {}
                                }
                            }
                        }
                        other => out.push(other.clone()),
                    }
                }
                let fields = st
                    .fields
                    .iter()
                    .flat_map(|f| {
                        let mut types = Vec::new();
                        held(&f.ty, &mut types, &is_vec);
                        types
                            .into_iter()
                            .filter_map(|ty| {
                                Some((f.name.text.clone(), self.type_key(&ty)?, f.name.span))
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                self.struct_field_types.insert(struct_key, fields);
            }
            Item::View(v) => {
                let Some(key) = self
                    .declaration_key(v.name.span)
                    .zip(self.type_key(&v.target))
                    .map(|(view, target)| format!("{view}@{target}"))
                else {
                    return;
                };
                if self.views.insert(key.clone(), v.target.clone()).is_some() {
                    self.error(
                        codes::DUPLICATE_ITEM,
                        v.name.span,
                        format!(
                            "view `{}` is declared more than once for the same backing type",
                            v.name.text
                        ),
                    );
                }
                let dirs = v
                    .fields
                    .iter()
                    .map(|f| (f.name.text.clone(), f.dir))
                    .collect();
                self.view_dirs.insert(key, dirs);
            }
            Item::Using(u) => {
                if let UsingKind::Alias { name, ty, .. } = &u.kind {
                    if let Some(alias_key) = self.declaration_key(name.span) {
                        self.aliases.insert(alias_key, ty.clone());
                    }
                }
            }
            _ => {}
        }
    }

    /// Nominal enum derivation: prepend base variants (spec derived types).
    /// A base that isn't a known enum is a numeric repr — ignore it.
    pub(super) fn expand_inherited_variants(&mut self) {
        let names: Vec<String> = self.enum_variants.keys().cloned().collect();
        for name in &names {
            let mut chain = Vec::new();
            let mut cur = name.clone();
            let mut prefix: Vec<String> = Vec::new();
            while let Some(base) = self.enum_bases.get(&cur).cloned() {
                if !self.enum_variants.contains_key(&base) || chain.contains(&base) {
                    break; // numeric repr, or cycle
                }
                chain.push(base.clone());
                cur = base;
            }
            for anc in chain.iter().rev() {
                if let Some(vs) = self.own_variants.get(anc) {
                    prefix.extend(vs.iter().cloned());
                }
            }
            if !prefix.is_empty() {
                let own = self.enum_variants.get(name).cloned().unwrap_or_default();
                prefix.extend(own);
                self.enum_variants.insert(name.clone(), prefix);
            }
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
        if self.own_variants.contains_key(&head) {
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

    /// Drop the base of any struct that (transitively) derives from itself.
    /// Resolve reports the cycle; this makes the table *acyclic* so the many
    /// walkers over it — field collection, width, vector-family fixpoint —
    /// terminate. Guarding each one individually was whack-a-mole: the crash
    /// was a stack overflow that aborted the process, so any missed walker is
    /// another core dump.
    pub(super) fn break_derivation_cycles(&mut self) {
        let names: Vec<String> = self.structs.keys().cloned().collect();
        let mut cyclic: Vec<String> = Vec::new();
        for name in names {
            let mut seen: HashSet<String> = HashSet::new();
            let mut cur = name.clone();
            while seen.insert(cur.clone()) {
                let Some(next) = self
                    .structs
                    .get(&cur)
                    .and_then(|(b, _)| b.as_ref())
                    .and_then(|ty| self.type_key(ty))
                else {
                    break;
                };
                if next == name {
                    cyclic.push(name.clone());
                    break;
                }
                cur = next;
            }
        }
        for name in cyclic {
            if let Some((base, _)) = self.structs.get_mut(&name) {
                *base = None;
            }
        }
    }

    /// The (transitive) field names of a struct-shaped base type.
    pub(super) fn base_struct_fields(&self, ty: &Type) -> Vec<String> {
        self.base_struct_fields_at(ty, &mut HashSet::new())
    }

    /// The field names of a struct head, including those inherited from a
    /// nominal derivation base.
    pub(super) fn base_struct_fields_named(&self, head: &str) -> Vec<String> {
        self.base_struct_fields_named_at(head, &mut HashSet::new())
    }

    /// How many fields a struct definition has, for positional construction.
    pub(super) fn struct_field_count(&self, id: crate::resolve::DefId) -> Option<usize> {
        let key = self.definition_key(id)?;
        self.struct_field_count_at(&key, &mut HashSet::new())
    }

    /// As [`Self::struct_field_count`], guarding against a derivation cycle.
    pub(super) fn struct_field_count_at(
        &self,
        name: &str,
        seen: &mut HashSet<String>,
    ) -> Option<usize> {
        if !seen.insert(name.to_string()) {
            return None;
        }
        let (base, own) = self.structs.get(name)?;
        let inherited = match base.as_ref().and_then(|ty| self.type_key(ty)) {
            Some(base) if self.structs.contains_key(&base) => {
                self.struct_field_count_at(&base, seen)?
            }
            _ => 0,
        };
        seen.remove(name);
        inherited.checked_add(own.len())
    }

    /// Cycle-safe because resolution reports cyclic derivation but checking
    /// continues best-effort.
    pub(super) fn base_struct_fields_at(
        &self,
        ty: &Type,
        seen: &mut HashSet<String>,
    ) -> Vec<String> {
        let Some(head) = self.type_key(ty) else {
            return Vec::new();
        };
        self.base_struct_fields_named_at(&head, seen)
    }

    /// As [`Self::base_struct_fields_named`], guarding against a derivation cycle.
    pub(super) fn base_struct_fields_named_at(
        &self,
        head: &str,
        seen: &mut HashSet<String>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        if !seen.insert(head.to_string()) {
            return out;
        }
        if let Some((base, own)) = self.structs.get(head) {
            if let Some(base) = base.as_ref().and_then(|ty| self.type_key(ty)) {
                out.extend(self.base_struct_fields_named_at(&base, seen));
            }
            out.extend(own.iter().cloned());
        }
        seen.remove(head);
        out
    }

    /// A struct field's declared type, following the derivation chain so a
    /// field inherited from a base struct types the same as its own.
    pub(super) fn field_decl_ty(&self, head: &str, field: &str) -> Option<Type> {
        let mut current = head.to_string();
        let mut seen: HashSet<String> = HashSet::new();
        loop {
            if !seen.insert(current.clone()) {
                return None;
            }
            if let Some(ty) = self
                .field_decl_types
                .get(&current)
                .and_then(|m| m.get(field))
            {
                return Some(ty.clone());
            }
            match self
                .structs
                .get(&current)
                .and_then(|(base, _)| base.clone())
            {
                Some(base) => current = self.type_key(&base)?,
                None => return None,
            }
        }
    }

    /// Whether `name` is a nominal newtype over an array, directly or through
    /// another nominal array family. There is no signedness — that lives in
    /// the family's operator impls.
    pub(super) fn is_array_family(&self, name: &str) -> bool {
        self.array_families.contains(name)
    }

    /// Fixpoint: a newtype directly over `[T]`, or over an already-known array
    /// family, is itself an array family. `struct Byte(unsigned<8>)` therefore
    /// inherits unsigned's representation without a marker trait.
    pub(super) fn resolve_array_families(&mut self) {
        loop {
            let mut changed = false;
            let names: Vec<String> = self.structs.keys().cloned().collect();
            for name in names {
                if self.array_families.contains(&name) {
                    continue;
                }
                let Some((base, fields)) = self.structs.get(&name) else {
                    continue;
                };
                if !fields.is_empty() {
                    continue;
                }
                let is_array = match base {
                    // The indexed type is the representation itself. Its
                    // element may be scalar or aggregate; lowering preserves
                    // that base shape.
                    Some(Type::Indexed { .. }) => true,
                    Some(Type::Path(p)) => self
                        .path_key(p)
                        .is_some_and(|head| self.array_families.contains(&head)),
                    _ => false,
                };
                if is_array {
                    self.array_families.insert(name);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Resolve each array family's element type, following newtype chains to the
    /// underlying element.
    pub(super) fn resolve_array_elements(&mut self) {
        for family in self.array_families.clone() {
            let mut current = family.clone();
            let mut seen = HashSet::new();
            while seen.insert(current.clone()) {
                let Some((base, _)) = self.structs.get(&current) else {
                    break;
                };
                let Some(base) = base else {
                    break;
                };
                let Some(head) = self.type_key(base) else {
                    break;
                };
                if matches!(base, Type::Indexed { .. }) && !self.array_families.contains(&head) {
                    self.array_elements.insert(family.clone(), head);
                    break;
                }
                current = head;
            }
        }
    }

    /// Whether `owner` implements the trait `key`, directly or through a blanket
    /// impl.
    pub(super) fn has_impl(&self, key: &str, owner: &str) -> bool {
        if self
            .trait_impls
            .get(key)
            .is_some_and(|types| types.contains(owner))
        {
            return true;
        }
        let Some(element) = self.array_elements.get(owner) else {
            return false;
        };
        self.blanket_array_impls
            .get(key)
            .is_some_and(|requirement| {
                self.trait_impls
                    .get(requirement)
                    .is_some_and(|types| types.contains(element))
            })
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

/// `String` (lang `String`) as the runtime string lowering stores, anywhere
/// in `ty`.
fn runtime_vec(ty: &mut Ty, vec: DefId) {
    match ty {
        Ty::Named(id, arguments) => {
            for argument in arguments.iter_mut() {
                runtime_vec(argument, vec);
            }
            if *id == vec {
                if let [element] = arguments.as_slice() {
                    *ty = Ty::Array {
                        elem: Box::new(element.clone()),
                        len: 0,
                        family: None,
                        low: 0,
                    };
                }
            }
        }
        Ty::Array { elem, .. } => runtime_vec(elem, vec),
        Ty::Tuple(elems) => {
            for elem in elems {
                runtime_vec(elem, vec);
            }
        }
        _ => {}
    }
}

fn runtime_string(ty: &mut Ty, string: DefId) {
    match ty {
        Ty::Named(id, arguments) => {
            if *id == string {
                *ty = Ty::Array {
                    elem: Box::new(Ty::Char),
                    len: 0,
                    family: None,
                    low: 0,
                };
            } else {
                for argument in arguments {
                    runtime_string(argument, string);
                }
            }
        }
        Ty::Array { elem, .. } => runtime_string(elem, string),
        Ty::Tuple(elems) => {
            for elem in elems {
                runtime_string(elem, string);
            }
        }
        _ => {}
    }
}

impl Checker<'_> {
    /// The owner key of a specialized impl's methods (`impl<T> Vector<T, 3>`
    /// is `Vector<_, 3>`), registered with its pattern under `head`. `None`
    /// when every argument is a bound name.
    fn specialized_owner(&mut self, head: &str, im: &ImplDecl) -> Option<String> {
        if im.trait_.is_some() {
            return None;
        }
        let pattern = specialization_pattern(&im.target)?;
        let key = specialized_key(head, &pattern);
        for item in &im.items {
            if let ImplItem::Fn(function) = item {
                self.specialized_methods.insert(
                    (key.clone(), function.name.text.clone()),
                    specialized_method_name(&function.name.text, &pattern),
                );
            }
        }
        let specs = self.specializations.entry(head.to_string()).or_default();
        if !specs.iter().any(|(_, existing)| *existing == key) {
            specs.push((pattern, key.clone()));
        }
        Some(key)
    }
}

/// Whether `ty` is an array, at any depth, of one of `im`'s type parameters:
/// `[T; N]`, `[[T; C]; R]`.
pub(super) fn generic_array_source(ty: &Type, im: &crate::syntax::ast::ImplDecl) -> bool {
    let mut ty = ty;
    let mut array = false;
    while let Type::Indexed { base, .. } = ty {
        array = true;
        ty = base;
    }
    array
        && matches!(ty, Type::Path(path) if matches!(
            path.segments.as_slice(),
            [only] if im.params.params.iter().any(|p| p.name.text == only.text && !p.is_value())
        ))
}
