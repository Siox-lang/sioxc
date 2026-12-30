//! A newtype port (`a: Vector<integer, 3>`) wired to the array it wraps,
//! by the implicit `Assign` or the newtype's constructor: the port read zero.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable: its diagnostics when it fails,
/// else the run's stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_port_into_{}", std::process::id()));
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

#[test]
fn arrays_convert_into_newtype_ports() {
    let out = run(
        "port_into",
        r#"module pi;
use std::linalg::Vector;
entity Sub { a: Vector<integer, 3> in, s: integer out }
impl Sub { s = a[0] + a[1] + a[2]; }
entity Top { s1: integer out, s2: integer out, s3: integer out, s4: integer out }
impl Top {
    let arr: [integer; 3] = [10, 20, 30];
    let w: Sub = Sub { .a = arr, .s = s1 };
    let x: Sub = Sub { .a = [4, 5, 6], .s = s2 };
    let y: Sub = Sub { .a = Vector<integer, 3>(arr), .s = s3 };
    let z: Sub = Sub { .a = Vector<integer, 3>([1, 1, 1]), .s = s4 };
}
#[test]
entity Tb {}
impl Tb {
    let s: integer;
    let t: integer;
    let v: integer;
    let s1: integer;
    let s2: integer;
    let s3: integer;
    let s4: integer;
    let arr: [integer; 3] = [7, 8, 9];
    let vec: Vector<integer, 3> = Vector<integer, 3>([2, 2, 2]);
    let d: Sub = Sub { .a = [1, 2, 3], .s = s };
    let e: Sub = Sub { .a = arr, .s = t };
    let f: Sub = Sub { .a = vec, .s = v };
    let top: Top = Top { .s1 = s1, .s2 = s2, .s3 = s3, .s4 = s4 };
    process {
        await 1ns;
        print!("s={} t={} v={} {} {} {} {}\n", s, t, v, s1, s2, s3, s4);
    }
}
"#,
    );
    assert!(out.contains("s=6 t=24 v=6 60 15 60 3"), "{out}");
}

#[test]
fn a_value_with_no_conversion_is_an_error() {
    let out = run(
        "port_into_bad",
        r#"module pb;
use std::linalg::Vector;
entity Sub { a: Vector<integer, 3> in, s: integer out }
impl Sub { s = a[0]; }
#[test]
entity Tb {}
impl Tb {
    let s: integer;
    let d: Sub = Sub { .a = 5, .s = s };
}
"#,
    );
    assert!(
        out.contains("type mismatch on port `a`: the port is `Vector<integer, 3>`"),
        "{out}"
    );
}
