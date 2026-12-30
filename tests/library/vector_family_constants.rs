//! A constant of any `#[vector]` family is a bit pattern in the shared
//! evaluator: its family over its element enum's values, metavalues
//! included. A user family's constant built by a constructor
//! (`Word<4>("1010")`) was read by hardware through IR's own folder until
//! #1019 deleted it, and then folded nowhere; one assigned a literal
//! (`"1010"`), built from a number (`Word<4>(10)`) or holding metavalues
//! (`"10XZ"`, also on `unsigned`) never folded. Hardware reads them, the
//! testbench prints them, and elaboration selects generate branches on
//! their equality.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Compile `source` as a test executable, run it, and return its lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_vfc_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("input.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test.bin")),
    );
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

/// The regression: a user family's constructor constant, read by hardware
/// (E-P001 since #1019) and printed by the testbench.
#[test]
fn user_family_constructor_constant_reads_in_hardware() {
    let source = r#"module vfc_ctor;

#[vector] pub struct Word([Logic]);

const W: Word<4> = Word<4>("1010");

entity Top { w: Word<4> out }
impl Top {
    w = W;
}

#[test] entity Probe {}
impl Probe {
    let w: Word<4>;
    let top: Top = { .w = w };
    run: process {
        await 1ns;
        print!("w {:?} {:?}", w, W);
        finish();
    }
}
"#;
    let lines = run("ctor", source);
    assert_line(&lines, "w", &["1010", "1010"]);
}

/// A literal, a number through the constructor (its low bits), a hex
/// bit string, an alias, a negative number and a family over `Bit`: each
/// read by hardware and printed beside the constant.
#[test]
fn user_family_literal_and_number_constants() {
    let source = r#"module vfc_literals;

#[vector] pub struct Word([Logic]);
#[vector] pub struct Bits([Bit]);

const A: Word<4> = "1010";
const B: Word<4> = Word<4>(10);
const H: Word<4> = x"A";
const C: Word<4> = A;
const NEG: Word<4> = Word<4>(-1);
const BB: Bits<4> = "0110";

entity Top { a: Word<4> out, b: Word<4> out, h: Word<4> out, c: Word<4> out,
             neg: Word<4> out, bb: Bits<4> out }
impl Top {
    a = A; b = B; h = H; c = C; neg = NEG; bb = BB;
}

#[test] entity Probe {}
impl Probe {
    let a: Word<4>; let b: Word<4>; let h: Word<4>; let c: Word<4>; let neg: Word<4>;
    let bb: Bits<4>;
    let top: Top = { .a = a, .b = b, .h = h, .c = c, .neg = neg, .bb = bb };
    run: process {
        await 1ns;
        print!("a {:?} {:?}", a, A);
        print!("b {:?} {:?}", b, B);
        print!("h {:?} {:?}", h, H);
        print!("c {:?} {:?}", c, C);
        print!("neg {:?} {:?}", neg, NEG);
        print!("bb {:?} {:?}", bb, BB);
        finish();
    }
}
"#;
    let lines = run("literals", source);
    assert_line(&lines, "a", &["1010", "1010"]);
    assert_line(&lines, "b", &["1010", "1010"]);
    assert_line(&lines, "h", &["1010", "1010"]);
    assert_line(&lines, "c", &["1010", "1010"]);
    assert_line(&lines, "neg", &["1111", "1111"]);
    assert_line(&lines, "bb", &["0110", "0110"]);
}

