//! `S(x)` of `struct S(signed<8>)` is what the written conversion to its base
//! is, `signed<8>(x)`: with an `x` of another type or width it took `x`'s
//! bits, so a `signed<4>` of -3 was 13 and `sfixed<8, 4>` under a newtype read
//! `1.5` as 0. A base with a range holds what the range does.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const DECLARED: &str = "module app;
use std::logic::*;
use std::fixed::*;
use std::float::*;
struct S(signed<8>); struct U(unsigned<8>); struct SS(S); struct FX(sfixed<8, 4>);
struct FL(float<32, 23>); struct G<N: integer>(signed<N>); struct R(integer<0..9>); struct RR(R);
const X: signed<4> = -3; const C: S = S(X); const CS: SS = SS(X); const CF: FX = FX(1.5);
";

fn run(name: &str, source: &str, debug: bool) -> (bool, String) {
    let folder = format!("siox_newtype_{name}_{debug}_{}", std::process::id());
    let dir = std::env::temp_dir().join(folder);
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
        .with_debug(debug)
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {}{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

#[test]
fn a_constructor_converts_as_its_base_does() {
    let pairs = [
        ("signed<8>(S(x))", "signed<8>(x)"),
        ("signed<8>(S(u))", "signed<8>(u)"),
        ("signed<8>(S(w))", "signed<8>(w)"),
        ("signed<8>(S(v))", "signed<8>(v)"),
        ("signed<8>(S(k))", "signed<8>(k)"),
        ("signed<8>(S(-5))", "signed<8>(-5)"),
        ("unsigned<8>(U(x))", "unsigned<8>(x)"),
        ("unsigned<8>(U(u))", "unsigned<8>(u)"),
        ("unsigned<8>(U(v))", "unsigned<8>(v)"),
        ("signed<8>(SS(x))", "signed<8>(x)"),
        ("signed<8>(SS(S(x)))", "signed<8>(x)"),
        ("signed<8>(G<8>(x))", "signed<8>(x)"),
        ("signed<12>(G<12>(x))", "signed<12>(x)"),
        ("real(sfixed<8, 4>(FX(1.5)))", "real(sfixed<8, 4>(1.5))"),
        ("real(sfixed<8, 4>(FX(-3)))", "real(sfixed<8, 4>(-3))"),
        ("real(sfixed<8, 4>(FX(f)))", "real(sfixed<8, 4>(f))"),
        ("real(sfixed<8, 4>(FX(g)))", "real(sfixed<8, 4>(g))"),
        ("real(float<32, 23>(FL(2.5)))", "2.5"),
        ("signed<8>(C)", "-3"),
        ("signed<8>(CS)", "-3"),
        ("real(sfixed<8, 4>(CF))", "1.5"),
    ];
    let prints: String = (pairs.iter())
        .map(|(new, base)| format!("print!(\"{new} is {{}} {{}}\", {new}, {base});\n"))
        .collect();
    let source = format!(
        "#[test] entity T {{}}
impl T {{ process {{
    let x: signed<4> = -3; let u: unsigned<4> = 13; let w: signed<12> = -300; let v: unsigned<12> = 300;
    let k: integer = 300; let f: sfixed<6, 2> = sfixed<6, 2>(-1.5); let g: ufixed<8, 4> = ufixed<8, 4>(2.25);
    {prints}
}} }}"
    );
    for debug in [false, true] {
        let (passed, text) = run("pairs", &source, debug);
        assert!(passed, "{text}");
        let lines: Vec<&str> = text.lines().filter(|line| line.contains(" is ")).collect();
        assert_eq!(lines.len(), pairs.len(), "{text}");
        for line in lines {
            let (_, values) = line.split_once(" is ").unwrap();
            let (new, base) = values.split_once(' ').unwrap();
            assert_eq!(new, base, "{line}");
        }
    }
    let (_, text) = run("sign", &source, false);
    assert!(text.contains("signed<8>(S(x)) is -3 -3\n"), "{text}");
}

#[test]
fn a_constructor_converts_in_hardware() {
    let (passed, text) = run(
        "hardware",
        "entity D { x: signed<4> in, f: sfixed<6, 2> in, s: signed<8> out, y: sfixed<8, 4> out, c: signed<8> out }
impl D {
    s = signed<8>(SS(x)); y = sfixed<8, 4>(FX(f)); c = signed<8>(CS);
}
#[test] entity T {}
impl T {
    let x: signed<4> = -3; let f: sfixed<6, 2> = sfixed<6, 2>(-1.5);
    let s: signed<8>; let y: sfixed<8, 4>; let c: signed<8>;
    let d: D = D { .x = x, .f = f, .s = s, .y = y, .c = c };
    process { await 1ns; print!(\"{} {} {}\", s, real(y), c); }
}",
        false,
    );
    assert!(passed && text.contains("\n-3 -1.5 -3\n"), "{text}");
}

#[test]
fn a_constructor_holds_its_bases_range() {
    for (name, constructed) in [("ranged", "R(k)"), ("nested", "RR(k)")] {
        let source = |k: i32| {
            format!(
                "#[test] entity T {{}}
impl T {{ process {{ let k: integer = {k}; let r: integer = integer({constructed}); print!(\"got {{}}\", r); }} }}"
            )
        };
        let (passed, text) = run(name, &source(9), false);
        assert!(passed && text.contains("\ngot 9\n"), "{text}");
        let (passed, text) = run(&format!("{name}_outside"), &source(12), false);
        assert!(
            !passed && text.contains("0..9") && !text.contains("\ngot "),
            "{text}"
        );
    }
}
