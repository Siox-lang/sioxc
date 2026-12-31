//! A Siox design that VPI tools drive (`--emit sim`). `tests/vpi/probe.c` looks
//! at `probe.siox` and, where Icarus Verilog is installed, at the same design
//! in Verilog, which has to look the same. `tests/vpi/test_counter.py` drives
//! `counter.siox` with cocotb, where the Python of SIOX_COCOTB_PYTHON, or
//! `python3` on PATH, has it.

use std::path::{Path, PathBuf};
use std::process::Command;

fn text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

/// A directory of one test, which goes when the test has passed.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_vpi_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn here(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    root.join("tests/vpi").join(name)
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(here(name)).unwrap()
}

/// Build the entity `top` of `source`: whether it did, and what was said.
fn simulator(source: &Path, top: &str, output: &Path) -> (bool, String) {
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg(source)
        .args(["--emit", "sim", "-A", "warnings", "--top", top, "-o"])
        .arg(output)
        .output()
        .unwrap();
    (built.status.success(), text(&built))
}

/// `probe.c` as a library, and `probe.siox` as a simulator, in `dir`.
fn probe(dir: &Path) {
    let compiled = Command::new("cc")
        .args(["-shared", "-fPIC", "-Wall", "-Wextra", "-Werror", "-o"])
        .arg(dir.join("probe.vpi"))
        .arg(here("probe.c"))
        .output()
        .unwrap();
    assert!(compiled.status.success(), "{}", text(&compiled));
    let (built, said) = simulator(&here("probe.siox"), "Probe", &dir.join("probe.sim"));
    assert!(built, "{said}");
}

/// The simulator in `dir` with these arguments.
fn run(dir: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(dir.join("probe.sim"));
    command.current_dir(dir).args(arguments).env_remove("PROBE");
    command
}

#[test]
fn a_tool_sees_what_it_sees_in_verilog() {
    let dir = scratch("probe");
    probe(&dir);
    let ran = run(&dir, &["--vpi", "./probe.vpi"]).output().unwrap();
    assert!(ran.status.success(), "{}", text(&ran));
    assert_eq!(text(&ran), expected("probe.txt"));

    if Command::new("iverilog").arg("-V").output().is_ok() {
        let compiled = Command::new("iverilog")
            .current_dir(&dir)
            .args(["-g2012", "-s", "Probe", "-o", "probe.vvp"])
            .arg(here("probe.v"))
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{}", text(&compiled));
        let ran = Command::new("vvp")
            .current_dir(&dir)
            .args(["-m./probe.vpi", "probe.vvp"])
            .env_remove("PROBE")
            .output()
            .unwrap();
        assert_eq!(text(&ran), expected("probe.txt"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_tool_sees_what_only_siox_has() {
    let dir = scratch("own");
    probe(&dir);
    let ran = run(&dir, &["--vpi", "./probe.vpi", "-o", "probe.vcd"])
        .env("PROBE", "siox")
        .output()
        .unwrap();
    assert!(ran.status.success(), "{}", text(&ran));
    assert_eq!(text(&ran), expected("probe_siox.txt"));
    // The block is the root: the test it is built in is not to be seen.
    let waves = std::fs::read_to_string(dir.join("probe.vcd")).unwrap();
    assert!(waves.contains("$scope module Probe $end"));
    assert!(!waves.contains("SioxOutsideHost") && !waves.contains("siox_block"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_run_that_cannot_start_says_why() {
    let dir = scratch("usage");
    probe(&dir);
    let wrong: [(&[&str], &str); 3] = [
        (&[], "nothing drives Probe"),
        (&["--vpi", "./none.vpi"], "cannot load ./none.vpi"),
        (&["--what"], "unexpected argument: --what"),
    ];
    for (arguments, message) in wrong {
        let ran = run(&dir, arguments).output().unwrap();
        assert_eq!(ran.status.code(), Some(2), "{}", text(&ran));
        assert!(text(&ran).contains(message), "{}", text(&ran));
    }
    let source = dir.join("refused.siox");
    let refused = "module refused;\nentity Generic<N: integer> { a: integer<0..N> in }\n\
                   impl<N: integer> Generic<N> { }\n#[test]\nentity Test {}\nimpl Test { }\n";
    std::fs::write(&source, refused).unwrap();
    for (top, message) in [
        ("Generic", "`Generic` is generic"),
        ("Test", "`Test` is a test"),
    ] {
        let (built, said) = simulator(&source, top, &dir.join("refused.sim"));
        assert!(!built && said.contains(message), "{said}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cocotb_drives_a_design() {
    let python = std::env::var("SIOX_COCOTB_PYTHON").unwrap_or_else(|_| "python3".to_owned());
    // The version the runner is written for.
    let found = Command::new(&python)
        .args([
            "-c",
            "import cocotb, sys; sys.exit(not cocotb.__version__.startswith('2.'))",
        ])
        .output();
    if !found.is_ok_and(|found| found.status.success()) {
        eprintln!("skipped: {python} has no cocotb 2");
        return;
    }
    let dir = scratch("cocotb");
    let test = |arguments: &[&str]| {
        Command::new(&python)
            .current_dir(&dir)
            .arg(here("run_counter.py"))
            .arg(&dir)
            .args(arguments)
            .env("SIOXC", env!("CARGO_BIN_EXE_sioxc"))
            .env(
                "SIOX_STD",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("std"),
            )
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .output()
            .unwrap()
    };
    let ran = test(&[]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert!(
        text(&ran).contains("TESTS=4 PASS=4 FAIL=0"),
        "{}",
        text(&ran)
    );
    assert!(dir.join("Counter.fst").exists());
    let ran = test(&["+fail"]);
    assert!(
        text(&ran).contains("TESTS=4 PASS=3 FAIL=1"),
        "{}",
        text(&ran)
    );
    let _ = std::fs::remove_dir_all(dir);
}
