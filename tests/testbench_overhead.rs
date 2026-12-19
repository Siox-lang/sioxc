//! What a testbench statement costs in the LLVM IR the compiler emits, before
//! LLVM optimizes it, and that the cheaper forms behave as before.
//!
//! An assert built its constant message at run time with four calls, then
//! tested the result of `sx_runtime_assert(0, ...)`, which is always 1, and
//! went back to the statements after it: every check paid for its failure.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn directory(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "siox_testbench_overhead_{name}_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn compile(name: &str, source: &str) -> siox::compiler::Compilation {
    let directory = directory(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(directory.join(name)),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    compilation
}

/// The LLVM IR, before optimization, of the process labelled `label`.
fn process_ir(name: &str, source: &str, label: &str) -> String {
    let compilation = compile(name, source);
    let design = compilation.design.as_ref().expect("digital IR");
    let process = design
        .process_ir
        .processes
        .iter()
        .find(|process| {
            process
                .label
                .as_deref()
                .is_some_and(|name| name.ends_with(label))
        })
        .unwrap_or_else(|| panic!("no process {label}"));
    let module = siox::llvm::emit_module_ir(design).unwrap();
    let header = format!("@sx.process.{}(", process.id.0);
    let start = module
        .lines()
        .position(|line| line.starts_with("define") && line.contains(&header))
        .expect("the process function");
    module
        .lines()
        .skip(start)
        .take_while(|line| *line != "}")
        .collect::<Vec<_>>()
        .join("\n")
}

/// The instructions of a function's IR text.
fn instructions(ir: &str) -> Vec<&str> {
    ir.lines()
        .filter(|line| line.starts_with("  ") && !line.trim_start().starts_with(']'))
        .filter(|line| !line.trim_start().starts_with("i32 "))
        .collect()
}

/// A test entity whose `check` process waits, then runs `statements`.
fn testbench(module: &str, statements: &str) -> String {
    format!(
        "module {module};\n\
         #[test]\n\
         entity T {{}}\n\
         impl T {{\n\
         \x20   let a: integer = 3;\n\
         \x20   let b: integer = 3;\n\
         \x20   check: process {{\n\
         \x20       await 1ns;\n\
         {statements}\n\
         \x20   }}\n\
         }}\n"
    )
}

/// How many instructions `statements` add to a process that only waits.
fn cost(name: &str, statements: &str) -> usize {
    let empty = instructions(&process_ir(
        &format!("{name}_empty"),
        &testbench(&format!("{name}_empty"), ""),
        "check",
    ))
    .len();
    let ir = process_ir(name, &testbench(name, statements), "check");
    instructions(&ir).len() - empty
}

/// A passing `assert!(a == b, "...")` is its compare and a branch; the
/// message is one constant, reported on a cold path that does not return.
#[test]
fn a_passing_assert_is_a_compare_and_a_branch() {
    let ir = process_ir(
        "assert",
        &testbench("assert", "assert!(a == b, \"a equals b\");"),
        "check",
    );
    assert!(!ir.contains("sx_runtime_format"), "{ir}");
    let branch = ir
        .lines()
        .find(|line| line.contains("br i1") && line.contains("report"))
        .expect("the branch to the report");
    assert!(branch.contains("!prof"), "the report is not cold: {branch}");
    let report = ir
        .split("\n\n")
        .find(|block| block.contains(".report:"))
        .expect("the report block");
    assert_eq!(instructions(report).len(), 2, "{report}");
    assert!(
        report.contains("call i8 @sx_runtime_assert(i8 0"),
        "{report}"
    );
    assert!(report.contains("br label %runtime.failed"), "{report}");
    // Two loads, their sign extensions, the compare and the branch; the
    // report's call and branch.
    let cost = cost("assert_cost", "assert!(a == b, \"a equals b\");");
    assert!(cost <= 8, "an assert costs {cost} instructions:\n{ir}");
}

/// An assert without a message calls the runtime only when it fails.
#[test]
fn an_assert_without_a_message_reports_only_a_failure() {
    let ir = process_ir("bare", &testbench("bare", "assert!(a == b);"), "check");
    let report = ir
        .split("\n\n")
        .find(|block| block.contains(".report:"))
        .expect("the report block");
    assert_eq!(ir.matches("@sx_runtime_assert(").count(), 1, "{ir}");
    assert!(report.contains("@sx_runtime_assert("), "{ir}");
}

/// What failing and passing checks print is what it was when the messages
/// were formatted at run time.
#[test]
fn failing_checks_print_their_messages_as_before() {
    let source = "module messages;\n\
                  fn label() -> [Char; 11] { return \"from a call\"; }\n\
                  #[test]\n\
                  entity ConstantMessage {}\n\
                  impl ConstantMessage {\n\
                  \x20   check: process {\n\
                  \x20       let n: integer = 3;\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(n == 3, \"first holds\");\n\
                  \x20       assert!(n == 4, \"n is not four\");\n\
                  \x20   }\n\
                  }\n\
                  #[test]\n\
                  entity Formatted {}\n\
                  impl Formatted {\n\
                  \x20   check: process {\n\
                  \x20       let n: integer = 3;\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(n == 4, \"n is {} not {}\", n, 4);\n\
                  \x20   }\n\
                  }\n\
                  #[test]\n\
                  entity Bare {}\n\
                  impl Bare {\n\
                  \x20   check: process {\n\
                  \x20       let n: integer = 3;\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(n == 3);\n\
                  \x20       assert!(n == 5);\n\
                  \x20   }\n\
                  }\n\
                  #[test]\n\
                  entity Warned {}\n\
                  impl Warned {\n\
                  \x20   check: process {\n\
                  \x20       let n: integer = 3;\n\
                  \x20       await 1ns;\n\
                  \x20       warn!(n == 3, \"no warning\");\n\
                  \x20       warn!(n == 4, \"warned {}\", n);\n\
                  \x20       warn!(n == 5, \"constant warning\");\n\
                  \x20       print!(\"after {}\", n);\n\
                  \x20   }\n\
                  }\n\
                  #[test]\n\
                  entity StringPart {}\n\
                  impl StringPart {\n\
                  \x20   check: process {\n\
                  \x20       let n: integer = 3;\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(n == 6, \"{} and {}\", \"text\", label());\n\
                  \x20   }\n\
                  }\n\
                  #[test]\n\
                  entity Padded {}\n\
                  impl Padded {\n\
                  \x20   check: process {\n\
                  \x20       let n: integer = 3;\n\
                  \x20       await 1ns;\n\
                  \x20       assert!(n == 7, \"[{:>8}]\", \"pad\");\n\
                  \x20   }\n\
                  }\n";
    compile("messages", source);
    let output = std::process::Command::new(directory("messages").join("messages"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for (test, message) in [
        ("ConstantMessage", "n is not four"),
        ("Formatted", "n is 3 not 4"),
        ("Bare", "assertion failed"),
        ("StringPart", "text and from a call"),
        ("Padded", "[     pad]"),
    ] {
        let expected = format!("test messages::{test} ... FAILED\n    {message}\n  --> ");
        assert!(stdout.contains(&expected), "{expected}\n{stdout}");
    }
    assert!(
        stdout.contains("after 3\ntest messages::Warned ... ok\n"),
        "{stdout}"
    );
    assert!(stdout.contains("1 passed; 5 failed"), "{stdout}");
    assert!(
        stderr.starts_with("warning: warned 3\n  --> ")
            && stderr.contains("warning: constant warning\n  --> ")
            && !stderr.contains("no warning"),
        "{stderr}"
    );
}
