//! Applied nominal arguments are semantic identity, not presentation text.

use super::*;

#[test]
fn applied_literal_fields_keep_scalar_width_nested_and_inherited_contracts() {
    let source = "module model;
        struct Packet<T, N: integer> { pub item: T, pub values: [T; N] }
        struct Single<T> { pub item: T }
        struct Outer<T> { pub inner: Single<T> }
        struct Derived<U, M: integer>(Packet<U, M>);
        fn probe() {
            let good: Packet<integer, 2> = { .item = 1, .values = [1, 2] };
            let scalar: Packet<integer, 2> = { .item = 1.5, .values = [1, 2] };
            let shape: Packet<integer, 2> = { .item = 1, .values = [1, 2, 3] };
            let nested: Outer<integer> = { .inner = { .item = 1.5 } };
            let inherited: Derived<integer, 2> = { .item = 1.5, .values = [1, 2] };
            let after: Packet<real, 2> = { .item = 1.5, .values = [1.5, 2.5] };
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
            .all(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)
                && diagnostic.message.contains("cannot initialize")),
        "{errors:?}"
    );
    for name in ["scalar", "shape", "nested", "inherited"] {
        let start = source.find(&format!("let {name}:")).unwrap() as u32;
        let end = source[start as usize..].find(';').unwrap() as u32 + start;
        assert!(
            errors.iter().any(|diagnostic| diagnostic
                .primary
                .is_some_and(|span| span.start >= start && span.end <= end)),
            "{name}: {errors:?}"
        );
    }
}

#[test]
fn generic_literal_field_checks_do_not_leak_across_instantiations() {
    for calls in ["wrap(good); wrap(bad);", "wrap(bad); wrap(good);"] {
        let source = format!("module model;
            struct Holder<T> {{ pub item: T }}
            fn wrap<T>(value: T) -> Holder<integer> {{ return Holder<integer> {{ .item = value }}; }}
            fn probe(good: integer, bad: real) {{ {calls} }}");
        let sink = check_modules(&[(&source, FileId(0))]);
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
            .collect();
        assert_eq!(errors.len(), 1, "{calls}: {:?}", sink.diagnostics());
        assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
        assert!(
            errors[0].message.contains("integer") && errors[0].message.contains("real"),
            "{errors:?}"
        );
        let span = errors[0].primary.unwrap();
        assert_eq!(&source[span.start as usize..span.end as usize], "value");
    }
}

#[test]
fn literal_field_checks_keep_distinct_nodes_with_shared_source_spans() {
    let source = "module model;
        struct Holder<T> { pub item: T }
        fn good() -> Holder<integer> { return Holder<integer> { .item = 1 }; }
        fn bad() -> Holder<integer> { return Holder<integer> { .item = 1.5 }; }";
    let mut sink = DiagnosticSink::new();
    let mut module = crate::syntax::parse_module(FileId(0), source, &mut sink);
    let mut shared = None;
    let mut copies = 0;
    for item in &mut module.items {
        let Item::Fn(function) = item else {
            continue;
        };
        let Some(Stmt::Return {
            value: Some(Expr::Construct { span, .. }),
            ..
        }) = function
            .body
            .as_mut()
            .and_then(|body| body.stmts.first_mut())
        else {
            panic!("typed return");
        };
        *span = *shared.get_or_insert(*span);
        copies += 1;
    }
    assert_eq!(copies, 2);
    let mut modules = with_core(vec![module], &mut sink);
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    check(&modules, &resolved, &mut sink);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", sink.diagnostics());
    assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
    let span = errors[0].primary.unwrap();
    assert_eq!(&source[span.start as usize..span.end as usize], "1.5");
}

#[test]
fn invalid_layout_recovery_keeps_distinct_nodes_with_shared_source_spans() {
    let source = "module model;
        struct Packet<N: integer> { pub data: [integer; N] }
        fn invalid() -> Packet<1> { return Packet<0> {}; }
        fn mismatch() -> Packet<2> { return Packet<1> {}; }";
    let mut sink = DiagnosticSink::new();
    let mut module = crate::syntax::parse_module(FileId(0), source, &mut sink);
    let mut shared = None;
    let mut copies = 0;
    for item in &mut module.items {
        let Item::Fn(function) = item else {
            continue;
        };
        let Some(Stmt::Return {
            value:
                Some(Expr::Construct {
                    ty: Some(Type::Generic { span, .. }),
                    ..
                }),
            ..
        }) = function
            .body
            .as_mut()
            .and_then(|body| body.stmts.first_mut())
        else {
            panic!("typed return");
        };
        *span = *shared.get_or_insert(*span);
        copies += 1;
    }
    assert_eq!(copies, 2);
    let mut modules = with_core(vec![module], &mut sink);
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    check(&modules, &resolved, &mut sink);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    assert!(errors
        .iter()
        .all(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)));
    assert!(
        errors
            .iter()
            .any(|diagnostic| diagnostic.message.contains("width of 0")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|diagnostic| diagnostic.message
            == "cannot construct Packet<1> where Packet<2> is required"),
        "{errors:?}"
    );
}

