//! An element or slice of a struct constant's vector-family field is a
//! constant like one of a named pattern (#1024): `P.a[2..1]`, `P.a[1]`, a
//! table of structs `T[1].a[0]` and a nested field `Q.inner.a[3..2]` fold in
//! the shared evaluator, so a signal or constant initialized from one is no
//! longer E-P021, and hardware initializers, drivers, generate branches and
//! the testbench read the same value, metavalues and ascending ranges
//! included. So does a whole field (`= P.a`), and a struct constant mixing
//! a family pattern with a packed word's number (`.u = 10`) folds in
//! hardware.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, siox::compiler::Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_frpc_{name}_{}", std::process::id()));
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

/// Elements and slices of a struct constant's family fields -- a user
/// family holding metavalues, a packed word, a table of structs and a
/// nested struct -- as constants, hardware initializers and hardware
/// drivers, beside the testbench's direct reads.
#[test]
fn field_elements_and_slices_agree() {
    let source = r#"module frpc_init;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);
pub struct Pair { pub a: Word<4>, pub u: unsigned<4> }
pub struct Outer { pub k: integer, pub inner: Pair }

const P: Pair = Pair { .a = "1Z0X", .u = 10 };
const T: [Pair; 2] = [Pair { .a = "1010", .u = 3 }, Pair { .a = "X01Z", .u = 12 }];
const Q: Outer = Outer { .k = 1, .inner = Pair { .a = "01XZ", .u = 5 } };

const E: Logic = P.a[1];
const S: Word<2> = P.a[2..1];
const H: unsigned<2> = P.u[3..2];
const TE: Logic = T[1].a[0];
const TS: Word<2> = T[1].a[3..2];
const QS: Word<2> = Q.inner.a[3..2];
const QE: Logic = Q.inner.u[0];
const PA: Word<4> = Q.inner.a;

entity Top { i: [Logic; 4] out, d: [Logic; 4] out, c: [Logic; 3] out,
             s: Word<2> out, h: unsigned<2> out, ts: Word<2> out, qs: Word<2> out,
             ds: Word<2> out, dq: Word<2> out, pa: [Word<4>; 2] out }
impl Top {
    let le: Logic = P.a[1];
    let lt: Logic = T[1].a[0];
    let lq: Logic = Q.inner.a[1];
    let lu: Logic = P.u[1];
    let ls: Word<2> = P.a[2..1];
    let lh: unsigned<2> = P.u[3..2];
    let lts: Word<2> = T[1].a[3..2];
    let lqs: Word<2> = Q.inner.a[3..2];
    let lpa: Word<4> = P.a;
    i[0] = le; i[1] = lt; i[2] = lq; i[3] = lu;
    d[0] = P.a[1]; d[1] = T[1].a[0]; d[2] = Q.inner.a[1]; d[3] = P.u[1];
    c[0] = E; c[1] = TE; c[2] = QE;
    s = ls; h = lh; ts = lts; qs = lqs;
    ds = P.a[2..1]; dq = Q.inner.a[3..2];
    pa[0] = lpa; pa[1] = PA;
}

#[test] entity Probe {}
impl Probe {
    let i: [Logic; 4]; let d: [Logic; 4]; let c: [Logic; 3];
    let s: Word<2>; let h: unsigned<2>; let ts: Word<2>; let qs: Word<2>;
    let ds: Word<2>; let dq: Word<2>; let pa: [Word<4>; 2];
    let top: Top = { .i = i, .d = d, .c = c, .s = s, .h = h, .ts = ts, .qs = qs,
                     .ds = ds, .dq = dq, .pa = pa };
    run: process {
        await 1ns;
        print!("i {:?} {:?} {:?} {:?}", i[0], i[1], i[2], i[3]);
        print!("d {:?} {:?} {:?} {:?}", d[0], d[1], d[2], d[3]);
        print!("t {:?} {:?} {:?} {:?}", P.a[1], T[1].a[0], Q.inner.a[1], P.u[1]);
        print!("c {:?} {:?} {:?}", c[0], c[1], c[2]);
        print!("tc {:?} {:?} {:?}", E, TE, QE);
        print!("v {:?} {:?} {:?} {:?} {:?} {:?}", s, h, ts, qs, ds, dq);
        print!("tv {:?} {:?} {:?} {:?} {:?} {:?}", S, H, TS, QS, P.a[2..1], Q.inner.a[3..2]);
        print!("pa {:?} {:?} {:?} {:?}", pa[0], pa[1], P.a, PA);
        finish();
    }
}
"#;
    let lines = run("init", source);
    assert_line(&lines, "pa", &["1Z0X", "01XZ", "1Z0X", "01XZ"]);
    for name in ["i", "d", "t"] {
        assert_line(&lines, name, &["'0'", "'Z'", "'X'", "'1'"]);
    }
    for name in ["c", "tc"] {
        assert_line(&lines, name, &["'0'", "'Z'", "'1'"]);
    }
    for name in ["v", "tv"] {
        assert_line(&lines, name, &["Z0", "2", "X0", "01", "Z0", "01"]);
    }
}

