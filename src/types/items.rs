//! Item-level checks: extern signatures, struct cycles and layouts, views,
//! and attribute targets.

use super::*;

impl<'a> Checker<'a> {
    /// Type-check one top-level item.
    pub(super) fn check_item(&mut self, item: &Item) {
        self.check_item_shapes(item);
        let sym = HashMap::new();
        let sym = &sym;
        match item {
            Item::Const(c) => {
                self.check_const_not_entity(c);
                self.check_constant_value(c, sym);
                // A constant is checked against its declared type, as a `let`
                // initializer is; `const X: integer = "hello";` passed (#487).
                self.check_init(Some(&c.ty), &c.value, sym);
            }
            Item::Enum(e) => {
                self.check_enum(e);
                for v in &e.variants {
                    if let Some(val) = &v.value {
                        self.check_expr(val, sym);
                        // Discriminants have a domain and an error of their own.
                        self.type_literals(&Ty::Error, val, LiteralSite::Typed, sym);
                    }
                }
                self.enum_values
                    .check_declaration(e, self.resolved, self.sink, None);
            }
            Item::Entity(e) => {
                // `#[should_fail]` and `#[ignore]` say how a test runs.
                let is_test = e.attrs.iter().any(|attribute| {
                    crate::resolve::is_enabled_std_test_attribute(self.resolved, attribute)
                });
                for attribute in e.attrs.iter().filter(|_| !is_test) {
                    let name = attribute.name.segments.last().map_or("", |name| &name.text);
                    if attribute.directive && crate::syntax::ast::is_test_directive(name) {
                        self.error_with_help(
                            codes::INVALID_ATTR_TARGET,
                            attribute.span,
                            format!("`#[{name}]` needs a test, and `{}` is none", e.name.text),
                            format!("write `#[test] #[{name}] entity {} {{}}`", e.name.text),
                        );
                    }
                }
                // A test is a root nothing instantiates: a port has nothing
                // to connect to, and lowering failed on its writes (#188).
                if let Some(port) = e.ports.first() {
                    if e.attrs.iter().any(|attribute| {
                        crate::resolve::is_enabled_std_test_attribute(self.resolved, attribute)
                    }) {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            port.name.span,
                            format!("test entity `{}` cannot have ports", e.name.text),
                            "a test drives its design through signals of its own: declare \
                             `let` signals in its impl and connect an instance to them"
                                .to_string(),
                        );
                    }
                }
                for port in &e.ports {
                    self.check_applied_view(&port.ty);
                    for a in &port.attrs {
                        self.check_attr_target(
                            a,
                            "port",
                            crate::resolve::attributes::type_identity(&port.ty, self.resolved),
                        );
                        self.check_attr_value(a);
                    }
                }
                for a in &e.attrs {
                    self.check_attr_target(a, "entity", self.resolved.declared(e.name.span));
                    self.check_attr_value(a);
                    if let Some(v) = &a.value {
                        self.check_expr(v, sym);
                    }
                }
            }
            Item::Impl(im) => {
                self.check_applied_view(&im.target);
                self.check_impl(im);
                self.check_inherited_defaults(im);
                self.check_display_fmt(im);
            }
            Item::Trait(t) => {
                for f in &t.items {
                    if let Some(b) = &f.body {
                        let saved = self.push_generic_scope(&f.generics);
                        // The std operator/literal hook traits use an empty
                        // body as an intrinsic placeholder. A real default
                        // body, however, is ordinary inlined code and must
                        // return on every path like any other function.
                        self.check_function_block(f, b, None, !b.stmts.is_empty());
                        self.in_generic_scope.set(saved);
                    }
                }
            }
            Item::Fn(f) => {
                // `fn puts(s: string) -> integer;` outside an `extern "C"`
                // block escaped the foreign ABI's checks and lowered as a
                // call nothing could run, or passed a string as a word
                // (#193, #194).
                if f.body.is_none() {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        f.name.span,
                        format!("function `{}` has no body", f.name.text),
                        format!(
                            "give it one, or declare a C function: `extern \"C\" {{ fn {}(..) -> ..; }}`",
                            f.name.text
                        ),
                    );
                }
                // A generic fn's body is verified at each call (it inlines),
                // where the concrete types are known; checking it abstractly
                // (operators on the opaque `T`) would wrongly reject it. One
                // generic only over values (`<W: integer>`) has no opaque
                // type, and its calls bind no type to check it with, so it
                // is checked here (#386).
                let integer = self.resolved.builtin("integer");
                let value_only = f.generics.params.iter().all(|parameter| {
                    parameter
                        .bound
                        .as_ref()
                        .is_some_and(|bound| self.declarations.scalar_type_id(bound) == integer)
                });
                if let Some(body) = f.body.as_ref().filter(|_| !f.generics.params.is_empty()) {
                    for statement in &body.stmts {
                        if let Stmt::Let(declaration) = statement {
                            if declaration.is_static {
                                self.reject_generic_static(declaration);
                            }
                        }
                    }
                }
                if value_only {
                    if let Some(b) = &f.body {
                        self.check_function_block(f, b, None, true);
                    }
                } else if let Some(body) = &f.body {
                    // Operator/type checks wait for monomorphization, but
                    // reaching the end without a value is independent of the
                    // concrete type arguments and is already invalid here.
                    let names = f
                        .params
                        .iter()
                        .filter_map(|parameter| {
                            Some((
                                parameter.name.as_ref()?.text.clone(),
                                parameter
                                    .ty
                                    .as_ref()
                                    .map(|ty| self.ast_ty(ty))
                                    .unwrap_or(Ty::Error),
                            ))
                        })
                        .collect();
                    self.check_function_fallthrough(f, body, &names);
                }
            }
            Item::ExternBlock { abi, fns, span } => {
                // The compiler's built-ins are `core`'s alone: anywhere else
                // the ABI would silently become a C call.
                if abi == "intrinsic" && !self.module_of(*span).starts_with("core::") {
                    self.error_with_help(
                        codes::LANG_ITEM,
                        *span,
                        "`extern \"intrinsic\"` is reserved for `core::intrinsics`".to_string(),
                        "call the built-ins through `std::math`, or declare a C function with \
                         `extern \"C\"`"
                            .to_string(),
                    );
                }
                if abi == "runtime" {
                    if !self.module_of(*span).starts_with("std::") {
                        self.error_with_help(
                            codes::LANG_ITEM,
                            *span,
                            "`extern \"runtime\"` is reserved for `std`".to_string(),
                            "call the simulator through `std::sim`, `std::fs` and `std::env`, \
                             or declare a C function with `extern \"C\"`"
                                .to_string(),
                        );
                    }
                    return;
                }
                for function in fns.iter().filter(|_| abi != "intrinsic") {
                    self.check_extern_c_signature(function);
                }
            }
            // A struct newtype needs no check of its own: the form carries no
            // body, so there is nothing to validate past its base type.
            Item::Struct(_) => {}
            Item::View(v) => self.check_view(v),
            Item::AttrDecl(attribute) => self.check_attr_default(attribute),
            Item::Using(_) | Item::AttrBinding(_) | Item::Macro(_) | Item::MacroCall { .. } => {}
        }
    }

    /// Validate the scalar ABI the LLVM backend and fixed runtime implement.
    /// Accepting a broader source type is dangerous here: the C ABI contract
    /// does not yet define aggregate or multiword ownership. Void calls in
    /// statement position are likewise not represented in hardware IR yet, so
    /// reject them instead of dropping their effects.
    pub(super) fn check_extern_c_signature(&mut self, function: &FnDecl) {
        if !function.generics.params.is_empty() {
            self.error(
                codes::TYPE_MISMATCH,
                function.name.span,
                format!(
                    "extern C function `{}` cannot have generic parameters",
                    function.name.text
                ),
            );
        }
        for parameter in &function.params {
            let Some(ty) = &parameter.ty else {
                self.error(
                    codes::TYPE_MISMATCH,
                    parameter
                        .name
                        .as_ref()
                        .map_or(function.name.span, |name| name.span),
                    format!(
                        "extern C parameter in `{}` needs an explicit ABI type",
                        function.name.text
                    ),
                );
                continue;
            };
            self.check_extern_c_type(function, ty, "parameter");
        }
        // No return type is a C `void` function, called for its effect from
        // a testbench or a function body (checked at the call).
        if let Some(ty) = &function.ret {
            self.check_extern_c_type(function, ty, "return type");
        }
    }

    /// Record each `extern "C"` function taking a struct or array, before
    /// any call to one is checked.
    pub(super) fn collect_aggregate_extern_fns(&mut self, modules: &[Module]) {
        for module in modules {
            for item in &module.items {
                let Item::ExternBlock { abi, fns, .. } = item else {
                    continue;
                };
                if abi == "runtime" {
                    continue;
                }
                for function in fns {
                    let aggregate = function
                        .params
                        .iter()
                        .filter_map(|p| p.ty.as_ref())
                        .chain(function.ret.as_ref())
                        .any(|ty| {
                            let checked = self.ast_ty(ty);
                            checked.is_c_aggregate()
                                && !self.is_c_handle(&checked)
                                && self.c_aggregate_problem(ty, 0).is_none()
                        });
                    if let Some(id) = self
                        .resolved
                        .declared(function.name.span)
                        .filter(|_| aggregate)
                    {
                        self.aggregate_extern_fns.insert(id);
                    }
                }
            }
        }
    }

    /// Whether `ty` is `std::ffi::Handle`, an opaque C pointer passed by
    /// value.
    pub(super) fn is_c_handle(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Named(id, _) if self.resolved.lang_of(*id) == Some("c_handle"))
    }

    /// Why `ty` cannot cross to C as an aggregate, or `None`: a struct or
    /// fixed array whose leaves are `integer`, `natural`, `real`, ranged
    /// integers or packed values of up to 64 bits.
    fn c_aggregate_problem(&self, ty: &Type, depth: usize) -> Option<String> {
        if depth > 16 {
            return Some("it nests too deeply".to_string());
        }
        let ty = self.declarations.normalize_type(ty)?;
        let ty = ty.as_ref();
        match self.ast_ty(ty) {
            Ty::Integer | Ty::Natural | Ty::Real | Ty::Error => None,
            // A packed value: one word, or little-endian words by pointer.
            Ty::Array {
                len: 1..,
                family: Some(_),
                ..
            } => None,
            Ty::Array {
                len, family: None, ..
            } if len > 0 => match ty {
                Type::Indexed { base, .. } => self.c_aggregate_problem(base, depth + 1),
                _ => Some("an array needs a declared length".to_string()),
            },
            Ty::Named(id, _) => {
                let key = self.definition_key(id)?;
                let Some(declaration) = self.declarations.structure(id) else {
                    return Some(format!("`{key}` is not a struct of C scalars"));
                };
                if declaration.base.is_some() {
                    return Some(format!("`{key}` derives from another type"));
                }
                if declaration.fields.is_empty() {
                    return Some(format!("`{key}` has no fields"));
                }
                declaration.fields.iter().find_map(|field| {
                    self.c_aggregate_problem(&field.ty, depth + 1)
                        .map(|problem| format!("field `{}`: {problem}", field.name.text))
                })
            }
            Ty::Char => Some("Char has no declared C character ABI".to_string()),
            other => Some(format!("`{}` has no C layout", self.ty_display(&other))),
        }
    }

    /// Check that an `extern "C"` parameter or result has a representable ABI
    /// type: `real` maps to `double`, integer-shaped types to 64-bit words.
    pub(super) fn check_extern_c_type(&mut self, function: &FnDecl, ty: &Type, position: &str) {
        let checked = self.ast_ty(ty);
        // `std::ffi::Handle` is the C pointer itself.
        if self.is_c_handle(&checked) {
            return;
        }
        // A struct or fixed array of C scalars crosses by pointer, laid out
        // as C lays it out; the call is then testbench-only, since hardware
        // holds an aggregate as separate leaves.
        if checked.is_c_aggregate() {
            match self.c_aggregate_problem(ty, 0) {
                // A parameter crosses by pointer; a result is returned by the
                // platform's struct-return rules.
                None => {
                    if let Some(id) = self.resolved.declared(function.name.span) {
                        self.aggregate_extern_fns.insert(id);
                    }
                    return;
                }
                Some(problem) => {
                    self.error(
                        codes::TYPE_MISMATCH,
                        type_head_span(ty).unwrap_or(function.name.span),
                        format!(
                            "unsupported extern C {position} `{}` in `{}`: {problem}",
                            crate::syntax::pretty::type_str(ty),
                            function.name.text
                        ),
                    );
                    return;
                }
            }
        }
        let supported = matches!(checked, Ty::Integer | Ty::Natural | Ty::Real)
            || matches!(
                checked,
                Ty::Array {
                    len: 1..=64,
                    family: Some(_),
                    ..
                }
            );
        if supported || checked == Ty::Error {
            return;
        }
        let detail = match checked {
            Ty::Array {
                len,
                family: Some(_),
                ..
            } if len > 64 => {
                format!("packed value is {len} bits, but the current C ABI carries one 64-bit word")
            }
            Ty::Array { .. } | Ty::Named(_, _) | Ty::Tuple(_) => {
                "aggregate and nominal values have no C layout mapping".to_string()
            }
            Ty::Char => "Char has no declared C character ABI".to_string(),
            Ty::Void => "void is not a value ABI type".to_string(),
            Ty::Integer | Ty::Natural | Ty::Real | Ty::Error => unreachable!(),
        };
        self.error_with_help(
            codes::TYPE_MISMATCH,
            type_head_span(ty).unwrap_or(function.name.span),
            format!(
                "unsupported extern C {position} `{}` in `{}`: {detail}",
                crate::syntax::pretty::type_str(ty),
                function.name.text
            ),
            "use `real`, `integer`, or a packed numeric type of at most 64 bits; wrap other C signatures in a scalar C adapter"
                .to_string(),
        );
    }

    /// Reject a type whose layout cannot be computed, such as an unconstrained
    /// array in a position that needs a width.
    /// A trait is implemented for a named type, a vector family
    /// (`unsigned`, even written `unsigned<8>`), or every array (`impl<T> ..
    /// for [T]`). A tuple or one concrete array (`(unsigned<8>, unsigned<8>)`,
    /// `[integer; 2]`) has no key to hold the impl: the tuple's registered
    /// nowhere and the array's as one for all of `integer`, so its operator
    /// was rejected at the use (#150, #162). Say so at the impl.
    fn check_trait_impl_target(&mut self, implementation: &ImplDecl) {
        let target = &implementation.target;
        let supported = match target {
            Type::Tuple { .. } => false,
            // `impl From<unsigned> for [Logic]`, or `Assign`: a conversion is
            // filed under `[Logic]`, apart from `Logic` (conversions proposal).
            Type::Indexed { index: None, .. }
                if matches!(
                    implementation
                        .trait_
                        .as_ref()
                        .and_then(|path| self.trait_key(path))
                        .as_deref(),
                    Some("Assign" | "From")
                ) =>
            {
                true
            }
            Type::Indexed { base, .. } => {
                let generic = type_head_name(base).is_some_and(|name| {
                    implementation
                        .params
                        .params
                        .iter()
                        .any(|param| param.name.text == name)
                });
                generic
                    || self
                        .type_head_id(base)
                        .is_some_and(|owner| self.is_array_family(owner))
            }
            _ => true,
        };
        if supported {
            return;
        }
        let written = crate::syntax::pretty::type_str(target);
        self.error_with_help(
            codes::TYPE_MISMATCH,
            type_span(target),
            format!("a trait cannot be implemented for `{written}`"),
            format!(
                "implement it for a named type: wrap the value in a struct \
                 (`struct Pair {{ pub v: {written} }}`) and implement the trait for that"
            ),
        );
    }

    /// A struct with fields is stored field by field, and parallel drivers
    /// resolve each field by its own type: `impl Resolve for Packet` was
    /// never called, and an `integer` field still conflicted (#167).
    // ponytail: rejected rather than folded across the leaves; that needs
    // the struct's `resolve` called on the reassembled drivers.
    fn check_struct_resolve(&mut self, implementation: &ImplDecl) {
        // The core `Resolve`, by identity: a renamed import is it, a user
        // trait named `Resolve` is not.
        let is_resolve = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .is_some_and(|id| {
                self.resolved.lang_of(self.trait_capability_id(id)) == Some("resolve")
            });
        let record = self
            .struct_type_id(&implementation.target)
            .and_then(|owner| self.declarations.structure(owner))
            .is_some_and(|structure| structure.base.is_none() && !structure.fields.is_empty());
        if !is_resolve || !record {
            return;
        }
        self.error_with_help(
            codes::TYPE_MISMATCH,
            type_span(&implementation.target),
            format!(
                "`Resolve` cannot be implemented for `{}`, a struct with fields",
                crate::syntax::pretty::type_str(&implementation.target)
            ),
            "a struct is stored field by field and parallel drivers resolve each field by \
             its own type: give the field types `impl Resolve` (as `Logic` has)"
                .to_string(),
        );
    }

    /// Follow stored declaration dependencies without expanding recursive structs.
    pub(super) fn growable_in(&self, ty: &Type) -> Option<&'static str> {
        let mut pending = Vec::new();
        self.held_layout_types(ty, &self.stored_layout_parameters, &mut pending);
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        while let Some(owner) = pending.pop() {
            if !seen.insert(owner) {
                continue;
            }
            match self.resolved.lang_of(owner) {
                Some("vec") => return Some("Vec"),
                Some("String") => return Some("String"),
                _ => {}
            }
            if let Some(bound) = self.type_bindings.borrow().get(&owner) {
                self.held_checked_layout_types(bound, &mut pending);
            }
            for layout in self.declarations.layout_types(owner) {
                self.held_layout_types(layout, &self.stored_layout_parameters, &mut fields);
            }
            // Written arguments already account for a struct's stored parameters.
            // Rebinding its abstract fields here would leak the caller's Self arguments.
            pending.extend(
                fields
                    .drain(..)
                    .filter(|id| self.resolved.kind_of(*id) != Some(DefKind::Param)),
            );
        }
        None
    }

    /// Signals, ports and locals need storage; growable values are testbench-only.
    pub(super) fn check_storable(&mut self, ty: &Type) {
        match ty {
            Type::Indexed { base, .. } => self.check_storable(base),
            Type::Tuple { elems, .. } => {
                for elem in elems {
                    self.check_storable(elem);
                }
            }
            Type::Path(_) | Type::Generic { .. } => {
                if let Some(what) = self.growable_in(ty) {
                    if !self.in_testbench.get() {
                        let through = self.type_key(ty).unwrap_or_default();
                        let through = self.key_leaf(&through);
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            type_span(ty),
                            format!("a `{what}` grows at run time, so it has no hardware form"),
                            format!(
                                "`{through}` holds one; use it in a `#[test]` entity, or \
                                 fixed-length storage (`[T; N]`, `[Char; N]`)"
                            ),
                        );
                    }
                    return;
                }
                let Some(structure) = self
                    .struct_type_id(ty)
                    .and_then(|owner| self.declarations.structure(owner))
                else {
                    return;
                };
                if structure.base.is_none() && structure.fields.is_empty() {
                    let name = &structure.name.text;
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        crate::syntax::ast::type_span(ty),
                        format!("`{name}` has no fields, so it holds no bits to store"),
                        format!("give `{name}` a field, or use it only as a type (`{name}::f()`)"),
                    );
                }
            }
            _ => {}
        }
    }

    /// Whether a field is an array with no length (`[unsigned<8>]`). A
    /// string (`[Char]`, an array of them) is a testbench runtime value.
    fn unsized_field(&self, ty: &Type) -> bool {
        matches!(ty, Type::Indexed { index: None, base, .. }
            if self.declarations.scalar_type_id(base) != self.resolved.builtin("Char"))
    }

    /// Record custom attribute reads in a type's indices before expansion.
    pub(super) fn record_type_attr_reads_in(&mut self, ty: &Type, sym: &HashMap<String, Ty>) {
        crate::syntax::visit::read::ty(ty, &mut |_| {}, &mut |expression| {
            if let Expr::SysAttr { base, attr, span } = expression {
                if let Some((owner, declaration, _)) = self.type_attr(base, &attr.text, sym) {
                    let receiver = self.type_attr_receiver(base, sym);
                    self.check_type_attr_read(owner, declaration, *span, receiver.as_ref());
                }
            }
        });
    }

    /// A function returns values, not structural hardware instances.
    fn reject_entity_return(&mut self, function: &FnDecl) {
        let Some(ret) = &function.ret else { return };
        if self.declarations.entity_type_id(ret).is_none() {
            return;
        }
        self.error_with_help(
            codes::INSTANCE_PLACEMENT,
            type_span(ret),
            format!("`{}` cannot return an entity", function.name.text),
            "an instance is hardware, built once where it is declared: instantiate it at the \
             top of an entity body and wire it through ports, or return the values it \
             would compute"
                .to_string(),
        );
    }

    /// Representation checks beyond the shared source-layout pass.
    pub(super) fn check_item_shapes(&mut self, item: &Item) {
        match item {
            Item::Fn(function) => self.reject_entity_return(function),
            Item::Trait(declaration) => {
                for function in &declaration.items {
                    self.reject_entity_return(function);
                }
            }
            Item::ExternBlock { fns, .. } => {
                for function in fns {
                    self.reject_entity_return(function);
                }
            }
            Item::Struct(structure) => {
                // A field sized by a type attribute (`unsigned<Meter::width>`,
                // a sum type's payload too) expands to its value as a
                // local's type does; lowering lays fields (and ports, below)
                // out from the AST.
                for ty in structure.fields.iter().map(|field| &field.ty) {
                    self.record_type_attr_reads_in(ty, &HashMap::new());
                }
                let owner = self.resolved.declared(structure.name.span);
                if structure.vector
                    && !owner.is_some_and(|owner| self.declarations.vector_family(owner))
                {
                    self.error_with_help(
                        codes::VECTOR_FAMILY,
                        structure.name.span,
                        format!(
                            "`#[vector]` on `{}`, which is not a newtype over an array",
                            structure.name.text
                        ),
                        format!(
                            "a vector family wraps an array of single-bit elements: \
                             `#[vector] struct {}([Logic]);`",
                            structure.name.text
                        ),
                    );
                } else if !structure.vector
                    && structure.fields.is_empty()
                    && structure.base.as_ref().is_some_and(|base| {
                        self.declarations.normalize_type(base).is_some_and(|base| {
                            matches!(*base, Type::Indexed { vector: false, .. })
                        })
                    })
                {
                    // `struct Row(Bytes);` for `type Bytes = [unsigned<8>; 4];`:
                    // neither the position `.0` the written array gives nor
                    // a family.
                    self.error_with_help(
                        codes::VECTOR_FAMILY,
                        structure.name.span,
                        format!("`{}` wraps an array through an alias", structure.name.text),
                        "write the array in the parentheses for an ordinary struct holding it \
                         as `.0`, or add `#[vector]` for a vector family"
                            .to_string(),
                    );
                }
                if let Some(base) = &structure.base {
                    // `struct Box<T>(T)` derives from a type it does not know:
                    // no representation to share, `?` widths and a test that
                    // did not lower (#220). A value parameter sizing a known
                    // base (`float<W, M>([Logic; ..])`) is fine.
                    let normalized = self.declarations.normalize_type(base);
                    let mut head = normalized.as_deref().unwrap_or(base);
                    while let Type::Generic { base, .. } | Type::Indexed { base, .. } = head {
                        head = base;
                    }
                    let parameter = match head {
                        Type::Path(path) => self.resolved.resolved(path.span),
                        _ => None,
                    };
                    if !structure.vector
                        && parameter.is_some_and(|id| {
                            self.resolved.parameter_kind(id)
                                == Some(crate::resolve::ParameterKind::Type)
                                && structure.params.params.iter().any(|parameter| {
                                    self.resolved.declared(parameter.name.span) == Some(id)
                                })
                        })
                    {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            structure.name.span,
                            format!(
                                "newtype `{}` derives from its own type parameter",
                                structure.name.text
                            ),
                            format!(
                                "a newtype shares a known type's representation; hold the \
                                 value in a field instead: `struct {}<..> {{ pub value: {} }}`",
                                structure.name.text,
                                crate::syntax::pretty::type_str(base)
                            ),
                        );
                    }
                    // A `#[vector]` family is packed: one index over
                    // single-bit (enum) elements, or over another family
                    // (`struct Byte(unsigned<8>)`). Over `[Point]` or
                    // `[unsigned<8>; 4]` its elements would read as single
                    // bits: a 4-bit `[PointList; 4]` (#206, #176).
                    if let (true, Type::Indexed { base: inner, .. }) =
                        (structure.fields.is_empty(), base)
                    {
                        let packed = match inner.as_ref() {
                            Type::Path(path) => match self.resolved.resolved(path.span) {
                                Some(owner) => {
                                    self.is_enum_ty(&self.path_ty(path))
                                        || self.is_array_family(owner)
                                }
                                None => true,
                            },
                            _ => false,
                        };
                        if !packed {
                            self.error_with_help(
                                codes::TYPE_MISMATCH,
                                structure.name.span,
                                format!(
                                    "`{}` wraps `{}`, but a `#[vector]` family is a packed \
                                     vector, so its elements must be an enum such as `Logic`",
                                    structure.name.text,
                                    crate::syntax::pretty::type_str(base)
                                ),
                                format!(
                                    "use an element such as `Logic` or `Bit`, or drop \
                                     `#[vector]` for an ordinary struct holding the array as \
                                     `.0`: `struct {}({});`",
                                    structure.name.text,
                                    crate::syntax::pretty::type_str(base)
                                ),
                            );
                        }
                    }
                }
                for field in &structure.fields {
                    // `data: [unsigned<8>]` sizes no field: the struct had
                    // no layout, and its signals were dropped (#212).
                    if self.unsized_field(&field.ty) {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            crate::syntax::ast::type_span(&field.ty),
                            format!(
                                "field `{}` has no fixed size: `{}`",
                                field.name.text,
                                crate::syntax::pretty::type_str(&field.ty)
                            ),
                            if field.name.text == "0" {
                                format!(
                                    "give the array a length, or declare a vector family sized \
                                     at use (`{name}<8>`): `#[vector] struct {name}(..);`",
                                    name = structure.name.text
                                )
                            } else {
                                "give the array a length, or make the struct generic over it \
                                 (`struct S<N: integer> { pub data: [T; N] }`)"
                                    .to_string()
                            },
                        );
                    }
                }
            }
            Item::Entity(entity) => {
                for port in &entity.ports {
                    self.check_storable(&port.ty);
                    self.report_bare_generic(&port.ty);
                    self.record_type_attr_reads_in(&port.ty, &HashMap::new());
                }
            }
            Item::Impl(implementation) => {
                if implementation.trait_.is_some() {
                    self.check_trait_impl_target(implementation);
                    self.check_struct_resolve(implementation);
                }
                for item in &implementation.items {
                    if let ImplItem::Fn(function) = item {
                        self.reject_entity_return(function);
                    }
                    if let ImplItem::Let(declaration) = item {
                        if let Some(ty) = &declaration.ty {
                            let test = self
                                .declarations
                                .entity_type_id(&implementation.target)
                                .is_some_and(|id| self.test_entities.contains(&id));
                            let saved = self.in_testbench.replace(test);
                            self.check_storable(ty);
                            self.in_testbench.set(saved);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Check a `view`: every field it names must exist on the target struct.
    pub(super) fn check_view(&mut self, view: &ViewDecl) {
        let target_ty = &view.target;
        let Some(target) = self.type_key(target_ty) else {
            return;
        };
        let target_name = self.key_leaf(&target).to_string();
        let Some(owner) = self.struct_type_id(target_ty) else {
            self.error(
                codes::TYPE_MISMATCH,
                type_head_span(target_ty).unwrap_or(view.span),
                format!(
                    "view `{}` must target a struct, found `{target_name}`",
                    view.name.text,
                ),
            );
            return;
        };
        let fields = self.base_struct_fields_of(owner);
        let mut seen = HashSet::new();
        for f in &view.fields {
            if !fields.iter().any(|n| n == &f.name.text) {
                self.error(
                    codes::TYPE_MISMATCH,
                    f.name.span,
                    format!("struct `{target}` has no field `{}`", f.name.text),
                );
            } else if !seen.insert(f.name.text.clone()) {
                self.error(
                    codes::DUPLICATE_ITEM,
                    f.name.span,
                    format!("view field `{}` is declared more than once", f.name.text),
                );
            } else if let Some(visibility) = self.field_visibility_for(owner, &f.name.text) {
                // A view is allowed to make private storage part of an
                // interface only when it is declared by that storage's own
                // module. Otherwise a foreign module could publish private
                // representation simply by wrapping it in a view.
                if !visibility.is_pub && self.module_of(view.span) != visibility.module {
                    self.sink.emit(
                        Diagnostic::error(format!(
                            "view `{}` cannot expose private field `{target_name}.{}` from another module",
                            view.name.text, f.name.text
                        ))
                        .with_code(codes::PRIVATE_MEMBER)
                        .at(f.name.span)
                        .label(visibility.span, "private field declared here")
                        .help("declare the view in the struct's module, or make the backing field `pub`"),
                    );
                }
            }
        }
        for field in fields {
            if !seen.contains(&field) {
                self.error(
                    codes::TYPE_MISMATCH,
                    view.name.span,
                    format!(
                        "view `{}` does not specify direction for `{field}`",
                        view.name.text
                    ),
                );
            }
        }
    }

    /// Check an applied view at a use site, so `Source Stream<T>` is verified
    /// against the view's declaration.
    pub(super) fn check_applied_view(&mut self, ty: &Type) {
        let Type::View { view, target, span } = ty else {
            return;
        };
        let Some(view_name) = view.segments.last().map(|i| i.text.as_str()) else {
            return;
        };
        let Some(view_id) = self.resolved.resolved(view.span) else {
            return;
        };
        let Some(target_id) = type_head_span(target).and_then(|span| self.resolved.resolved(span))
        else {
            return;
        };
        if self.declarations.applied_view(ty).is_none() {
            let target_name = type_head_name(target).unwrap_or("<error>");
            let msg = format!("view `{view_name}` is not declared for struct `{target_name}`");
            // The two names in the reverse order is the pre-migration spelling
            // (`impl Source Stream`). Naming that outright beats a message that
            // reads backwards from what was written.
            if self
                .declarations
                .nominal_owner(view_id)
                .and_then(|backing| self.declarations.view_for(target_id, backing))
                .is_some()
            {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    *span,
                    msg,
                    format!(
                        "write `{view_name} {target_name}` — the backing type leads \
                         and the view follows it, as in a port's `name: Type view`"
                    ),
                );
            } else {
                self.error(codes::TYPE_MISMATCH, *span, msg);
            }
        }
    }

    /// Spec 3.5: an attribute may only be applied to a target its declaration
    /// allows. Targets are item kinds (`entity`, `let`, `port`) or **type
    /// names** — `pub attr external_clock: Bool for Pll;` is valid only on
    /// the `Pll` entity or on declarations/instances of `Pll` (per-instance
    /// vendor metadata, preserved for external tools). Unknown attribute
    /// names on entities are reported by name resolution.
    pub(super) fn check_attr_target(&mut self, a: &Attr, kind: &str, type_id: Option<DefId>) {
        let name = a
            .name
            .segments
            .last()
            .map(|s| s.text.as_str())
            .unwrap_or("");
        let verdict = self
            .attr_identity(a)
            .and_then(|id| self.attr_targets.get(&id))
            .map(|targets| {
                let ok = targets.iter().any(|t| {
                    t.text == kind
                        || (!crate::resolve::attributes::is_target_kind(&t.text)
                            && type_id.is_some()
                            && self
                                .resolved
                                .resolved(t.span)
                                .map(|id| self.resolved.entity_id(id).unwrap_or(id))
                                == type_id)
                });
                (
                    ok,
                    targets
                        .iter()
                        .map(|t| t.text.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            });
        if let Some((false, allowed)) = verdict {
            self.error(
                codes::INVALID_ATTR_TARGET,
                a.name.span,
                format!("attribute `{name}` cannot be applied to this {kind} (allowed: {allowed})"),
            );
        }
        self.warn_unimplemented_attr(a);
    }

    /// Attributes `std::attrs` declares and the compiler resolves, but which
    /// no stage reads. Writing one has no effect, and nothing else says so —
    /// `#[name = "foo"]` looks like it renames the emitted entity and does
    /// nothing at all.
    pub(super) fn warn_unimplemented_attr(&mut self, attr: &Attr) {
        let Some(id) = self.attr_identity(attr) else {
            return;
        };
        let purpose = match self.resolved.lang_of(id) {
            Some("metadata_keep") => "preserving a signal through optimization",
            Some("metadata_library") => "the emitted library name",
            Some("metadata_name") => "the emitted entity name",
            _ => return,
        };
        let name = self.resolved.def(id).map_or("", |d| d.name.as_str());
        let message = format!("attribute `{name}` has no effect yet");
        self.warn(
            codes::UNIMPLEMENTED_ATTR,
            attr.name.span,
            message,
            &format!("it is reserved for {purpose}; nothing reads it today"),
        );
    }
}

impl Checker<'_> {
    /// A trait's default body checked against each type that inherits it:
    /// generic, `self` types as nothing, so `self.id` on a type without an
    /// `id` field passed and crashed lowering (#574). A generic trait or
    /// impl is left to its generic check.
    /// A `Display::fmt` body is expanded into the caller's format at compile
    /// time, so it may only bind `let`s and `write!`: an `if`, a loop or an
    /// assignment in it built a test that aborted when it printed ("direct
    /// Process IR lowering is incomplete", #653). Report it here instead.
    fn check_display_fmt(&mut self, im: &ImplDecl) {
        let display = im
            .trait_
            .as_ref()
            .and_then(|tr| self.resolved.resolved(tr.span))
            .is_some_and(|id| self.resolved.lang("display") == Some(id));
        if !display {
            return;
        }
        for item in &im.items {
            let ImplItem::Fn(function) = item else {
                continue;
            };
            let Some(body) = &function.body else {
                continue;
            };
            if function.name.text != "fmt" {
                continue;
            }
            let allowed = |statement: &&Stmt| match statement {
                Stmt::Let(_) => true,
                Stmt::Expr(Expr::Call {
                    bang: true, callee, ..
                }) => matches!(callee.as_ref(), Expr::Path(path)
                    if path.segments.last().is_some_and(|s| s.text == "write")),
                _ => false,
            };
            let unsupported = body.stmts.iter().find(|statement| !allowed(statement));
            if let Some(statement) = unsupported {
                self.error_with_help(
                    codes::UNSUPPORTED_EXPR,
                    crate::syntax::ast::stmt_span(statement),
                    "a `Display::fmt` body is formatted at compile time and may only \
                     hold `let`s and `write!` calls"
                        .to_string(),
                    "branches, loops and assignments in `fmt` are not supported yet; \
                     print the varying part from the caller"
                        .to_string(),
                );
            }
        }
    }

    fn check_inherited_defaults(&mut self, im: &ImplDecl) {
        if !im.params.params.is_empty() {
            return;
        }
        let Some(declaration) = im
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .and_then(|owner| self.declarations.trait_decl(owner))
        else {
            return;
        };
        let owner = self.ast_ty(self_ty(im));
        let Some(arguments) = self
            .with_impl_scope(&owner, im, || {
                let mut arguments = match &owner {
                    Ty::Named(_, Some(arguments)) => arguments.to_vec(),
                    _ => Vec::new(),
                };
                for parameter in &declaration.params.params {
                    let id = self.resolved.declared(parameter.name.span)?;
                    let argument = match self.resolved.parameter_kind(id)? {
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
                    arguments.push((id, argument));
                }
                Some(arguments)
            })
            .flatten()
        else {
            return;
        };
        let own: HashSet<&str> = im
            .items
            .iter()
            .filter_map(|item| match item {
                ImplItem::Fn(f) => Some(f.name.text.as_str()),
                _ => None,
            })
            .collect();
        let saved_self = self.current_self_ty.replace(Some(owner));
        let saved_arguments = self.bind_arguments(Some(&arguments));
        let saved_cache = std::mem::take(self.type_cache.get_mut());
        for f in &declaration.items {
            let Some(body) = &f.body else { continue };
            if body.stmts.is_empty() || own.contains(f.name.text.as_str()) {
                continue;
            }
            let saved = self.push_generic_scope(&f.generics);
            self.check_function_block(f, body, Some(&im.target), true);
            self.in_generic_scope.set(saved);
        }
        *self.type_cache.get_mut() = saved_cache;
        self.restore_arguments(saved_arguments);
        self.current_self_ty.replace(saved_self);
    }
}

impl Checker<'_> {
    /// `pub attr a: integer = self::a + 1;`, or `a` and `b` naming each
    /// other: a type attribute defined through itself has no value. Its
    /// expansion stopped at a depth limit and lowering met the bare
    /// attribute (#578).
    pub(super) fn check_type_attr_cycles(&mut self) {
        let reads = |declaration: &AttrDecl| -> Vec<String> {
            let Some(value) = &declaration.default else {
                return Vec::new();
            };
            let mut out = Vec::new();
            crate::syntax::visit::read::expr(value, &mut |_| {}, &mut |e| {
                if let Expr::SysAttr { base, attr, .. } = e {
                    if matches!(base.as_ref(), Expr::Path(p) if p.segments.len() == 1 && p.segments[0].text == "self")
                    {
                        out.push(attr.text.clone());
                    }
                }
            });
            out
        };
        let mut cyclic: Vec<(Span, String)> = Vec::new();
        for contracts in self.type_attrs.values() {
            for contract in contracts {
                let declaration = contract.declaration;
                let receiver = self.ast_ty(&contract.implementation.target);
                let mut stack = reads(declaration);
                let mut seen = HashSet::new();
                while let Some(next) = stack.pop() {
                    if !seen.insert(next.clone()) {
                        continue;
                    }
                    if let Some((_, read, _)) = self.select_type_attr(&receiver, &next) {
                        if std::ptr::eq(read, declaration) {
                            cyclic.push((declaration.name.span, declaration.name.text.clone()));
                            break;
                        }
                        stack.extend(reads(read));
                    }
                }
            }
        }
        cyclic.sort_by_key(|(span, _)| span.start);
        for (span, name) in cyclic {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                span,
                format!("type attribute `{name}` is defined in terms of itself"),
                "break the cycle: a type attribute cannot depend on itself".to_string(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::FileId;

    #[test]
    fn growable_storage_follows_only_stored_original_arguments_and_bound_types() {
        let mut sources = [
            "module std::heap;
             pub struct Buffer<T> { pub len: integer }
             attr lang for Buffer = \"vec\";
             pub struct Text { pub len: integer }
             attr lang for Text = \"String\";",
            "module other; pub struct Buffer<T> { pub value: integer }",
            "module model;
             struct Store<T> { value: T }
             struct Ignore<T> { value: integer }
             struct Relay<T> { value: Store<T> }
             struct Select<Unused, Stored> { value: Stored }
             type Direct = std::heap::Buffer<integer>;
             type Nested = Store<Store<std::heap::Buffer<integer>>>;
             type Forwarded = Relay<std::heap::Text>;
             type Phantom = Ignore<std::heap::Text>;
             type Selected = Select<Stored = std::heap::Text, Unused = integer>;
             type Unstored = Select<std::heap::Text, integer>;
             type Repeated = (Store<integer>, Store<std::heap::Text>);
             type Array = [std::heap::Text; 2];
             type Namesake = other::Buffer<std::heap::Text>;
             type Concrete = Store<integer>;
             fn probe<T>() { let local: T; }",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::default();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut checker = Checker::new(
                &mut sink,
                &resolved,
                &modules,
                crate::types::Typed::default(),
            );
            checker.collect(&modules);
            checker.check_struct_field_cycles();
            assert!(
                !checker.sink.has_errors(),
                "{:?}",
                checker.sink.diagnostics()
            );
            let mut checked = 0;
            let mut bound = None;
            for item in modules.iter().flat_map(|module| &module.items) {
                let Item::Using(Using {
                    kind: UsingKind::Alias { name, ty, .. },
                    ..
                }) = item
                else {
                    continue;
                };
                let expected = match name.text.as_str() {
                    "Direct" | "Nested" => Some("Vec"),
                    "Forwarded" | "Selected" | "Repeated" | "Array" => Some("String"),
                    "Phantom" | "Unstored" | "Namesake" | "Concrete" => None,
                    name => panic!("unexpected alias {name}"),
                };
                assert_eq!(checker.growable_in(ty), expected, "{}", name.text);
                let start = checker.sink.error_count();
                checker.check_storable(ty);
                assert_eq!(
                    checker.sink.error_count() - start,
                    usize::from(expected.is_some())
                );
                checker.in_testbench.set(true);
                let start = checker.sink.error_count();
                checker.check_storable(ty);
                assert_eq!(checker.sink.error_count(), start, "testbench {}", name.text);
                checker.in_testbench.set(false);
                if name.text == "Nested" {
                    bound = Some(checker.ast_ty(ty));
                }
                checked += 1;
            }
            assert_eq!(checked, 10);
            let (store, concrete) = modules.iter().flat_map(|module| &module.items).fold(
                (None, None),
                |(store, concrete), item| match item {
                    Item::Struct(structure) if structure.name.text == "Store" => {
                        (Some(structure), concrete)
                    }
                    Item::Using(Using {
                        kind: UsingKind::Alias { name, ty, .. },
                        ..
                    }) if name.text == "Concrete" => (store, Some(ty)),
                    _ => (store, concrete),
                },
            );
            let parameter = resolved
                .declared(store.unwrap().params.params[0].name.span)
                .unwrap();
            let saved = checker.bind_arguments(Some(&[(
                parameter,
                TypeArgument::Type(bound.clone().unwrap()),
            )]));
            assert_eq!(
                checker.growable_in(concrete.unwrap()),
                None,
                "an unrelated caller binding must not replace Store<integer>'s argument"
            );
            checker.restore_arguments(saved);
            let function = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| {
                    if let Item::Fn(function) = item {
                        Some(function)
                    } else {
                        None
                    }
                })
                .unwrap();
            let id = resolved
                .declared(function.generics.params[0].name.span)
                .unwrap();
            let Stmt::Let(local) = &function.body.as_ref().unwrap().stmts[0] else {
                panic!("local")
            };
            let local = local.ty.as_ref().unwrap();
            assert_eq!(checker.growable_in(local), None);
            let saved = checker.bind_arguments(Some(&[(id, TypeArgument::Type(bound.unwrap()))]));
            assert_eq!(checker.growable_in(local), Some("Vec"));
            checker.restore_arguments(saved);
            assert_eq!(checker.growable_in(local), None);
            sources.reverse();
        }
    }

    #[test]
    fn c_aggregate_contracts_borrow_declarations_without_legacy_struct_maps() {
        let mut sources = [
            "module allowed;
             pub struct Cell { pub word: integer }
             pub type CellAlias = Cell;
             pub type Samples = [real; 2];
             pub type SamplesAlias = Samples;
             pub struct Packet { pub first: CellAlias, pub samples: SamplesAlias }",
            "module rejected;
             pub struct Packet { pub byte: Char }
             pub struct Empty {}
             pub struct Derived(integer);
             pub enum Tag { A, B }",
            "module client;
             type Good = allowed::Packet;
             type Bad = rejected::Packet;
             extern \"C\" {
                 fn good(value: Good);
                 fn samples(value: allowed::SamplesAlias);
                 fn bad(value: Bad);
                 fn empty(value: rejected::Empty);
                 fn derived(value: rejected::Derived);
                 fn tag(value: rejected::Tag);
             }",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::default();
            let mut modules = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
                })
                .collect::<Vec<_>>();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let mut checker = Checker::new(
                &mut sink,
                &resolved,
                &modules,
                crate::types::Typed::default(),
            );
            checker.collect(&modules);
            let mut checked = 0;
            for function in modules
                .iter()
                .flat_map(|module| &module.items)
                .filter_map(|item| match item {
                    Item::ExternBlock { fns, .. } => Some(fns),
                    _ => None,
                })
                .flatten()
            {
                let problem =
                    checker.c_aggregate_problem(function.params[0].ty.as_ref().unwrap(), 0);
                let expected = match function.name.text.as_str() {
                    "good" | "samples" => None,
                    "bad" => Some("field `byte`: Char has no declared C character ABI"),
                    "empty" => Some("`rejected::Empty` has no fields"),
                    "derived" => Some("`rejected::Derived` derives from another type"),
                    "tag" => Some("`rejected::Tag` is not a struct of C scalars"),
                    name => panic!("unexpected extern {name}"),
                };
                assert_eq!(problem.as_deref(), expected, "{}", function.name.text);
                checked += 1;
            }
            assert_eq!(checked, 6);
            sources.reverse();
        }
    }
}
