//! The initializer of a `let` in an entity or test is one constant of the
//! `let`'s type, evaluated at elaboration: its signals start with it.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable: its diagnostics when it fails, else
/// what the run printed.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_initial_values_{}", std::process::id()));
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

/// Numbers and vectors: ranged, newtypes over them, reals.
#[test]
fn numbers_start_with_their_value() {
    let out = run(
        "numbers",
        r#"module numbers;
use std::bits::{unsigned, signed};
#[derive(Eq)] struct Byte(unsigned<8>);
fn twice(n: integer) -> integer { let r: integer = 0; for i in 0..1 { r = r + n; } return r; }
fn pick(n: integer) -> integer { if n > 3 { return 40; } return 50; }
entity E { a: integer out, b: Byte out, c: signed<8> out, d: real out, e: integer out, f: [integer<0..3>; 2] out }
impl E {
    let va: integer<1..10> = 7; let vb: Byte = Byte(200); let vc: signed<8> = -5; let vd: real = 2.5;
    let ve: integer = twice(4) + pick(5); let vf: [integer<0..3>; 2] = [3, 2];
    a = va; b = vb; c = vc; d = vd; e = ve; f = vf;
}
#[test] entity T {}
impl T {
    let a: integer; let b: Byte; let c: signed<8>; let d: real; let e: integer; let f: [integer<0..3>; 2];
    let t: E = { .a = a, .b = b, .c = c, .d = d, .e = e, .f = f };
    process { await 1ns; print!("{} {} {} {}|{} {}|{}", a, c, e, d == 2.5, f[0], f[1], b == Byte(200)); }
}
"#,
    );
    assert!(out.contains("7 -5 48 true|3 2|true"), "{out}");
}

/// Structs: named, positional, updated from another `let`, built by a function
/// that branches, and nested in tables.
#[test]
fn structs_start_with_their_value() {
    let out = run(
        "structs",
        r#"module structs;
use std::bits::unsigned;
struct Pair { pub a: unsigned<8>, pub b: unsigned<8> }
struct Row { pub id: unsigned<4>, pub xs: [unsigned<8>; 2], pub p: Pair }
const TABLE: [Row; 2] = [
    { .id = 1, .xs = [10, 11], .p = { .a = 12, .b = 13 } },
    { .id = 2, .xs = [20, 21], .p = { .a = 22, .b = 23 } }
];
fn make(n: unsigned<8>) -> Pair { if n == 0 { return Pair { .a = 1, .b = 1 }; } return Pair { .a = n, .b = 9 }; }
entity E { o: [unsigned<8>; 8] out }
impl E {
    let named: Pair = { .b = 2, .a = 3 }; let placed: Pair = { 4, 5 };
    let updated: Pair = { ..named, .a = 6 }; let made: Pair = make(7); let rows: [Row; 2] = TABLE;
    o = [named.a, placed.b, updated.a, updated.b, made.a, made.b, rows[1].xs[0], rows[0].p.b];
}
#[test] entity T {}
impl T {
    let o: [unsigned<8>; 8]; let t: E = { .o = o };
    process { await 1ns; print!("{} {} {} {} {} {} {} {}", o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7]); }
}
"#,
    );
    assert!(out.contains("3 5 6 2 7 9 20 13"), "{out}");
}

/// Families and newtypes over arrays, by constructor or as the array itself.
/// The first element of a family's constructor has its lowest label.
#[test]
fn vectors_and_array_newtypes_start_with_their_value() {
    let out = run(
        "families",
        r#"module families;
use std::bits::unsigned;
use std::logic::Logic;
enum State { Idle, Run, Done }
#[vector] struct Fixed([State; -2..-1]);
#[vector] struct Loose([State]);
#[vector] struct Word([Logic]);
struct Two<T>([T; 2]);
impl<T> Two<T> { pub fn at(n: integer) -> T { return self.0[n]; } }
entity E { a: State out, b: State out, c: State out, d: Word<4> out, e: unsigned<8> out }
impl E {
    let f: Fixed = Fixed([State::Run, State::Done]);
    let l: Loose<3> = Loose<3>([State::Done, State::Idle, State::Run]);
    let w: Word<4> = "1XZ0"; let t: Two<unsigned<8>> = Two([30, 31]);
    a = f[-1]; b = l[0]; c = l[2]; d = w; e = t.at(1);
}
#[test] entity T {}
impl T {
    let a: State; let b: State; let c: State; let d: Word<4>; let e: unsigned<8>;
    let t: E = { .a = a, .b = b, .c = c, .d = d, .e = e };
    process {
        await 1ns;
        print!("{} {} {}|{} {}|{}", a == State::Done, b == State::Done, c == State::Run, d[2] == 'X', d[1] == 'Z', e);
    }
}
"#,
    );
    assert!(out.contains("true true true|true true|31"), "{out}");
}

