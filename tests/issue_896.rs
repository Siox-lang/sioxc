//! `--emit source` and `--emit expanded` print valid, equivalent Siox for
//! postfix `?`, trait associated types, and generic and payload enums
//! (#896): each printed form checks again, and printing is idempotent.

use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, SourceInput};

const SOURCE: &str = r#"module pretty_bugs;

pub trait Iter {
    type Item;
    fn next() -> Self::Item;
}

pub enum Cmd<T> {
    Nop,
    Load(T),
    Store { addr: integer, val: T },
}

pub enum Msg { Ping, Data(integer) }

fn check_try(o: Option<integer>) -> Option<integer> {
    let v: integer = o?;
    return Some(v + 1);
}

fn route(m: Msg) -> integer {
    return match m { Msg::Ping => 0, Msg::Data(x) => x };
}
"#;

/// Compile `text` for `emit`: whether it succeeded, its diagnostics, and
/// any text artifact.
fn compile(name: &str, text: &str, emit: Emit) -> (bool, String, String) {
    let dir = std::env::temp_dir().join(format!("siox_i896_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), text.to_string()),
            emit,
        ));
    let artifact = match &compilation.artifact {
        Some(Artifact::Text(text)) => text.clone(),
        _ => String::new(),
    };
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        artifact,
    )
}

#[test]
fn printed_source_round_trips() {
    let (_, _, printed) = compile("source", SOURCE, Emit::Source);
    for expected in [
        "let v: integer = o?;",
        "    type Item;",
        "pub enum Cmd<T> {",
        "    Load(T),",
        "    Store { addr: integer, val: T }",
        "    Data(integer)",
    ] {
        assert!(
            printed.contains(expected),
            "missing {expected:?} in:\n{printed}"
        );
    }
    let (ok, diagnostics, again) = compile("reprinted", &printed, Emit::Source);
    assert!(ok, "{diagnostics}\n{printed}");
    assert_eq!(printed, again, "printing is idempotent");
    let (ok, diagnostics, _) = compile("checked", &printed, Emit::Metadata);
    assert!(ok, "{diagnostics}\n{printed}");
}

#[test]
fn expanded_source_keeps_the_lowered_sum_types() {
    let (ok, diagnostics, expanded) = compile("expanded", SOURCE, Emit::Expanded);
    assert!(ok, "{diagnostics}");
    assert!(expanded.contains("Msg__Tag"), "{expanded}");
    let (ok, diagnostics, _) = compile("expanded_checked", &expanded, Emit::Metadata);
    assert!(ok, "{diagnostics}\n{expanded}");
}
