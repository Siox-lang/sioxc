//! A slice keeps the labels of what it is taken from; only a place with a
//! range of its own gives new ones. What VHDL has too is in
//! `tests/mirror/array_slice_labels`; here are generic sizes, parameters that
//! are written, constants, and the runtime arrays.

use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_labels_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (file, binary) = (dir.join("t.siox"), dir.join("t.bin"));
    std::fs::write(&file, source).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["-A", "warnings", "--test"])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&build.stderr).into_owned();
    assert!(build.status.success(), "{name}: {said}");
    let ran = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    String::from_utf8_lossy(&ran.stdout).into_owned()
}

fn prints(name: &str, source: &str, expected: &[&str]) {
    let output = run(name, source);
    let lines: Vec<_> = output
        .lines()
        .filter_map(|line| line.strip_prefix('|'))
        .collect();
    assert_eq!(lines, expected, "{name}: {output}");
}

#[test]
fn a_parameter_counts_as_it_declares() {
    prints(
        "parameters",
        r#"module m;
use std::bits::unsigned;
use std::logic::Bit;
fn three(x: [integer; 3]) -> integer { print!("|{} {}", x::left, x::right); return x[0]; }
fn down(x: [integer; 7..5]) -> integer { return x[7]; }
fn bits(x: [Bit; 5..7]) -> Bit { return x[7]; }
fn sized<N: integer>(x: [integer; N], i: integer) -> integer { return x[i] * 100 + N; }
fn width<W: integer>(x: unsigned<W>) -> integer { return integer(x[W - 1..W - 2]); }
fn sum(x: [integer]) -> integer {
    let t: integer = 0;
    for i in x::low..x::high { t = t + x[i] * i; }
    return t;
}
fn part(v: [integer; 0..7]) -> [integer; 3] { return v[4..6]; }
#[test] entity T {}
impl T {
    let w: [integer; 5..7] = [5, 6, 7];
    process {
        let v: [integer; 0..7] = [0, 1, 2, 3, 4, 5, 6, 7];
        let b: [Bit; 0..7] = "00001000"; let u: unsigned<7..0> = 0b0101_1010;
        let i: integer = 0; let k: integer = 1;
        print!("|{} {}", three(v[4..6]), three(w));
        print!("|{} {} {}", down(v[4..6]), down(w), bits(b[2..4]));
        print!("|{} {} {}", sized(v[4..6], i), sized(w, i), width(u[7..4]));
        print!("|{} {} {} {}", sum(v[1..3]), sum(v[3..1]), sum(v), sum(w));
        print!("|{} {}", sum(v[k..k + 2]), sum(v[k + 1..k + 2][k + 1..k + 2]));
        print!("|{} {}", part(v)[0], part(v)::left);
    }
}
"#,
        &[
            "0 2",
            "0 2",
            "4 5",
            "4 5 '1'",
            "403 503 1",
            "14 14 140 110",
            "14 13",
            "4 0",
        ],
    );
}

#[test]
fn a_written_parameter_is_the_slice() {
    prints(
        "written",
        r#"module m;
use std::bits::unsigned;
use std::logic::Bit;
fn put(x: [integer; 0..2], i: integer, n: integer) { x[i] = n; }
fn put_bit(x: [Bit; 2..0], i: integer) { x[i] = '1'; }
fn put_open(x: [integer], i: integer, n: integer) { x[i] = n; }
fn put_vector(x: unsigned, i: integer) { x[i] = '1'; }
fn swap<T>(a: T, b: T) { let t: T = a; a = b; b = t; }
#[test] entity T {}
impl T {
    process {
        let v: [integer; 0..7] = [0, 1, 2, 3, 4, 5, 6, 7]; let w: [integer; 5..7] = [5, 6, 7];
        let b: [Bit; 0..7] = "00001000"; let u: unsigned<7..0> = 0xF0; let i: integer = 2;
        put_open(v[1..3], i, 90); put_open(v[4..6], 5, 91); put_open(w, 6, 9);
        print!("|{} {}", v, w);
        put(v[4..6], i, 92); put(w, 0, 8); print!("|{} {}", v, w);
        put_vector(u[3..0], i); put_bit(b[0..2], i); print!("|{} {}", integer(u), b);
        swap(v[0..1], v[6..7]); print!("|{}", v);
    }
}
"#,
        &[
            "[0, 1, 90, 3, 4, 91, 6, 7] [5, 9, 7]",
            "[0, 1, 90, 3, 4, 91, 92, 7] [8, 9, 7]",
            "244 10001000",
            "[92, 7, 90, 3, 4, 91, 0, 1]",
        ],
    );
}

