//! A generic function over `ufixed<W, F>` reads `W` and `F` from its
//! argument: the format expands to `ufixed<W - F - 1 .. 0 - F>`, whose
//! bounds are solved against the argument's range (3..-4 gives F = 4,
//! W = 8). Unbound, a loop to `W - 1` failed native lowering.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn fixed_point_parameters_bind_from_the_argument() {
    let dir = std::env::temp_dir().join(format!("siox_generic_fixed_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("gf");
    let source = r#"module gf;
use std::fixed::ufixed;
use std::fixed::sfixed;
fn ones<W: integer, F: integer>(v: ufixed<W, F>) -> integer {
    let n: integer = 0;
    for k in 0..W - 1 {
        if v[v::high - k] == '1' { n = n + 1; }
    }
    return n;
}
fn shape<W: integer, F: integer>(v: sfixed<W, F>) -> integer { return F * 100 + W; }
fn width<W: integer>(v: unsigned<W>) -> integer { return W; }
#[test]
entity Tb {}
impl Tb {
    process {
        let v: ufixed<8, 4> = ufixed<8, 4>(15.9375);
        let h: ufixed<8, 4> = ufixed<8, 4>(2.5);
        let s: sfixed<12, 5> = sfixed<12, 5>(1.0);
        let u: unsigned<6> = 3;
        print!("<{} {} {} {}>\n", ones(v), ones(h), shape(s), width(u));
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("gf.siox"), source.to_string()),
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
    assert!(out.contains("<8 2 512 6>"), "{out}");
}
