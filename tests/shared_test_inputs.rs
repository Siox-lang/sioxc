//! The input ports that one variable of a test drives are one signal: the
//! variable is bound to it once, and a write of the variable is staged and
//! committed once, not once for each instance that reads it.
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity Cnt { clk: Logic in, step: integer in, d: unsigned<4> in, q: integer out,
  y: unsigned<4> out }
impl Cnt { let r: integer = 0; if clk.rising() { r = r + step; } q = r; y = d; }
#[test] entity T {}
impl T { let clk: Logic = '0'; let step: integer = 1; let d: unsigned<4> = 0;
  let q0: integer; let q1: integer;
  let y0: unsigned<4>; let y1: unsigned<4>;
  let a: Cnt = { .clk = clk, .step = step, .d = d, .q = q0, .y = y0 };
  let b: Cnt = { .clk = clk, .step = step, .d = d, .q = q1, .y = y1 };
  process {
    clk = '1'; await 1ns; print!(\"one {} {}\", q0, q1);
    clk = '0'; step = 3; d = \"1X00\"; await 1ns; clk = '1'; await 1ns;
    print!(\"four {} {}\", q0, q1);
    print!(\"codes {} {} {} {}\", y0[2] == 'X', y1[2] == 'X', y0[3] == '1', y1[3] == '1');
    clk = '0'; await 1ns; clk = '1'; await 1ns; print!(\"seven {} {}\", q0, q1);
  } }
";

fn sioxc(name: &str, arguments: &[&str]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_test_inputs_{name}_{}", std::process::id()));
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

/// Each variable is bound to one port, though two instances read it.
#[test]
fn a_variable_is_bound_once_to_the_ports_it_drives() {
    let (dir, ir) = sioxc("ir", &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    for name in ["clk", "step", "d"] {
        let line = (ir.lines())
            .find(|line| line.starts_with("storage ") && line.contains(&format!(" {name} : ")))
            .unwrap_or_else(|| panic!("no storage `{name}` in\n{ir}"));
        assert_eq!(line.matches("-In->").count(), 1, "{line}");
    }
}

#[test]
fn each_instance_sees_what_the_test_writes() {
    let (dir, _) = sioxc("run", &["-o", "t"]);
    let output = Command::new(dir.join("t")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let printed = String::from_utf8_lossy(&output.stdout);
    for line in [
        "one 1 1",
        "four 4 4",
        "codes true true true true",
        "seven 7 7",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert!(printed.contains("test result: ok"), "{printed}");
}
