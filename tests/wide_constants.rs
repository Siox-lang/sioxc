//! Untyped literal arithmetic is exact past 2^127 in every position — a
//! constant, a testbench `let`, a hardware driver — and a packed constant
//! divided by zero is an error, as an exact number's is, while a quotient
//! computed at run time stops the test (std's `Div` and `Rem`).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_wide_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("input.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test.bin")),
    );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    (dir, compilation)
}

/// Run the test binary and return its printed lines.
fn run(dir: &std::path::Path) -> Vec<String> {
    let output = std::process::Command::new(dir.join("test.bin"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
    stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Each `name v1 v2 ..` line printed every value equal to `expected`.
fn assert_values(lines: &[String], expected: &[(&str, &str)]) {
    for (name, value) in expected {
        let line = lines
            .iter()
            .find(|line| line.split(' ').next() == Some(name))
            .unwrap_or_else(|| panic!("no `{name}` line in {lines:?}"));
        let values: Vec<&str> = line.split(' ').skip(1).collect();
        assert!(
            !values.is_empty() && values.iter().all(|v| v == value),
            "{name}: expected {value}, printed {line}"
        );
    }
}

const CARRY: &str = r#"module wide_carry;

use std::bits::{unsigned, signed};

pub const A: unsigned<128> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
pub const B: signed<129> = 170141183460469231731687303715884105727 + 1;
pub const D: unsigned<129> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
pub const H: unsigned<200> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
pub const M: unsigned<200> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 3;
pub const W: unsigned<65> = 0xFFFF_FFFF_FFFF_FFFF + 1;

// Hardware drivers fold the same literal arithmetic.
entity Top { a: unsigned<128> out, b: signed<129> out, d: unsigned<129> out,
             h: unsigned<200> out, m: unsigned<200> out }
impl Top {
    a = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
    b = 170141183460469231731687303715884105727 + 1;
    d = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
    h = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
    m = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 3;
}

#[test] entity Probe {}
impl Probe {
    let ha: unsigned<128>; let hb: signed<129>; let hd: unsigned<129>;
    let hh: unsigned<200>; let hm: unsigned<200>;
    let top: Top = { .a = ha, .b = hb, .d = hd, .h = hh, .m = hm };
    // A typed operand computes the same value at run time.
    let u127: unsigned<129> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
    process {
        let a: unsigned<128> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
        let b: signed<129> = 170141183460469231731687303715884105727 + 1;
        let d: unsigned<129> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
        let h: unsigned<200> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF + 1;
        let m: unsigned<200> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 3;
        let w: unsigned<65> = 0xFFFF_FFFF_FFFF_FFFF + 1;
        await 1ns;
        print!("a {} {} {} {}\n", a, A, ha, u127 + 1);
        print!("b {} {} {}\n", b, B, hb);
        print!("d {} {} {}\n", d, D, hd);
        print!("h {} {} {}\n", h, H, hh);
        print!("m {} {} {}\n", m, M, hm);
        print!("w {} {}\n", w, W);
    }
}
"#;

#[test]
fn literal_arithmetic_keeps_its_carry_past_2_127() {
    let (dir, _) = compile("carry", CARRY);
    let lines = run(&dir);
    let two_127 = "170141183460469231731687303715884105728";
    assert_values(
        &lines,
        &[
            ("a", two_127),
            ("b", two_127),
            ("d", two_127),
            ("h", two_127),
            ("m", "510423550381407695195061911147652317181"),
            ("w", "18446744073709551616"),
        ],
    );
}

const PACKED: &str = "module wide_div_zero;
use std::bits::{unsigned, signed};
pub const UA: unsigned<8> = 200;
pub const UH: unsigned<8> = 128;
pub const SA: signed<8> = -100;
pub const SH: signed<8> = -128;
";

#[test]
fn packed_constant_division_by_zero_is_an_error() {
    // `UH + UH` wraps to 0.
    let source = format!(
        "{PACKED}pub const UDIV: unsigned<8> = UA / (UH + UH);
pub const UREM: unsigned<8> = UA % (UH + UH);
pub const SDIV: signed<8> = SA / (SH + SH);
pub const SREM: signed<8> = SA % (SH + SH);
"
    );
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("input.siox", source), Emit::Metadata),
    );
    let text = compilation.render_diagnostics();
    assert_eq!(
        text.matches("division by a constant zero").count(),
        4,
        "{text}"
    );
}

#[test]
fn packed_division_by_zero_stops_at_run_time() {
    let values = "let ua: unsigned<8> = UA; let uh: unsigned<8> = UH;
        let sa: signed<8> = SA; let sh: signed<8> = SH;";
    let divisions = [
        ("udiv", "ua / (uh + uh)"),
        ("urem", "ua % (uh + uh)"),
        ("sdiv", "sa / (sh + sh)"),
        ("srem", "sa % (sh + sh)"),
    ];
    for (name, division) in divisions {
        let source = format!(
            "{PACKED}#[test] entity Probe {{}}
impl Probe {{ {values} process {{ print!(\"after {{}}\", {division}); }} }}"
        );
        let (dir, _) = compile(name, &source);
        let output = std::process::Command::new(dir.join("test.bin"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success()
                && text.contains("division by zero")
                // A report quotes the line that divides, which prints it.
                && !text.lines().any(|line| line.starts_with("after ")),
            "{name}: {text}"
        );
    }
}
