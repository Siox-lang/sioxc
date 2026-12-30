//! #542 (part): a function returning `[Logic]` from a fixed local. A `[T]`
//! is never a runtime array (2026-11-05 ruling), so `let l: [Logic] = f();`
//! is as long as the value; it was read as a runtime handle and the packed
//! bits as one ("invalid runtime string handle").

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn an_unsized_local_is_as_long_as_its_value() {
    let dir = std::env::temp_dir().join(format!("siox_issue_542_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("sized");
    let source = r#"module m;
use std::logic::Logic;
fn make_logic() -> [Logic] {
    let r: [Logic; 8] = "0101UX10";
    return r;
}
#[test] entity Tb {}
impl Tb { process {
    let l: [Logic] = make_logic();
    print!("<{} {}>", l::length, l);
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("sized.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let out = String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).into_owned();
    assert!(out.contains("<8 0101UX10>"), "{out}");
}

#[test]
fn unsigned_and_signed_into_logic_unconstrained_in_testbench() {
    let dir = std::env::temp_dir().join(format!("siox_issue_542_tb_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("into_tb");
    let source = r#"module m;
use std::logic::Logic;
use std::bits::{unsigned, signed};
#[test] entity Tb {}
impl Tb { process {
    let u: unsigned<8> = 42;
    let l: [Logic] = [Logic](u);
    let s: signed<8> = -1;
    let ls: [Logic] = [Logic](s);
    print!("<{} {}|{} {}>", l::length, l, ls::length, ls);
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("into_tb.siox"), source.to_string()),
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
    assert!(
        output.status.success(),
        "test binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(out.contains("<8 00101010|8 11111111>"), "{out}");
}

#[test]
fn unsigned_into_logic_in_hardware_continuous_assignment() {
    let dir = std::env::temp_dir().join(format!("siox_issue_542_hw_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("into_hw");
    let source = r#"module m;
use std::logic::Logic;
use std::bits::unsigned;
entity Dut { u: unsigned<8> in, l: [Logic; 8] out }
impl Dut { l = [Logic](u); }
#[test] entity Tb {}
impl Tb {
    let u: unsigned<8> = 42;
    let l: [Logic; 8];
    let dut: Dut = { .u = u, .l = l };
    process {
        await 1ns;
        print!("<{}>", l);
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("into_hw.siox"), source.to_string()),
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
    assert!(
        output.status.success(),
        "test binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(out.contains("<00101010>"), "{out}");
}
