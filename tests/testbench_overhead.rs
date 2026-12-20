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
    // report's call and branch; and the `ret` of the failure exit, which a
    // process with no check no longer has, so the empty one does not cancel
    // it.
    let cost = cost("assert_cost", "assert!(a == b, \"a equals b\");");
    assert!(cost <= 9, "an assert costs {cost} instructions:\n{ir}");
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

/// A write to a storage nothing observes is a store: it copied the whole
/// storage into a snapshot (`.old`) for a commit compare nothing read.
#[test]
fn a_write_nothing_observes_is_a_store() {
    let ir = process_ir("unobserved", &testbench("unobserved", "a = 5;"), "check");
    assert!(
        !ir.contains("storage.old") && !ir.contains("storage.dirty"),
        "{ir}"
    );
    assert_eq!(cost("unobserved_cost", "a = 5;"), 1, "{ir}");
    let module = {
        let compilation = compile(
            "unobserved_module",
            &testbench("unobserved_module", "a = 5;"),
        );
        siox::llvm::emit_module_ir(compilation.design.as_ref().unwrap()).unwrap()
    };
    assert!(!module.contains("@sx.process.storage.old."), "{module}");
}

/// Each way a storage's change is seen keeps working: an `::event` and
/// `::old` reader, a condition `await` on a storage another process writes,
/// and a statement sensitive to a storage, which the commit wakes.
#[test]
fn observed_storages_keep_their_changes() {
    let source = "module observed;\n\
                  use std::logic::Bit;\n\
                  #[test]\n\
                  entity Observed {}\n\
                  impl Observed {\n\
                  \x20   let s: integer = 0;\n\
                  \x20   let c: integer = 0;\n\
                  \x20   let quiet: integer = 0;\n\
                  \x20   let clk: Bit = '0';\n\
                  \x20   clk = not clk after 5ns;\n\
                  \x20   writer: process {\n\
                  \x20       await 1ns;\n\
                  \x20       quiet = 1;\n\
                  \x20       s = 5;\n\
                  \x20       await 1ns;\n\
                  \x20       quiet = 2;\n\
                  \x20       s = 7;\n\
                  \x20       await 1ns;\n\
                  \x20       c = 3;\n\
                  \x20       quiet = 3;\n\
                  \x20   }\n\
                  \x20   watcher: process {\n\
                  \x20       await s::event;\n\
                  \x20       print!(\"event at s = {} old {}\", s, s::old);\n\
                  \x20       await s::event;\n\
                  \x20       print!(\"event at s = {} old {}\", s, s::old);\n\
                  \x20       await c == 3;\n\
                  \x20       print!(\"condition at c = {} quiet = {}\", c, quiet);\n\
                  \x20       await clk.rising();\n\
                  \x20       print!(\"rising clk, quiet = {}\", quiet);\n\
                  \x20       await 3ns;\n\
                  \x20       assert!(clk == '1', \"the clock toggles\");\n\
                  \x20   }\n\
                  }\n";
    compile("observed", source);
    let output = std::process::Command::new(directory("observed").join("observed"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(
            "event at s = 5 old 5\n\
             event at s = 7 old 7\n\
             condition at c = 3 quiet = 3\n\
             rising clk, quiet = 3\n\
             test observed::Observed ... ok\n"
        ),
        "{stdout}"
    );
}

/// A print of one integer formats it by value: no array of words on the
/// stack, and no begin and end around a message that is all text.
#[test]
fn a_print_of_one_integer_is_formatted_by_value() {
    let ir = process_ir(
        "print_one",
        &testbench("print_one", "print!(\"{}\", a);"),
        "check",
    );
    assert!(
        ir.contains("call void @sx_runtime_format_signed_word(i64"),
        "{ir}"
    );
    assert!(!ir.contains("alloca"), "{ir}");
    assert!(cost("print_one_cost", "print!(\"{}\", a);") <= 5, "{ir}");

    let ir = process_ir(
        "print_text",
        &testbench("print_text", "print!(\"text and {}\", \"a literal\");"),
        "check",
    );
    assert!(!ir.contains("sx_runtime_format"), "{ir}");
    assert_eq!(
        cost("print_text_cost", "print!(\"text and {}\", \"a literal\");"),
        1,
        "{ir}"
    );
}

/// Adjacent constant parts are appended as one, and every form prints as
/// before.
#[test]
fn prints_merge_their_constant_parts_and_print_as_before() {
    let source = "module prints;\n\
                  use std::bits::unsigned;\n\
                  #[test]\n\
                  entity Prints {}\n\
                  impl Prints {\n\
                  \x20   let a: integer = 3;\n\
                  \x20   let n: integer = -5;\n\
                  \x20   let u: unsigned<8> = 200;\n\
                  \x20   let w: unsigned<100> = 5;\n\
                  \x20   check: process {\n\
                  \x20       await 1ns;\n\
                  \x20       print!(\"plain text\");\n\
                  \x20       print!(\"a = {} and {} and {}\", a, \"a literal\", 7);\n\
                  \x20       print!(\"{}\", n);\n\
                  \x20       print!(\"[{:>6}] [{:<4}] [{:x}]\", a, n, u);\n\
                  \x20       print!(\"u = {} w = {}\", u, w);\n\
                  \x20       print!(\"tab\\tand \\\"quote\\\" and {}\", 'c');\n\
                  \x20       print!(\"\");\n\
                  \x20   }\n\
                  }\n";
    let ir = process_ir("prints", source, "check");
    assert!(
        ir.contains("@sx_runtime_format_bytes(ptr @sx.process.format.1.1.1.2, i64 19)"),
        "` and a literal and ` is one append: {ir}"
    );
    let output = std::process::Command::new(directory("prints").join("prints"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(
            "plain text\n\
             a = 3 and a literal and 7\n\
             -5\n\
             [     3] [-5  ] [c8]\n\
             u = 200 w = 5\n\
             tab\tand \"quote\" and c\n\
             \n\
             test prints::Prints ... ok\n"
        ),
        "{stdout}"
    );
}

/// An element at a run-time index: the index checked against the lowest and
/// the highest label, its position at the index's width, and the element
/// read from the words that hold it. The check was one compare per label,
/// and the position an `i640` remainder over the whole array.
#[test]
fn an_element_at_a_run_time_index_is_read_from_its_word() {
    let statements = "let v: [integer; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];\n\
                      let k: integer = a;\n\
                      b = v[k];";
    let ir = process_ir("index", &testbench("index", statements), "check");
    assert!(!ir.contains("i640 %"), "nothing at the array's width: {ir}");
    assert!(!ir.contains("urem i640"), "{ir}");
    assert!(ir.contains("getelementptr inbounds i64"), "{ir}");
    let index = cost("index_cost", statements);
    let wider = cost(
        "index_wider_cost",
        "let v: [integer; 40];\n\
         let k: integer = a;\n\
         b = v[k];",
    );
    assert!(index <= 32, "{index}: {ir}");
    assert!(
        wider <= index,
        "an array four times as long checks and reads the same way: {wider} > {index}"
    );
}

/// Reads at valid run-time indexes, of both directions of range and of a
/// negative label, find their element; an index outside still fails.
#[test]
fn run_time_indexes_read_their_elements() {
    let source = "module indexes;\n\
                  #[test]\n\
                  entity Indexes {}\n\
                  impl Indexes {\n\
                  \x20   let i: integer = 2;\n\
                  \x20   let j: integer = -1;\n\
                  \x20   check: process {\n\
                  \x20       let v: [integer; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];\n\
                  \x20       let w: [integer; 3..7] = [30, 40, 50, 60, 70];\n\
                  \x20       let d: [integer; 7..3] = [70, 60, 50, 40, 30];\n\
                  \x20       let n: [integer; -2..1] = [-20, -10, 0, 10];\n\
                  \x20       let z: [integer; 40];\n\
                  \x20       await 1ns;\n\
                  \x20       let k: integer = i;\n\
                  \x20       let m: integer = j;\n\
                  \x20       print!(\"{} {} {} {} {}\", v[k], w[k + 2], d[k + 2], n[m], z[k]);\n\
                  \x20       print!(\"{} {}\", v[k + 7], n[m - 1]);\n\
                  \x20       print!(\"{}\", v[k + 8]);\n\
                  \x20   }\n\
                  }\n";
    compile("indexes", source);
    let output = std::process::Command::new(directory("indexes").join("indexes"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("3 40 40 -10 0\n10 -20\n"), "{stdout}");
    assert!(
        stdout.contains("index 10 is outside declared range 0..9"),
        "{stdout}"
    );
}

/// A sized index is checked only against the labels its bits can pass:
/// an `unsigned<3>` into ten elements needs no check, a `signed<4>` into
/// `-2..1` both bounds, as a signed compare.
#[test]
fn sized_indexes_check_the_bounds_they_can_pass() {
    let source = "module sized;\n\
                  use std::bits::{signed, unsigned};\n\
                  #[test]\n\
                  entity Sized {}\n\
                  impl Sized {\n\
                  \x20   let p: signed<4> = -2;\n\
                  \x20   let q: unsigned<3> = 5;\n\
                  \x20   let r: signed<4> = 3;\n\
                  \x20   check: process {\n\
                  \x20       let n: [integer; -2..1] = [-20, -10, 0, 10];\n\
                  \x20       let v: [integer; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];\n\
                  \x20       await 1ns;\n\
                  \x20       let s: signed<4> = p;\n\
                  \x20       let u: unsigned<3> = q;\n\
                  \x20       print!(\"{} {}\", n[s], v[u]);\n\
                  \x20       let t: signed<4> = r;\n\
                  \x20       print!(\"{}\", n[t]);\n\
                  \x20   }\n\
                  }\n";
    compile("sized", source);
    let output = std::process::Command::new(directory("sized").join("sized"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("-20 6\n"), "{stdout}");
    assert!(
        stdout.contains("index 3 is outside declared range -2..1"),
        "{stdout}"
    );
}

/// A local no `await` crosses lives in the activation, where LLVM keeps it in
/// registers; one an `await` crosses keeps its value in the process's global.
/// `t` may hold either of two values where it is read, so it stays a local.
#[test]
fn only_a_local_an_await_crosses_stays_a_global() {
    let ir = process_ir(
        "crossing",
        &testbench(
            "crossing",
            "let t: integer = a + 1;\n\
             if b > 5 { t = 0; }\n\
             assert!(t == 4, \"t\");\n\
             let u: integer = b;\n\
             await 1ns;\n\
             assert!(u == 3, \"u\");",
        ),
        "check",
    );
    assert!(
        ir.contains("= alloca i64"),
        "no local kept in the activation:\n{ir}"
    );
    assert!(
        ir.contains("@sx.process.local."),
        "the local the await crosses lost its global:\n{ir}"
    );
}

/// A loop whose bounds are constants steps one way: LLVM counts it and
/// unrolls it. Its cursor stepped up or down by a compare made each time.
/// Too long to unroll before LLVM, it stays a loop.
#[test]
fn a_constant_range_loop_steps_one_way() {
    let ir = process_ir(
        "steps",
        &testbench(
            "steps",
            "let t: integer = 0;\n\
             for i in 0..4999 { t = t + i; }\n\
             assert!(t == 12497500, \"t\");",
        ),
        "check",
    );
    assert!(!ir.contains("process.loop.ascending"), "{ir}");
    assert!(ir.contains("%process.loop.next = add i64"), "{ir}");
    // Nothing goes through the header's test any more, and it is gone.
    assert!(!ir.contains("No predecessors"), "{ir}");
    // No `await` is in the loop: its state is the activation's.
    assert!(!ir.contains("@sx.process.loop."), "{ir}");
}

/// A function of integers called on constants is its value: `clog2` was a
/// recursive call made on every activation.
#[test]
fn a_function_of_constants_is_its_value() {
    let source = testbench("folded", "assert!(std::numeric::clog2(8) == 3, \"clog2\");");
    let ir = process_ir("folded", &source, "check");
    assert!(!ir.contains("call i64 @sx.fn."), "{ir}");
}
