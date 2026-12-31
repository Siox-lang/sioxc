//! Variants with data in a tuple pattern (`(Some(x), None)`) and beside `|`
//! (`A(x) | B(x)`): the first never matched or named an unknown value, the
//! second read `B`'s field for an `A` in hardware.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn printed(name: &str, source: &str) -> Vec<String> {
    let directory =
        std::env::temp_dir().join(format!("siox_tuple_variants_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join("m.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(directory.join("m")),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(directory.join("m")).output().unwrap();
    (String::from_utf8_lossy(&output.stdout).lines())
        .filter_map(|line| line.strip_prefix("> ").map(str::to_string))
        .collect()
}

const DECLARED: &str = "module m;
enum S { A(integer, Bit), B { v: integer, w: Option<integer> }, C(integer), D }
fn two(a: Option<integer>, b: Option<integer>) -> integer {
    return match (a, b) {
        (Some(x), Some(y)) => x + y,
        (Some(x), None) | (None, Some(x)) => x * 100,
        (None, None) => 0,
    };
}
fn deep(s: S, k: integer) -> integer {
    return match (s, k) {
        (S::A(3, b), 1) => if b == '1' { 10 } else { 20 },
        (S::A(x, _), 0..5) => x,
        (S::B { v, w: Some(z) }, _) => v * 10 + z,
        (S::B { .. }, _) => 77,
        (_, 9) => 9,
        _ => 0,
    };
}
fn either(s: S) -> integer { return match s { S::A(x, _) | S::C(x) => x, _ => 0 }; }
fn all(a: Option<integer>, b: Option<integer>, s: S) -> integer {
    return two(a, b) * 1000 + deep(s, 1) * 10 + either(s);
}
entity E { a: Option<integer> in, b: Option<integer> in, s: S in, y: integer out }
impl E { y = all(a, b, s); }
";

/// The same values in a test and in hardware.
#[test]
fn a_tuple_of_variants_matches_each_position() {
    let source = format!(
        "{DECLARED}#[test] entity T {{}}
impl T {{
    let a: Option<integer> = Some(1); let b: Option<integer> = Some(2); let s: S = S::A(3, '1'); let y: integer;
    let e: E = {{ .a = a, .b = b, .s = s, .y = y }};
    process {{
        await 1ns; print!(\"> {{}} {{}}\", y, all(a, b, s));
        a = None; s = S::A(4, '0'); await 1ns; print!(\"> {{}} {{}}\", y, all(a, b, s));
        b = None; s = S::B {{ .v = 4, .w = Some(2) }}; await 1ns; print!(\"> {{}} {{}}\", y, all(a, b, s));
        a = Some(7); s = S::B {{ .v = 4, .w = None }}; await 1ns; print!(\"> {{}} {{}}\", y, all(a, b, s));
        s = S::C(6); await 1ns; print!(\"> {{}} {{}}\", y, all(a, b, s));
    }}
}}
"
    );
    let expected = [3103, 200044, 420, 700770, 700006];
    let expected: Vec<String> = expected.iter().map(|n| format!("{n} {n}")).collect();
    assert_eq!(printed("both", &source), expected);
}

/// Each value of the tuple is computed once, in order; a tuple that is no
/// literal, and one inside a variant, match too.
#[test]
fn a_matched_tuple_is_evaluated_once() {
    let source = "module m;
fn g(a: integer) -> Option<integer> { print!(\"> g{}\", a); if a > 1 { return Some(a); } return None; }
fn p() -> (Option<integer>, Bit) { return (Some(4), '1'); }
#[test] entity T {}
impl T { process {
    match (g(1), g(2)) { (Some(_), _) => { print!(\"> no\"); } (None, Some(x)) => { print!(\"> {}\", x); } _ => {} }
    match p() { (Some(x), '1') => { print!(\"> {}\", x); } _ => {} }
    let t: ((Option<integer>, Bit), integer) = (p(), 2);
    match t { ((Some(x), '1'), 2) => { print!(\"> n{}\", x); } _ => {} }
    let o: Option<(Option<integer>, integer)> = Some((Some(5), 6));
    match o { Some((Some(x), y)) => { print!(\"> {} {}\", x, y); } _ => {} }
} }
";
    assert_eq!(printed("once", source), ["g1", "g2", "2", "4", "n4", "5 6"]);
}

/// `Some(7)` has its type from its value where nothing around it says one.
#[test]
fn a_constructor_with_no_type_around_it() {
    let source = "module m; use std::logic::*;
#[test] entity T {}
impl T { process {
    match Some(7) { Some(x) => { print!(\"> {}\", x); } None => {} }
    print!(\"> {:?}\", Some((1, Some('a'))));
} }
";
    assert_eq!(printed("open", source), ["7", "Some((1, Some('a')))"]);
}
