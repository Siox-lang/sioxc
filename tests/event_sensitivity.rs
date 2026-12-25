//! What a process reads only under an event is sampled when the event occurs,
//! and does not wake the process: `if clk.rising() { q = d; }` is VHDL's
//! `process (clk)`. It was woken by every change of `d` and of `q`, to find
//! no edge and do nothing: three runs of a counter for each clock cycle.
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity Reg { clk: Logic in, rst: Logic in, en: Logic in, d: unsigned<8> in,
  q: unsigned<8> out, runs: integer out, sums: unsigned<8> out }
impl Reg { let r: unsigned<8> = 0; let n: integer = 0;
  let s: unsigned<8> = 0; let t: unsigned<8> = 0;
  early: process { let x: unsigned<8> = d + 1; if clk.rising() { s = x; } }
  late: process { if clk.rising() { let y: unsigned<8> = d + 1; t = y; } }
  count: process { if clk::event or rst::event or en::event or d::event { n = n + 1; } }
  clocked: process {
    if rst == '1' { r = 0; } else if clk.rising() { if en == '1' { r = r + d; } }
  }
  q = r; runs = n; sums = s + t; }
#[test] entity T {}
impl T { let clk: Logic = '0'; let rst: Logic = '0'; let en: Logic = '1';
  let d: unsigned<8> = 3; let q: unsigned<8>; let runs: integer; let sums: unsigned<8>;
  let u: Reg = { .clk = clk, .rst = rst, .en = en, .d = d, .q = q, .runs = runs,
    .sums = sums };
  process {
    await 1ns; clk = '1'; await 1ns; print!(\"edge {}\", q); print!(\"sums {}\", sums);
    d = 5; await 1ns; print!(\"data {}\", q);
    clk = '0'; await 1ns; clk = '1'; await 1ns; print!(\"edge {}\", q);
    en = '0'; clk = '0'; await 1ns; clk = '1'; await 1ns; print!(\"held {}\", q);
    rst = '1'; await 1ns; print!(\"reset {}\", q);
  } }
";

fn sioxc(name: &str, arguments: &[&str]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_event_sens_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .args(arguments)
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    (dir, String::from_utf8_lossy(&built.stdout).into_owned())
}

/// The clocked process wakes for its reset and its clock, which it tests
/// outside the edge, and not for `en`, `d` or its own register.
#[test]
fn a_clocked_process_wakes_for_its_clock_and_reset_alone() {
    let (dir, ir) = sioxc("ir", &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    let line = |label: &str| {
        (ir.lines())
            .find(|line| line.starts_with("process ") && line.contains(label))
            .unwrap_or_else(|| panic!("no process `{label}` in\n{ir}"))
            .to_string()
    };
    let signals = |line: &str| line.matches("Signal(SignalId(").count();
    // `Logic` is one signal: the clock and the reset.
    let clocked = line("[T.u::clocked]");
    assert_eq!(signals(&clocked), 2, "{clocked}");
    // What tests its events outside any is woken by all four.
    let count = line("[T.u::count]");
    assert!(signals(&count) >= 4, "{count}");
    // A `let` before the edge runs without it, and what it reads wakes the
    // process; one under the edge is sampled there.
    let (early, late) = (line("[T.u::early]"), line("[T.u::late]"));
    assert!(signals(&early) >= 2, "{early}");
    assert_eq!(signals(&late), 1, "{late}");
}

#[test]
fn a_register_samples_at_the_edge() {
    let (dir, _) = sioxc("run", &["-o", "t"]);
    let output = Command::new(dir.join("t")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let printed = String::from_utf8_lossy(&output.stdout);
    for line in ["edge 3", "sums 8", "data 3", "edge 8", "held 8", "reset 0"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert!(printed.contains("test result: ok"), "{printed}");
}
