//! A write to a ranged local is checked where it is made, and a value outside
//! the range stops the process there (spec 3.26), as an index out of range
//! does. It used to latch and go on: `r = n + 2` stored 8 in an
//! `integer<0..7>`, the process printed it and read `x[r]` with it, and the
//! failure came later. A declaration's initializer was not checked at all.
//!
//! A read of a ranged local now always gets a value in its range, which is
//! what lets the reduction drop an index check whose range fits the local's.
//! A signal still waits for its commit: a later write in the delta can
//! return it to range.
#![cfg(feature = "llvm")]

use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_ranged_write_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(name);
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "-o"])
        .arg(&binary)
        .arg(&file)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&built.stdout).to_string()
        + &String::from_utf8_lossy(&built.stderr);
    if built.status.success() {
        let ran = Command::new(&binary).output().unwrap();
        text += &String::from_utf8_lossy(&ran.stdout);
        text += &String::from_utf8_lossy(&ran.stderr);
    }
    text
}

fn have_clang() -> bool {
    let found = Command::new("clang").arg("--version").output().is_ok();
    if !found {
        eprintln!("skipping: clang not found");
    }
    found
}

fn source(write: &str) -> String {
    format!(
        "module m;
#[test]
entity T {{}}
impl T {{
    let n: integer;
    drive: process {{ n = 6; await 10ns; }}
    check: process {{
        await 1ns;
        print!(\"before\");
{write}
        print!(\"after r={{}}\", r);
    }}
}}
"
    )
}

#[test]
fn an_assignment_out_of_range_stops_at_the_assignment() {
    if !have_clang() {
        return;
    }
    let text = run(
        "assigned",
        &source("        let r: integer<0..7> = 0;\n        r = n + 2;"),
    );
    assert!(text.contains("before"), "{text}");
    assert!(!text.contains("after"), "{text}");
    assert!(
        text.contains("`r` left its range 0..7 (it was 8)"),
        "{text}"
    );
    // The report names the write, line 11, not the declaration.
    assert!(text.contains("assigned.siox:11:"), "{text}");
}

#[test]
fn a_declaration_out_of_range_stops_at_the_declaration() {
    if !have_clang() {
        return;
    }
    let text = run("declared", &source("        let r: integer<0..7> = n + 2;"));
    assert!(text.contains("before"), "{text}");
    assert!(!text.contains("after"), "{text}");
    assert!(
        text.contains("`r` left its range 0..7 (it was 8)"),
        "{text}"
    );
    assert!(text.contains("declared.siox:10:"), "{text}");
}

#[test]
fn a_write_in_range_goes_on() {
    if !have_clang() {
        return;
    }
    let text = run(
        "inside",
        &source("        let r: integer<0..7> = n - 2;\n        r = r + 3;"),
    );
    assert!(text.contains("after r=7"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// A testbench's own ranged `let` is written at once too, and stops its
/// process at the write. Its report names the `let`: a storage write is
/// stimulus, which blames what it reaches rather than the testbench line.
#[test]
fn a_testbench_let_out_of_range_stops_at_the_write() {
    if !have_clang() {
        return;
    }
    let text = run(
        "stored",
        "module m;
#[test]
entity T {}
impl T {
    let n: integer;
    let r: integer<0..7>;
    drive: process { n = 6; await 10ns; }
    check: process {
        await 1ns;
        print!(\"before\");
        r = n + 2;
        print!(\"after r={}\", r);
    }
}
",
    );
    assert!(text.contains("before"), "{text}");
    assert!(!text.contains("after"), "{text}");
    assert!(
        text.contains("`r` left its range 0..7 (it was 8)"),
        "{text}"
    );
}

/// The stop is the test's own. It stayed set for the next one, which ended at
/// its first check and passed whatever came after it. A run of NVC or GHDL
/// has one top, so nothing of a failed run reaches another there either.
#[test]
fn a_stop_does_not_reach_the_next_test() {
    if !have_clang() {
        return;
    }
    let text = run(
        "next",
        "module m;
#[test] entity A {}
impl A { process { let k: integer<0..3> = 0; for i in 1..9 { k = i; } } }
#[test] entity B {}
impl B {
    process {
        for i in 2..4 { print!(\"{}\", 12 / i); }
        assert!(1 == 2, \"B ran to its end\");
    }
}
",
    );
    assert!(
        text.contains("`k` left its range 0..3 (it was 4)"),
        "{text}"
    );
    assert!(text.contains("6\n4\n3\n"), "{text}");
    assert!(text.contains("B ran to its end"), "{text}");
}
