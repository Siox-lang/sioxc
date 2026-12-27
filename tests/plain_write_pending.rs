//! A plain write to a signal that its process also writes with a delay is a
//! transaction of no delay on that process's projected waveform, as `x <= 7;`
//! is `x <= 7 after 0 fs;` in VHDL (the mirror pair `waits_plain_write_pending`
//! holds the behaviour against NVC). Here is what that costs: only such a
//! write is queued; every other plain write stays a store.

#![cfg(feature = "llvm")]

use std::process::Command;

fn llvm_ir(name: &str, body: &str) -> String {
    let source = format!("module m;\n#[test] entity T {{}}\nimpl T {{\n{body}\n}}\n");
    let dir = std::env::temp_dir().join(format!("siox_plainpend_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "llvm-ir"])
        .arg(&file)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
    let _ = std::fs::remove_dir_all(dir);
    text
}

fn queued(text: &str) -> usize {
    text.matches("call void @sx_runtime_schedule(").count()
}

const READER: &str = "    reader: process { await x::event for 9ns; print!(\"{}\", x); }";

#[test]
fn a_plain_write_beside_a_delayed_one_of_its_process_is_queued_with_no_delay() {
    let text = llvm_ir(
        "mixed",
        &format!(
            "    let x: integer = 0;\n    writer: process {{ x = 1 after 5ns; await 1ns; x = 7; }}\n{READER}"
        ),
    );
    assert_eq!(queued(&text), 2, "{text}");
    assert!(
        text.contains(", i64 0, ptr %process.schedule.words"),
        "{text}"
    );
}

/// The other process has a driver of its own, of a type that resolves: an
/// `integer` has one source (E-P014).
#[test]
fn a_plain_write_of_another_process_or_another_signal_stays_a_store() {
    let text = llvm_ir(
        "apart",
        &format!(
            "    let x: std::logic::Logic = 'Z'; let z: integer = 0;\n    \
             delayed: process {{ x = '1' after 5ns; z = 3; await 1ns; z = 4; }}\n    \
             plain: process {{ await 2ns; x = '0'; }}\n{READER}\n    \
             other: process {{ await z::event; print!(\"{{}}\", z); }}"
        ),
    );
    assert_eq!(queued(&text), 1, "{text}");
}

#[test]
fn a_variable_of_one_process_is_written_at_once_as_before() {
    let text = llvm_ir(
        "variable",
        "    let x: integer = 0;\n    \
         process { x = 1 after 5ns; await 1ns; x = 7; print!(\"{}\", x); await 9ns; print!(\"{}\", x); }",
    );
    assert_eq!(queued(&text), 1, "{text}");
}
