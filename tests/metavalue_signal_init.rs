//! A signal initialized from a metavalue pattern powers on at it, companion
//! included: `let s: Word<4> = M;` with `const M: Word<4> = "10XZ"` (also
//! `unsigned<4>`, a struct or a table initialized from constants holding
//! patterns) reads `10XZ` before anything drives it, as nvc's
//! `signal s: std_logic_vector(3 downto 0) := "10XZ";` does. Hardware
//! initializers from such constants were E-P021, or seeded the value plane
//! alone. A runtime-indexed element of a table of patterns (`tbl[i][2]`)
//! keeps its metavalue.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Compile `source` as a test executable, run it, and return its lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_msi_{name}_{}", std::process::id()));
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

const PATTERNS: &str = r#"
use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

pub struct Pair { pub a: Word<4>, pub b: unsigned<4> }

const M: Word<4> = "10XZ";
const U: unsigned<4> = "10XZ";
const P: Pair = Pair { .a = "1X0Z", .b = "Z01X" };
const T: [Word<4>; 2] = ["1010", "X01Z"];
"#;

/// Testbench signals read their initializers at time 0, before any
/// assignment, and the assigned values after.
#[test]
fn testbench_signals_power_on_at_their_patterns() {
    let source = format!(
        r#"module msi_tb;
{PATTERNS}
#[test] entity Probe {{}}
impl Probe {{
    let s: Word<4> = M;
    let u: unsigned<4> = U;
    let d: unsigned<4> = "10XZ";
    let p: Pair = P;
    let t: [Word<4>; 2] = T;
    run: process {{
        print!("s {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", s, u[3], u[2], u[1], u[0]);
        print!("d {{:?}} {{:?}} {{:?}} {{:?}}", d[3], d[2], d[1], d[0]);
        print!("p {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", p.a, p.b[3], p.b[2], p.b[1], p.b[0]);
        print!("t {{:?}} {{:?}}", t[0], t[1]);
        s = "0110"; u = "0110"; p.a = "1111"; t[1] = "0000";
        await 1ns;
        print!("s1 {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", s, u[3], u[2], u[1], u[0]);
        print!("p1 {{:?}} {{:?}}", p.a, t[1]);
        finish();
    }}
}}
"#
    );
    let lines = run("tb", &source);
    assert_line(&lines, "s", &["10XZ", "'1'", "'0'", "'X'", "'Z'"]);
    assert_line(&lines, "d", &["'1'", "'0'", "'X'", "'Z'"]);
    assert_line(&lines, "p", &["1X0Z", "'Z'", "'0'", "'1'", "'X'"]);
    assert_line(&lines, "t", &["1010", "X01Z"]);
    assert_line(&lines, "s1", &["0110", "'0'", "'1'", "'1'", "'0'"]);
    assert_line(&lines, "p1", &["1111", "0000"]);
}

/// Hardware signals initialized from pattern constants (scalar, struct and
/// table) and from literals drive their power-on values, metavalues
/// included, until a clocked process assigns them.
#[test]
fn hardware_signals_power_on_at_their_patterns() {
    let source = format!(
        r#"module msi_hw;
{PATTERNS}
entity Top {{ clk: Bit in, os: Word<4> out, ou: unsigned<4> out, od: unsigned<4> out,
             ow: Word<4> out, opa: Word<4> out, opb: unsigned<4> out, ot0: Word<4> out,
             ot1: Word<4> out }}
impl Top {{
    let s: Word<4> = M;
    let u: unsigned<4> = U;
    let d: unsigned<4> = "10XZ";
    let w: Word<4> = "10XZ";
    let p: Pair = P;
    let t: [Word<4>; 2] = T;
    os = s; ou = u; od = d; ow = w; opa = p.a; opb = p.b; ot0 = t[0]; ot1 = t[1];
    reg: process {{
        if clk.rising() {{
            s = "0110"; u = "0110"; p.a = "1111"; p.b = "0001"; t[1] = "0000";
        }}
    }}
}}

#[test] entity Probe {{}}
impl Probe {{
    let clk: Bit;
    let os: Word<4>; let ou: unsigned<4>; let od: unsigned<4>; let ow: Word<4>;
    let opa: Word<4>; let opb: unsigned<4>; let ot0: Word<4>; let ot1: Word<4>;
    let top: Top = {{ .clk = clk, .os = os, .ou = ou, .od = od, .ow = ow, .opa = opa,
                      .opb = opb, .ot0 = ot0, .ot1 = ot1 }};
    run: process {{
        await 1ns;
        print!("s {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", os, ou[3], ou[2], ou[1], ou[0]);
        print!("d {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", ow, od[3], od[2], od[1], od[0]);
        print!("p {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", opa, opb[3], opb[2], opb[1], opb[0]);
        print!("t {{:?}} {{:?}}", ot0, ot1);
        clk = '1';
        await 1ns;
        print!("s1 {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", os, ou[3], ou[2], ou[1], ou[0]);
        print!("p1 {{:?}} {{:?}} {{:?}} {{:?}} {{:?}}", opa, opb[3], opb[2], opb[1], opb[0]);
        print!("t1 {{:?}} {{:?}}", ot0, ot1);
        finish();
    }}
}}
"#
    );
    let lines = run("hw", &source);
    assert_line(&lines, "s", &["10XZ", "'1'", "'0'", "'X'", "'Z'"]);
    assert_line(&lines, "d", &["10XZ", "'1'", "'0'", "'X'", "'Z'"]);
    assert_line(&lines, "p", &["1X0Z", "'Z'", "'0'", "'1'", "'X'"]);
    assert_line(&lines, "t", &["1010", "X01Z"]);
    assert_line(&lines, "s1", &["0110", "'0'", "'1'", "'1'", "'0'"]);
    assert_line(&lines, "p1", &["1111", "'0'", "'0'", "'0'", "'1'"]);
    assert_line(&lines, "t1", &["1010", "0000"]);
}

