//! `vec![..]` (owner, 2026-12-09): a vector of its elements, as Rust's
//! `vec!`. It expands to the array literal, which a `Vec` stored from takes
//! as its elements; `vec![]` is the empty vector.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn vec_builds_a_vector() {
    let dir = std::env::temp_dir().join(format!("siox_vec_macro_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("vec");
    let source = r#"module m;
fn total(v: Vec<integer>) -> integer {
    let sum: integer = 0;
    for x in v { sum = sum + x; }
    return sum;
}
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer> = vec![1, 2, 3];
    v.push(4);
    let none: Vec<integer> = vec![];
    let words: Vec<String> = vec!["a", "b"];
    let rows: Vec<Vec<integer>> = vec![vec![1], vec![2, 3]];
    print!("<{} {} {} {} {} {}>", v, none.len(), words, rows.len(), rows[1], total(vec![5, 6]));
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("vec.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let out = String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).into_owned();
    assert!(out.contains("<[1, 2, 3, 4] 0 [a, b] 2 [2, 3] 11>"), "{out}");
}
