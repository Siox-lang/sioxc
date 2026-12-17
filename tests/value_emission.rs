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

/// A test executable's runtime drives the design through `sx_reset_test`
/// and `sx_process_*`. The object ABI's `sx_settle` and its `sx_comb_*`
/// copies of every combinational driver were built and linked anyway: about
/// half of every test program, never run.
#[test]
fn a_test_executable_leaves_out_the_object_abi() {
    let source = "module settle;\n\
                  use std::bits::unsigned;\n\
                  entity E { a: unsigned<8> in, y: unsigned<8> out }\n\
                  impl E { y = a + 1; }\n\
                  #[test]\n\
                  entity T {}\n\
                  impl T {\n\
                  \x20   let a: unsigned<8>;\n\
                  \x20   let y: unsigned<8>;\n\
                  \x20   let dut: E = { .a = a, .y = y };\n\
                  \x20   check: process {\n\
                  \x20       a = 4;\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(y == 5, \"incremented\");\n\
                  \x20   }\n\
                  }\n";
    compile("settle", source, Emit::TestExecutable);
    let binary = std::env::temp_dir()
        .join(format!("siox_settle_{}", std::process::id()))
        .join("settle");
    let output = std::process::Command::new(&binary).output().unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    // Whole names in the symbol table: the runtime's own
    // `sx_settle_resume_block` must not count as `sx_settle`.
    let bytes = std::fs::read(&binary).unwrap();
    let has = |name: &str| {
        let symbol = format!("\0{name}\0");
        (bytes.windows(symbol.len())).any(|window| window == symbol.as_bytes())
    };
    assert!(has("sx_reset_test"), "the runtime's entry points are kept");
    for name in ["sx_settle", "sx_comb_0", "sx_set_word", "sx_set", "sx_read"] {
        assert!(!has(name), "{name} is linked into a test executable");
    }
}

/// A function's result keeps the metavalues of what it returns. Below 64 bits
/// it was cut to its declared width by a logic `and` with ones, where only
/// `'U'` and `'X'` survive; wider results were sliced and kept them all.
#[test]
fn a_narrow_function_result_keeps_its_metavalues() {
    let source = "module narrow;\n\
                  use std::bits::unsigned;\n\
                  fn id(x: unsigned<8>) -> unsigned<8> { return x; }\n\
                  entity E { a: unsigned<8> in, y: unsigned<8> out }\n\
                  impl E { y = id(a); }\n\
                  #[test]\n\
                  entity T {}\n\
                  impl T {\n\
                  \x20   let a: unsigned<8> = 0;\n\
                  \x20   let y: unsigned<8>;\n\
                  \x20   let dut: E = { .a = a, .y = y };\n\
                  \x20   check: process {\n\
                  \x20       a[4] = 'L'; a[3] = 'Z'; a[2] = 'H'; a[1] = 'W'; a[0] = '-';\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(y[5] == '0' and y[4] == 'L' and y[3] == 'Z', \"0LZ\");\n\
                  \x20       assert!(y[2] == 'H' and y[1] == 'W' and y[0] == '-', \"HW-\");\n\
                  \x20   }\n\
                  }\n";
    compile("narrow", source, Emit::TestExecutable);
    let binary = std::env::temp_dir()
        .join(format!("siox_narrow_{}", std::process::id()))
        .join("narrow");
    let output = std::process::Command::new(&binary).output().unwrap();
    let output = String::from_utf8_lossy(&output.stdout);
    assert!(output.contains("1 passed"), "{output}");
}

/// `not` over 64 bits inverts whole bit planes, as `xor` does. Its
/// metavalue companion fell back to one selection per element. (Companions
/// exist only where a testbench can drive metavalues in.)
#[test]
fn a_wide_not_costs_no_more_than_a_wide_xor() {
    let ir = |name: &str, operation: &str| {
        let source = format!(
            "module wide;\n\
             use std::bits::unsigned;\n\
             entity E {{ x: unsigned<256> in, z: unsigned<256> in, y: unsigned<256> out }}\n\
             impl E {{ y = {operation}; }}\n\
             #[test]\n\
             entity T {{}}\n\
             impl T {{\n\
             \x20   let x: unsigned<256>;\n\
             \x20   let z: unsigned<256>;\n\
             \x20   let y: unsigned<256>;\n\
             \x20   let dut: E = {{ .x = x, .z = z, .y = y }};\n\
             \x20   check: process {{ x[0] = 'X'; await 1ns; assert!(y[0] == 'X', \"kept\"); }}\n\
             }}\n"
        );
        let design = compile(name, &source, Emit::TestExecutable);
        instructions(&siox::llvm::emit_module_ir(&design).unwrap())
    };
    let (inverted, combined) = (ir("wide_not", "not x"), ir("wide_xor", "x xor z"));
    assert!(
        inverted <= combined,
        "{inverted} instructions for not, {combined} for xor"
    );
}