/// A constant inside a literal is as constant as one alone (#974).
#[test]
fn nested_constants_start_with_their_value() {
    let out = run(
        "nested",
        r#"module nested;
use std::bits::unsigned;
pub struct Pair { pub a: unsigned<8>, pub b: unsigned<8> }
pub struct Outer { pub inner: Pair, pub tag: unsigned<8> }
const CONST_PAIR: Pair = Pair { .a = 11, .b = 22 };
const CONST_ROW: [unsigned<8>; 2] = [33, 44];
entity E { o: [unsigned<8>; 5] out }
impl E {
    let outer: Outer = Outer { .inner = CONST_PAIR, .tag = 9 };
    let ps: [Pair; 2] = [CONST_PAIR, Pair { .a = 55, .b = 66 }];
    let mat: [[unsigned<8>; 2]; 2] = [CONST_ROW, [77, 88]];
    let changed: Pair = Pair { ..CONST_PAIR, .a = 1 };
    o = [outer.inner.b, ps[0].a, mat[0][1], changed.a, changed.b];
}
#[test] entity T {}
impl T {
    let o: [unsigned<8>; 5]; let t: E = { .o = o };
    process { await 1ns; print!("{} {} {} {} {}", o[0], o[1], o[2], o[3], o[4]); }
}
"#,
    );
    assert!(out.contains("22 11 44 1 22"), "{out}");
}

/// A port inside a literal makes it no constant, wherever it is (#974).
#[test]
fn a_port_in_an_initializer_is_reported() {
    for (name, declaration) in [
        ("spread", "let v: Pair = Pair { ..in_p, .a = 1 };"),
        ("inner", "let v: Outer = Outer { .inner = in_p, .tag = 9 };"),
        (
            "element",
            "let v: [Pair; 2] = [in_p, Pair { .a = 5, .b = 6 }];",
        ),
        ("row", "let v: [[unsigned<8>; 2]; 2] = [in_row, [7, 8]];"),
    ] {
        let out = run(
            name,
            &format!(
                "module {name};
use std::bits::unsigned;
pub struct Pair {{ pub a: unsigned<8>, pub b: unsigned<8> }}
pub struct Outer {{ pub inner: Pair, pub tag: unsigned<8> }}
entity E {{ in_p: Pair in, in_row: [unsigned<8>; 2] in }}
impl E {{ {declaration} }}
#[test] entity T {{}}
impl T {{ let p: Pair; let r: [unsigned<8>; 2]; let t: E = {{ .in_p = p, .in_row = r }}; process {{ await 1ns; }} }}
"
            ),
        );
        assert!(out.contains("E-P021"), "{name}: {out}");
    }
}

