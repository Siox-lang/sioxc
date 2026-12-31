//! Assignment targets and initializers, `let`/`const` rules, attribute
//! values, and generic-bound satisfaction.

use super::*;

/// Whether an assignment can write `target`: a name, a field, an element or
/// a slice of one, or a tuple or concatenation of those.
fn is_place(target: &Expr) -> bool {
    match target {
        Expr::Path(_) => true,
        Expr::Field { base, .. } | Expr::Index { base, .. } => is_place(base),
        Expr::Tuple { elems, .. } => elems.iter().all(is_place),
        Expr::Concat { parts, .. } => parts.iter().all(is_place),
        _ => false,
    }
}

impl<'a> Checker<'a> {
    pub(super) fn attr_identity(&self, attr: &Attr) -> Option<DefId> {
        self.resolved
            .resolved(attr.name.span)
            .or_else(|| self.resolved.declared(attr.name.span))
    }

    /// Spec 3.18: flag a write to an `in` port. Three shapes are illegal: the
    /// bare port (`a = ..`), an `in` bus-mode leaf (`bus.ready = ..`), and any
    /// field/index of a plain (non-bus) `in` port (`a[3] = ..`, `p.f = ..`).
    pub(super) fn check_write_target(&mut self, target: &Expr, dirs: &PortDirs) {
        // Each part of `{ a, y } = c;` is written.
        if let Expr::Concat { parts, .. } = target {
            for part in parts {
                self.check_write_target(part, dirs);
            }
            return;
        }
        // `f(a) = ..`: a value is nowhere to write. Lowering wrote through
        // the call to its argument, or failed in the backend.
        if !is_place(target) {
            self.error_with_help(
                codes::INVALID_ASSIGN_TARGET,
                expr_span(target),
                format!(
                    "`{}` cannot be assigned to",
                    crate::syntax::pretty::expr_string(target)
                ),
                "an assignment target is a signal, a field, an index, a slice, \
                 or a concatenation of those"
                    .to_string(),
            );
            return;
        }
        // The exact name for the bare / bus-leaf case.
        let exact = match target {
            Expr::Path(p) if p.segments.len() == 1 => Some(p.segments[0].text.clone()),
            Expr::Field { .. } => path_string(target),
            _ => None,
        };
        // The root name for a field/index write into a plain `in` port.
        let root = match target {
            Expr::Field { .. } | Expr::Index { .. } => target_root_name(target),
            _ => None,
        };
        // A leaf of an array-of-views port (`down[2].ready`) is checked by its
        // index-free name (`down.ready`), the view applying per element.
        let element_leaf = match target {
            Expr::Field { .. } => index_free_path(target),
            _ => None,
        };
        let bad = exact
            .as_deref()
            .filter(|n| dirs.illegal.contains(*n))
            .map(str::to_string)
            .or_else(|| {
                element_leaf
                    .filter(|n| dirs.illegal.contains(n))
                    .map(|_| crate::syntax::pretty::expr_string(target))
            })
            .or_else(|| root.filter(|r| dirs.plain_in_roots.contains(r)));
        // A module-level `const` resolves as one; an impl's is collected.
        let mut base = target;
        while let Expr::Field { base: inner, .. } | Expr::Index { base: inner, .. } = base {
            base = inner;
        }
        let kind = match base {
            Expr::Path(path) => (self.resolved.resolved(path.span))
                .and_then(|definition| self.resolved.kind_of(definition)),
            _ => None,
        };
        let module_const = kind == Some(DefKind::Const);
        // `W = 3;` of a generic parameter. A function or a type is no value
        // either, which checking the target says.
        if let Some(what) = match kind {
            Some(DefKind::Param) => Some("a generic parameter"),
            Some(DefKind::EnumVariant) => Some("a variant"),
            _ => None,
        } {
            self.error_with_help(
                codes::INVALID_ASSIGN_TARGET,
                expr_span(target),
                format!(
                    "cannot assign to `{}`, which is {what}",
                    crate::syntax::pretty::expr_string(base)
                ),
                "an assignment writes a signal or a variable: declare one with `let`".to_string(),
            );
            return;
        }
        if let Some(root) = target_root_name(target) {
            if dirs.loop_vars.contains(&root) {
                self.error_with_help(
                    codes::INVALID_ASSIGN_TARGET,
                    expr_span(target),
                    format!("cannot assign to `{root}`, which is a `for` loop variable"),
                    "each iteration binds the loop variable afresh; copy it into a \
                     `let` to compute with it"
                        .to_string(),
                );
                return;
            }
            if dirs.consts.contains(&root) || module_const {
                self.error_with_help(
                    codes::INVALID_ASSIGN_TARGET,
                    expr_span(target),
                    format!("cannot assign to `{root}`, which is a `const`"),
                    "a `const` is fixed at elaboration; declare it as a `let` \
                     if it needs to be driven"
                        .to_string(),
                );
                return;
            }
        }
        if let Some(name) = bad {
            self.sink.emit(
                Diagnostic::error(format!("cannot assign to input port `{name}`"))
                    .with_code(codes::WRITE_TO_INPUT_PORT)
                    .at(expr_span(target))
                    .help("input ports are read-only inside the entity; drive it from the instantiating scope"),
            );
        }
    }

    /// A call writes the arguments whose parameters its function assigns, and
    /// its receiver where a method writes `self`: `set(a)` with an `in` port.
    pub(super) fn check_written_arguments(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        if self.write_dirs.borrow().illegal.is_empty() {
            return;
        }
        let mut written: Vec<&Expr> = Vec::new();
        let function = match callee {
            Expr::Path(path) => (self.resolved.resolved(path.span))
                .and_then(|id| self.declarations.module_function(id)),
            Expr::Field { base, field, .. } => {
                let receiver = self.type_of(base, sym);
                let method = (self.receiver_method_head(base, &receiver))
                    .and_then(|owner| self.method(owner, &field.text))
                    .map(|method| method.function);
                if method.is_some_and(|function| self.writes_name(function, "self", 0)) {
                    written.push(base);
                }
                method
            }
            _ => None,
        };
        let Some(function) = function else { return };
        let parameters = function.params.iter().filter(|it| !it.is_self);
        for (parameter, argument) in parameters.zip(args) {
            let name = parameter.name.as_ref();
            if name.is_some_and(|name| self.writes_name(function, &name.text, 0)) {
                written.push(argument);
            }
        }
        let dirs = self.write_dirs.borrow().clone();
        for place in written.into_iter().filter(|place| is_place(place)) {
            let root = target_root_name(place);
            let port = |name: &String| dirs.plain_in_roots.contains(name);
            let leaf = index_free_path(place).is_some_and(|name| dirs.illegal.contains(&name));
            if leaf || root.as_ref().is_some_and(port) {
                self.check_write_target(place, &dirs);
            }
        }
    }

