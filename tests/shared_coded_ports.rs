//! A port whose actual keeps the codes of metavalues is that signal too. The
//! input of an entity under test has codes from the start; the ports of the
//! instances it is connected to get theirs later in lowering, so each kept a
//! copy: one process run per port for every change of the input.
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity Pass { a: unsigned<4> in, y: unsigned<4> out }
impl Pass { y = a; }
entity Top { a: unsigned<4> in, y0: unsigned<4> out, y1: unsigned<4> out }
impl Top {
  let u0: Pass = { .a = a, .y = y0 };
  let u1: Pass = { .a = a, .y = y1 };
}
#[test] entity T {}
impl T { let a: unsigned<4> = 0; let y0: unsigned<4>; let y1: unsigned<4>;
  let t: Top = { .a = a, .y0 = y0, .y1 = y1 };
  process {
    await 1ns; print!(\"zero {} {}\", y0, y1);
    a = 5; await 1ns; print!(\"five {} {}\", y0, y1);
    a = \"0000\"; await 1ns; print!(\"clear {} {}\", y0, y1);
    a = \"X00Z\"; await 1ns;
    print!(\"codes {} {} {} {}\", y0[3] == 'X', y0[0] == 'Z', y1[3] == 'X', y1[0] == 'Z');
    a = 9; await 1ns; print!(\"nine {} {}\", y0, y1);
  } }
";

fn sioxc(name: &str, arguments: &[&str]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_coded_ports_{name}_{}", std::process::id()));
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

/// No connection is left to run, and both instances wake for the one input
/// and for its codes.
#[test]
fn the_ports_of_a_coded_input_are_that_input() {
    let (dir, ir) = sioxc("ir", &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    let processes: Vec<&str> = (ir.lines())
        .filter(|line| line.starts_with("process "))
        .collect();
    let wiring: Vec<_> = (processes.iter())
        .filter(|line| line.ends_with("Wiring {"))
        .collect();
    assert!(wiring.is_empty(), "{wiring:#?}");
    let woken = |label: &str| {
        let line = (processes.iter())
            .find(|line| line.contains(label))
            .unwrap_or_else(|| panic!("no process `{label}` in\n{ir}"));
        let (_, list) = line
            .split_once("sensitivity: ")
            .expect("a reactive process");
        list.split_once(']').expect("a list").0.to_string()
    };
    let (first, second) = (woken("[T.t.u0::"), woken("[T.t.u1::"));
    assert_eq!(first, second);
    assert_eq!(first.matches("Signal(").count(), 2, "{first}");
}

/// A value and a metavalue reach both outputs, also where only the codes
/// change.
#[test]
fn a_metavalue_passes_a_shared_port() {
    let (dir, _) = sioxc("run", &["-o", "t"]);
    let output = Command::new(dir.join("t")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let printed = String::from_utf8_lossy(&output.stdout);
    for line in [
        "zero 0 0",
        "five 5 5",
        "clear 0 0",
        "codes true true true true",
        "nine 9 9",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert!(printed.contains("test result: ok"), "{printed}");
}
