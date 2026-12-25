//! A `time` counts femtoseconds in 64 bits. A literal past them is an error
//! where it is written: it had "no native lowering".

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn diagnostics(literal: &str) -> String {
    let source = format!(
        "module app;\nuse std::sim::*;\n#[test] entity T {{}}\n\
         impl T {{ process {{\n{literal}\n}} }}\n"
    );
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(
            CompileRequest::new(SourceInput::memory("app.siox", source), Emit::Ir).with_tests(true),
        )
        .render_diagnostics()
}

#[test]
fn a_time_literal_past_64_bits_is_an_error() {
    for (statement, literal, past) in [
        ("let u: time = 99999s;", "99999s", "exceeds"),
        (
            "await 99999999999999999999ns;",
            "99999999999999999999ns",
            "does not fit",
        ),
        ("let u: time = 1ns + 40000s;", "40000s", "exceeds"),
    ] {
        let said = diagnostics(statement);
        let message = format!("`{literal}` {past} the native 64-bit femtosecond timeline");
        assert_eq!(said.matches(&message).count(), 1, "{statement}: {said}");
        assert_eq!(said.matches("error").count(), 1, "{statement}: {said}");
        assert!(said.contains("app.siox:5:"), "{statement}: {said}");
    }
}

#[test]
fn the_longest_time_literals_are_none() {
    for statement in [
        "let _u: time = 9223s;",
        "await 9223372036854775807fs;",
        "await 1.5ns;",
    ] {
        assert_eq!(diagnostics(statement), "", "{statement}");
    }
}
