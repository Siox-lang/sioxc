//! A port connection that is not a whole signal is an assignment, simulated
//! as a process like every other.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable: its diagnostics when it fails, else
/// what the run printed.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_connections_{}", std::process::id()));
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

/// Calls with loops, literals of structs and arrays, a slice an output
/// drives, in an entity and in a test.
#[test]
fn connections_compute_and_select() {
    let out = run(
        "wire",
        r#"module wire;
use std::logic::Logic;
use std::logic::Bit;
use std::bits::unsigned;
struct P { pub a: unsigned<8>, pub b: Bit }
fn twist(x: unsigned<8>) -> unsigned<8> { let r: unsigned<8> = x; for i in 0..6 { r = (r + x) xor 3; } return r; }
entity Sub { a: unsigned<8> in, p: P in, v: [unsigned<4>; 2] in, y: unsigned<8> out, z: unsigned<4> out }
impl Sub { y = a + p.a; z = v[0] + v[1]; }
entity Top { x: unsigned<8> in, k: unsigned<2> in, o: unsigned<8> out, w: unsigned<8> out }
impl Top {
    let s: Sub = { .a = twist(x) + 1, .p = { .a = x, .b = '1' }, .v = [x[3..0], 3], .y = o, .z = w[7..4] };
    w[3..0] = x[7..4];
}
#[test] entity T {}
impl T {
    let x: unsigned<8> = 5; let k: unsigned<2>; let o: unsigned<8>; let w: unsigned<8>;
    let t: Top = { .x = x, .k = k, .o = o, .w = w };
    let c: Sub = { .a = 9, .p = { .a = 1, .b = '0' }, .v = [2, 3] };
    process { await 1ns; print!("{} {}", o, w); x = 77; await 1ns; print!("{} {}", o, w); }
}
"#,
    );
    assert!(out.contains("39 128\n175 4"), "{out}");
}

/// An array of arrays has its type from the port, which no expression names.
#[test]
fn nested_array_literals_connect() {
    let out = run(
        "nested",
        r#"module v;
use std::bits::unsigned;
entity Grid { m: [[unsigned<8>; 2]; 3] in, c: unsigned<8> out }
impl Grid { c = m[2][1]; }
entity Top { c: unsigned<8> out, d: unsigned<8> out }
impl Top {
    let g: Grid = { .m = [[1, 2], [3, 4], [5, 6]], .c = c };
    let k: [[unsigned<8>; 2]; 3];
    k = [[1, 2], [3, 4], [5, 6]];
    d = k[2][1];
}
#[test] entity T {}
impl T { let c: unsigned<8>; let d: unsigned<8>; let t: Top = { .c = c, .d = d }; process { await 1ns; print!("{} {}", c, d); } }
"#,
    );
    assert!(out.contains("6 6"), "{out}");
}

/// A struct of one array shares its signal with that field.
#[test]
fn a_struct_of_one_array_connects() {
    let out = run(
        "single",
        r#"module t;
use std::bits::unsigned;
struct Bundle { pub arr: [unsigned<8>; 2] }
entity TopBundle { b_in: Bundle in, out_val: unsigned<8> out }
impl TopBundle { out_val = b_in.arr[1]; }
entity Up { o: unsigned<8> out }
impl Up { let b: Bundle; b = Bundle { .arr = [1, 2] }; o = b.arr[1]; }
#[test] entity TestTop {}
impl TestTop {
    let u: Up = {};
    let d: TopBundle = { .b_in = Bundle { .arr = [11, 22] } };
    process { await 1ns; print!("{} {}\n", u.o, d.out_val); }
}
"#,
    );
    assert!(out.contains("2 22"), "{out}");
}

/// The fields of a view go both ways, to an element of an array of structs,
/// a struct, or a literal.
#[test]
fn views_connect_field_by_field() {
    let out = run(
        "view",
        r#"module vw;
use std::bits::unsigned;
struct Link { pub req: unsigned<8>, pub ack: unsigned<8> }
view Up for Link { req out, ack in }
view Down for Link { req in, ack out }
entity Src { bus: Link Up, got: unsigned<8> out }
impl Src { bus.req = 5; got = bus.ack; }
entity Dst { bus: Link Down, seen: unsigned<8> out }
impl Dst { bus.ack = bus.req + 1; seen = bus.req; }
entity Top { a: unsigned<8> out, b: unsigned<8> out, c: unsigned<8> out, d: unsigned<8> out }
impl Top {
    let l: [Link; 2];
    let one: Link;
    let s: Src = { .bus = l[1], .got = a };
    let t: Dst = { .bus = l[1], .seen = b };
    let u: Src = { .bus = one, .got = c };
    let v: Dst = { .bus = one, .seen = d };
}
entity In { f: unsigned<8> out }
impl In { let w: Src = { .bus = Link { .req = 1, .ack = 8 }, .got = f }; }
#[test] entity T {}
impl T { let a: unsigned<8>; let b: unsigned<8>; let c: unsigned<8>; let d: unsigned<8>;
    let e: unsigned<8>; let f: unsigned<8>;
    let w: Src = { .bus = Link { .req = 1, .ack = 9 }, .got = e };
    let x: In = { .f = f };
    let t: Top = { .a = a, .b = b, .c = c, .d = d };
    process { await 1ns; print!("{} {} {} {} {} {}", a, b, c, d, e, f); } }
"#,
    );
    assert!(out.contains("6 5 6 5 9 8"), "{out}");
}

