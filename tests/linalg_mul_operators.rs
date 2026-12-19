//! `*` between a matrix and a column (`m * v` is `m.apply(v)`), and a matrix
//! or vector and a scalar (`m * s`, `v * s` are `scale`), in a testbench and
//! in hardware, chosen among `Matrix`'s `Mul` impls by the right operand.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_linalg_mul_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

fn run(name: &str, source: &str) -> String {
    let (ok, diagnostics, binary) = compile(name, source);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().expect("run the linalg test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{name}: {}\n{stdout}",
        output.status
    );
    stdout.replace('\n', "")
}

#[test]
fn matrix_times_vector_and_scalars_in_a_testbench() {
    let out = run(
        "mul_tb",
        r#"module m;
use std::linalg::{Vector, Matrix};
#[test] entity Tb {}
impl Tb {
    process {
        let a: Matrix<integer, 2, 3> = [[1, 2, 0], [0, 1, 3]];
        let v: Vector<integer, 3> = [1, 2, 3];
        let w: Vector<integer, 2> = a * v;
        let s: Matrix<integer, 2, 3> = a * 2;
        let k: Vector<integer, 3> = v * 3;
        let z: Vector<integer, 3> = a.transpose() * (a * v);
        let d: integer = v * k;
        let c: Vector<integer, 3> = v cross k + v cross v;
        let m: Vector<integer, 3> = v.cross(k);
        let p: Vector<integer, 3> = [1, 0, 0];
        let q: Vector<integer, 3> = [0, 1, 0];
        let e: Vector<integer, 3> = p cross q;
        print!("<{} {}>", w[0], w[1]);
        print!("<{} {} {} {} {} {}>", s[0][0], s[0][1], s[0][2], s[1][0], s[1][1], s[1][2]);
        print!("<{} {} {}>", k[0], k[1], k[2]);
        print!("<{} {} {}>", z[0], z[1], z[2]);
        print!("<dot {}>", d);
    }
}
"#,
    );
    assert!(out.contains("<5 11>"), "{out}");
    assert!(out.contains("<2 4 0 0 2 6>"), "{out}");
    assert!(out.contains("<3 6 9>"), "{out}");
    assert!(out.contains("<5 21 33>"), "{out}");
    assert!(out.contains("<dot 42>"), "{out}");
}

#[test]
fn matrix_times_vector_and_scalars_in_hardware() {
    let out = run(
        "mul_hw",
        r#"module m;
use std::bits::unsigned;
use std::linalg::{Vector, Matrix};
pub entity Dut {
    a: Matrix<unsigned<8>, 2, 3> in,
    v: Vector<unsigned<8>, 3> in,
    w: Vector<unsigned<8>, 2> out,
    s: Matrix<unsigned<8>, 2, 3> out,
    k: Vector<unsigned<8>, 3> out,
    d: unsigned<8> out,
    c: Vector<unsigned<8>, 3> in,
    x: Vector<unsigned<8>, 3> out,
}
impl Dut {
    w = a * v;
    s = a * 2;
    k = v * 3;
    d = v * v;
    x = v cross c;
}
#[test] entity Tb {}
impl Tb {
    let a: Matrix<unsigned<8>, 2, 3> = [[1, 2, 0], [0, 1, 3]];
    let v: Vector<unsigned<8>, 3> = [1, 2, 3];
    let w: Vector<unsigned<8>, 2>;
    let s: Matrix<unsigned<8>, 2, 3>;
    let k: Vector<unsigned<8>, 3>;
    let d: unsigned<8>;
    let c: Vector<unsigned<8>, 3> = [0, 0, 1];
    let x: Vector<unsigned<8>, 3>;
    let dut: Dut = Dut { .a = a, .v = v, .w = w, .s = s, .k = k, .d = d, .c = c, .x = x };
    process {
        await 1ns;
        print!("<{} {}>", w.0[0], w.0[1]);
        print!("<{} {} {} {} {} {}>", s.0[0][0], s.0[0][1], s.0[0][2], s.0[1][0], s.0[1][1], s.0[1][2]);
        print!("<{} {} {}>", k.0[0], k.0[1], k.0[2]);
        print!("<dot {}>", d);
        print!("<cross {} {} {}>", x.0[0], x.0[1], x.0[2]);
    }
}
"#,
    );
    assert!(out.contains("<5 11>"), "{out}");
    assert!(out.contains("<2 4 0 0 2 6>"), "{out}");
    assert!(out.contains("<3 6 9>"), "{out}");
    assert!(out.contains("<dot 14>"), "{out}");
    // [1, 2, 3] cross [0, 0, 1] = [2, -1, 0], -1 wrapping to 255 in 8 bits.
    assert!(out.contains("<cross 2 255 0>"), "{out}");
}

#[test]
fn cross_is_only_defined_in_three_and_seven_dimensions() {
    let (ok, diagnostics, _) = compile(
        "cross_bad",
        r#"module m;
use std::linalg::Vector;
#[test] entity Tb {}
impl Tb {
    process {
        let a: Vector<integer, 4> = [1, 2, 3, 4];
        let b: Vector<integer, 4> = a cross a;
    }
}
"#,
    );
    assert!(!ok, "a 4-vector cross product compiled");
    assert!(diagnostics.contains("error"), "{diagnostics}");
}

#[test]
fn a_column_of_the_wrong_length_is_rejected() {
    let (ok, diagnostics, _) = compile(
        "mul_bad",
        r#"module m;
use std::linalg::{Vector, Matrix};
#[test] entity Tb {}
impl Tb {
    process {
        let a: Matrix<integer, 2, 3> = [[1, 2, 0], [0, 1, 3]];
        let v: Vector<integer, 2> = [1, 2];
        let w: Vector<integer, 2> = a * v;
    }
}
"#,
    );
    assert!(!ok, "a 2x3 matrix times a 2-column compiled");
    assert!(diagnostics.contains("error"), "{diagnostics}");
}
