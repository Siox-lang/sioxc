//! `await <condition>` is VHDL's `wait until`: the process waits first and
//! tests its condition when something the condition reads changes, and only
//! then. A condition that holds already is waited for all the same.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, body: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_waits_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let source = format!("module {name};\n{body}\n");
    let input = SourceInput::memory(dir.join(format!("{name}.siox")), source);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(input, Emit::TestExecutable)
            .with_tests(true)
            .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().expect("the test runs");
    let _ = std::fs::remove_file(&binary);
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `seen` runs once for each change of `a`, not for those of `b` or `l`, and
/// not at first: as `wait until` in VHDL, the wait begins by waiting. The
/// others wait for a change of a value, of an `X` that takes a `0`'s place,
/// and for a time that runs out.
#[test]
fn a_condition_is_tested_when_what_it_reads_changes() {
    let output = run(
        "conditions",
        r#"use std::logic::Logic;
fn seen(v: integer, k: integer) -> Bool { print!("test {} {}", v, k); return v == k; }
#[test] entity T {}
impl T {
    let a: integer = 0;
    let b: integer = 0;
    let l: Logic = '0';
    process { await 1ns; b = 1; await 1ns; b = 2; await 1ns; a = 1; await 1ns; b = 3; await 1ns; a = 2; await 1ns; l = 'X'; await 5ns; finish(); }
    process { await seen(a, 2); print!("a is 2, b {}", b); }
    process { await l == 'X'; print!("l is X"); }
    process { await b == 2 for 10ns; print!("b is {}", b); await a == 7 for 2ns; print!("timeout, a {}", a); }
}"#,
    );
    let expected = "\nb is 2\ntest 1 2\ntimeout, a 1\ntest 2 2\na is 2, b 3\nl is X\n";
    assert!(output.contains(expected), "{output}");
    assert!(!output.contains("test 0 2"), "{output}");
}

/// Two waits of one process are woken each by its own condition's signals.
/// Neither tests its condition before one of them changes (VHDL's
/// `wait until`): there is no `test 0 2` at the start and no `test 3 4` when
/// the second wait begins.
#[test]
fn each_wait_has_its_own_signals() {
    let output = run(
        "own",
        r#"fn seen(v: integer, k: integer) -> Bool { print!("test {} {}", v, k); return v >= k; }
#[test] entity T {}
impl T {
    let a: integer = 0;
    let b: integer = 0;
    process { for i in 1..3 { await 1ns; b = i; } for i in 1..2 { await 1ns; a = i; } await 1ns; b = 4; await 1ns; finish(); }
    process { await seen(a, 2); await seen(b, 4); print!("done"); }
}"#,
    );
    let expected = "\ntest 1 2\ntest 2 2\ntest 4 4\ndone\n";
    assert!(output.contains(expected), "{output}");
    assert!(!output.contains("test 0 2"), "{output}");
}

/// A condition that asks the host depends on more than signals: it is tested
/// after any change.
#[test]
fn a_condition_that_calls_the_host_is_tested_after_any_change() {
    let output = run(
        "host",
        r#"use std::ffi::c_int;
extern "C" { fn rand() -> c_int; }
#[test] entity T {}
impl T {
    let a: integer = 0;
    process { for i in 1..5 { await 1ns; a = i; } print!("a {}", a); finish(); }
    process { await a == a and rand() < 0 for 100ns; print!("never"); }
    process { let n: integer = 0; await a == 2; print!("two"); }
    process { let k: c_int = 0; await rand() >= 0; print!("asked"); }
}"#,
    );
    assert!(
        output.contains("asked") && output.contains("two") && !output.contains("never"),
        "{output}"
    );
}
