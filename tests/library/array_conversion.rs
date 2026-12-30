//! `[T; N](x)` and `[T](x)`: an array made from a value by `impl From<S> for
//! [T]`, as VHDL's `std_logic_vector(u)` is.
#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;
use std::process::Command;

fn compile(name: &str, items: &str, body: &str) -> (Compilation, PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_array_conv_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = format!(
        "module m; use std::logic::{{Bit, Logic}}; use std::bits::{{unsigned, signed}};\n{items}\n\
         #[test] entity Tb {{}} impl Tb {{\n{body}\n}}\n"
    );
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test")),
    );
    (compilation, dir.join("test"))
}

fn prints(name: &str, items: &str, body: &str, expected: &str) {
    let (compilation, binary) = compile(name, items, body);
    assert!(
        compilation.succeeded(),
        "{name}: {}",
        compilation.render_diagnostics()
    );
    let output = Command::new(binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(expected), "{name}: {text}");
}

fn refused(name: &str, body: &str, expected: &[&str]) {
    let (compilation, _) = compile(name, "", &format!("process {{ {body} }}"));
    let text = compilation.render_diagnostics();
    assert!(!compilation.succeeded(), "{name} compiled");
    for part in expected {
        assert!(text.contains(part), "{name}: {text}");
    }
}

/// Element for element, metavalues kept, wherever a value may stand.
#[test]
fn a_vector_becomes_an_array() {
    prints(
        "values",
        "fn first(v: [Logic; 4]) -> Logic { return v[0]; }",
        r#"process {
            let u: unsigned<4> = "1X0Z"; let s: signed<4> = -3;
            let v: [Logic; 4] = [Logic; 4](u); let w: [Logic] = [Logic](u);
            let same: [Logic; 4] = [Logic](v); let text: [Logic; 4] = [Logic; 4]("0Z1X");
            print!("<{} {} {} {} {}", v, w, [Logic](s), same, text);
            print!("{:?} {:?} {:?}", [Logic](u)[0], first([Logic](u)), [Logic; 4](u)[3]);
            print!("{} {}>", [Logic](u[1..0]), unsigned([Logic](u)));
            assert!([Logic](u) == v);
        }"#,
        "<1X0Z 1X0Z 1101 1X0Z 0Z1X\n'1' '1' 'Z'\n0Z 1X0Z>",
    );
}

/// The name of an array type converts as the type does, and so do constants
/// and functions of any width.
#[test]
fn aliases_constants_and_generic_functions_convert() {
    prints(
        "names",
        r#"type Bus = [Logic; 4]; type Bits = [Logic];
        const U: unsigned<4> = "1X0Z"; const K: [Logic; 4] = [Logic](U);
        fn any(u: unsigned) -> [Logic] { return [Logic](u); }
        fn sized<W: integer>(u: unsigned<W>) -> [Logic; W] { return [Logic; W](u); }"#,
        r#"process {
            let u: unsigned<4> = 9; let a: [Logic; 4] = any(u); let b: [Logic; 4] = sized(u);
            print!("<{} {} {} {} {}>", Bus(u), Bits(u), K, a, b);
        }"#,
        "<1001 1001 1X0Z 1001 1001>",
    );
}

/// In a design: a wire, a register and a port connection.
#[test]
fn hardware_converts() {
    prints(
        "hardware",
        "entity C { v: [Logic; 4] in, y: [Logic; 4] out } impl C { y = v; }
        entity D { clk: Bit in, u: unsigned<4> in, a: [Logic; 4] out, b: [Logic; 4] out,
                   c: [Logic; 4] out }
        impl D {
            a = [Logic](u);
            process { if clk.rising() { b = [Logic; 4](u + 1); } }
            let inner: C = { .v = [Logic](u), .y = c };
        }",
        r#"let clk: Bit; let u: unsigned<4> = 9;
        let a: [Logic; 4]; let b: [Logic; 4]; let c: [Logic; 4];
        let d: D = { .clk = clk, .u = u, .a = a, .b = b, .c = c };
        process { await 1ns; clk = '1'; await 1ns; print!("<{} {} {}>", a, b, c); }"#,
        "<1001 1010 1001>",
    );
}

