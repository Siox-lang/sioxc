//! Hardware reads a `#[vector]` family constant the way the testbench and
//! elaboration do: an `==` between two constants of a family with its own
//! `Eq` impl calls that impl (the kernel's element-wise comparison was used,
//! because a constant path had no family in IR), a constant pattern is
//! indexed and sliced (E-P017), and family patterns inside struct fields and
//! table elements are materialized field and element-wise.

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Compile `source` as a test executable, run it, and return its lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_hfc_{name}_{}", std::process::id()));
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

/// A family whose `Eq` ignores element 0 says `"1010" == "1011"`, which
/// the kernel's element-wise comparison denies. Hardware on two constants,
/// hardware on a signal and a constant, a generate branch and the
/// testbench all call the impl.
#[test]
fn hardware_constant_equality_calls_the_family_eq() {
    let source = r#"module hfc_eq;

#[vector] pub struct Odd([Logic]);
impl Eq<Odd> for Odd {
    fn eq(rhs: Odd) -> Bool {
        return self[3] == rhs[3] and self[2] == rhs[2] and self[1] == rhs[1];
    }
}

const A: Odd<4> = "1010";
const B: Odd<4> = "1011";
const C: Odd<4> = "0010";

entity Top { e: Bit out, f: Bit out, s: Bit out, n: Bit out, g: Bit out, h: Bit out }
impl Top {
    let a: Odd<4> = A;
    e = if A == B { '1' } else { '0' };
    f = if A == C { '1' } else { '0' };
    s = if a == B { '1' } else { '0' };
    n = if A != B { '1' } else { '0' };
    if A == B { g = '1'; } else { g = '0'; }
    if A == C { h = '1'; } else { h = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let e: Bit; let f: Bit; let s: Bit; let n: Bit; let g: Bit; let h: Bit;
    let top: Top = { .e = e, .f = f, .s = s, .n = n, .g = g, .h = h };
    run: process {
        await 1ns;
        print!("hw {:?} {:?} {:?} {:?} {:?} {:?}", e, f, s, n, g, h);
        print!("tb {:?} {:?} {:?} {:?}", A == B, A == C, A != B, A == B);
        finish();
    }
}
"#;
    let lines = run("eq", source);
    assert_line(&lines, "hw", &["'1'", "'0'", "'1'", "'0'", "'1'", "'0'"]);
    assert_line(&lines, "tb", &["true", "false", "false", "true"]);
}

/// Hardware indexes and slices a constant pattern, metavalue elements
/// included, as the testbench does.
#[test]
fn hardware_indexes_and_slices_constant_patterns() {
    let source = r#"module hfc_index;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

const U: unsigned<4> = "10XZ";
const W: Word<4> = "1Z0X";

entity Top { u1: Logic out, u3: Logic out, w0: Logic out, w2: Logic out,
             ws: Word<2> out, us: unsigned<2> out }
impl Top {
    u1 = U[1]; u3 = U[3]; w0 = W[0]; w2 = W[2];
    ws = W[2..1]; us = U[1..0];
}

#[test] entity Probe {}
impl Probe {
    let u1: Logic; let u3: Logic; let w0: Logic; let w2: Logic;
    let ws: Word<2>; let us: unsigned<2>;
    let top: Top = { .u1 = u1, .u3 = u3, .w0 = w0, .w2 = w2, .ws = ws, .us = us };
    run: process {
        await 1ns;
        print!("hw {:?} {:?} {:?} {:?} {:?} {:?} {:?}", u1, u3, w0, w2, ws, us[1], us[0]);
        let ts: unsigned<2> = U[1..0];
        print!("tb {:?} {:?} {:?} {:?} {:?} {:?} {:?}", U[1], U[3], W[0], W[2], W[2..1], ts[1], ts[0]);
        finish();
    }
}
"#;
    let lines = run("index", source);
    let expected = ["'X'", "'1'", "'X'", "'Z'", "Z0", "'X'", "'Z'"];
    assert_line(&lines, "hw", &expected);
    assert_line(&lines, "tb", &expected);
}

/// Family patterns inside a struct constant's fields and a table
/// constant's elements, metavalues included, read in hardware field and
/// element-wise, beside the testbench's reads of the same constants.
#[test]
fn hardware_reads_family_patterns_in_structs_and_tables() {
    let source = r#"module hfc_aggregate;

use std::bits::unsigned;
#[vector] pub struct Word([Logic]);

pub struct Pair { pub a: Word<4>, pub b: unsigned<4> }

const P: Pair = Pair { .a = "10XZ", .b = "0110" };
const T: [Word<4>; 2] = ["1010", "X01Z"];

entity Top { pa: Word<4> out, pb: unsigned<4> out, t0: Word<4> out, t1: Word<4> out,
             p: Pair out, t1b: Logic out }
impl Top {
    pa = P.a; pb = P.b; t0 = T[0]; t1 = T[1]; p = P; t1b = T[1][3];
}

#[test] entity Probe {}
impl Probe {
    let pa: Word<4>; let pb: unsigned<4>; let t0: Word<4>; let t1: Word<4>;
    let p: Pair; let t1b: Logic;
    let top: Top = { .pa = pa, .pb = pb, .t0 = t0, .t1 = t1, .p = p, .t1b = t1b };
    run: process {
        await 1ns;
        print!("hw {:?} {:?} {:?} {:?} {:?} {:?} {:?}", pa, pb, t0, t1, p.a, p.b, t1b);
        print!("tb {:?} {:?} {:?} {:?} {:?} {:?} {:?}", P.a, P.b, T[0], T[1], P.a, P.b, T[1][3]);
        finish();
    }
}
"#;
    let lines = run("aggregate", source);
    let expected = ["10XZ", "6", "1010", "X01Z", "10XZ", "6", "'X'"];
    assert_line(&lines, "hw", &expected);
    assert_line(&lines, "tb", &expected);
}

/// A generate branch reads a constant's element and a struct constant's
/// family field, as hardware and the testbench do.
#[test]
fn generate_branches_on_constant_elements_and_fields() {
    let source = r#"module hfc_generate;

#[vector] pub struct Word([Logic]);
pub struct Pair { pub a: Word<4>, pub b: Word<4> }

const W: Word<4> = "1Z0X";
const P: Pair = Pair { .a = "10XZ", .b = "0110" };

entity Top { g: [Bit; 3] out, e: [Bit; 3] out }
impl Top {
    if W[2] == 'Z' { g[0] = '1'; } else { g[0] = '0'; }
    if P.a == "10XZ" { g[1] = '1'; } else { g[1] = '0'; }
    if P.b == "0111" { g[2] = '1'; } else { g[2] = '0'; }
    e[0] = if W[2] == 'Z' { '1' } else { '0' };
    e[1] = if P.a == "10XZ" { '1' } else { '0' };
    e[2] = if P.b == "0111" { '1' } else { '0' };
}

#[test] entity Probe {}
impl Probe {
    let g: [Bit; 3]; let e: [Bit; 3];
    let top: Top = { .g = g, .e = e };
    run: process {
        await 1ns;
        print!("g {:?} {:?} {:?}", g[0], g[1], g[2]);
        print!("e {:?} {:?} {:?}", e[0], e[1], e[2]);
        print!("tb {:?} {:?} {:?}", W[2] == 'Z', P.a == "10XZ", P.b == "0111");
        finish();
    }
}
"#;
    let lines = run("generate", source);
    assert_line(&lines, "g", &["'1'", "'1'", "'0'"]);
    assert_line(&lines, "e", &["'1'", "'1'", "'0'"]);
    assert_line(&lines, "tb", &["true", "true", "false"]);
}

/// Every element of a constant pattern and of a table constant's pattern,
/// read one at a time in hardware, is its whole value, metavalues
/// included, as a block-local copy's, the testbench's and a generate
/// branch's (whose conditions on `'X'` and `'Z'` elements held false).
#[test]
fn element_reads_of_constant_patterns_keep_their_metavalues() {
    let source = r#"module hfc_elements;

#[vector] pub struct Word([Logic]);

const W: Word<4> = "1Z0X";
const T: [Word<4>; 1] = ["1Z0X"];

entity Top { w: [Logic; 4] out, t: [Logic; 4] out, l: [Logic; 4] out, g: [Bit; 4] out }
impl Top {
    let lw: Word<4> = "1Z0X";
    w[0] = W[0]; w[1] = W[1]; w[2] = W[2]; w[3] = W[3];
    t[0] = T[0][0]; t[1] = T[0][1]; t[2] = T[0][2]; t[3] = T[0][3];
    l[0] = lw[0]; l[1] = lw[1]; l[2] = lw[2]; l[3] = lw[3];
    if W[0] == 'X' { g[0] = '1'; } else { g[0] = '0'; }
    if W[1] == '0' { g[1] = '1'; } else { g[1] = '0'; }
    if W[2] == 'Z' { g[2] = '1'; } else { g[2] = '0'; }
    if W[3] == '1' { g[3] = '1'; } else { g[3] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let w: [Logic; 4]; let t: [Logic; 4]; let l: [Logic; 4]; let g: [Bit; 4];
    let top: Top = { .w = w, .t = t, .l = l, .g = g };
    run: process {
        await 1ns;
        print!("w {:?} {:?} {:?} {:?}", w[0], w[1], w[2], w[3]);
        print!("t {:?} {:?} {:?} {:?}", t[0], t[1], t[2], t[3]);
        print!("l {:?} {:?} {:?} {:?}", l[0], l[1], l[2], l[3]);
        print!("g {:?} {:?} {:?} {:?}", g[0], g[1], g[2], g[3]);
        print!("tb {:?} {:?} {:?} {:?}", W[0], W[1], W[2], W[3]);
        print!("tt {:?} {:?} {:?} {:?}", T[0][0], T[0][1], T[0][2], T[0][3]);
        finish();
    }
}
"#;
    let lines = run("elements", source);
    let expected = ["'X'", "'0'", "'Z'", "'1'"];
    for name in ["w", "t", "l", "tb", "tt"] {
        assert_line(&lines, name, &expected);
    }
    assert_line(&lines, "g", &["'1'", "'1'", "'1'", "'1'"]);
}