#[test]
fn generic_bounds_and_constants_name_the_same_elements() {
    prints(
        "generic",
        r#"module m;
const T: [integer; 0..4] = [10, 11, 12, 13, 14];
const D: [integer; 4..0] = [24, 23, 22, 21, 20];
const A: integer = T[1..3][2] + D[3..1][3];
struct P<N: integer> { pub d: [integer; 0..N] }
impl<N: integer> P<N> {
    pub fn at(i: integer) -> integer { return self.d[1..N][i]; }
    pub fn put(i: integer) { self.d[1..N][i] = 7; }
    pub fn end() -> integer { return self.d[1..N][N]; }
}
entity G<N: integer> { v: [integer; 0..N] in, i: integer in, a: integer out, w: [integer; 0..N] out }
impl<N: integer> G<N> { a = v[1..N][N]; process { w[1..N][i] = v[N - 1..N][N]; } }
#[test] entity X {}
impl X {
    let v: [integer; 0..3] = [1, 2, 3, 4]; let z: [integer; 0..5] = [1, 2, 3, 4, 5, 6];
    let i: integer = 2; let a: integer; let b: integer;
    let w: [integer; 0..3]; let y: [integer; 0..5];
    let g: G<3> = { .v = v, .i = i, .a = a, .w = w };
    let h: G<5> = { .v = z, .i = i, .a = b, .w = y };
    process {
        let p: P<3> = { .d = [1, 2, 3, 4] }; let q: P<5> = { .d = [1, 2, 3, 4, 5, 6] };
        q.put(4);
        print!("|{} {} {} {} {} {}", A, p.at(2), q.at(5), p.end(), q.end(), q.d[4]);
        await 1ns; print!("|{} {} {} {}", a, b, w[2], y[2]);
        let none: integer = 0; print!("|{}", p.at(none));
    }
}
"#,
        &["35 3 6 4 6 7", "4 6 4 6"],
    );
}

#[test]
fn an_open_variable_takes_the_labels_of_its_value() {
    prints(
        "open",
        r#"module m;
use std::bits::unsigned;
use std::vec::Vec;
#[test] entity T {}
impl T {
    let f: [integer; 0..3] = [2, 3, 9, 8]; let up: [integer] = f[1..2]; let down: [integer] = f[2..1];
    process {
        let g: [integer; 5..7] = [5, 6, 7]; let u: unsigned<7..0> = 0xA4;
        let c: [integer] = g; let w: unsigned = u[5..2];
        let rows: [[integer]] = [[10, 20], [30, 40]];
        await 1ns;
        print!("|{} {} {} {}", up::left, up[1], down::left, down[2]);
        print!("|{} {} {} {}", c::left, c[5], w::left, integer(w));
        print!("|{} {} {}", rows[0][1], rows[1]::length, rows[1][0]);
        let v: Vec<integer> = g; print!("|{} {}", v[0], v::low);
    }
}
"#,
        &["1 3 2 9", "5 5 5 9", "20 2 30", "5 0"],
    );
}

/// A part of an array with run-time bounds is a copy: a write through one was
/// lost without a word.
#[test]
fn a_write_through_a_run_time_part_is_refused() {
    for write in ["n[k..k + 2][k + 1] = 9;", "put(n[k..k + 2], k + 1);"] {
        let source = format!(
            "module m;
fn put(x: [integer], i: integer) {{ x[i] = 9; }}
#[test] entity T {{}}
impl T {{ process {{
    let n: [integer; 0..4] = [10, 11, 12, 13, 14]; let k: integer = 1; {write}
    print!(\"{{}}\", n);
}} }}
"
        );
        let file =
            std::env::temp_dir().join(format!("siox_lost_write_{}.siox", std::process::id()));
        std::fs::write(&file, source).unwrap();
        let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["--test", "--emit", "ir"])
            .arg(&file)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        let said = String::from_utf8_lossy(&build.stderr);
        assert!(
            said.contains("`n[k..k + 2]` has bounds known only at run time"),
            "{write}: {said}"
        );
    }
}

/// An omitted bound is the declared left or right, not the low or high one:
/// the same for a width as for its range, in a test, in hardware, in a
/// constant, and for a write.
#[test]
fn an_open_side_is_the_declared_left_or_right() {
    prints(
        "open_side",
        r#"module m;
use std::bits::unsigned;
const K: unsigned<8> = 0b10110010; const H: unsigned<4> = K[..4];
struct S { pub f: unsigned<8> }
entity E { v: unsigned<8> in, s: S in, u: unsigned<0..7> in, a: unsigned<4> out, b: unsigned<4> out, c: unsigned<4> out, d: unsigned<4> out }
impl E { a = v[..4]; b = v[3..]; c = s.f[..4]; d = u[..3]; }
#[test] entity T {}
impl T {
    let v: unsigned<8> = 0b10110010; let s: S = { .f = 0b10110010 }; let u: unsigned<0..7> = 0b10110010;
    let a: unsigned<4>; let b: unsigned<4>; let c: unsigned<4>; let d: unsigned<4>;
    let e: E = { .v = v, .s = s, .u = u, .a = a, .b = b, .c = c, .d = d };
    process {
        await 1ns;
        print!("|{} {} {} {} {}", a, b, c, d, H);
        print!("|{} {} {} {}", v[..4], v[3..], s.f[..4], u[..3]);
        let r: unsigned<7..0> = 0; let up: [integer; 0..3] = [1, 2, 3, 4];
        print!("|{} {}, {} {}, {} {}", v[..4]::left, v[..4]::right, r[..4]::left, r[..4]::right, v[4..]::left, v[4..]::right);
        print!("|{} {}, {} {}", u[..4]::left, u[..4]::right, up[1..]::left, up[1..]::right);
        let w: unsigned<8> = v; w[..4] = 5; print!("|{}", w);
    }
}
"#,
        &[
            "11 2 11 11 11",
            "11 2 11 11",
            "7 4, 7 4, 4 0",
            "0 4, 1 3",
            "82",
        ],
    );
}
