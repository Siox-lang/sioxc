//! `text.parse()` and `from_str_radix`, with Rust's results and errors.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_parse_text_{}", std::process::id()));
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
fn an_integer() {
    let out = run(
        "ints",
        r#"module ints;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["42", "-7", "+3", "007", "", "-", "+", "12x", " 1", "9223372036854775807", "9223372036854775808", "-9223372036854775808", "-9223372036854775809"];
    for t in texts { let r: Result<integer, ParseIntError> = t.parse(); print!("[{}] {}", t, r); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[42] Ok(42)",
            "[-7] Ok(-7)",
            "[+3] Ok(3)",
            "[007] Ok(7)",
            "[] Err(cannot parse integer from empty string)",
            "[-] Err(invalid digit found in string)",
            "[+] Err(invalid digit found in string)",
            "[12x] Err(invalid digit found in string)",
            "[ 1] Err(invalid digit found in string)",
            "[9223372036854775807] Ok(9223372036854775807)",
            "[9223372036854775808] Err(number too large to fit in target type)",
            "[-9223372036854775808] Ok(-9223372036854775808)",
            "[-9223372036854775809] Err(number too small to fit in target type)"
        ]
    );
}

#[test]
fn a_natural() {
    let out = run(
        "naturals",
        r#"module naturals;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["0", "18446744073709551615", "18446744073709551616", "-1", ""];
    for t in texts { let r: Result<natural, ParseIntError> = t.parse(); print!("[{}] {}", t, r); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[0] Ok(0)",
            "[18446744073709551615] Ok(18446744073709551615)",
            "[18446744073709551616] Err(number too large to fit in target type)",
            "[-1] Err(invalid digit found in string)",
            "[] Err(cannot parse integer from empty string)"
        ]
    );
}

#[test]
fn a_signed_word() {
    let out = run(
        "signeds",
        r#"module signeds;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["127", "128", "-128", "-129", "+5", "x", ""];
    for t in texts { let r: Result<signed<8>, ParseIntError> = t.parse(); print!("[{}] {}", t, r); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[127] Ok(127)",
            "[128] Err(number too large to fit in target type)",
            "[-128] Ok(-128)",
            "[-129] Err(number too small to fit in target type)",
            "[+5] Ok(5)",
            "[x] Err(invalid digit found in string)",
            "[] Err(cannot parse integer from empty string)"
        ]
    );
}

#[test]
fn an_unsigned_word() {
    let out = run(
        "unsigneds",
        r#"module unsigneds;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["0", "127", "128", "-1", "99999999999999999999"];
    for t in texts { let r: Result<unsigned<7>, ParseIntError> = t.parse(); print!("[{}] {}", t, r); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[0] Ok(0)",
            "[127] Ok(127)",
            "[128] Err(number too large to fit in target type)",
            "[-1] Err(invalid digit found in string)",
            "[99999999999999999999] Err(number too large to fit in target type)"
        ]
    );
}

#[test]
fn a_word_wider_than_an_integer() {
    let out = run(
        "wides",
        r#"module wides;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["1267650600228229401496703205375", "1267650600228229401496703205376"];
    for t in texts { let r: Result<unsigned<100>, ParseIntError> = t.parse(); print!("[{}] {}", t, r); }
    let more: Vec<String> = ["-633825300114114700748351602688", "633825300114114700748351602688"];
    for t in more { let q: Result<signed<100>, ParseIntError> = t.parse(); print!("[{}] {}", t, q); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[1267650600228229401496703205375] Ok(1267650600228229401496703205375)",
            "[1267650600228229401496703205376] Err(number too large to fit in target type)",
            "[-633825300114114700748351602688] Ok(-633825300114114700748351602688)",
            "[633825300114114700748351602688] Err(number too large to fit in target type)"
        ]
    );
}

#[test]
fn a_bool() {
    let out = run(
        "bools",
        r#"module bools;
use std::str::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["true", "false", "True", ""];
    for t in texts { let r: Result<Bool, ParseBoolError> = t.parse(); print!("[{}] {}", t, r); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[true] Ok(true)",
            "[false] Ok(false)",
            "[True] Err(provided string was not `true` or `false`)",
            "[] Err(provided string was not `true` or `false`)"
        ]
    );
}

