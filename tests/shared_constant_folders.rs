//! What lowering computed by its own rules is the shared evaluator's now: a
//! literal's suffix, a type's `Default`, a width solved from an argument, and
//! packed words in a constant function (compiler-foundations section 3).

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Compile and run a testbench, and return the lines it prints.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_scf_{name}_{}", std::process::id()));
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
    assert!(output.status.success(), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
    (stdout.lines())
        .filter(|line| {
            !line.is_empty() && !line.starts_with("test ") && !line.starts_with("running ")
        })
        .map(str::to_string)
        .collect()
}

/// A unit over `integer` takes the fraction its step makes whole; a time
/// fills all 64 bits of its word.
#[test]
fn a_fraction_scales_a_units_whole_step() {
    let lines = run(
        "a_fraction_scales_a_units_whole_step",
        r#"module p3;
use std::sim::time;
pub struct dist(integer);
impl Suffix<"km", integer> for dist { static fn suffix(value: integer) -> dist { return dist(value * 1000); } }
#[test]
entity T {}
impl T {
    process {
        let a: dist = 2.5km;
        let t: time = 18446744073709551615fs;
        print!("{} {}", integer(a), t > 1ns);
    }
}
"#,
    );
    assert_eq!(lines, ["2500 true",]);
}

/// A suffix is a function: it branches, calls another and gives a negative
/// number.
#[test]
fn a_suffix_runs_its_body() {
    let lines = run(
        "a_suffix_runs_its_body",
        r#"module p5;
use std::sim::time;
pub struct lim(integer);
fn scale() -> integer { return 7; }
impl Suffix<"q", integer> for lim {
    static fn suffix(v: integer) -> lim { if v > 10 { return lim(v * scale()); } else if v > 5 { return lim(v + 0xFF); } return lim(0 - v); }
}
#[test]
entity T {}
impl T {
    process {
        let a: lim = 11q; let b: lim = 6q; let c: lim = 2q;
        print!("{} {} {}", integer(a), integer(b), integer(c));
        let o: time = 0x10ns;
        print!("{}", o);
    }
}
"#,
    );
    assert_eq!(lines, ["77 261 -2", "16000000",]);
}

/// A `Default` with control flow gives one value in a register, in a
/// testbench local and from the call.
#[test]
fn a_default_runs_its_body() {
    let lines = run(
        "a_default_runs_its_body",
        r#"module p6;
use std::bits::unsigned;
const WIDE: Bool = false;
pub enum Mode { A, B, C }
impl Default for Mode { static fn default() -> Mode { if WIDE { return Mode::C; } return Mode::B; } }
pub enum Kind { X, Y, Z }
impl Default for Kind { static fn default() -> Kind { let k: Kind = Kind::Z; return k; } }
pub enum Early { P, Q, R }
impl Default for Early { static fn default() -> Early { if not WIDE { return Early::R; } return Early::Q; } }
pub struct Level(integer);
impl Default for Level { static fn default() -> Level { return Level(41 + 1); } }
entity Dut { clk: Bit in, m: Mode out, k: Kind out, e: Early out, l: Level out }
impl Dut {
    let mm: Mode; let kk: Kind; let ee: Early; let ll: Level;
    process { if clk.rising() { mm = Mode::A; kk = Kind::X; ee = Early::P; ll = Level(1); } }
    m = mm; k = kk; e = ee; l = ll;
}
fn sq<K: integer>(x: unsigned<K * K>) -> integer { return K; }
fn pw<K: integer>(x: unsigned<(1 << K)>) -> integer { return K; }
#[test]
entity T {}
impl T {
    let clk: Bit; let m: Mode; let k: Kind; let e: Early; let l: Level;
    let d: Dut = { .clk = clk, .m = m, .k = k, .e = e, .l = l };
    process {
        await 1ns;
        print!("hw {} {} {} {}", m, k, e, integer(l));
        let a: Mode; let b: Kind; let c: Early; let g: Level;
        print!("tb {} {} {} {}", a, b, c, integer(g));
        print!("new {} {} {}", Mode::default(), Kind::default(), Early::default());
        let v: unsigned<16> = 3;
        print!("{} {}", sq(v), pw(v));
    }
}
"#,
    );
    assert_eq!(lines, ["hw B Z R 42", "tb B Z R 42", "new B Z R", "4 4",]);
}

