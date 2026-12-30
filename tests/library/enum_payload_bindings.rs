//! The names a `match` arm binds to the values an enum variant carries.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Compile `source` as a test executable and run it: whether every test
/// passed, and its output. An `Err` holds the diagnostics.
fn run(name: &str, source: &str) -> Result<(bool, String), String> {
    let binary = std::env::temp_dir().join(format!("siox_payload_{}_{name}", std::process::id()));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(format!("{name}.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    if !compilation.succeeded() {
        return Err(compilation.render_diagnostics());
    }
    let run = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_file(&binary);
    let out = String::from_utf8_lossy(&run.stdout).into_owned();
    Ok((run.status.success(), out))
}

/// A name the arm assigns is a copy of its own; each printed as the whole
/// variant, and two in one arm did not compile.
#[test]
fn a_bound_name_can_be_assigned() {
    let (passed, out) = run(
        "assigned",
        r#"module m;
struct Point { pub x: integer }
enum Msg { Quit, Say(String), Move(integer, integer), At(Point), Named { a: integer, b: integer } }
fn show(message: Msg) {
    match message {
        Msg::Quit => { print!("quit"); }
        Msg::Say(text) => { text = format!("{}!", text); print!("{}", text); }
        Msg::Move(x, y) => { x = x + 1; y = x + y; print!("{} {}", x, y); }
        Msg::At(p) => { p = { .x = 3 }; print!("{:?}", p); }
        Msg::Named { a, b } => { a = a + 1; b = a; print!("{} {}", a, b); }
    }
}
#[test] entity Tb {}
impl Tb { process {
    let say: Msg = Msg::Say("m");
    show(say);
    print!("{:?}", say);
    show(Msg::Move(1, 2));
    show(Msg::At({ .x = 1 }));
    show(Msg::Named { .a = 4, .b = 9 });
    show(Msg::Quit);
} }
"#,
    )
    .unwrap();
    assert!(
        passed && out.contains("\nm!\nSay(\"m\")\n2 4\nPoint { x: 3 }\n5 5\nquit\n"),
        "{out}"
    );
}
