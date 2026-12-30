//! An `if` on a compile-time constant in an inlined operator body builds only
//! the branch it takes.
//!
//! `signed`'s `>>` widens its sign fill with `if self::length > k { sign =
//! sign or (sign << k); }` for `k` up to 2048. Both arms of each such `if` were
//! lowered and selected between, so every shift of any width built
//! 4103-element vectors. Test builds lower those per element: one `signed<8>`
//! `a >> b` became 116k LLVM instructions, and `tests/library/operator_literals.rs`'s
//! `signed<65>` shifts took 42 s and 4.5 GB to compile.
//!
//! This lives here rather than in `ir`'s unit tests because the operator comes
//! from elaborated `std` source, which the in-module lowering helper does not
//! load.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// The widest value in the lowered IR of `y = a >> b` over `signed<width>`.
fn widest_shift_value(width: u32) -> u32 {
    let source = format!(
        "module m;\n\
         use std::bits::signed;\n\
         entity E {{ a: signed<{width}> in, b: signed<{width}> in, y: signed<{width}> out }}\n\
         impl E {{ y = a >> b; }}\n"
    );
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory("/virtual/shift.siox", &source),
            Emit::Ir,
        ));
    assert!(
        compilation.succeeded(),
        "lowering a signed<{width}> shift failed:\n{}",
        compilation.render_diagnostics()
    );
    let design = compilation.design.expect("digital IR");
    design
        .process_ir
        .values
        .iter()
        .filter_map(|value| value.bit_width)
        .max()
        .expect("the shift lowered to values")
}

/// The sign fill doubles only up to the operand's width, `width + 2^k - 1`
/// bits for the first `2^k >= width`: under four times it, where the untaken
/// doublings built 4103 bits for every width.
#[test]
fn signed_shift_builds_only_the_doublings_its_width_takes() {
    for width in [8, 65] {
        let widest = widest_shift_value(width);
        assert!(
            // An `integer` count takes 64 bits whatever the operand's width.
            widest <= 64.max(4 * width - 1),
            "a signed<{width}> shift built a {widest}-bit value: \
             a constant `if self::length > k` lowered both of its branches"
        );
    }
}

/// Compile `source`'s testbench, run it, and return the design.
#[cfg(feature = "llvm")]
fn run_testbench(name: &str, source: &str) -> siox::ir::Design {
    let directory = std::env::temp_dir().join(format!(
        "siox_constant_conditions_{name}_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let binary = directory.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && report.contains("1 passed"),
        "{report}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    compilation.design.expect("digital IR")
}

/// `std::float`'s `sqrt` keeps a 128-bit path behind `if f + f + 6 > 62`,
/// where `let f: integer = 0 - self::low;`. `f` is a constant nobody writes,
/// so a binary32 root decides that `if` at lowering. Built anyway, the path
/// put 12,584 `i512` uses into `float_sqrt_test`'s testbench; before process
/// `if`s on constants folded at all, it held 769k LLVM instructions.
#[cfg(feature = "llvm")]
#[test]
fn a_constant_let_decides_a_process_if() {
    let design = run_testbench(
        "constant_let",
        r#"module constant_let;
use std::float::float;
use std::math::sqrt;
#[test]
entity T {}
impl T {
    let a: float<32, 23>;
    check: process {
        a = float<32, 23>(2.0);
        await 1ns;
        assert!(integer(sqrt(a)) == 1068827891, "sqrt(2) is 0x3FB504F3");
    }
}
"#,
    );
    // Message strings are wide too; only numbers count.
    let widest = design
        .process_ir
        .values
        .iter()
        .filter(|value| !matches!(value.kind, siox::ir::ProcessValueKind::String(_)))
        .filter_map(|value| value.bit_width)
        .max()
        .unwrap_or(0);
    assert!(
        widest < 128,
        "a binary32 root built a {widest}-bit value behind a constant `if`"
    );
}

/// A `let` handed to a procedure that writes its parameter is no constant:
/// `if f > 62` must read the written value.
#[cfg(feature = "llvm")]
#[test]
fn a_written_let_stays_a_run_time_choice() {
    run_testbench(
        "written_let",
        r#"module written_let;
use std::bits::unsigned;
fn bump(target: integer) { target = 70; }
fn written(x: unsigned<8>) -> unsigned<8> {
    let f: integer = 2;
    bump(f);
    if f > 62 { return x + 2; }
    return x + 1;
}
#[test]
entity T {}
impl T {
    let x: unsigned<8>;
    check: process {
        x = 5;
        await 1ns;
        assert!(integer(written(x)) == 7, "a procedure writes its argument");
    }
}
"#,
    );
}
