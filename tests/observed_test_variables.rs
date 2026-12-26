//! A variable of a test between an output and inputs (`.y = w` of one
//! instance, `.a = w` of the next) only observes the output where no process
//! writes it: the inputs are the output, and no connection runs. A chain of 16
//! adders linked so took 512 ns a step and takes 280, as in an entity. A test
//! that writes such a variable puts its value on the inputs until the output
//! next changes, so there everything stays as it was.
#![cfg(feature = "llvm")]

use std::process::Command;

const ENTITY: &str = "module m; use std::logic::*; use std::bits::*;
entity Add { a: unsigned<8> in, y: unsigned<8> out }
impl Add { y = a + 1; }
";

fn sioxc(name: &str, test: &str, arguments: &[&str]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_observed_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, format!("{ENTITY}{test}")).unwrap();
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

fn run(name: &str, test: &str) -> String {
    let (dir, _) = sioxc(name, test, &["-o", "t"]);
    let output = Command::new(dir.join("t")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn wiring(ir: &str) -> usize {
    (ir.lines())
        .filter(|line| line.starts_with("process ") && line.ends_with("Wiring {"))
        .count()
}

/// The test reads `w1` and `w2` and never writes them.
const OBSERVED: &str = "#[test] entity T {}
impl T { let a: unsigned<8> = 0; let w1: unsigned<8>; let w2: unsigned<8> = 5; let y: unsigned<8>;
  let u0: Add = { .a = a, .y = w1 };
  let u1: Add = { .a = w1, .y = w2 };
  let u2: Add = { .a = w2, .y = y };
  process { a = 7; await 1ns; print!(\"y {} {} {}\", w1, w2, y);
    a = \"X000000Z\"; await 1ns; print!(\"codes {} {}\", w1[7] == 'X', y[7] == 'X');
    a = 1; await 1ns; print!(\"y {} {} {}\", w1, w2, y); } }
";

/// The test writes `w` between the instances.
const WRITTEN: &str = "#[test] entity T {}
impl T { let a: unsigned<8> = 3; let w: unsigned<8>; let y: unsigned<8>;
  let u0: Add = { .a = a, .y = w };
  let u1: Add = { .a = w, .y = y };
  process { await 1ns; print!(\"{} {}\", w, y);
    w = 9; await 1ns; print!(\"{} {}\", w, y);
    a = 4; await 1ns; print!(\"{} {}\", w, y); } }
";

#[test]
fn an_observing_variable_leaves_the_inputs_to_the_output() {
    let (dir, ir) = sioxc("observed_ir", OBSERVED, &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    assert_eq!(wiring(&ir), 0, "{ir}");
    for variable in [" w1 ", " w2 "] {
        let storage = (ir.lines())
            .find(|line| line.starts_with("storage ") && line.contains(variable))
            .unwrap_or_else(|| panic!("no{variable}in\n{ir}"));
        assert!(storage.contains("-Out->"), "{storage}");
        assert!(!storage.contains("-In->"), "{storage}");
    }
    // The inputs have no codes of their own left: the outputs' are theirs.
    assert!(!ir.contains("signal T.u1.a$meta"), "{ir}");
    assert!(ir.contains("signal T.u0.y$meta : 24"), "{ir}");
    let printed = run("observed_run", OBSERVED);
    for line in ["y 8 9 10", "codes true true", "y 2 3 4"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

#[test]
fn a_written_variable_still_drives_the_inputs() {
    let (dir, ir) = sioxc("written_ir", WRITTEN, &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    let storage = (ir.lines())
        .find(|line| line.starts_with("storage ") && line.contains(" w "))
        .unwrap_or_else(|| panic!("no w in\n{ir}"));
    assert!(storage.contains("-In->"), "{storage}");
    assert_eq!(wiring(&ir), 1, "{ir}");
    // What the test writes reaches the input, and stays until the output
    // changes; the variable itself shows the output.
    let printed = run("written_run", WRITTEN);
    let lines: Vec<&str> = (printed.lines())
        .filter(|line| !line.is_empty() && line.len() < 8)
        .collect();
    assert_eq!(lines[..3], ["4 5", "4 10", "5 6"], "{printed}");
}
