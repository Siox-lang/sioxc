//! `overflowing_*`, `checked_*` and `saturating_mul` of the packed numbers.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_bits_checked_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

/// What the test prints, line by line, without the runner's own lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let (ok, diagnostics, binary) = build(name, source);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{text}");
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn unsigned_results_and_edges() {
    let out = run(
        "unsigned_ops",
        r#"module unsigned_ops;
#[test] entity Tb {}
impl Tb { process {
let a: unsigned<8> = 200; let b: unsigned<8> = 100; print!("{} {} {} {}", a.overflowing_add(b), a.overflowing_add(55), a.overflowing_sub(b), b.overflowing_sub(a));
print!("{} {} {} {}", a.overflowing_mul(b), b.overflowing_mul(2), a.saturating_mul(b), b.saturating_mul(2));
print!("{} {} {} {}", a.checked_div(0), a.checked_div(b), a.checked_rem(b), a.checked_rem(0)); print!("{} {} {} {}", a.checked_shl(8), b.checked_shl(1), a.checked_shr(3), a.checked_neg()); print!("{} {} {}", b.checked_pow(1), b.checked_pow(2), b.checked_pow(0));
let z: unsigned<8> = 0; print!("{}", z.checked_neg());
} }
"#,
    );
    assert_eq!(
        out,
        [
            "(44, true) (255, false) (100, false) (156, true)",
            "(32, true) (200, false) 255 200",
            "None Some(2) Some(0) None",
            "None Some(200) Some(25) None",
            "Some(100) None Some(1)",
            "Some(0)"
        ]
    );
}

#[test]
fn signed_results_and_edges() {
    let out = run(
        "signed_ops",
        r#"module signed_ops;
#[test] entity Tb {}
impl Tb { process {
let a: signed<8> = -128; let b: signed<8> = -1; let c: signed<8> = 100; print!("{} {} {} {}", a.overflowing_add(b), c.overflowing_add(c), a.overflowing_sub(c), c.overflowing_sub(b));
print!("{} {} {} {}", a.overflowing_mul(b), c.overflowing_mul(b), c.saturating_mul(c), a.saturating_mul(c));
print!("{} {} {} {} {}", a.checked_div(b), a.checked_div(0), a.checked_div(c), a.checked_rem(b), a.checked_rem(c)); print!("{} {} {} {}", a.checked_neg(), b.checked_neg(), a.checked_abs(), b.checked_abs()); print!("{} {} {}", b.checked_pow(3), c.checked_pow(2), a.checked_shr(2)); 
} }
"#,
    );
    assert_eq!(
        out,
        [
            "(127, true) (-56, true) (28, true) (101, false)",
            "(-128, true) (-100, false) 127 -128",
            "None None Some(-1) None Some(-28)",
            "None Some(1) None Some(1)",
            "Some(-1) None Some(-32)"
        ]
    );
}

#[test]
fn every_pair_of_four_bits_agrees_with_integers() {
    let out = run(
        "pairs",
        r#"module pairs;
#[test] entity Tb {}
impl Tb { process {
let bad: integer = 0;
for i in 0..15 { for j in 0..15 {
 let a: unsigned<4> = i; let b: unsigned<4> = j;
 let s: (unsigned<4>, Bool) = a.overflowing_add(b); if integer(s.0) != (i + j) % 16 or s.1 != (i + j > 15) { bad = bad + 1; }
 s = a.overflowing_sub(b); if integer(s.0) != (i - j + 16) % 16 or s.1 != (i < j) { bad = bad + 1; }
 s = a.overflowing_mul(b); if integer(s.0) != (i * j) % 16 or s.1 != (i * j > 15) { bad = bad + 1; }
 let m: unsigned<4> = a.saturating_mul(b); let w: integer = i * j; if w > 15 { w = 15; } if integer(m) != w { bad = bad + 1; }
 let x: signed<4> = i - 8; let y: signed<4> = j - 8; let p: integer = i - 8; let q: integer = j - 8;
 let t: (signed<4>, Bool) = x.overflowing_add(y); let r: signed<4> = signed<4>(p + q); if t.0 != r or t.1 != (p + q > 7 or p + q < -8) { bad = bad + 1; }
 t = x.overflowing_sub(y); r = signed<4>(p - q); if t.0 != r or t.1 != (p - q > 7 or p - q < -8) { bad = bad + 1; }
 t = x.overflowing_mul(y); r = signed<4>(p * q); if t.0 != r or t.1 != (p * q > 7 or p * q < -8) { bad = bad + 1; }
 let v: integer = p * q; if v > 7 { v = 7; } if v < -8 { v = -8; } r = signed<4>(v); if x.saturating_mul(y) != r { bad = bad + 1; }
 if x.checked_div(y).is_none() != (q == 0 or (p == -8 and q == -1)) { bad = bad + 1; }
} }
print!("bad {}", bad);
} }
"#,
    );
    assert_eq!(out, ["bad 0"]);
}

#[test]
fn full_words_and_wider() {
    let out = run(
        "wide_ops",
        r#"module wide_ops;
#[test] entity Tb {}
impl Tb { process {
let a: unsigned<64> = 0xFFFFFFFFFFFFFFFF; print!("{} {}", a.overflowing_mul(2), a.saturating_mul(1)); let b: signed<64> = 1; b = b << 63; print!("{} {}", b.overflowing_mul(-1), b.checked_neg());
let c: unsigned<100> = 7; print!("{}", c.overflowing_mul(c));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "(18446744073709551614, true) 18446744073709551615",
            "(-9223372036854775808, true) None",
            "(49, false)"
        ]
    );
}

#[test]
fn they_work_in_hardware() {
    let out = run(
        "alu",
        r#"module alu;
entity Alu { a: signed<8> in, b: signed<8> in, u: unsigned<8> in, v: unsigned<8> in, sum: signed<8> out, over: Bool out, sat: signed<8> out, usat: unsigned<8> out, uo: Bool out }
impl Alu { process { let s: (signed<8>, Bool) = a.overflowing_add(b); sum = s.0; over = s.1; sat = a.saturating_mul(b); let p: (unsigned<8>, Bool) = u.overflowing_mul(v); usat = p.0; uo = p.1; } }
#[test] entity Tb {}
impl Tb { let a: signed<8> = -100; let b: signed<8> = -100; let u: unsigned<8> = 16; let v: unsigned<8> = 17; let sum: signed<8>; let over: Bool; let sat: signed<8>; let usat: unsigned<8>; let uo: Bool;
 let dut: Alu = { .a = a, .b = b, .u = u, .v = v, .sum = sum, .over = over, .sat = sat, .usat = usat, .uo = uo };
 process { await 1ns; print!("{} {} {} {} {}", sum, over, sat, usat, uo); a = 3; b = -50; u = 15; await 1ns; print!("{} {} {} {} {}", sum, over, sat, usat, uo); b = -5; await 1ns;  print!("{} {} {}", sum, over, sat); } }
"#,
    );
    assert_eq!(
        out,
        [
            "56 true 127 16 true",
            "-47 false -128 255 false",
            "-2 false -15"
        ]
    );
}
