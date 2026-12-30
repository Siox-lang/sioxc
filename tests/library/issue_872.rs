//! #872: a recursive function returning an aggregate — `Option<T>`,
//! `Result<T, E>` or a struct — lowers. Recursion stays a call to the
//! function's shared copy: that call is laid out from its type (a generic
//! one's arguments included), so its fields (`?`'s payload, `.a`) read, and
//! the shared copy builds a struct result in its layout.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn recursive_functions_return_aggregates() {
    let dir = std::env::temp_dir().join(format!("siox_issue_872_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("recursive");
    let source = r#"module m;
fn fact_opt(n: integer) -> Option<integer> {
    if n < 0 { return None; }
    if n <= 1 { return Some(1); }
    let sub: integer = fact_opt(n - 1)?;
    return Some(n * sub);
}
fn halve(n: integer) -> Result<integer, integer> {
    if n % 2 == 1 { return Err(n); }
    if n == 0 { return Ok(0); }
    return Ok(halve(n / 2)? + 1);
}
pub struct P { pub a: integer, pub b: integer }
fn fib_pair(n: integer) -> P {
    if n == 0 { return P { .a = 0, .b = 1 }; }
    let p: P = fib_pair(n - 1);
    return P { .a = p.b, .b = p.a + p.b };
}
#[test] entity Tb {}
impl Tb { process {
    let f5: Option<integer> = fact_opt(5);
    let p: P = fib_pair(10);
    print!("<{} {} {} {} {}>", f5, fact_opt(-1), p.a, fib_pair(11).a, f5.unwrap() == 120);
    print!("<{} {}>", halve(8), halve(12));
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("recursive.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let out =
        String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).replace('\n', "");
    assert!(
        out.contains("<Some(120) None 55 89 true><Err(1) Err(3)>"),
        "{out}"
    );
}