/// `impl From<S> for [T]` is the user's to write too.
#[test]
fn a_user_writes_one() {
    prints(
        "user",
        "struct Pair { pub a: Logic, pub b: Logic }
        impl From<Pair> for [Logic] {
            static fn from(value: Pair) -> [Logic] { return [value.a, value.b]; }
        }",
        r#"process {
            let p: Pair = Pair { .a = '1', .b = 'Z' }; let v: [Logic; 2] = [Logic; 2](p);
            print!("<{}>", v);
        }"#,
        "<1Z>",
    );
}

#[test]
fn what_does_not_fit_is_reported() {
    let u = "let u: unsigned<4> = 5;";
    refused(
        "length",
        &format!("{u} let v: [Logic; 8] = [Logic; 8](u);"),
        &["width mismatch: `[Logic; 8]` has 8 elements but `unsigned<4>` has 4"],
    );
    refused(
        "stored",
        &format!("{u} let v: [Logic; 8] = [Logic](u);"),
        &["cannot initialize [Logic; 8] with [Logic; 4]"],
    );
    refused(
        "automatic",
        &format!("{u} let v: [Logic; 4] = u;"),
        &[
            "cannot initialize [Logic; 4] with unsigned<4>",
            "`[Logic; 4](u)`",
        ],
    );
    refused(
        "back",
        "let v: [Logic; 4] = \"0101\"; let u: unsigned<4>; u = v;",
        &[
            "cannot assign [Logic; 4] to unsigned<4>",
            "`unsigned<4>(v)`",
        ],
    );
    refused(
        "source",
        "let i: integer = 5; let v: [Logic; 4] = [Logic](i);",
        &["no conversion from `integer` to `[Logic]`"],
    );
    refused(
        "element",
        &format!("{u} let v: [Bit; 4] = [Bit; 4](u);"),
        &["no conversion from `unsigned<4>` to `[Bit; 4]`"],
    );
    refused(
        "constructor",
        &format!("{u} let v: [integer; 4] = [integer; 4](u);"),
        &["`[integer; 4]` is an array, not a vector family, and has no constructor"],
    );
}

/// A plain array and a vector of numbers are different types in every place.
#[test]
fn no_place_converts_by_itself() {
    for (at, statement) in [
        "let w: [Logic; 4] = if u == 5 { u } else { u };",
        "let w: signed<4> = match u { 5 => v, _ => v };",
        "let w: ([Logic; 4], integer) = (u, 5);",
        "let w: [[Logic; 4]; 2] = [u, u];",
        "let w: unsigned<8> = { v, v };",
        "let w: [Logic; 8] = { v, u };",
        "u = v[3..0];",
        "v = u + 1;",
    ]
    .iter()
    .enumerate()
    {
        refused(
            &format!("place{at}"),
            &format!("let u: unsigned<4> = 5; let v: [Logic; 4] = \"0101\"; {statement}"),
            &["E-P003", "without an explicit conversion"],
        );
    }
}

/// `x"8F"` and text are the elements they spell, alone, joined and compared.
#[test]
fn literals_fill_an_array() {
    prints(
        "literals",
        r#"const K: [Logic; 8] = x"8F";
        entity D { b: [Bit; 4] in, y: [Logic; 8] out, same: Bool out }
        impl D { y = { x"8", [Logic](b) }; same = y == x"86"; }"#,
        r#"let b: [Bit; 4] = x"6"; let y: [Logic; 8]; let same: Bool;
        let d: D = { .b = b, .y = y, .same = same };
        process {
            let v: [Logic; 4] = x"A"; let w: [Logic; 9] = { v, "0Z01", '1' };
            await 1ns;
            print!("<{} {} {} {} {}", K, v, w, y, same);
            print!("{} {} {}>", v == x"A", x"B" == v, v != x"A");
        }"#,
        "<10001111 1010 10100Z011 10000110 true\ntrue false false>",
    );
}

