//! `unsigned` and `signed` take their bounds in angle brackets (owner,
//! 2026-12-02): `unsigned<8>` (a width), `unsigned<7..0>` (a range), with
//! constant expressions inside; `[..]` after one makes an array. The older
//! `unsigned[8]` means the same and warns (W-P022). A one-bit `signed` is an
//! error.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str, emit: Emit) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_vector_bounds_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            emit,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

#[test]
fn angle_bracket_bounds_are_vectors() {
    let (ok, text, binary) = build(
        "forms",
        r#"module m;
use std::bits::{unsigned, signed};
fn widen<W: integer>(x: unsigned<W>) -> unsigned<W * 2> { return unsigned<W * 2>(x); }
#[test] entity Tb {}
impl Tb { process {
    let a: unsigned<8> = 200;
    let r: unsigned<15..8> = 3;
    let s: signed<4> = -3;
    let arr: [unsigned<8>; 2] = [1, 2];
    let w: unsigned<16> = widen(a);
    let c: unsigned<4> = unsigned<4>(9);
    print!("<{} {} {} {} {} {} {} {} {}>", a, a::length, r::left, r::right, s, arr[1], w,
        c, unsigned<7..0>::left);
} }
"#,
        Emit::TestExecutable,
    );
    assert!(ok, "{text}");
    assert!(!text.contains("W-P022"), "{text}");
    let out = String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).into_owned();
    assert!(out.contains("<200 8 15 8 -3 2 200 9 7>"), "{out}");
}

#[test]
fn the_bracket_form_is_an_error_and_one_bit_signed_is_an_error() {
    let (_, text, _) = build(
        "old",
        r#"module m;
use std::bits::{unsigned, signed};
fn f(x: unsigned[8]) -> integer { return unsigned[4](3)::length; }
"#,
        Emit::Metadata,
    );
    assert_eq!(text.matches("error[E-P042]").count(), 2, "{text}");
    assert!(text.contains("`unsigned<8>`"), "{text}");
    assert!(
        text.contains("`unsigned[..]` is written `unsigned<..>`"),
        "{text}"
    );
    let (_, text, _) = build(
        "one_bit",
        r#"module m;
use std::bits::signed;
fn g() -> signed<1> { let y: signed<1> = 0; return y; }
"#,
        Emit::Metadata,
    );
    assert_eq!(
        text.matches("a one-bit `signed` holds only its sign bit")
            .count(),
        2,
        "{text}"
    );
}
