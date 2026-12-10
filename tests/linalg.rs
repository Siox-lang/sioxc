//! `std::linalg` (std-buildout; owner, 2026-12-09): `Vector<T, N>` and
//! `Matrix<T, R, C>` over a number type, with element-wise `+`/`-`, scaling,
//! the dot product, transpose, matrix-vector and matrix-matrix products, in
//! testbenches and hardware; and the generic and operator lowering they rest
//! on.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_linalg_{}", std::process::id()));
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
    String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).replace('\n', "")
}

#[test]
fn vectors_and_matrices_in_a_testbench() {
    let out = run(
        "testbench",
        r#"module m;
use std::linalg::{Vector, Matrix};
#[test] entity Tb {}
impl Tb { process {
    let a: Vector<integer, 3> = Vector { .e = [1, 2, 3] };
    let b: Vector<integer, 3> = Vector { .e = [4, 5, 6] };
    let s: Vector<integer, 3> = a + b;
    let d: Vector<integer, 3> = b - a;
    let k: Vector<integer, 3> = a.scale(2);
    print!("<{} {} {} {} {} {}>", s.e, d.e, k.e, a.dot(b), a[2], s[0]);
    let m: Matrix<integer, 2, 3> = Matrix { .m = [[1, 2, 3], [4, 5, 6]] };
    let t: Matrix<integer, 3, 2> = m.transpose();
    let p: Matrix<integer, 2, 2> = m * t;
    let v: Vector<integer, 2> = m.apply(a);
    print!("<{} {} {} {}>", t.m, p.m, v.e, (m + m).m);
    let x: Vector<real, 2> = Vector { .e = [0.5, 1.5] };
    print!("<{}>", x.dot(x));
} }
"#,
    );
    assert!(
        out.contains("<[5, 7, 9] [3, 3, 3] [2, 4, 6] 32 3 5>"),
        "{out}"
    );
    assert!(
        out.contains(
            "<[[1, 4], [2, 5], [3, 6]] [[14, 32], [32, 77]] [14, 32] [[2, 4, 6], [8, 10, 12]]>"
        ),
        "{out}"
    );
    assert!(out.contains("<2.5>"), "{out}");
}

#[test]
fn products_of_call_results() {
    // A call result's type is the declared one with the receiver's generics
    // put in (`m.transpose()` is a `Matrix<integer, 3, 2>`), so its fields
    // print and it can be an operand.
    let out = run(
        "calls",
        r#"module m;
use std::linalg::{Vector, Matrix};
#[test] entity Tb {}
impl Tb { process {
    let m: Matrix<integer, 2, 3> = Matrix { .m = [[1, 2, 3], [4, 5, 6]] };
    let a: Vector<integer, 3> = Vector { .e = [1, 2, 3] };
    let p: Matrix<integer, 2, 2> = m * m.transpose();
    print!("<{} {} {}>", p.m, m.transpose().m, (a + a).e);
} }
"#,
    );
    assert!(
        out.contains("<[[14, 32], [32, 77]] [[1, 4], [2, 5], [3, 6]] [2, 4, 6]>"),
        "{out}"
    );
}

#[test]
fn generic_locals_and_value_parameters() {
    // `let y: T;` and `N` in a generic body take what the call binds.
    let out = run(
        "generics",
        r#"module m;
fn mk<T>(x: T) -> T { let y: T; y = x; return y; }
pub struct B<T, N: integer> { pub e: T[N] }
impl<T, N: integer> B<T, N> {
    pub fn n() -> integer { return N; }
    pub fn copy() -> B<T, N> { let r: B<T, N>; r = self; return r; }
}
#[test] entity Tb {}
impl Tb { process {
    let b: B<integer, 3> = B { .e = [7, 8, 9] };
    print!("<{} {} {}>", mk(5), b.n(), b.copy().e);
} }
"#,
    );
    assert!(out.contains("<5 3 [7, 8, 9]>"), "{out}");
}

