//! A ranged number nothing initializes starts in its range: at the value of
//! its range nearest zero, zero itself when the range holds it. It started at
//! zero, so an `integer<2..5> in` port failed its own range check at time 0,
//! before anything drove it; and a port the testbench bound read its staged
//! start as zero, because reset staged the value without the range check's
//! copy of it.
//!
//! Only meaningful with the `llvm` feature and a clang toolchain.

use std::process::Command;

/// Compile `source` as a test, run it, and return what both printed.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_range_start_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(name);
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg("-o")
        .arg(&binary)
        .arg(&file)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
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

#[test]
fn a_bound_ranged_port_starts_in_its_range() {
    if !have_clang() {
        return;
    }
    let text = run(
        "bound_port",
        r#"module bound_port;
entity D {
    a: integer<2..5> in,
    y: integer out
}
impl D {
    y = a;
}
#[test]
entity T {}
impl T {
    let a: integer<2..5>;
    let y: integer;
    let dut: D = { .a = a, .y = y };
    check: process {
        await 1ns;
        print!("a={} y={}", a, y);
        assert!(a == 2, "a starts at its low bound");
        assert!(y == 2, "y follows a");
    }
}
"#,
    );
    assert!(text.contains("a=2 y=2"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
fn an_initialized_bound_port_keeps_its_value() {
    if !have_clang() {
        return;
    }
    let text = run(
        "initialized_port",
        r#"module initialized_port;
entity D {
    a: integer<2..5> in,
    y: integer out
}
impl D {
    y = a;
}
#[test]
entity T {}
impl T {
    let a: integer<2..5> = 3;
    let y: integer;
    let dut: D = { .a = a, .y = y };
    check: process {
        await 1ns;
        print!("a={} y={}", a, y);
        assert!(y == 3, "y follows a");
    }
}
"#,
    );
    assert!(text.contains("a=3 y=3"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
fn every_ranged_place_starts_nearest_zero() {
    if !have_clang() {
        return;
    }
    let text = run(
        "places",
        r#"module places;
pub struct P { pub lo: integer<-5..-2>, pub hi: integer<100..300>, pub z: integer<-3..3> }
entity D {
    a: integer<-5..-2> in,
    p: P in,
    y: integer out
}
impl D {
    y = a + p.lo + p.hi + p.z;
}
#[test]
entity T {}
impl T {
    let a: integer<-5..-2>;
    let p: P;
    let y: integer;
    let dut: D = { .a = a, .p = p, .y = y };
    check: process {
        let n: integer<7..9>;
        await 1ns;
        print!("a={} lo={} hi={} z={} y={} n={}", a, p.lo, p.hi, p.z, y, n);
    }
}
"#,
    );
    assert!(
        text.contains("a=-2 lo=-2 hi=100 z=0 y=96 n=7"),
        "a negative range starts at its top, a positive one at its bottom, \
         one holding zero at zero:\n{text}"
    );
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
fn a_ranged_register_starts_in_its_range() {
    if !have_clang() {
        return;
    }
    let text = run(
        "register",
        r#"module register;
entity C {
    clk: Bit in,
    q: integer<10..12> out
}
impl C {
    let r: integer<10..12>;
    step: process {
        if clk.rising() {
            r = if r == 12 { 10 } else { r + 1 };
        }
    }
    q = r;
}
#[test]
entity T {}
impl T {
    let clk: Bit = '0';
    let q: integer<10..12>;
    let dut: C = { .clk = clk, .q = q };
    check: process {
        await 1ns;
        print!("q0={}", q);
        clk = '1';
        await 1ns;
        print!("q1={}", q);
    }
}
"#,
    );
    assert!(text.contains("q0=10") && text.contains("q1=11"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}
