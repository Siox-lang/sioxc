//! One constant folder: the checker, elaboration and IR lowering fold every
//! constant form through the shared evaluator, so a generate branch, an IR
//! constant and the native run agree on the same expression
//! (compiler-foundations §3).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_ocf_{name}_{}", std::process::id()));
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

/// Every value on the `name ...` line equals `expected`.
fn assert_values(lines: &[String], name: &str, expected: &str, count: usize) {
    let line = lines
        .iter()
        .find(|line| line.split(' ').next() == Some(name))
        .unwrap_or_else(|| panic!("no `{name}` line in {lines:?}"));
    let values: Vec<&str> = line.split(' ').skip(1).collect();
    assert!(
        values.len() == count && values.iter().all(|v| *v == expected),
        "{name}: expected {expected} {count} times, printed {line}"
    );
}

/// Untyped literal arithmetic past `i128` (a testbench `let`, a hardware
/// initializer) is the shared evaluator's exact number, wrapped at the
/// target's width like the constant and the runtime product.
#[test]
fn literal_arithmetic_past_i128_is_the_evaluators_number() {
    let source = r#"module literal_arithmetic;

use std::bits::{unsigned, signed};

pub const C: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 + 7;
pub const N: signed<200> = 0 - 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 - 3;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { y: unsigned<200> out, z: signed<200> out, g: Bit out }
impl Top {
    let h: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 + 7;
    let k: signed<200> = 0 - 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 - 3;
    y = h;
    z = k;
    if C == 1461501637330902918203684832716283019655932477447 {
        let leaf: Leaf = {};
        g = leaf.val;
    } else {
        g = '0';
    }
}

#[test] entity Probe {}
impl Probe {
    let y: unsigned<200>;
    let z: signed<200>;
    let g: Bit;
    let top: Top = { .y = y, .z = z, .g = g };
    let a: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
    let b: signed<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
    run: process {
        await 1ns;
        let t: unsigned<200> = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 + 7;
        let s: signed<200> = 0 - 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF * 0x1_0000 - 3;
        let r: unsigned<200> = a * 0x1_0000 + 7;
        let q: signed<200> = 0 - b * 0x1_0000 - 3;
        print!("u {} {} {} {}", C, y, t, r);
        print!("s {} {} {} {}", N, z, s, q);
        print!("g {}", g);
        finish();
    }
}
"#;
    let (dir, _) = compile("litarith", source);
    let lines = run(&dir);
    assert_values(
        &lines,
        "u",
        "1461501637330902918203684832716283019655932477447",
        4,
    );
    assert_values(
        &lines,
        "s",
        "-1461501637330902918203684832716283019655932477443",
        4,
    );
    assert_values(&lines, "g", "'1'", 1);
}
