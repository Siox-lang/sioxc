//! The same source gives the same diagnostics on every run. Names are kept in
//! hash maps, whose order differs from one map to the next, so each compile
//! here is another draw.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn diagnostics(source: &str) -> String {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory("repeat.siox", source),
            Emit::Metadata,
        ))
        .render_diagnostics()
}

#[test]
fn diagnostics_do_not_depend_on_hash_order() {
    for (source, expected) in [
        // Each of these types is as close to `Unit9` as the next.
        (
            "module m;\nstruct Unit3 {}\nstruct Unit1 {}\nstruct Unit4 {}\nstruct Unit2 {}\nentity E { x: Unit9 in }\n",
            "did you mean `Unit1`?",
        ),
        (
            "module m;\ntype A<T> = B<(T, T)>;\ntype B<T> = A<(T, T)>;\n",
            "alias `m::A` is defined in terms of itself",
        ),
        (
            "module m;\nstruct A(B);\nstruct B(C);\nstruct C(A);\n",
            "type `m::A` is defined in terms of itself",
        ),
    ] {
        let first = diagnostics(source);
        assert!(first.contains(expected), "{first}");
        for _ in 0..12 {
            assert_eq!(diagnostics(source), first);
        }
    }
}