/// LLVM instructions `operation` over `unsigned<width>` costs, as a hardware
/// driver and as a testbench statement, with metavalues able to reach it.
fn operation_cost(operation: &str, width: u32) -> [usize; 2] {
    let name = format!(
        "cost_{}_{width}",
        operation.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
    );
    let source = format!(
        "module cost;\n\
         use std::bits::unsigned;\n\
         impl BinaryOperator<\"implies\", unsigned, unsigned> for unsigned {{\n\
         \x20   attr precedence = 30;\n\
         \x20   fn apply(rhs: unsigned) -> unsigned {{ return (not self) or rhs; }}\n\
         }}\n\
         fn same(a: unsigned<{width}>, b: unsigned<{width}>) -> unsigned<{width}> {{\n\
         \x20   return (a and b) or ((not a) and (not b));\n\
         }}\n\
         entity E {{ x: unsigned<{width}> in, z: unsigned<{width}> in, y: unsigned<{width}> out }}\n\
         impl E {{ y = {operation}; }}\n\
         #[test]\n\
         entity T {{}}\n\
         impl T {{\n\
         \x20   let x: unsigned<{width}>;\n\
         \x20   let z: unsigned<{width}>;\n\
         \x20   let y: unsigned<{width}>;\n\
         \x20   let r: unsigned<{width}>;\n\
         \x20   let dut: E = {{ .x = x, .z = z, .y = y }};\n\
         \x20   check: process {{ x[0] = 'X'; await 1ns; r = {operation}; await 1ns; assert!(y::length == {width}, \"width\"); }}\n\
         }}\n"
    );
    let design = compile(&name, &source, Emit::TestExecutable);
    let ir = siox::llvm::emit_module_ir(&design).unwrap();
    let body = |process: usize| {
        let start = ir.find(&format!("define internal i8 @sx.process.{process}("))?;
        let body = &ir[start..];
        Some(instructions(&body[..body.find("\n}").unwrap()]))
    };
    // The stimulus is one process; every other one drives hardware.
    let stimulus = body(0).unwrap();
    [(0..).map_while(body).sum::<usize>() - stimulus, stimulus]
}

/// Every bitwise operator std declares for `unsigned`, and expressions a user
/// writes of them, cost what one truth table over their inputs does. Nothing
/// here names an operator the compiler treats on its own, so one added to std
/// is held to the same bound. One selection or lookup per element took 2,245
/// machine instructions for a testbench's 8-bit `and` and 74,693 for a
/// 256-bit one.
#[test]
fn any_bitwise_expression_costs_one_table() {
    let std = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/std/bits.siox"));
    let std = std.unwrap();
    let mut operations = std
        .lines()
        .filter_map(|line| line.strip_prefix("impl BinaryOperator<\""))
        .filter_map(|line| line.split_once("\", unsigned, unsigned> for unsigned"))
        .map(|(operator, _)| format!("x {operator} z"))
        .collect::<Vec<_>>();
    assert!(operations.len() >= 4, "{operations:?}");
    let more = ["not x", "x and z", "x or z", "x implies z", "same(x, z)"];
    operations.extend(more.map(String::from));
    for (width, budgets) in [(8, [100, 80]), (256, [245, 115])] {
        let copy = operation_cost("x", width);
        for operation in &operations {
            let cost = operation_cost(operation, width);
            for (index, engine) in ["hardware", "a testbench"].into_iter().enumerate() {
                let (cost, budget) = (cost[index] - copy[index], budgets[index]);
                assert!(
                    cost <= budget,
                    "{operation} over {width} bits takes {cost} instructions in {engine}, \
                     over {budget}"
                );
            }
        }
    }
}

/// Beyond a copy, an adder takes its operands' unknown tests and one
/// selection, and `not` fewer steps than any other table.
#[test]
fn the_cheapest_operators_stay_cheap() {
    for (operation, width, budgets) in [
        ("not x", 8, [25, 21]),
        ("not x", 256, [25, 21]),
        ("x + z", 8, [28, 28]),
        ("x + z", 256, [115, 34]),
    ] {
        let copy = operation_cost("x", width);
        let cost = operation_cost(operation, width);
        for index in 0..2 {
            let (cost, budget) = (cost[index] - copy[index], budgets[index]);
            assert!(
                cost <= budget,
                "{operation} over {width} bits takes {cost} instructions, over {budget}"
            );
        }
    }
}
