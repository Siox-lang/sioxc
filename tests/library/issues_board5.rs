//! Regression tests for the fifth bug-board batch: #897, #895.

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

#[test]
fn issue_897_process_calls_keep_two_views_of_one_backing_type_distinct() {
    let out = run(
        "process_view_identity",
        r#"module process_view_identity;
struct Bus { pub data: integer }
impl Bus {
    pub fn number() -> integer { return -1; }
    pub fn offset() -> integer { return 7; }
}
view ReaderA for Bus { data in }
view ReaderB for Bus { data in }
impl ReaderA {
    pub fn number() -> integer { return self.data + 100; }
    pub fn report() -> integer { return self.number() + self.offset(); }
}
impl Bus ReaderB {
    fn number() -> integer { return self.data + 200; }
    pub fn report() -> integer { return self.number() + 2; }
}
entity Consumer { left: Bus ReaderA, right: Bus ReaderB, a: integer out, b: integer out }
impl Consumer {
    process {
        a = left.report();
        b = right.report();
    }
}
#[test]
entity Tb {}
impl Tb {
    let left: Bus; let right: Bus;
    let a: integer; let b: integer;
    let consumer: Consumer = Consumer { .left = left, .right = right, .a = a, .b = b };
    process {
        left.data = 3; right.data = 9;
        await 1ns;
        assert!(a == 110 and b == 211);
        left.data = 8; right.data = 5;
        await 1ns;
        assert!(a == 115 and b == 207);
        print!("distinct view outputs: {} {}\n", a, b);
    }
}
"#,
    );
    assert!(out.contains("distinct view outputs: 115 207"), "{out}");
}

/// A recursive function returning a fixed array or a newtype over one: the
/// call stays a call, and had no layout to read it whole (#895).
#[test]
fn issue_895_recursive_array_results() {
    let out = run(
        "recursive_arrays",
        r#"module recursive_arrays;
use std::linalg::Vector;
fn fib_arr(n: integer) -> [integer; 2] {
    if n <= 0 { return [0, 1]; }
    let prev: [integer; 2] = fib_arr(n - 1);
    return [prev[1], prev[0] + prev[1]];
}
fn fib_vec(n: integer) -> Vector<integer, 2> {
    if n <= 0 { return [0, 1]; }
    let prev: Vector<integer, 2> = fib_vec(n - 1);
    return [prev[1], prev[0] + prev[1]];
}
#[test]
entity Tb {}
impl Tb {
    process {
        let a: [integer; 2] = fib_arr(6);
        let v: Vector<integer, 2> = fib_vec(7);
        print!("a={} {} v={} {}\n", a[0], a[1], v[0], v[1]);
    }
}
"#,
    );
    assert!(out.contains("a=8 13 v=13 21"), "{out}");
}