#[test]
fn digits_in_a_radix() {
    let out = run(
        "radixes",
        r#"module radixes;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    print!("{} {}", integer::from_str_radix("ff", 16), integer::from_str_radix("-1010", 2));
    print!("{} {}", integer::from_str_radix("zz", 36), integer::from_str_radix("12", 2));
    print!("{} {}", unsigned<8>::from_str_radix("FF", 16), unsigned<8>::from_str_radix("100", 16));
    print!("{} {}", signed<8>::from_str_radix("-80", 16), signed<8>::from_str_radix("80", 16));
    let text: String = "+7f"; let r: Result<signed<8>, ParseIntError> = signed<8>::from_str_radix(text, 16); print!("{}", r);
    print!("{}", integer::from_str_radix("", 16).unwrap_err().kind() == IntErrorKind::Empty);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Ok(255) Ok(-10)",
            "Ok(1295) Err(invalid digit found in string)",
            "Ok(255) Err(number too large to fit in target type)",
            "Ok(-128) Err(number too large to fit in target type)",
            "Ok(127)",
            "true"
        ]
    );
}

#[test]
fn a_real() {
    let out = run(
        "reals",
        r#"module reals;
use std::num::*;
#[test] entity Tb {}
impl Tb { process {
    let texts: Vec<String> = ["1.5", "-0", ".5", "1.", "1e3", "2.5E-1", "inf", "-Infinity", "NaN", "1.8e308", "1e-400", "", "-", ".", "1e", "1e+", "1.2.3", "0x1"];
    for t in texts { let r: Result<real, ParseFloatError> = t.parse(); print!("[{}] {}", t, r); }
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[1.5] Ok(1.5)",
            "[-0] Ok(-0)",
            "[.5] Ok(0.5)",
            "[1.] Ok(1)",
            "[1e3] Ok(1000)",
            "[2.5E-1] Ok(0.25)",
            "[inf] Ok(inf)",
            "[-Infinity] Ok(-inf)",
            "[NaN] Ok(NaN)",
            "[1.8e308] Ok(inf)",
            "[1e-400] Ok(0)",
            "[] Err(cannot parse float from empty string)",
            "[-] Err(invalid float literal)",
            "[.] Err(invalid float literal)",
            "[1e] Err(invalid float literal)",
            "[1e+] Err(invalid float literal)",
            "[1.2.3] Err(invalid float literal)",
            "[0x1] Err(invalid float literal)"
        ]
    );
}

/// Every text gives the bits Rust's own parser gives.
#[test]
fn a_real_is_the_nearest_one() {
    let mut texts: Vec<String> = [
        "5e-324",
        "2.4703282292062327e-324",
        "2.4703282292062328e-324",
        "2.2250738585072011e-308",
        "2.2250738585072014e-308",
        "1.7976931348623157e308",
        "1.7976931348623158e308",
        "1.7976931348623159e308",
        "9007199254740993",
        "9007199254740993.00000000000000000000000000000000000001",
        "9007199254740995",
        "1e23",
        "8.5e22",
        "0.000000000000000000000000000000000000000000000000001",
        "123456789012345678901234567890",
        "6.02214076e23",
        "1e22",
        "1e-22",
        "1e-23",
        "0.1",
        "0.30000000000000004",
    ]
    .map(str::to_string)
    .to_vec();
    // A long halfway case, and one digit past it.
    let halfway = format!("{:.1100}", f64::from_bits(1) / 1.0);
    texts.push(halfway.trim_end_matches('0').to_string());
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..150 {
        let value = f64::from_bits(next() & 0x7fff_ffff_ffff_ffff);
        if value.is_finite() {
            texts.push(format!("{value:e}"));
        }
        let digits = next() % 1_000_000_000_000_000_000;
        texts.push(format!("{digits}e{}", next() % 640));
        texts.push(format!("{digits}.{}e-{}", next(), next() % 340));
    }
    // Short lists: a long list literal compiles slowly.
    let mut lists = String::new();
    for (index, texts) in texts.chunks(40).enumerate() {
        let list: Vec<String> = texts.iter().map(|text| format!("\"{text}\"")).collect();
        let list = list.join(", ");
        lists += &format!("    let l{index}: Vec<String> = [{list}]; show(l{index});\n");
    }
    let source = format!(
        r#"module nearest;
use std::num::*;
use core::intrinsics::to_bits;
fn show(texts: Vec<String>) {{
    for t in texts {{
        let r: Result<real, ParseFloatError> = t.parse();
        print!("{{}}", to_bits(r.unwrap()));
    }}
}}
#[test] entity Tb {{}}
impl Tb {{ process {{
{lists}}} }}
"#
    );
    let out = run("nearest", &source);
    assert_eq!(out.len(), texts.len());
    for (text, bits) in texts.iter().zip(out) {
        let wanted: f64 = text.parse().unwrap();
        assert_eq!(bits, wanted.to_bits().to_string(), "{text}");
    }
}
