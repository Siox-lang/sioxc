//! Trait implementations must implement the selected source signature.

use super::*;

#[test]
fn duplicate_impls_use_original_owners_and_canonical_argument_bindings() {
    let source = "module model;
        trait Rule<A, N: integer> {}
        struct Value {}
        type Alias = Value;
        const COUNT: integer = 2;
        impl Rule<A = integer, N = COUNT> for Value {}
        impl Rule<integer, 2> for Alias {}";
    let sink = check_modules(&[(source, FileId(0))]);
    let duplicates: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == Some(codes::DUPLICATE_ITEM)
                && diagnostic.message.contains("duplicate implementation")
        })
        .collect();
    assert_eq!(duplicates.len(), 1, "{:?}", sink.diagnostics());

    let different = source.replace("Rule<integer, 2> for Alias", "Rule<integer, 3> for Alias");
    let sink = check_modules(&[(&different, FileId(0))]);
    assert!(
        !sink
            .diagnostics()
            .iter()
            .any(|diagnostic| { diagnostic.message.contains("duplicate implementation") }),
        "{:?}",
        sink.diagnostics()
    );
}

fn assert_errors(sink: &DiagnosticSink, expected: usize) {
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), expected, "{errors:?}");
    assert!(errors.iter().all(|d| d.code == Some(codes::TYPE_MISMATCH)));
}

#[test]
fn generic_trait_membership_uses_the_declared_view_and_backing_owner() {
    let shared = "module devices;
        pub trait Ready {}
        struct Stream { data: integer }
        struct Queue { data: integer }";
    let stream = "view Source for Stream { data in }";
    let queue = "view Source for Queue { data in }";
    for (first, second) in [(stream, queue), (queue, stream)] {
        for (receiver, errors) in [("Stream Source", 0), ("Queue Source", 1)] {
            let source = format!(
                "{shared}
            {first}
            {second}
            impl Ready for Stream Source {{}}
            fn probe<T: Ready>(value: T) -> integer {{ return 1; }}
            entity Consumer {{ endpoint: {receiver}, result: integer out }}
            impl Consumer {{ result = probe(endpoint); }}"
            );
            let sink = check_modules(&[(&source, FileId(0))]);
            assert_eq!(
                sink.error_count(),
                errors,
                "{receiver}: {:?}",
                sink.diagnostics()
            );
            if errors != 0 {
                assert!(sink
                    .diagnostics()
                    .iter()
                    .any(|diagnostic| diagnostic.code == Some(codes::TYPE_MISMATCH)
                        && diagnostic.message.contains("Ready")));
            }
        }
    }
}

#[test]
fn trait_methods_must_match_concrete_parameter_and_return_types() {
    for (requirement, implementation, expected) in [
        (
            "fn apply(value: integer) -> integer;",
            "fn apply(value: integer) -> integer { return value; }",
            0,
        ),
        (
            "fn apply(value: integer) -> integer;",
            "fn apply(value: real) -> integer { return 1; }",
            1,
        ),
        (
            "fn apply(value: integer) -> integer;",
            "fn apply(value: integer) -> real { return 1.0; }",
            1,
        ),
        (
            "fn apply(value: integer) -> integer;",
            "fn apply(value: integer) {}",
            1,
        ),
        (
            "fn apply(value: integer);",
            "fn apply(value: integer) -> integer { return value; }",
            1,
        ),
    ] {
        let source = format!(
            "module model; trait Contract {{ {requirement} }}
             struct Value(integer); impl Contract for Value {{ {implementation} }}"
        );
        let sink = check_modules(&[(&source, FileId(0))]);
        let errors: Vec<_> = sink
            .diagnostics()
            .iter()
            .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
            .collect();
        assert_eq!(errors.len(), expected, "{implementation}: {errors:?}");
        assert!(errors.iter().all(|d| d.code == Some(codes::TYPE_MISMATCH)));
    }
}