/// A field a literal leaves out starts where an unset signal of its type does,
/// whatever the type: `b: unsigned<16>` was "not a constant".
#[test]
fn a_field_left_out_starts_like_an_unset_signal() {
    let fields = [
        "unsigned<16>",
        "signed<100>",
        "unsigned<11..4>",
        "[unsigned<8>; 2]",
        "ufixed<8, 4>",
        "Word<5>",
        "integer<2..5>",
        "integer<-5..-2>",
        "integer<-3..5>",
        "Inner",
        "[Inner; 2]",
        "One",
        "Option<unsigned<8>>",
        "(unsigned<4>, integer)",
    ];
    let mut source = String::from(
        "module omitted;
use std::bits::{signed, unsigned};
use std::fixed::ufixed;
#[vector] pub struct Word([Logic]);
pub struct Inner { pub p: unsigned<3>, pub q: Bool, pub r: integer<2..5> }
pub enum One { No, Yes(unsigned<8>) }
",
    );
    let mut tests = String::new();
    let mut prints = String::new();
    for (i, ty) in fields.iter().enumerate() {
        source += &format!(
            "pub struct S{i} {{ pub a: integer, pub b: {ty} }}
entity E{i} {{ o: {ty} out, u: {ty} out, a: integer out }}
impl E{i} {{ let r: S{i} = S{i} {{ .a = 3 }}; let unset: {ty}; o = r.b; u = unset; a = r.a; }}
"
        );
        tests += &format!(
            "    let o{i}: {ty}; let u{i}: {ty}; let a{i}: integer;
    let e{i}: E{i} = {{ .o = o{i}, .u = u{i}, .a = a{i} }};\n"
        );
        prints += &format!("print!(\"{i} {{}}: {{:?}} = {{:?}}\", a{i}, o{i}, u{i}); ");
    }
    source += &format!(
        "#[test] entity T {{}}\nimpl T {{\n{tests}    process {{ await 1ns; {prints} }}\n}}\n"
    );
    let out = run("omitted", &source);
    for (i, ty) in fields.iter().enumerate() {
        let start = format!("{i} 3: ");
        let line = (out.lines())
            .find_map(|line| line.strip_prefix(&start))
            .unwrap_or_else(|| panic!("{ty}: {out}"));
        let (left_out, unset) = line.split_once(" = ").unwrap();
        assert_eq!(left_out, unset, "{ty}");
    }
}

/// So does the payload of the variants an enum value is not.
#[test]
fn a_payload_enum_starts_as_the_variant_given() {
    let out = run(
        "variants",
        r#"module variants;
use std::bits::{signed, unsigned};
pub enum One { No, Yes(unsigned<8>) }
pub enum Two { A(integer), B { x: signed<9>, y: Logic } }
entity E { o: integer out }
impl E {
    let one: One = One::No;
    let two: Two = Two::A(4);
    let some: Option<unsigned<8>> = Some(5);
    let none: Option<unsigned<8>> = None;
    let n: integer; n = match one { One::Yes(v) => integer(v) + 5, One::No => 1 };
    let m: integer; m = match two { Two::A(v) => v, Two::B { x, y } => 0 };
    let k: integer; k = match some { Option::Some(v) => integer(v), Option::None => 0 };
    let l: integer; l = match none { Option::Some(v) => 0, Option::None => 7 };
    o = n * 1000 + m * 100 + k * 10 + l;
}
#[test] entity T {}
impl T { let o: integer; let e: E = { .o = o }; process { await 1ns; print!("got {}", o); } }
"#,
    );
    assert!(out.contains("got 1457"), "{out}");
}

/// A generic type's literal and constructors take the declared arguments.
#[test]
fn a_generic_value_starts_with_what_it_is_given() {
    let out = run(
        "generic",
        r#"module generic;
use std::bits::unsigned;
pub struct Pair<A> { pub a: A, pub n: integer }
impl<A> Pair<A> {
    pub static fn of(a: A) -> Pair<A> { return Pair { .a = a, .n = 2 }; }
    pub static fn unset() -> Pair<A> { return Pair { .n = 3 }; }
}
entity E { o: integer out }
impl E {
    let literal: Pair<unsigned<8>> = Pair { .a = 200, .n = 1 };
    let of: Pair<integer> = Pair::of(-5);
    let applied: Pair<integer> = Pair<integer>::of(6);
    let unset: Pair<unsigned<4>> = Pair::unset();
    o = integer(literal.a) * 1000 + (of.a + applied.a) * 100 + applied.n * 10
        + unset.n + integer(unset.a);
}
#[test] entity T {}
impl T { let o: integer; let e: E = { .o = o }; process { await 1ns; print!("got {}", o); } }
"#,
    );
    assert!(out.contains("got 200123"), "{out}");
}

