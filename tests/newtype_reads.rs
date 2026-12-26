//! A newtype's value read as something else is its base's value read so:
//! `integer(s)` of an `S` over `signed<8>` that holds -3 is -3, where it was the
//! word, 253. So is what it compares and prints as. A conversion or an equality
//! written for the newtype itself comes first.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const DECLARED: &str = "module app;
use std::logic::*;
use std::fixed::*;
use std::float::*;
enum Mode { Idle, Run, Halt }
#[derive(Eq, Ord)] struct S(signed<8>); #[derive(Ord)] struct SS(S); struct U(unsigned<8>); #[derive(Ord)] struct FX(sfixed<8, 4>); struct UX(ufixed<8, 4>);
struct FL(float<32, 23>); #[derive(Ord)] struct G<N: integer>(signed<N>); #[derive(Eq, Ord)] struct GX<W: integer, F: integer>(ufixed<W, F>);
#[derive(Eq, Ord)] struct DX(sfixed<8, 4>); #[derive(Eq, Ord)] struct DG<W: integer, F: integer>(sfixed<W, F>);
#[derive(Eq)] struct DF<E: integer, M: integer>(float<E, M>); #[derive(Shl)] struct W70(unsigned<70>);
struct I(integer); struct R(integer<-5..5>); struct NN(natural); struct RL(real); struct M(Mode);
struct Own(signed<8>);
impl From<Own> for integer { static fn from(value: Own) -> integer { return 1000; } }
impl Eq<Own> for Own { fn eq(rhs: Own) -> Bool { return true; } }
const CS: SS = SS(-3); const CI: integer = integer(CS); const CR: real = real(FX(-1.25));
";

fn run(name: &str, source: &str, debug: bool) -> (bool, String) {
    let folder = format!("siox_newtype_read_{name}_{debug}_{}", std::process::id());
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

const VALUES: &str = "
    let s: S = S(-3); let ss: SS = SS(-3); let u: U = U(200); let q: FX = FX(-1.25); let v: UX = UX(2.5);
    let f: FL = FL(-2.5); let g: G<8> = G<8>(-3); let x: GX<8, 4> = GX<8, 4>(2.5); let i: I = I(-3); let r: R = R(-3); let n: NN = NN(natural(7));
    let l: RL = RL(-2.5); let m: M = M(Mode::Run); let own: Own = Own(-3); let w: W70 = W70(5);
";

const READS: [(&str, &str); 50] = [
    ("integer(s)", "-3"),
    ("integer(ss)", "-3"),
    ("integer(g)", "-3"),
    ("integer(S(-3))", "-3"),
    ("integer(u)", "200"),
    ("natural(u)", "200"),
    ("integer(w)", "5"),
    ("real(s)", "-3"),
    ("real(q)", "-1.25"),
    ("real(v)", "2.5"),
    ("real(f)", "-2.5"),
    ("signed<12>(s)", "-3"),
    ("signed<12>(ss)", "-3"),
    ("signed<12>(g)", "-3"),
    ("signed<12>(u)", "200"),
    ("real(sfixed<12, 6>(q))", "-1.25"),
    ("real(sfixed<12, 4>(s))", "-3"),
    ("real(float<32, 23>(q))", "-1.25"),
    (
        "ufixed<8, 4>(q) == ufixed<8, 4>(sfixed<8, 4>(-1.25))",
        "true",
    ),
    (
        "signed<8>(FX(-1.25)) == signed<8>(sfixed<8, 4>(-1.25))",
        "true",
    ),
    ("integer(i)", "-3"),
    ("integer(r)", "-3"),
    ("signed<8>(r)", "-3"),
    ("integer(n)", "7"),
    ("natural(n)", "7"),
    ("real(l)", "-2.5"),
    ("integer(m)", "1"),
    ("integer(own)", "1000"),
    ("s < S(0)", "true"),
    ("ss < SS(1)", "true"),
    ("s < 0", "true"),
    ("q < FX(0.5)", "true"),
    ("s == -3", "true"),
    ("own == Own(5)", "true"),
    ("CI", "-3"),
    ("CR", "-1.25"),
    ("s", "-3"),
    ("g", "-3"),
    ("real(x)", "2.5"),
    ("x", "2.5"),
    ("x == GX<8, 4>(2.25)", "false"),
    ("x > GX<8, 4>(2.25)", "true"),
    ("ufixed<8, 2>(x) == ufixed<8, 2>(2.5)", "true"),
    ("DX(1.5) == DX(1.25)", "false"),
    ("DX(-1.5) < DX(1.25)", "true"),
    ("DG<8, 4>(1.5) == DG<8, 4>(1.25)", "false"),
    ("DG<8, 4>(-1.5) < DG<8, 4>(-1.25)", "true"),
    ("DF<32, 23>(1.5) == DF<32, 23>(1.25)", "false"),
    ("g < 0", "true"),
    ("q", "-1.25"),
];

#[test]
fn a_newtype_is_read_as_its_base() {
    let prints: String = (READS.iter())
        .map(|(read, _)| format!("print!(\"{read} is {{}}\", {read});\n"))
        .collect();
    let source = format!("#[test] entity T {{}}\nimpl T {{ process {{ {VALUES}{prints} }} }}");
    for debug in [false, true] {
        let (passed, text) = run("all", &source, debug);
        assert!(passed, "{text}");
        for (read, value) in READS {
            let line = format!("{read} is {value}");
            assert!(text.lines().any(|l| l == line), "{line} ({debug}): {text}");
        }
    }
}

#[test]
fn a_number_that_does_not_fit_stops() {
    for (name, read) in [
        ("negative", "natural(s)"),
        ("nested", "natural(ss)"),
        ("integer", "natural(i)"),
        ("wide", "integer(W70(1) << 68)"),
    ] {
        let source = format!(
            "#[test] entity T {{}}\nimpl T {{ process {{ {VALUES} print!(\"after {{}}\", {read}); }} }}"
        );
        let (passed, text) = run(name, &source, false);
        assert!(!passed && !text.contains("\nafter "), "{name}: {text}");
    }
}

#[test]
fn hardware_reads_the_base_too() {
    let source = "entity D { x: signed<8> in, f: sfixed<8, 4> in, a: signed<12> out, b: sfixed<12, 6> out, c: Bool out, i: integer out }
impl D {
    let s: SS; let q: FX;
    s = SS(x); q = FX(f);
    a = signed<12>(s); b = sfixed<12, 6>(q); c = s < SS(0); i = integer(s);
}
#[test] entity T {}
impl T {
    let x: signed<8> = -3; let f: sfixed<8, 4> = sfixed<8, 4>(-1.25);
    let a: signed<12>; let b: sfixed<12, 6>; let c: Bool; let i: integer;
    let d: D = D { .x = x, .f = f, .a = a, .b = b, .c = c, .i = i };
    process { await 1ns; print!(\"{} {} {} {}\", a, real(b), c, i); }
}";
    for debug in [false, true] {
        let (passed, text) = run("hardware", source, debug);
        assert!(passed && text.contains("\n-3 -1.25 true -3\n"), "{text}");
    }
}
