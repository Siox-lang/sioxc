//! The rest of `Vec`'s growth API (`vec` proposal): `first`, `swap_remove`,
//! `extend`, `contains`, and `==` element by element (std's `Eq` impl,
//! called through the CFG since it loops). Two runtime arrays compared as
//! text before, so any two vectors were equal.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn vec_api_and_equality() {
    let dir = std::env::temp_dir().join(format!("siox_vec_api_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("api");
    let source = r#"module m;
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer> = [1, 2, 3, 4];
    let r: integer = v.swap_remove(1);
    print!("<{} {}>\n", r, v);
    let w: Vec<integer> = [9];
    v.extend(w);
    print!("<{} {} {} {}>\n", v, v.contains(9), v.contains(7), v.first().unwrap());
    let last: integer = v.swap_remove(v.len() - 1);
    print!("<{} {}>\n", last, v);
    let a: Vec<integer> = [1, 4, 3];
    let b: Vec<integer> = [1, 5, 3];
    print!("<{} {} {} {}>\n", v == a, v == w, v == b, v != w);
    let names: Vec<String>;
    names.push("ab");
    let more: Vec<String>;
    more.push("cd");
    names.extend(more);
    print!("<{} {} {}>\n", names.contains("cd"), names.contains("zz"), names);
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("api.siox"), source.to_string()),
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
    assert!(out.contains("<2 [1, 4, 3]>"), "{out}");
    assert!(out.contains("<[1, 4, 3, 9] true false 1>"), "{out}");
    assert!(out.contains("<9 [1, 4, 3]>"), "{out}");
    assert!(out.contains("<true false false true>"), "{out}");
    assert!(out.contains("<true false [ab, cd]>"), "{out}");
}