#[test]
fn newtype_base_checks_resolved_heads_not_parameter_spelling() {
    let sources = [
        (
            "module known; pub struct T { pub value: integer }",
            FileId(0),
        ),
        (
            "module model;
          type Identity<X> = X;
          struct Packet<T> { pub item: T }
          struct Forward<U>(Packet<U>);
          struct Known<T>(known::T);
          struct Bad<T>(T);
          struct AliasedBad<U>(Identity<U>);",
            FileId(1),
        ),
    ];
    let sink = check_modules(&sources);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    for name in ["Bad", "AliasedBad"] {
        assert!(
            errors
                .iter()
                .any(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)
                    && diagnostic.message
                        == format!("newtype `{name}` derives from its own type parameter")),
            "{errors:?}"
        );
    }
}

#[test]
fn nested_nominal_parameters_infer_function_arguments_and_returns() {
    let text = "module model;
        struct Packet<T> { pub item: T }
        fn extract<U>(value: Packet<U>) -> U { return value.item; }
        fn probe(value: Packet<real>) {
            let valid: real = extract(value);
            let wrong: integer = extract(value);
        }";
    let sink = check_modules(&[(text, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{:?}", sink.diagnostics());
    assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
    assert!(errors[0].message.contains("real") && errors[0].message.contains("integer"));
    assert!(errors[0].primary.unwrap().start as usize >= text.find("let wrong").unwrap());
}

#[test]
fn nominal_value_arguments_keep_natural_real_and_enum_contracts() {
    let text = "module model;
        enum Mode { First = 3, Last = 7 }
        const FIRST: Mode = Mode::First;
        struct Choice<M: Mode> { pub item: integer }
        struct Count<N: natural> { pub item: integer }
        struct Scale<R: real> { pub item: integer }
        fn probe(a: Choice<Mode::First>, same: Choice<FIRST>, b: Choice<Mode::Last>,
                 count: Count<4>, other_count: Count<5>, scale: Scale<1.5>, other_scale: Scale<2.5>) {
            let valid: Choice<Mode::First> = same;
            let wrong_mode: Choice<Mode::First> = b;
            let wrong_count: Count<4> = other_count;
            let wrong_scale: Scale<1.5> = other_scale;
        }";
    let sink = check_modules(&[(text, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 3, "{:?}", sink.diagnostics());
    assert!(errors
        .iter()
        .all(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)));
    for spelling in ["b;", "other_count;", "other_scale;"] {
        let position = text.rfind(spelling).unwrap() as u32;
        assert!(
            errors.iter().any(|diagnostic| diagnostic
                .primary
                .is_some_and(|span| span.start <= position && position < span.end)),
            "{spelling}: {errors:?}"
        );
    }
}

#[test]
fn applied_fields_bind_type_value_and_inherited_base_arguments() {
    let text = "module model;
        struct Packet<T, N: integer> { pub payload: [T; N] }
        struct Derived<U, M: integer>(Packet<U, M>);
        fn probe(a: Packet<integer, 4>, b: Packet<real, 5>, inherited: Derived<integer, 3>) {
            let good: [integer; 4] = a.payload;
            let good_base: [integer; 3] = inherited.payload;
            let wrong_width: [integer; 5] = a.payload;
            let wrong_element: [integer; 5] = b.payload;
        }";
    let sink = check_modules(&[(text, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    for diagnostic in errors {
        assert_eq!(diagnostic.code, Some(codes::TYPE_MISMATCH));
        let span = diagnostic.primary.unwrap();
        assert!(
            span.start as usize >= text.find("let wrong_width").unwrap(),
            "{diagnostic:?}"
        );
    }
}

#[test]
fn nominal_arguments_distinguish_type_and_value_applications() {
    let text = "module model;
        struct Packet<T, N: integer> { pub payload: [T; N] }
        const WIDTH: integer = 4;
        type Alias = Packet<N = WIDTH, T = integer>;
        type Equal = Packet<integer, (2 + 2)>;
        fn require<T>(left: T, right: T) {}
        fn probe(a: Packet<integer, 4>, same: Alias, equal: Equal,
                 different_type: Packet<real, 4>, different_value: Packet<integer, 5>) {
            let valid: Packet<integer, 4> = same;
            require(a, equal);
            let wrong: Packet<integer, 4> = different_type;
            require(a, different_value);
        }";
    let sink = check_modules(&[(text, FileId(0))]);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    assert!(errors
        .iter()
        .all(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)));
    for spelling in ["different_type;", "different_value);"] {
        let position = text.rfind(spelling).unwrap() as u32;
        assert!(
            errors
                .iter()
                .any(|diagnostic| diagnostic.primary.is_some_and(|span| {
                    span.file == FileId(0) && span.start <= position && position < span.end
                })),
            "missing application mismatch at {spelling}: {errors:?}"
        );
    }
}

#[test]
fn applied_arguments_keep_constant_declaration_scope_across_aliases() {
    let mut sources = [
        (
            "module left;
          pub struct Packet<T, N: integer> { pub payload: [T; N] }
          const WIDTH: integer = 4;
          pub type Small = Packet<integer, WIDTH>;",
            FileId(0),
        ),
        (
            "module right;
          const WIDTH: integer = 5;
          pub type Large = left::Packet<T = integer, N = WIDTH>;",
            FileId(1),
        ),
        (
            "module client;
          const WIDTH: integer = 99;
          type Same = left::Packet<integer, 4>;
          fn probe(small: left::Small, same: Same, large: right::Large) {
              let valid: left::Small = same;
              let wrong: left::Small = large;
          }",
            FileId(2),
        ),
    ];
    for _ in 0..2 {
        let sink = check_modules(&sources);
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
            .collect();
        assert_eq!(errors.len(), 1, "{:?}", sink.diagnostics());
        assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
        let span = errors[0].primary.unwrap();
        assert_eq!(span.file, FileId(2));
        let client = sources
            .iter()
            .find(|(_, file)| *file == FileId(2))
            .unwrap()
            .0;
        assert_eq!(&client[span.start as usize..span.end as usize], "large");
        sources.reverse();
    }
}

#[test]
fn generic_body_fields_and_cache_keep_applied_nominal_arguments() {
    for bad_first in [false, true] {
        let calls = if bad_first {
            "inspect(bad); inspect(good); inspect(again);"
        } else {
            "inspect(good); inspect(bad); inspect(again);"
        };
        let text = format!(
            "module model;
            struct Packet<T> {{ pub item: T }}
            type Bad = Packet<real>;
            fn inspect<T>(value: T) -> integer {{ return value.item + 1; }}
            fn probe(good: Packet<integer>, bad: Packet<real>, again: Bad) {{ {calls} }}"
        );
        let sink = check_modules(&[(&text, FileId(0))]);
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
            .collect();
        assert_eq!(
            errors.len(),
            1,
            "bad_first={bad_first}: {:?}",
            sink.diagnostics()
        );
        assert_eq!(errors[0].code, Some(codes::TYPE_MISMATCH));
        assert!(
            errors[0].message.contains("integer") && errors[0].message.contains("real"),
            "{errors:?}"
        );
        let span = errors[0].primary.unwrap();
        assert!(span.start as usize >= text.find("return value.item").unwrap());
        assert!((span.end as usize) <= text.find("fn probe").unwrap());
    }
}
