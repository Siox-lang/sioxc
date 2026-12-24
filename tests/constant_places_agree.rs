//! One value is constant or not wherever a constant is read: a width, a range's
//! bound, a generic argument, a generate `if` and `for`, a pattern's bound, a
//! signal's initial value and a declared constant (compiler-foundations
//! section 3).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const DECLARATIONS: &str = "module m;
use std::bits::unsigned;
const W: integer = 3;
const BIG: integer = 9223372036854775807;
fn deep(n: integer) -> integer { if n <= 0 { return 0; } return 1 + deep(n - 1); }
struct Holder<K: integer> { pub v: [integer; K] }
entity Leaf<K: integer> { o: integer out }
impl<K: integer> Leaf<K> { o = K; }
";

/// Each place that reads a constant, with `@` for the expression.
const PLACES: [(&str, &str); 11] = [
    (
        "constant",
        "const C: integer = @; entity Top {} impl Top {}",
    ),
    ("length", "entity Top { a: [Bit; (@)] in } impl Top {}"),
    ("width", "entity Top { a: unsigned<(@)> in } impl Top {}"),
    ("range", "entity Top { a: [Bit; 0..(@)] in } impl Top {}"),
    (
        "alias",
        "type Word = unsigned<(@)>; entity Top { a: Word in } impl Top {}",
    ),
    ("argument", "entity Top { a: Holder<(@)> in } impl Top {}"),
    (
        "parameter",
        "entity Top { o: integer out } impl Top { let u: Leaf<(@)> = { .o = o }; }",
    ),
    (
        "initial value",
        "entity Top { o: integer out } impl Top { let k: integer = @; o = k; }",
    ),
    (
        "condition",
        "entity Top { o: integer out } impl Top { if (@) == 4 { o = 4; } else { o = 5; } }",
    ),
    (
        "loop",
        "entity Top { o: [integer; 0..4] out } impl Top { for i in 0..(@) { o[i] = i; } }",
    ),
    (
        "pattern",
        "entity Top { x: integer in, o: integer out }
         impl Top { o = match x { 1..(@) => 1, _ => 0 }; }",
    ),
];

/// The error codes each place gives for `expression`.
fn codes(expression: &str) -> Vec<(&'static str, Vec<String>)> {
    PLACES
        .iter()
        .map(|(place, source)| {
            let source = format!("{DECLARATIONS}{}", source.replace('@', expression));
            let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
                CompileRequest::new(SourceInput::memory("m.siox", source), Emit::Ir),
            );
            let mut codes: Vec<String> = compilation
                .diagnostics
                .diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.severity == siox::diag::Severity::Error)
                .map(|diagnostic| diagnostic.code.unwrap_or("none").to_string())
                .collect();
            codes.dedup();
            if codes.is_empty() && !compilation.succeeded() {
                codes.push("failed without a code".into());
            }
            (*place, codes)
        })
        .collect()
}

#[test]
fn a_constant_is_one_in_every_place() {
    for expression in [
        "3 + 1",
        "if W == 3 { 4 } else { 5 }",
        "match W { 3 => 4, _ => 5 }",
        "deep(4)",
        "1 << 2",
    ] {
        for (place, codes) in codes(expression) {
            assert!(codes.is_empty(), "`{expression}` as a {place}: {codes:?}");
        }
    }
}

#[test]
fn what_leaves_the_integer_is_not_constant_anywhere() {
    for expression in ["BIG + 1 - BIG + 3", "deep(1000000)"] {
        for (place, codes) in codes(expression) {
            // A pattern's bound may be a value of the running design.
            if place == "pattern" && expression.starts_with("deep") {
                continue;
            }
            assert_eq!(codes, ["E-P021"], "`{expression}` as a {place}");
        }
    }
}

/// A shift by the whole word has no value either; where a size is read, that
/// it is no size is said first.
#[test]
fn a_shift_out_of_the_integer_is_refused_everywhere() {
    for (place, codes) in codes("1 << 64") {
        let expected = match place {
            "length" | "width" | "range" | "alias" | "argument" => "E-P003",
            _ => "E-P021",
        };
        assert_eq!(codes, [expected], "as a {place}");
    }
}

/// A signal is known only when the design runs.
#[test]
fn a_type_does_not_depend_on_a_signal() {
    for declaration in [
        "let a: [Bit; (s)];",
        "let a: unsigned<(s + 1)>;",
        "let a: integer<0..(s)>;",
        "let a: Holder<(s)>;",
    ] {
        let source =
            format!("{DECLARATIONS}entity Top {{ s: integer in }} impl Top {{ {declaration} }}");
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(SourceInput::memory("m.siox", source), Emit::Ir),
        );
        let rendered = compilation.render_diagnostics();
        assert!(
            rendered.contains("E-P021") && rendered.contains("known only when the design runs"),
            "{declaration}: {rendered}"
        );
    }
}

/// A named constant is the number it stands for in a check of a range or an
/// index, as a literal is.
#[test]
fn a_range_error_does_not_depend_on_how_the_number_is_written() {
    for body in [
        "let x: integer<0..HI> = VAL;",
        "let x: integer<0..HI>; x = VAL;",
        "let a: [Bit; HI]; let b: Bit; b = a[VAL];",
        "let a: [Bit; 0..HI]; a[VAL] = '1';",
    ] {
        for (hi, value) in [("3", "9"), ("(W)", "9"), ("3", "NINE"), ("(W)", "NINE")] {
            let body = body.replace("HI", hi).replace("VAL", value);
            let source = format!(
                "{DECLARATIONS}const NINE: integer = 9; entity Top {{}} impl Top {{ {body} }}"
            );
            let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
                CompileRequest::new(SourceInput::memory("m.siox", source), Emit::Ir),
            );
            let rendered = compilation.render_diagnostics();
            assert!(
                rendered.contains("E-P003") && rendered.contains("9 is outside"),
                "{body}: {rendered}"
            );
        }
    }
}
