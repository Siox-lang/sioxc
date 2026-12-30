//! `Self` of a packed type in static functions, and the selection of one by its
//! argument.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_static_self_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

/// What the test prints, line by line, without the runner's own lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let (ok, diagnostics, binary) = build(name, source);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{text}");
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

/// `Self::length` is the applied type's, in a body with a loop as in one
/// without, and a method called in it has its receiver's.
#[test]
fn self_is_the_applied_type() {
    let out = run(
        "applied",
        r#"module applied;
pub trait Bits<S> { static fn bits(x: S) -> integer; }
impl Bits<integer> for unsigned {
    static fn bits(x: integer) -> integer {
        let s: integer = x;
        while s < 5 { s = s + 1; }
        return Self::length * 100 + s;
    }
}
impl Bits<signed> for unsigned {
    static fn bits(x: signed) -> integer { return Self::length * 100 + x.size(); }
}
pub trait Size { fn size() -> integer; }
impl Size for signed { fn size() -> integer { return Self::length; } }
pub trait Make { static fn make(v: integer) -> Option<Self>; }
impl Make for unsigned {
    static fn make(v: integer) -> Option<unsigned> {
        let r: unsigned<Self::length> = v;
        return Some(r);
    }
}
fn made<U: Make>(v: integer) -> Option<U> { return U::make(v); }
#[test] entity Tb {}
impl Tb { process {
    let i: integer = 3;
    print!("{} {}", unsigned<8>::bits(i), unsigned<4>::bits(i));
    let s: signed<7> = 1;
    print!("{} {}", unsigned<8>::bits(s), unsigned<9>::bits(s));
    let a: Option<unsigned<4>> = made(i);
    let b: Option<unsigned<9>> = made(300);
    print!("{} {}", a, b);
} }
"#,
    );
    assert_eq!(out, ["805 405", "807 907", "Some(3) Some(300)",]);
}