/// A runtime index into a local or constant table of patterns, then an
/// element (`tbl[i][2]`), reads that element's whole value, metavalues
/// included; so does a pattern field of a table of structs, local
/// (initialized from a constant) or constant.
#[test]
fn runtime_indexed_elements_of_pattern_tables_keep_their_metavalues() {
    let source = r#"module msi_index;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);
pub struct Row { pub w: Word<4>, pub k: [unsigned<4>; 2] }

const T: [Word<4>; 2] = ["1Z0X", "X01Z"];
const R: [Row; 2] = [Row { .w = "1Z0X", .k = ["X001", "10Z0"] },
                     Row { .w = "X01Z", .k = ["0X10", "Z111"] }];

entity Top { i: integer<0..1> in, l: [Logic; 4] out, c: [Logic; 4] out, u: [Logic; 4] out,
             r: [Logic; 4] out, lr: [Logic; 4] out, k: [Logic; 2] out }
impl Top {
    let tbl: [Word<4>; 2] = ["1Z0X", "X01Z"];
    let ut: [unsigned<4>; 2] = ["1Z0X", "X01Z"];
    let rr: [Row; 2] = R;
    l[0] = tbl[i][0]; l[1] = tbl[i][1]; l[2] = tbl[i][2]; l[3] = tbl[i][3];
    c[0] = T[i][0]; c[1] = T[i][1]; c[2] = T[i][2]; c[3] = T[i][3];
    u[0] = ut[i][0]; u[1] = ut[i][1]; u[2] = ut[i][2]; u[3] = ut[i][3];
    r[0] = R[i].w[0]; r[1] = R[i].w[1]; r[2] = R[i].w[2]; r[3] = R[i].w[3];
    lr[0] = rr[i].w[0]; lr[1] = rr[i].w[1]; lr[2] = rr[i].w[2]; lr[3] = rr[i].w[3];
    k[0] = R[i].k[1][1]; k[1] = rr[i].k[0][3];
}

#[test] entity Probe {}
impl Probe {
    let i: integer<0..1>; let l: [Logic; 4]; let c: [Logic; 4]; let u: [Logic; 4];
    let r: [Logic; 4]; let lr: [Logic; 4]; let k: [Logic; 2];
    let top: Top = { .i = i, .l = l, .c = c, .u = u, .r = r, .lr = lr, .k = k };
    run: process {
        for n in 0..1 {
            i = n;
            await 1ns;
            print!("l{} {:?} {:?} {:?} {:?}", n, l[0], l[1], l[2], l[3]);
            print!("c{} {:?} {:?} {:?} {:?}", n, c[0], c[1], c[2], c[3]);
            print!("u{} {:?} {:?} {:?} {:?}", n, u[0], u[1], u[2], u[3]);
            print!("r{} {:?} {:?} {:?} {:?}", n, r[0], r[1], r[2], r[3]);
            print!("lr{} {:?} {:?} {:?} {:?}", n, lr[0], lr[1], lr[2], lr[3]);
            print!("k{} {:?} {:?}", n, k[0], k[1]);
        }
        finish();
    }
}
"#;
    let lines = run("index", source);
    let row0 = ["'X'", "'0'", "'Z'", "'1'"];
    let row1 = ["'Z'", "'1'", "'0'", "'X'"];
    for name in ["l", "c", "u", "r", "lr"] {
        assert_line(&lines, &format!("{name}0"), &row0);
        assert_line(&lines, &format!("{name}1"), &row1);
    }
    assert_line(&lines, "k0", &["'Z'", "'X'"]);
    assert_line(&lines, "k1", &["'1'", "'0'"]);
}
