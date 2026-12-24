//! IR keeps no constant folder of its own: hardware `let` initializers,
//! tuple and generic-struct constants and constants built by a `for` loop
//! fold in the shared evaluator, so elaboration places the generate branch
//! a constant selects and the native run prints the value the testbench
//! computes (compiler-foundations §3).

#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// Compile `source` as a test executable, run it, and return its lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_icfd_{name}_{}", std::process::id()));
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

/// A hardware `let` initializer is the evaluator's value at the signal's
/// declared type: a packed constant expression, a call (straight-line and
/// looping), a time and a real suffix, a table element and a struct field
/// and array element, each beside the testbench's reading of the same
/// expression.
#[test]
fn hardware_let_initializers_fold_in_the_shared_evaluator() {
    let source = r#"module initializers;

use std::bits::unsigned;
use std::sim::time;

impl Suffix<"scale10", real> for real { static fn suffix(x: real) -> real { return x * 10.0; } }

pub struct Pair { pub a: unsigned<8>, pub b: unsigned<8> }

const K: unsigned<8> = 250;
const TABLE: [unsigned<8>; 3] = [7, 8, 9];

fn twice(n: unsigned<8>) -> unsigned<8> { return n * 2; }
fn sum_to(n: integer) -> integer {
    let acc: integer = 0;
    for i in 1..n { acc = acc + i; }
    return acc;
}

entity Top { k: unsigned<8> out, c: unsigned<8> out, s: integer out, t: time out,
             r: real out, e: unsigned<8> out, f: unsigned<8> out, a: unsigned<8> out }
impl Top {
    let lk: unsigned<8> = K + 10;
    let lc: unsigned<8> = twice(200);
    let ls: integer = sum_to(4) * 3;
    let lt: time = 1.5ns;
    let lr: real = 2.5scale10;
    let le: unsigned<8> = TABLE[1] + K;
    let lp: Pair = { .a = 1, .b = K + twice(3) };
    let la: [unsigned<8>; 2] = [K + 1, twice(7)];
    k = lk; c = lc; s = ls; t = lt; r = lr; e = le; f = lp.b; a = la[1];
}

#[test] entity Probe {}
impl Probe {
    let k: unsigned<8>; let c: unsigned<8>; let s: integer; let t: time;
    let r: real; let e: unsigned<8>; let f: unsigned<8>; let a: unsigned<8>;
    let top: Top = { .k = k, .c = c, .s = s, .t = t, .r = r, .e = e, .f = f, .a = a };
    run: process {
        await 1ns;
        let tk: unsigned<8> = K + 10;
        let tc: unsigned<8> = twice(200);
        let tt: time = 1.5ns;
        let te: unsigned<8> = TABLE[1] + K;
        let tf: unsigned<8> = K + twice(3);
        print!("k {} {}", k, tk);
        print!("c {} {}", c, tc);
        print!("s {} {}", s, sum_to(4) * 3);
        print!("t {} {}", t, tt);
        print!("r {} {}", r, 2.5scale10);
        print!("e {} {}", e, te);
        print!("f {} {}", f, tf);
        print!("a {} {}", a, twice(7));
        finish();
    }
}
"#;
    let lines = run("init", source);
    assert_values(&lines, "k", "4", 2);
    assert_values(&lines, "c", "144", 2);
    assert_values(&lines, "s", "30", 2);
    assert_values(&lines, "t", "1500000", 2);
    assert_values(&lines, "r", "25", 2);
    assert_values(&lines, "e", "2", 2);
    assert_values(&lines, "f", "0", 2);
    assert_values(&lines, "a", "14", 2);
}

