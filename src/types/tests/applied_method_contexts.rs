//! Method signatures keep the actual receiver, not just its printed head.

use super::*;

#[test]
fn nested_into_literals_read_through_the_declared_source_shape() {
    let declarations = "module model;
        use core::convert::Assign;
        struct Grid<T, R: integer, C: integer> { pub cells: [[T; C]; R] }
        impl<T, R: integer, C: integer> Assign<[[T; C]; R]> for Grid<T, R, C> {
            static fn assign(value: [[T; C]; R]) -> Grid<T, R, C> { return { .cells = value }; }
        }";
    for (expression, errors) in [
        ("[[1, 2, 3], [4, 5, 6]]", 0),
        ("[[1, 2], [3, 4]]", 1),
        ("[[1, 2, 3], [4, 5, 'x']]", 1),
        ("already_typed", 1),
    ] {
        let source = format!(
            "{declarations} fn probe(already_typed: [[integer; 3]; 2]) -> Grid<real, 2, 3> {{
                let result: Grid<real, 2, 3> = {expression};
                return result;
            }}"
        );
        let sink = check_modules(&[(&source, FileId(0)), (&core_convert(), FileId(1))]);
        assert_eq!(
            sink.error_count(),
            errors,
            "{expression}: {:?}",
            sink.diagnostics()
        );
    }
}

#[test]
fn assign_contracts_bind_source_arguments_before_checking_the_target() {
    let source = "module model;
        use core::convert::Assign;
        struct Source<A, N: integer, B> { pub first: A, pub second: B }
        struct Target<X, Y, N: integer> { pub first: X, pub second: Y }
        impl<X, Y, W: integer> Assign<Source<A = X, B = Y, N = W>> for Target<Y, X, W> {
            static fn assign(value: Source<A = X, B = Y, N = W>) -> Target<Y, X, W> {
                return { .first = value.second, .second = value.first };
            }
        }
        fn probe(source: Source<integer, 8, real>, good: Target<real, integer, 8>,
                 swapped: Target<integer, real, 8>, wrong_count: Target<real, integer, 16>) {
            source;
        }";
    let mut sink = DiagnosticSink::new();
    let mut modules = with_core(
        vec![
            crate::syntax::parse_module(FileId(0), source, &mut sink),
            crate::syntax::parse_module(FileId(1), &core_convert(), &mut sink),
        ],
        &mut sink,
    );
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    let probe = modules
        .iter()
        .flat_map(|module| &module.items)
        .find_map(|item| match item {
            Item::Fn(function) if function.name.text == "probe" => Some(function),
            _ => None,
        })
        .unwrap();
    let types: Vec<_> = probe
        .params
        .iter()
        .map(|parameter| checker.ast_ty(parameter.ty.as_ref().unwrap()))
        .collect();
    let Stmt::Expr(value) = &probe.body.as_ref().unwrap().stmts[0] else {
        panic!("source expression")
    };
    let symbols = HashMap::from([("source".to_string(), types[0].clone())]);
    checker.current_self_ty.replace(Some(Ty::Natural));
    let before_types = checker.type_bindings.borrow().clone();
    let before_values = checker.value_bindings.borrow().clone();
    assert!(checker.site_assignable(&types[1], value, &symbols));
    assert!(!checker.site_assignable(&types[2], value, &symbols));
    assert!(!checker.site_assignable(&types[3], value, &symbols));
    let conversion = checker.conversions.get(&expr_span(value)).unwrap();
    let expected = modules[0].items.iter().find_map(|item| {
        let Item::Impl(implementation) = item else {
            return None;
        };
        implementation.items.iter().find_map(|member| match member {
            ImplItem::Fn(function) if function.name.text == "assign" => {
                resolved.declared(function.name.span)
            }
            _ => None,
        })
    });
    assert_eq!(Some(conversion.function), expected);
    assert_eq!(conversion.target, types[1]);
    assert_eq!(*checker.current_self_ty.borrow(), Some(Ty::Natural));
    assert_eq!(*checker.type_bindings.borrow(), before_types);
    assert_eq!(*checker.value_bindings.borrow(), before_values);
}

