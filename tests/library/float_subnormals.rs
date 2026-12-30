//! IEEE-754 floats in std (owner, 2026-12-03): subnormals always (gradual
//! underflow, no flush to zero), and `Rounding`'s five modes — `Nearest`,
//! `Truncate`, `Ceil`, `Floor`, `NearestAway` — with IEEE overflow per mode.
//! Expected bits are binary32/binary16 results (Python's `struct`, IEEE).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_float_subnormals_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).replace('\n', "")
}

#[test]
fn binary32_has_subnormals() {
    // Each result against the binary32 its bits name, by IEEE `==`.
    let out = run(
        "subnormals",
        r#"module m;
use std::float::float;
fn f(bits: [Logic; 32]) -> float<32, 23> { return float<32, 23>(bits); }
#[test] entity Tb {}
impl Tb { process {
    // 2^-149, 3 * 2^-149, 2^-126 and 1.5 * 2^-126.
    let tiny: float<32, 23> = f("00000000000000000000000000000001");
    let three_tiny: float<32, 23> = f("00000000000000000000000000000011");
    let least_normal: float<32, 23> = f("00000000100000000000000000000000");
    let one_and_half: float<32, 23> = f("00000000110000000000000000000000");
    let half: float<32, 23> = float<32, 23>(0.5);
    let two: float<32, 23> = float<32, 23>(2.0);
    let eight: float<32, 23> = float<32, 23>(8.0);
    let below: float<32, 23> = least_normal * half;
    print!("<{} {} {}>", below == f("00000000010000000000000000000000"),
        below * two == least_normal, tiny + three_tiny == f("00000000000000000000000000000100"));
    print!("<{} {} {}>", least_normal / eight == f("00000000000100000000000000000000"),
        one_and_half - least_normal == below, tiny.sqrt() == f("00011010001101010000010011110011"));
    print!("<{} {} {}>", tiny.is_zero(), real(tiny) > 0.0, real(tiny) * 4.0 == real(tiny + three_tiny));
    print!("<{}>", (tiny * half).is_zero());
} }
"#,
    );
    assert!(
        out.contains("<true true true><true true true><false true true><true>"),
        "{out}"
    );
}

#[test]
fn resize_rounds_in_every_mode() {
    // Each result against the binary16 its bits name, by IEEE `==`.
    let out = run(
        "rounding",
        r#"module m;
use std::float::float;
use std::fixed::{ufixed, sfixed};
use std::numeric::{Rounding, Overflow};
fn h(x: float<32, 23>, r: Rounding, bits: [Logic; 16]) -> Bool {
    let expected: float<16, 10> = float<16, 10>(bits);
    return float<16, 10>::resize(x, r) == expected;
}
#[test] entity Tb {}
impl Tb { process {
    // 1 + 0.75 step of binary16, its negation, a tie (1 + 0.5 step), and
    // values past binary16's largest (65504).
    let z: float<32, 23> = float<32, 23>(1.000732421875);
    let n: float<32, 23> = float<32, 23>(0.0 - 1.000732421875);
    let t: float<32, 23> = float<32, 23>(1.00048828125);
    let big: float<32, 23> = float<32, 23>(70000.0);
    let nbig: float<32, 23> = float<32, 23>(0.0 - 70000.0);
    let one: [Logic; 16] = "0011110000000000";
    let next: [Logic; 16] = "0011110000000001";
    let minus_one: [Logic; 16] = "1011110000000000";
    let minus_next: [Logic; 16] = "1011110000000001";
    let inf: [Logic; 16] = "0111110000000000";
    let most: [Logic; 16] = "0111101111111111";
    let minus_inf: [Logic; 16] = "1111110000000000";
    let minus_most: [Logic; 16] = "1111101111111111";
    print!("<{} {} {} {} {}>", h(z, Rounding::Nearest, next), h(z, Rounding::Truncate, one),
        h(z, Rounding::Ceil, next), h(z, Rounding::Floor, one), h(z, Rounding::NearestAway, next));
    print!("<{} {} {} {} {}>", h(n, Rounding::Nearest, minus_next), h(n, Rounding::Truncate, minus_one),
        h(n, Rounding::Ceil, minus_one), h(n, Rounding::Floor, minus_next),
        h(n, Rounding::NearestAway, minus_next));
    print!("<{} {}>", h(t, Rounding::Nearest, one), h(t, Rounding::NearestAway, next));
    print!("<{} {} {} {}>", h(big, Rounding::Nearest, inf), h(big, Rounding::Truncate, most),
        h(big, Rounding::Ceil, inf), h(big, Rounding::Floor, most));
    print!("<{} {}>", h(nbig, Rounding::Ceil, minus_most), h(nbig, Rounding::Floor, minus_inf));
    let x: ufixed<8, 4> = ufixed<8, 4>(2.3125);
    let y: sfixed<8, 4> = sfixed<8, 4>(0.0 - 2.3125);
    print!("<{} {} {}>", ufixed<6, 2>::resize(x, Overflow::Saturate, Rounding::Ceil),
        ufixed<6, 2>::resize(x, Overflow::Saturate, Rounding::Floor),
        ufixed<6, 2>::resize(x, Overflow::Saturate, Rounding::NearestAway));
    print!("<{} {}>", sfixed<6, 2>::resize(y, Overflow::Saturate, Rounding::Ceil),
        sfixed<6, 2>::resize(y, Overflow::Saturate, Rounding::Floor));
} }
"#,
    );
    assert!(
        out.contains(
            "<true true true true true><true true true true true><true true>\
             <true true true true><true true><2.5 2.25 2.25><-2.25 -2.5>"
        ),
        "{out}"
    );
}
