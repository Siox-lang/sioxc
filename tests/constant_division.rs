//! A constant that divides by zero is an error where it is written, for a
//! packed vector and a fixed-point number as for an `integer`: `const Q:
//! unsigned<8> = d(4, 0);` was 0. What a constant does not select is not
//! computed.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const DECLARED: &str = "module app;
use std::logic::*;
use std::fixed::*;
fn d(a: unsigned<8>, b: unsigned<8>) -> unsigned<8> { return a / b; }
fn m(a: signed<8>, b: signed<8>) -> signed<8> { return a % b; }
fn i(a: integer, b: integer) -> integer { return a / b; }
fn small(k: integer) -> integer { if k > 3 { error!(\"too large\"); } return k; }
const A: unsigned<8> = 200; const Z: unsigned<8> = 0;
const S: signed<8> = -100; const H: signed<8> = -128; const N: integer = 0;
const F: ufixed<8, 4> = ufixed<8, 4>(3.5); const FZ: ufixed<8, 4> = ufixed<8, 4>(0.0);
struct W(unsigned<8>);
impl Add<W, W> for W { fn add(rhs: W) -> W { return self + rhs + 100; } }
impl Div<W, W> for W { fn div(rhs: W) -> W { if unsigned<8>(rhs) == 0 { error!(\"no W\"); } return self / rhs; } }
const W1: W = W(1);
entity Leaf { val: Bit out }
impl Leaf { val = '1'; }
";

/// Compile `source` in a folder of its own and run it.
fn run(name: &str, source: &str) -> Result<(bool, String), String> {
    let dir = std::env::temp_dir().join(format!("siox_constdiv_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("tests");
    let source = format!("{DECLARED}{source}");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("app.siox"), source),
            Emit::TestExecutable,
        )
        .with_tests(true)
        .with_output(&binary),
    );
    if !compilation.succeeded() {
        let diagnostics = compilation.render_diagnostics();
        return Err(format!("{diagnostics}{:?}", compilation.failure));
    }
    let output = std::process::Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = [output.stdout, output.stderr].concat();
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    ))
}

const EMPTY: &str = "#[test] entity T {} impl T { process { print!(\"ran\"); } }";

#[test]
fn a_constant_that_divides_by_zero_is_an_error() {
    let computed = "of `Q` could not be computed when the design is built: division by zero";
    let written = "division by a constant zero";
    for (name, constant, error) in [
        ("literal", "const Q: unsigned<8> = A / 0;", written),
        (
            "constructed",
            "const Q: unsigned<8> = A % unsigned<8>(0);",
            written,
        ),
        ("named", "const Q: unsigned<8> = A / Z;", written),
        ("wrapped", "const Q: signed<8> = S % (H + H);", written),
        ("called", "const Q: unsigned<8> = d(4, 0);", computed),
        ("remainder", "const Q: signed<8> = m(4, 0);", computed),
        ("integer", "const Q: integer = i(4, 0);", computed),
        (
            "element",
            "const Q: [unsigned<8>; 2] = [1, d(4, 0)];",
            computed,
        ),
        ("fixed", "const Q: ufixed<8, 4> = F / FZ;", written),
        (
            "signed_fixed",
            "const Q: sfixed<8, 4> = sfixed<8, 4>(3.5) / sfixed<8, 4>(0);",
            written,
        ),
    ] {
        let source = format!("{constant} const R: integer = 1; {EMPTY}");
        let text = run(name, &source).unwrap_err();
        assert!(text.contains(error), "{name}: {text}");
        // Where the constant is written, once, and not again for its users.
        assert!(text.contains("app.siox:"), "{name}: {text}");
        assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
    }
    let nested = format!("const Q: unsigned<8> = d(4, 0); const R: unsigned<8> = Q + 1; {EMPTY}");
    let text = run("nested", &nested).unwrap_err();
    assert_eq!(text.matches("error[").count(), 1, "{text}");
}

#[test]
fn what_the_design_is_built_from_cannot_divide_by_zero() {
    let top = |parameters: &str, applied: &str, body: &str| {
        format!(
            "entity Top{parameters} {{ u: Bit out }} impl{parameters} Top{applied} {{ {body} }}
#[test] entity T {{}} impl T {{ let u: Bit; let t: Top{} = {{ .u = u }}; process {{ print!(\"ran\"); }} }}",
            if parameters.is_empty() { "" } else { "<0>" }
        )
    };
    let leaf = "let c: Leaf = {}; u = c.val;";
    let test = |body: &str| format!("#[test] entity T {{}} impl T {{ process {{ {body} }} }}");
    for (name, source) in [
        (
            "generate",
            top(
                "",
                "",
                &format!("if d(4, 0) == 0 {{ {leaf} }} else {{ u = '0'; }}"),
            ),
        ),
        (
            "parameter",
            top(
                "<K: integer>",
                "<K>",
                &format!("if i(4, K) == 0 {{ {leaf} }} else {{ u = '0'; }}"),
            ),
        ),
        ("bound", top("", "", "for k in 0..i(4, 0) { u = '0'; }")),
        (
            "initial",
            top("", "", "let r: unsigned<8> = d(4, 0); u = r[0];"),
        ),
        (
            "width",
            test("let v: [integer; i(4, 0)]; print!(\"{}\", v::length);"),
        ),
        (
            "argument",
            test("let v: ufixed<i(4, 0), 0>; print!(\"{}\", v::length);"),
        ),
    ] {
        let text = run(name, &source).unwrap_err();
        assert!(
            text.contains("divides by zero") || text.contains("division by zero"),
            "{name}: {text}"
        );
    }
}

/// A check that fails in a constant says what it says.
#[test]
fn a_failed_check_gives_its_message() {
    let source = "#[test] entity T {} impl T { process { let v: [integer; small(7)]; print!(\"{}\", v::length); } }";
    let text = run("check", source).unwrap_err();
    assert!(text.contains("this stops: too large"), "{text}");
}

#[test]
fn what_is_not_selected_is_not_computed() {
    let (passed, text) = run(
        "unselected",
        "const Q: unsigned<8> = if Z == 0 { 5 } else { A / Z };
const P: integer = if N == 0 { 6 } else { 4 / N };
const O: Bool = Z != 0 and A / Z > 1;
const M: integer = match N { 0 => 7, _ => 4 / N };
#[test] entity T {} impl T { process {
    let a: unsigned<8> = 9;
    print!(\"{} {} {} {}\", Q, P, O, M);
    if Z != 0 { print!(\"{}\", a / Z); }
    print!(\"{}\", if Z == 0 { a } else { a / Z });
    print!(\"{} {}\", small(2), [1, 2, 3][small(1)]);
} }",
    )
    .unwrap();
    assert!(passed, "{text}");
    for line in ["5 6 false 7", "9", "2 2"] {
        assert!(text.lines().any(|l| l == line), "{line}: {text}");
    }
}

/// A newtype's own operator is what its constants are computed with too, not
/// that of the word in it.
#[test]
fn a_newtypes_own_operator_computes_its_constants() {
    let (passed, text) = run(
        "newtype",
        "const Q: W = W1 + W1; const R: W = W(1) + W(2);
#[test] entity T {} impl T { process {
    print!(\"{} {} {}\", unsigned<8>(Q), unsigned<8>(R), unsigned<8>(W(1) + W(2)));
} }",
    )
    .unwrap();
    assert!(passed && text.contains("102 103 103"), "{text}");
    let (passed, text) = run(
        "newtype_stops",
        "const Q: W = W(4) / W(0);
#[test] entity T {} impl T { process { print!(\"after {}\", unsigned<8>(Q)); } }",
    )
    .unwrap();
    assert!(
        !passed && text.contains("no W") && !text.contains("after"),
        "{text}"
    );
}