    /// Whether `function` assigns `name`, a parameter of it or `self`, itself or
    /// in a function it hands it to.
    fn writes_name(&self, function: &FnDecl, name: &str, depth: u8) -> bool {
        if function_writes_name(function, name) {
            return true;
        }
        let mut found = false;
        crate::syntax::visit::read::function(function, &mut |_| {}, &mut |expression| {
            let Expr::Call { callee, args, .. } = expression else {
                return;
            };
            let Expr::Path(path) = callee.as_ref() else {
                return;
            };
            if found || depth > 8 {
                return;
            }
            let called = (self.resolved.resolved(path.span))
                .and_then(|id| self.declarations.module_function(id));
            let Some(called) = called else { return };
            found = (called.params.iter().filter(|it| !it.is_self).zip(args)).any(|(it, given)| {
                target_root_name(given).as_deref() == Some(name)
                    && (it.name.as_ref())
                        .is_some_and(|it| self.writes_name(called, &it.text, depth + 1))
            });
        });
        found
    }

    /// An instance's output drives what it is connected to: `.q = a` with `a`
    /// an `in` port writes the port as `a = ..;` does.
    pub(super) fn check_driven_connections(
        &mut self,
        instance: Option<&Type>,
        value: &Expr,
        dirs: &PortDirs,
    ) {
        let Expr::Construct { ty, args, .. } = value else {
            return;
        };
        let entity = (ty.as_ref().or(instance)).and_then(|ty| self.declarations.entity_type_id(ty));
        let Some(ports) = entity.and_then(|id| self.entities.get(&id)).cloned() else {
            return;
        };
        for (position, argument) in args.iter().enumerate() {
            let port = match &argument.field {
                Some(name) => ports.iter().find(|port| port.name == name.text),
                None => ports.get(position),
            };
            let drives = port
                .is_some_and(|port| matches!(port.dir, Some(Direction::Out | Direction::Inout)));
            if let Some(value) = argument
                .value
                .as_ref()
                .filter(|value| drives && is_place(value))
            {
                self.check_write_target(value, dirs);
            }
        }
    }

    /// A runtime store of `Char`s: a `Vec<Char>` (a `String` is its own type
    /// while checking).
    pub(super) fn char_store(ty: &Ty) -> bool {
        matches!(ty, Ty::Array { elem, len: 0, family: None, .. } if matches!(elem.as_ref(), Ty::Char))
    }

    /// A `Vec<Char>` is stored as text, which has no element write: writing
    /// one was dropped, and `insert`/`remove` (which shift by writing)
    /// failed to generate (#773).
    pub(super) fn vec_char_unsupported(&mut self, span: crate::diag::Span, what: &str) {
        self.error_with_help(
            codes::TYPE_MISMATCH,
            span,
            format!("{what} is not supported yet: a `Vec<Char>` is stored as text"),
            "build it with `push`/`pop`, or keep character codes in a `Vec<integer>`".to_string(),
        );
    }

    /// Check a custom indexed write. Returns true when `target` is a
    /// non-intrinsic index operation, so ordinary lvalue assignment checking
    /// must not treat the `Index` read result as storage.
    pub(super) fn check_index_assign(
        &mut self,
        target: &Expr,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let Expr::Index { base, index, span } = target else {
            return false;
        };
        let base_ty = runtime_view(&self.type_of(base, sym), self.resolved.lang("vec"));
        // std's own `insert`/`remove` write elements of every `Vec<T>` they
        // are checked for; calling them on a `Vec<Char>` is reported instead.
        let library = self
            .file_modules
            .get(&span.file)
            .is_some_and(|module| crate::resolve::is_library_module(module));
        if Self::char_store(&base_ty) && !library {
            self.vec_char_unsupported(*span, "writing an element of a `Vec<Char>`");
            return true;
        }
        if matches!(base_ty, Ty::Array { .. }) {
            return false;
        }
        let Some(owner) = self.type_kind_name(&base_ty) else {
            return false;
        };
        if matches!(index.as_ref(), Expr::PartialRange { .. }) {
            self.error(
                codes::TYPE_MISMATCH,
                *span,
                format!(
                    "partial range indexing on `{owner}` has no declared bounds; use an explicit `left..right` range"
                ),
            );
            return true;
        }
        let input = self.type_kind_name(&self.type_of(index, sym));
        let value_ty = self.type_kind_name(&self.type_of(value, sym));
        let found = self
            .index_contracts(&base_ty, "index_assign")
            .iter()
            .find_map(|implementation| {
                let expected_index = self.index_contract_type(implementation, &base_ty, 0);
                let expected_value = self.index_contract_type(implementation, &base_ty, 1);
                (self.assignable(&expected_index, index, sym)
                    && self.assignable(&expected_value, value, sym))
                .then_some((expected_index, expected_value))
            });
        if let Some((expected_index, expected_value)) = found {
            self.type_literals(&expected_index, index, LiteralSite::Typed, sym);
            self.type_literals(&expected_value, value, LiteralSite::Typed, sym);
        } else {
            self.error(
                codes::TYPE_MISMATCH,
                *span,
                format!(
                    "indexed assignment on `{owner}` needs `impl IndexAssign<{}, {}> for {owner}`",
                    input.as_deref().unwrap_or("_"),
                    value_ty.as_deref().unwrap_or("_"),
                ),
            );
        }
        true
    }

    /// An attribute declaration's own checks: its name may not shadow a
    /// system attribute, since `x::length` must keep meaning the system query,
    /// and its default must be a value of its type.
    pub(super) fn check_attr_default(&mut self, a: &AttrDecl) {
        let name = a.name.text.as_str();
        if SYS_ATTRS.contains(&name) || PHASE2_ATTRS.contains(&name) {
            self.error(
                codes::DUPLICATE_ITEM,
                a.name.span,
                format!(
                    "`{name}` is a system attribute (`x::{name}`); a declared attribute \
                     cannot share its name"
                ),
            );
        }
        if let Some(default) = &a.default {
            self.check_attr_value(&Attr {
                name: Path {
                    segments: vec![a.name.clone()],
                    span: a.name.span,
                },
                value: Some(default.clone()),
                span: a.span,
                directive: false,
            });
        }
    }

