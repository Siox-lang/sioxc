//! Which functions native code calls and which it runs in place: chosen by
//! how often each is called, on the finished design. What a program does
//! never depends on it.

use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;
use std::process::Command;

const SOURCE: &str = r#"module calls;

fn mixed(a: integer, b: integer) -> integer {
    let c: integer = a * 31 + b; let d: integer = c * 7 - a; let e: integer = d * c + 3; let f: integer = e - d * 5;
    let g: integer = f * 3 + c - e; let h: integer = g + f * 11 - d; let i: integer = h * 13 + g; let j: integer = i - h * 2 + f;
    return j + i * 3 - g + e * 2 - c;
}
fn once(a: integer, b: integer) -> integer {
    return mixed(a, b) + a * 3 - b * 5 + (a - b) * (a + b) - a * 7 + b * 9 - (a + 1) * (b + 1);
}
#[inline(never)] fn kept(a: integer, b: integer) -> integer {
    return a * 3 - b * 5 + (a - b) * (a + b) - a * 7 + b * 9 - (a + 1) * (b + 1);
}
fn sum(n: integer) -> integer { if n <= 0 { return 0; } return n + sum(n - 1); }
fn guarded(n: integer) -> integer {
    if n > 100 { return -1; }
    return sum(n) + n * 3 - (n + 1) * (n + 2) + n * 5 - (n - 4) * 6 + n * n * 9 - (n + 8) * 2 + n * 11;
}

entity Part { a: integer in, y: integer out }
impl Part { y = mixed(a, 2) + mixed(3, a); }

#[test] entity T {}
impl T {
    let a: integer = 4; let y: integer;
    let part: Part = { .a = a, .y = y };
    process {
        for i in 1..3 {
            a = i * 5;
            await 1ns;
            print!("{} {} {} {}", y, once(a, i), kept(i, a), mixed(i, i));
            print!("{} {} {}", guarded(i), guarded(a * 50), sum(a));
        }
    }
}
"#;

/// The program compiled as `emit` with its calls run as `calls` says.
fn compile(name: &str, emit: Emit, calls: Calls, debug: bool) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_calls_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory(dir.join("calls.siox"), SOURCE), emit)
            .with_tests(true)
            .with_debug(debug)
            .with_calls(calls)
            .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{calls:?}: {}",
        compilation.render_diagnostics()
    );
    let text = match compilation.artifact {
        Some(Artifact::Text(text)) => text,
        _ => String::new(),
    };
    (binary, text)
}

/// The names of the functions `calls` leaves in the native code.
fn functions(calls: Calls) -> Vec<String> {
    let (_, ir) = compile("ir", Emit::LlvmIr, calls, false);
    let mut names: Vec<String> = (ir.lines())
        .filter(|line| line.starts_with("define"))
        .filter_map(|line| line.split("@sx.fn.").nth(1)?.split('(').next())
        .filter_map(|name| Some(name.split('.').nth(1)?.to_string()))
        .collect();
    names.sort();
    names
}

/// A function called once is run where it is called, unless the source asks
/// for the call; one that calls itself can only be called.
#[test]
fn a_function_is_called_when_that_saves_a_copy() {
    assert_eq!(functions(Calls::Chosen), ["kept", "mixed", "sum", "sum"]);
    assert_eq!(
        functions(Calls::Called),
        ["kept", "mixed", "mixed", "mixed", "once", "sum", "sum"]
    );
    assert_eq!(functions(Calls::InPlace), ["sum", "sum"]);
}

/// Every choice gives the same results, for a debugger too.
#[test]
fn no_result_depends_on_the_choice() {
    let run = |name: &str, calls, debug| {
        let (binary, _) = compile(name, Emit::TestExecutable, calls, debug);
        let output = Command::new(&binary).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let chosen = run("chosen", Calls::Chosen, false);
    // sum(15), and guarded(750), where the recursion is not reached.
    assert!(chosen.contains(" -1 120\n"), "{chosen}");
    for (name, calls, debug) in [
        ("in_place", Calls::InPlace, false),
        ("called", Calls::Called, false),
        ("chosen_debug", Calls::Chosen, true),
        ("in_place_debug", Calls::InPlace, true),
    ] {
        assert_eq!(run(name, calls, debug), chosen, "{name}");
    }
}
