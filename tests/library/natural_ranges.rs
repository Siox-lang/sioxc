//! A range on `natural` is a constraint as one on `integer` is (language
//! 3.26). It was accepted and ignored, as was anything else in the brackets.
#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile(name: &str, source: &str) -> (Compilation, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_natural_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join("m")),
    );
    (compilation, dir.join("m"))
}

const DECLARED: &str = "module m;
type Small = natural<0..7>;
struct Pair<T> { pub v: T, pub w: T }
fn small(x: natural) -> Small { return x; }
fn taken(x: Small) -> natural { return x; }
entity E { a: natural in, y: Small out } impl E { y = a; }
";

#[test]
fn every_place_of_the_type_is_checked() {
    // What the test does with `n`, which is 9.
    for (name, bad) in [
        ("variable", "s = n;"),
        ("local", "if n > 0 { let l: Small = n; print!(\"{}\", l); }"),
        ("result", "print!(\"{}\", small(n));"),
        ("argument", "print!(\"{}\", taken(n));"),
        ("field", "p.v = n;"),
        ("element", "xs[1] = n;"),
        ("option", "o = Some(n);"),
        ("vec", "v.push(n);"),
        ("port", "a = n; await 1ns;"),
        ("huge", "s = big;"),
    ] {
        let source = format!(
            "{DECLARED}
#[test] entity Tb {{}}
impl Tb {{
    let n: natural = 8; let big: natural = 18446744073709551615; let s: Small = 7; let a: natural = 7;
    let p: Pair<Small>; let xs: [Small; 2]; let o: Option<Small>; let v: Vec<Small>;
    let y: Small; let e: E = {{ .a = a, .y = y }};
    process {{
        n = n - 1; await 0ns; {bad} print!(\"held\");
        n = n + 2; await 0ns; {bad} print!(\"after\");
    }}
}}
"
        );
        let (compilation, binary) = compile(name, &source);
        let said = compilation.render_diagnostics();
        assert!(
            compilation.succeeded(),
            "{name}: {said} {:?}",
            compilation.failure
        );
        let output = Command::new(binary).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && !text.contains("\nafter"),
            "{name}: {text}"
        );
        assert!(text.contains("0..7"), "{name}: {text}");
        assert_eq!(text.contains("held"), name != "huge", "{name}: {text}");
    }
}

#[test]
fn what_is_known_is_an_error() {
    for (name, code, message) in [
        (
            "literal",
            "let s: Small = 9;",
            "value 9 is outside the range 0..7",
        ),
        (
            "negative",
            "let s: natural<-3..7>;",
            "a `natural` is never negative",
        ),
        ("width", "let s: integer<5>;", "`integer` takes one range"),
        (
            "two",
            "let s: natural<0..2, 3>;",
            "`natural` takes one range",
        ),
    ] {
        let source =
            format!("{DECLARED}#[test] entity Tb {{}} impl Tb {{ {code} process {{}} }}\n");
        let (compilation, _) = compile(name, &source);
        let said = compilation.render_diagnostics();
        assert!(said.contains(message), "{name}: {said}");
    }
}

#[test]
fn an_entity_s_signals_start_with_one() {
    let source = format!(
        "{DECLARED}
struct Held {{ pub v: Small }}
entity F {{ z: natural out }}
impl F {{
    let p: Pair<Small> = {{ .v = 1, .w = 2 }}; let h: Held = {{ .v = 3 }};
    let s: Small = 4; let xs: [Small; 2] = [5, 6];
    z = p.v + p.w * 10 + h.v * 100 + s * 1000 + xs[1] * 10000;
}}
#[test] entity Tb {{}}
impl Tb {{ let z: natural; let f: F = {{ .z = z }}; process {{ await 1ns; print!(\"{{}}\", z); }} }}
"
    );
    let (compilation, binary) = compile("start", &source);
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{said} {:?}", compilation.failure);
    let output = Command::new(binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("64321\n"), "{text}");
}

/// It takes the bits of its range, starts in it and has it as attributes.
#[test]
fn the_range_is_the_type_s() {
    let source = format!(
        "{DECLARED}
const LIMITS: range = 3..200;
#[test] entity Tb {{}}
impl Tb {{
    let s: natural<LIMITS>; let t: natural<3..200>;
    process {{ print!(\"{{}} {{}} {{}} {{}}\", s, t, Small::high, t + 18446744073709551000); }}
}}
"
    );
    let (compilation, binary) = compile("type", &source);
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{said} {:?}", compilation.failure);
    let output = Command::new(binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("3 3 7 18446744073709551003"), "{text}");
}

/// A `natural` has no sign, also in the message of the check it fails.
#[test]
fn a_number_above_the_integers_is_reported_as_it_is() {
    for (name, bad, says) in [
        (
            "signal",
            "a = big; await 1ns;",
            "left its range 0..7 (it was BIG)",
        ),
        ("variable", "s = big;", "left its range 0..7 (it was BIG)"),
        (
            "result",
            "print!(\"{}\", small(big));",
            "value BIG is outside",
        ),
        ("field", "p.v = big;", "BIG"),
        ("element", "xs[1] = big;", "BIG"),
        ("vec", "v.push(big);", "value BIG is outside"),
        ("whole", "v = w;", "value BIG is outside"),
        ("integer", "i = j;", "left its range 0..7 (it was -3)"),
    ] {
        let source = format!(
            "{DECLARED}
#[test] entity Tb {{}}
impl Tb {{
    let big: natural = 18446744073709551615; let s: Small; let a: natural; let i: integer<0..7>; let j: integer = -3;
    let p: Pair<Small>; let xs: [Small; 2]; let v: Vec<Small>; let w: Vec<natural>;
    let y: Small; let e: E = {{ .a = a, .y = y }};
    process {{ w.push(big); {bad} print!(\"after\"); }}
}}
"
        );
        let (compilation, binary) = compile(&format!("big_{name}"), &source);
        let said = compilation.render_diagnostics();
        assert!(
            compilation.succeeded(),
            "{name}: {said} {:?}",
            compilation.failure
        );
        let output = Command::new(&binary).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        let says = says.replace("BIG", "18446744073709551615");
        assert!(text.contains(&says), "{name}: {text}");
    }
}
