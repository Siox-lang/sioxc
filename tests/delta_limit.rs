//! A design that never settles fails its test instead of hanging it.
//!
//! `q = en and not q;` changes in every delta cycle once `en` is set, so time
//! never advances. The runtime stops at a limit, as VHDL simulators do, and
//! names the signals that still change. Only a design that keeps changing
//! counts: calls of an entity's method, each settled before its result is read,
//! may go on at one time for as long as they like. A test's write to a signal
//! is seen a delta cycle later, so stimulus that waits `await 0fs` for the
//! design counts those cycles, as `wait for 0 ns` does in VHDL (NVC stops such
//! a loop at its `--stop-delta` too).

use std::path::PathBuf;
use std::process::{Command, Output};

fn build(name: &str, src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_delta_limit_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, src).unwrap();
    let bin = dir.join(format!("{name}.bin"));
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

#[test]
fn an_oscillating_design_fails_and_names_its_signal() {
    let bin = build(
        "oscillates",
        "module m;\n\
         use std::logic::Bit;\n\
         entity Loop { en: Bit in, y: Bit out }\n\
         impl Loop {\n\
         \x20   let q: Bit = '0';\n\
         \x20   q = en and not q;\n\
         \x20   y = q;\n\
         }\n\
         #[test] entity Oscillates {}\n\
         impl Oscillates {\n\
         \x20   let en: Bit = '0'; let y: Bit;\n\
         \x20   let l: Loop = { .en = en, .y = y };\n\
         \x20   process { await 1ns; en = '1'; await 1ns; print!(\"unreachable\"); }\n\
         }\n\
         #[test] entity Next {}\n\
         impl Next { process { await 1ns; print!(\"next ran\"); } }\n",
    );
    let ran = Command::new(&bin).output().unwrap();
    let out = text(&ran);
    assert!(!ran.status.success(), "{out}");
    assert!(
        out.contains("the design did not settle: 10000 delta cycles at 1000000 fs"),
        "{out}"
    );
    assert!(out.contains("`Oscillates.l.q` still changes"), "{out}");
    assert!(out.contains("oscillates.siox:5:"), "{out}");
    assert!(!out.contains("unreachable"), "{out}");
    // The limit ends that test, not the ones after it.
    assert!(
        out.contains("next ran") && out.contains("1 passed; 1 failed"),
        "{out}"
    );
}

#[test]
fn stimulus_that_settles_is_not_limited() {
    let bin = build(
        "stimulus",
        "module m;\n\
         use std::bits::unsigned;\n\
         entity Inc {}\n\
         impl Inc {\n\
         \x20   let a: unsigned<16>;\n\
         \x20   pub fn next(v: unsigned<16>) -> unsigned<16> { a = v; return a + 1; }\n\
         }\n\
         #[test] entity T {}\n\
         impl T {\n\
         \x20   let i: Inc = {};\n\
         \x20   process {\n\
         \x20       await 1ns;\n\
         \x20       let y: unsigned<16>;\n\
         \x20       for k in 0..29999 { y = i.next(k); assert!(y == k + 1); }\n\
         \x20       print!(\"done {}\", y);\n\
         \x20   }\n\
         }\n",
    );
    let ran = Command::new(&bin).output().unwrap();
    let out = text(&ran);
    assert!(ran.status.success(), "{out}");
    assert!(out.contains("done 30000"), "{out}");
}

#[test]
fn the_limit_can_be_changed() {
    let bin = build(
        "chain",
        "module m;\n\
         use std::bits::unsigned;\n\
         entity Climb { top: unsigned<16> in, y: unsigned<16> out }\n\
         impl Climb {\n\
         \x20   let c: unsigned<16> = 0;\n\
         \x20   c = if c < top { c + 1 } else { c };\n\
         \x20   y = c;\n\
         }\n\
         #[test] entity T {}\n\
         impl T {\n\
         \x20   let top: unsigned<16> = 0; let y: unsigned<16>;\n\
         \x20   let i: Climb = { .top = top, .y = y };\n\
         \x20   process { await 1ns; top = 20000; await 1ns; print!(\"reached {}\", y); }\n\
         }\n",
    );
    let run = |arguments: &[&str]| Command::new(&bin).args(arguments).output().unwrap();
    let out = run(&[]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("--stop-delta"), "{}", text(&out));
    for arguments in [&["--stop-delta=30000"][..], &["--stop-delta", "0"]] {
        let out = run(arguments);
        assert!(out.status.success(), "{}", text(&out));
        assert!(text(&out).contains("reached 20000"), "{}", text(&out));
    }
    let out = run(&["--stop-delta=30"]);
    assert!(text(&out).contains("30 delta cycles"), "{}", text(&out));
    let out = run(&["--stop-delta", "many"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}
