//! A vector of one family becomes one of another only by a conversion that is
//! written (owner, 2026-12-26), as `signed` and `unsigned` do
//! (`signed_unsigned.rs`): fixed point of the other sign, fixed point without
//! a fraction beside an integer, and a user's own vector. The bits were reread
//! in silence. An `Assign` is the permission to store one in the other.
#![cfg(feature = "cli")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use siox::diag::Applicability;
use std::process::Command;

const DECLARED: &str = "module m;
use std::bits::*; use std::fixed::*; use std::logic::*;
#[vector] struct Byte([Logic; 8]);
#[vector] struct Gray<W: integer>([Logic; W]);
";

fn compile(name: &str, source: &str) -> (Compilation, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_families_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = SourceInput::memory(dir.join("m.siox"), source);
    let request = CompileRequest::new(source, Emit::TestExecutable).with_output(dir.join("m"));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    (compilation, dir.join("m"))
}

#[track_caller]
fn prints(name: &str, source: &str, lines: &str) {
    let (compiled, binary) = compile(name, source);
    let said = compiled.render_diagnostics();
    let failure = &compiled.failure;
    assert!(compiled.succeeded(), "{name}: {source}{said}{failure:?}");
    let output = Command::new(binary).output().unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(printed.contains(lines), "{name}: {printed}");
}

/// `source`, which has one mistake, with what the error suggests.
#[track_caller]
fn mended(name: &str, source: &str) -> (String, Applicability) {
    let (refused, _) = compile(name, source);
    let said = refused.render_diagnostics();
    let errors = refused.diagnostics.diagnostics();
    let errors: Vec<_> = (errors.iter())
        .filter(|error| error.code == Some("E-P003"))
        .collect();
    let [error] = errors.as_slice() else {
        panic!("{name} has not one error: {source}{said}");
    };
    let [suggestion] = error.suggestions.as_slice() else {
        panic!("{name} suggests no edit: {said}");
    };
    let mut fixed = source.to_string();
    let mut edits: Vec<_> = suggestion.edits.iter().collect();
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
    for edit in edits {
        let at = edit.span.start as usize..edit.span.end as usize;
        fixed.replace_range(at, &edit.replacement);
    }
    (fixed, suggestion.applicability)
}

/// The types each pair is of, and whether the conversion is sure to keep the
/// bits: a format converts the number.
const PAIRS: [(&str, &str, bool); 5] = [
    ("ufixed<8, 4>", "sfixed<8, 4>", false),
    ("ufixed<8, 0>", "unsigned<8>", true),
    ("sfixed<8, 0>", "signed<8>", true),
    ("Byte", "signed<8>", true),
    ("Gray<8>", "Byte", true),
];

/// Stores `u` in each kind of place of the type of `s`.
const PLACES: [(&str, &str); 11] = [
    ("assignment", "s = u;"),
    ("initial", "let n: S = u; s = n;"),
    ("argument", "s = taken(u);"),
    ("method", "s = h.kept(u);"),
    ("return", "s = given(u);"),
    ("field", "h = H { .v = u }; s = h.v;"),
    ("field_write", "h.v = u; s = h.v;"),
    ("element", "xs[1] = u; s = xs[1];"),
    ("array", "xs = [u, u]; s = xs[1];"),
    ("tuple", "t = (u, 1); s = t.0;"),
    ("branch", "s = if c { u } else { \"00000000\" };"),
];

