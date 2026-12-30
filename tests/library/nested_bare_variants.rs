//! A bare variant in a variant's field is that variant, not a name that binds
//! the field: `Some(None) => 0` took every `Some`, `Some(Some(4))` included.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn some_none_matches_only_an_empty_option() {
    let source = "module m;
fn value(o: Option<Option<integer>>) -> integer {
    return match o { Some(None) => 0, Some(Some(x)) => x + 1, None => -1 };
}
fn statement(o: Option<Option<integer>>) -> integer {
    match o { Some(None) => { return 0; } Some(Some(x)) => { return x + 1; } None => {} }
    return -1;
}
#[test] entity Tb {}
impl Tb { process {
    assert_eq!(value(Some(None)), 0);
    assert_eq!(value(Some(Some(4))), 5);
    assert_eq!(value(None), -1);
    assert_eq!(statement(Some(None)), 0);
    assert_eq!(statement(Some(Some(4))), 5);
    assert_eq!(statement(None), -1);
} }
";
    let dir = std::env::temp_dir().join(format!("siox_bare_variants_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("m");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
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
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
}
