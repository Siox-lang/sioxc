//! A process goes on after `await` in the delta cycle that met its edge or
//! condition, as a process of VHDL does after `wait until`: it reads what the
//! processes woken with it read. A register clocked by the edge it waited for
//! still holds what it held, and what the process writes next is sampled at
//! the edge after.
//!
//! It went on once the design had settled, and saw the register after the
//! edge.

use std::process::Command;

const SOURCE: &str = "module m;\n\
    use std::logic::Bit;\n\
    use std::bits::unsigned;\n\
    entity Reg { clk: Bit in, d: unsigned<8> in, q: unsigned<8> out }\n\
    impl Reg { let r: unsigned<8> = 0; process { if clk.rising() { r = d; } } q = r; }\n\
    #[test] entity Edge {}\n\
    impl Edge {\n\
    \x20   let clk: Bit = '0'; let d: unsigned<8> = 1; let q: unsigned<8>;\n\
    \x20   let u: Reg = { .clk = clk, .d = d, .q = q };\n\
    \x20   clk = not clk after 5ns;\n\
    \x20   process {\n\
    \x20       await clk.rising(); print!(\"first edge {}\", q);\n\
    \x20       d = 7;\n\
    \x20       await clk.falling(); print!(\"fallen {}\", q);\n\
    \x20       await clk.rising(); print!(\"second edge {}\", q);\n\
    \x20       await clk.falling(); print!(\"fallen {}\", q);\n\
    \x20       d = 9;\n\
    \x20       await clk.rising() for 100ns; print!(\"third edge {}\", q);\n\
    \x20       await q == 9; print!(\"met with {}\", q);\n\
    \x20       await 100ns; print!(\"later {}\", q);\n\
    \x20   }\n\
    }\n";

fn run() -> String {
    let dir = std::env::temp_dir().join(format!("siox_await_delta_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("edge.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let bin = dir.join("edge.bin");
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
    let ran = Command::new(&bin).output().unwrap();
    String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr)
}

/// What the process reports, as NVC 1.23.1 reports it for the same design in
/// VHDL (`tests/mirror/await_in_its_delta.vhd`).
const REPORTED: [&str; 7] = [
    "first edge 0",
    "fallen 1",
    "second edge 1",
    "fallen 7",
    "third edge 7",
    "met with 9",
    "later 9",
];

#[test]
fn a_process_goes_on_in_the_delta_cycle_of_its_edge() {
    let out = run();
    let expected = REPORTED.join("\n") + "\ntest m::Edge ... ok\n";
    assert!(out.contains(&expected), "{out}");
}

/// The same design in VHDL reports the same, where NVC is installed.
#[test]
fn nvc_reports_the_same() {
    let dir = std::env::temp_dir().join(format!("siox_await_delta_nvc_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/mirror/await_in_its_delta.vhd"
    );
    let ran = Command::new("nvc")
        .arg("--std=2008")
        .arg(format!("--work=work:{}", dir.join("work").display()))
        .args(["-a", source, "-e", "edge", "-r"])
        .output();
    let Ok(ran) = ran else {
        eprintln!("nvc is not installed: the mirror is not run");
        return;
    };
    let out =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    // `** Note: 5ns+0: first edge 0`
    let reported: Vec<&str> = (out.lines())
        .filter_map(|line| line.strip_prefix("** Note: "))
        .filter_map(|line| line.split_once(": "))
        .map(|(_, message)| message)
        .filter(|message| !message.starts_with("FINISH"))
        .collect();
    assert_eq!(reported, REPORTED, "{out}");
}
