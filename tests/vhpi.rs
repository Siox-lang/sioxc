//! A Siox design that VHPI tools drive (`--emit sim`). `tests/vhpi/probe.c`
//! looks at `probe.siox` and, where NVC is installed, at the same design in
//! VHDL, which has to look the same, in the same delta cycles.
//! `tests/vhpi/test_parts.py` drives `parts.siox` with cocotb, and on NVC
//! `parts.vhd`, where the Python of SIOX_COCOTB_PYTHON, or `python3` on PATH, has it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string() + &String::from_utf8_lossy(&output.stderr)
}

/// What a command said, which has to succeed.
fn success(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    text(&output)
}

/// A directory of one test, which goes when the test has passed.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_vhpi_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn here(name: &str) -> PathBuf {
    root().join("tests/vhpi").join(name)
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(here(name)).unwrap()
}

/// `probe.c` as a library, and `source` as a simulator, in `dir`.
fn probe(dir: &Path, source: &str, top: &str) {
    success(
        Command::new("cc")
            .args(["-shared", "-fPIC", "-Wall", "-Wextra", "-Werror", "-o"])
            .arg(dir.join("probe.vhpi"))
            .arg(here("probe.c")),
    );
    success(
        Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .current_dir(root())
            .arg(here(source))
            .args(["--emit", "sim", "-A", "warnings", "--top", top, "-o"])
            .arg(dir.join("probe.sim")),
    );
}

/// The simulator in `dir` with the probe.
fn run(dir: &Path) -> Command {
    let mut command = Command::new(dir.join("probe.sim"));
    command.current_dir(dir).args(["--vhpi", "./probe.vhpi"]);
    command.env_remove("PROBE");
    command
}

fn has_nvc() -> bool {
    Command::new("nvc").arg("--version").output().is_ok()
}

#[test]
fn a_tool_sees_what_it_sees_in_vhdl() {
    let dir = scratch("probe");
    probe(&dir, "probe.siox", "Probe");
    assert_eq!(success(&mut run(&dir)), expected("probe.txt"));

    if has_nvc() {
        let nvc = || {
            let mut command = Command::new("nvc");
            command.current_dir(&dir).arg("--std=2008");
            command.env_remove("PROBE");
            command
        };
        success(
            nvc()
                .args(["-a", "--preserve-case"])
                .arg(here("probe.vhd"))
                .args(["-e", "Probe"]),
        );
        let ran = nvc()
            .args(["-r", "--load=./probe.vhpi", "Probe"])
            .output()
            .unwrap();
        assert!(ran.status.success(), "{}", text(&ran));
        // It says on the other stream that a library ended it.
        let said = String::from_utf8_lossy(&ran.stdout);
        assert_eq!(said, expected("probe.txt"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_tool_sees_what_only_siox_has() {
    let dir = scratch("own");
    probe(&dir, "own.siox", "Own");
    let said = success(run(&dir).env("PROBE", "siox"));
    assert_eq!(said, expected("own.txt"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A tool that does not ask for the error would go on with a value it did not
/// write, as cocotb does.
#[test]
fn a_write_that_cannot_be_done_ends_the_run() {
    let dir = scratch("refused");
    probe(&dir, "own.siox", "Own");
    for (which, why) in [
        ("range", ":Own:digit: 12 is outside its range -9..9"),
        ("enum", ":Own:mode: its type has no such value"),
        ("state", ":Own:D: its type has no such value"),
        ("length", ":Own:d: the value has another number of elements"),
        ("force", ":Own:q: a connection computes it"),
    ] {
        let ran = run(&dir).env("PROBE", which).output().unwrap();
        let said = text(&ran);
        assert_eq!(ran.status.code(), Some(1), "{said}");
        assert!(said.contains(&format!("cannot write {why}")), "{said}");
        assert!(
            said.contains("writes\n") && !said.contains("finish"),
            "{said}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_library_of_another_interface_is_refused() {
    let dir = scratch("usage");
    probe(&dir, "own.siox", "Own");
    let ran = Command::new(dir.join("probe.sim"))
        .current_dir(&dir)
        .args(["--vpi", "probe.vhpi"])
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(2), "{}", text(&ran));
    assert!(text(&ran).contains("probe.vhpi is no VPI library"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cocotb_drives_a_design_as_one_of_vhdl() {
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
        let own = dir.join(arguments[0]);
        std::fs::create_dir_all(&own).unwrap();
        Command::new(&python)
            .current_dir(&own)
            .arg(here("run_parts.py"))
            .arg(&own)
            .args(arguments)
            .env("SIOXC", env!("CARGO_BIN_EXE_sioxc"))
            .env("SIOX_STD", root().join("std"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .output()
            .unwrap()
    };
    let mut runs: Vec<&[&str]> = vec![&["siox", "+case"], &["library"]];
    if has_nvc() {
        runs.push(&["nvc"]);
    }
    for arguments in runs {
        let ran = test(arguments);
        let said = text(&ran);
        assert!(ran.status.success(), "{arguments:?}: {said}");
        assert!(
            said.contains("TESTS=6 PASS=6 FAIL=0"),
            "{arguments:?}: {said}"
        );
    }
    // cocotb does not look at the error of a write; the run ends there.
    let ran = test(&["siox", "+range"]);
    let said = text(&ran);
    assert!(!ran.status.success(), "{said}");
    assert!(
        said.contains("cannot write :Parts:digit: 12 is outside its range 0..9"),
        "{said}"
    );
    assert!(!said.contains("not reached"), "{said}");
    let _ = std::fs::remove_dir_all(dir);
}
