//! Regression tests for the seventeenth bug-board batch.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board17_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// Compile `source` expecting it to fail: the rendered diagnostics.
fn errors(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board17_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join(name)),
    );
    assert!(!compilation.succeeded(), "{name} compiled");
    compilation.render_diagnostics()
}

/// A value-level `match` gives each arm the binding's type, as `if` does
/// (#900).
#[test]
fn issue_900_match_arms_take_the_binding_type() {
    let out = run(
        "match_context",
        r#"module m900;
#[test]
entity Tb {}
impl Tb {
    process {
        let k: integer = 2;
        let s: String = match k {
            1 => "one",
            2 => "twenty-two",
            _ => "",
        };
        let v: Vec<integer> = match k {
            1 => vec![1],
            _ => vec![10, 20, 30],
        };
        print!("s={} n={}\n", s, v.len());
    }
}
"#,
    );
    assert!(out.contains("s=twenty-two n=3"), "{out}");
}

/// A bare `let v = vec![..]` stays an error, as every bare `let` is
/// (language.md: the type is never inferred from the value), but it names
/// the forms to write (#900).
#[test]
fn issue_900_bare_vec_let_names_the_forms() {
    let text = errors(
        "bare_vec",
        "module bare_vec;\n#[test]\nentity Tb {}\nimpl Tb {\n    process {\n        let v = vec![1, 2, 3];\n    }\n}\n",
    );
    assert!(text.contains("`let v` needs a type annotation"), "{text}");
    assert!(text.contains("let v: Vec<T> = ...;"), "{text}");
}
