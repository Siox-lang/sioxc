//! Runtime arrays (`Vec`, `String`) held in fixed arrays, structs, tuples and
//! each other: compared by what they hold, copied and sliced as values (#945).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile(name: &str, body: &str) -> (std::path::PathBuf, Result<(), String>) {
    let dir = std::env::temp_dir().join(format!("siox_stores_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let source = format!("module {name};\n{body}\n");
    let input = SourceInput::memory(dir.join(format!("{name}.siox")), source);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(input, Emit::TestExecutable)
            .with_tests(true)
            .with_output(&binary),
    );
    let result = if compilation.succeeded() {
        Ok(())
    } else {
        Err(compilation.render_diagnostics())
    };
    (binary, result)
}

/// Whether the program prints `expected`, line by line.
fn prints(name: &str, body: &str, expected: &[&str]) {
    let (binary, result) = compile(name, body);
    result.unwrap_or_else(|error| panic!("{name}: {error}"));
    let output = Command::new(&binary).output().expect("the test runs");
    let _ = std::fs::remove_file(&binary);
    let output = String::from_utf8_lossy(&output.stdout).into_owned();
    let expected = format!("\n{}\ntest {name}::T ... ok", expected.join("\n"));
    assert!(output.contains(&expected), "{name}: {output}");
}

/// Equality is that of the elements, a user's own included, at every depth.
#[test]
fn they_compare_by_what_they_hold() {
    prints(
        "eq",
        r#"#[derive(Eq)] pub struct Holder { pub lists: [Vec<integer>; 2] }
#[test] entity T {}
impl T { process {
    let a: Holder = Holder { .lists = [Vec<integer>([1, 2]), Vec<integer>([3])] };
    let b: Holder = Holder { .lists = [Vec<integer>([1, 2]), Vec<integer>([3])] };
    let c: Holder = Holder { .lists = [Vec<integer>([1, 2]), Vec<integer>([4])] };
    print!("{} {}", a == b, a == c);
} }"#,
        &["true false"],
    );
    prints(
        "dn",
        r#"#[test] entity T {}
impl T { process {
    let a: Vec<Vec<integer>> = [Vec<integer>([1, 2]), Vec<integer>([3])]; let b: Vec<Vec<integer>> = [Vec<integer>([1, 2]), Vec<integer>([3])]; let c: Vec<String> = ["a", "b"]; let d: Vec<String> = ["a", "b"];
    print!("{} {}", a == b, c == d);
    let e: [integer; 3] = [1, 2, 3]; let f: [integer; 2] = e[1..2]; print!("{}", f[1]);
} }"#,
        &["true true", "3"],
    );
    prints(
        "own",
        r#"struct Near { pub v: integer }
impl Eq<Near> for Near { fn eq(rhs: Near) -> Bool { return self.v / 10 == rhs.v / 10; } }
#[derive(Eq)] struct Bag { pub items: Vec<Near>, pub names: [Vec<String>; 2] }
#[test] entity T {}
impl T { process {
    let a: Vec<Vec<Near>> = [Vec<Near>([Near { .v = 11 }]), Vec<Near>([Near { .v = 25 }])];
    let b: Vec<Vec<Near>> = [Vec<Near>([Near { .v = 12 }]), Vec<Near>([Near { .v = 29 }])];
    let c: Vec<Vec<Near>> = [Vec<Near>([Near { .v = 12 }]), Vec<Near>([Near { .v = 39 }])];
    print!("{} {} {}", a == b, a == c, a != b);
    let p: Bag = Bag { .items = [Near { .v = 1 }], .names = [Vec<String>(["x"]), Vec<String>(["y", "z"])] };
    let q: Bag = Bag { .items = [Near { .v = 5 }], .names = [Vec<String>(["x"]), Vec<String>(["y", "z"])] };
    let r: Bag = Bag { .items = [Near { .v = 5 }], .names = [Vec<String>(["x"]), Vec<String>(["y", "w"])] };
    print!("{} {} {}", p == q, p == r, p != r);
    let bags: Vec<Bag> = [p, r]; let more: Vec<Bag> = [q, r]; let less: Vec<Bag> = [q, q];
    print!("{} {}", bags == more, bags == less);
} }"#,
        &["true false false", "true false true", "true false"],
    );
    prints(
        "deep",
        r#"#[test] entity T {}
impl T { process {
    let a: Vec<Vec<Vec<integer>>> = [Vec<Vec<integer>>([Vec<integer>([1, 2])])];
    let b: Vec<Vec<Vec<integer>>> = [Vec<Vec<integer>>([Vec<integer>([1, 2])])];
    let c: Vec<Vec<Vec<integer>>> = [Vec<Vec<integer>>([Vec<integer>([1, 3])])];
    print!("{} {}", a == b, a == c);
    let t: (Vec<integer>, integer) = (Vec<integer>([4]), 1); let u: (Vec<integer>, integer) = (Vec<integer>([4]), 1);
    print!("{}", t == u);
    let v: Vec<Vec<integer>> = [Vec<integer>([7]), Vec<integer>([8])]; let w: Vec<integer> = [8];
    print!("{} {}", v.contains(w), v[1] == w);
} }"#,
        &["true false", "true", "true true"],
    );
}