#[test]
fn no_place_takes_another_family() {
    for (one, other, keeps) in PAIRS {
        for (own, from) in [(one, other), (other, one)] {
            for (place, statement) in PLACES {
                let returned = match place {
                    "return" => "x".to_string(),
                    _ => format!("{own}(x)"),
                };
                let source = format!(
                    "{DECLARED}type S = {own};
type U = {from};
struct H {{ pub v: S }}
impl H {{ pub fn kept(x: S) -> S {{ return x; }} }}
fn taken(x: S) -> S {{ return x; }}
fn given(x: U) -> S {{ return {returned}; }}
#[test] entity Tb {{}}
impl Tb {{ process {{
    let c: Bool = true; let u: U = \"00010110\"; let s: S; let h: H; let xs: [S; 2]; let t: (S, integer);
    await 1ns;
    {statement}
    let step: integer = if s::ascending {{ 1 }} else {{ -1 }};
    for k in 0..7 {{ print!(\"{{:?}}\", s[s::left + step * k]); }}
}} }}
"
                );
                let name = format!(
                    "{place}_{}",
                    own.replace(|c: char| !c.is_alphanumeric(), "_")
                );
                let (fixed, sure) = mended(&name, &source);
                assert_eq!(
                    sure == Applicability::MachineApplicable,
                    keeps,
                    "{own} <- {from} {place}"
                );
                // The leftmost bit first, whatever its label is.
                prints(&name, &fixed, "'0'\n'0'\n'0'\n'1'\n'0'\n'1'\n'1'\n'0'\n");
            }
        }
    }
}

/// So it is at a port, an input and an output.
#[test]
fn nor_does_a_port() {
    for (one, other, _) in PAIRS {
        for (port, own) in [(one, other), (other, one)] {
            let source = format!(
                "{DECLARED}entity L {{ p: {port} in }} impl L {{}}
#[test] entity Tb {{}}
impl Tb {{ let u: {own}; let l: L = {{ .p = u }}; process {{ await 1ns; print!(\"built\"); }} }}
"
            );
            let (fixed, _) = mended("input", &source);
            prints("input", &fixed, "built\n");
            let output = source.replace("p: ", "p: OUT ").replace(" in }", " out }");
            let (refused, _) = compile("output", &output.replace("OUT ", ""));
            let said = refused.render_diagnostics();
            assert!(!refused.succeeded(), "{port} <- {own}");
            assert_eq!(
                said.matches("type mismatch on port `p`").count(),
                1,
                "{said}"
            );
        }
    }
}

/// What is no other family, or was meant to connect, is as before.
#[test]
fn what_stays_legal() {
    let source = format!(
        "{DECLARED}impl Assign<unsigned> for Byte {{ static fn assign(value: unsigned) -> Byte {{ return Byte(value); }} }}
entity Bits {{ l: [Logic; 8] in, b: [Bit; 8] in, n: unsigned<8> in, y: unsigned<8> out }}
impl Bits {{ y = if l[7] == '1' and b[7] == '1' {{ n }} else {{ 0 }}; }}
entity Top {{ y: unsigned<8> out }}
impl Top {{
    let l: [Logic; 8] = \"00000001\"; let b: [Bit; 8] = \"00000101\";
    let e: Bits = {{ .l = b, .b = l, .n = unsigned([Logic](b)), .y = y }};
}}
#[test] entity Tb {{}}
impl Tb {{
    let y: unsigned<8>; let e: Top = {{ .y = y }};
    process {{
        let u: unsigned<8> = 200; let s: signed<8> = -100; let q: ufixed<8, 4> = \"00011000\";
        // Literals, and bits put together.
        let a: Byte = \"00000011\"; let f: sfixed<8, 4> = \"11110000\"; let w: signed<8> = x\"F6\";
        let c: Gray<4> = {{ u[7], u[6], '1', '0' }};
        // A user's own `Assign` converts where it stands, as ever.
        let i: Byte = u;
        // An operation of two kinds gives what it did.
        await 1ns;
        print!(\"{{}} {{}} {{}} {{}}\", y, u + s, u > s, q + ufixed<8, 4>(1));
        print!(\"{{:?}} {{:?}} {{}} {{}} {{:?}}{{:?}}{{:?}}{{:?}}\", a[7], i[0], f, w, c[0], c[1], c[2], c[3]);
    }}
}}
"
    );
    prints(
        "legal",
        &source,
        "5 100 true 2.5\n'1' '1' -1 -10 '1''1''1''0'\n",
    );
}

/// A local of a user's vector with parameters is packed as that vector is: it
/// was laid out as the array under it, and each element read other bits.
#[test]
fn a_local_of_an_applied_vector_has_its_elements() {
    let source = format!(
        "{DECLARED}entity E {{ u: unsigned<8> in, y: Logic out, z: Logic out }}
impl E {{ let g: Gray<8>; g = Gray<8>(u); y = g[3]; z = g[7]; }}
#[test] entity Tb {{}}
impl Tb {{
    let u: unsigned<8> = 0x16; let y: Logic; let z: Logic; let e: E = {{ .u = u, .y = y, .z = z }};
    process {{
        await 1ns;
        let g: Gray<8> = Gray<8>(u); let h: Byte = Byte(u); let n: integer = 0;
        for k in g::low..g::high {{ if g[k] == h[k] {{ n = n + 1; }} }}
        g[7] = '1';
        print!(\"{{:?}} {{:?}} {{:?}} {{:?}} {{}} {{}}\", y, z, g[3], g[0], n, unsigned<8>(g));
    }}
}}
"
    );
    prints("local", &source, "'1' '0' '1' '0' 8 23\n");
}

/// A character or a bit-string in a concatenation is as many bits as it has
/// characters: beside others in a numeric vector it was a whole `Char` or a
/// text, and what it was in came out 0.
#[test]
fn literals_in_a_concatenation_are_bits() {
    let source = r#"module m;
use std::bits::*; use std::logic::*;
entity E { u: unsigned<8> in, y: unsigned<4> out }
impl E { y = { u[7..6], '1', u[0] }; }
#[test] entity Tb {}
impl Tb {
    let u: unsigned<8> = 200; let y: unsigned<4>; let e: E = { .u = u, .y = y };
    process {
        let a: unsigned<4> = { '1', '1', '1', '0' };
        let b: signed<4>; b = { '0', '1', '1', '0' };
        let c: unsigned<4>; c = { u[7..6], "10" };
        let d: unsigned<8>; d = { x"F", '0', u[7], "01" };
        let e: unsigned<4>; e = { u[7], 'X', "Z0" };
        await 1ns;
        print!("{} {} {} {} {}", y, a, b, c, d);
        print!("{:?}{:?}{:?}{:?}", e[3], e[2], e[1], e[0]);
    }
}
"#;
    prints("concatenation", source, "14 14 6 14 245\n'1''X''Z''0'\n");
}

/// `Bit` and `Logic` connect to one another at a port, an array's elements
/// by position: a `[Logic; 8]` was given the bits of a `[Bit; 8]` as they
/// were stored, and most of its elements were no value of `Logic`.
#[test]
fn arrays_of_bit_and_logic_connect_by_element() {
    let source = r#"module m;
use std::bits::*; use std::logic::*;
entity P { l: [Logic; 8] in, r: [Logic; 1..4] in, n: [[Logic; 4]; 2] in, b: [Bit; 8] in, w: [Logic; 8] out, x: [Logic; 4] out, y: [Logic; 4] out, z: [Bit; 8] out }
impl P { w = l; x = r; y = n[1]; z = b; }
entity Top { d: unsigned<8> in, w: [Logic; 8] out, x: [Logic; 4] out, y: [Logic; 4] out, z: [Bit; 8] out }
impl Top {
    let b: [Bit; 8]; let s: [Bit; 4] = "0111"; let m: [Logic; 8] = "01001101"; let n: [[Bit; 4]; 2] = ["0101", "0011"];
    for k in 0..7 { b[k] = if d[k] == '1' { '1' } else { '0' }; }
    let e: P = { .l = b, .r = s, .n = n, .b = m, .w = w, .x = x, .y = y, .z = z };
}
#[test] entity Tb {}
impl Tb {
    let d: unsigned<8> = 0x16; let w: [Logic; 8]; let x: [Logic; 4]; let y: [Logic; 4]; let z: [Bit; 8];
    let e: Top = { .d = d, .w = w, .x = x, .y = y, .z = z };
    process {
        await 1ns; print!("{:?} {:?} {:?} {:?}", w, x, y, z);
        d = 0xF0; await 1ns; print!("{:?}", w);
    }
}
"#;
    prints(
        "elements",
        source,
        "01101000 0111 0011 01001101\n00001111\n",
    );
}

/// `{ x, y } = v` of single bits takes any vector, and `resize(n, W)` of an
/// `integer` goes into any, as `n` does; a slice in the target has its own.
#[test]
fn bits_and_resized_numbers_have_no_family() {
    let source = r#"module m;
use std::bits::*; use std::logic::*;
#[vector] struct Byte([Logic; 8]);
#[test] entity Tb {}
impl Tb {
    process {
        let l: [Logic; 2] = "10"; let u: unsigned<2> = 1; let n: integer = 5;
        let v: unsigned<4>; let t: signed<4>;
        { v[3], v[2] } = l; { v[1], v[0] } = u; { t[3..2], t[1..0] } = signed<4>(-6);
        let a: unsigned<4> = resize(n, 4); let b: signed<4> = resize(n, 4); let c: [Logic; 4] = resize(n, 4);
        print!("{:?} {} {} {} {}", v, t, a, b, c);
    }
}
"#;
    prints("bits", source, "9 -6 5 5 0101\n");
    let (compilation, _) = compile("target", &source.replace("signed<4>(-6)", "unsigned<4>(6)"));
    let text = compilation.render_diagnostics();
    assert!(
        text.contains("cannot assign unsigned<4> to signed<4>"),
        "{text}"
    );
}

/// A written conversion of a constant is one, as the value a signal starts
/// with and in a concatenation: none of them was folded there.
#[test]
fn a_written_conversion_is_a_constant() {
    let source = r#"module m;
use std::bits::*; use std::fixed::*; use std::logic::*;
#[vector] struct Word([Logic]);
const U: unsigned<4> = 10; const S: signed<4> = -6; const W: Word<4> = "1XZ0"; const L: [Logic; 4] = "01HL";
entity E { a: signed<4> out, b: unsigned<4> out, c: ufixed<4, 0> out, e: unsigned<4> out, f: Word<8> out, g: sfixed<4, 2> out }
impl E {
    let i: signed<4> = signed<4>(U); let j: unsigned<4> = unsigned<4>(S); let k: ufixed<4, 0> = ufixed<4, 0>(U);
    let m: unsigned<4> = unsigned<4>(L); let n: Word<8> = { W, Word<4>(U) };
    let o: sfixed<4, 2> = sfixed<4, 2>(W);
    a = i; b = j; c = k; e = m; f = n; g = o;
}
#[test] entity Tb {}
impl Tb {
    let a: signed<4>; let b: unsigned<4>; let c: ufixed<4, 0>; let e: unsigned<4>; let f: Word<8>; let g: sfixed<4, 2>;
    let x: E = { .a = a, .b = b, .c = c, .e = e, .f = f, .g = g };
    process { await 1ns; print!("{} {} {} {:?} {:?} {:?}", a, b, real(c), e, f, g); }
}
"#;
    prints("constant", source, "-6 10 10 6 1XZ01010 1XZ0\n");
}

/// An `Assign` of the program's own permits the store, wherever one works for
/// other types, and is run: here one that inverts. The bits were reread as if
/// it were not there.
#[test]
fn an_assign_permits_the_store() {
    let reached = [
        "assignment",
        "initial",
        "argument",
        "return",
        "field",
        "field_write",
        "element",
    ];
    for (place, statement) in PLACES.iter().filter(|(place, _)| reached.contains(place)) {
        let source = format!(
            "{DECLARED}impl Assign<unsigned> for Byte {{ static fn assign(value: unsigned) -> Byte {{ return Byte(not value); }} }}
type S = Byte;
struct H {{ pub v: S }}
impl H {{ pub fn kept(x: S) -> S {{ return x; }} }}
fn taken(x: S) -> S {{ return x; }}
fn given(x: unsigned<8>) -> S {{ return x; }}
#[test] entity Tb {{}}
impl Tb {{ process {{
    let c: Bool = true; let u: unsigned<8> = \"00010110\"; let s: S; let h: H; let xs: [S; 2]; let t: (S, integer);
    await 1ns;
    {statement}
    print!(\"{{:?}}\", s);
}} }}
"
        );
        prints(place, &source, "11101001\n");
    }
}

/// A fixed-point format without a fraction and an integer of its width are
/// the same word, so the conversion keeps metavalues and what is past the 64
/// bits of an `integer`: it went through one, and gave neither.
#[test]
fn an_integer_and_a_format_without_a_fraction_are_one_word() {
    let source = r#"module m;
use std::bits::*; use std::fixed::*; use std::logic::*;
#[test] entity Tb {}
impl Tb { process {
    let u: unsigned<4> = "1X0Z"; let s: signed<4> = "1X0Z"; let w: unsigned<100> = 1; w = w << 90;
    let a: ufixed<4, 0> = ufixed<4, 0>(u); let b: sfixed<4, 0> = sfixed<4, 0>(s);
    let c: ufixed<100, 0> = ufixed<100, 0>(w);
    print!("{:?} {:?} {:?} {:?}", a, b, c[90], c[89]);
} }
"#;
    prints("one_word", source, "1X0Z 1X0Z '1' '0'\n");
}
