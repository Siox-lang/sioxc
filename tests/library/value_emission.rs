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
    let directory =
        std::env::temp_dir().join(format!("siox_value_emission_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join(format!("{name}.siox")), source),
            emit,
        )
        // What a process costs is measured, not the copy a group has of it.
        .with_groups(false)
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
/// and `sx_process_*`, and never calls the object ABI's `sx_settle` or its
/// accessors.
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
        .join(format!("siox_value_emission_settle_{}", std::process::id()))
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
    for name in ["sx_settle", "sx_set_word", "sx_set", "sx_read"] {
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
        .join(format!("siox_value_emission_narrow_{}", std::process::id()))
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
    for (width, budgets) in [(8, [80, 60]), (256, [205, 95])] {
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
/// selection, and `not` fewer steps than any other table. The hardware's
/// inputs start at all `'U'`, so their codes are read too.
#[test]
fn the_cheapest_operators_stay_cheap() {
    for (operation, width, budgets) in [
        ("not x", 8, [20, 13]),
        ("not x", 256, [20, 13]),
        ("x + z", 8, [25, 13]),
        ("x + z", 256, [95, 13]),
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

/// What the compiler emits for the hardware process `body` of an entity with
/// `ports` beyond `copy`: IR values, and LLVM instructions before LLVM's
/// passes.
fn process_cost(ports: &str, body: &str, copy: &str) -> [usize; 2] {
    let cost = |body: &str| {
        let name =
            format!("process_{ports}_{body}").replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let source = format!(
            "module cost;\n\
             use std::bits::unsigned;\n\
             use std::logic::{{Bit, Logic, ClockLike}};\n\
             entity E {{ clk: Bit in, i: integer<0..7> in, v: Logic in, {ports} }}\n\
             impl E {{ process {{ {body} }} }}\n"
        );
        let design = compile(&name, &source, Emit::Ir);
        let ir = siox::llvm::emit_module_ir(&design).unwrap();
        let start = ir.find("define internal i8 @sx.process.0(").unwrap();
        let body = &ir[start..];
        let instructions = instructions(&body[..body.find("\n}").unwrap()]);
        [design.process_ir.values.len(), instructions]
    };
    let ([values, instructions], [copy_values, copy_instructions]) = (cost(body), cost(copy));
    [values - copy_values, instructions - copy_instructions]
}

/// An element write at a run-time position (`y[i] = v`) on a vector whose
/// codes fit two words is one masked write of the codes: an element's bits
/// lie a group apart, so one mask moved to the position and one placed code
/// cover all four groups. Each plane written apart, with the companion split
/// into its groups and joined again, it emitted 73 IR values and 104 LLVM
/// instructions beyond a copy, which LLVM's passes left at 40 machine
/// instructions; now 14 of them, and of the IR values and LLVM instructions
/// left, about half check the index.
#[test]
fn a_run_time_element_write_is_one_masked_write_of_the_codes() {
    for (ports, body, copy, [values, instructions]) in [
        (
            "a: unsigned<8> in, y: unsigned<8> out",
            "y = a; y[i] = v;",
            "y = a;",
            [44, 50],
        ),
        (
            "a: unsigned<32> in, y: unsigned<32> out",
            "y = a; y[i] = v;",
            "y = a;",
            [44, 50],
        ),
        (
            "y: unsigned<8> out",
            "if clk.rising() { y[i] = v; }",
            "if clk.rising() { y = y; }",
            [40, 52],
        ),
        (
            "a: [Logic; 8] in, y: [Logic; 8] out",
            "y = a; y[i] = v;",
            "y = a;",
            [32, 42],
        ),
    ] {
        let [value_cost, cost] = process_cost(ports, body, copy);
        assert!(
            value_cost <= values && cost <= instructions,
            "`{body}` on {ports} takes {value_cost} IR values and {cost} instructions \
             beyond a copy, over {values} and {instructions}"
        );
    }
}

/// A vector local that only ever holds known elements keeps no codes beside
/// it: numbers, arithmetic on them and a `'1'` written to an element have
/// none. One written an element of unknown code keeps them. Std's bit
/// counts kept codes for each of their locals, most of what they emitted.
#[test]
fn a_vector_local_of_known_elements_keeps_no_codes() {
    let design = compile(
        "known_locals",
        "module known;\n\
         use std::bits::unsigned;\n\
         use std::logic::Logic;\n\
         entity E { k: integer<0..7> in, v: Logic in, y: unsigned<8> out, z: unsigned<8> out }\n\
         impl E {\n\
         \x20   process { let s: unsigned<8> = 3; s = (s << 2) + s; s[k] = '1'; y = s; }\n\
         \x20   process { let t: unsigned<8> = 0; t[k] = v; z = t; }\n\
         }\n",
        Emit::Ir,
    );
    let known = |name: &str| {
        let locals = design
            .process_ir
            .processes
            .iter()
            .flat_map(|process| &process.locals)
            .filter(|local| local.name == name)
            .collect::<Vec<_>>();
        assert_eq!(locals.len(), 1, "{name}");
        locals[0].known
    };
    assert!(known("s"), "`s` is only ever written known elements");
    assert!(!known("t"), "`t` is written an element of unknown code");
}

/// A logic type of the source's own, with tables unlike std's: `'Z'`
/// dominates `and`, `'X'` dominates `or`, and `not` swaps `'X'` and `'Z'`.
const OWN_LOGIC: &str = "use core::ops::LogicEncoding;\n\
    enum Q { 'X' = 7, '0' = 3, '1' = 10, 'Z' = 12 }\n\
    impl LogicEncoding for Q {\n\
    \x20   fn to_bool() -> Bool { return self == '1'; }\n\
    \x20   fn is_binary() -> Bool { return self == '0' or self == '1'; }\n\
    \x20   fn is_high_impedance() -> Bool { return self == 'Z'; }\n\
    \x20   fn to_x01() -> Q { if self == 'Z' { return 'X'; } return self; }\n\
    }\n\
    impl And<Q, Q> for Q {\n\
    \x20   fn and(rhs: Q) -> Q {\n\
    \x20       if self == 'Z' or rhs == 'Z' { return 'Z'; }\n\
    \x20       if self == 'X' or rhs == 'X' { return 'X'; }\n\
    \x20       if self == '1' and rhs == '1' { return '1'; }\n\
    \x20       return '0';\n\
    \x20   }\n\
    }\n\
    impl Or<Q, Q> for Q {\n\
    \x20   fn or(rhs: Q) -> Q {\n\
    \x20       if self == 'X' or rhs == 'X' { return 'X'; }\n\
    \x20       if self == '1' or rhs == '1' { return '1'; }\n\
    \x20       if self == 'Z' or rhs == 'Z' { return 'Z'; }\n\
    \x20       return '0';\n\
    \x20   }\n\
    }\n\
    impl Not<Q> for Q {\n\
    \x20   fn not() -> Q {\n\
    \x20       if self == '0' { return '1'; }\n\
    \x20       if self == '1' { return '0'; }\n\
    \x20       if self == 'X' { return 'Z'; }\n\
    \x20       return 'X';\n\
    \x20   }\n\
    }\n";

/// What the compiler emits for the hardware driver `y = operation` over
/// values of the array type `ty` beyond a copy: IR values, and LLVM
/// instructions before LLVM's passes.
fn array_cost(ty: &str, operation: &str) -> [usize; 2] {
    let cost = |operation: &str| {
        let name = format!(
            "array_{}_{}",
            ty.replace(|c: char| !c.is_ascii_alphanumeric(), "_"),
            operation.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
        );
        let source = format!(
            "module cost;\n\
             use std::bits::unsigned;\n\
             {OWN_LOGIC}\
             entity E {{ x: {ty} in, z: {ty} in, y: {ty} out }}\n\
             impl E {{ y = {operation}; }}\n\
             #[test]\n\
             entity T {{}}\n\
             impl T {{\n\
             \x20   let x: {ty};\n\
             \x20   let z: {ty};\n\
             \x20   let y: {ty};\n\
             \x20   let dut: E = {{ .x = x, .z = z, .y = y }};\n\
             \x20   check: process {{ x = y; z = y; await 1ns; }}\n\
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
        let instructions = (0..).map_while(body).sum::<usize>() - body(0).unwrap();
        [design.process_ir.values.len(), instructions]
    };
    let ([values, instructions], [copy_values, copy_instructions]) = (cost(operation), cost("x"));
    [values - copy_values, instructions - copy_instructions]
}

/// An operator on an array of a logic enum, whose elements keep their codes
/// in fields of one signal, is one truth table over all of them: each bit of
/// a result's code is a sum of products over the bits of the operands' codes,
/// which lie side by side at the field's stride, or a group apart in arrays
/// of vectors. Its cost does not grow with the elements. Inlined element by
/// element, std's scalar `xnor` took 99 machine instructions beyond a copy
/// over three elements and 603 over sixteen (1,134 IR values, 71 an
/// element; the table is 39), `not` of a `[[Logic; 3]; 2]` 78, and an array
/// of a user's own logic type had std's tables, not its own.
#[test]
fn an_operator_on_an_array_of_a_logic_enum_is_one_table() {
    for (ty, operation, [values, instructions]) in [
        ("[Logic; 3]", "x xnor z", [45, 30]),
        ("[Logic; 3]", "not x", [28, 16]),
        ("[Logic; 3]", "(not x) and z", [62, 40]),
        ("[Logic; 16]", "x xnor z", [45, 30]),
        ("[Logic; 16]", "x nand z", [48, 30]),
        ("[Logic; 16]", "not x", [28, 16]),
        ("[[Logic; 4]; 2]", "not x", [50, 30]),
        ("[Q; 8]", "x and z", [32, 24]),
        ("[Q; 8]", "not (x or z)", [70, 42]),
        ("[unsigned<4>; 4]", "x xor z", [44, 28]),
        ("[unsigned<4>; 4]", "not x", [28, 16]),
    ] {
        let [value_cost, cost] = array_cost(ty, operation);
        assert!(
            value_cost <= values && cost <= instructions,
            "{operation} over {ty} takes {value_cost} IR values and {cost} instructions, \
             over {values} and {instructions}"
        );
    }
}

/// What the compiler emits for a testbench's `y = operation` over values of
/// the array type `ty` beyond a copy: IR values, and LLVM instructions
/// before LLVM's passes.
fn testbench_array_cost(ty: &str, operation: &str) -> [usize; 2] {
    let cost = |operation: &str| {
        let name = format!(
            "testbench_{}_{}",
            ty.replace(|c: char| !c.is_ascii_alphanumeric(), "_"),
            operation.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
        );
        let source = format!(
            "module cost;\n\
             use std::bits::unsigned;\n\
             {OWN_LOGIC}\
             #[test]\n\
             entity T {{}}\n\
             impl T {{\n\
             \x20   let x: {ty};\n\
             \x20   let z: {ty};\n\
             \x20   let y: {ty};\n\
             \x20   check: process {{ await 1ns; y = {operation}; await 1ns; }}\n\
             }}\n"
        );
        let design = compile(&name, &source, Emit::TestExecutable);
        let ir = siox::llvm::emit_module_ir(&design).unwrap();
        let start = ir.find("define internal i8 @sx.process.0(").unwrap();
        let body = &ir[start..];
        let instructions = instructions(&body[..body.find("\n}").unwrap()]);
        [design.process_ir.values.len(), instructions]
    };
    let ([values, instructions], [copy_values, copy_instructions]) = (cost(operation), cost("x"));
    [values - copy_values, instructions - copy_instructions]
}

/// A testbench applies an operator on an array of a logic enum through the
/// same table as hardware, from the same `LogicEncoding`: one sum of products
/// per code bit over all elements at once. Element by element, std's scalar
/// `xnor` over sixteen `Logic` took 1,547 IR values beyond a copy, 128 LLVM
/// instructions and 747 machine instructions (now 29, 20 and 21), `not`
/// 417 IR values (now 16), and `not` of an array of vectors failed to
/// compile.
#[test]
fn a_testbench_operator_on_an_array_of_a_logic_enum_is_one_table() {
    for (ty, operation, [values, instructions]) in [
        ("[Logic; 3]", "x xnor z", [34, 36]),
        ("[Logic; 16]", "x xnor z", [34, 30]),
        ("[Logic; 16]", "not x", [20, 16]),
        ("[Logic; 16]", "(not x) and z", [48, 36]),
        ("[Q; 8]", "not (x or z)", [50, 52]),
        ("[unsigned<4>; 3]", "not x", [20, 20]),
        ("[unsigned<4>; 3]", "x xor z", [32, 34]),
    ] {
        let [value_cost, cost] = testbench_array_cost(ty, operation);
        assert!(
            value_cost <= values && cost <= instructions,
            "a testbench's `{operation}` on {ty} takes {value_cost} IR values and {cost} \
             instructions beyond a copy, over {values} and {instructions}"
        );
    }
}

/// What an operator on an array of a logic enum emits grows with the bits
/// of a code and the planes they make, not with the elements: the IR values
/// of sixty-four elements are those of four, in either engine. Element by
/// element, a testbench's `xnor` took 455, 1,547 and 5,915 over 4, 16 and
/// 64 elements; the table takes 29 (39 in hardware) at any count.
#[test]
fn an_array_operator_emits_as_much_for_any_number_of_elements() {
    for operation in ["x xnor z", "not x", "(not x) and z"] {
        for cost in [array_cost, testbench_array_cost] {
            let [few, some, many] = [4, 16, 64].map(|n| cost(&format!("[Logic; {n}]"), operation));
            assert_eq!(few[0], some[0], "IR values of `{operation}` over 4 and 16");
            assert_eq!(
                some[0], many[0],
                "IR values of `{operation}` over 16 and 64"
            );
        }
    }
}

/// A literal operand of an operator on an array of vectors (`m and ["1111",
/// "1XZ0"]`) is stored as the array keeps it, one constant of their codes,
/// and the operator is one table over all elements: what it emits does not
/// grow with them. Element by element, `and` with a literal of strings
/// emitted 55 IR values beyond a copy over two `unsigned<4>` and 226 over
/// eight, and `xor` with numbers 38 and 158.
#[test]
fn a_literal_operand_of_an_array_of_vectors_is_one_table() {
    let literal = |elements: &[&str], count: usize| {
        let elements = elements.iter().cycle().take(count).copied();
        format!("[{}]", elements.collect::<Vec<_>>().join(", "))
    };
    for (operator, spelled, [values, instructions]) in [
        ("and", &["\"1111\"", "\"1XZ0\""][..], [34, 18]),
        ("xor", &["unsigned<4>(15)", "unsigned<4>(5)"][..], [34, 18]),
    ] {
        let [few, many] = [2, 8].map(|count| {
            let ty = format!("[unsigned<4>; {count}]");
            array_cost(&ty, &format!("x {operator} {}", literal(spelled, count)))
        });
        assert_eq!(few[0], many[0], "IR values of `{operator}` on {spelled:?}");
        assert!(
            many[0] <= values && many[1] <= instructions,
            "`{operator}` on {spelled:?} takes {many:?}, over {values} and {instructions}"
        );
    }
}

/// LLVM instructions of the hardware processes of `y: unsigned<width>` with
/// `drivers` concurrent drivers, each `if e { x } else { "ZZ..Z" }`, beyond
/// those of one.
fn resolved_cost(width: u32, drivers: usize) -> usize {
    let cost = |drivers: usize| {
        let ports = (0..drivers)
            .map(|k| format!("e{k}: Bit in, x{k}: unsigned<{width}> in, "))
            .collect::<String>();
        let z = "Z".repeat(width as usize);
        let writes = (0..drivers)
            .map(|k| format!("y = if e{k} == '1' {{ x{k} }} else {{ \"{z}\" }}; "))
            .collect::<String>();
        let locals = (0..drivers)
            .map(|k| format!("let e{k}: Bit; let x{k}: unsigned<{width}>; "))
            .collect::<String>();
        let bindings = (0..drivers)
            .map(|k| format!(".e{k} = e{k}, .x{k} = x{k}, "))
            .collect::<String>();
        let stimulus = (0..drivers)
            .map(|k| format!("x{k} = y; e{k} = '1'; "))
            .collect::<String>();
        let source = format!(
            "module resolved;\n\
             use std::bits::unsigned;\n\
             entity E {{ {ports}y: unsigned<{width}> out }}\n\
             impl E {{ {writes}}}\n\
             #[test]\n\
             entity T {{}}\n\
             impl T {{\n\
             \x20   {locals}let y: unsigned<{width}>;\n\
             \x20   let dut: E = {{ {bindings}.y = y }};\n\
             \x20   check: process {{ {stimulus}await 1ns; }}\n\
             }}\n"
        );
        let design = compile(
            &format!("resolved_{width}_{drivers}"),
            &source,
            Emit::TestExecutable,
        );
        let ir = siox::llvm::emit_module_ir(&design).unwrap();
        let body = |start: usize| {
            let body = &ir[start..];
            instructions(&body[..body.find("\n}").unwrap()])
        };
        // The stimulus is one process; every other one drives hardware, in
        // a function of its own or in the body it shares. The entry of a
        // shared body only hands it its signals.
        let stimulus = ir.find("define internal i8 @sx.process.0(").unwrap();
        (ir.match_indices("define internal i8 @sx.process."))
            .filter(|(start, _)| !ir[*start..].starts_with("define internal i8 @sx.process.run."))
            .map(|(start, _)| body(start))
            .sum::<usize>()
            - body(stimulus)
    };
    cost(drivers) - cost(1)
}

/// Several drivers of a vector resolve through its enum's `Resolve` table
/// over the groups of their codes, every element at once: a fixed cost per
/// further driver, whatever the width. Element by element, through a lookup
/// indexed by both codes, a second driver took 270 machine instructions at 4
/// elements and 4,019 at 64, each contribution a temporary signal. The codes
/// of the driver's input, which starts at all `'U'`, are part of it.
#[test]
fn resolved_drivers_are_one_table_over_the_groups() {
    for (width, drivers, budget) in [(4, 2, 195), (64, 2, 195), (4, 3, 340), (64, 3, 340)] {
        let cost = resolved_cost(width, drivers);
        assert!(
            cost <= budget,
            "{drivers} drivers of {width} elements take {cost} instructions, over {budget}"
        );
    }
}
