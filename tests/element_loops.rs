//! `for x in xs` over an array's or a vector's elements, computed both in
//! hardware and in the testbench:
//!
//! - In a hardware function only the index form (`for k in 0..2 { xs[k] }`)
//!   lowered; the element form left the call unlowered (E-P017), returning
//!   from inside it or not.
//! - The testbench's native loop iterates ranges and arrays, not a packed
//!   vector's elements (`for b in v`, `v: unsigned<8>`).
//! - A `Goto` into a loop with no native state (such a vector loop) made
//!   the loop-entry reset panic instead of reporting the process
//!   unsupported.

#[cfg(feature = "llvm")]
#[test]
fn element_loops_agree() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let source = r#"module g;
use std::bits::unsigned;
fn sum(xs: [unsigned<4>; 3]) -> unsigned<8> { let acc: unsigned<8> = 0; for x in xs { acc = acc + resize(x, 8); } return acc; }
fn first_big(xs: [unsigned<4>; 3]) -> unsigned<4> { for x in xs { if x > 9 { return x; } } return 0; }
fn unknowns(v: unsigned<6>) -> unsigned<4> { let n: unsigned<4> = 0; for b in v { if b == 'X' or b == 'Z' { n = n + 1; } } return n; }
entity E { xs: [unsigned<4>; 3] in, v: unsigned<6> in, s: unsigned<8> out, f: unsigned<4> out, u: unsigned<4> out }
impl E { s = sum(xs); f = first_big(xs); u = unknowns(v); }
#[test] entity T {}
impl T {
    let xs: [unsigned<4>; 3] = [5, 12, 15]; let v: unsigned<6> = "1XZ0X1";
    let dut: E = { .xs = xs, .v = v };
    check: process {
        await 1ns;
        let ones: integer = 0;
        for b in v { if b == '1' { ones = ones + 1; } }
        print!("|TB {} {} {} {}", sum(xs), first_big(xs), unknowns(v), ones);
        print!("|HW {} {} {}", dut.s, dut.f, dut.u);
    }
}
"#;
    let dir = std::env::temp_dir().join(format!("siox_element_loops_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("loops");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("loops.siox"), source),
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
    assert!(report.contains("|TB 32 12 3 2\n"), "{report}");
    assert!(report.contains("|HW 32 12 3\n"), "{report}");
}

/// Loops over a packed word's elements, which the compiler turns into
/// operations on whole words. Each is checked against the same element
/// function computed in the testbench, one element at a time.
#[cfg(feature = "llvm")]
mod whole_words {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

    fn compile(name: &str, source: &str, emit: Emit) -> (std::path::PathBuf, siox::ir::Design) {
        let dir = std::env::temp_dir().join(format!("siox_words_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The programs run as processes. What is measured is the
        // evaluator's whole-word graph, kept for comparison while hardware
        // runs as processes: its drivers are the evaluator's.
        let measured = !matches!(emit, Emit::TestExecutable);
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(dir.join(format!("{name}.siox")), source),
                emit,
            )
            .with_output(dir.join("out"))
            .with_hardware_processes(!measured),
        );
        assert!(
            compilation.succeeded(),
            "{name}: {} {:?}",
            compilation.render_diagnostics(),
            compilation.failure
        );
        (dir, compilation.design.expect("a design"))
    }

    /// Simulate `body`, which drives `y` from `a`, `b` and `v`, and compare
    /// each element with `expected`, an expression over `was` (what `y` held)
    /// and the same inputs.
    fn check(name: &str, element: &str, length: usize, body: &str, expected: &str) {
        let last = length - 1;
        let (zero, one) = if element == "Bool" {
            ("false", "true")
        } else {
            ("'0'", "'1'")
        };
        let vector = if element == "Logic" {
            format!("unsigned<{length}>")
        } else {
            format!("[{element}; {length}]")
        };
        // Unknown elements too, where there are any.
        let third = if element == "Logic" { "'X'" } else { zero };
        let fourth = if element == "Logic" { "'Z'" } else { one };
        let source = format!(
            r#"module g;
use std::logic::{{Bit, Logic, ClockLike}};
use std::bits::unsigned;
fn pick(x: {element}, z: {element}) -> {element} {{ return if x == {one} {{ z }} else {{ not z }}; }}
fn turn(x: {element}) -> {element} {{ match x {{ {one} => return {zero}, _ => return {one} }} }}
fn all(x: {vector}) -> {vector} {{ let r: {vector}; for k in 0..{last} {{ r[k] = not x[k]; }} return r; }}
fn some(n: integer) -> {element} {{
    let m: integer = (n * n + n / 7) % 11;
    return if m < 4 {{ {zero} }} else if m < 8 {{ {one} }} else if m < 10 {{ {third} }} else {{ {fourth} }};
}}
entity E {{ clk: Bit in, v: {element} in, a: {vector} in, b: {vector} in, y: {vector} out }}
impl E {{ {body} }}
#[test] entity T {{}}
impl T {{
    let clk: Bit; let v: {element}; let a: {vector}; let b: {vector}; let y: {vector};
    let e: E = {{ .clk = clk, .v = v, .a = a, .b = b, .y = y }};
    run: process {{
        let wrong: integer = 0; let was: {vector} = y;
        for n in 1..12 {{
            for k in 0..{last} {{ a[k] = some(n * 5 + k * 3); b[k] = some(n * 7 + k); }}
            v = some(n + 2);
            await 1ns; was = y; clk = '1'; await 1ns;
            for k in 0..{last} {{ if y[k] != ({expected}) {{ wrong = wrong + 1; }} }}
            clk = '0'; await 1ns;
        }}
        print!("| {{}}", wrong);
    }}
}}
"#
        );
        let source = source.replace("ONE", one).replace("ZERO", zero);
        let source = source.replace("LAST", &last.to_string());
        let (dir, _) = compile(name, &source, Emit::TestExecutable);
        let output = std::process::Command::new(dir.join("out"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("| 0\n"), "{name} {vector}: {text}");
    }

    #[test]
    fn elements_alike() {
        for (name, body, expected) in [
            ("not", "for k in 0..LAST { y[k] = not a[k]; }", "not a[k]"),
            (
                "xor",
                "for k in 0..LAST { y[k] = a[k] xor b[k]; }",
                "a[k] xor b[k]",
            ),
            (
                "function",
                "for k in 0..LAST { y[k] = pick(a[k], turn(b[k])); }",
                "pick(a[k], turn(b[k]))",
            ),
            ("whole", "y = all(a);", "not a[k]"),
            (
                "enable",
                "for k in 0..LAST { y[k] = if v == ONE { a[k] } else { b[k] }; }",
                "if v == ONE { a[k] } else { b[k] }",
            ),
        ] {
            check(name, "Bit", 64, body, expected);
            check(name, "Bool", 65, body, expected);
            check(name, "Logic", 9, body, expected);
        }
        for length in [1, 2, 3, 63, 200] {
            let body = "for k in 0..LAST { y[k] = a[k] and not b[k]; }";
            check("length", "Bit", length, body, "a[k] and not b[k]");
        }
    }

    #[test]
    fn elements_moved() {
        for (element, length) in [("Bit", 64), ("Bool", 37), ("Logic", 7)] {
            check(
                "turned",
                element,
                length,
                "for k in 0..LAST { y[k] = a[LAST - k]; }",
                "a[LAST - k]",
            );
            check(
                "shifted",
                element,
                length,
                "process { y[0] = v; for k in 1..LAST { y[k] = not a[k - 1]; } }",
                "if k == 0 { v } else { not a[if k == 0 { 0 } else { k - 1 }] }",
            );
        }
        // One out of each four, and one for each four.
        check(
            "spread",
            "Bit",
            64,
            "process { y = b; for k in 0..15 { y[k] = a[4 * k + 1]; } }",
            "if k < 16 { a[(4 * k + 1) % 64] } else { b[k] }",
        );
        check(
            "groups",
            "Bit",
            64,
            "for k in 0..LAST { y[k] = a[k] and b[k / 8]; }",
            "a[k] and b[k / 8]",
        );
    }

    #[test]
    fn elements_not_alike() {
        for element in ["Bit", "Logic"] {
            check(
                "part",
                element,
                24,
                "process { y = b; for k in 5..17 { y[k] = not a[k]; } }",
                "if k < 5 or k > 17 { b[k] } else { not a[k] }",
            );
            check(
                "mixed",
                element,
                24,
                "for k in 0..LAST { y[k] = if k % 3 == 0 { a[k] } else { a[k] xor b[k] }; }",
                "if k % 3 == 0 { a[k] } else { a[k] xor b[k] }",
            );
        }
    }

    /// Writes under a guard keep what they do not write.
    #[test]
    fn clocked_elements() {
        for (element, length) in [("Bit", 64), ("Bool", 70), ("Logic", 6)] {
            for (name, body, expected) in [
                ("plain", "y[k] = a[k] xor b[k];", "a[k] xor b[k]"),
                (
                    "each",
                    "if b[k] == ONE { y[k] = a[k]; }",
                    "if b[k] == ONE { a[k] } else { was[k] }",
                ),
                (
                    "either",
                    "if b[k] == ONE { y[k] = a[k]; } else { y[k] = not y[k]; }",
                    "if b[k] == ONE { a[k] } else { not was[k] }",
                ),
            ] {
                let body = format!("if clk.rising() {{ for k in 0..LAST {{ {body} }} }}");
                check(name, element, length, &body, expected);
            }
            check(
                "guarded",
                element,
                length,
                "if clk.rising() { if v == ONE { for k in 0..LAST { y[k] = not a[k]; } } }",
                "if v == ONE { not a[k] } else { was[k] }",
            );
            check(
                "previous",
                element,
                length,
                "if clk.rising() { y[0] = v; for k in 1..LAST { y[k] = y[k - 1] xor a[k]; } }",
                "if k == 0 { v } else { was[if k == 0 { 0 } else { k - 1 }] xor a[k] }",
            );
        }
    }

    /// How many values the design computes `y` from.
    fn size(element: &str, length: usize) -> usize {
        let vector = format!("[{element}; {length}]");
        let source = format!(
            "module g;\nuse std::logic::Bit;\n\
             entity E {{ a: {vector} in, b: {vector} in, y: {vector} out }}\n\
             impl E {{ for k in 0..{} {{ y[k] = a[k] and not b[k]; }} }}\n",
            length - 1
        );
        let (dir, design) = compile(&format!("size{length}"), &source, Emit::LlvmIr);
        let _ = std::fs::remove_dir_all(dir);
        let mut seen = std::collections::HashSet::new();
        let mut pending: Vec<_> = design
            .drivers
            .iter()
            .map(|driver| match &driver.expr {
                siox::ir::Expr::Canonical { value, .. } => *value,
                other => panic!("{other:?}"),
            })
            .collect();
        while let Some(value) = pending.pop() {
            if seen.insert(value) {
                let kind = &design.process_ir.values[value.0 as usize].kind;
                siox::ir::for_each_process_value_dependency(kind, |value| pending.push(value));
            }
        }
        seen.len()
    }

    /// The design does not grow with the array.
    #[test]
    fn one_operation_for_all_elements() {
        for element in ["Bit", "Bool"] {
            let few = size(element, 8);
            assert_eq!(few, size(element, 64));
            assert!(few < 10, "{few} values");
        }
    }

    /// A function that builds a vector element by element, read by
    /// expressions rather than written to a signal: `integer`s of it, one
    /// added to another.
    fn read_by_expressions(length: usize) -> String {
        format!(
            r#"module g;
use std::logic::Logic;
use std::bits::unsigned;
fn strong(v: unsigned) -> unsigned {{
    let m: unsigned<v::length> = 0;
    for k in 0..v::length - 1 {{ if v[k] == '1' or v[k] == 'H' {{ m[k] = '1'; }} }}
    return m;
}}
entity E {{ a: unsigned<{length}> in, n: integer out, p: integer out }}
impl E {{ n = integer(strong(a) >> 1); p = integer(strong(a) >> 2) + integer(strong(a) >> 3); }}
#[test] entity T {{}}
impl T {{
    let a: unsigned<{length}>; let n: integer; let p: integer;
    let e: E = {{ .a = a, .n = n, .p = p }};
    check: process {{
        let wrong: integer = 0;
        let codes: [Logic; 9] = ['0', '1', 'L', 'H', 'X', 'U', 'Z', 'W', '-'];
        for round in 0..20 {{
            for k in 0..{last} {{ a[k] = codes[(7 * k + 3 * round + k * k) % 9]; }}
            await 1ns;
            let q: integer = integer(strong(a) >> 2) + integer(strong(a) >> 3);
            if n != integer(strong(a) >> 1) or p != q {{ wrong = wrong + 1; }}
        }}
        print!("| {{}}", wrong);
    }}
}}
"#,
            last = length - 1,
        )
    }

    /// Such a loop is computed on whole words as well, and gives what the
    /// testbench does for every element, metavalues included. What the
    /// compiler emits for it does not grow with the vector: the values the
    /// design computes its outputs from, and LLVM's instructions before its
    /// own passes.
    #[test]
    fn a_loop_read_by_an_expression() {
        // Lowering a vector's unknown elements recurses per element.
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(loop_read_by_an_expression)
            .unwrap()
            .join()
            .unwrap();
    }

    fn loop_read_by_an_expression() {
        let mut sizes = Vec::new();
        for length in [8, 64] {
            let name = format!("expression{length}");
            let source = read_by_expressions(length);
            let (dir, _) = compile(&name, &source, Emit::TestExecutable);
            let output = std::process::Command::new(dir.join("out"))
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(dir);
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("| 0\n"), "{length}: {text}");
            let (dir, design) = compile(&format!("{name}_ir"), &source, Emit::LlvmIr);
            let _ = std::fs::remove_dir_all(dir);
            sizes.push((values(&design), instructions(&design)));
        }
        let [narrow, wide] = sizes[..] else {
            unreachable!()
        };
        assert!(wide.0 <= 60 && wide.1 <= 90, "{wide:?} at 64 elements");
        assert!(
            wide.0 <= narrow.0 + 10 && wide.1 <= narrow.1 + 20,
            "{narrow:?} at 8 elements, {wide:?} at 64"
        );
    }

    /// The values a design's signals are computed from.
    fn values(design: &siox::ir::Design) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut pending: Vec<_> = design
            .drivers
            .iter()
            .map(|driver| match &driver.expr {
                siox::ir::Expr::Canonical { value, .. } => *value,
                other => panic!("{other:?}"),
            })
            .collect();
        while let Some(value) = pending.pop() {
            if seen.insert(value) {
                let kind = &design.process_ir.values[value.0 as usize].kind;
                siox::ir::for_each_process_value_dependency(kind, |value| pending.push(value));
            }
        }
        seen.len()
    }

    /// The instructions of a design's hardware processes, as emitted for
    /// LLVM.
    fn instructions(design: &siox::ir::Design) -> usize {
        let ir = siox::llvm::emit_module_ir(design).unwrap();
        let mut inside = false;
        let mut count = 0;
        for line in ir.lines() {
            if line.starts_with("define") {
                inside = line.contains("@sx.process.") && !line.contains("@sx.process.stage");
            } else if line.starts_with('}') {
                inside = false;
            } else if inside && line.starts_with("  ") {
                count += 1;
            }
        }
        count
    }
}
