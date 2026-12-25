//! The value a signal is declared with is the value it starts with, as in
//! VHDL: no event. A testbench's `let clk: Bit = '1';` was stored as a first
//! write, so the hardware saw a rising edge at time zero and a register took
//! its input before any clock.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_initial_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_declared_value_is_no_event() {
    let printed = run(
        "declared",
        "module m; use std::logic::*; use std::bits::*;
entity Cnt { clk: Bit in, l: Logic in, d: unsigned<8> in,
  rises: integer out, events: integer out, levels: integer out, q: unsigned<8> out,
  data: integer out }
impl Cnt { let n: integer = 0; let e: integer = 0; let v: integer = 0; let r: unsigned<8> = 0;
  let m: integer = 0;
  process { if clk.rising() { n = n + 1; r = d; } }
  process { if clk::event { e = e + 1; } }
  process { if l::event { v = v + 1; } }
  process { if d::event { m = m + 1; } }
  rises = n; events = e; levels = v; q = r; data = m; }
#[test] entity T {}
impl T { let clk: Bit = '1'; let l: Logic = '0'; let d: unsigned<8> = 9;
  let rises: integer; let events: integer; let levels: integer; let q: unsigned<8>;
  let data: integer;
  let c: Cnt = { .clk = clk, .l = l, .d = d,
    .rises = rises, .events = events, .levels = levels, .q = q, .data = data };
  process { await 1ns; print!(\"start {} {} {} {} {}\", rises, events, levels, q, data);
    clk = '0'; await 1ns; clk = '1'; await 1ns;
    print!(\"edge {} {} {} {} {}\", rises, events, levels, q, data);
    d = 10; l = '1'; await 1ns; print!(\"data {} {} {} {} {}\", rises, events, levels, q, data); } }
",
    );
    for line in ["start 0 0 0 0 0", "edge 1 2 0 9 0", "data 1 2 1 9 1"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

/// A value hardware computes at time zero is a first assignment, and so an
/// event one delta cycle later, as it is in VHDL.
#[test]
fn a_value_computed_at_the_start_is_an_event() {
    let printed = run(
        "computed",
        "module m; use std::bits::*;
entity Seen { a: unsigned<8> in, sums: integer out }
impl Seen { let s: unsigned<8>; let n: integer = 0;
  s = a + 1;
  process { if s::event { n = n + 1; } }
  sums = n; }
#[test] entity T {}
impl T { let a: unsigned<8> = 4; let sums: integer;
  let c: Seen = { .a = a, .sums = sums };
  process { await 1ns; print!(\"start {}\", sums); a = 5; await 1ns; print!(\"then {}\", sums); } }
",
    );
    for line in ["start 1", "then 2"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}