    /// Spec 3.5: an attribute's value must match the type its declaration gives.
    pub(super) fn check_attr_value(&mut self, a: &Attr) {
        let name = a
            .name
            .segments
            .last()
            .map(|s| s.text.as_str())
            .unwrap_or("");
        let Some(value) = &a.value else {
            // A declared attribute with a value type needs one. A bare `#[speed]`
            // on `attr speed: integer` used to pass unexamined and was carried
            // through elaboration into `--emit tree` as `#[speed]`, so a
            // synthesis or constraint backend reading it found an attribute with
            // no number in it. `Bool` is exempt: a bare flag reads as `true`, the
            // way Bool flag attributes such as `#[test]` do.
            match self
                .attr_identity(a)
                .and_then(|id| self.attr_value_kinds.get(&id))
                .copied()
            {
                Some(AttrValueTy::Integer) => self.error_with_help(
                    codes::INVALID_ATTR_VALUE_TYPE,
                    a.name.span,
                    format!("attribute `{name}` needs an integer value"),
                    format!(
                        "write `#[{name} = <n>]`; it is declared with a value type, \
                             so a bare `#[{name}]` carries nothing to the backend"
                    ),
                ),
                Some(AttrValueTy::Str) => self.error_with_help(
                    codes::INVALID_ATTR_VALUE_TYPE,
                    a.name.span,
                    format!("attribute `{name}` needs a string value"),
                    format!(
                        "write `#[{name} = \"…\"]`; it is declared with a value type, \
                             so a bare `#[{name}]` carries nothing to the backend"
                    ),
                ),
                _ => {}
            }
            return;
        };
        // Metadata has an error of its own for a value past its domain.
        self.type_literals(&Ty::Error, value, LiteralSite::Typed, &HashMap::new());
        if matches!(value, Expr::Path(path)
            if path.is_boolean_literal() && self.resolved.resolved(path.span).is_none())
        {
            return; // Keep the resolver's provider error as the primary diagnostic.
        }
        let id = self.attr_identity(a);
        let expected = id.and_then(|id| self.attr_value_kinds.get(&id)).copied();
        let ok = match expected {
            Some(AttrValueTy::Bool) => {
                matches!(value, Expr::Path(path)
                    if self.declarations.enum_owner(path).is_some_and(|owner|
                        self.resolved.lang_of(owner) == Some("bool")))
            }
            Some(AttrValueTy::Str) => matches!(value, Expr::StrLit { .. }),
            // Precedence is consumed before parsing/resolution. Never accept a
            // value here that the bootstrap operator discovery cannot apply.
            Some(AttrValueTy::Integer)
                if id.and_then(|id| self.resolved.lang_of(id)) == Some("metadata_precedence") =>
            {
                matches!(value, Expr::Int { .. })
            }
            Some(AttrValueTy::Integer) => {
                // Metadata integers use the kernel's 64 bits.
                let evaluated = consteval::evaluate(value, &self.native_environment(), 0);
                match evaluated {
                    Ok(integer) => {
                        self.metadata_constants.insert(
                            expr_span(value),
                            i64::try_from(integer)
                                .expect("metadata uses the native integer domain"),
                        );
                        true
                    }
                    Err(_) => false,
                }
            }
            // Unknown attribute (reported by resolve) or an `Other`-typed one.
            _ => true,
        };
        if !ok {
            let want = match expected {
                Some(AttrValueTy::Bool) => "a Bool",
                Some(AttrValueTy::Str) => "a string",
                Some(AttrValueTy::Integer) => "an integer",
                _ => "a different",
            };
            self.error(
                codes::INVALID_ATTR_VALUE_TYPE,
                expr_span(value),
                format!("attribute `{name}` expects {want} value"),
            );
        }
    }

    /// Phase 1 is type-strict: every `let` binding declares its type
    /// (`let x: T [= e]`), never inferring it from the value. A bare
    /// `let x = e` is rejected — including the old instance form
    /// `let dut = Sub { .. }`, which is now `let dut: Sub = { .. }`.
    pub(super) fn require_let_annotation(&mut self, l: &LetDecl) {
        // A sum type's `match` scrutinee, held by `syntax::sum`, is typed by
        // its value.
        if l.ty.is_some() || is_synthetic_local(&l.name.text) {
            return;
        }
        let mut diag = Diagnostic::error(format!("`let {}` needs a type annotation", l.name.text))
            .with_code(codes::MISSING_TYPE_ANNOTATION)
            .at(l.span);
        // Point at the clean form for the common instance case.
        if l.span == l.name.span {
            // A position of a tuple `let`.
            diag = diag.help(format!(
                "write `{}: <type>` in the tuple, or give the whole tuple a type: \
                 `let (..): (A, B) = ..;`",
                l.name.text
            ));
        } else if let Some(Expr::Construct { ty: Some(t), .. }) = &l.value {
            if let Some(head) = type_head_name(t) {
                diag = diag.help(format!("write `let {}: {} = {{ .. }};`", l.name.text, head));
            }
        } else if let Some(Expr::Array { .. } | Expr::Repeat { .. }) = &l.value {
            // An array literal stores as either: name both forms (#900).
            diag = diag.help(format!(
                "the type is never inferred from the value: write `let {0}: Vec<T> = ...;` \
                 for a growable vector, or `let {0}: [T; N] = ...;` for a fixed array",
                l.name.text
            ));
        } else {
            diag = diag.help(format!("write `let {}: <type> = ...;`", l.name.text));
        }
        self.sink.emit(diag);
    }

    /// An entity is a hardware instance, not a compile-time value, so it may be
    /// declared with `let` but never `const` (`const dut: Counter = ..`).
    pub(super) fn check_const_not_entity(&mut self, c: &ConstDecl) {
        let Some(id) = self.declarations.entity_type_id(&c.ty) else {
            return;
        };
        // Use the resolved definition so a generic parameter that shadows an
        // entity name isn't misjudged.
        if let Some(entity) = self.declarations.entity(id) {
            let shown = &entity.name.text;
            self.error(
                codes::CONST_ENTITY_INSTANCE,
                c.span,
                format!("`{shown}` is an entity instance, not a constant — declare it with `let`"),
            );
        }
    }

    /// `let f: ufixed<8, 4> = ufixed(x);`: an unsized constructor of a format
    /// family builds its target's format, as `ufixed<8, 4>(x)` does. Unsized,
    /// its `From` impl had no format to build and the call reinterpreted
    /// `x`'s bits (#532). The declared type is already in its indexed form
    /// here (`ufixed[3..-4]`); the call takes the same index.
    fn record_constructor_format(&mut self, declared: &Type, value: &Expr) {
        let Type::Indexed {
            base,
            index: Some(index),
            ..
        } = declared
        else {
            return;
        };
        let (
            Type::Path(family),
            Expr::Call {
                callee,
                type_args,
                args: arguments,
                span,
                ..
            },
        ) = (base.as_ref(), value)
        else {
            return;
        };
        let Expr::Path(called) = callee.as_ref() else {
            return;
        };
        // The call names the declared family itself, whatever either spelling.
        let declared = self.resolved.resolved(family.span);
        let same_family = called.segments.len() == 1
            && declared.is_some()
            && self.resolved.resolved(called.span) == declared;
        // Only a target written with a range, as a format (`ufixed<8, 4>` is
        // `ufixed[3..-4]` by here): std reads a value's raw bits as
        // `let bits: unsigned<N> = unsigned(value);`, an unsized constructor
        // into a width that must stay a reinterpretation.
        let ranged = matches!(index.as_ref(), Expr::Range { .. });
        let family_key = declared.is_some_and(|owner| self.is_array_family(owner));
        if same_family && type_args.is_empty() && arguments.len() == 1 && ranged && family_key {
            self.constructor_formats
                .insert(*span, index.as_ref().clone());
        }
    }

