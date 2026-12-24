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
struct Byte(unsigned<8>);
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
