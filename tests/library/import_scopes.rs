//! What an imported name means in each scope of a function: a block's `use`
//! and `let` end with it, whichever hid the other.

use siox::diag::{DiagnosticSink, FileId};
use siox::syntax::{imports, parse_module, pretty::print_module};

#[test]
fn each_scope_binds_and_hides_names_for_itself_only() {
    let sources = [
        "module lib;
         pub enum State { Idle, Busy }
         pub enum Other { Idle, Done }
         pub const N: integer = 1;",
        "module main;
         use lib::State::{Idle, Busy};
         const FIRST: State = Idle;
         fn local(x: integer, Busy: integer) -> integer {
             a0 = Idle; a1 = Busy;
             if c {
                 b0 = Idle;
                 let Idle: integer = 1;
                 b1 = Idle;
                 if c { d0 = Idle; use lib::Other::Idle; d1 = Idle; }
                 b2 = Idle;
             } else { e0 = Idle; use lib::N; e1 = N; let N: integer = 2; e2 = N; }
             a2 = Idle; a3 = N;
             for Idle in 0..1 { f0 = Idle; }
             a4 = Idle;
             use lib::Other::Idle;
             while c { g0 = Idle; }
             a5 = Idle;
             return 0;
         }
         fn next() -> integer { h0 = Idle; h1 = Busy; return 0; }",
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<_> = (0..)
        .zip(sources)
        .map(|(file, source)| parse_module(FileId(file), source, &mut sink))
        .collect();
    imports::desugar(&mut modules, &mut sink);
    assert_eq!(sink.error_count(), 0);
    let printed = print_module(&modules[1]);
    let read = |name: &str| {
        let (_, rest) = printed.split_once(&format!("{name} = ")).expect(name);
        rest.split(';').next().unwrap().to_string()
    };
    let expected = [
        ("FIRST: State", "State::Idle"),
        ("a0", "State::Idle"),
        // A parameter hides the import, in this function only.
        ("a1", "Busy"),
        ("b0", "State::Idle"),
        ("b1", "Idle"),
        ("d0", "Idle"),
        ("d1", "Other::Idle"),
        ("b2", "Idle"),
        ("e0", "State::Idle"),
        ("e1", "lib::N"),
        ("e2", "N"),
        ("a2", "State::Idle"),
        ("a3", "N"),
        ("f0", "Idle"),
        ("a4", "State::Idle"),
        ("g0", "Other::Idle"),
        ("a5", "Other::Idle"),
        ("h0", "State::Idle"),
        ("h1", "State::Busy"),
    ];
    for (name, path) in expected {
        assert_eq!(read(name), path, "`{name}` in\n{printed}");
    }
}
