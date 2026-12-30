//! `Vec::from([..])` and `Vec<T>::from([..])`: the impl's `[T; N]`
//! parameter takes `T` from the result and `N` from the literal. Lowered
//! untyped, the literal's elements took literal widths and the test failed
//! with incomplete Process IR lowering.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn vec_from_call_takes_its_element_type_from_the_result() {
    let dir = std::env::temp_dir().join(format!("siox_vec_from_call_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("vec");
    let source = r#"module m;
#[test] entity Tb {}
impl Tb { process {
    let a: Vec<integer> = Vec::from([4, 5]);
    let b: Vec<integer> = Vec<integer>::from([6, 7, 8]);
    let c: Vec<real> = Vec::from([1.5, 2.5]);
    let d: Vec<String> = Vec::from(["a", "bc"]);
    print!("<{} {} {} {}>", a, b, c, d);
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
    let output = Command::new(&binary).output().unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        out.contains("<[4, 5] [6, 7, 8] [1.5, 2.5] [a, bc]>"),
        "{out}"
    );
}