#[test]
fn operator_signatures_keep_original_ids_and_complete_input_output_shapes() {
    let source = "module model;
        struct Box<T, N: integer> { pub value: T }
        struct Output<N: integer, T> { pub value: T }
        impl<M: integer, X> Add<(X, [integer; M]), Output<T = X, N = M>>
            for Box<N = M, T = X> {
            fn add(rhs: (X, [integer; M])) -> Output<T = X, N = M> {
                return { .value = self.value };
            }
        }
        impl<M: integer, X> UnaryOperator<\"flip\", Output<T = X, N = M>>
            for Box<N = M, T = X> {
            attr precedence = 35;
            fn apply() -> Output<T = X, N = M> { return { .value = self.value }; }
        }
        fn probe(value: Box<integer, 8>, rhs: (integer, [integer; 8]),
                 output: Output<T = integer, N = 8>, wrong: (real, [integer; 8]),
                 wide: (integer, [integer; 16])) {}";
    let mut sink = DiagnosticSink::new();
    let mut modules = with_core(
        vec![crate::syntax::parse_module(FileId(0), source, &mut sink)],
        &mut sink,
    );
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    let probe = modules
        .iter()
        .flat_map(|module| &module.items)
        .find_map(|item| match item {
            Item::Fn(function) if function.name.text == "probe" => Some(function),
            _ => None,
        })
        .unwrap();
    let types: Vec<_> = probe
        .params
        .iter()
        .map(|parameter| checker.ast_ty(parameter.ty.as_ref().unwrap()))
        .collect();
    checker.current_self_ty.replace(Some(Ty::Natural));
    let before_types = checker.type_bindings.borrow().clone();
    let before_values = checker.value_bindings.borrow().clone();
    assert_eq!(
        checker.operator_output("+", &types[0], &types[1], false),
        Some(Some(types[2].clone()))
    );
    assert_eq!(
        checker.operator_output("+", &types[0], &types[3], false),
        None
    );
    assert_eq!(
        checker.operator_output("+", &types[0], &types[4], false),
        None
    );
    assert_eq!(
        checker.unary_operator_output(&unary_operator_key("flip"), &types[0]),
        Some(types[2].clone())
    );
    assert_eq!(*checker.current_self_ty.borrow(), Some(Ty::Natural));
    assert_eq!(*checker.type_bindings.borrow(), before_types);
    assert_eq!(*checker.value_bindings.borrow(), before_values);
}

