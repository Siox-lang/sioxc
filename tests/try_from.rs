//! `TryFrom` and `TryInto`: conversions between number types that can fail.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_try_from_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

/// What the test prints, line by line, without the runner's own lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let (ok, diagnostics, binary) = build(name, source);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{text}");
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn an_integer_becomes_a_packed_number() {
    let out = run(
        "ints",
        r#"module ints;
use std::num::{TryFromIntError, IntErrorKind};
#[test] entity Tb {}
impl Tb { process {
    let i: integer = 255;
    let r: Result<unsigned<8>, TryFromIntError> = unsigned<8>::try_from(i);
    print!("{}", r);
    i = 256; r = unsigned<8>::try_from(i); print!("{}", r);
    i = -1; r = i.try_into(); print!("{}", r.unwrap_err().kind() == IntErrorKind::NegOverflow);
    i = -128; let s: Result<signed<8>, TryFromIntError> = i.try_into(); print!("{}", s);
    i = -129; s = i.try_into(); print!("{}", s.unwrap_err().kind());
    i = 127; s = i.try_into(); print!("{}", s);
    i = 128; s = i.try_into(); print!("{}", s.unwrap_err().kind());
    i = -3; let w: Result<signed<80>, TryFromIntError> = i.try_into(); print!("{}", w);
    let z: Result<unsigned<80>, TryFromIntError> = i.try_into(); print!("{}", z.is_err());
    i = 9; z = i.try_into(); print!("{}", z);
    let n: Result<natural, TryFromIntError> = i.try_into(); print!("{}", n);
    i = -9; n = i.try_into(); print!("{}", n.is_err());
    print!("{} {}", unsigned<8>::try_from(3).unwrap(), signed<4>::try_from(-9).is_err());
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Ok(255)",
            "Err(out of range integral type conversion attempted)",
            "true",
            "Ok(-128)",
            "NegOverflow",
            "Ok(127)",
            "PosOverflow",
            "Ok(-3)",
            "true",
            "Ok(9)",
            "Ok(9)",
            "true",
            "3 true",
        ]
    );
}

/// The value is kept or refused, never the bits: a negative `signed` is no
/// `unsigned`, and is itself as an `integer`.
#[test]
fn a_packed_number_becomes_another() {
    let out = run(
        "packed",
        r#"module packed;
use std::num::TryFromIntError;
#[test] entity Tb {}
impl Tb { process {
    let u: unsigned<8> = 200;
    let r: Result<unsigned<4>, TryFromIntError> = u.try_into(); print!("{}", r.is_err());
    u = 15; r = u.try_into(); print!("{}", r);
    let s: Result<signed<8>, TryFromIntError> = u.try_into(); print!("{}", s);
    u = 128; s = u.try_into(); print!("{}", s.is_err());
    let w: Result<signed<9>, TryFromIntError> = u.try_into(); print!("{}", w);
    let v: signed<8> = -5;
    let p: Result<unsigned<8>, TryFromIntError> = v.try_into(); print!("{}", p.unwrap_err().kind());
    v = 100; p = v.try_into(); print!("{}", p);
    r = v.try_into(); print!("{}", r.unwrap_err().kind());
    let t: Result<signed<4>, TryFromIntError>;
    v = -8; t = v.try_into(); print!("{}", t);
    v = -9; t = v.try_into(); print!("{}", t.unwrap_err().kind());
    v = 7; t = v.try_into(); print!("{}", t);
    v = 8; t = v.try_into(); print!("{}", t.unwrap_err().kind());
} }
"#,
    );
    assert_eq!(
        out,
        [
            "true",
            "Ok(15)",
            "Ok(15)",
            "true",
            "Ok(128)",
            "NegOverflow",
            "Ok(100)",
            "PosOverflow",
            "Ok(-8)",
            "NegOverflow",
            "Ok(7)",
            "PosOverflow",
        ]
    );
}

#[test]
fn a_packed_number_becomes_an_integer() {
    let out = run(
        "to_integer",
        r#"module to_integer;
use std::num::TryFromIntError;
#[test] entity Tb {}
impl Tb { process {
    let v: signed<8> = -128;
    let n: Result<integer, TryFromIntError> = v.try_into(); print!("{}", n);
    v = -5; n = v.try_into(); print!("{}", n);
    let u: unsigned<80> = 1;
    u = u << 70; n = u.try_into(); print!("{}", n.is_err());
    u = 5; n = u.try_into(); print!("{}", n);
    let s: signed<80> = 1;
    s = s << 70; n = s.try_into(); print!("{}", n.unwrap_err().kind());
    s = -s; n = s.try_into(); print!("{}", n.unwrap_err().kind());
    s = -7; n = s.try_into(); print!("{}", n);
    let m: signed<64> = 1;
    m = m << 63; n = m.try_into(); print!("{}", n);
    let k: natural = 9; n = k.try_into(); print!("{}", n);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Ok(-128)",
            "Ok(-5)",
            "true",
            "Ok(5)",
            "PosOverflow",
            "NegOverflow",
            "Ok(-7)",
            "Ok(-9223372036854775808)",
            "Ok(9)",
        ]
    );
}

#[test]
fn hardware_converts() {
    let out = run(
        "hardware",
        r#"module hardware;
use std::num::TryFromIntError;
entity Narrow { x: unsigned<8> in, s: signed<8> in, y: unsigned<4> out, fits: Bool out, z: signed<4> out, small: Bool out }
impl Narrow {
    let r: Result<unsigned<4>, TryFromIntError>; r = unsigned<4>::try_from(x);
    let q: Result<signed<4>, TryFromIntError>; q = signed<4>::try_from(s);
    y = r.unwrap_or(0); fits = r.is_ok(); z = q.unwrap_or(0); small = q.is_ok();
}
#[test] entity Tb {}
impl Tb {
  let x: unsigned<8> = 9;
  let s: signed<8> = -8;
  let y: unsigned<4>;
  let fits: Bool;
  let z: signed<4>;
  let small: Bool;
  let dut: Narrow = { .x = x, .s = s, .y = y, .fits = fits, .z = z, .small = small };
  process { await 1ns; print!("{} {} {} {}", y, fits, z, small); x = 16; s = -9; await 1ns; print!("{} {} {} {}", y, fits, z, small); x = 15; s = 7; await 1ns; print!("{} {} {} {}", y, fits, z, small); }
}
"#,
    );
    assert_eq!(
        out,
        ["9 true -8 true", "0 false 0 false", "15 true 7 true",]
    );
}

/// An own `TryFrom` gives `try_into` with its own error type.
#[test]
fn a_type_of_ones_own() {
    let out = run(
        "own",
        r#"module own;
pub enum Fault { Odd(integer), Low }
struct Even { pub half: integer }
impl TryFrom<integer> for Even {
    type Error = Fault;
    static fn try_from(v: integer) -> Result<Even, Fault> {
        if v < 0 { return Err(Fault::Low); }
        if v % 2 == 1 { return Err(Fault::Odd(v)); }
        return Ok(Even { .half = v / 2 });
    }
}
fn convert<T: TryFrom<integer>>(v: integer) -> Result<T, T::Error> { return T::try_from(v); }
#[test] entity Tb {}
impl Tb { process {
    let i: integer = 6;
    let e: Result<Even, Fault> = i.try_into(); print!("{}", e);
    i = 7; e = i.try_into(); print!("{}", e);
    e = convert(-1); print!("{}", e);
    e = convert(8); print!("{}", e);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Ok(Even { half: 3 })",
            "Err(Odd(7))",
            "Err(Low)",
            "Ok(Even { half: 4 })",
        ]
    );
}