/// A comparison of tuples is a `Bool`, and prints as one; it printed `1`.
#[test]
fn a_tuple_comparison_prints_as_a_bool() {
    prints(
        "tb",
        r#"#[test] entity T {}
impl T { process {
    let t: (integer, integer) = (4, 1); let u: (integer, integer) = (4, 1); let a: integer = 1;
    print!("{} {} {}", t == u, t != u, a == 1 and a < 2);
    let s: (String, integer) = ("a", 1); let r: (String, integer) = ("a", 1); print!("{} {}", s == r, s != r);
    let b: Bool = t == u; print!("{}", b);
} }"#,
        &["true false true", "true false", "true"],
    );
}

/// A slice holds its own elements, in the order written.
#[test]
fn a_fixed_array_of_them_is_sliced() {
    prints(
        "sl",
        r#"#[test] entity T {}
impl T { process {
    let a: [String; 3] = ["x", "yy", "zzz"];
    let s: [String; 2] = a[1..2];
    print!("{} {}", s[0], s[1]);
    s[0] = "new"; print!("{} {}", s[0], a[1]);
} }"#,
        &["yy zzz", "new yy"],
    );
    prints(
        "arrs",
        r#"struct Two { pub l: [Vec<integer>; 2] }
#[test] entity T {}
impl T { process {
    let a: [Two; 2] = [Two { .l = [Vec<integer>([1]), Vec<integer>([2])] }, Two { .l = [Vec<integer>([3]), Vec<integer>([4])] }];
    let b: [Two; 2] = a; b[1].l[0][0] = 9; print!("{} {}", a[1].l[0][0], b[1].l[0][0]);
    let n: [Vec<integer>; 3] = [Vec<integer>([1]), Vec<integer>([2]), Vec<integer>([3])];
    let s: [Vec<integer>; 2] = n[1..2]; s[0][0] = 8; s[1].push(5); print!("{} {} {} {}", n[1][0], s[0][0], n[2]::length, s[1]::length);
    let r: [Vec<integer>; 2] = n[2..1]; print!("{} {}", r[0][0], r[1][0]);
    s = n[0..1]; print!("{} {}", s[0][0], s[1][0]);
} }"#,
        &["3 9", "2 8 1 2", "3 2", "1 2"],
    );
}

/// A copy of a fixed array of them is written apart from the array.
#[test]
fn a_copy_shares_nothing() {
    prints(
        "alias",
        r#"struct Two { pub l: [Vec<integer>; 2] }
#[test] entity T {}
impl T { process {
    let a: [Vec<integer>; 2] = [Vec<integer>([1, 2]), Vec<integer>([3])];
    let b: [Vec<integer>; 2] = a; b[0][0] = 9; b[1].push(4);
    print!("{} {} {} {}", a[0][0], b[0][0], a[1]::length, b[1]::length);
    let c: [Vec<integer>; 2] = [Vec<integer>([0]), Vec<integer>([0])]; c = a; c[0][1] = 8; print!("{} {}", a[0][1], c[0][1]);
    let s: Two = Two { .l = a }; let t: Two = s; t.l[0][0] = 7; print!("{} {} {}", a[0][0], s.l[0][0], t.l[0][0]);
} }"#,
        &["1 9 1 2", "2 8", "1 1 7"],
    );
}

