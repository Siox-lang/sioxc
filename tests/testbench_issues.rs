//! Testbench programs the checker passed and the native test then refused
//! ("direct Process IR lowering is incomplete"), and trait impls the
//! checker accepted for targets that cannot hold one. Each is named after
//! its GitHub issue.

use std::process::Command;

fn compile(name: &str, source: &str, run: bool) -> String {
    let dir = std::env::temp_dir().join(format!("siox_testbench_issues_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source.replace("$DIR", &dir.display().to_string())).unwrap();
    std::fs::write(dir.join("text.txt"), "wörld").unwrap();
    let binary = dir.join(name);
    let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
    command.args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")]);
    if run {
        command.arg("--test").arg("-o").arg(&binary);
    } else {
        command.args(["--emit", "metadata"]);
    }
    let output = command.arg(&file).output().unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    if run && output.status.success() {
        let ran = Command::new(&binary).output().unwrap();
        text += &String::from_utf8_lossy(&ran.stdout);
        text += &String::from_utf8_lossy(&ran.stderr);
    }
    text
}

#[test]
fn issues_155_158_159_testbench_values_lower() {
    let out = compile(
        "values",
        r#"module m;
trait Scale { fn scale(k: integer) -> integer; }
struct S { pub v: integer }
impl Scale for S { fn scale(k: integer) -> integer { return self.v * k; } }
#[test] entity T {}
impl T {
    process {
        let t: (integer,) = (42,);
        let arr: [integer; 4] = [10, 20, 30, 40];
        let sub: [integer; 2] = arr[1..2];
        let s: S = { .v = 7 };
        print!("|{} {} {} {}", t.0, sub[0], sub[1], Scale::scale(s, 3));
    }
}
"#,
        true,
    );
    // #155 a 1-tuple, #158 a slice of `[integer; 4]`, #159 `Trait::method(s)`.
    assert!(out.contains("|42 20 30 21"), "{out}");
}

#[test]
fn issue_160_strings_slice() {
    let out = compile(
        "strings",
        r#"module m;
#[test] entity T {}
impl T {
    process {
        let s: [Char] = "héllo";
        let r: String = read<String>("$DIR/text.txt");
        let c: String = r[1..3];
        print!("|{} {} {} {}", s[1..3], s[2..], s[3..1], s[..1]);
        print!("|{} {} {} {} {}", c, c::length, r[2..], r[3..1], r[..1]);
        print!("|{}", r[1..9]);
    }
}
"#,
        true,
    );
    // A fixed `[Char; 5]` and a runtime string read from a file; a
    // descending range reverses, as a fixed array's slice does.
    assert!(out.contains("|éll llo llé hé"), "{out}");
    assert!(out.contains("|örl 3 rld lrö wö"), "{out}");
    assert!(
        out.contains("slice 1..9 is outside declared range 0..4"),
        "{out}"
    );
}

#[test]
fn issues_150_162_structural_trait_targets_are_rejected_at_the_impl() {
    for (name, target) in [("tuple", "(integer, integer)"), ("array", "[integer; 2]")] {
        let out = compile(
            name,
            &format!(
                "module m;\nuse std::ops::Add;\n\
                 impl Add<{target}, {target}> for {target} {{ fn add(rhs: {target}) -> {target} {{ return self; }} }}\n"
            ),
            false,
        );
        assert!(
            out.contains(&format!("a trait cannot be implemented for `{target}`"))
                && out.contains("wrap the value in a struct"),
            "{target}: {out}"
        );
    }
}

/// A testbench variable of `integer<0..2>` keeps 2 in its two bits. As an
/// index it was compared with labels built in those two bits as signed
/// numbers, where 2 is -2, so `vs[i]` with `i == 2` failed "index 2 is
/// outside declared range 0..2"; the checked index, typed `integer`, read as
/// -2 too, and `vs[i] = 6` on an array in one signal wrote `vs[1]`. Each got
/// by only while no other integer variable had another width, whose layout
/// then stood in for the type's. Printed, the variable showed -2.
#[test]
fn ranged_integer_variables_index_and_print_as_their_values() {
    let out = compile(
        "ranged_index",
        r#"module m;
use std::bits::unsigned;
#[test] entity T {}
impl T {
    let i: integer<0..2> = 0;
    let k: integer<0..3> = 0;
    let n: integer<-2..1> = 0;
    process {
        let vs: [unsigned<4>; 3] = [1, 2, 3];
        let xs: [integer; 3] = [1, 2, 3];
        let ws: [integer; -2..1] = [10, 11, 12, 13];
        i = 2; k = 3; n = -2;
        await 1ns;
        vs[i] = 6; xs[i] = 6; ws[n] = 20;
        print!("|a {} {} {} {} {} {}", i, k, n, vs[i], xs[i], ws[n]);
        let j: integer<0..2> = 2;
        vs[j] = 7; xs[j] = 7;
        print!("|b {} {} {} {} {} {}", vs[0], vs[1], vs[2], xs[0], xs[1], xs[2]);
        n = 1;
        await 1ns;
        ws[n] = 21;
        print!("|c {} {} {} {}", ws[-2], ws[-1], ws[0], ws[1]);
    }
}
"#,
        true,
    );
    assert!(out.contains("|a 2 3 -2 6 6 20"), "{out}");
    assert!(out.contains("|b 1 2 7 1 2 7"), "{out}");
    assert!(out.contains("|c 20 11 12 21"), "{out}");
    assert!(!out.contains("outside declared range"), "{out}");
}

/// An element of a testbench array of ranged integers is read in the array's
/// frame, 2 bits for `integer<0..3>`, and widens by its own range: as the 64
/// bits of its type it contradicted its layout, and the test did not build.
#[test]
fn ranged_integer_array_elements_read_in_their_frame() {
    let out = compile(
        "ranged_elements",
        r#"module m;
#[test] entity T {}
impl T {
    let u: [integer<0..3>; 2] = [3, 2];
    let s: [integer<-4..3>; 2] = [-3, 3];
    process {
        await 1ns;
        print!("|a {} {} {} {}", u[0], u[1], s[0], s[1]);
        let k: integer<0..1> = 1;
        let a: integer = u[k];
        let b: integer = s[0];
        let c: integer<0..3> = u[0];
        print!("|b {} {} {} {} {}", a, b, c, u[k] + 1, s[k - 1] - 1);
        u[k] = 1;
        for i in 0..1 { print!("|c {} {}", u[i], s[i]); }
    }
}
"#,
        true,
    );
    assert!(out.contains("|a 3 2 -3 3"), "{out}");
    assert!(out.contains("|b 2 -3 3 3 -4"), "{out}");
    assert!(out.contains("|c 3 -3"), "{out}");
    assert!(out.contains("|c 1 3"), "{out}");
}

/// A storage keeps a ranged integer in its range's bits and a local in a
/// word, so an array of them is laid out differently in each. Copied whole
/// as bits, `let v: [integer<0..3>; 2] = u` read 11 and 0, and `u = v`
/// kept only the first word. Copies and comparisons between the two convert
/// element by element, in both directions and through fields, nested arrays
/// and ports; an enum or struct element is the same in both.
#[test]
fn ranged_integer_arrays_copy_between_frames() {
    let out = compile(
        "ranged_copies",
        r#"module m;
enum Mode { Idle, Run, Halt }
struct S { pub a: integer<0..3>, pub m: Mode }
struct SA { pub xs: [integer<0..3>; 2], pub k: integer<-2..1> }
entity D { p: [integer<-2..1>; 3] in, q: [integer<-2..1>; 3] out }
impl D { q = p; }
#[test] entity T {}
impl T {
    let u: [integer<0..3>; 2] = [3, 2];
    let n: [integer<-2..1>; 3] = [-2, 1, -1];
    let e: [Mode; 2] = [Mode::Halt, Mode::Run];
    let st: [S; 2] = [{ .a = 3, .m = Mode::Halt }, { .a = 1, .m = Mode::Run }];
    let mm: [[integer<0..3>; 2]; 2] = [[3, 2], [1, 0]];
    let sa: SA = { .xs = [3, 1], .k = -1 };
    let q: [integer<-2..1>; 3];
    let d: D = { .p = n, .q = q };
    process {
        await 1ns;
        let v: [integer<0..3>; 2] = u;
        let w: [integer<-2..1>; 3] = n;
        let le: [Mode; 2] = e;
        let ls: [S; 2] = st;
        print!("|a {} {} {} {} {} {} {} {} {}/{}", v[0], v[1], w[0], w[1], w[2], le[0], le[1], ls[0].a, ls[1].a, ls[1].m);
        print!("|b {} {} {} {}", v == u, u == v, w != n, u != [0, 0]);
        v = [1, 2]; w = [1, -1, 0];
        u = v; n = w;
        // `n` drives the design, so it is a signal: as in VHDL its write is
        // seen a delta cycle later.
        await 0fs;
        v = [0, 0]; w = [0, 0, 0];
        v = u; w = n;
        print!("|c {} {} {} {} {} {} {} {} {} {}", u[0], u[1], n[0], n[1], n[2], v[0], v[1], w[0], w[1], w[2]);
        let row: [integer<0..3>; 2] = mm[1];
        mm[0] = row;
        let xs: [integer<0..3>; 2] = sa.xs;
        xs[1] = 2;
        sa.xs = xs;
        print!("|d {} {} {} {} {} {}", row[0], row[1], mm[0][0], mm[0][1], sa.xs[0], sa.xs[1]);
        await 1ns;
        let lq: [integer<-2..1>; 3] = q;
        print!("|e {} {} {}", lq[0], lq[1], lq[2]);
    }
}
"#,
        true,
    );
    assert!(out.contains("|a 3 2 -2 1 -1 Halt Run 3 1/Run"), "{out}");
    assert!(out.contains("|b true true false true"), "{out}");
    assert!(out.contains("|c 1 2 1 -1 0 1 2 1 -1 0"), "{out}");
    assert!(out.contains("|d 1 0 1 0 3 2"), "{out}");
    assert!(out.contains("|e 1 -1 0"), "{out}");
}

/// A hardware element of an array of ranged integers (`o = s[k]`) is a ranged
/// integer as the target is: its type's 64 bits are no width to match, as a
/// whole integer signal's are not. It reported a width mismatch, in a process
/// too, and through fields and nested arrays.
#[test]
fn hardware_ranged_integer_elements_assign_to_ranged_integers() {
    let out = compile(
        "ranged_hardware_elements",
        r#"module m;
struct Q { pub v: integer<0..3>, pub xs: [integer<-2..1>; 2] }
entity H {
    k: integer<0..1> in, o: integer<0..3> out, p: integer<0..3> out, n: integer<-2..1> out,
    f: integer<0..3> out, x: integer<-2..1> out
}
impl H {
    let s: [integer<0..3>; 2] = [3, 2];
    let mm: [[integer<0..3>; 2]; 2] = [[1, 2], [3, 0]];
    let qs: [Q; 2] = [Q { .v = 1, .xs = [-2, 1] }, Q { .v = 2, .xs = [0, -1] }];
    let q: Q = Q { .v = 3, .xs = [-1, 0] };
    process {
        o = s[k];
        n = q.xs[k];
    }
    p = mm[k][1];
    f = qs[k].v;
    x = qs[k].xs[1];
}
#[test] entity T {}
impl T {
    let k: integer<0..1> = 0;
    let o: integer<0..3>; let p: integer<0..3>; let n: integer<-2..1>;
    let f: integer<0..3>; let x: integer<-2..1>;
    let h: H = { .k = k, .o = o, .p = p, .n = n, .f = f, .x = x };
    process {
        await 1ns;
        print!("|a {} {} {} {} {}", o, p, n, f, x);
        k = 1;
        await 1ns;
        print!("|b {} {} {} {} {}", o, p, n, f, x);
    }
}
"#,
        true,
    );
    assert!(out.contains("|a 3 2 -1 1 1"), "{out}");
    assert!(out.contains("|b 2 0 0 2 -1"), "{out}");
}

/// An array compared with an array literal (`v == [3, 2]`): the literal takes
/// the shape and frame of what it is compared with, element by element. In a
/// testbench it stopped as incomplete lowering, of a local or a storage, and
/// in hardware an array of integers had no value to compare.
#[test]
fn arrays_compare_with_array_literals() {
    let out = compile(
        "array_literal_equality",
        r#"module m;
use std::bits::unsigned;
enum Mode { Idle, Run, Halt }
struct S { pub a: integer<0..3>, pub m: Mode }
struct P { pub a: unsigned<2>, pub b: Logic }
entity H { k: integer<0..3> in, a: Bool out, b: Bool out, c: Bool out, d: Bool out }
impl H {
    let s: [integer<0..3>; 2] = [3, 2];
    let w: [unsigned<2>; 2] = [1, 2];
    let ps: [P; 2] = [P { .a = 1, .b = 'X' }, P { .a = "Z1", .b = '0' }];
    a = s == [3, 2];
    b = w != [1, k];
    d = ps == [P { .a = 1, .b = 'X' }, P { .a = "Z1", .b = '0' }];
    process {
        c = [k, 2] == s;
    }
}
#[test] entity T {}
impl T {
    let k: integer<0..3> = 3;
    let a: Bool; let b: Bool; let c: Bool; let d: Bool;
    let h: H = { .k = k, .a = a, .b = b, .c = c, .d = d };
    let u: [integer<0..3>; 2] = [3, 2];
    let n: [integer<-2..1>; 3] = [-2, 1, -1];
    let st: [S; 2] = [{ .a = 3, .m = Mode::Halt }, { .a = 1, .m = Mode::Run }];
    let x: [unsigned<2>; 2] = ["X1", 2];
    process {
        await 1ns;
        let v: [integer<0..3>; 2] = [3, 2];
        print!("|a {} {} {} {} {} {} {}", v == [3, 2], u == [3, 2], [3, 1] != u, a, b, c, d);
        print!("|b {} {} {} {}", n == [-2, 1, -1], n != [-2, 1, 0],
            st == [S { .a = 3, .m = Mode::Halt }, S { .a = 1, .m = Mode::Run }], x == ["X1", 2]);
        k = 2;
        await 1ns;
        print!("|c {} {} {} {} {}", v == [k, 2], u == [k + 1, 2], a, b, c);
    }
}
"#,
        true,
    );
    assert!(
        out.contains("|a true true true true true true true"),
        "{out}"
    );
    assert!(out.contains("|b true true true true"), "{out}");
    assert!(out.contains("|c false true true false false"), "{out}");
}
