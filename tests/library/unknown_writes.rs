//! Writing a part of a vector keeps the unknowns of what is written and of what
//! stays. A part used to read its source before the source was known to have
//! any: `y[3..0] = a;` stored `'0'` for an `'X'` in `a`.
//!
//! The expected elements come from a small model of each statement below, with
//! `a` = `1XZ0`, `l` = `X` and `i` = 1; none was read from the compiler.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

const A: &str = "1XZ0";

/// `vector` (written from its highest element) with `part` from `lowest` up.
fn put(vector: &str, lowest: usize, part: &str) -> String {
    let end = vector.len() - lowest;
    let start = end - part.len();
    format!("{}{part}{}", &vector[..start], &vector[end..])
}

/// A name, the statements that write `OUT`, and what it then holds.
fn writes() -> Vec<(&'static str, &'static str, String)> {
    let twice = format!("{A}{A}");
    let zero = "00000000";
    vec![
        (
            "slice",
            r#"OUT[7..4] = "0101"; OUT[3..0] = a;"#,
            put("01010000", 0, A),
        ),
        (
            "element",
            "OUT = { a, a }; OUT[2] = '1';",
            put(&twice, 2, "1"),
        ),
        (
            "literal",
            r#"OUT = "1Z0X01HL"; OUT[7..4] = a;"#,
            put("1Z0X01HL", 4, A),
        ),
        ("indexed", "OUT = 0; OUT[i] = l;", put(zero, 1, "X")),
        (
            "guarded",
            "OUT = 0; if l == 'X' { OUT[5..2] = a; }",
            put(zero, 2, A),
        ),
        (
            "pair",
            "OUT = 0; OUT[6] = a[2]; OUT[i] = a[2];",
            put(&put(zero, 6, "X"), 1, "X"),
        ),
        ("over", "OUT = { a, a }; OUT[i] = '0';", put(&twice, 1, "0")),
    ]
}

fn run(name: &str, source: &str) -> Vec<String> {
    let dir =
        std::env::temp_dir().join(format!("siox_unknown_writes_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let executable = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&executable),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&executable).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    (String::from_utf8_lossy(&output.stdout).lines())
        .filter_map(|line| Some(line.strip_prefix("| ")?.replace('\'', "")))
        .collect()
}

/// A statement that prints `name` and the elements of `signal`.
fn show(name: &str, signal: &str, width: usize) -> String {
    let elements: Vec<String> = (0..width).rev().map(|i| format!("{signal}[{i}]")).collect();
    format!(
        "print!(\"| {name} {}\", {});\n",
        "{}".repeat(width),
        elements.join(", ")
    )
}

/// Each statement in a continuous process and in a clocked one.
#[test]
fn a_partial_write_keeps_unknowns() {
    let (mut ports, mut body, mut lets, mut binds, mut prints) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    let mut expected = Vec::new();
    for (name, statements, value) in writes() {
        for clocked in [false, true] {
            let out = format!("{name}_{}", if clocked { "clocked" } else { "continuous" });
            let statements = statements.replace("OUT", &out);
            ports += &format!(", {out}: unsigned<8> out");
            body += &if clocked {
                format!("process {{ if clk.rising() {{ {statements} }} }}\n")
            } else {
                format!("process {{ {statements} }}\n")
            };
            lets += &format!("let {out}: unsigned<8>; ");
            binds += &format!(", .{out} = {out}");
            prints += &show(&out, &out, 8);
            expected.push(format!("{out} {value}"));
        }
    }
    let source = format!(
        "module unknown_parts;\nuse std::logic::{{Bit, Logic, ClockLike}};\n\
         use std::bits::unsigned;\n\
         entity E {{ clk: Bit in, i: integer in, a: unsigned<4> in, l: Logic in{ports} }}\n\
         impl E {{ {body} }}\n\
         #[test] entity T {{}}\n\
         impl T {{ let clk: Bit = '0'; let i: integer = 1; let a: unsigned<4>; let l: Logic; {lets}\n\
         let e: E = {{ .clk = clk, .i = i, .a = a, .l = l{binds} }};\n\
         run: process {{ a[3] = '1'; a[2] = 'X'; a[1] = 'Z'; a[0] = '0'; l = 'X'; await 1ns;\n\
         clk = '1'; await 1ns;\n{prints} }} }}\n"
    );
    assert_eq!(run("unknown_parts", &source), expected);
}

/// Two outputs on one net, one of them off: the other's unknowns are the net's.
#[test]
fn a_shared_net_keeps_unknowns() {
    let source = format!(
        "module unknown_net;\nuse std::logic::{{Bit, Logic}};\nuse std::bits::unsigned;\n\
         entity Gate {{ a: unsigned<4> in, on: Bit in, y: unsigned<4> out }}\n\
         impl Gate {{ y = if on == '1' {{ a }} else {{ \"ZZZZ\" }}; }}\n\
         #[test] entity T {{}}\n\
         impl T {{ let a: unsigned<4>; let net: unsigned<4>; let on: Bit = '1'; let off: Bit = '0';\n\
         let x: Gate = {{ .a = a, .on = on, .y = net }}; let y: Gate = {{ .a = a, .on = off, .y = net }};\n\
         run: process {{ a[3] = '1'; a[2] = 'X'; a[1] = 'Z'; a[0] = '0'; await 1ns;\n{} }} }}\n",
        show("net", "net", 4)
    );
    assert_eq!(run("unknown_net", &source), [format!("net {A}")]);
}

/// Every element under a condition of its own, for a vector of `width`.
fn guarded_elements(width: usize) -> String {
    format!(
        r#"module g;
use std::logic::Logic;
use std::bits::unsigned;
entity E {{ a: unsigned<{width}> in, b: unsigned<{width}> in, y: unsigned<{width}> out }}
impl E {{ for k in 0..{} {{ if a[k] == '1' {{ y[k] = b[k]; }} else {{ y[k] = not b[k]; }} }} }}
#[test] entity T {{}}
impl T {{
    let a: unsigned<{width}>; let b: unsigned<{width}>; let y: unsigned<{width}>;
    let e: E = {{ .a = a, .b = b, .y = y }};
    run: process {{ a = "{}"; b = "{}"; await 1ns; {} }}
}}
"#,
        width - 1,
        "1X0Z".repeat(width / 4),
        "10XZ".repeat(width / 4),
        show("y", "y", width),
    )
}

/// `test` with the stack the compiler gives itself, not a test thread's.
fn deep(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

/// Such a loop gives each element its own unknowns, over more than one word.
#[test]
fn elements_under_their_own_conditions_keep_unknowns() {
    deep(|| {
        let printed = run("guarded_elements", &guarded_elements(40));
        assert_eq!(printed, [format!("y {}", "11XX".repeat(10))]);
    });
}

/// The bytes of code for that loop over `width` elements.
fn guarded_code(width: usize) -> usize {
    let source = SourceInput::memory("guarded_elements.siox", guarded_elements(width));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(source, Emit::LlvmIr));
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let Some(siox::compiler::Artifact::Text(llvm)) = compilation.artifact else {
        panic!("LLVM IR expected");
    };
    llvm.len()
}

/// A write builds on the write before it: one step more, not the whole chain
/// again. Four times the elements gave thirty times the code, and before that
/// more than the memory of the machine.
#[test]
fn the_code_of_guarded_elements_grows_with_their_count() {
    deep(|| {
        let (few, many) = (guarded_code(16), guarded_code(64));
        assert!(many < few * 5, "{few} bytes, then {many}");
    });
}
