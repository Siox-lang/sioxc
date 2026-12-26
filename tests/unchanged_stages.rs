//! A signal that is assigned the value it has is not listed for the commit,
//! which would find it unchanged. What is assigned last in a delta cycle
//! still counts: a write that is taken back leaves the signal as it was, a
//! write after one that changed nothing changes it, and a ranged signal is
//! checked whatever the bits it is held in say.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

const SOURCE: &str = "module m;\n\
    use std::logic::Bit;\n\
    use std::bits::unsigned;\n\
    entity Twice { clk: Bit in, back: Bit in, y: unsigned<8> out }\n\
    impl Twice {\n\
    \x20   let r: unsigned<8> = 0;\n\
    \x20   process { if clk.rising() {\n\
    \x20       if back == '1' { r = r + 1; r = r; } else { r = r; r = r + 1; }\n\
    \x20   } }\n\
    \x20   y = r;\n\
    }\n\
    entity Small { clk: Bit in, d: integer in, n: integer out }\n\
    impl Small { let held: integer<0..9>; process { if clk.rising() { held = d; } } n = held; }\n\
    #[test] entity Last {}\n\
    impl Last {\n\
    \x20   let clk: Bit = '0'; let back: Bit = '1'; let y: unsigned<8>;\n\
    \x20   let u: Twice = { .clk = clk, .back = back, .y = y };\n\
    \x20   process {\n\
    \x20       for _i in 1..3 { clk = '1'; await 1ns; clk = '0'; await 1ns; }\n\
    \x20       print!(\"taken back {}\", y);\n\
    \x20       back = '0';\n\
    \x20       for _i in 1..3 { clk = '1'; await 1ns; clk = '0'; await 1ns; }\n\
    \x20       print!(\"written last {}\", y);\n\
    \x20   }\n\
    }\n\
    #[test] entity Same {}\n\
    impl Same {\n\
    \x20   let clk: Bit = '0'; let d: integer = 3; let n: integer;\n\
    \x20   let s: Small = { .clk = clk, .d = d, .n = n };\n\
    \x20   process {\n\
    \x20       for _i in 1..3 { clk = '1'; await 1ns; clk = '0'; await 1ns; }\n\
    \x20       print!(\"held {}\", n);\n\
    \x20   }\n\
    }\n\
    #[test] entity Wraps {}\n\
    impl Wraps {\n\
    \x20   let clk: Bit = '0'; let d: integer = 3; let n: integer;\n\
    \x20   let s: Small = { .clk = clk, .d = d, .n = n };\n\
    \x20   process {\n\
    \x20       clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"first {}\", n);\n\
    \x20       d = 19; clk = '1'; await 1ns; print!(\"not reached\");\n\
    \x20   }\n\
    }\n";

/// The tests of [`SOURCE`], built once for the tests that run them.
fn build() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(compile).clone()
}

fn compile() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_unchanged_stages_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("stages.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let bin = dir.join("stages.bin");
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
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

/// `r = r + 1; r = r;` leaves `r`, and `r = r; r = r + 1;` counts.
#[test]
fn the_last_write_of_a_delta_cycle_counts() {
    let out = text(&Command::new(build()).output().unwrap());
    assert!(out.contains("taken back 0"), "{out}");
    assert!(out.contains("written last 3"), "{out}");
    assert!(out.contains("test m::Last ... ok"), "{out}");
}

/// A ranged signal that is given the value it has, in its range, goes on.
#[test]
fn a_ranged_signal_may_keep_its_value() {
    let out = text(&Command::new(build()).output().unwrap());
    assert!(out.contains("held 3"), "{out}");
    assert!(out.contains("test m::Same ... ok"), "{out}");
}

/// 19 has the low bits of 3: the signal would hold what it held, and is
/// outside its range all the same.
#[test]
fn a_value_out_of_range_fails_whatever_its_low_bits() {
    let out = text(&Command::new(build()).output().unwrap());
    assert!(out.contains("first 3"), "{out}");
    assert!(
        out.contains("`Wraps.s.held` left its range 0..9 (it was 19)"),
        "{out}"
    );
    assert!(!out.contains("not reached"), "{out}");
}
