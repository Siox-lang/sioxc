//! Untyped literal arithmetic is exact past 2^127 in every position — a
//! constant, a testbench `let`, a hardware driver — and a packed constant
//! divided by zero folds to 0 where it is evaluated, while one that is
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

const DIVIDE_BY_ZERO: &str = r#"module wide_div_zero;

use std::bits::{unsigned, signed};

pub const UA: unsigned<8> = 200;
pub const UH: unsigned<8> = 128;
// `UH + UH` wraps to 0: no constant zero divisor for the checker to reject.
pub const UDIV: unsigned<8> = UA / (UH + UH);
pub const UREM: unsigned<8> = UA % (UH + UH);
pub const SA: signed<8> = -100;
pub const SH: signed<8> = -128;
pub const SDIV: signed<8> = SA / (SH + SH);
pub const SREM: signed<8> = SA % (SH + SH);

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { u: Bit out, s: Bit out }
impl Top {
    if UDIV == 0 and UREM == 0 { let c_u: Leaf = {}; u = c_u.val; } else { u = '0'; }
    if SDIV == 0 and SREM == 0 { let c_s: Leaf = {}; s = c_s.val; } else { s = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let u: Bit; let s: Bit;
    let top: Top = { .u = u, .s = s };
    process { await 1ns; print!("gen {}{}\n", u, s); }
}
"#;

#[test]
fn packed_constant_division_by_zero_folds_to_zero_and_stops_at_run_time() {
    let (dir, compilation) = compile("divzero", DIVIDE_BY_ZERO);
    // Elaboration folded the constants: each generate branch was placed.
    let hierarchy = compilation.hierarchy.as_ref().unwrap();
    let top = hierarchy
        .instances
        .iter()
        .find(|instance| instance.entity == "Top")
        .expect("Top instance");
    let placed: Vec<&str> = top
        .children
        .iter()
        .map(|child| hierarchy.instances[child.0 as usize].name.as_str())
        .collect();
    assert!(
        placed.contains(&"c_u") && placed.contains(&"c_s"),
        "{placed:?}"
    );
    assert_values(&run(&dir), &[("gen", "'1''1'")]);
    let values = "let ua: unsigned<8> = UA; let uh: unsigned<8> = UH;
        let sa: signed<8> = SA; let sh: signed<8> = SH;";
    let divisions = [
        ("udiv", "ua / (uh + uh)"),
        ("urem", "ua % (uh + uh)"),
        ("sdiv", "sa / (sh + sh)"),
        ("srem", "sa % (sh + sh)"),
        ("constant", "UDIV"),
    ];
    for (name, division) in divisions {
        let (constants, _) = DIVIDE_BY_ZERO.split_once("entity Leaf").unwrap();
        let source = format!(
            "{constants}#[test] entity Probe {{}}
impl Probe {{ {values} process {{ print!(\"after {{}}\", {division}); }} }}"
        );
        let (dir, _) = compile(name, &source);
        let output = std::process::Command::new(dir.join("test.bin"))
            .output()
            .unwrap();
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
