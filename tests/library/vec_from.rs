//! Building a `Vec` (owner, 2026-12-15): `Vec<T>([..])` through std's
//! `From<[T; N]>`, or an array literal stored as one; `[]` is the empty
//! vector. There is no `vec!` macro.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn vec_is_built_from_arrays() {
    let dir = std::env::temp_dir().join(format!("siox_vec_from_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("vec");
    let source = r#"module m;
fn total(v: Vec<integer>) -> integer {
    let sum: integer = 0;
    for x in v { sum = sum + x; }
    return sum;
}
fn word_count(v: Vec<String>) -> integer {
    return v.len();
}
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer> = Vec<integer>([1, 2, 3]);
    v.push(4);
    let none: Vec<integer> = [];
    let words: Vec<String> = Vec<String>(["a", "bc"]);
    let fixed: [String; 2] = ["d", "ef"];
    let rows: Vec<Vec<integer>> = [[1], [2, 3]];
    let w: Vec<integer> = [7];
    print!("<{} {} {} {} {} {} {} {}>", v, none.len(), words, rows.len(), rows[1], total(Vec<integer>([5, 6])), w, word_count(Vec<String>(fixed)));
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
    assert!(
        out.contains("<[1, 2, 3, 4] 0 [a, bc] 2 [2, 3] 11 [7] 2>"),
        "{out}"
    );
}