#[test]
fn a_struct_operator_with_a_statement_body() {
    // Value inlining cannot take the loops; the operator is a call the CFG
    // expands, as `q.mul(q)` is. It multiplied the packed structs.
    let out = run(
        "operator",
        r#"module m;
pub struct M { pub m: integer[2][2] }
impl Mul<M, M> for M {
    fn mul(rhs: M) -> M {
        let r: M;
        for i in 0..1 { for j in 0..1 {
            let a: integer = 0;
            for k in 0..1 { a = a + self.m[i][k] * rhs.m[k][j]; }
            r.m[i][j] = a;
        } }
        return r;
    }
}
#[test] entity Tb {}
impl Tb { process {
    let q: M = M { .m = [[1, 2], [3, 4]] };
    let p: M = q * q;
    print!("<{}>", p.m);
} }
"#,
    );
    assert!(out.contains("<[[7, 10], [15, 22]]>"), "{out}");
}

#[test]
fn a_struct_method_storing_in_a_loop_in_hardware() {
    // `r.e[i] = ..` in an unrolled loop has a constant path once the index
    // is written in; it had no aggregate value form.
    let out = run(
        "hardware",
        r#"module m;
use std::bits::unsigned;
pub struct S { pub e: unsigned<8>[2] }
impl S {
    pub fn swap() -> S {
        let r: S;
        for i in 0..1 { r.e[i] = self.e[1 - i]; }
        return r;
    }
}
pub entity Dut { v: S in, y: S out, }
impl Dut { y = v.swap(); }
#[test] entity Tb {}
impl Tb {
    let v: S = S { .e = [3, 7] };
    let y: S;
    let dut: Dut = Dut { .v = v, .y = y };
    process { await 1ns; print!("<{} {}>", y.e[0], y.e[1]); }
}
"#,
    );
    assert!(out.contains("<7 3>"), "{out}");
}

#[test]
fn vectors_and_matrices_in_hardware() {
    // A generic impl's methods and operators inline with the impl's
    // parameters written in, read off the receiver's written type.
    let out = run(
        "generic_hardware",
        r#"module m;
use std::bits::unsigned;
use std::linalg::{Vector, Matrix};
pub entity Rotate {
    v: Vector<unsigned<8>, 2> in,
    y: Vector<unsigned<8>, 2> out,
    s: Vector<unsigned<8>, 2> out,
    k: Vector<unsigned<8>, 2> out,
    d: unsigned<8> out,
    p: Matrix<unsigned<8>, 2, 2> out,
}
impl Rotate {
    let swap: Matrix<unsigned<8>, 2, 2> = Matrix { .m = [[0, 1], [1, 0]] };
    y = swap.apply(v);
    s = v + v;
    k = v.scale(3);
    d = v.dot(v);
    let m: Matrix<unsigned<8>, 2, 2> = Matrix { .m = [[1, 2], [3, 4]] };
    p = m * m;
}
#[test] entity Tb {}
impl Tb {
    let v: Vector<unsigned<8>, 2> = Vector { .e = [3, 7] };
    let y: Vector<unsigned<8>, 2>;
    let s: Vector<unsigned<8>, 2>;
    let k: Vector<unsigned<8>, 2>;
    let d: unsigned<8>;
    let p: Matrix<unsigned<8>, 2, 2>;
    let dut: Rotate = Rotate { .v = v, .y = y, .s = s, .k = k, .d = d, .p = p };
    process {
        await 1ns;
        print!("<{} {} {} {} {} {}>", y.e[0], y.e[1], s.e[0], s.e[1], k.e[0], k.e[1]);
        print!("<{} {} {} {} {}>", d, p.m[0][0], p.m[0][1], p.m[1][0], p.m[1][1]);
    }
}
"#,
    );
    assert!(out.contains("<7 3 6 14 9 21>"), "{out}");
    assert!(out.contains("<58 7 10 15 22>"), "{out}");
}
