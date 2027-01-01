//! What a test writes to an array whose elements are inputs of many instances.
//!
//! The array is one value of the test, and each write of an element gave every
//! input its value again: filling 16,000 took a second. A write now gives those
//! it is about their value, however they are connected. The same rows come out
//! of few instances, which have code for each input, and of many.
#![cfg(feature = "llvm")]

use std::process::Command;
use std::time::{Duration, Instant};

/// Inputs connected in the order of the elements, against it, two to an
/// element, all but some, and one to a field or an element of an element. A
/// row for each instance, whatever `N` is, says what arrived after writes by
/// an index, of a field, of bits, of a slice, of a constant element, of the
/// whole and of nothing.
const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
struct P { pub ok: Bit, pub v: unsigned<6>, pub k: integer<0..99>, pub w: [unsigned<3>; 2] }
entity Reg { clk: Bit in, p: P in, u: unsigned<8> in, r: integer<0..99> in, l: Logic in, w: unsigned<3> in,
  o: unsigned<8> out, n: integer out, c: integer out }
impl Reg {
  let changes: integer = 0; let clocked: unsigned<8>;
  process { if u::event { changes = changes + 1; } }
  process { if clk.rising() { clocked = u; } }
  o = clocked; c = changes;
  n = p.k + integer(p.v) * 100 + r * 10000 + (if p.ok == '1' { 1000000 } else { 0 })
    + (if l == 'Z' { 2000000 } else { 0 }) + integer(w) * 10000000 + integer(p.w[0]) * 100000000;
}
#[test] entity Rows {}
impl Rows {
  let clk: Bit = '0'; let wakes: integer = 0;
  let p: [P; N]; let u: [unsigned<8>; N]; let r: [integer<0..99>; N]; let l: [Logic; N]; let w: [[unsigned<3>; 2]; N];
  let o: [unsigned<8>; N]; let n: [integer; N]; let c: [integer; N];
  for i in 0..N - 1 {
    if i % 7 != 5 {
      let x: Reg = { .clk = clk, .p = p[i / 2], .u = u[N - 1 - i], .r = r[N - 1 - i], .l = l[i], .w = w[i][1],
        .o = o[i], .n = n[i], .c = c[i] };
    }
  }
  process { for _k in 0..99 { await u; wakes = wakes + 1; } }
  process {
    await 1ns;
    for i in 0..N - 1 { u[i] = unsigned<8>(N - 1 - i); r[N - 1 - i] = i % 100; w[i][1] = unsigned<3>(i); }
    for i in 0..N - 1 { if i % 3 == 0 { l[i] = 'Z'; } p[i].k = i % 100; p[i].v = unsigned<6>(i); }
    await 1ns; clk = '1'; await 1ns;
    // Of these only what changes is an event.
    for i in 0..N - 1 { u[i] = unsigned<8>(N - 1 - i); }
    await 1ns;
    for i in 2..5 { p[i].ok = '1'; p[i].w[0] = 5; u[N - 1 - i][7..6] = \"11\"; }
    p[1] = P { .ok = '0', .v = 9, .k = 8, .w = [7, 6] };
    u[N - 3] = 77; u[N - 3] = 78; w[2] = [1, 2];
    u[N - 11..N - 10] = [4, 5];
    await 1ns; clk = '0'; await 1ns; clk = '1'; await 1ns;
    for i in 0..N - 1 { print!(\"{}: {} {} {}\", i, o[i], n[i], c[i]); }
    print!(\"wakes {}\", wakes);
    r = [7; N]; u = [1; N]; r[N - 1] = 3;
    await 1ns;
    print!(\"whole {} {} {} {}\", n[0] / 10000 % 100, n[1] / 10000 % 100, n[N - 1] / 10000 % 100, c[0]);
    BAD
    std::sim::finish();
  }
}
";

/// What a test of `source` with `instances` for `N` prints, with `last` at its end, and
/// whether it passed and how long it took.
fn run(source: &str, name: &str, instances: usize, last: &str) -> (bool, Vec<String>, Duration) {
    let base = std::env::temp_dir().join(format!(
        "siox_written_inputs_{name}_{instances}_{}",
        std::process::id()
    ));
    let file = base.with_extension("siox");
    // Numbers in place of `N`, but for those of a module's constant.
    let less = |by: usize| (instances - by).to_string();
    let source = (source.replace("BAD", last))
        .replace("N - 11", &less(11))
        .replace("N - 10", &less(10))
        .replace("N - 1", &less(1))
        .replace("N - 3", &less(3))
        .replace("; N]", &format!("; {instances}]"));
    std::fs::write(&file, source).unwrap();
    let binary = base.with_extension("bin");
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    std::fs::remove_file(file).unwrap();
    let started = Instant::now();
    let ran = Command::new(&binary).output().unwrap();
    let took = started.elapsed();
    std::fs::remove_file(binary).unwrap();
    let text = String::from_utf8_lossy(&ran.stdout) + String::from_utf8_lossy(&ran.stderr);
    (
        ran.status.success(),
        text.lines().map(str::to_string).collect(),
        took,
    )
}

#[test]
fn many_inputs_take_what_few_do() {
    let ((_, few, _), (_, many, _)) = (run(SOURCE, "rows", 12, ""), run(SOURCE, "rows", 130, ""));
    let lines = |text: &[String], with: &str| -> Vec<String> {
        let has = |line: &&String| line.contains(with) && !line.contains("test");
        text.iter().filter(has).cloned().collect()
    };
    let (rows, more) = (lines(&few, ": "), lines(&many, ": "));
    let first = [
        "0: 0 2000000 1",
        "1: 1 10010000 1",
        "2: 78 720020908 2",
        "3: 195 732030908 2",
    ];
    assert_eq!(rows[..4], first);
    assert_eq!(rows[..], more[..12]);
    for (with, line) in [("wakes", "wakes 2"), ("whole", "whole 3 7 7 2")] {
        assert_eq!(lines(&few, with), [line]);
        assert_eq!(lines(&many, with), [line]);
    }
}

#[test]
fn the_first_number_out_of_range_is_the_one_reported() {
    let last = "r[N - 11..N - 10] = [c[0] + 1000, c[0] + 2000];";
    let ((passed, few, _), (many_passed, many, _)) = (
        run(SOURCE, "range", 12, last),
        run(SOURCE, "range", 130, last),
    );
    assert!(!passed && !many_passed);
    let failure = |text: &[String]| text.iter().find(|line| line.contains("range")).cloned();
    assert_eq!(failure(&few), failure(&many));
}

/// A million writes of an element, each of which gave a thousand inputs their
/// value in eight seconds: one input each takes 25 ms.
#[test]
fn a_write_costs_what_it_writes() {
    const FILL: &str = "module m; use std::logic::*; use std::bits::*;
entity Reg { d: unsigned<8> in, q: unsigned<8> out }
impl Reg { q = d; }
#[test] entity Fill {}
impl Fill {
  let d: [unsigned<8>; N]; let q: [unsigned<8>; N];
  for i in 0..N - 1 { let u: Reg = { .d = d[i], .q = q[i] }; }
  process {
    for k in 0..999 { for i in 0..N - 1 { d[i] = unsigned<8>((i + k) % 256); } }
    await 1ns;
    print!(\"last {} {}\", q[0], q[N - 1]);
  }
}
";
    let (passed, text, took) = run(FILL, "fill", 1000, "");
    let last = "last 231 206".to_string();
    assert!(passed && text.contains(&last), "{text:?}");
    assert!(took.as_secs() < 3, "{took:?}");
}