/// A type that holds itself through a `Vec` has no finite expansion of its
/// `eq`, which was an error, and before that a comparison of the handles. It is
/// a function that calls itself, as in VHDL over access types.
#[test]
fn a_type_that_holds_itself_is_compared_by_value() {
    prints(
        "tree",
        r#"#[derive(Eq)] struct Node { pub v: integer, pub kids: Vec<Node> }
#[test] entity T {}
impl T { process {
    let leaf: Node = Node { .v = 2, .kids = [] }; let other: Node = Node { .v = 3, .kids = [] };
    let a: Node = Node { .v = 1, .kids = [leaf] }; let b: Node = Node { .v = 1, .kids = [leaf] }; let c: Node = Node { .v = 1, .kids = [other] };
    let d: Node = Node { .v = 1, .kids = [leaf, a] }; let e: Node = Node { .v = 1, .kids = [leaf, b] }; let f: Node = Node { .v = 1, .kids = [leaf, c] };
    print!("{} {} {}", a == b, a == c, a == leaf);
    print!("{} {} {}", d == e, d == f, d != a);
} }"#,
        &["true false false", "true false true"],
    );
}

/// What a C function writes through a pointer reaches the element of a
/// runtime array passed, or the part of one, and nothing else (#954).
#[test]
fn c_writes_reach_an_element() {
    prints(
        "cv",
        r#"use std::ffi::{c_int, c_long};
#[derive(Eq)] pub struct Timespec { pub tv_sec: c_long, pub tv_nsec: c_long }
pub struct Holder { pub id: integer, pub ts: Timespec, pub two: [Timespec; 2] }
extern "C" { fn clock_gettime(clk_id: c_int, tp: Timespec) -> c_int; }
#[test] entity T {}
impl T {
    process {
        let z: Timespec = Timespec { .tv_sec = -1, .tv_nsec = -1 };
        let v: Vec<Timespec> = [z, z, z]; let w: Vec<Timespec> = v;
        let rc: c_int = clock_gettime(0, v[0]); let i: integer = 2; rc = clock_gettime(0, v[i]);
        print!("{} {} {} {}", v[0].tv_sec > 1000000, v[1].tv_sec, v[2].tv_sec > 1000000, w[0].tv_sec);
        let h: Vec<Holder> = [Holder { .id = 7, .ts = z, .two = [z, z] }, Holder { .id = 8, .ts = z, .two = [z, z] }];
        rc = clock_gettime(0, h[1].ts); i = 1; rc = clock_gettime(0, h[0].two[i]);
        print!("{} {} {} {}", h[0].ts.tv_sec, h[1].ts.tv_sec > 1000000, h[0].id, h[1].id);
        print!("{} {} {}", h[0].two[0].tv_sec, h[0].two[1].tv_sec > 1000000, h[1].two[1].tv_sec);
        let n: Vec<Vec<Timespec>> = [Vec<Timespec>([z, z]), Vec<Timespec>([z])];
        rc = clock_gettime(0, n[0][1]); print!("{} {} {}", n[0][0].tv_sec, n[0][1].tv_sec > 1000000, n[1][0].tv_sec);
        let fx: [Vec<Timespec>; 2] = [Vec<Timespec>([z]), Vec<Timespec>([z])];
        rc = clock_gettime(0, fx[1][0]); print!("{} {}", fx[0][0].tv_sec, fx[1][0].tv_sec > 1000000);
        clock_gettime(0, v[1]); print!("{}", v[1].tv_sec > 1000000);
    }
}"#,
        &[
            "true -1 true -1",
            "-1 true 7 8",
            "-1 true -1",
            "-1 true -1",
            "-1 true",
            "true",
        ],
    );
}
