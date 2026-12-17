//! LLVM emission builds each value once, whatever width its readers ask for.
//!
//! A digit-by-digit square root keeps `root` and `rest` across its unrolled
//! steps. Each step read the last one's state one bit wider than the step
//! before, and the emitter rebuilt a value's whole tree for every new width:
//! `std::math::sqrt` of a binary32 was 24k instructions in hardware, where its
//! 25 steps need a few hundred. Wide equality in a testbench also tested its
//! operands for unknowns one 4-bit element at a time.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str, emit: Emit) -> siox::ir::Design {
    let directory = std::env::temp_dir().join(format!("siox_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join(format!("{name}.siox")), source),
            emit,
        )
        .with_output(directory.join(name)),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    compilation.design.expect("digital IR")
}

/// The LLVM IR of a hardware entity computing an integer square root of an
/// `unsigned<width>` over `width - 1` unrolled steps.
fn root_ir(width: u32) -> String {
    let source = format!(
        "module roots;\n\
         use std::bits::unsigned;\n\
         fn root<T>(r: integer, format: T) -> integer {{\n\
         \x20   let rest: integer = r;\n\
         \x20   let root: integer = 0;\n\
         \x20   let one: integer = 1 << (2 * format::length - 2);\n\
         \x20   for k in 0..format::length - 1 {{\n\
         \x20       if rest >= root + one {{\n\
         \x20           rest = rest - (root + one);\n\
         \x20           root = (root >> 1) + one;\n\
         \x20       }} else {{\n\
         \x20           root = root >> 1;\n\
         \x20       }}\n\
         \x20       one = one >> 2;\n\
         \x20   }}\n\
         \x20   return root;\n\
         }}\n\
         entity E {{ x: unsigned<{width}> in, y: unsigned<{width}> out }}\n\
         impl E {{ y = unsigned<{width}>(root(integer(x), x)); }}\n"
    );
    let design = compile(&format!("root{width}"), &source, Emit::Ir);
    siox::llvm::emit_module_ir(&design).unwrap()
}

fn instructions(ir: &str) -> usize {
    ir.lines().filter(|line| line.starts_with("  ")).count()
}

/// Three times the steps is under four times the code: each step's state is
/// built once. Rebuilt per reader width it was eight times (1,752 to 13,880).
#[test]
fn an_unrolled_loop_builds_each_step_once() {
    let (few, many) = (instructions(&root_ir(16)), instructions(&root_ir(48)));
    assert!(
        many < 4 * few,
        "{few} instructions for 15 steps, {many} for 47"
    );
}

/// `one >> 2` shifts by a constant inside the width: no range check, which
/// was five more instructions per shift.
#[test]
fn a_constant_shift_has_no_range_check() {
    let ir = root_ir(16);
    assert!(ir.contains("ashr"), "the root shifts");
    // The range compare on two constants folds away as it is built; the
    // select it fed (`select i1 false, fill, shifted`) did not.
    assert!(
        !ir.contains("pv.shift.result"),
        "a constant shift amount was range-checked"
    );
}

/// The LLVM IR of a testbench comparing two `unsigned<width>` values.
fn equality_ir(width: u32) -> String {
    let source = format!(
        "module equality;\n\
         use std::bits::unsigned;\n\
         #[test]\n\
         entity T {{}}\n\
         impl T {{\n\
         \x20   let a: unsigned<{width}>;\n\
         \x20   let b: unsigned<{width}>;\n\
         \x20   check: process {{\n\
         \x20       a = 5; b = 5;\n\
         \x20       await 1ns;\n\
         \x20       assert!(a == b, \"equal\");\n\
         \x20   }}\n\
         }}\n"
    );
    let design = compile(&format!("equality{width}"), &source, Emit::TestExecutable);
    siox::llvm::emit_module_ir(&design).unwrap()
}

/// Whether either operand of `==` holds an unknown is tested on whole words:
/// the per-element test grows with the width, five compares per element.
#[test]
fn wide_equality_tests_unknowns_on_whole_words() {
    let elements = |ir: &str| ir.matches("icmp eq i4 ").count();
    let (narrow, wide) = (elements(&equality_ir(32)), elements(&equality_ir(128)));
    assert_eq!(
        narrow, wide,
        "{narrow} element compares at 32 bits, {wide} at 128"
    );
}
