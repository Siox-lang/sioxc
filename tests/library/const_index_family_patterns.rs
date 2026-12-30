//! An element or slice of a vector-family constant is a constant: the shared
//! evaluator indexes and slices a family's bit pattern and a packed word's
//! number at the family's labels (the left one the MSB, #853), so a signal
//! or constant initialized from one (`let e: Logic = W[1];`, `const H:
//! unsigned<2> = U[3..2];`, `= T[1][3]`) is no longer E-P021, and hardware,
//! the testbench and generate branches read the same value. An index
//! outside the family's range stays the checker's E-P003.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, siox::compiler::Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_cifp_{name}_{}", std::process::id()));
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

/// Signals and constants initialized from elements and slices of a user
/// family pattern, a table of patterns, a packed word's number (unsigned,
/// signed, wider than 64 bits) and a packed word holding metavalues, read
/// in hardware beside the testbench's direct reads of the same expressions.
#[test]
fn initializers_from_elements_and_slices_agree() {
    let source = r#"module cifp_init;

use std::bits::unsigned;
use std::bits::signed;
#[vector] pub struct Word([Logic]);

const W: Word<4> = "1Z0X";
const T: [Word<4>; 2] = ["1010", "X01Z"];
const U: unsigned<4> = 10;
const SG: signed<4> = -6;
const WD: unsigned<72> = 1 << 70;
const M: unsigned<4> = "10XZ";

const E: Logic = W[1];
const T1: Word<4> = T[1];
const S: Word<2> = W[2..1];
const TS: Word<2> = T[1][2..1];
const UE: Logic = U[1];
const H: unsigned<2> = U[3..2];
const HS: unsigned<3> = unsigned<3>(SG[3..1]);
const MS: unsigned<2> = M[3..2];
const MZ: Word<2> = W[1..0];

entity Top { l: [Logic; 6] out, c: [Logic; 3] out, t1: Word<4> out, s: Word<2> out,
             s0: Logic out, ts: Word<2> out, h: unsigned<2> out, hs: unsigned<3> out,
             ms: unsigned<2> out, mz: Word<2> out }
impl Top {
    let lw: Logic = W[1];
    let lt: Logic = T[1][3];
    let lu: Logic = U[1];
    let ls: Logic = SG[0];
    let ld: Logic = WD[70];
    let lm: Logic = M[1];
    l[0] = lw; l[1] = lt; l[2] = lu; l[3] = ls; l[4] = ld; l[5] = lm;
    c[0] = E; c[1] = UE; c[2] = T1[3];
    t1 = T1; s = S; s0 = S[0]; ts = TS; h = H; hs = HS; ms = MS; mz = MZ;
}

#[test] entity Probe {}
impl Probe {
    let l: [Logic; 6]; let c: [Logic; 3]; let t1: Word<4>; let s: Word<2>; let s0: Logic;
    let ts: Word<2>; let h: unsigned<2>; let hs: unsigned<3>; let ms: unsigned<2>; let mz: Word<2>;
    let top: Top = { .l = l, .c = c, .t1 = t1, .s = s, .s0 = s0, .ts = ts, .h = h, .hs = hs,
                     .ms = ms, .mz = mz };
    run: process {
        await 1ns;
        print!("hl {:?} {:?} {:?} {:?} {:?} {:?}", l[0], l[1], l[2], l[3], l[4], l[5]);
        print!("tl {:?} {:?} {:?} {:?} {:?} {:?}", W[1], T[1][3], U[1], SG[0], WD[70], M[1]);
        print!("hc {:?} {:?} {:?}", c[0], c[1], c[2]);
        print!("tc {:?} {:?} {:?}", E, UE, T1[3]);
        print!("hv {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}", t1, s, s0, ts, h, hs, ms, mz);
        print!("tv {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}", T1, S, S[0], TS, H, HS, MS, MZ);
        finish();
    }
}
"#;
    let lines = run("init", source);
    let elements = ["'0'", "'X'", "'1'", "'0'", "'1'", "'X'"];
    assert_line(&lines, "hl", &elements);
    assert_line(&lines, "tl", &elements);
    assert_line(&lines, "hc", &["'0'", "'1'", "'X'"]);
    assert_line(&lines, "tc", &["'0'", "'1'", "'X'"]);
    let values = ["X01Z", "Z0", "'0'", "01", "2", "5", "2", "0X"];
    assert_line(&lines, "hv", &values);
    assert_line(&lines, "tv", &values);
}

