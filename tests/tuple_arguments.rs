//! A tuple type is a generic argument whatever it holds:
//! `Option<(Option<integer>, unsigned<4>)>` did not parse.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn a_tuple_argument_may_hold_applied_types() {
    let source = r#"module m;
struct Wrap<T> { pub v: T }
struct Two<A, B> { pub a: A, pub b: B }
fn f(o: Option<(Option<integer>, integer)>) -> integer {
    return match o { Some((_, x)) => x, None => 0 };
}
fn g(w: Wrap<((unsigned<4>, [integer; 2]), Bool)>) -> integer { return w.v.0.1[1]; }
#[test] entity Tb {}
impl Tb { process {
    let p: (Option<integer>, integer) = (Some(1), 4);
    let w: Wrap<(unsigned<4>, integer)> = { .v = (3, 7) };
    let n: Two<A = (unsigned<4>, Bit), B = (integer, integer)> = { .a = (2, '1'), .b = (5, 6) };
    let v: Vec<(unsigned<8>, integer)>;
    v.push((200, 1));
    print!("{} {} {}", f(Some(p)), w.v.0, w.v.1);
    print!("{} {} {}", n.a.0, n.b.1, v[0].0);
    print!("{}", g({ .v = ((1, [8, 9]), true) }));
} }
"#;
    let dir = std::env::temp_dir().join(format!("siox_tuple_arguments_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join("m")),
    );
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{said}");
    let output = Command::new(dir.join("m")).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("4 3 7\n2 6 200\n9\n"), "{text}");
}
