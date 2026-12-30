//! Vectors of one family beside those of another.
#![cfg(feature = "cli")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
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
