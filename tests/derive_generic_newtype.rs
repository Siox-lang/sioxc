//! `#[derive(Eq, Ord)]` on a generic newtype (`struct Tagged<W:
//! integer>(unsigned<W>)`), once E-P040. The derived impl reads the value
//! as the bare family, `unsigned(self)`, and `Tagged<8>(5)` builds an
//! 8-bit value: it lowered unsized before.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn generic_newtypes_derive_eq_and_ord() {
    let dir = std::env::temp_dir().join(format!(
        "siox_derive_generic_newtype_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("gd");
    let source = r#"module gd;
#[derive(Eq, Ord)]
struct Tagged<W: integer>(unsigned<W>);
#[derive(Eq, Ord)]
struct Offset<W: integer>(signed<W>);
entity Cmp { a: Tagged<4> in, b: Tagged<4> in, eq: Bool out, lt: Bool out }
impl Cmp { eq = a == b; lt = a < b; }
#[test]
entity Tb {}
impl Tb {
    let x: Tagged<4> = Tagged<4>(3);
    let y: Tagged<4> = Tagged<4>(9);
    let eq: Bool;
    let lt: Bool;
    let c: Cmp = Cmp { .a = x, .b = y, .eq = eq, .lt = lt };
    process {
        let a: Tagged<8> = Tagged<8>(5);
        let b: Tagged<8> = Tagged<8>(5);
        let d: Tagged<8> = Tagged<8>(200);
        let m: Offset<8> = Offset<8>(-3);
        let n: Offset<8> = Offset<8>(2);
        await 1ns;
        print!("<{} {} {} {} {} {} {} {}>\n", a == b, a == d, a < d, d > a, m < n, unsigned<8>(d), eq, lt);
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("gd.siox"), source.to_string()),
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
        out.contains("<true false true true true 200 false true>"),
        "{out}"
    );
}