/// An ascending family field (`Word<0..3>`) labels its first character 0
/// in initializers, drivers, generate branches and the testbench.
#[test]
fn ascending_field_ranges_label_the_msb_left() {
    let source = r#"module frpc_ascending;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);
pub struct Asc { pub a: Word<0..3>, pub ua: unsigned<0..3> }

const A: Asc = Asc { .a = "1Z0X", .ua = 10 };
const SA: Word<2> = A.a[1..2];

entity Top { i: [Logic; 4] out, d: [Logic; 4] out, g: [Bit; 2] out, sa: Word<2> out,
             u: [Logic; 2] out, ha: unsigned<2> out }
impl Top {
    let i0: Logic = A.a[0]; let i1: Logic = A.a[1]; let i2: Logic = A.a[2]; let i3: Logic = A.a[3];
    i[0] = i0; i[1] = i1; i[2] = i2; i[3] = i3;
    d[0] = A.a[0]; d[1] = A.a[1]; d[2] = A.a[2]; d[3] = A.a[3];
    if A.a[0] == '1' { g[0] = '1'; } else { g[0] = '0'; }
    if A.a[3] == 'X' { g[1] = '1'; } else { g[1] = '0'; }
    sa = SA;
    let u0: Logic = A.ua[0]; let hl: unsigned<2> = A.ua[0..1];
    u[0] = u0; u[1] = A.ua[3]; ha = hl;
}

#[test] entity Probe {}
impl Probe {
    let i: [Logic; 4]; let d: [Logic; 4]; let g: [Bit; 2]; let sa: Word<2>;
    let u: [Logic; 2]; let ha: unsigned<2>;
    let top: Top = { .i = i, .d = d, .g = g, .sa = sa, .u = u, .ha = ha };
    run: process {
        await 1ns;
        print!("i {:?} {:?} {:?} {:?}", i[0], i[1], i[2], i[3]);
        print!("d {:?} {:?} {:?} {:?}", d[0], d[1], d[2], d[3]);
        print!("t {:?} {:?} {:?} {:?}", A.a[0], A.a[1], A.a[2], A.a[3]);
        print!("g {:?} {:?}", g[0], g[1]);
        print!("tg {:?} {:?}", A.a[0] == '1', A.a[3] == 'X');
        print!("s {:?} {:?} {:?}", sa, SA, A.a[1..2]);
        print!("u {:?} {:?} {:?} {:?} {:?} {:?}", u[0], u[1], ha, A.ua[0], A.ua[3], A.ua[0..1]);
        finish();
    }
}
"#;
    let lines = run("ascending", source);
    for name in ["i", "d", "t"] {
        assert_line(&lines, name, &["'1'", "'Z'", "'0'", "'X'"]);
    }
    assert_line(&lines, "g", &["'1'", "'1'"]);
    assert_line(&lines, "tg", &["true", "true"]);
    assert_line(&lines, "s", &["Z0", "Z0", "Z0"]);
    assert_line(&lines, "u", &["'1'", "'0'", "2", "'1'", "'0'", "2"]);
}

/// A constant choosing between patterns with an `if` (`if K > 0 { W } else
/// { V }`, a struct of patterns too) is a written pattern: hardware reads,
/// initializes from and indexes it as the testbench does.
#[test]
fn conditional_pattern_constants_fold_in_hardware() {
    let source = r#"module frpc_conditional;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);
pub struct Pair { pub a: Word<4>, pub u: unsigned<4> }

const K: integer = 1;
const W: Word<4> = "10XZ";
const V: Word<4> = "0101";
const P: Pair = Pair { .a = "1Z0X", .u = 10 };
const Q: Pair = Pair { .a = "0000", .u = 3 };
const C1: Word<4> = if K > 0 { W } else { V };
const C3: Word<4> = if K > 5 { W } else { "X1X1" };
const CP: Pair = if K > 0 { P } else { Q };

entity Top { c1: Word<4> out, c3: Word<4> out, cp: Pair out, l: Logic out, s: Word<2> out }
impl Top {
    let lc: Word<4> = C1;
    let ls: Word<2> = CP.a[2..1];
    c1 = lc; c3 = C3; cp = CP; l = C1[1]; s = ls;
}

#[test] entity Probe {}
impl Probe {
    let c1: Word<4>; let c3: Word<4>; let cp: Pair; let l: Logic; let s: Word<2>;
    let top: Top = { .c1 = c1, .c3 = c3, .cp = cp, .l = l, .s = s };
    run: process {
        await 1ns;
        print!("h {:?} {:?} {:?} {:?} {:?} {:?}", c1, c3, cp.a, cp.u, l, s);
        print!("t {:?} {:?} {:?} {:?} {:?} {:?}", C1, C3, CP.a, CP.u, C1[1], CP.a[2..1]);
        finish();
    }
}
"#;
    let lines = run("conditional", source);
    let expected = ["10XZ", "X1X1", "1Z0X", "10", "'X'", "Z0"];
    assert_line(&lines, "h", &expected);
    assert_line(&lines, "t", &expected);
}