    /// Spec 3.17: a `let name: T = e` initializer must be assignable to `T`.
    pub(super) fn check_init(
        &mut self,
        decl_ty: Option<&Type>,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let Some(t) = decl_ty else { return };
        self.check_value_range(t, value);
        self.record_constructor_format(t, value);
        let lhs = self.ast_ty(t);
        self.type_literals(&lhs, value, LiteralSite::Typed, sym);
        // `read<T>` constructs either one `T`, a fixed array of `T`, or a
        // string. Its dynamic/context-sized result deliberately has no
        // standalone `Ty`, so validate it against the declared destination
        // here rather than letting `Ty::Error` silently accept every shape.
        if let Some(requested_type) = read_call_type(value) {
            let requested = self.ast_ty(requested_type);
            let text = matches!(
                requested,
                Ty::Array {
                    ref elem,
                    family: None,
                    ..
                } if matches!(elem.as_ref(), Ty::Char)
            );
            let compatible = if text {
                matches!(
                    lhs,
                    Ty::Array {
                        ref elem,
                        family: None,
                        ..
                    } if matches!(elem.as_ref(), Ty::Char)
                )
            } else {
                lhs == requested
                    || matches!(
                        lhs,
                        Ty::Array {
                            ref elem,
                            family: None,
                            ..
                        } if elem.as_ref() == &requested
                    )
            };
            if !compatible {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(value),
                    format!(
                        "`read<{}>` cannot initialize {}; declare one value or an array of the requested type",
                        crate::syntax::pretty::type_str(requested_type),
                        self.ty_display(&lhs)
                    ),
                );
            }
            return;
        }
        // `let x: Named = { .. }` is a construction (instance/struct literal),
        // not a data assignment: a positional/empty block lexes as a concat,
        // and a dotted one as a name-less construct. Either way it is checked
        // structurally by elaboration, not by initializer compatibility.
        if matches!(lhs, Ty::Named(_, _))
            && matches!(value, Expr::Construct { .. } | Expr::Concat { .. })
        {
            return;
        }
        // `{}` is a construction for a named type, and no bits for a vector.
        if matches!(lhs, Ty::Array { .. })
            && matches!(value, Expr::Concat { parts, .. } if parts.is_empty())
        {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(value),
                "an empty concatenation has no bits to initialize a vector with".to_string(),
            );
            return;
        }
        if self.report_bitless_concat(&lhs, value, sym) {
            return;
        }
        if !matches!(lhs, Ty::Error) && !self.site_assignable(&lhs, value, sym) {
            let rhs = self.stored_type(&lhs, value, sym);
            let message = format!(
                "cannot initialize {} with {} without an explicit conversion",
                self.ty_display(&lhs),
                self.ty_display(&rhs)
            );
            let help = strlit_help(&lhs, value);
            self.report_store_mismatch(message, &lhs, value, help, sym);
        }
        self.check_literal_fit(&lhs, value);
    }

    /// A constant that a sized vector cannot hold is an error in an
    /// initializer or assignment, as it already is in a conversion or a
    /// comparison: `let k: unsigned<8> = 300;` stored 44 in silence.
    /// A packed value already has a width: `A + B` of two `unsigned<8>`
    /// wraps at 8 bits, and a call returning one is that word. It is no
    /// integer to fit, and its division by zero is 0 (language.md 3.25).
    pub(super) fn packed_value(&self, value: &Expr) -> bool {
        matches!(
            self.expr_types.borrow().get(&expr_span(value)),
            Some(Ty::Array {
                family: Some(_),
                ..
            })
        ) && Self::fit_literal(value).is_none()
    }

    pub(super) fn check_literal_fit(&mut self, lhs: &Ty, value: &Expr) {
        match (lhs, value) {
            (
                Ty::Array {
                    family: Some(family),
                    len,
                    ..
                },
                _,
            ) => {
                if self.packed_value(value) {
                    return;
                }
                if let Some(constant) = self
                    .constant_value(value)
                    .map(i128::from)
                    .or_else(|| Self::fit_literal(value))
                {
                    self.check_vector_number(constant, lhs, *family, *len, value);
                }
            }
            // Each element of an array literal, too: `[1, 20]` into
            // `[unsigned<4>; 2]` stored 4 in silence.
            (
                Ty::Array {
                    elem, family: None, ..
                },
                Expr::Array { elems, .. },
            ) => {
                for element in elems {
                    self.check_literal_fit(elem, element);
                }
            }
            (
                Ty::Array {
                    elem, family: None, ..
                },
                Expr::Repeat { value, .. },
            ) => self.check_literal_fit(elem, value),
            // And each element of a tuple literal: `(1, 20)` into
            // `(unsigned<4>, unsigned<4>)` stored 4 (#489).
            (Ty::Tuple(types), Expr::Tuple { elems, .. }) => {
                for (ty, element) in types.iter().zip(elems) {
                    self.check_literal_fit(ty, element);
                }
            }
            _ => {}
        }
    }

    /// How a `target` comes from a value of type `from` that no `T(...)`
    /// converts. `None` where that conversion is defined: a named type without
    /// a route from the value's type would reject it.
    pub(super) fn no_conversion_help(&self, target: &Ty, from: &Ty) -> Option<String> {
        let route = match (self.type_kind_name(target), self.type_kind_name(from)) {
            (Some(_), Some(_)) if self.is_struct_ty(target) || self.is_enum_ty(target) => {
                self.conversion_exists(target, from)
            }
            _ => true,
        };
        // A tuple or an array has no conversion to wrap it in: it is built
        // from converted parts.
        if matches!(target, Ty::Tuple(_)) {
            Some("build the tuple from converted parts, e.g. `(T(a), U(b))`".to_string())
        } else if matches!(target, Ty::Array { family: None, len, .. } if *len > 0) {
            Some("build the array from converted elements, e.g. `[T(a), T(b)]`".to_string())
        } else if self.is_plain_data(target, from) {
            Some(format!(
                "a {} is no number; produce a {} from its elements",
                self.ty_display(from),
                self.ty_display(target)
            ))
        } else {
            (!route).then(|| {
                format!(
                    "no `From<{}> for {}` exists; add one, or produce a {} another way",
                    self.ty_display(from),
                    self.ty_display(target),
                    self.ty_display(target)
                )
            })
        }
    }

    /// Whether `from` is an array of other things than bits, which a vector
    /// `target` cannot be made from.
    fn is_plain_data(&self, target: &Ty, from: &Ty) -> bool {
        matches!((target, from), (
            Ty::Array { family: Some(_), .. },
            Ty::Array { elem, family: None, .. },
        ) if !matches!(**elem, Ty::Char | Ty::Error)
            && !self.implements_role(elem, "logic_encoding"))
    }

    /// The type of the first vector that `expression`, or a concatenation it
    /// is, joins. `None` where it joins single bits only.
    fn joined_vector(&self, expression: &Expr, sym: &HashMap<String, Ty>) -> Option<Ty> {
        match expression {
            Expr::Concat { parts, .. } => {
                (parts.iter()).find_map(|part| self.joined_vector(part, sym))
            }
            _ => Some(self.type_of(expression, sym)).filter(|ty| matches!(ty, Ty::Array { .. })),
        }
    }

    /// Spec 3.17: the right-hand side of `target = value` must be assignable to
    /// the target's type. Only fires when the target type is known.
    pub(super) fn check_assignment(
        &mut self,
        target: &Expr,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let mut lhs = self.type_of(target, sym);
        // `{ a, b } = v`: single bits are of any vector, so of the one they take.
        if let (Expr::Concat { .. }, Ty::Array { family, .. }) = (target, &mut lhs) {
            let taken = || match Self::is_contextual_literal(value) {
                true => None,
                false => Some(self.type_of(value, sym)),
            };
            let joined = self.joined_vector(target, sym).or_else(taken);
            if let Some(Ty::Array { family: of, .. }) = joined {
                *family = of;
            }
        }
        self.type_literals(&lhs, value, LiteralSite::Typed, sym);
        if self.check_struct_literal_for_ty(&lhs, value, sym) {
            return;
        }
        if self.report_bitless_concat(&lhs, value, sym) {
            return;
        }
        if !matches!(lhs, Ty::Error) && !self.site_assignable(&lhs, value, sym) {
            let rhs = self.stored_type(&lhs, value, sym);
            let help = strlit_help(&lhs, value)
                .or_else(|| self.no_conversion_help(&lhs, &rhs))
                .unwrap_or_else(|| {
                    format!(
                        "wrap it in a conversion, e.g. `{}(...)`",
                        self.ty_display(&lhs)
                    )
                });
            let message = format!(
                "cannot assign {} to {} without an explicit conversion",
                self.ty_display(&rhs),
                self.ty_display(&lhs)
            );
            self.report_store_mismatch(message, &lhs, value, Some(help), sym);
        }
        self.check_literal_fit(&lhs, value);
    }

    /// Whether `value` may be assigned to a target of type `lhs` without an
    /// explicit conversion. Integer and logic *literals* are polymorphic; an
    /// `Error` type on either side suppresses the check.
    /// Whether `id` is an enum declaring the character variant `ch`.
    /// An enum whose every variant is a character literal (`Bit`, `Logic`).
    pub(super) fn is_char_enum(&self, id: crate::resolve::DefId) -> bool {
        self.enum_member_names(id).is_some_and(|mut variants| {
            variants.next().is_some_and(|first| {
                std::iter::once(first)
                    .chain(variants)
                    .all(|v| v.chars().count() == 3 && v.starts_with('\'') && v.ends_with('\''))
            })
        })
    }

    pub(super) fn enum_has_char_variant(&self, id: crate::resolve::DefId, ch: char) -> bool {
        let name = format!("'{ch}'");
        self.enum_member_names(id)
            .is_some_and(|mut variants| variants.any(|variant| variant == name))
    }

    /// Enforce a generic fn's type contracts at the call site (spec: generic
    /// bounds). Each type parameter is inferred from value parameters whose
    /// declared type names it. Repeated uses must agree, and a bound `T: Tr`
    /// requires the inferred type to satisfy `Tr`. Fns inline, so the call
    /// *is* the monomorphization — checking here gives an early, clear error
    /// instead of a post-inline one.
    pub(super) fn check_generic_bounds(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let Expr::Path(p) = callee else { return };
        let Some(name) = p.segments.last() else {
            return;
        };
        if self
            .associated_owner_key(p)
            .is_some_and(|owner| self.has_method(owner, &name.text))
        {
            return;
        }
        let Some(function) = self.function_id(p) else {
            return;
        };
        let Some(declaration) = self
            .declarations
            .module_function(function)
            .filter(|declaration| !declaration.generics.params.is_empty())
        else {
            return;
        };
        self.check_generic_params(declaration, expr_span(callee), args, sym);
        self.check_instantiation(function, args, sym);
    }

    /// Check free and method generics using their original declaration identities.
    pub(super) fn check_generic_params(
        &mut self,
        declaration: &FnDecl,
        call_span: Span,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        for gp in &declaration.generics.params {
            let Some(parameter) = self.resolved.declared(gp.name.span) else {
                continue;
            };
            self.check_value_argument(&gp.name.text, parameter, declaration, args, sym);
            let occurrences: Vec<&Expr> = declaration
                .params
                .iter()
                .filter(|parameter| !parameter.is_self)
                .zip(args)
                .filter_map(|(declared, argument)| {
                    declared
                        .ty
                        .as_ref()
                        .filter(|ty| self.is_direct_type_param(ty, parameter))
                        .map(|_| argument)
                })
                .collect();

            let inferred = self.infer_type_argument(declaration, parameter, args, sym);

            if let Some(expected) = inferred.as_ref().filter(|ty| !matches!(ty, Ty::Error)) {
                for (declared, argument) in declaration
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .zip(args)
                {
                    let Some(declared) = declared.ty.as_ref() else {
                        continue;
                    };
                    if self.is_direct_type_param(declared, parameter) {
                        continue;
                    }
                    let mut nested = Vec::new();
                    self.type_param_occurrences(
                        declared,
                        &self.type_of(argument, sym),
                        Some(argument),
                        parameter,
                        &mut nested,
                    );
                    for (actual, position) in nested {
                        let fits = match position {
                            Some(position) if Self::is_contextual_literal(position) => {
                                self.assignable(expected, position, sym)
                            }
                            _ => actual.same_known_type(expected),
                        };
                        if !fits {
                            self.error_with_help(
                                codes::TYPE_MISMATCH,
                                expr_span(argument),
                                format!(
                                    "generic parameter `{}` was inferred as {}, but this argument gives it {}",
                                    gp.name.text,
                                    self.ty_display(expected),
                                    self.ty_display(&actual)
                                ),
                                format!(
                                    "pass one consistent type for every `{}`, or convert explicitly",
                                    gp.name.text
                                ),
                            );
                        }
                    }
                }
                for argument in &occurrences {
                    self.type_literals(expected, argument, LiteralSite::Inferred, sym);
                    let actual = self.type_of(argument, sym);
                    let matches = if Self::is_contextual_literal(argument) {
                        self.assignable(expected, argument, sym)
                    } else {
                        actual.same_known_type(expected)
                    };
                    if matches {
                        self.record_chosen(expected, argument, sym);
                        continue;
                    }
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        expr_span(argument),
                        format!(
                            "generic parameter `{}` was inferred as {}, but this argument is {}",
                            gp.name.text,
                            self.ty_display(expected),
                            self.ty_display(&actual)
                        ),
                        format!(
                            "pass one consistent type for every `{}` parameter, or convert this argument explicitly",
                            gp.name.text
                        ),
                    );
                }
            }

            let Some(bound) = &gp.bound else { continue };
            let Some(trait_id) = self.trait_type_id(bound) else {
                continue;
            };
            let Some(ty) = inferred.filter(|ty| !ty.contains_error()) else {
                continue;
            };
            if !self.satisfies(&ty, trait_id) {
                let Some(trait_name) = self.trait_definition_key(trait_id) else {
                    continue;
                };
                let name = self.ty_display(&ty);
                let shown_trait = self.key_leaf(&trait_name);
                self.error(
                    codes::TYPE_MISMATCH,
                    call_span,
                    format!(
                        "`{name}` does not satisfy the bound `{}: {shown_trait}`",
                        gp.name.text
                    ),
                );
            }
        }
    }

    /// `f<N: integer>(a: [Bit; N], b: [Bit; N])` takes two arrays of one
    /// length: the first argument gives `N`, and the others have it.
    fn check_value_argument(
        &mut self,
        name: &str,
        parameter: DefId,
        declaration: &FnDecl,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let mut first: Option<u32> = None;
        let declared = declaration.params.iter().filter(|it| !it.is_self);
        for (declared, argument) in declared.zip(args) {
            let mut ty = match declared.ty.as_ref() {
                Some(ty) => ty,
                None => continue,
            };
            let mut actual = self.type_of(argument, sym);
            while let (Type::Indexed { base, index, .. }, Ty::Array { elem, len, .. }) =
                (ty, &actual)
            {
                let names = matches!(index.as_deref(), Some(Expr::Path(path))
                    if self.resolved.resolved(path.span) == Some(parameter));
                match first {
                    _ if !names || *len == 0 => {}
                    None => first = Some(*len),
                    Some(first) if first != *len => {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            expr_span(argument),
                            format!("`{name}` is {first} from an argument before, and {len} here"),
                            format!("pass arguments of one `{name}`"),
                        );
                        return;
                    }
                    Some(_) => {}
                }
                let elem = elem.as_ref().clone();
                (ty, actual) = (base.as_ref(), elem);
            }
        }
    }

    /// Visit every occurrence by original parameter ID, retaining literal positions.
    pub(super) fn type_param_occurrences<'e>(
        &self,
        ty: &Type,
        argument: &Ty,
        expression: Option<&'e Expr>,
        parameter: DefId,
        out: &mut Vec<(Ty, Option<&'e Expr>)>,
    ) {
        let Some(ty) = self.declarations.normalize_type(ty) else {
            return;
        };
        match (ty.as_ref(), argument) {
            (ty, _) if self.is_direct_type_param(ty, parameter) => {
                out.push((argument.clone(), expression));
            }
            (Type::Indexed { base, .. }, Ty::Array { elem, .. }) => {
                self.type_param_occurrences(base, elem, None, parameter, out);
            }
            (Type::Tuple { elems, .. }, Ty::Tuple(arguments)) => {
                let parts = match expression {
                    Some(Expr::Tuple { elems, .. }) => Some(elems),
                    _ => None,
                };
                for (index, (elem, argument)) in elems.iter().zip(arguments).enumerate() {
                    self.type_param_occurrences(
                        elem,
                        argument,
                        parts.and_then(|parts| parts.get(index)),
                        parameter,
                        out,
                    );
                }
            }
            (Type::Generic { base, args, .. }, Ty::Named(owner, Some(actual)))
                if self.declarations.scalar_type_id(base) == Some(*owner) =>
            {
                let Some(parameters) = self.declarations.layout_params(*owner) else {
                    return;
                };
                let Ok(arguments) = self.declarations.arguments(parameters, args) else {
                    return;
                };
                for (id, argument) in actual.iter() {
                    if let (Some(declared), TypeArgument::Type(argument)) =
                        (arguments.type_argument(*id), argument)
                    {
                        self.type_param_occurrences(declared, argument, None, parameter, out);
                    }
                }
            }
            _ => {}
        }
    }

    /// Check a generic function's body for this call's type arguments: the
    /// spec checks "each call", but no call did, so `x.no_such_method()` in a
    /// generic body failed only in lowering (#241). Each distinct set of
    /// arguments is checked once; the tables lowering reads are left as the
    /// abstract body had them.
    fn check_instantiation(&mut self, function: DefId, args: &[Expr], sym: &HashMap<String, Ty>) {
        let Some(declaration) = self
            .declarations
            .module_function(function)
            .filter(|declaration| !declaration.generics.params.is_empty())
        else {
            return;
        };
        let Some(body) = declaration.body.as_ref() else {
            return;
        };
        if self.instantiating.borrow().contains(&function) {
            return;
        }
        let generics = &declaration.generics.params;
        let mut bindings = HashMap::new();
        let mut key = Some(Vec::new());
        for gp in generics {
            let value_parameter = gp.bound.as_ref().is_some_and(|bound| {
                self.declarations.scalar_type_id(bound) == self.resolved.builtin("integer")
            });
            if value_parameter {
                continue;
            }
            let Some(parameter) = self.resolved.declared(gp.name.span) else {
                key = None;
                continue;
            };
            let bound = self.infer_type_argument(declaration, parameter, args, sym);
            match bound {
                Some(ty) if !matches!(ty, Ty::Error) => {
                    if ty.contains_error() {
                        key = None;
                    }
                    if let Some(arguments) = &mut key {
                        arguments.push((parameter, ty.clone()));
                    }
                    bindings.insert(parameter, ty);
                }
                _ => key = None,
            }
        }
        if bindings.is_empty() && key.is_some() {
            return;
        }
        if key
            .is_some_and(|arguments| !self.instantiated.borrow_mut().insert((function, arguments)))
        {
            return;
        }
        self.enter_instantiation();
        // What is wrong for every argument is said once.
        let start = self.sink.diagnostics().len();
        let saved = self.type_bindings.replace(bindings);
        let literals = self.checked_struct_literals.replace(HashSet::new());
        self.instantiating.borrow_mut().push(function);
        self.check_function_block(declaration, body, None, false);
        self.instantiating.borrow_mut().pop();
        self.sink.dedup_from(start);
        self.type_bindings.replace(saved);
        self.checked_struct_literals.replace(literals);
        self.leave_instantiation(true);
    }

    /// Note what checking one instantiation of a generic body records.
    pub(super) fn enter_instantiation(&mut self) {
        self.expr_types.get_mut().enter();
        self.promotions.enter();
        self.type_attr_reads.enter();
        self.specialized_calls.enter();
        self.covered_tuple_matches.enter();
        self.stored_numbers.enter();
        self.literal_elements.get_mut().enter();
        self.metadata_constants.enter();
        self.conversions.enter();
        self.array_from_calls.enter();
        self.constructor_formats.enter();
        self.partial_ranges.enter();
        self.change_reads.enter();
        self.slice_constants.enter();
    }

    /// Merge what an instantiation recorded into the tables. A type-generic
    /// body is checked only through its instantiations: without their
    /// attribute reads (`p::total_bits`), exhaustive tuple matches and the
    /// types those are lowered from, such a read stayed unexpanded and such a
    /// match unlowered (#386). What two instantiations disagree on is left to
    /// lowering: a type, a read that expands differently (`x::length` with
    /// `x: T`), or a call that selects another method (two views' `read`).
    /// `types`: whether the expression types are kept at all.
    pub(super) fn leave_instantiation(&mut self, types: bool) {
        if types {
            let usable = |ty: &Ty| !matches!(ty, Ty::Error);
            self.expr_types.get_mut().merge(usable, Ty::eq);
        } else {
            self.expr_types.get_mut().discard();
        }
        self.promotions.discard();
        self.type_attr_reads.merge(|_| true, same_read);
        self.specialized_calls.merge(|_| true, DefId::eq);
        self.covered_tuple_matches.accept();
        self.stored_numbers.accept();
        self.literal_elements.get_mut().accept();
        self.metadata_constants.accept();
        self.conversions.accept();
        self.array_from_calls.accept();
        self.constructor_formats.accept();
        self.partial_ranges.accept();
        self.change_reads.accept();
        // `self.d[1..N][i]` of two sizes of one struct: neither one's bound.
        self.slice_constants.merge(|_| true, i64::eq);
    }

    /// Whether a type is exactly the resolved parameter, rather than
    /// something merely mentioning it.
    pub(super) fn is_direct_type_param(&self, ty: &Type, parameter: DefId) -> bool {
        matches!(ty, Type::Path(path) if self.resolved.resolved(path.span) == Some(parameter))
    }

    /// Whether an expression is a contextual literal, which takes its type from
    /// the surrounding context rather than carrying one.
    /// Whether a value of `ty` is bits a concatenation can join: a packed
    /// vector, a single-bit enum (`Bit`, `Logic`), or an array of those.
    pub(super) fn concatenable(&self, ty: &Ty) -> bool {
        let bit = |ty: &Ty| match ty {
            Ty::Named(..) => self.implements_role(ty, "logic_encoding"),
            _ => false,
        };
        match ty {
            Ty::Array {
                family: Some(_), ..
            } => true,
            Ty::Array {
                family: None, elem, ..
            } => bit(elem),
            other => bit(other),
        }
    }

    /// The element of an array that a concatenation joins whole elements into
    /// (`[integer; 4]`). `None` for vectors and arrays of single bits, which
    /// are joined by the bit, and for everything else.
    pub(super) fn joined_element<'t>(&self, ty: &'t Ty) -> Option<&'t Ty> {
        match ty {
            Ty::Array {
                elem, family: None, ..
            } if !matches!(**elem, Ty::Error | Ty::Char)
                && !self.implements_role(elem, "logic_encoding") =>
            {
                Some(elem)
            }
            _ => None,
        }
    }

    /// How many elements of the type `elem` a `part` of a concatenation is: one,
    /// or those of an array of them, 0 where its length is not known. `None`
    /// where it is neither.
    pub(super) fn joined_count(
        &self,
        elem: &Ty,
        part: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> Option<u32> {
        // `[v; N]` of an element, not one of its rows.
        if let Expr::Repeat { value, count, .. } = part {
            if self.assignable(elem, value, sym) && !self.assignable(elem, part, sym) {
                return Some(self.index_shape(count).0);
            }
        }
        if !Self::is_contextual_literal(part) {
            if let Ty::Array {
                elem: one,
                family: None,
                len,
                ..
            } = self.type_of(part, sym)
            {
                if *one == *elem {
                    return Some(len);
                }
            }
        }
        // Braces of its own are those of a struct or a vector; others group.
        if let (Expr::Concat { parts, .. }, false) = (
            part,
            matches!(elem, Ty::Array { .. }) || self.is_struct_ty(elem),
        ) {
            let counts = parts.iter().map(|part| self.joined_count(elem, part, sym));
            return Some(counts.collect::<Option<Vec<_>>>()?.iter().sum());
        }
        self.assignable(elem, part, sym).then_some(1)
    }

    /// Whether `value` is one bit that joins a vector of `elem`s: a character of
    /// it, or a `Bit` or a `Logic`.
    pub(super) fn is_bit_of(&self, elem: &Ty, value: &Expr, sym: &HashMap<String, Ty>) -> bool {
        match (value, elem) {
            (Expr::CharLit { ch, .. }, Ty::Named(id, _)) => self.enum_has_char_variant(*id, *ch),
            _ => {
                let ty = self.type_of(value, sym);
                matches!(ty, Ty::Named(..)) && self.implements_role(&ty, "logic_encoding")
            }
        }
    }

    /// How many bits a part of a concatenation of them is, where it is known.
    pub(super) fn joined_bits(&self, part: &Expr, sym: &HashMap<String, Ty>) -> Option<u32> {
        match part {
            Expr::Concat { parts, .. } => {
                (parts.iter()).map(|part| self.joined_bits(part, sym)).sum()
            }
            Expr::CharLit { .. } => Some(1),
            Expr::Repeat { count, .. } => Some(self.index_shape(count).0).filter(|len| *len != 0),
            Expr::StrLit { .. } | Expr::BitStrLit { .. } => {
                u32::try_from(consteval::literal_bits(part)?.chars().count()).ok()
            }
            _ => match self.type_of(part, sym) {
                Ty::Array { len, .. } if len > 0 => Some(len),
                Ty::Named(..) => Some(1),
                _ => None,
            },
        }
    }

    /// A concatenation into a vector joins bits: `{ 1.5, 2.5 }` and
    /// `{ points, points }` were sized by element counts and did not lower
    /// (#197, #215). Reports each part with no bits; true when one was.
    pub(super) fn report_bitless_concat(
        &mut self,
        lhs: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let (Ty::Array { .. }, Expr::Concat { parts, .. }) = (lhs, value) else {
            return false;
        };
        let mut reported = false;
        if let Some(elem) = self.joined_element(lhs) {
            for part in parts {
                if self.joined_count(elem, part, sym).is_none() {
                    let ty = self.type_of(part, sym);
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(part),
                        format!(
                            "a concatenation into {} joins elements of {}, and `{}` is a `{}`",
                            self.ty_display(lhs),
                            self.ty_display(elem),
                            crate::syntax::pretty::expr_string(part),
                            self.ty_display(&ty)
                        ),
                    );
                    reported = true;
                }
            }
            return reported;
        }
        for part in parts {
            // A literal takes its bits from context, repeated too.
            let one = match part {
                Expr::Repeat { value, .. } => value.as_ref(),
                part => part,
            };
            // A number has no count of bits: `{ 1, 0 }` was 0.
            let whole = matches!(self.type_of(one, sym), Ty::Integer);
            if let (Expr::Int { text, .. }, true) = (one, whole) {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    expr_span(part),
                    format!("`{text}` has no length to join by"),
                    format!(
                        "write its bits, `'1'` or `\"01\"`, or its width: `unsigned<4>({text})`"
                    ),
                );
                reported = true;
                continue;
            }
            if Self::is_literal(one) {
                continue;
            }
            let ty = self.type_of(part, sym);
            if matches!(ty, Ty::Error) || self.concatenable(&ty) {
                continue;
            }
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(part),
                format!(
                    "a concatenation joins bits, and `{}` is a `{}`",
                    crate::syntax::pretty::expr_string(part),
                    self.ty_display(&ty)
                ),
                "convert it to a bit vector first, e.g. `unsigned<8>(x)`".to_string(),
            );
            reported = true;
        }
        reported
    }

    /// Whether the expression takes its type from what is beside it: a literal, or an
    /// `if` or `match` with nothing else for its value.
    pub(super) fn is_contextual_literal(expression: &Expr) -> bool {
        match expression {
            Expr::IfExpr { then, els, .. } => {
                Self::is_contextual_literal(then) && Self::is_contextual_literal(els)
            }
            Expr::Match { arms, .. } => {
                let mut values = arms.iter().filter_map(MatchArm::value_expr).peekable();
                values.peek().is_some() && values.all(Self::is_contextual_literal)
            }
            literal => Self::is_literal(literal),
        }
    }

    /// Whether an operand is a literal to be read as the `ty` beside it: of a
    /// newtype `-3` too, which other types meet as an `integer`.
    pub(super) fn is_literal_of(&self, ty: &Ty, operand: &Expr, sym: &HashMap<String, Ty>) -> bool {
        let negated = matches!(operand, Expr::Unary { op: UnOp::Neg, rhs, .. }
            if matches!(rhs.as_ref(), Expr::Int { .. }));
        (Self::is_contextual_literal(operand) || negated && self.newtype_of(ty).is_some())
            && self.assignable(ty, operand, sym)
    }

    pub(super) fn is_literal(expression: &Expr) -> bool {
        matches!(
            expression,
            Expr::Int { text, .. } if !text.contains('.')
        ) || matches!(
            expression,
            Expr::CharLit { .. } | Expr::BitStrLit { .. } | Expr::StrLit { .. }
        )
    }

    /// Whether `ty` satisfies a resolved trait bound. A named struct/enum
    /// must have an explicit `impl Tr for it`; kernel scalars and vectors are
    /// assumed to carry the built-in capabilities (arithmetic, comparison), so
    /// they are accepted leniently — this catches a custom type missing the
    /// impl without false-flagging unsigned/signed/etc.
    pub(super) fn satisfies(&self, ty: &Ty, trait_id: DefId) -> bool {
        let builtin = is_compiler_trait(self.resolved, trait_id);
        let role = self.resolved.lang_of(trait_id);
        // Built-in ordering does not order a tuple or a plain array (#772), and
        // no arithmetic is built in for those or a character.
        let arithmetic = matches!(role, Some("add" | "sub" | "mul" | "div" | "rem"));
        if match ty {
            Ty::Array { family: None, .. } | Ty::Tuple(_) => arithmetic || role == Some("ord"),
            Ty::Char => arithmetic,
            _ => false,
        } {
            return self.implements_trait(ty, trait_id);
        }
        self.implements_trait(ty, trait_id) && self.meets_impl_bounds(ty, trait_id)
            || (!matches!(ty, Ty::Named(..))
                && builtin
                && !(self.newtype_of(ty).is_some() && self.is_operator_trait(trait_id)))
            // `==` compares text and an enum's variants without an impl.
            || (self.is_string(ty)
                || matches!(ty, Ty::Named(id, _) if self.resolved.kind_of(*id) == Some(DefKind::Enum)))
                && self.resolved.lang_of(trait_id) == Some("eq")
    }

    /// Whether `trait_id` is one an operator or a comparison answers to.
    fn is_operator_trait(&self, trait_id: DefId) -> bool {
        crate::resolve::compiler_trait_key(self.resolved, trait_id).is_some_and(|key| {
            matches!(key, "Eq" | "Ord") || crate::syntax::ast::operator_trait_symbol(key).is_some()
        })
    }

    /// Whether the arguments of the generic `ty` meet the bounds of an impl of
    /// the trait for it: `impl<T: Eq> Eq for Vec<T>` is none for a `Vec<Raw>`
    /// whose `Raw` has no `Eq`. True where no such impl is written.
    fn meets_impl_bounds(&self, ty: &Ty, trait_id: DefId) -> bool {
        let Ty::Named(owner, Some(_)) = ty else {
            return true;
        };
        let equality = self.resolved.lang_of(trait_id) == Some("eq");
        let mut implementations = (self.declarations.implementations_for(*owner))
            .filter(|implementation| {
                (implementation.trait_.as_ref())
                    .and_then(|path| self.resolved.resolved(path.span))
                    .is_some_and(|id| id == trait_id)
            })
            .peekable();
        if implementations.peek().is_none() {
            return true;
        }
        implementations.any(|implementation| {
            let met = self.with_impl_scope(ty, implementation, || {
                implementation.params.params.iter().all(|parameter| {
                    let argument = (self.resolved.declared(parameter.name.span))
                        .and_then(|id| self.type_bindings.borrow().get(&id).cloned());
                    let bound = (parameter.bound.as_ref()).and_then(|it| self.trait_type_id(it));
                    let (Some(argument), Some(bound)) = (argument, bound) else {
                        return true;
                    };
                    argument.contains_error()
                        || self.satisfies(&argument, bound)
                        || equality && self.enum_operand_name(&argument).is_some()
                })
            });
            // One whose arguments are not found is not known to be unmet.
            met.unwrap_or(true)
        })
    }
}

