//! The `real` functions of `std::math`, against Rust's of the same name.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_real_math_{}", std::process::id()));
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

type Function = (&'static str, fn(f64) -> f64);
type PairFunction = (&'static str, fn(f64, f64) -> f64);

const FUNCTIONS: [Function; 16] = [
    ("tan", f64::tan),
    ("asin", f64::asin),
    ("acos", f64::acos),
    ("atan", f64::atan),
    ("sinh", f64::sinh),
    ("cosh", f64::cosh),
    ("tanh", f64::tanh),
    ("ln", f64::ln),
    ("log10", f64::log10),
    ("log2", f64::log2),
    ("cbrt", f64::cbrt),
    ("trunc", f64::trunc),
    ("fract", f64::fract),
    ("signum", f64::signum),
    ("to_degrees", f64::to_degrees),
    ("to_radians", f64::to_radians),
];
const PAIRS: [PairFunction; 2] = [("atan2", f64::atan2), ("hypot", f64::hypot)];

/// Zeros of both signs, the infinities, NaN, the ends of the domains of `asin`
/// and `ln`, exact cubes and powers, and a value near the largest.
const VALUES: [&str; 19] = [
    "0.0",
    "-0.0",
    "1.0",
    "-1.0",
    "0.5",
    "-0.5",
    "1.5",
    "-2.75",
    "8.0",
    "-27.0",
    "1000.0",
    "0.001",
    "3.141592653589793",
    "-710.0",
    "1.0 / zero",
    "-1.0 / zero",
    "zero / zero",
    "big",
    "1.0 / big",
];

fn value(text: &str) -> f64 {
    match text {
        "1.0 / zero" => f64::INFINITY,
        "-1.0 / zero" => f64::NEG_INFINITY,
        "zero / zero" => f64::NAN,
        "big" => 2f64.powi(1000),
        "1.0 / big" => 2f64.powi(-1000),
        text => text.parse().unwrap(),
    }
}

/// The same word, or a NaN on both sides: its bits are not specified. A
/// function of the C library may be off in its last bit from the one Rust has
/// (`cbrt` is, with glibc); the others may not.
fn assert_same(name: &str, operands: &[&str], printed: &str, wanted: f64) {
    let exact = ["trunc", "fract", "signum", "to_degrees", "to_radians"].contains(&name);
    let got = f64::from_bits(printed.parse().unwrap());
    let off = got.to_bits().abs_diff(wanted.to_bits());
    assert!(
        off <= u64::from(!exact) || got.is_nan() && wanted.is_nan(),
        "{name}{operands:?}: {got:?}, not {wanted:?}"
    );
}

#[test]
fn real_functions_give_rusts_results() {
    let mut body = String::from("let zero: real = 0.0; let big: real = 1.0;\nfor k in 1..1000 { big = big * 2.0; }\nlet x: real; let y: real;\n");
    for x in VALUES {
        body += &format!("x = {x};\n");
        for (name, _) in FUNCTIONS {
            body += &format!("print!(\"{{}}\", to_bits({name}(x)));\n");
        }
    }
    for (x, y) in VALUES.iter().zip(VALUES.iter().rev()) {
        body += &format!("x = {x}; y = {y};\n");
        for (name, _) in PAIRS {
            body += &format!("print!(\"{{}}\", to_bits({name}(x, y)));\n");
        }
    }
    let out = run(
        "agree",
        &format!("module agree;\nuse std::math::*;\nuse core::intrinsics::to_bits;\n#[test] entity Tb {{}}\nimpl Tb {{ process {{\n{body}}} }}\n"),
    );
    let mut lines = out.iter();
    for x in VALUES {
        for (name, function) in FUNCTIONS {
            assert_same(name, &[x], lines.next().unwrap(), function(value(x)));
        }
    }
    for (x, y) in VALUES.iter().zip(VALUES.iter().rev()) {
        for (name, function) in PAIRS {
            assert_same(
                name,
                &[x, y],
                lines.next().unwrap(),
                function(value(x), value(y)),
            );
        }
    }
    assert_eq!(lines.next(), None);
}

/// `log` stays the natural logarithm, which `ln` names too.
#[test]
fn log_is_the_natural_logarithm() {
    let out = run(
        "logs",
        r#"module logs;
use std::math::*;
#[test] entity Tb {}
impl Tb { process { print!("{} {} {} {}", log(E), ln(E), log10(0.01), pow(2.0, 0.5)); } }
"#,
    );
    assert_eq!(out, ["1 1 -2 1.4142135623730951"]);
}
