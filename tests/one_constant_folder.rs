//! One constant folder: the checker, elaboration and IR lowering fold every
//! constant form through the shared evaluator, so a generate branch, an IR
//! constant and the native run agree on the same expression
//! (compiler-foundations §3).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_ocf_{name}_{}", std::process::id()));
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
    (dir, compilation)
}

/// Run the test binary and return its printed lines.
fn run(dir: &std::path::Path) -> Vec<String> {
    let output = std::process::Command::new(dir.join("test.bin"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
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

/// Untyped literal arithmetic past `i128` (a testbench `let`, a hardware
/// initializer) is the shared evaluator's exact number, wrapped at the
/// target's width like the constant and the runtime product.
#[test]
fn literal_arithmetic_past_i128_is_the_evaluators_number() {
    let source = r#"module literal_arithmetic;

use std::bits::{unsigned, signed};

pub const C: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 + 7;
pub const N: signed<200> = 0 - 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 - 3;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { y: unsigned<200> out, z: signed<200> out, g: Bit out }
impl Top {
    let h: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 + 7;
    let k: signed<200> = 0 - 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 - 3;
    y = h;
    z = k;
    if C == 1461501637330902918203684832716283019655932477447 {
        let leaf: Leaf = {};
        g = leaf.val;
    } else {
        g = '0';
    }
}

#[test] entity Probe {}
impl Probe {
    let y: unsigned<200>;
    let z: signed<200>;
    let g: Bit;
    let top: Top = { .y = y, .z = z, .g = g };
    let a: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
    let b: signed<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
    run: process {
        await 1ns;
        let t: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 + 7;
        let s: signed<200> = 0 - 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 - 3;
        let r: unsigned<200> = a * 0x1_0000 + 7;
        let q: signed<200> = 0 - b * 0x1_0000 - 3;
        print!("u {} {} {} {}", C, y, t, r);
        print!("s {} {} {} {}", N, z, s, q);
        print!("g {}", g);
        finish();
    }
}
"#;
    let (dir, _) = compile("litarith", source);
    let lines = run(&dir);
    assert_values(
        &lines,
        "u",
        "1461501637330902918203684832716283019655932477447",
        4,
    );
    assert_values(
        &lines,
        "s",
        "-1461501637330902918203684832716283019655932477443",
        4,
    );
    assert_values(&lines, "g", "'1'", 1);
}

/// A packed constant written as a bit string (`x"A5"`, `"1010"`) is a
/// number to the shared evaluator: elaboration places the generate branch
/// it selects, an expression on it folds, and IR reads the same value.
#[test]
fn bit_string_constants_fold_in_the_shared_evaluator() {
    let source = r#"module bit_strings;

use std::bits::{unsigned, signed};

pub const BX: unsigned<8> = x"A5";
pub const BS: unsigned<4> = "1010";
pub const BO: unsigned<9> = o"717";
pub const SUM: unsigned<8> = BX + 1;
pub const LEFT: unsigned<8> = x"0F" + BX;
pub const SN: signed<8> = x"F6";
pub const WIDE: unsigned<136> = x"80_0000_0000_0000_0000_0000_0000_0000_0001";

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { a: Bit out, b: Bit out, c: Bit out, d: Bit out, e: Bit out, f: Bit out, w: Bit out,
             y: unsigned<8> out }
impl Top {
    if BX == 0xA5 { let c_a: Leaf = {}; a = c_a.val; } else { a = '0'; }
    if BS == 10 { let c_b: Leaf = {}; b = c_b.val; } else { b = '0'; }
    if BO == 0x1CF { let c_c: Leaf = {}; c = c_c.val; } else { c = '0'; }
    if SUM == 0xA6 { let c_d: Leaf = {}; d = c_d.val; } else { d = '0'; }
    if LEFT == 0xB4 { let c_e: Leaf = {}; e = c_e.val; } else { e = '0'; }
    if SN < 0 { let c_f: Leaf = {}; f = c_f.val; } else { f = '0'; }
    if (WIDE >> 135) == 1 { let c_w: Leaf = {}; w = c_w.val; } else { w = '0'; }
    y = SUM;
}

#[test] entity Probe {}
impl Probe {
    let a: Bit; let b: Bit; let c: Bit; let d: Bit; let e: Bit; let f: Bit; let w: Bit;
    let y: unsigned<8>;
    let top: Top = { .a = a, .b = b, .c = c, .d = d, .e = e, .f = f, .w = w, .y = y };
    run: process {
        await 1ns;
        let rx: unsigned<8> = x"A5";
        let rs: signed<8> = x"F6";
        print!("bx {} {}", BX, rx);
        print!("sum {} {}", SUM, y);
        print!("left {}", LEFT);
        print!("sn {} {}", SN, rs);
        print!("bs {}", BS);
        print!("bo {}", BO);
        print!("wide {}", WIDE);
        print!("gen {} {} {} {} {} {} {}", a, b, c, d, e, f, w);
        finish();
    }
}
"#;
    let (dir, _) = compile("bitstr", source);
    let lines = run(&dir);
    assert_values(&lines, "bx", "165", 2);
    assert_values(&lines, "sum", "166", 2);
    assert_values(&lines, "left", "180", 1);
    assert_values(&lines, "sn", "-10", 2);
    assert_values(&lines, "bs", "10", 1);
    assert_values(&lines, "bo", "463", 1);
    assert_values(
        &lines,
        "wide",
        "43556142965880123323311949751266331066369",
        1,
    );
    assert_values(&lines, "gen", "'1'", 7);
}

/// A table of packed words and a struct with packed fields fold in the
/// shared evaluator: elaboration places the generate branch an element or
/// a field selects, a packed constant derived from an element folds, and
/// hardware and the testbench read the same values.
#[test]
fn packed_members_of_aggregate_constants_fold_in_the_shared_evaluator() {
    let source = r#"module packed_members;

use std::bits::{unsigned, signed};

struct Pair { pub a: unsigned<8>, pub b: unsigned<8> }

const K: Pair = { .a = 4, .b = 5 };
const P: Pair = { 6, 7 };
const TABLE: [unsigned<8>; 4] = [10, 20, 30, 0xFF];
const DOWN: [unsigned<8>; 3..0] = [10, 20, 30, 40];
const NEST: [[unsigned<8>; 2]; 2] = [[1, 2], [3, 4]];
const SIGNED: [signed<8>; 2] = [-1, 200];
const S: [Pair; 2] = [Pair { .a = 1, .b = 2 }, Pair { .a = 3, .b = 4 }];
const IDX: unsigned<8> = TABLE[1] + 1;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { y: unsigned<8> out, z: unsigned<8> out, g: [Bit; 7] out }
impl Top {
    y = K.a + TABLE[1];
    z = S[1].b + IDX;
    if TABLE[1] == 20 { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if K.b == 5 { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if DOWN[3] == 10 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if NEST[1][0] == 3 { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if SIGNED[1] < 0 { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
    if S[1].a == 3 { let l5: Leaf = {}; g[5] = l5.val; } else { g[5] = '0'; }
    if P.b == 7 { let l6: Leaf = {}; g[6] = l6.val; } else { g[6] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let y: unsigned<8>;
    let z: unsigned<8>;
    let g: [Bit; 7];
    let top: Top = { .y = y, .z = z, .g = g };
    run: process {
        await 1ns;
        print!("y {} {}", y, K.a + TABLE[1]);
        print!("z {} {}", z, S[1].b + IDX);
        print!("t {}", TABLE[3]);
        print!("s {}", SIGNED[1]);
        print!("p {}", P.b);
        print!("n {}", NEST[1][1]);
        print!("d {}", DOWN[0]);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let (dir, _) = compile("members", source);
    let lines = run(&dir);
    assert_values(&lines, "y", "24", 2);
    assert_values(&lines, "z", "25", 2);
    assert_values(&lines, "t", "255", 1);
    assert_values(&lines, "s", "-56", 1);
    assert_values(&lines, "p", "7", 1);
    assert_values(&lines, "n", "4", 1);
    assert_values(&lines, "d", "40", 1);
    assert_values(&lines, "g", "1111111", 1);
}

/// A suffixed literal constant is its `impl Suffix`'s value in the shared
/// evaluator: `5ns`, a fraction of a unit (`1.5ns`), a user integer unit
/// (`4kB`) and a user real unit (`1.5scale10`). Elaboration places the
/// generate branches they select and the native run reads the same values.
#[test]
fn suffix_literal_constants_fold_in_the_shared_evaluator() {
    let source = r#"module suffixes;

use std::sim::time;

pub struct Bytes(integer);
impl Suffix<"kB", integer> for Bytes { static fn suffix(v: integer) -> Bytes { return Bytes(v * 1024); } }
impl Suffix<"scale10", real> for real { static fn suffix(x: real) -> real { return x * 10.0; } }

const T: time = 5ns;
const HALF: time = 1.5ns;
const MEM: Bytes = 4kB;
const R: real = 1.5scale10;
const KB: integer = integer(MEM) / 1024;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { b: integer out, t: time out, h: time out, r: real out, g: [Bit; 5] out }
impl Top {
    b = integer(MEM);
    t = T;
    h = HALF;
    r = R;
    if T == 5000000fs { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if HALF == 1500ps { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if integer(MEM) == 4096 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if R == 15.0 { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if KB == 4 { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let b: integer;
    let t: time;
    let h: time;
    let r: real;
    let g: [Bit; 5];
    let top: Top = { .b = b, .t = t, .h = h, .r = r, .g = g };
    run: process {
        await 1ns;
        let lt: time = 5ns;
        let lh: time = 1.5ns;
        print!("b {} {}", b, integer(MEM));
        print!("t {} {} {}", t, T, lt);
        print!("h {} {} {}", h, HALF, lh);
        print!("r {} {}", r, R);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let (dir, _) = compile("suffix", source);
    let lines = run(&dir);
    assert_values(&lines, "b", "4096", 2);
    assert_values(&lines, "t", "5000000", 3);
    assert_values(&lines, "h", "1500000", 3);
    assert_values(&lines, "r", "15", 2);
    assert_values(&lines, "g", "11111", 1);
}

/// A slice of a constant table (`DOWN[2..]`, `UP[2..3]`, `UP[..2]`) is a
/// table of the shared evaluator, relabelled by its declared range:
/// elaboration places the branch an element selects and hardware reads the
/// same elements, statically and by a runtime index.
#[test]
fn constant_table_slices_fold_in_the_shared_evaluator() {
    let source = r#"module slices;

use std::bits::unsigned;

const UP: [unsigned<8>; 1..4] = [10, 20, 30, 40];
const DOWN: [unsigned<8>; 3..0] = [10, 20, 30, 40];
const TAIL: [unsigned<8>; 7..5] = DOWN[2..];
const MID: [unsigned<8>; 2] = UP[2..3];
const HEAD: [unsigned<8>; 0..1] = UP[..2];

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { sel: integer in, a: unsigned<8> out, b: unsigned<8> out, g: [Bit; 3] out }
impl Top {
    a = TAIL[7] + MID[1] + HEAD[0];
    b = TAIL[sel + 5];
    if TAIL[5] == 40 { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if MID[0] == 20 { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if HEAD[1] == 20 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let sel: integer = 1;
    let a: unsigned<8>;
    let b: unsigned<8>;
    let g: [Bit; 3];
    let top: Top = { .sel = sel, .a = a, .b = b, .g = g };
    run: process {
        await 1ns;
        print!("a {} {}", a, TAIL[7] + MID[1] + HEAD[0]);
        print!("b {} {}", b, TAIL[6]);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let (dir, _) = compile("slices", source);
    let lines = run(&dir);
    assert_values(&lines, "a", "60", 2);
    assert_values(&lines, "b", "30", 2);
    assert_values(&lines, "g", "111", 1);
}

/// A packed value keeps its declared format through every operator the
/// shared evaluator runs: a packed constant in a generate condition
/// (`X + 250 > 255` on an `unsigned<8>` compares 14), a packed local of a
/// constant function, and a call that takes and returns packed words. The
/// generate branch, the IR constant and the runtime agree.
#[test]
fn packed_values_keep_their_format_through_calls_and_conditions() {
    let source = r#"module word_formats;

use std::bits::{unsigned, signed};

fn mask(n: integer) -> unsigned<8> { let r: unsigned<8> = 1; return (r << n) - 1; }
fn twice(n: unsigned<8>) -> unsigned<8> { return n * 2; }
fn wrapped(value: unsigned<3>) -> integer { let next: unsigned<3> = value + 1; return integer(next); }
fn over() -> integer { let x: unsigned<8> = 200; if x + 100 > 255 { return 1; } return 0; }
fn low(x: signed<8>) -> signed<8> { return x - 100; }

const X: unsigned<8> = 20;
const BC: unsigned<8> = mask(3);
const TW: unsigned<8> = twice(200);
const WR: integer = wrapped(7);
const O: integer = over();
const LS: signed<8> = low(-100);
const SUM: unsigned<8> = twice(BC) + 1;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { y: unsigned<8> out, g: [Bit; 7] out }
impl Top {
    y = SUM;
    if X + 250 > 255 { g[0] = '0'; } else { let l0: Leaf = {}; g[0] = l0.val; }
    if BC == 7 { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if TW == 144 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if WR == 0 { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if O == 0 { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
    if LS == 56 { let l5: Leaf = {}; g[5] = l5.val; } else { g[5] = '0'; }
    if SUM == 15 { let l6: Leaf = {}; g[6] = l6.val; } else { g[6] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let y: unsigned<8>;
    let g: [Bit; 7];
    let top: Top = { .y = y, .g = g };
    run: process {
        await 1ns;
        let x: unsigned<8> = 200;
        let s: signed<8> = -100;
        print!("cmp {} {}", X + 250 > 255, x + 100 > 255);
        print!("bc {} {}", BC, mask(3));
        print!("tw {} {}", TW, twice(x));
        print!("wr {} {}", WR, wrapped(7));
        print!("ls {} {}", LS, s - 100);
        print!("sum {} {} {}", SUM, y, twice(mask(3)) + 1);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let (dir, _) = compile("formats", source);
    let lines = run(&dir);
    assert_values(&lines, "cmp", "false", 2);
    assert_values(&lines, "bc", "7", 2);
    assert_values(&lines, "tw", "144", 2);
    assert_values(&lines, "wr", "0", 2);
    assert_values(&lines, "ls", "56", 2);
    assert_values(&lines, "sum", "15", 3);
    assert_values(&lines, "g", "1111111", 1);
}
