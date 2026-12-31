//! Many instances of an entity, and the code they become.
//!
//! What a test's array has of each instance was moved by code of its own, on
//! an integer as wide as the array, and a port of an instance chosen as the
//! test runs was cut out of all their ports side by side. Here the same rows
//! come out of few instances, which still have such code, and of many, which
//! share a loop. The code of 200 more is less than a line for each.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Instances whose ports are elements of a test's arrays, and an array of
/// instances read by index in a test and in an entity used twice. A row for
/// each instance says what came out of it, whatever `N` is.
const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
struct P { pub ok: Bit, pub v: unsigned<6>, pub k: integer<0..9>, pub w: [unsigned<3>; 2] }
entity Reg { clk: Bit in, d: P in, q: P out, x: unsigned<100> in, y: unsigned<100> out }
impl Reg {
  let r: P;
  process {
    if clk.rising() {
      r.v = d.v + 1; r.ok = not d.ok; r.k = d.k + 1; r.w[0] = d.w[1]; r.w[1] = \"0X1\"; y = x + 1;
    }
  }
  q = r;
}
entity Add { clk: Bit in, d: unsigned<9> in, q: unsigned<9> out, l: Logic out }
impl Add {
  process { if clk.rising() { q = d + 1; } }
  l = if d[0] == '1' { 'Z' } else { 'H' };
}
entity Bank { clk: Bit in, s: integer<0..299> in, o: unsigned<9> out, l: Logic out }
impl Bank {
  let u: [Add; N];
  for i in 0..N - 1 { u[i] = Add { .clk = clk, .d = unsigned<9>(i % 60) }; }
  o = u[s].q; l = u[s].l;
}
#[test] entity Rows {}
impl Rows {
  let clk: Bit = '0';
  let d: [P; N]; let q: [P; N];
  let x: [unsigned<100>; N]; let y: [unsigned<100>; N];
  let e: [unsigned<9>; N] = [3; N]; let p: [unsigned<9>; N] = [200; N];
  for i in 0..N - 1 {
    let u: Reg = { .clk = clk, .d = d[i], .q = q[i], .x = x[i], .y = y[i] };
    // Not every element is an instance's, and here they go backwards.
    if (N - 1 - i) % 50 != 4 { let a: Add = { .clk = clk, .d = e[N - 1 - i], .q = p[N - 1 - i] }; }
  }
  let u: [Add; N];
  for i in 0..N - 1 { u[i] = Add { .clk = clk, .d = unsigned<9>(i % 50) }; }
  let s: integer<0..299> = 0;
  let o: [unsigned<9>; 2]; let l: [Logic; 2];
  let b0: Bank = { .clk = clk, .s = s, .o = o[0], .l = l[0] };
  let b1: Bank = { .clk = clk, .s = s, .o = o[1], .l = l[1] };
  process {
    for i in 0..N - 1 {
      d[i].v = unsigned<6>(i); d[i].k = i % 9; d[i].w[1] = unsigned<3>(i);
      if i % 2 == 0 { d[i].ok = '1'; }
      e[i] = unsigned<9>(i); x[i] = unsigned<100>(i) << 80;
    }
    await 1ns;
    print!(\"before: {} {} {} {}\", q[0].v, q[N - 1].w[0], q[1].ok, u[1].q);
    clk = '1';
    await 1ns;
    for i in 0..N - 1 {
      s = i;
      await 1ns;
      print!(\"{}: {} {} {} {} {} {} {} {} {} {} {} {}\", i, q[i].ok, q[i].v, q[i].k, q[i].w[0],
             q[i].w[1], p[i], u[i].q, u[i].l, o[0], o[1], l[1], y[i]);
    }
  }
}
";

fn sioxc(name: &str, instances: u32, arguments: &[&str]) -> std::path::PathBuf {
    let base = std::env::temp_dir().join(format!(
        "siox_many_instances_{name}_{instances}_{}",
        std::process::id()
    ));
    let file = base.with_extension("siox");
    let source = (SOURCE.replace("N - 1 - i", &format!("{} - i", instances - 1)))
        .replace("N - 1", &(instances - 1).to_string())
        .replace("; N]", &format!("; {instances}]"));
    std::fs::write(&file, source).unwrap();
    let written = base.with_extension("bin");
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .args(arguments)
        .arg(&file)
        .arg("-o")
        .arg(&written)
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {errors}");
    written
}

/// The lines that `instances` of them print.
fn rows(instances: u32) -> Vec<String> {
    let binary = sioxc("rows", instances, &[]);
    let ran = Command::new(&binary).output().unwrap();
    std::fs::remove_file(binary).unwrap();
    let text = String::from_utf8(ran.stdout).unwrap();
    assert!(ran.status.success(), "{text}");
    (text.lines())
        .filter(|line| line.contains(": "))
        .take(instances as usize + 1)
        .map(str::to_string)
        .collect()
}

#[test]
fn many_instances_do_what_few_do() {
    let (few, many) = (rows(12), rows(130));
    assert_eq!(
        few[4],
        "3: '1' 4 4 3 0X1 4 4 'Z' 4 4 'Z' 3626777458843887524118529"
    );
    assert_eq!(few[..], many[..13]);
    assert_eq!(
        many[111],
        "110: '0' 47 3 6 0X1 111 11 'H' 51 51 'H' 132981840157609209217679361"
    );
}

#[test]
fn the_code_of_a_test_does_not_grow_with_its_instances() {
    let code = |instances| {
        let written = sioxc("ir", instances, &["--emit", "llvm-ir"]);
        let ir = std::fs::read_to_string(&written).unwrap();
        std::fs::remove_file(written).unwrap();
        assert!(ir.contains("define i8 @sx_process_commit()"), "{ir}");
        ir.lines().filter(|line| line.starts_with("  ")).count()
    };
    let (few, many) = (code(100), code(300));
    assert!(many < few + 200, "{few} lines became {many}");
}
