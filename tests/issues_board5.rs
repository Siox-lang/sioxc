//! Regression tests for the fifth bug-board batch: #897.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board5_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// Compile `source` as a test executable: whether it built, and its
/// rendered diagnostics.
fn diagnose(name: &str, source: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_issues_board5_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join(name)),
    );
    (compilation.succeeded(), compilation.render_diagnostics())
}

/// A method on a view, called on a port through that view in an entity
/// body or a process: the port is typed `Sink@Stream`, which named no impl
/// (#897).
#[test]
fn issue_897_view_methods_on_hardware_ports() {
    let out = run(
        "view_method",
        r#"module view_method;
use std::bits::unsigned;
struct Stream { pub valid: Bool, pub data: unsigned<8>, pub ready: Bool }
view Source for Stream { valid out, data out, ready in }
view Sink for Stream { valid in, data in, ready out }
impl Sink {
    pub fn fire() -> Bool { return self.valid and self.ready; }
    pub fn gated(mask: unsigned<8>) -> unsigned<8> {
        return if self.fire() { self.data and mask } else { 0 };
    }
}
entity Producer { tx: Stream Source }
impl Producer { tx.valid = true; tx.data = 42; }
entity Consumer { rx: Stream Sink, take: Bool in, got: unsigned<8> out, low: unsigned<8> out }
impl Consumer {
    rx.ready = take;
    got = if rx.fire() { rx.data } else { 0 };
    process { low = rx.gated(15); }
}
#[test]
entity Tb {}
impl Tb {
    let bus: Stream; let idle: Stream;
    let got: unsigned<8>; let low: unsigned<8>; let none: unsigned<8>; let nlow: unsigned<8>;
    let prod: Producer = Producer { .tx = bus };
    let cons: Consumer = Consumer { .rx = bus, .take = true, .got = got, .low = low };
    let other: Producer = Producer { .tx = idle };
    let off: Consumer = Consumer { .rx = idle, .take = false, .got = none, .low = nlow };
    process {
        await 1ns;
        print!("got={} low={} none={} nlow={}\n", got, low, none, nlow);
    }
}
"#,
    );
    assert!(out.contains("got=42 low=10 none=0 nlow=0"), "{out}");
}
