//! A bracketed generic argument is either an array value or an array type.
//!
//! `[integer; 2]`, `[T]` and `[[T; 2]; 3]` are types; `[1, 2]`, `[a, b]` and
//! `[K, 1]` are compile-time array values. The generic-argument lookahead used
//! to read every leading `[` as a type, so a value argument failed with a
//! cascade of unrelated syntax errors.

use siox::diag::{DiagnosticSink, Severity, SourceMap};

/// Parse `src`; return the AST's debug text and every error message.
fn parse(src: &str) -> (String, Vec<String>) {
    let mut sources = SourceMap::new();
    let file = sources.add("test.siox", src);
    let mut sink = DiagnosticSink::new();
    let module = siox::syntax::parse_module(file, src, &mut sink);
    let errors = sink
        .diagnostics()
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| format!("{}: {}", d.code.unwrap_or("-"), d.message))
        .collect();
    (format!("{module:?}"), errors)
}

fn in_impl(arg: &str) -> String {
    format!("module m; struct Value {{}} impl Contract<{arg}> for Value {{ fn inspect() {{}} }}")
}

const VALUES: [&str; 7] = [
    "[1, 2]",
    "[1, 2.5]",
    "[a, b]",
    "[K, 1]",
    "[1]",
    "[[1, 2], [3, 4]]",
    "[[a, b], [c, d]]",
];

const TYPES: [&str; 7] = [
    "[integer; 2]",
    "[T]",
    "[[T; 2]; 3]",
    "[[T]]",
    "[unsigned<8>; 4]",
    "[Pair<A, B>]",
    "[Logic; 7..0]",
];

#[test]
fn array_values_are_value_arguments() {
    for value in VALUES {
        for arg in [value.to_string(), format!("N = {value}")] {
            let (ast, errors) = parse(&in_impl(&arg));
            assert!(errors.is_empty(), "{arg}: {errors:?}");
            let named = arg.starts_with("N =");
            let shape = if named {
                "value: Array {"
            } else {
                "Positional(Array {"
            };
            assert!(ast.contains(shape), "{arg} is not a value: {ast}");
            assert!(!ast.contains("PositionalType") && !ast.contains("NamedType"));
        }
    }
}

#[test]
fn array_types_are_type_arguments() {
    for ty in TYPES {
        for arg in [ty.to_string(), format!("N = {ty}")] {
            let (ast, errors) = parse(&in_impl(&arg));
            assert!(errors.is_empty(), "{arg}: {errors:?}");
            let shape = if arg.starts_with("N =") {
                "NamedType {"
            } else {
                "PositionalType(Indexed {"
            };
            assert!(ast.contains(shape), "{arg} is not a type: {ast}");
        }
    }
}

#[test]
fn retired_array_suffix_inside_an_array_type_still_migrates() {
    let (_, errors) = parse(&in_impl("[Bit[4]; 2]"));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("E-P042"), "{errors:?}");
}

#[test]
fn a_non_type_element_stays_an_expression_for_later_stages() {
    // `1` is no element type: the argument stays an expression (the array
    // type expression of `[Bit; 4](din)`), and the parameter's kind rejects it
    // later instead of the parser cascading here.
    let (ast, errors) = parse(&in_impl("[1; 2]"));
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ast.contains("Positional(Index {"), "{ast}");
}