/// An output drives a field of one element of an array while statements write
/// the others: it was lost, and the field read as zero.
#[test]
fn an_output_drives_part_of_an_element_beside_other_writers() {
    let out = run(
        "part",
        r#"module part;
use std::logic::{Bit, Logic};
use std::bits::unsigned;
struct R { pub v: unsigned<4>, pub e: Logic }
entity Leaf { a: unsigned<4> in, y: unsigned<4> out }
impl Leaf { y = a + 1; }
entity Top { x: unsigned<4> in, f: unsigned<4> out, g: unsigned<4> out, h: unsigned<8> out }
impl Top {
    let r: [R; 3];
    r[0].v = x;
    r[1].e = '1';
    let leaf: Leaf = { .a = x, .y = r[1].v };
    f = r[1].v;
    g = r[0].v;
    h[3..0] = x;
    h[7..4] = x + 1;
}
#[test]
entity T {}
impl T {
    let x: unsigned<4> = 3;
    let f: unsigned<4>;
    let g: unsigned<4>;
    let h: unsigned<8>;
    let top: Top = { .x = x, .f = f, .g = g, .h = h };
    process {
        await 1ns;
        print!("{} {} {}\n", f, g, h);
        x = 5;
        await 1ns;
        print!("{} {} {}\n", f, g, h);
    }
}
"#,
    );
    assert!(out.contains("4 3 67") && out.contains("6 5 101"), "{out}");
}

/// A literal of another length than the port's is reported, in an entity and
/// in a test.
#[test]
fn literals_of_another_length_are_reported() {
    let source = |entity: &str, test: &str| {
        format!(
            "module m;
use std::bits::unsigned;
entity Arr {{ v: [unsigned<8>; 3] in, b: unsigned<4> in }}
impl Arr {{ }}
entity Nest {{ m: [[unsigned<8>; 2]; 2] in }}
impl Nest {{ }}
entity Top {{ }}
impl Top {{ {entity} }}
#[test] entity T {{ }}
impl T {{ let t: Top = {{}}; {test} process {{ await 1ns; }} }}"
        )
    };
    for (at, connection, message) in [
        (
            "short",
            "Arr = { .v = [1, 2], .b = 0 }",
            "`[1, 2]` has 2 element(s)",
        ),
        (
            "long",
            "Arr = { .v = [1, 2, 3, 4], .b = 0 }",
            "`[1, 2, 3, 4]` has 4 element(s)",
        ),
        (
            "text",
            "Arr = { .v = [1, 2, 3], .b = \"101\" }",
            "`\"101\"` has 3 element(s)",
        ),
        (
            "inner",
            "Nest = { .m = [[1, 2], [3]] }",
            "`[3]` has 1 element(s)",
        ),
    ] {
        let instance = format!("let s: {connection};");
        for (place, source) in [
            ("entity", source(&instance, "")),
            ("test", source("", &instance)),
        ] {
            let out = run(&format!("{at}_{place}"), &source);
            assert!(out.contains("E-P003") && out.contains(message), "{out}");
        }
    }
}