/// An ascending family (`Word<0..3>`, `unsigned<0..3>`) labels its first
/// character 0: its elements and slices read the same in a hardware
/// initializer, a hardware driver, a generate branch and the testbench
/// (whose direct reads of an ascending constant counted from the right).
#[test]
fn ascending_ranges_label_the_msb_left() {
    let source = r#"module cifp_ascending;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

const A: Word<0..3> = "1Z0X";
const UA: unsigned<0..3> = 10;
const HA: unsigned<2> = UA[0..1];
const SA: Word<2> = A[1..2];

entity Top { i: [Logic; 4] out, d: [Logic; 4] out, u: [Logic; 4] out, g: [Bit; 4] out,
             ha: unsigned<2> out, sa: Word<2> out }
impl Top {
    let i0: Logic = A[0]; let i1: Logic = A[1]; let i2: Logic = A[2]; let i3: Logic = A[3];
    let u0: Logic = UA[0]; let u3: Logic = UA[3];
    i[0] = i0; i[1] = i1; i[2] = i2; i[3] = i3;
    d[0] = A[0]; d[1] = A[1]; d[2] = A[2]; d[3] = A[3];
    u[0] = u0; u[1] = UA[1]; u[2] = UA[2]; u[3] = u3;
    if A[0] == '1' { g[0] = '1'; } else { g[0] = '0'; }
    if A[3] == 'X' { g[1] = '1'; } else { g[1] = '0'; }
    if UA[0] == '1' { g[2] = '1'; } else { g[2] = '0'; }
    if UA[3] == '0' { g[3] = '1'; } else { g[3] = '0'; }
    ha = HA; sa = SA;
}

#[test] entity Probe {}
impl Probe {
    let i: [Logic; 4]; let d: [Logic; 4]; let u: [Logic; 4]; let g: [Bit; 4];
    let ha: unsigned<2>; let sa: Word<2>;
    let top: Top = { .i = i, .d = d, .u = u, .g = g, .ha = ha, .sa = sa };
    run: process {
        await 1ns;
        print!("i {:?} {:?} {:?} {:?}", i[0], i[1], i[2], i[3]);
        print!("d {:?} {:?} {:?} {:?}", d[0], d[1], d[2], d[3]);
        print!("t {:?} {:?} {:?} {:?}", A[0], A[1], A[2], A[3]);
        print!("u {:?} {:?} {:?} {:?}", u[0], u[1], u[2], u[3]);
        print!("tu {:?} {:?} {:?} {:?}", UA[0], UA[1], UA[2], UA[3]);
        print!("g {:?} {:?} {:?} {:?}", g[0], g[1], g[2], g[3]);
        print!("tg {:?} {:?} {:?} {:?}", A[0] == '1', A[3] == 'X', UA[0] == '1', UA[3] == '0');
        print!("s {:?} {:?} {:?} {:?}", ha, sa, HA, SA);
        finish();
    }
}
"#;
    let lines = run("ascending", source);
    for name in ["i", "d", "t"] {
        assert_line(&lines, name, &["'1'", "'Z'", "'0'", "'X'"]);
    }
    for name in ["u", "tu"] {
        assert_line(&lines, name, &["'1'", "'0'", "'1'", "'0'"]);
    }
    assert_line(&lines, "g", &["'1'", "'1'", "'1'", "'1'"]);
    assert_line(&lines, "tg", &["true", "true", "true", "true"]);
    assert_line(&lines, "s", &["2", "Z0", "2", "Z0"]);
}

/// An index or slice bound outside the family's range, written or from a
/// constant or a generic parameter, is the checker's E-P003 wherever it
/// sits: a constant, a signal initializer, a generate condition.
#[test]
fn out_of_range_constant_indices_are_errors() {
    let source = r#"module cifp_range;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

const W: Word<4> = "1Z0X";
const A: Word<0..3> = "1Z0X";
const U: unsigned<4> = 10;
const K: integer = 5;
const E: Logic = W[K];
const H: unsigned<2> = U[5..4];

entity Top<N: integer> { a: Logic out, b: Logic out, g: Bit out }
impl<N: integer> Top<N> {
    let e: Logic = W[N];
    let f: Logic = A[4];
    a = e; b = f;
    if U[N] == '1' { g = '1'; } else { g = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let a: Logic; let b: Logic; let g: Bit;
    let top: Top<6> = { .a = a, .b = b, .g = g };
    run: process { await 1ns; print!("{:?} {:?}", E, H); finish(); }
}
"#;
    let (dir, compilation) = compile("range", source);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!compilation.succeeded());
    let rendered = compilation.render_diagnostics();
    let line_of = |offset: u32| source[..offset as usize].matches('\n').count() + 1;
    for (line, bit) in [(10, 5), (11, 5), (11, 4), (15, 6), (16, 4), (18, 6)] {
        assert!(
            compilation.diagnostics().iter().any(|diagnostic| {
                diagnostic.code == Some("E-P003")
                    && diagnostic
                        .message
                        .starts_with(&format!("bit {bit} is outside"))
                    && diagnostic
                        .primary
                        .is_some_and(|span| line_of(span.start) == line)
            }),
            "no E-P003 for bit {bit} on line {line}:\n{rendered}"
        );
    }
    assert!(
        !rendered.contains("E-P021"),
        "an out-of-range index is not a non-constant initializer:\n{rendered}"
    );
}