#[test]
fn malformed_trait_arguments_do_not_silently_disable_contract_checks() {
    for application in [
        "Contract<integer, real>",
        "Contract",
        "Contract<Missing = integer>",
        "Contract<1>",
    ] {
        let source = format!(
            "module model; trait Contract<T> {{ fn inspect(); }}
             struct Value {{}} impl {application} for Value {{ fn inspect() {{}} }}"
        );
        let sink = check_modules(&[(&source, FileId(0))]);
        assert_eq!(
            sink.error_count(),
            1,
            "{application}: {:?}",
            sink.diagnostics()
        );
        assert_errors(&sink, 1);
    }
}

#[test]
fn trait_value_arguments_must_match_their_declared_types() {
    for (argument, expected) in [("3", 0), ("1.5", 1), ("\"three\"", 1), ("(1.5 + 2.0)", 1)] {
        let source = format!(
            "module model; trait Contract<N: integer> {{ fn inspect(); }}
             struct Value {{}} impl Contract<{argument}> for Value {{ fn inspect() {{}} }}"
        );
        let sink = check_modules(&[(&source, FileId(0))]);
        assert_eq!(
            sink.error_count(),
            expected,
            "{argument}: {:?}",
            sink.diagnostics()
        );
        assert_errors(&sink, expected);
    }
}

