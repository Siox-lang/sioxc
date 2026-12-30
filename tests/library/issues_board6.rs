//! Regression tests for the sixth bug-board batch: #886.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board6_{}", std::process::id()));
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
    let dir = std::env::temp_dir().join(format!("siox_issues_board6_{}", std::process::id()));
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

/// Calls of a specialized impl's methods (#880): through a qualified path,
/// from a generic function, and from two expansions of one macro, whose
/// method name shares a span (#886).
#[test]
fn issue_886_specialized_method_calls() {
    let out = run(
        "specialized_calls",
        r#"module specialized_calls;
use std::linalg::Vector;
pub struct Tag<T, N: integer>([T; N]);
impl<T> Tag<T, 3> {
    pub static fn make(x: T) -> Tag<T, 3> { return Tag { [x, x, x] }; }
}
pub struct Rep<T, N: integer>([T; N]);
impl<T, N: integer> Rep<T, N> {
    pub static fn fill(x: T) -> Rep<T, N> { return Rep { [x, x] }; }
}
fn cross3<T>(a: Vector<T, 3>, b: Vector<T, 3>) -> Vector<T, 3> { return a.cross(b); }
macro do_cross($a: expr, $b: expr) { $a.cross($b) }
#[test]
entity Tb {}
impl Tb {
    process {
        let t: Tag<integer, 3> = Tag<integer, 3>::make(70000);
        let r: Rep<integer, 2> = Rep<integer, 2>::fill(9);
        let a: Vector<integer, 3> = [1, 0, 0];
        let b: Vector<integer, 3> = [0, 1, 0];
        let c: Vector<integer, 3> = cross3(a, b);
        let a7: Vector<integer, 7> = [1, 0, 0, 0, 0, 0, 0];
        let b7: Vector<integer, 7> = [0, 1, 0, 0, 0, 0, 0];
        let m3: Vector<integer, 3> = do_cross!(a, b);
        let m7: Vector<integer, 7> = do_cross!(a7, b7);
        print!("t={} {} r={} c={} m3={} m7={}\n", t.0[0], t.0[2], r.0[1], c[2], m3[2], m7[3]);
    }
}
"#,
    );
    assert!(out.contains("t=70000 70000 r=9 c=1 m3=1 m7=1"), "{out}");
}

/// A specialized method with a receiver, called by path, is rejected as any
/// method with a receiver is: it slipped past the check and failed in
/// lowering (#886).
#[test]
fn issue_886_specialized_receiver_method_by_path() {
    let (ok, diagnostics) = diagnose(
        "specialized_ufcs",
        r#"module specialized_ufcs;
use std::linalg::Vector;
#[test]
entity Tb {}
impl Tb {
    process {
        let a: Vector<integer, 3> = [1, 0, 0];
        let c: Vector<integer, 3> = Vector<integer, 3>::cross(a, a);
        print!("{}\n", c[0]);
    }
}
"#,
    );
    assert!(!ok);
    assert!(
        diagnostics.contains("E-P008") && diagnostics.contains("has a receiver"),
        "{diagnostics}"
    );
}

/// `std::linalg` in hardware: a method on an operator's result, and a
/// non-square matrix product, whose result is not its left operand's shape
/// (#888).
#[test]
fn issue_888_linalg_chains_and_non_square_products_in_hardware() {
    let out = run(
        "linalg_hw",
        r#"module bug_linalg_hw;
use std::bits::unsigned;
use std::linalg::{Vector, Matrix};
entity Dut {
    a: Vector<unsigned<8>, 2> in,
    b: Vector<unsigned<8>, 2> in,
    m: Matrix<unsigned<16>, 2, 3> in,
    n: Matrix<unsigned<16>, 3, 2> in,
    y: Vector<unsigned<8>, 2> out,
    p: Matrix<unsigned<16>, 2, 2> out,
}
impl Dut {
    y = (a + b).scale(2);
    p = m * n;
}
#[test]
entity Tb {}
impl Tb {
    let a: Vector<unsigned<8>, 2> = [1, 2];
    let b: Vector<unsigned<8>, 2> = [3, 4];
    let m: Matrix<unsigned<16>, 2, 3> = [[1, 2, 3], [4, 5, 6]];
    let n: Matrix<unsigned<16>, 3, 2> = [[7, 8], [9, 10], [11, 12]];
    let y: Vector<unsigned<8>, 2>;
    let p: Matrix<unsigned<16>, 2, 2>;
    let d: Dut = Dut { .a = a, .b = b, .m = m, .n = n, .y = y, .p = p };
    process {
        await 1ns;
        print!("y={} {} p={} {} {} {}\n", y[0], y[1], p[0][0], p[0][1], p[1][0], p[1][1]);
    }
}
"#,
    );
    assert!(out.contains("y=8 12 p=58 64 139 154"), "{out}");
}

/// An attribute of an applied generic type, `Type<Args>::attr`: a format's
/// bounds, and a type attribute over the type's own parameter (#893).
#[test]
fn issue_893_attributes_of_applied_generic_types() {
    let out = run(
        "generic_type_attrs",
        r#"module generic_type_attrs;
use std::fixed::{ufixed, sfixed};
use std::float::float;
struct Box1<W: integer> { pub raw: integer }
impl<W: integer> Box1<W> {
    pub attr w: integer = W;
    pub attr bytes: integer = W / 8;
}
#[test]
entity Tb {}
impl Tb {
    process {
        let a: integer = 3;
        let b: integer = 5;
        print!("got={} {} {} {} {} {} {}\n", ufixed<8, 4>::low, ufixed<8, 4>::high,
            sfixed<6, 2>::length, float<32, 23>::length, Box1<16>::w, Box1<32>::bytes, a < b);
    }
}
"#,
    );
    assert!(out.contains("got=-4 3 6 32 16 4 true"), "{out}");
}
