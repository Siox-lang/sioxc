//! A vector family's constructor on a string or bit-string literal is the
//! literal's bits, as assigning the literal is, then the constructor's raw
//! resize (language §3.28): `unsigned<4>("1010")` is 10, `Word<4>("10XZ")`
//! keeps its metavalues, `unsigned<8>("1010")` zero-extends and
//! `unsigned<2>("1010")` truncates. In a testbench the literal was read as a
//! plain array, its first character in bit 0, so `unsigned<4>("1010")` was 1
//! and a width change had no native form; as a constant it folded nowhere.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Compile `source` as a test executable, run it, and return its lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_fcl_{name}_{}", std::process::id()));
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

/// Every value on the `name ...` line equals `expected`.
fn assert_values(lines: &[String], name: &str, expected: &str, count: usize) {
    let line = lines
        .iter()
        .find(|line| line.split(' ').next() == Some(name))
        .unwrap_or_else(|| panic!("no `{name}` line in {lines:?}"));
    let values: Vec<&str> = line.split(' ').skip(1).collect();
    assert!(
        values.len() == count && values.iter().all(|v| *v == expected),
        "{name}: expected {expected} {count} times, printed {line}"
    );
}

/// Hardware drives each constructor onto an output port; the testbench
/// prints the port beside its own reading of the same constructor and,
/// where the widths agree, beside the literal assigned directly.
#[test]
fn constructor_on_a_literal_is_its_bits_in_hardware_and_testbench() {
    let source = r#"module ctor_literal;

use std::bits::unsigned;
use std::bits::signed;

#[vector] pub struct Word([Logic]);

entity Top { u: unsigned<4> out, w: Word<4> out, s: signed<4> out, h: unsigned<4> out,
             e: unsigned<8> out, n: unsigned<2> out, se: signed<8> out, m: Word<4> out,
             me: Word<8> out, mn: Word<2> out }
impl Top {
    u = unsigned<4>("1010");
    w = Word<4>("1010");
    s = signed<4>("1010");
    h = unsigned<4>(x"A");
    e = unsigned<8>("1010");
    n = unsigned<2>("1010");
    se = signed<8>("1010");
    m = Word<4>("10XZ");
    me = Word<8>("10XZ");
    mn = Word<2>("10XZ");
}

#[test] entity Probe {}
impl Probe {
    let u: unsigned<4>; let w: Word<4>; let s: signed<4>; let h: unsigned<4>;
    let e: unsigned<8>; let n: unsigned<2>; let se: signed<8>; let m: Word<4>;
    let me: Word<8>; let mn: Word<2>;
    let top: Top = { .u = u, .w = w, .s = s, .h = h, .e = e, .n = n, .se = se, .m = m,
                     .me = me, .mn = mn };
    run: process {
        await 1ns;
        let tu: unsigned<4> = unsigned<4>("1010");
        let au: unsigned<4> = "1010";
        let tw: Word<4> = Word<4>("1010");
        let aw: Word<4> = "1010";
        let ts: signed<4> = signed<4>("1010");
        let as4: signed<4> = "1010";
        let th: unsigned<4> = unsigned<4>(x"A");
        let te: unsigned<8> = unsigned<8>("1010");
        let tn: unsigned<2> = unsigned<2>("1010");
        let tse: signed<8> = signed<8>("1010");
        let tm: Word<4> = Word<4>("10XZ");
        let am: Word<4> = "10XZ";
        let tme: Word<8> = Word<8>("10XZ");
        let tmn: Word<2> = Word<2>("10XZ");
        print!("u {:?} {:?} {:?}", u, tu, au);
        print!("w {:?} {:?} {:?}", w, tw, aw);
        print!("s {:?} {:?} {:?}", s, ts, as4);
        print!("h {:?} {:?}", h, th);
        print!("e {:?} {:?}", e, te);
        print!("n {:?} {:?}", n, tn);
        print!("se {:?} {:?}", se, tse);
        print!("m {:?} {:?} {:?}", m, tm, am);
        print!("me {:?} {:?}", me, tme);
        print!("mn {:?} {:?}", mn, tmn);
        finish();
    }
}
"#;
    let lines = run("values", source);
    assert_values(&lines, "u", "10", 3);
    assert_values(&lines, "w", "1010", 3);
    assert_values(&lines, "s", "-6", 3);
    assert_values(&lines, "h", "10", 2);
    assert_values(&lines, "e", "10", 2);
    assert_values(&lines, "n", "2", 2);
    assert_values(&lines, "se", "10", 2);
    assert_values(&lines, "m", "10XZ", 3);
    assert_values(&lines, "me", "000010XZ", 2);
    assert_values(&lines, "mn", "XZ", 2);
}

/// A constant built by a constructor on a literal folds in the shared
/// evaluator: elaboration places the generate branch it selects (also on a
/// constructor written in the condition itself), hardware reads it, and the
/// testbench prints the same number.
#[test]
fn constructor_on_a_literal_folds_as_a_constant() {
    let source = r#"module ctor_constant;

use std::bits::unsigned;
use std::bits::signed;

const C: unsigned<4> = unsigned<4>("1010");
const S: signed<4> = signed<4>("1010");
const E: unsigned<8> = unsigned<8>("1010");
const N: unsigned<2> = unsigned<2>("1010");
const H: unsigned<8> = unsigned<8>(x"A");
const D: unsigned<8> = unsigned<8>("1010") + 1;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { c: unsigned<4> out, s: signed<4> out, e: unsigned<8> out, n: unsigned<2> out,
             h: unsigned<8> out, d: unsigned<8> out, g: [Bit; 7] out }
impl Top {
    c = C; s = S; e = E; n = N; h = H; d = D;
    if C == 10 { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if S == -6 { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if E == 10 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if N == 2 { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if H == 10 { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
    if D == 11 { let l5: Leaf = {}; g[5] = l5.val; } else { g[5] = '0'; }
    if unsigned<4>("1010") == 10 { let l6: Leaf = {}; g[6] = l6.val; } else { g[6] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let c: unsigned<4>; let s: signed<4>; let e: unsigned<8>; let n: unsigned<2>;
    let h: unsigned<8>; let d: unsigned<8>; let g: [Bit; 7];
    let top: Top = { .c = c, .s = s, .e = e, .n = n, .h = h, .d = d, .g = g };
    run: process {
        await 1ns;
        print!("c {:?} {:?}", c, C);
        print!("s {:?} {:?}", s, S);
        print!("e {:?} {:?}", e, E);
        print!("n {:?} {:?}", n, N);
        print!("h {:?} {:?}", h, H);
        print!("d {:?} {:?}", d, D);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let lines = run("constant", source);
    assert_values(&lines, "c", "10", 2);
    assert_values(&lines, "s", "-6", 2);
    assert_values(&lines, "e", "10", 2);
    assert_values(&lines, "n", "2", 2);
    assert_values(&lines, "h", "10", 2);
    assert_values(&lines, "d", "11", 2);
    assert_values(&lines, "g", "1111111", 1);
}