/// A match on a word past 128 bits picks one arm in hardware, in a function
/// that runs and in a constant.
#[test]
fn a_wide_word_matches_a_range_in_a_constant() {
    let lines = run(
        "a_wide_word_matches_a_range_in_a_constant",
        r#"module w4;
use std::bits::unsigned;
const A: unsigned<200> = 0x80000000000000000000000000000000000000000000000001;
const LO: unsigned<200> = 0x80000000000000000000000000000000000000000000000000;
fn cls(x: unsigned<200>) -> integer {
  return match x { 0..1000 => 1, LO..0x80000000000000000000000000000000000000000000000002 => 2, 0x90000000000000000000000000000000000000000000000001 => 3, _ => 4 };
}
const C: integer = cls(A);
entity E { x: unsigned<200> in, o: integer out }
impl E { o = match x { 0..1000 => 1, LO..0x80000000000000000000000000000000000000000000000002 => 2, 0x90000000000000000000000000000000000000000000000001 => 3, _ => 4 }; }
#[test]
entity T {}
impl T {
  let x: unsigned<200>; let o: integer;
  let u: E = { .x = x, .o = o };
  process {
    let v: [unsigned<200>; 5] = [7, A, 0x90000000000000000000000000000000000000000000000001, 0x80000000000000000000000000000000000000000000000003, 1001];
    for i in 0..4 { x = v[i]; await 1ns; print!("{} {}", o, cls(v[i])); }
    print!("{}", C);
  }
}
"#,
    );
    assert_eq!(lines, ["1 1", "2 2", "3 3", "4 4", "4 4", "2",]);
}

/// A packed word above `integer` passes through a constant function, a table
/// and a field.
#[test]
fn a_packed_word_keeps_its_top_bit_in_a_constant_function() {
    let lines = run(
        "a_packed_word_keeps_its_top_bit_in_a_constant_function",
        r#"module w6;
use std::bits::unsigned;
const H: unsigned<64> = 0xFFFF_FFFF_FFFF_FFFF;
fn a(x: unsigned<64>) -> unsigned<64> { return x; }
fn b(x: unsigned<64>) -> unsigned<64> { return x - 1; }
fn c(x: unsigned<64>) -> unsigned<64> { let y: unsigned<64> = x; return y; }
fn d(x: unsigned<64>) -> unsigned<64> { let y: unsigned<64> = 0; y = x; return y; }
const A: unsigned<64> = a(H);
const B: unsigned<64> = b(H);
const C: unsigned<64> = c(H);
const D: unsigned<64> = d(H);
#[test]
entity T {}
impl T { process { await 1ns; print!("{} {} {} {}", A,B,C,D); } }
struct P { pub w: unsigned<64>, pub n: integer }
const TT: [unsigned<64>; 2] = [0xFFFF_FFFF_FFFF_FFFE, 1];
const PP: P = { .w = 0xFFFF_FFFF_FFFF_FFFD, .n = 1 };
fn e(i: integer) -> unsigned<64> { return TT[i]; }
fn f(p: P) -> unsigned<64> { return p.w; }
const E1: unsigned<64> = e(0);
const F1: unsigned<64> = f(PP);
const G1: integer = if TT[0] > 5 { 1 } else { 0 };
const M1: integer = match PP.w { 0..9 => 1, _ => 2 };
#[test]
entity T2 {}
impl T2 { process { await 1ns; print!("{} {} {} {}", E1,F1,G1,M1); } }
"#,
    );
    assert_eq!(
        lines,
        [
            "18446744073709551615 18446744073709551614 18446744073709551615 18446744073709551615",
            "18446744073709551614 18446744073709551613 1 2",
        ]
    );
}
