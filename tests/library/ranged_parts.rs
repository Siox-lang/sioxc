//! Ranged numbers inside structs, arrays, tuples and payloads: printing them,
//! and where they start when nothing sets them.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable: its diagnostics when it fails, else
/// what the run printed.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_ranged_parts_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    if !compilation.succeeded() {
        return compilation.render_diagnostics();
    }
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// Printing a value that holds a ranged number stopped with "declares packed
/// width Some(64), but its layout requires 3".
#[test]
fn a_ranged_number_inside_a_value_prints() {
    let out = run(
        "prints",
        r#"module prints;
pub struct Inner { pub p: integer, pub r: integer<2..5>, pub m: integer<-3..3> }
pub enum Held { A(integer<2..5>), B }
type Byte = integer<0..255>;
#[test] entity T {}
impl T {
    let u: Inner; let a: [integer<2..5>; 2]; let t: (Byte, integer<-9..9>);
    process {
        u = Inner { .p = 1, .r = 3, .m = -2 }; a = [4, 5]; t = (255, -9);
        await 1ns;
        let l: Inner = u; let v: Vec<Byte> = [1, 250]; let h: Held = Held::A(4);
        print!("{:?} {:?} {:?}", u, a, t);
        print!("{:?} {:?} {:?}", l, v, h);
    }
}
"#,
    );
    assert!(
        out.contains("Inner { p: 1, r: 3, m: -2 } [4, 5] (255, -9)\n"),
        "{out}"
    );
    assert!(
        out.contains("Inner { p: 1, r: 3, m: -2 } [1, 250] A(4)\n"),
        "{out}"
    );
}

/// An array of structs is one signal, whose ranged parts started at 0, outside
/// their range.
#[test]
fn ranged_parts_of_an_unset_array_start_in_their_range() {
    let out = run(
        "starts",
        r#"module starts;
pub struct Inner { pub p: integer, pub r: integer<2..5>, pub d: [integer<-4..-1>; 2] }
entity E { a: [Inner; 2] out, b: [Inner; 2] out }
impl E { let unset: [Inner; 2]; a = unset; let part: [Inner; 2]; part[0].p = 7; b = part; }
#[test] entity T {}
impl T {
    let a: [Inner; 2]; let b: [Inner; 2]; let e: E = { .a = a, .b = b };
    process { await 1ns; print!("a {:?}", a); print!("b {:?}", b); }
}
"#,
    );
    let inner = |p| format!("Inner {{ p: {p}, r: 2, d: [-1, -1] }}");
    let unset = format!("a [{}, {}]", inner(0), inner(0));
    let part = format!("b [{}, {}]", inner(7), inner(0));
    assert!(out.contains(&unset) && out.contains(&part), "{out}");
}