/// A place's dotted name with its element indices dropped: `down[2].ready` is
/// `down.ready`.
fn index_free_path(e: &Expr) -> Option<String> {
    match e {
        Expr::Path(p) if p.segments.len() == 1 => Some(p.segments[0].text.clone()),
        Expr::Field { base, field, .. } => {
            Some(format!("{}.{}", index_free_path(base)?, field.text))
        }
        Expr::Index { base, .. } => index_free_path(base),
        _ => None,
    }
}

impl Checker<'_> {
    /// `u.q = ..` with `q` an `out` port of `u`'s entity: the instance
    /// drives its outputs, and a second driver from outside overwrote them
    /// in a testbench or met them in hardware (#610).
    // ponytail: a view field's direction through an instance (`u.bus.data`)
    // is not checked here.
    pub(super) fn check_instance_output_write(&mut self, target: &Expr, sym: &HashMap<String, Ty>) {
        // Each part of a tuple target, and the instance output anywhere in
        // a place: `u.q[0]`, `u.pt.x` write `u.q` and `u.pt` (#717).
        if let Expr::Tuple { elems, .. } = target {
            for elem in elems {
                self.check_instance_output_write(elem, sym);
            }
            return;
        }
        let mut place = target;
        let (head, field) = loop {
            match place {
                Expr::Field { base, field, .. } => {
                    let base_ty = self.type_of(base, sym);
                    let output = self.entity_id(&base_ty).filter(|entity| {
                        self.entities
                            .get(entity)
                            .and_then(|ports| ports.iter().find(|port| port.name == field.text))
                            .is_some_and(|port| port.dir == Some(Direction::Out))
                    });
                    if let Some(head) = output.and_then(|entity| self.definition_key(entity)) {
                        break (head, field);
                    }
                    place = base;
                }
                Expr::Index { base, .. } => place = base,
                _ => return,
            }
        };
        {
            self.error_with_help(
                codes::INVALID_ASSIGN_TARGET,
                expr_span(target),
                format!(
                    "cannot assign to `{}`: `{}` is an output of `{}`, driven by the instance",
                    crate::syntax::pretty::expr_string(target),
                    field.text,
                    self.key_leaf(&head)
                ),
                "read it, or connect it to a signal and drive that".to_string(),
            );
        }
    }
}

/// A local `syntax::sum` introduces to evaluate a `match` scrutinee once, or
/// `syntax::try_op` a `?` operand: unannotated, typed by its initializer.
pub(super) fn is_synthetic_local(name: &str) -> bool {
    name.starts_with("payload__match_") || name.starts_with("try__value_")
}

/// Whether two reads of a type attribute expand to the same.
pub(crate) fn same_read(a: &Expr, b: &Expr) -> bool {
    use crate::syntax::pretty::expr_string;
    expr_string(a) == expr_string(b)
}