#[test]
fn index_contracts_keep_original_binders_and_complete_array_shapes() {
    let source = "module model;
        use core::ops::{Index, IndexAssign};
        struct Bank<N: integer, T> { pub data: [T; N] }
        impl<M: integer, X> Index<integer, [X; M]> for Bank<T = X, N = M> {
            fn index(index: integer) -> [X; M] { return self.data; }
        }
        impl<M: integer, X> IndexAssign<integer, [X; M]> for Bank<T = X, N = M> {
            fn index_assign(index: integer, value: [X; M]) { self.data = value; }
        }
        fn probe(small: Bank<T = integer, N = 2>, large: Bank<4, integer>,
                 exact: [integer; 2], wide: [integer; 4]) {
            let good: [integer; 2] = small[0];
            let bad: [integer; 4] = small[0];
            small[0] = exact;
            small[0] = wide;
            large[0] = wide;
        }";
    let sink = check_modules(&[(source, FileId(0)), (CORE_OPS, FileId(1))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    for marker in ["let bad:", "small[0] = wide;"] {
        let start = source.find(marker).unwrap() as u32;
        // The array type annotation itself contains a semicolon.
        let end = start + source[start as usize..].find('\n').unwrap() as u32;
        assert!(
            errors
                .iter()
                .any(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)
                    && diagnostic.primary.is_some_and(|span| {
                        span.file == FileId(0) && span.start >= start && span.start <= end
                    })),
            "{marker}: {errors:?}"
        );
    }
}

#[test]
fn tuple_newtype_positions_use_the_applied_receiver_arguments() {
    let source = "module model;
        struct Pair<T>((T, integer));
        fn integer_pair(value: Pair<integer>) -> integer { return value.0; }
        fn real_pair(value: Pair<real>) -> real { return value.0; }
        fn wrong_pair(value: Pair<real>) -> integer { return value.0; }";
    let sink = check_modules(&[(source, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", sink.diagnostics());
    assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
    assert!(errors[0].message.contains("real"), "{:?}", errors[0]);
}

#[test]
fn sized_receiver_families_preserve_original_argument_ids_and_values() {
    let mut sink = DiagnosticSink::new();
    let mut modules = with_core(
        vec![crate::syntax::parse_module(
            FileId(0),
            "module model;
         enum Digit { Low, High }
         #[vector] struct Bits([Digit]); #[vector] struct Other([Digit]);
         struct Envelope<N: integer, T> { pub value: T }
         impl Bits {
             pub fn wrap() -> Envelope<T = Bits, N = 8> { return { .value = self }; }
         }
         fn signatures(output: Envelope<T = Bits, N = 8>,
                       small: Bits<8>, large: Bits<16>, other: Other<8>) {}",
            &mut sink,
        )],
        &mut sink,
    );
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    let function = modules
        .iter()
        .flat_map(|module| &module.items)
        .find_map(|item| match item {
            Item::Fn(function) if function.name.text == "signatures" => Some(function),
            _ => None,
        })
        .unwrap();
    let declared = function.params[0].ty.as_ref().unwrap();
    let original = checker.ast_ty(declared);
    let Ty::Named(definition, Some(arguments)) = &original else {
        panic!("applied envelope");
    };
    assert_eq!(arguments.len(), 2);
    assert!(matches!(arguments[0].1, TypeArgument::Value(Some(_))));
    assert!(matches!(
        &arguments[1].1,
        TypeArgument::Type(Ty::Array { len: 0, .. })
    ));
    let owners = function.params[1..]
        .iter()
        .map(|parameter| checker.ast_ty(parameter.ty.as_ref().unwrap()))
        .collect::<Vec<_>>();
    let method = checker
        .method(checker.method_head(&owners[0]).unwrap(), "wrap")
        .unwrap();
    let saved = checker.bind_arguments(Some(arguments));
    checker.current_self_ty.replace(Some(Ty::Real));
    let types = checker.type_bindings.borrow().clone();
    let values = checker.value_bindings.borrow().clone();
    for owner in [&owners[0], &owners[1], &owners[0]] {
        let result = checker.ast_ty_for_owner(declared, owner);
        let Ty::Named(actual, Some(applied)) = &result else {
            panic!("applied result");
        };
        assert_eq!(actual, definition);
        assert_eq!(applied.len(), arguments.len());
        for ((parameter, before), (actual, after)) in arguments.iter().zip(applied.iter()) {
            assert_eq!(actual, parameter, "keep original parameter identity");
            match before {
                TypeArgument::Type(_) => assert_eq!(after, &TypeArgument::Type(owner.clone())),
                TypeArgument::Value(_) => {
                    assert_eq!(after, before, "do not erase the interleaved value")
                }
            }
        }
        assert_eq!(
            checker.ast_ty_for_method(method.function.ret.as_ref().unwrap(), owner, method),
            result
        );
        assert_eq!(*checker.current_self_ty.borrow(), Some(Ty::Real));
        assert_eq!(*checker.type_bindings.borrow(), types);
        assert_eq!(*checker.value_bindings.borrow(), values);
    }
    assert_eq!(
        checker.ast_ty_for_owner(declared, &owners[2]),
        original,
        "another family must not be resized"
    );
    assert!(
        matches!(
            &arguments[1].1,
            TypeArgument::Type(Ty::Array { len: 0, .. })
        ),
        "do not mutate a shared argument record"
    );
    checker.restore_arguments(saved);
}

#[test]
fn selected_impl_binders_keep_type_real_enum_and_value_arguments() {
    let source = "module model;
        enum Phase { A = 3, B = 9 }
        struct Bundle<T, W: integer, R: real, P: Phase> { pub value: T }
        type Short = Bundle<integer, 8, 1.5, Phase::A>;
        impl<X, M: integer, S: real, Tag: Phase> Bundle<X, M, S, Tag> {
            pub fn same(other: Bundle<X, M, S, Tag>) {}
            pub fn copy() -> Bundle<X, M, S, Tag> { return self; }
            pub static fn take(other: Bundle<X, M, S, Tag>) -> Bundle<X, M, S, Tag> {
                return other;
            }
        }
        fn probe(a: Short, b: Bundle<real, 16, 2.5, Phase::B>,
                 c: Bundle<integer, 16, 1.5, Phase::A>,
                 d: Bundle<integer, 8, 2.5, Phase::A>,
                 e: Bundle<integer, 8, 1.5, Phase::B>) {
            a.same(a);
            a.same(b);
            a.same(c);
            a.same(d);
            a.same(e);
            Bundle<integer, 8, 1.5, Phase::A>::take(a);
            Bundle<integer, 8, 1.5, Phase::A>::take(b);
            Short::take(a);
            Short::take(b);
            let good: Short = a.copy();
            let bad: Bundle<real, 16, 2.5, Phase::B> = a.copy();
            let good_associated: Short = Short::take(a);
            let bad_associated: Bundle<real, 16, 2.5, Phase::B> = Short::take(a);
            b.same(b);
            a.same(a);
        }";
    let sink = check_modules(&[(source, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 8, "{:?}", sink.diagnostics());
    for marker in [
        "a.same(b);",
        "a.same(c);",
        "a.same(d);",
        "a.same(e);",
        "Bundle<integer, 8, 1.5, Phase::A>::take(b);",
        "Short::take(b);",
        "let bad:",
        "let bad_associated:",
    ] {
        let start = source.find(marker).unwrap() as u32;
        let end = start + source[start as usize..].find(';').unwrap() as u32;
        assert!(
            errors.iter().any(|diagnostic| {
                diagnostic.code == Some(codes::TYPE_MISMATCH)
                    && diagnostic
                        .primary
                        .is_some_and(|span| span.start >= start && span.end <= end)
            }),
            "missing precise error for {marker}: {errors:?}"
        );
    }
}

#[test]
fn selected_trait_defaults_bind_original_signature_parameters() {
    let source = "module model;
        struct Packet<T, W: integer> { pub value: T }
        trait Relay<T, N: integer> {
            fn relay(value: Packet<T, N>) -> Packet<T, N> { return value; }
            static fn forward(value: Packet<T, N>) -> Packet<T, N> { return value; }
        }
        impl<X, M: integer> Relay<X, M> for Packet<X, M> {}
        fn probe(a: Packet<integer, 8>, b: Packet<real, 16>) {
            a.relay(a);
            a.relay(b);
            Packet<integer, 8>::forward(a);
            Packet<integer, 8>::forward(b);
            let good: Packet<integer, 8> = a.relay(a);
            let bad: Packet<real, 16> = a.relay(a);
            let good_static: Packet<integer, 8> = Packet<integer, 8>::forward(a);
            let bad_static: Packet<real, 16> = Packet<integer, 8>::forward(a);
        }";
    let sink = check_modules(&[(source, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 4, "{:?}", sink.diagnostics());
    assert!(
        errors
            .iter()
            .all(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)),
        "{errors:?}"
    );
}

#[test]
fn nested_array_impl_arguments_bind_element_and_known_count() {
    let source = "module model;
        struct Wrapped<T> { pub value: T }
        trait ArrayMethods {
            fn same(other: Self);
            fn copy() -> Self;
        }
        impl<X, N: integer> ArrayMethods for Wrapped<[X; N]> {
            fn same(other: Wrapped<[X; N]>) {}
            fn copy() -> Wrapped<[X; N]> { return self; }
        }
        fn probe(a: Wrapped<[integer; 4]>, b: Wrapped<[integer; 8]>) {
            a.same(a);
            a.same(b);
            let good: Wrapped<[integer; 4]> = a.copy();
            let bad: Wrapped<[integer; 8]> = a.copy();
        }";
    let sink = check_modules(&[(source, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    assert!(
        errors
            .iter()
            .all(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)),
        "{errors:?}"
    );
}

#[test]
fn method_contract_queries_restore_impl_trait_and_unknown_caller_bindings() {
    let source = "module model;
        struct Packet<A, W: integer> { pub value: A }
        trait Relay<T, N: integer> {
            fn relay(value: Packet<T, N>) -> Packet<T, N> { return value; }
        }
        impl<X, M: integer> Relay<X, M> for Packet<X, M> {}
        fn owners(a: Packet<integer, 8>, b: Packet<real, 16>) {}";
    let mut sink = DiagnosticSink::new();
    let mut modules = with_core(
        vec![crate::syntax::parse_module(FileId(0), source, &mut sink)],
        &mut sink,
    );
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    let function = modules
        .iter()
        .flat_map(|module| &module.items)
        .find_map(|item| match item {
            Item::Fn(function) if function.name.text == "owners" => Some(function),
            _ => None,
        })
        .unwrap();
    let short = checker.ast_ty(function.params[0].ty.as_ref().unwrap());
    let wide = checker.ast_ty(function.params[1].ty.as_ref().unwrap());
    let method = checker
        .method(checker.method_head(&short).unwrap(), "relay")
        .unwrap();
    let Ty::Named(owner, Some(arguments)) = &wide else {
        panic!("missing applied owner");
    };
    let mut seeded = arguments.to_vec();
    let value = arguments
        .iter()
        .find_map(|(_, argument)| match argument {
            TypeArgument::Value(_) => Some(argument.clone()),
            _ => None,
        })
        .unwrap();
    let trait_id = resolved
        .resolved(method.implementation.trait_.as_ref().unwrap().span)
        .unwrap();
    for params in [
        &method.implementation.params,
        &checker.declarations.trait_decl(trait_id).unwrap().params,
    ] {
        for parameter in &params.params {
            let id = resolved.declared(parameter.name.span).unwrap();
            let argument = match resolved.parameter_kind(id).unwrap() {
                crate::resolve::ParameterKind::Type => TypeArgument::Type(Ty::Char),
                crate::resolve::ParameterKind::Value => value.clone(),
            };
            seeded.push((id, argument));
        }
    }
    let saved = checker.bind_arguments(Some(&seeded));
    checker.current_self_ty.replace(Some(Ty::Real));
    let types = checker.type_bindings.borrow().clone();
    let values = checker.value_bindings.borrow().clone();
    let unknown = Ty::Named(
        *owner,
        Some(
            arguments
                .iter()
                .map(|(id, argument)| {
                    (
                        *id,
                        match argument {
                            TypeArgument::Type(_) => TypeArgument::Type(Ty::Error),
                            TypeArgument::Value(_) => TypeArgument::Value(None),
                        },
                    )
                })
                .collect(),
        ),
    );
    for owner in [&short, &wide, &unknown, &short] {
        assert_eq!(
            checker.ast_ty_for_method(method.function.ret.as_ref().unwrap(), owner, method),
            *owner
        );
        assert_eq!(*checker.current_self_ty.borrow(), Some(Ty::Real));
        assert_eq!(*checker.type_bindings.borrow(), types);
        assert_eq!(*checker.value_bindings.borrow(), values);
    }
    checker.restore_arguments(saved);
}

#[test]
fn applied_self_arguments_keep_receiver_and_qualified_alias_contexts() {
    let source = "module model;
        struct Packet<N: integer> { pub value: integer }
        type Short = Packet<8>;
        impl<N: integer> Packet<N> {
            pub fn same(other: Self) {}
            pub static fn take(other: Self) {}
        }
        fn probe(short: Packet<8>, wide: Packet<16>, alias: Short) {
            short.same(short);
            short.same(alias);
            short.same(wide);
            Packet<8>::take(short);
            Packet<8>::take(wide);
            Short::take(alias);
            Short::take(wide);
            wide.same(wide);
            short.same(short);
        }";
    let sink = check_modules(&[(source, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 3, "{:?}", sink.diagnostics());
    for error in errors {
        assert_eq!(error.code, Some(codes::TYPE_MISMATCH), "{error:?}");
        assert!(error.message.contains("cannot pass"), "{error:?}");
        let span = error.primary.unwrap();
        assert_eq!(&source[span.start as usize..span.end as usize], "wide");
    }
}

#[test]
fn nested_self_results_keep_tuple_array_and_nominal_applications() {
    let source = "module model;
        struct Packet<N: integer> { pub value: integer }
        struct Wrapper<T> { pub value: T }
        impl<N: integer> Packet<N> {
            pub fn pair() -> (Self, Self) { return (self, self); }
            pub fn array() -> [Self; 2] { return [self, self]; }
            pub fn wrapped() -> Wrapper<Self> { return { .value = self }; }
        }
        fn probe(value: Packet<8>) {
            let good_pair: (Packet<8>, Packet<8>) = value.pair();
            let bad_pair: (Packet<16>, Packet<16>) = value.pair();
            let good_array: [Packet<8>; 2] = value.array();
            let bad_array: [Packet<16>; 2] = value.array();
            let good_wrapped: Wrapper<Packet<8>> = value.wrapped();
            let bad_wrapped: Wrapper<Packet<16>> = value.wrapped();
        }";
    let sink = check_modules(&[(source, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 3, "{:?}", sink.diagnostics());
    for name in ["bad_pair", "bad_array", "bad_wrapped"] {
        let start = source.find(&format!("let {name}:")).unwrap() as u32;
        let end = start + source[start as usize..].find('\n').unwrap() as u32;
        assert!(
            errors
                .iter()
                .any(|error| error.code == Some(codes::TYPE_MISMATCH)
                    && error
                        .primary
                        .is_some_and(|span| span.start >= start && span.end <= end)),
            "{name}: {errors:?}"
        );
    }
}

#[test]
fn signature_self_queries_restore_caller_bindings_and_arity_priority() {
    let source = "module model;
        struct Packet<N: integer> { pub value: integer }
        impl<N: integer> Packet<N> {
            pub fn pair() -> (Self, Self) { return (self, self); }
            pub fn same(other: Self) {}
        }
        fn owners(a: Packet<8>, b: Packet<16>) {}";
    let mut sink = DiagnosticSink::new();
    let mut modules = with_core(
        vec![crate::syntax::parse_module(FileId(0), source, &mut sink)],
        &mut sink,
    );
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    let owners = modules
        .iter()
        .flat_map(|module| &module.items)
        .find_map(|item| match item {
            Item::Fn(function) if function.name.text == "owners" => Some(function),
            _ => None,
        })
        .unwrap();
    let short = checker.ast_ty(owners.params[0].ty.as_ref().unwrap());
    let wide = checker.ast_ty(owners.params[1].ty.as_ref().unwrap());
    let key = (checker.method_head(&short), "pair".to_string());
    let pair = checker.methods[&key].function.ret.as_ref().unwrap();
    let Ty::Named(_, Some(arguments)) = &wide else {
        panic!("applied owner");
    };
    let saved = checker.bind_arguments(Some(arguments));
    checker.current_self_ty.replace(Some(Ty::Real));
    let types = checker.type_bindings.borrow().clone();
    let values = checker.value_bindings.borrow().clone();
    for owner in [&short, &wide, &short] {
        assert_eq!(
            checker.ast_ty_for_owner(pair, owner),
            Ty::Tuple(vec![owner.clone(), owner.clone()])
        );
        assert_eq!(*checker.current_self_ty.borrow(), Some(Ty::Real));
        assert_eq!(*checker.type_bindings.borrow(), types);
        assert_eq!(*checker.value_bindings.borrow(), values);
    }
    checker.restore_arguments(saved);
    let sink = check_modules(&[(
        "module arity;
         struct Packet<N: integer> { pub value: integer }
         impl<N: integer> Packet<N> { pub fn same(other: Self) {} }
         fn probe(value: Packet<8>) { value.same(); }",
        FileId(0),
    )]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", sink.diagnostics());
    assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
    assert!(errors[0].message.contains("takes 1 argument(s) but 0"));
}