/// `Bit` and `Logic` arrays convert as `Bit(l)` and `Logic(b)` do.
#[test]
fn bit_and_logic_arrays_convert() {
    prints(
        "bits",
        r#"const J: [Bit; 4] = "0011"; const B: [Logic; 4] = [Logic](J);
        entity D { l: [Logic; 4] in, clk: Bit in, a: [Bit; 4] out, b: [Bit; 4] out }
        impl D { a = [Bit](l); process { if clk.rising() { b = [Bit; 4](l); } } }"#,
        r#"let l: [Logic; 4] = "1HXZ"; let clk: Bit; let a: [Bit; 4]; let b: [Bit; 4];
        let d: D = { .l = l, .clk = clk, .a = a, .b = b };
        process {
            await 1ns; clk = '1'; await 1ns;
            print!("<{} {} {}", a, b, B);
            l = "0L1W"; await 1ns;
            print!("{} {} {}>", a, b, unsigned([Logic](a)));
        }"#,
        "<1100 1100 0011\n0010 1100 2>",
    );
}

/// An `Assign` whose body loops runs too; the value was copied instead.
#[test]
fn an_assign_that_loops_runs() {
    prints(
        "loops",
        "struct W { pub v: [Bit; 4] }
        impl Assign<[Bit; 4]> for W {
            static fn assign(value: [Bit; 4]) -> W {
                let r: [Bit; 4];
                for k in 0..3 { r[k] = value[3 - k]; }
                return W { .v = r };
            }
        }",
        r#"process { let b: [Bit; 4] = "1100"; let w: W = b; print!("<{}>", w.v); }"#,
        "<0011>",
    );
}

/// A format and a float take every element, metavalues too and past 64 bits:
/// they went through an `integer`, where `'Z'` was `'0'`.
#[test]
fn formats_and_floats_keep_every_element() {
    prints(
        "formats",
        r#"use std::fixed::{sfixed, ufixed}; use std::float::float;
        fn f(bits: [Logic; 32]) -> float<32, 23> { return float<32, 23>(bits); }
        entity D { a: [Logic; 8] in, r: sfixed<8, 4> out } impl D { r = sfixed<8, 4>(a); }"#,
        r#"let a: [Logic; 8] = "0011Z01X"; let r: sfixed<8, 4>; let d: D = { .a = a, .r = r };
        process {
            let v: [Logic; 2] = "ZX"; let q: ufixed<2, 1> = ufixed<2, 1>(v);
            let w: [Logic; 80] = { "1Z", x"0000000000000000", "0000000000001X" };
            let x: sfixed<80, 4> = sfixed<80, 4>(w);
            let y: [Logic; 16] = "0Z0000000000001X"; let z: float<16, 10> = float<16, 10>(y);
            print!("<{:?}{:?} {:?}{:?}{:?}", q[0], q[-1], x[75], x[74], x[-4]);
            print!("{}", [Logic](z));
            let two: float<32, 23> = f("01000000000000000000000000000000");
            print!("{:?}", two.sqrt() == f("00111111101101010000010011110011"));
            await 1ns; print!("{}", [Logic](r));
            a = "11100100"; await 1ns; print!("{}>", r);
        }"#,
        "<'Z''X' '1''Z''X'\n0Z0000000000001X\ntrue\n0011Z01X\n-1.75>",
    );
}

/// `[Logic]({ .. })` is the bits joined, whatever they are.
#[test]
fn joined_bits_convert() {
    prints(
        "joined",
        r#"const A: [Logic; 2] = "0Z"; const L: Logic = '1';
        entity D { r: unsigned<3> out } impl D { let c: unsigned<3> = { L, unsigned(A) }; r = c; }"#,
        r#"let r: unsigned<3>; let d: D = { .r = r };
        process {
            let l: Logic = 'X'; let u: unsigned<4> = unsigned([Logic]({ "01", "0X" }));
            await 1ns;
            print!("<{:b} {:b} {} {}>", r, u, [Logic]({ l, '1' }), [Logic]({ "01", A }));
        }"#,
        "<10Z 010X X1 010Z>",
    );
}