/// Metavalue constants keep their discriminants: hardware drives them, the
/// testbench prints the port, the constant and a local assigned the same
/// literal alike. A user `Logic` family prints its elements; `unsigned`
/// prints its value plane as a number, as any `unsigned` holding
/// metavalues does, and its elements show `X` and `Z`.
#[test]
fn metavalue_constants_keep_their_metavalues() {
    let source = r#"module vfc_meta;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

const U: unsigned<4> = "10XZ";
const M: Word<4> = "10XZ";
const R: Word<8> = Word<8>("10XZ");
const N: Word<2> = Word<2>("10XZ");
const UX: unsigned<8> = unsigned<8>("10XZ");

entity Top { u: unsigned<4> out, m: Word<4> out, r: Word<8> out, n: Word<2> out,
             ux: unsigned<8> out, u1: Logic out, m0: Logic out }
impl Top {
    u = U; m = M; r = R; n = N; ux = UX;
    u1 = u[1]; m0 = m[0];
}

#[test] entity Probe {}
impl Probe {
    let u: unsigned<4>; let m: Word<4>; let r: Word<8>; let n: Word<2>; let ux: unsigned<8>;
    let u1: Logic; let m0: Logic;
    let top: Top = { .u = u, .m = m, .r = r, .n = n, .ux = ux, .u1 = u1, .m0 = m0 };
    run: process {
        await 1ns;
        let lu: unsigned<4> = "10XZ";
        let lm: Word<4> = "10XZ";
        let lr: Word<8> = Word<8>("10XZ");
        let lux: unsigned<8> = unsigned<8>("10XZ");
        print!("u {:?} {:?} {:?}", u, U, lu);
        print!("ub {:?} {:?} {:?} {:?} {:?} {:?}", u[3], u[2], u[1], u[0], u1, U[1]);
        print!("m {:?} {:?} {:?}", m, M, lm);
        print!("m0 {:?} {:?}", m0, M[0]);
        print!("r {:?} {:?} {:?}", r, R, lr);
        print!("n {:?} {:?}", n, N);
        print!("ux {:?} {:?} {:?}", ux, UX, lux);
        print!("uxb {:?} {:?}", ux[1], UX[0]);
        finish();
    }
}
"#;
    let lines = run("meta", source);
    assert_line(&lines, "u", &["8", "8", "8"]);
    assert_line(&lines, "ub", &["'1'", "'0'", "'X'", "'Z'", "'X'", "'X'"]);
    assert_line(&lines, "m", &["10XZ", "10XZ", "10XZ"]);
    assert_line(&lines, "m0", &["'Z'", "'Z'"]);
    assert_line(&lines, "r", &["000010XZ", "000010XZ", "000010XZ"]);
    assert_line(&lines, "n", &["XZ", "XZ"]);
    assert_line(&lines, "ux", &["8", "8", "8"]);
    assert_line(&lines, "uxb", &["'X'", "'Z'"]);
}

/// Elaboration selects generate branches on a user family constant's
/// equality, the kernel's element by element (`'X'` is not `'Z'`): against
/// a literal on either side, against another constant, with metavalues,
/// and `!=`.
#[test]
fn generate_branches_on_user_family_equality() {
    let source = r#"module vfc_generate;

#[vector] pub struct Word([Logic]);
#[vector] pub struct Bits([Bit]);

const A: Word<4> = "1010";
const B: Word<4> = Word<4>(10);
const H: Word<4> = x"5";
const R: Word<8> = Word<8>("10XZ");
const BB: Bits<4> = "0110";

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { g: [Bit; 8] out }
impl Top {
    if A == "1010" { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if "1010" == A { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if A == B { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if A != H { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if A == H { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
    if R == "000010XZ" { let l5: Leaf = {}; g[5] = l5.val; } else { g[5] = '0'; }
    if R == "000010ZX" { let l6: Leaf = {}; g[6] = l6.val; } else { g[6] = '0'; }
    if BB == "0110" { let l7: Leaf = {}; g[7] = l7.val; } else { g[7] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let g: [Bit; 8];
    let top: Top = { .g = g };
    run: process {
        await 1ns;
        print!("g {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
               g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7]);
        finish();
    }
}
"#;
    let lines = run("generate", source);
    assert_line(
        &lines,
        "g",
        &["'1'", "'1'", "'1'", "'1'", "'0'", "'1'", "'0'", "'1'"],
    );
}

/// A family with its own `Eq` impl compares through that impl, never the
/// kernel's element-wise answer: elaboration runs it (here it says equal
/// for two different patterns) and the testbench calls it alike.
#[test]
fn user_eq_impl_decides_family_equality() {
    let source = r#"module vfc_user_eq;

#[vector] pub struct Odd([Logic]);
impl Eq<Odd> for Odd {
    fn eq(rhs: Odd) -> Bool { return true; }
}

const A: Odd<4> = "1010";
const B: Odd<4> = "0101";

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { g: Bit out }
impl Top {
    if A == B { let l0: Leaf = {}; g = l0.val; } else { g = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let g: Bit;
    let top: Top = { .g = g };
    run: process {
        await 1ns;
        print!("g {:?} {:?}", g, A == B);
        finish();
    }
}
"#;
    let lines = run("user_eq", source);
    assert_line(&lines, "g", &["'1'", "true"]);
}
