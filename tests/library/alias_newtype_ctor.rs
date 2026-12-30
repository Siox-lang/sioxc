//! A type alias of a sized newtype as a constructor and signal type
//! (`type T8 = Tagged<8>; T8(6)`): the alias names the width, so the
//! signal is sized and the constructor resizes to it. An alias of a bare
//! family is still unsized.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable: its diagnostics when it fails,
/// else the run's stdout.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_alias_newtype_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    if !compilation.succeeded() {
        return compilation.render_diagnostics();
    }
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn aliases_of_sized_newtypes_construct() {
    let out = run(
        "alias_ctor",
        r#"module ac;
struct Tagged<W: integer>(unsigned<W>);
struct Byte(unsigned<8>);
type T8 = Tagged<8>;
type B2 = Byte;
type U4 = unsigned<4>;
#[test]
entity Tb {}
impl Tb {
    let s: T8 = T8(9);
    process {
        let b: T8 = T8(6);
        let c: B2 = B2(7);
        let d: U4 = U4(3);
        print!("b={} c={} d={} s={}\n", unsigned<8>(b), unsigned<8>(c), d, unsigned<8>(s));
    }
}
"#,
    );
    assert!(out.contains("b=6 c=7 d=3 s=9"), "{out}");
}

#[test]
fn an_alias_of_a_bare_family_is_unsized() {
    let out = run(
        "alias_unsized",
        r#"module au;
type U = unsigned;
#[test]
entity Tb {}
impl Tb {
    let s: U;
}
"#,
    );
    assert!(
        out.contains("unconstrained vector type for `s`") && out.contains("unsigned<8>`"),
        "{out}"
    );
}