/// A vector of `Logic` nobody gives a value starts at all `'U'` wherever it
/// is declared, as in VHDL.
#[test]
fn a_vector_starts_unknown_wherever_it_is_declared() {
    for (name, source, said) in [
        (
            "unset_forms",
            r#"module m;
use std::bits::*;
struct Byte(unsigned<8>);
struct P { pub a: unsigned<4>, pub b: Bit }
entity Sub { n: unsigned<4> in, io: unsigned<4> inout, o: unsigned<4> out, p: P in, x: unsigned<4> out }
impl Sub { o = n; x = p.a; }
entity Top { o: unsigned<4> out, w: unsigned<4> out, x: unsigned<4> out }
impl Top { let io: unsigned<4>; let u: Sub = { .o = o, .io = io, .x = x }; w = io; }
fn f() -> unsigned<4> { let v: unsigned<4>; return v; }
#[test] entity T {}
impl T {
    let o: unsigned<4>; let io: unsigned<4>; let x: unsigned<4>; let b: Byte; let p: P; let a: [unsigned<4>; 2]; let c: unsigned<100>;
    let u: Top = { .o = o, .w = io, .x = x };
    process {
        let v: unsigned<4>; let w: Byte;
        print!("start o {} io {} b {} p {} a {} c {}", o[0], io[0], unsigned<8>(b)[0], p.a[0], a[1][0], c[99]);
        print!("v {} w {} f {}", v[0], unsigned<8>(w)[0], f()[0]);
        await 1ns;
        print!("later o(input) {} io(inout) {} x(struct input) {}", o[0], io[0], x[0]);
    }
}
"#,
            &[
                "start o 'U' io 'U' b 'U' p 'U' a 'U' c 'U'",
                "v 'U' w 'U' f 'U'",
                "later o(input) 'U' io(inout) 'U' x(struct input) 'U'",
            ][..],
        ),
        (
            "unset_newtype",
            r#"module m;
use std::bits::*;
struct Byte(unsigned<8>);
entity E { o: Byte out, i: Byte in }
impl E { o = i; }
#[test] entity T {}
impl T { let b: Byte; let c: Byte = Byte(5); let o: Byte; let u: E = { .o = o }; process { let v: Byte; print!("{} {} {}", unsigned<8>(b)[0], unsigned<8>(v)[0], unsigned<8>(o)[0]); await 1ns; print!("{} {}", unsigned<8>(o)[0], unsigned<8>(c)); } }
"#,
            &["'U' 'U' 'U'", "'U' 5"],
        ),
        (
            "unset_elements",
            r#"module t;
use std::bits::unsigned;
struct P { pub x: unsigned<4>, pub arr: [unsigned<2>; 2] }
#[test] entity T {}
impl T {
    let all: [P; 2];
    run: process { let k: [P; 2]; await 1ns; print!("{} {}", all[1].arr[0][0], k[1].arr[1][0]); }
}
"#,
            &["'U' 'U'"],
        ),
    ] {
        let out = run(name, source);
        for line in said {
            assert!(out.contains(line), "no `{line}` in\n{out}");
        }
    }
}

/// An `inout` that is a wire's only source, and that nothing drives.
#[test]
fn an_undriven_inout_is_the_wires_only_source() {
    let out = run(
        "undriven_inout",
        r#"module m;
use std::bits::*;
entity Sub { io: unsigned<4> inout }
impl Sub { }
entity Top { w: unsigned<4> out }
impl Top { let io: unsigned<4>; let u: Sub = { .io = io }; w = io; }
#[test] entity T {}
impl T { let io: unsigned<4>; let u: Top = { .w = io }; process { await 1ns; print!("{}", io[0]); } }
"#,
    );
    assert!(out.contains("'U'"), "{out}");
    assert!(out.contains("test result: ok"), "{out}");
}

/// A port of the instance a run-time index picks: the codes of the ports
/// do not come between the signals the index counts.
#[test]
fn a_run_time_index_picks_an_instances_vector() {
    let out = run(
        "picked_instance",
        r#"module m;
use std::bits::*;
entity Cell { d: unsigned<4> in, q: unsigned<4> out }
impl Cell { q = d; }
entity Pick { sel: integer<0..1> in, o: unsigned<4> out }
impl Pick { let c: [Cell; 2]; let v: unsigned<4>; let w: unsigned<4>; c[0] = { .d = v }; c[1] = { .d = w }; o = c[sel].q; v = 3; w = 4; }
#[test] entity T {}
impl T { let s: integer<0..1> = 0; let o: unsigned<4>; let u: Pick = { .sel = s, .o = o }; process { await 1ns; print!("got {}", o); s = 1; await 1ns; print!("got {}", o); } }
"#,
    );
    assert!(out.contains("got 3\ngot 4\n"), "{out}");
}
