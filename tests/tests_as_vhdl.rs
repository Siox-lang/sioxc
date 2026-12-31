//! The processes of a test run as those of a VHDL testbench do.
//!
//! - They start with the hardware, in the first delta cycle of time zero: an
//!   output of the design holds what it starts with. The design had settled
//!   before the test began.
//! - What the test declares is a signal, whoever uses it: what a process writes to it is seen a delta cycle later, by the
//!   design, by the other processes and by the writer itself. Each write
//!   settled the design at once, so two writes without a wait between them
//!   were a pulse, and what a process read depended on which ran first.
//! - A wait for a time that ends where an edge is due runs in the first
//!   delta cycle of that time: the clock has changed, what it clocks has
//!   not. The hardware settled first.
//! - A condition is waited for, also one that holds already: the process
//!   goes on when something it reads changes and it holds then. It went on
//!   at once.
//! - What a process declares is its variable, written and read at once.
//! - A connection that calls a function follows what the test writes: its
//!   wiring ran before the test's variables had their new values.
//!
//! `tests/mirror/tests_as_vhdl.siox` has a test for each, and
//! `tests/mirror/tests_as_vhdl.vhd` the same testbenches in VHDL: NVC 1.23.1
//! reports the same lines, and is run here where it is installed.

use std::process::Command;

const SOURCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/mirror/tests_as_vhdl.siox"
);
const MIRROR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/mirror/tests_as_vhdl.vhd"
);

/// Each test of the source with what it reports, in order.
const REPORTED: [(&str, &[&str]); 7] = [
    (
        "Start",
        &[
            "at start y 0",
            "a delta later y 4",
            "written a 3 y 4",
            "after 1ns a 7 y 8",
        ],
    ),
    ("Pulse", &["no wait between: 0", "a wait between: 1"]),
    ("Cross", &["reader sees 0", "a delta later 1"]),
    (
        "Timed",
        &[
            "at the edge clk '1' n 0",
            "a delta later n 0",
            "two later n 1",
        ],
    ),
    (
        "Held",
        &["woken at 4000000 with 5", "timed out at 10000000"],
    ),
    (
        "Own",
        &["own s 0 v 5", "own s 0 v 6", "a delta later s 1 v 6"],
    ),
    ("Called", &["through the call y 7", "after the write y 11"]),
];

fn scratch(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("siox_tests_as_vhdl_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_test_runs_as_a_vhdl_testbench() {
    let bin = scratch("siox").join("tests.bin");
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", SOURCE, "-o"])
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&bin).output().unwrap();
    let out =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    let expected: String = (REPORTED.iter())
        .map(|(test, lines)| format!("{}\ntest m::{test} ... ok\n", lines.join("\n")))
        .collect();
    assert!(out.contains(&expected), "{out}");
}

/// The same testbenches in VHDL report the same, where NVC is installed.
#[test]
fn nvc_reports_the_same() {
    let work = format!("--work=work:{}", scratch("nvc").join("work").display());
    let analysed = Command::new("nvc")
        .args(["--std=2008", &work, "-a", MIRROR])
        .output();
    let Ok(analysed) = analysed else {
        eprintln!("nvc is not installed: the mirror is not run");
        return;
    };
    assert!(
        analysed.status.success(),
        "{}",
        String::from_utf8_lossy(&analysed.stderr)
    );
    for (test, lines) in REPORTED {
        let ran = Command::new("nvc")
            .args(["--std=2008", &work, "-e", &test.to_lowercase(), "-r"])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&ran.stdout).to_string()
            + &String::from_utf8_lossy(&ran.stderr);
        // `** Note: 1ns+0: reader sees 0`
        let reported: Vec<&str> = (out.lines())
            .filter_map(|line| line.strip_prefix("** Note: "))
            .filter_map(|line| line.split_once(": "))
            .map(|(_, message)| message)
            .collect();
        assert_eq!(reported, lines, "{test}:\n{out}");
    }
}

/// A list and a text of the test are variables for all its processes: each
/// `push` goes on from the one before. Where a second process used the list,
/// two of them in a row left one element.
#[test]
fn a_list_of_the_test_is_a_variable() {
    let dir = scratch("list");
    std::fs::write(
        dir.join("m.siox"),
        "module m;
#[test] entity Tb {}
impl Tb {
    let xs: Vec<integer> = Vec(); let name: String = \"\";
    process { await 1ns; xs.push(1); xs.push(2); name = \"b\"; print!(\"writer {} {}\", xs.len(), name); }
    process { await 2ns; xs.push(3); print!(\"other {} {}\", xs.len(), name); }
}
",
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "m.siox", "-o", "m"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(dir.join("m")).output().unwrap();
    let out = String::from_utf8_lossy(&ran.stdout);
    assert!(out.contains("writer 2 b\nother 3 b\n"), "{out}");
}