/// `v & u` of a `std_logic_vector` and an `unsigned` has no type in VHDL.
#[test]
fn a_concatenation_joins_values_of_one_type() {
    let values = "let v: [Logic; 2] = \"01\"; let u: unsigned<2> = 1;";
    for (at, (statement, part)) in [
        (
            "let w: [Logic; 4] = [Logic]({ v, u });",
            "`v` is `[Logic; 2]`",
        ),
        (
            "let w: unsigned<4> = unsigned({ u, v });",
            "`v` is `[Logic; 2]`",
        ),
        (
            "let w: unsigned<4> = { u, v };",
            "without an explicit conversion",
        ),
    ]
    .iter()
    .enumerate()
    {
        refused(
            &format!("mixed{at}"),
            &format!("{values} {statement}"),
            &[part],
        );
    }
}

/// Text and a radix literal have no type of their own: they take the one of
/// the place they stand in, on either side of an operator, in a pattern and
/// in a constructor.
#[test]
fn a_literal_takes_the_type_of_its_place() {
    prints(
        "place",
        r#"entity D { v: [Logic; 8] in, a: [Logic; 8] out, b: Logic out }
        impl D {
            a = v or "00001111";
            b = match v { "10000001" => '1', x"8F" => 'Z', _ => '0' };
        }"#,
        r#"let v: [Logic; 8] = "10000001"; let a: [Logic; 8]; let b: Logic;
        let d: D = { .v = v, .a = a, .b = b };
        process {
            let u: unsigned<8> = "10000001"; let c: [Bit; 8] = x"81";
            print!("<{} {} {} {}", "00001111" or v, v and x"0F", v xor "0Z01LH-X", c or "00001111");
            print!("{} {} {} {}", u + "0001", u > "0001", "0001" < u, u == "010000001");
            print!("{} {} {}", unsigned("0101"), signed("1101"), unsigned("1X0Z"));
            print!("{} {} {}", integer(unsigned("0101")), [Logic]("01Z"), [Bit]("0110"));
            match c { x"18" => print!("no"), "1------1" => print!("ends"), _ => print!("no") }
            await 1ns; print!("{} {:?}", a, b);
            v = "10001111"; await 1ns; print!("{} {:?}>", a, b);
        }"#,
        "<10001111 00000001 1X0101XX 10001111\n130 true true true\n5 -3 1X0Z\n5 01Z 0110\nends\n\
         10001111 '1'\n10001111 'Z'>",
    );
}

#[test]
fn a_literal_that_does_not_fit_its_place_is_reported() {
    for (at, (statement, wanted)) in [
        (
            "v = v or \"1111\";",
            "`or` takes bits of one length, found 8 and 4",
        ),
        (
            "u = u or \"1111\";",
            "`or` takes bits of one length, found 8 and 4",
        ),
        (
            "assert!(v == \"0001\");",
            "`==` takes bits of one length, found 8 and 4",
        ),
        (
            "v = v or w;",
            "`or` takes bits of one length, found 8 and 4",
        ),
        ("v = v + \"00000001\";", "cannot apply `+`"),
        ("u = unsigned<8>(\"01a1\");", "`a` is no value of `Logic`"),
        ("w = [Logic](\"01b1\");", "`b` is no value of `Logic`"),
        ("let i: integer = \"0101\";", "cannot initialize integer"),
        (
            "match v { \"0001\" => {}, _ => {} }",
            "spells 4 bits, but the vector has 8",
        ),
    ]
    .iter()
    .enumerate()
    {
        refused(
            &format!("literal{at}"),
            &format!(
                "let u: unsigned<8> = 129; let v: [Logic; 8] = x\"81\"; \
                 let w: [Logic; 4] = \"1001\"; {statement}"
            ),
            &[wanted],
        );
    }
}
