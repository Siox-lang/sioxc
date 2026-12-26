//! The scheduler runs a process of hardware that has nothing special about it
//! without asking what it is. A process that waits, one that ends, one that
//! fails and one that finishes the test are asked, and do what they did
//! before.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

const SOURCE: &str = "module m;\n\
    use std::logic::Bit;\n\
    use std::bits::unsigned;\n\
    entity Count { clk: Bit in, by: unsigned<8> in, q: unsigned<8> out }\n\
    impl Count { let r: unsigned<8> = 0; process { if clk.rising() { r = r + by; } } q = r; }\n\
    entity Small { clk: Bit in, d: integer in, n: integer out }\n\
    impl Small { let held: integer<0..9>; process { if clk.rising() { held = d; } } n = held; }\n\
    #[test] entity Mixed {}\n\
    impl Mixed {\n\
    \x20   let clk: Bit = '0';\n\
    \x20   let a: unsigned<8> = 1; let b: unsigned<8> = 2; let c: unsigned<8> = 5;\n\
    \x20   let q0: unsigned<8>; let q1: unsigned<8>; let q2: unsigned<8>;\n\
    \x20   let u0: Count = { .clk = clk, .by = a, .q = q0 };\n\
    \x20   let u1: Count = { .clk = clk, .by = b, .q = q1 };\n\
    \x20   let u2: Count = { .clk = clk, .by = c, .q = q2 };\n\
    \x20   process { for _i in 1..6 { clk = '1'; await 1ns; clk = '0'; await 1ns; }\n\
    \x20       print!(\"counts {} {} {}\", q0, q1, q2); }\n\
    \x20   process { await q1 == 6; print!(\"reached with {} {}\", q0, q2); }\n\
    \x20   process { for _i in 1..3 { await clk.rising(); } print!(\"edges with {}\", q2); }\n\
    }\n\
    #[test] entity Fails {}\n\
    impl Fails {\n\
    \x20   let clk: Bit = '0'; let i: integer = 3; let j: integer = 3;\n\
    \x20   let x: integer; let y: integer;\n\
    \x20   let s0: Small = { .clk = clk, .d = i, .n = x };\n\
    \x20   let s1: Small = { .clk = clk, .d = j, .n = y };\n\
    \x20   process { clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"first {}\", y);\n\
    \x20       j = 12; clk = '1'; await 1ns; print!(\"not reached\"); }\n\
    }\n\
    #[test] entity Ends {}\n\
    impl Ends {\n\
    \x20   let clk: Bit = '0'; let a: unsigned<8> = 1; let q: unsigned<8>;\n\
    \x20   let u: Count = { .clk = clk, .by = a, .q = q };\n\
    \x20   process { while true { clk = '1'; await 1ns; clk = '0'; await 1ns; } }\n\
    \x20   process { await q == 4; print!(\"ended at {}\", q); finish(); }\n\
    }\n";

/// The tests of [`SOURCE`], built with `flags`: once, for the tests that run
/// them at the same time.
fn build(flags: &[&str]) -> PathBuf {
    static SHARED: OnceLock<PathBuf> = OnceLock::new();
    static APART: OnceLock<PathBuf> = OnceLock::new();
    let built = if flags.is_empty() { &SHARED } else { &APART };
    built.get_or_init(|| compile(flags)).clone()
}

fn compile(flags: &[&str]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_scheduler_paths_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("paths.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let bin = dir.join(format!("paths{}.bin", flags.concat()));
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(flags)
        .arg("--test")
        .arg(&file)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    bin
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

/// Counters that only run on their clock, beside a process that waits for
/// time, one that waits for a value, and one that waits for an edge and ends:
/// each sees what the counters hold when it goes on. After an edge that is
/// what they held before it, as in VHDL: the third edge finds two counted.
#[test]
fn hardware_runs_beside_processes_that_wait() {
    let ran = Command::new(build(&[])).output().unwrap();
    let out = text(&ran);
    assert!(out.contains("counts 6 12 30"), "{out}");
    assert!(out.contains("reached with 3 15"), "{out}");
    assert!(out.contains("edges with 10"), "{out}");
    assert!(out.contains("test m::Mixed ... ok"), "{out}");
}

/// A value out of range in one instance fails its test where it happened,
/// names that instance, and leaves the tests after it to run.
#[test]
fn a_failure_of_hardware_stops_its_test_alone() {
    let ran = Command::new(build(&[])).output().unwrap();
    let out = text(&ran);
    assert!(!ran.status.success(), "{out}");
    assert!(out.contains("first 3"), "{out}");
    assert!(
        out.contains("`Fails.s1.held` left its range 0..9 (it was 12)"),
        "{out}"
    );
    assert!(!out.contains("not reached"), "{out}");
    assert!(out.contains("test m::Fails ... FAILED"), "{out}");
    assert!(out.contains("test m::Ends ... ok"), "{out}");
}

/// `finish()` ends a test whose clock would go on for ever.
#[test]
fn finish_ends_a_test_that_would_go_on() {
    let ran = Command::new(build(&[])).output().unwrap();
    let out = text(&ran);
    assert!(out.contains("ended at 4"), "{out}");
    assert!(out.contains("finish at 6000000 fs"), "{out}");
}

/// With a function for each process (`-g`) the design prints the same.
#[cfg(feature = "llvm")]
#[test]
fn a_function_for_each_process_prints_the_same() {
    let shared = Command::new(build(&[])).output().unwrap();
    let apart = Command::new(build(&["-g"])).output().unwrap();
    assert_eq!(shared.stdout, apart.stdout);
    assert_eq!(shared.status.code(), apart.status.code());
}