/// A tuple constant (a `(,)<A, B>` struct after checking) and generic
/// struct constants fold in the evaluator: elaboration places the branches
/// on their fields, and hardware reads the same fields as the testbench. A
/// packed field keeps its format in arithmetic (`(GEN.b + GEN.b) / 2` wraps
/// before it divides).
#[test]
fn tuple_and_generic_struct_constants_fold_in_the_shared_evaluator() {
    let source = r#"module generic_constants;

use std::bits::unsigned;

pub struct Duo<T> { pub a: T, pub b: T }

const TUP: (integer, unsigned<8>) = (3, 200);
const GEN: Duo<unsigned<8>> = { .a = 4, .b = 250 };
const GI: Duo<integer> = { .a = -7, .b = 9 };
const SUM: unsigned<8> = GEN.a + GEN.b + TUP.1;
const HALF: unsigned<8> = (GEN.b + GEN.b) / 2;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { t0: integer out, t1: unsigned<8> out, ga: unsigned<8> out, gb: unsigned<8> out,
             gi: integer out, sum: unsigned<8> out, half: unsigned<8> out, g: [Bit; 5] out }
impl Top {
    t0 = TUP.0; t1 = TUP.1; ga = GEN.a; gb = GEN.b; gi = GI.a; sum = SUM; half = HALF;
    if TUP.0 == 3 { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if GEN.b == 250 { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if GI.a + GI.b == 2 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if SUM == 198 { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if HALF == 122 { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let t0: integer; let t1: unsigned<8>; let ga: unsigned<8>; let gb: unsigned<8>;
    let gi: integer; let sum: unsigned<8>; let half: unsigned<8>; let g: [Bit; 5];
    let top: Top = { .t0 = t0, .t1 = t1, .ga = ga, .gb = gb, .gi = gi, .sum = sum,
                     .half = half, .g = g };
    run: process {
        await 1ns;
        print!("t0 {} {}", t0, TUP.0);
        print!("t1 {} {}", t1, TUP.1);
        print!("ga {} {}", ga, GEN.a);
        print!("gb {} {}", gb, GEN.b);
        print!("gi {} {}", gi, GI.a);
        print!("sum {} {}", sum, SUM);
        let b: unsigned<8> = GEN.b;
        let wrapped: unsigned<8> = (b + b) / 2;
        print!("half {} {} {}", half, HALF, wrapped);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let lines = run("generic", source);
    assert_values(&lines, "t0", "3", 2);
    assert_values(&lines, "t1", "200", 2);
    assert_values(&lines, "ga", "4", 2);
    assert_values(&lines, "gb", "250", 2);
    assert_values(&lines, "gi", "-7", 2);
    assert_values(&lines, "sum", "198", 2);
    assert_values(&lines, "half", "122", 3);
    assert_values(&lines, "g", "11111", 1);
}

/// A constant built by a function with a `for` loop (ascending,
/// descending, over a packed accumulator, with a `return` inside) runs in
/// the evaluator: elaboration places the branches it selects and hardware
/// reads the value the testbench's call computes.
#[test]
fn loop_using_constant_functions_fold_in_the_shared_evaluator() {
    let source = r#"module loops;

use std::bits::unsigned;

fn sum_to(n: integer) -> integer {
    let acc: integer = 0;
    for i in 0..n { acc = acc + i; }
    return acc;
}
fn digits(n: integer) -> integer {
    let acc: integer = 0;
    for i in 3..0 { acc = acc * 10 + i; }
    return acc + n;
}
fn wrapped(n: unsigned<8>) -> unsigned<8> {
    let acc: unsigned<8> = 0;
    for i in 1..3 { acc = acc + n; }
    return acc;
}
fn first_over(limit: integer) -> integer {
    for i in 0..100 { if i * i > limit { return i; } }
    return 0;
}

const S: integer = sum_to(4);
const D: integer = digits(5);
const W: unsigned<8> = wrapped(100);
const F: integer = first_over(50);
const TABLE: [unsigned<8>; 2] = make();

fn make() -> [unsigned<8>; 2] { return [11, 22]; }

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { s: integer out, d: integer out, w: unsigned<8> out, f: integer out,
             t: unsigned<8> out, g: [Bit; 5] out }
impl Top {
    s = S; d = D; w = W; f = F; t = TABLE[1];
    if S == 10 { let l0: Leaf = {}; g[0] = l0.val; } else { g[0] = '0'; }
    if D == 3215 { let l1: Leaf = {}; g[1] = l1.val; } else { g[1] = '0'; }
    if W == 44 { let l2: Leaf = {}; g[2] = l2.val; } else { g[2] = '0'; }
    if F == 8 { let l3: Leaf = {}; g[3] = l3.val; } else { g[3] = '0'; }
    if TABLE[1] == 22 { let l4: Leaf = {}; g[4] = l4.val; } else { g[4] = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let s: integer; let d: integer; let w: unsigned<8>; let f: integer;
    let t: unsigned<8>; let g: [Bit; 5];
    let top: Top = { .s = s, .d = d, .w = w, .f = f, .t = t, .g = g };
    run: process {
        await 1ns;
        print!("s {} {} {}", s, S, sum_to(4));
        print!("d {} {} {}", d, D, digits(5));
        print!("w {} {} {}", w, W, wrapped(100));
        print!("f {} {} {}", f, F, first_over(50));
        print!("t {} {}", t, TABLE[1]);
        print!("g {:?}", g);
        finish();
    }
}
"#;
    let lines = run("loops", source);
    assert_values(&lines, "s", "10", 3);
    assert_values(&lines, "d", "3215", 3);
    assert_values(&lines, "w", "44", 3);
    assert_values(&lines, "f", "8", 3);
    assert_values(&lines, "t", "22", 2);
    assert_values(&lines, "g", "11111", 1);
}
