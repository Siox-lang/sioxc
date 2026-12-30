//! `std::linalg` (std-buildout; owner, 2026-12-09): the newtypes
//! `Vector<T, N>`, `Matrix<T, R, C>` and `Tensor<T, P, R, C>` over a number type, with element-wise `+`/`-`, scaling,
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
    let output = Command::new(&binary)
        .output()
        .expect("run the emitted linalg test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{name}: native test exited {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stdout.replace('\n', "")
}

#[test]
fn vectors_and_matrices_in_a_testbench() {
    let out = run(
        "testbench",
        r#"module m;
use std::linalg::{Vector, Matrix};
#[test] entity Tb {}
impl Tb { process {
    let a: Vector<integer, 3> = [1, 2, 3];
    let b: Vector<integer, 3> = [4, 5, 6];
    let s: Vector<integer, 3> = a + b;
    let d: Vector<integer, 3> = b - a;
    let k: Vector<integer, 3> = a.scale(2);
    print!("<{} {} {} {} {} {}>", s.0, d.0, k.0, a.dot(b), a[2], s[0]);
    let m: Matrix<integer, 2, 3> = [[1, 2, 3], [4, 5, 6]];
    let t: Matrix<integer, 3, 2> = m.transpose();
    let p: Matrix<integer, 2, 2> = m * t;
    let v: Vector<integer, 2> = m.apply(a);
    print!("<{} {} {} {}>", t.0, p.0, v.0, (m + m).0);
    let x: Vector<real, 2> = [0.5, 1.5];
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
    let m: Matrix<integer, 2, 3> = [[1, 2, 3], [4, 5, 6]];
    let a: Vector<integer, 3> = [1, 2, 3];
    let p: Matrix<integer, 2, 2> = m * m.transpose();
    print!("<{} {} {}>", p.0, m.transpose().0, (a + a).0);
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
pub struct B<T, N: integer> { pub e: [T; N] }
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
fn a_generic_structs_array_field_takes_a_whole_array() {
    // `v.e: [T; N]` is typed as declared; a literal stored into it took one
    // element of three.
    let out = run(
        "field",
        r#"module m;
pub struct V<T, N: integer> { pub e: [T; N] }
#[test] entity Tb {}
impl Tb { process {
    let a: V<integer, 3>;
    a.e = [1, 2, 3];
    print!("<{}>", a.e);
} }
"#,
    );
    assert!(out.contains("<[1, 2, 3]>"), "{out}");
}

#[test]
fn tensors_and_newtype_positions() {
    let out = run(
        "tensor",
        r#"module m;
use std::linalg::{Vector, Tensor};
#[test] entity Tb {}
impl Tb { process {
    let t: Tensor<integer, 2, 2, 2> = [[[1, 2], [3, 4]], [[5, 6], [7, 8]]];
    print!("<{} {} {}>", t[1][0][1], (t + t).0, t.scale(3)[1]);
    let a: Vector<integer, 3> = [1, 2, 3];
    a.0[0] = 9;
    print!("<{} {}>", a[0], (t - t)[0][1][1]);
} }
"#,
    );
    assert!(
        out.contains("<6 [[[2, 4], [6, 8]], [[10, 12], [14, 16]]] [[15, 18], [21, 24]]>"),
        "{out}"
    );
    assert!(out.contains("<9 0>"), "{out}");
}

#[test]
fn a_struct_operator_with_a_statement_body() {
    // Value inlining cannot take the loops; the operator is a call the CFG
    // expands, as `q.mul(q)` is. It multiplied the packed structs.
    let out = run(
        "operator",
        r#"module m;
pub struct M { pub m: [[integer; 2]; 2] }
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
impl Mul<integer, M> for M {
    fn mul(rhs: integer) -> M {
        let r: M;
        for i in 0..1 { for j in 0..1 { r.m[i][j] = self.m[i][j] * rhs; } }
        return r;
    }
}
#[test] entity Tb {}
impl Tb { process {
    let q: M = M { .m = [[1, 2], [3, 4]] };
    let p: M = q * q;
    let s: M = q * 3;
    print!("<{} {}>", p.m, s.m);
} }
"#,
    );
    assert!(
        out.contains("<[[7, 10], [15, 22]] [[3, 6], [9, 12]]>"),
        "{out}"
    );
}

#[test]
fn a_struct_method_storing_in_a_loop_in_hardware() {
    // `r.e[i] = ..` in an unrolled loop has a constant path once the index
    // is written in; it had no aggregate value form.
    let out = run(
        "hardware",
        r#"module m;
use std::bits::unsigned;
pub struct S { pub e: [unsigned<8>; 2] }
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
    q: Matrix<unsigned<8>, 2, 3> out,
}
impl Rotate {
    let swap: Matrix<unsigned<8>, 2, 2> = [[0, 1], [1, 0]];
    y = swap.apply(v);
    s = v + v;
    k = v.scale(3);
    d = v.dot(v);
    let m: Matrix<unsigned<8>, 2, 2> = [[1, 2], [3, 4]];
    p = m * m;
    let n: Matrix<unsigned<8>, 2, 3> = [[2, 0, 1], [1, 5, 2]];
    q = m * n;
}
#[test] entity Tb {}
impl Tb {
    let v: Vector<unsigned<8>, 2> = [3, 7];
    let y: Vector<unsigned<8>, 2>;
    let s: Vector<unsigned<8>, 2>;
    let k: Vector<unsigned<8>, 2>;
    let d: unsigned<8>;
    let p: Matrix<unsigned<8>, 2, 2>;
    let q: Matrix<unsigned<8>, 2, 3>;
    let dut: Rotate = Rotate { .v = v, .y = y, .s = s, .k = k, .d = d, .p = p, .q = q };
    process {
        await 1ns;
        print!("<{} {} {} {} {} {}>", y.0[0], y.0[1], s.0[0], s.0[1], k.0[0], k.0[1]);
        print!("<{} {} {} {} {}>", d, p.0[0][0], p.0[0][1], p.0[1][0], p.0[1][1]);
        print!("<{} {} {} {} {} {}>", q.0[0][0], q.0[0][1], q.0[0][2], q.0[1][0], q.0[1][1], q.0[1][2]);
    }
}
"#,
    );
    assert!(out.contains("<7 3 6 14 9 21>"), "{out}");
    assert!(out.contains("<58 7 10 15 22>"), "{out}");
    assert!(out.contains("<4 10 5 10 20 11>"), "{out}");
}

#[test]
fn from_arrays_and_matrix_indexing() {
    // `From` builds a vector or matrix from its array; `m[r]` is a row, so
    // `m[r][c]` is an element.
    let out = run(
        "from_index",
        r#"module m;
use std::linalg::{Vector, Matrix};
#[test] entity Tb {}
impl Tb { process {
    let a: Vector<integer, 3> = Vector<integer, 3>([1, 2, 3]);
    let m: Matrix<integer, 2, 3> = Matrix<integer, 2, 3>([[1, 2, 3], [4, 5, 6]]);
    print!("<{} {} {} {} {}>", a.0, a[1], m.0, m[1][2], m[0]);
    // The conversion is implicit where the type is known.
    let n: Matrix<integer, 3, 3> = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
    let b: Vector<integer, 3> = [4, 5, 6];
    print!("<{} {} {}>", n.0, n[2][1], (n.apply(b))[0]);
} }
"#,
    );
    assert!(
        out.contains("<[1, 2, 3] 2 [[1, 2, 3], [4, 5, 6]] 6 [1, 2, 3]>"),
        "{out}"
    );
    assert!(
        out.contains("<[[1, 2, 3], [4, 5, 6], [7, 8, 9]] 8 32>"),
        "{out}"
    );
}

#[test]
fn from_arrays_and_matrix_indexing_in_hardware() {
    let out = run(
        "from_index_hardware",
        r#"module m;
use std::bits::unsigned;
use std::linalg::{Vector, Matrix};
pub entity Dut {
    i: unsigned<8> in,
    v: Vector<unsigned<8>, 2> out,
    x: unsigned<8> out,
}
impl Dut {
    let m: Matrix<unsigned<8>, 2, 2> = Matrix<unsigned<8>, 2, 2>([[1, 2], [3, 4]]);
    v = Vector<unsigned<8>, 2>([i, 9]);
    x = m[1][0];
}
#[test] entity Tb {}
impl Tb {
    let i: unsigned<8> = 5;
    let v: Vector<unsigned<8>, 2>;
    let x: unsigned<8>;
    let dut: Dut = Dut { .i = i, .v = v, .x = x };
    process { await 1ns; print!("<{} {} {}>", v.0[0], v.0[1], x); }
}
"#,
    );
    assert!(out.contains("<5 9 3>"), "{out}");
}

#[test]
fn explicit_array_from_keeps_rank_and_checked_dimensions() {
    let out = run(
        "array_from_tensor",
        r#"module m;
use std::linalg::Tensor;
#[test] entity Tb {}
impl Tb { process {
    let values: [[[integer; 2]; 1]; 2] = [[[1, 2]], [[3, 4]]];
    let t: Tensor<integer, 2, 1, 2> = Tensor<integer, 2, 1, 2>(values);
    print!("<{}>", t.0);
} }
"#,
    );
    assert!(out.contains("<[[[1, 2]], [[3, 4]]]>"), "{out}");

    for dimensions in ["[integer; 4]", "[[integer; 1]; 4]"] {
        let source = format!(
            "module m; use std::linalg::Matrix;
             fn wrong(values: {dimensions}) -> Matrix<integer, 2, 2> {{
                 return Matrix<integer, 2, 2>(values);
             }}"
        );
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory("array_from_wrong.siox", source),
                Emit::Metadata,
            ),
        );
        assert!(!compilation.succeeded());
        assert!(
            compilation
                .render_diagnostics()
                .contains("no array conversion"),
            "{}",
            compilation.render_diagnostics()
        );
    }
}

#[test]
fn specialized_impls_choose_by_type_arguments() {
    // `impl<T> U<T, 3>` and `impl<T> U<T, 7>` both declare `which`; an
    // instance takes its own, and the general impl's methods as well.
    let out = run(
        "specialized",
        r#"module m;
pub struct U<T, N: integer>([T; N]);
impl<T, N: integer> U<T, N> { pub fn n() -> integer { return N; } }
impl<T, N: integer> From<[T; N]> for U<T, N> {
    static fn from(e: [T; N]) -> U<T, N> { return U { e }; }
}
impl<T, N: integer> Assign<[T; N]> for U<T, N> {
    static fn assign(value: [T; N]) -> U<T, N> { return U { value }; }
}
impl<T> U<T, 3> { pub fn which() -> integer { return 30 + self.n(); } }
impl<T> U<T, 7> { pub fn which() -> integer { return 70 + self.n(); } }
#[test] entity Tb {}
impl Tb { process {
    let a: U<integer, 3> = [1, 2, 3];
    let b: U<integer, 7> = [1, 2, 3, 4, 5, 6, 7];
    print!("<{} {} {}>", a.which(), b.which(), a.n());
} }
"#,
    );
    assert!(out.contains("<33 77 3>"), "{out}");
}

#[test]
fn cross_products_in_three_and_seven_dimensions() {
    let out = run(
        "cross",
        r#"module m;
use std::linalg::Vector;
#[test] entity Tb {}
impl Tb { process {
    let a: Vector<integer, 3> = [1, 2, 3];
    let b: Vector<integer, 3> = [4, 5, 6];
    let p: Vector<integer, 7> = [1, 2, 3, 4, 5, 6, 7];
    let q: Vector<integer, 7> = [7, 6, 5, 4, 3, 2, 1];
    print!("<{} {} {}>", a.cross(b).0, p.cross(q).0, a.cross(b).dot(a));
} }
"#,
    );
    assert!(
        out.contains("<[-3, 6, -3] [-56, 0, 56, 0, 56, 0, -56] 0>"),
        "{out}"
    );
}

#[test]
fn cross_in_hardware() {
    let out = run(
        "cross_hardware",
        r#"module m;
use std::linalg::Vector;
pub entity Dut { a: Vector<integer, 3> in, b: Vector<integer, 3> in, c: Vector<integer, 3> out, }
impl Dut { c = a.cross(b); }
#[test] entity Tb {}
impl Tb {
    let a: Vector<integer, 3> = [1, 2, 3];
    let b: Vector<integer, 3> = [4, 5, 6];
    let c: Vector<integer, 3>;
    let dut: Dut = Dut { .a = a, .b = b, .c = c };
    process { await 1ns; print!("<{} {} {}>", c[0], c[1], c[2]); }
}
"#,
    );
    assert!(out.contains("<-3 6 -3>"), "{out}");
}

#[test]
fn no_cross_product_in_five_dimensions() {
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(
                std::env::temp_dir().join("siox_linalg_cross5.siox"),
                r#"module m;
use std::linalg::Vector;
#[test] entity Tb {}
impl Tb { process {
    let a: Vector<integer, 5> = [1, 2, 3, 4, 5];
    let c: Vector<integer, 5> = a.cross(a);
} }
"#
                .to_string(),
            ),
            Emit::TestExecutable,
        )
        .with_output(std::env::temp_dir().join("siox_linalg_cross5")),
    );
    assert!(!compilation.succeeded());
    assert!(
        compilation.render_diagnostics().contains("cross"),
        "{}",
        compilation.render_diagnostics()
    );
}

#[test]
fn a_specialized_member_may_not_repeat_a_general_one() {
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory(
                std::env::temp_dir().join("siox_linalg_overlap.siox"),
                r#"module m;
pub struct U<T, N: integer>([T; N]);
impl<T, N: integer> U<T, N> { pub fn n() -> integer { return N; } }
impl<T> U<T, 3> { pub fn n() -> integer { return 3; } }
"#
                .to_string(),
            ),
            Emit::Metadata,
        ));
    let rendered = compilation.render_diagnostics();
    assert!(
        rendered.contains("duplicate inherent member `n`"),
        "{rendered}"
    );
}
