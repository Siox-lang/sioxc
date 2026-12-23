//! A concatenation constant (`const CC: unsigned<8> = { U, U };`) printed
//! in the testbench but was silently unbound in hardware (E-P001 at its
//! use), and a signal initialized from one (`= { U, wd() }`) was E-P021:
//! the shared evaluator had no word or pattern concatenation. An element or
//! slice of a call's result (`const F1: Logic = wd()[1];`) was E-P021 too.
//! Both now fold in the evaluator, and hardware constants, hardware
//! initializers, generate branches and the testbench read the same value,
//! metavalues included. A constant hardware reads but cannot fold is
//! reported at the constant, not as an unknown name.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, siox::compiler::Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_ccat_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("input.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test.bin")),
    );
    (dir, compilation)
}

/// Compile `source` as a test executable, run it, and return its lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let (dir, compilation) = compile(name, source);
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(dir.join("test.bin"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
    stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// The values printed on the `name ...` line are exactly `expected`.
fn assert_line(lines: &[String], name: &str, expected: &[&str]) {
    let line = lines
        .iter()
        .find(|line| line.split(' ').next() == Some(name))
        .unwrap_or_else(|| panic!("no `{name}` line in {lines:?}"));
    let values: Vec<&str> = line.split(' ').skip(1).collect();
    assert_eq!(values, expected, "{name}: printed {line}");
}

/// Concatenations of packed words, patterns with metavalues, literals,
/// characters, slices, nested braces and a call, left part the most
/// significant: as hardware constants, hardware initializers, generate
/// conditions and testbench reads.
#[test]
fn concatenation_constants_agree() {
    let source = r#"module ccat_concat;

use std::bits::{unsigned, signed};
#[vector] pub struct Word([Logic]);

const U: unsigned<4> = 10;
const M: unsigned<4> = "1X0Z";
const W: Word<4> = "01XZ";
const CC: unsigned<8> = { U, U };
const CS: signed<8> = { U, U };
const CX: unsigned<8> = { x"F", U[3..2], "01" };
const CW: Word<8> = { W, U };
const CM: Word<8> = { U, M };
const CN: Word<8> = { { '1', W[2..1] }, '0', M };
const CL: Word<6> = { "1X", W };

fn wd() -> unsigned<4> { return 6; }

entity Top { a: unsigned<8> out, b: signed<8> out, c: unsigned<8> out,
             w: Word<8> out, m: Word<8> out, n: Word<8> out, l: Word<6> out,
             i: unsigned<8> out, j: Word<8> out, um: Logic out,
             g: integer out, h: integer out }
impl Top {
    let li: unsigned<8> = { U, wd() };
    let lj: Word<8> = { M, W };
    let lm: unsigned<8> = { U, M };
    a = CC; b = CS; c = CX; w = CW; m = CM; n = CN; l = CL;
    i = li; j = lj; um = lm[2];
    gc: if CC == 170 { g = 1; } else { g = 0; }
    gw: if CW == "01XZ1010" { h = 1; } else { h = 0; }
}

#[test] entity Probe {}
impl Probe {
    let a: unsigned<8>; let b: signed<8>; let c: unsigned<8>;
    let w: Word<8>; let m: Word<8>; let n: Word<8>; let l: Word<6>;
    let i: unsigned<8>; let j: Word<8>; let um: Logic;
    let g: integer; let h: integer;
    let top: Top = { .a = a, .b = b, .c = c, .w = w, .m = m, .n = n, .l = l,
                     .i = i, .j = j, .um = um, .g = g, .h = h };
    run: process {
        await 1ns;
        print!("hw {:?} {:?} {:?} {:?} {:?} {:?} {:?}", a, b, c, w, m, n, l);
        print!("tb {:?} {:?} {:?} {:?} {:?} {:?} {:?}", CC, CS, CX, CW, CM, CN, CL);
        print!("init {:?} {:?} {:?}", i, j, um);
        print!("gen {} {} {} {}", g, h, CC == 170, CW == "01XZ1010");
        finish();
    }
}
"#;
    let lines = run("concat", source);
    let values = [
        "170", "-86", "249", "01XZ1010", "10101X0Z", "11X01X0Z", "1X01XZ",
    ];
    assert_line(&lines, "hw", &values);
    assert_line(&lines, "tb", &values);
    // `{ U, wd() }` is 1010_0110; `{ U, M }[2]` is M's 'X'.
    assert_line(&lines, "init", &["166", "1X0Z01XZ", "'X'"]);
    assert_line(&lines, "gen", &["1", "1", "true", "true"]);
}

/// An element, a slice and a concatenation of elements of a call's result
/// as constants: hardware drivers, generate branches and the testbench.
#[test]
fn call_element_constants_agree() {
    let source = r#"module ccat_call;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

fn wd() -> unsigned<4> { return 6; }
const F1: Logic = wd()[1];
const F0: Logic = wd()[0];
const F2: Word<2> = { wd()[2], wd()[0] };
const F3: unsigned<2> = wd()[2..1];

entity Top { f1: Logic out, f0: Logic out, f2: Word<2> out, f3: unsigned<2> out,
             d: Logic out, e: Logic out, g: integer out }
impl Top {
    let le: Logic = wd()[2];
    f1 = F1; f0 = F0; f2 = F2; f3 = F3;
    d = wd()[2]; e = le;
    gf: if F1 == '1' { g = 1; } else { g = 0; }
}

#[test] entity Probe {}
impl Probe {
    let f1: Logic; let f0: Logic; let f2: Word<2>; let f3: unsigned<2>;
    let d: Logic; let e: Logic; let g: integer;
    let top: Top = { .f1 = f1, .f0 = f0, .f2 = f2, .f3 = f3, .d = d, .e = e, .g = g };
    run: process {
        await 1ns;
        print!("hw {:?} {:?} {:?} {:?}", f1, f0, f2, f3);
        print!("tb {:?} {:?} {:?} {:?}", F1, F0, F2, F3);
        print!("rest {:?} {:?} {} {}", d, e, g, F1 == '1');
        finish();
    }
}
"#;
    let lines = run("call", source);
    // `wd()` is 0110.
    for name in ["hw", "tb"] {
        assert_line(&lines, name, &["'1'", "'0'", "10", "3"]);
    }
    assert_line(&lines, "rest", &["'1'", "'1'", "1", "true"]);
}

/// A constant the checker accepts and hardware reads but cannot fold is
/// reported at the constant (E-P021), naming the read, never as an unknown
/// name at the read alone.
#[test]
fn an_unfolded_constant_is_reported_at_its_declaration() {
    let source = r#"module ccat_unfolded;

use std::bits::unsigned;
const U: unsigned<4> = 10;
const K: unsigned<8> = { U, U } + 1;

entity Top { a: unsigned<8> out, b: unsigned<8> out }
impl Top { a = K; b = K; }

#[test] entity Probe {}
impl Probe {
    let a: unsigned<8>; let b: unsigned<8>;
    let top: Top = { .a = a, .b = b };
}
"#;
    let (dir, compilation) = compile("unfolded", source);
    let _ = std::fs::remove_dir_all(&dir);
    let text = compilation.render_diagnostics();
    assert!(!compilation.succeeded(), "{text}");
    assert!(
        text.contains("E-P021") && text.contains("the value of `K` has no hardware form"),
        "{text}"
    );
    assert!(text.contains("input.siox:5:24"), "{text}");
    assert_eq!(text.matches("has no hardware form").count(), 1, "{text}");
    assert!(!text.contains("no value named"), "{text}");
}