/// The elements of a ranged array written whole have no sign the range does
/// not give them: `3` of `integer<0..3>` is not `-1`. One outside is reported.
#[test]
fn ranged_elements_are_checked_as_their_own_numbers() {
    let source = |low: i32, a: i32, b: i32| {
        format!(
            "module ranged;
entity E {{ n: integer in, f: [integer<{low}..3>; 2] out }}
impl E {{ let v: [integer<{low}..3>; 2]; v[0] = n; v[1] = {b}; f = v; }}
#[test] entity T {{}}
impl T {{ let n: integer = {a}; let f: [integer<{low}..3>; 2]; let t: E = {{ .n = n, .f = f }}; process {{ await 1ns; print!(\"{{}} {{}}\", f[0], f[1]); }} }}
"
        )
    };
    let out = run("unsigned", &source(0, 3, 2));
    assert!(out.contains("3 2"), "{out}");
    let out = run("signed", &source(-4, -4, 3));
    assert!(out.contains("-4 3"), "{out}");
    let out = run("outside", &source(0, 5, 2));
    assert!(out.contains("left its range 0..3 (it was 5)"), "{out}");
}

/// Literals with values of the run, nested and of a struct, on an instance of
/// a test (#972).
#[test]
fn literals_of_running_values_connect_in_a_test() {
    let out = run(
        "literals",
        r#"module literals;
pub struct Pt { pub x: integer, pub y: integer }
entity Dut { m: [[integer; 2]; 2] in, p: Pt in, sum_m: integer out, sum_p: integer out }
impl Dut { sum_m = m[0][0] + m[0][1] + m[1][0] + m[1][1]; sum_p = p.x + p.y; }
#[test] entity Tb {}
impl Tb {
    let x: integer = 10; let sum_m: integer; let sum_p: integer;
    let dut: Dut = Dut { .m = [[x, 20], [30, x + 5]], .p = Pt { .x = x + 1, .y = x + 2 }, .sum_m = sum_m, .sum_p = sum_p };
    process { await 1ns; print!("{} {}", sum_m, sum_p); x = 11; await 1ns; print!("{} {}", sum_m, sum_p); }
}
"#,
    );
    assert!(out.contains("75 23\n77 25"), "{out}");
}

/// A connection in a test is concurrent, as in VHDL: it follows what the test
/// changes, through another instance too, and each part of a storage an output
/// is connected to is its own.
#[test]
fn a_test_connection_follows_the_test() {
    let out = run(
        "follow",
        r#"module follow;
use std::bits::unsigned;
entity Add { a: unsigned<8> in, y: unsigned<8> out }
impl Add { y = a + 1; }
entity Low { a: unsigned<4> in, y: unsigned<4> out }
impl Low { y = a; }
#[test] entity T {}
impl T {
    let x: unsigned<8> = 0x15; let i: integer = 0; let v: [unsigned<8>; 2] = [40, 50];
    let y: unsigned<8>; let z: unsigned<8>; let w: unsigned<8>; let p: unsigned<8>;
    let first: Add = { .a = x + 1, .y = y };
    let second: Add = { .a = y + 1, .y = z };
    let high: Low = { .a = x[7..4], .y = w[3..0] };
    let low: Low = { .a = x[3..0], .y = w[7..4] };
    let picked: Add = { .a = v[i], .y = p };
    process {
        await 1ns; print!("{} {} {} {}", y, z, w, p);
        x = 0x2A; i = 1;
        await 1ns; print!("{} {} {} {}", y, z, w, p);
        v[1] = 60;
        await 1ns; print!("{} {} {} {}", y, z, w, p);
    }
}
"#,
    );
    assert!(
        out.contains("23 25 81 41\n44 46 162 51\n44 46 162 61"),
        "{out}"
    );
}

/// The slots a test's loop builds, each connection with its own label.
#[test]
fn a_test_wires_an_array_of_instances() {
    let out = run(
        "slots",
        r#"module slots;
entity Add { a: integer in, y: integer out }
impl Add { y = a + 1; }
#[test] entity T {}
impl T {
    let x: integer = 5; let y: [integer; 3];
    let stage: [Add; 3];
    for k in 0..2 { stage[k] = Add { .a = x * k, .y = y[k] }; }
    process {
        await 1ns; print!("{} {} {}", y[0], y[1], y[2]);
        x = 7;
        await 1ns; print!("{} {} {}", y[0], y[1], y[2]);
    }
}
"#,
    );
    assert!(out.contains("1 6 11\n1 8 15"), "{out}");
}

/// An array literal on a newtype port of a slot (#958).
#[test]
fn a_test_wires_newtype_ports_of_instance_arrays() {
    let out = run(
        "newtype_slots",
        r#"module newtype_slots;
use std::linalg::Vector;
entity Sub { a: Vector<integer, 3> in, y: integer out }
impl Sub { y = a[0] + a[1] + a[2]; }
#[test] entity T {}
impl T {
    let ys: [integer; 2]; let zs: [integer; 2]; let x: integer = 5;
    let subs: [Sub; 2]; let fixed: [Sub; 2];
    for k in 0..1 {
        subs[k] = Sub { .a = [10, 20, x + k], .y = ys[k] };
        fixed[k] = Sub { .a = [10, 20, 30], .y = zs[k] };
    }
    process {
        await 1ns; print!("{} {} {} {}", ys[0], ys[1], zs[0], zs[1]);
        x = 30; await 1ns; print!("{} {}", ys[0], ys[1]);
    }
}
"#,
    );
    assert!(out.contains("35 36 60 60\n60 61\n"), "{out}");
}

/// A signal of a labelled block of a test is connected as one outside it: the
/// ports were left alone, and read 0.
#[test]
fn signals_of_a_labelled_block_connect_in_a_test() {
    let out = run(
        "block",
        r#"module v;
struct P { pub a: integer, pub b: integer }
entity Sub { a: integer in, p: P in, v: [integer; 2] in, y: integer out } impl Sub { y = a + p.b + v[1]; }
#[test] entity T {}
impl T {
    outer: {
        b: {
            let s: integer = 1; let q: P; let v: [integer; 3]; let r: P;
            let c: Sub = { .a = s, .p = q, .v = v[1..2], .y = r.b };
            q.b = 20; v[2] = 300;
            process { await 1ns; print!("> {}", r.b); s = 2; await 1ns; print!("> {}", r.b); }
        }
    }
}
"#,
    );
    assert!(out.contains("> 321\n> 322"), "{out}");
}