#[test]
fn dependent_trait_value_bounds_use_the_prepared_type_arguments() {
    for (ty, value, expected) in [
        ("Number", "3", 0),
        ("Number", "1.5", 1),
        ("real", "3", 0),
        ("Number", "(integer(1.5))", 0),
    ] {
        let source = format!(
            "module model; type Number = integer;
             trait Contract<T, V: T> {{ fn inspect(); }}
             struct Value {{}}
             impl Contract<V = {value}, T = {ty}> for Value {{ fn inspect() {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn trait_value_types_follow_forwarded_binder_annotations() {
    for (bound, expected) in [("integer", 0), ("real", 1)] {
        let source = format!(
            "module model; trait Contract<N: integer> {{ fn inspect(); }}
             struct Value {{}}
             impl<Renamed: {bound}> Contract<Renamed> for Value {{ fn inspect() {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
    let source = "module model; trait Contract<T, N: T> { fn inspect(); }
        struct Value {} impl<T, N: T> Contract<T, N> for Value { fn inspect() {} }";
    assert_errors(&check_modules(&[(source, FileId(0))]), 0);
}

#[test]
fn trait_value_types_use_const_and_function_source_contracts() {
    for (bound, expected) in [("integer", 1), ("real", 0)] {
        for value in ["NUMBER", "(number())"] {
            let source = format!(
                "module model; const NUMBER: real = 1.5;
                 fn number() -> real {{ return NUMBER; }}
                 trait Contract<N: {bound}> {{ fn inspect(); }}
                 struct Value {{}} impl Contract<{value}> for Value {{ fn inspect() {{}} }}"
            );
            assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
        }
    }
}

#[test]
fn trait_value_literals_keep_existing_assignment_context() {
    for (bound, value, expected) in [
        ("(integer, real)", "(1, 2)", 0),
        ("(integer, real)", "(1.5, 2)", 1),
        ("[integer; 2]", "[1, 2]", 0),
        ("[integer; 2]", "[1, 2.5]", 1),
        ("[Char; 3]", "\"yes\"", 0),
        ("[Char; 3]", "\"no\"", 1),
        ("Bit", "'1'", 0),
        ("Bit", "'z'", 1),
    ] {
        let source = format!(
            "module model; enum Bit {{ '0', '1' }}
             trait Contract<N: {bound}> {{ fn inspect(); }}
             struct Value {{}} impl Contract<{value}> for Value {{ fn inspect() {{}} }}"
        );
        let sink = check_modules(&[(&source, FileId(0))]);
        assert_eq!(
            sink.error_count(),
            expected,
            "{bound}, {value}: {:?}",
            sink.diagnostics()
        );
        assert_errors(&sink, expected);
    }
}

#[test]
fn trait_value_arguments_keep_known_integer_ranges() {
    for (value, expected) in [(3, 0), (4, 1)] {
        let source = format!(
            "module model; trait Contract<N: integer<0..3>> {{ fn inspect(); }}
             struct Value {{}} impl Contract<{value}> for Value {{ fn inspect() {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn bad_trait_value_types_do_not_cascade_into_method_results() {
    let source = "module model;
        trait Contract<N: integer> { fn inspect() -> integer; }
        struct Value {} impl Contract<1.5> for Value {
            fn inspect() -> real { return 1.0; }
        }";
    let sink = check_modules(&[(source, FileId(0))]);
    assert_errors(&sink, 1);
    assert!(sink
        .diagnostics()
        .iter()
        .any(|d| d.message.contains("value argument for `N`")));
}

#[test]
fn nested_char_array_bounds_work_without_core() {
    for (bound, value) in [
        ("[Char; 3]", "\"yes\""),
        ("([Char; 3], integer)", "(\"yes\", 3)"),
    ] {
        let source = format!(
            "module model; trait Contract<V: {bound}> {{ fn inspect(); }}
             struct Value {{}} impl Contract<{value}> for Value {{ fn inspect() {{}} }}"
        );
        let mut sink = DiagnosticSink::new();
        let mut modules = vec![crate::syntax::parse_module(FileId(0), &source, &mut sink)];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        check(&modules, &resolved, &mut sink);
        assert_errors(&sink, 0);
    }
}

#[test]
fn trait_value_types_and_labels_preserve_module_identity() {
    let left = "module left; pub enum Mode { On } pub type Bound = Mode;
        pub trait Contract<M: Bound> { fn inspect(); }";
    let right = "module right; pub enum Mode { On } pub const CHOICE: Mode = Mode::On;";
    for (value, expected) in [("left::Mode::On", 0), ("right::CHOICE", 1)] {
        let user = format!(
            "module user; use C = left::Contract; type Bound = integer;
             struct Value {{}} impl C<{value}> for Value {{ fn inspect() {{}} }}"
        );
        for sources in [
            [
                (left, FileId(0)),
                (right, FileId(1)),
                (user.as_str(), FileId(2)),
            ],
            [
                (user.as_str(), FileId(2)),
                (right, FileId(1)),
                (left, FileId(0)),
            ],
        ] {
            let sink = check_modules(&sources);
            assert_errors(&sink, expected);
            if expected != 0 {
                let error = sink
                    .diagnostics()
                    .iter()
                    .find(|d| d.severity == crate::diag::Severity::Error)
                    .unwrap();
                assert_eq!(error.primary.unwrap().file, FileId(2));
                assert_eq!(error.labels[0].span.file, FileId(0));
            }
        }
    }
}

#[test]
fn trait_arguments_validate_duplicate_names_and_type_value_kinds() {
    for application in [
        "Contract<A = integer, A = real, N = 3>",
        "Contract<integer, real, integer>",
        "Contract<1, real, 3>",
        "Contract<integer, real, Self>",
    ] {
        let source = format!(
            "module model; trait Contract<A, B, N: integer> {{ fn inspect(); }}
             struct Value {{}} impl {application} for Value {{ fn inspect() {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), 1);
    }
}

#[test]
fn trait_argument_kinds_follow_explicit_parameter_ids() {
    for (binder, application, expected) in [
        ("<T, N: integer>", "Contract<T, N>", 0),
        (
            "<Element, Width: integer>",
            "Contract<N = Width, T = Element>",
            0,
        ),
        ("<N: integer>", "Contract<N, 3>", 1),
        ("<N: integer>", "Contract<(N, integer), 3>", 1),
        ("<N: integer>", "Contract<[N; 2], 3>", 1),
        ("<T>", "Contract<integer, T>", 1),
        ("", "Contract<Self, 3>", 0),
    ] {
        let source = format!(
            "module model; trait Contract<T, N: integer> {{ fn inspect(); }}
             struct Value {{}} impl{binder} {application} for Value {{ fn inspect() {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn trait_arguments_accept_aliases_constants_and_enum_values() {
    let source = "module model;
        enum Mode { fast, slow }
        const WIDTH: integer = 3;
        type Row<T, N: integer> = [T; N];
        trait Contract<T, N: integer, M: Mode> { fn inspect(); }
        struct Value {}
        impl Contract<M = Mode::fast, T = Row<integer, 3>, N = WIDTH> for Value {
            fn inspect() {}
        }";
    assert_errors(&check_modules(&[(source, FileId(0))]), 0);
}

#[test]
fn tuple_value_parameter_bounds_keep_their_existing_argument_kind() {
    let source = "module model;
        trait Contract<Pair: (integer, integer)> { fn inspect(); }
        struct Value {}
        impl Contract<(1, 2)> for Value { fn inspect() {} }";
    assert_errors(&check_modules(&[(source, FileId(0))]), 0);
}

#[test]
fn invalid_trait_arguments_do_not_cascade_into_method_contract_errors() {
    let source = "module model;
        trait Contract<T> { fn inspect(value: T) -> integer; }
        struct Value {}
        impl Contract<integer, real> for Value { fn inspect() {} }";
    assert_errors(&check_modules(&[(source, FileId(0))]), 1);
}

#[test]
fn unresolved_trait_parameter_bounds_do_not_invent_value_kind_errors() {
    let source = "module model;
        trait Contract<T: Missing> { fn inspect(); }
        struct Value {}
        impl Contract<integer> for Value { fn inspect() {} }";
    let sink = check_modules(&[(source, FileId(0))]);
    assert!(sink
        .diagnostics()
        .iter()
        .any(|d| d.code == Some(codes::UNKNOWN_NAME)));
    assert!(!sink
        .diagnostics()
        .iter()
        .any(|d| d.message.contains("requires a value argument")));
}

#[test]
fn trait_argument_diagnostics_keep_definition_and_use_site_identity() {
    let left = "module left; pub trait Contract<T> { fn inspect(); }";
    let right = "module right; pub trait Contract<T: integer> { fn inspect(); }";
    let user = "module user; use Types = left::Contract; use Values = right::Contract;
        struct A {} struct B {}
        impl Types<integer> for A { fn inspect() {} }
        impl Values<real> for B { fn inspect() {} }";
    for sources in [
        [(left, FileId(0)), (right, FileId(1)), (user, FileId(2))],
        [(user, FileId(2)), (right, FileId(1)), (left, FileId(0))],
    ] {
        let sink = check_modules(&sources);
        assert_errors(&sink, 1);
        let error = sink
            .diagnostics()
            .iter()
            .find(|d| d.severity == crate::diag::Severity::Error)
            .unwrap();
        assert_eq!(error.primary.unwrap().file, FileId(2));
        assert_eq!(error.labels[0].span.file, FileId(1));
        assert!(error.message.contains("requires a value argument"));
    }
}

#[test]
fn invalid_method_shapes_do_not_cascade_into_signature_type_errors() {
    for method in [
        "static fn apply(value: real) -> real { return value; }",
        "fn apply(value: real, extra: integer) -> real { return value; }",
    ] {
        let source = format!(
            "module model; trait Contract {{ fn apply(value: integer) -> integer; }}
             struct Value {{}} impl Contract for Value {{ {method} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), 1);
    }
}

#[test]
fn trait_arguments_and_aliases_are_substituted_by_parameter_identity() {
    for (input, output, body, expected) in [
        ("integer", "real", "1.0", 0),
        ("real", "real", "1.0", 1),
        ("integer", "integer", "1", 1),
    ] {
        let source = format!(
            "module model; trait Contract<Input, Output> {{
                 fn apply(value: Input) -> Output;
             }}
             type In = integer; type Out = real; struct Value(integer);
             impl Contract<Output = Out, Input = In> for Value {{
                 fn apply(value: {input}) -> {output} {{ return {body}; }}
             }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn trait_value_arguments_normalize_aliases_and_known_array_widths() {
    for (width, expected) in [(3, 0), (5, 2)] {
        let source = format!(
            "module model; trait Contract<T, N: integer> {{
                 fn apply(value: [T; N]) -> [T; N];
             }}
             type Row<T, N: integer> = [T; N]; struct Value(integer);
             impl Contract<N = 3, T = integer> for Value {{
                 fn apply(value: Row<integer, {width}>) -> Row<integer, {width}> {{
                     return value;
                 }}
             }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn trait_self_types_are_rebound_inside_arrays_and_results() {
    for (element, expected) in [("Value", 0), ("Other", 1)] {
        let source = format!(
            "module model; trait Contract {{
                 fn apply(values: [Self; 2]) -> Self;
             }}
             struct Value {{}} struct Other {{}}
             impl Contract for Value {{
                 fn apply(values: [{element}; 2]) -> Value {{ return self; }}
             }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn trait_signatures_keep_equal_module_leaves_and_import_renames_separate() {
    let left = "module left; pub type Datum = integer;
        pub trait Contract { fn apply(value: Datum); }";
    let right = "module right; pub type Datum = real;
        pub trait Contract { fn apply(value: Datum); }";
    for (argument, expected) in [("integer", 0), ("real", 1)] {
        let user = format!(
            "module user; use L = left::Contract; use R = right::Contract;
             type Datum = real; struct A {{}} struct B {{}}
             impl L for A {{ fn apply(value: {argument}) {{}} }}
             impl R for B {{ fn apply(value: Datum) {{}} }}"
        );
        for sources in [
            [
                (left, FileId(0)),
                (right, FileId(1)),
                (user.as_str(), FileId(2)),
            ],
            [
                (user.as_str(), FileId(2)),
                (right, FileId(1)),
                (left, FileId(0)),
            ],
        ] {
            let sink = check_modules(&sources);
            assert_errors(&sink, expected);
            if expected != 0 {
                let error = sink
                    .diagnostics()
                    .iter()
                    .find(|d| d.severity == crate::diag::Severity::Error)
                    .unwrap();
                assert_eq!(error.primary.unwrap().file, FileId(2));
                assert_eq!(error.labels[0].span.file, FileId(0));
            }
        }
    }
}

#[test]
fn trait_signatures_do_not_use_assignment_coercions() {
    for (required, actual, expected) in [
        ("integer", "U<3>", 1),
        ("U<3>", "S<3>", 1),
        ("U<3>", "U<4>", 1),
        ("U<3>", "U<6..4>", 0),
        ("(integer, U<3>)", "(real, U<3>)", 1),
    ] {
        let source = format!(
            "module model; enum Bit {{ '0', '1' }} #[vector] struct U([Bit]); #[vector] struct S([Bit]);
             struct Value {{}}
             trait Contract {{ fn apply(value: {required}); }}
             impl Contract for Value {{ fn apply(value: {actual}) {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}

#[test]
fn trait_signatures_leave_unbound_widths_unknown() {
    let source = "module model; trait Contract<N: integer> {
        fn apply(value: [integer; N]) -> [integer; N];
    }
    struct Value {}
    impl<N: integer> Contract<N> for Value {
        fn apply(value: [integer; N]) -> [integer; N] { return value; }
    }";
    assert_errors(&check_modules(&[(source, FileId(0))]), 0);
}

#[test]
fn source_from_contract_names_the_source_and_target_types() {
    for (input, expected) in [("real", 0), ("integer", 1)] {
        let user = format!(
            "module model; struct Value(integer);
             impl core::convert::From<real> for Value {{
                 static fn from(value: {input}) -> Value {{ return Value(1); }}
             }}"
        );
        assert_errors(
            &check_modules(&[
                (include_str!("../../../core/convert.siox"), FileId(0)),
                (&user, FileId(1)),
            ]),
            expected,
        );
    }
}

#[test]
fn trait_self_arguments_keep_their_impl_owner_identity() {
    for (input, expected) in [("Value", 0), ("Other", 1)] {
        let source = format!(
            "module model; trait Contract<T> {{ fn apply(value: T); }}
             struct Value {{}} struct Other {{}}
             impl Contract<Self> for Value {{ fn apply(value: {input}) {{}} }}"
        );
        assert_errors(&check_modules(&[(&source, FileId(0))]), expected);
    }
}
