//! Regression for sioxc #423: an initialized nested unconstrained array
//! (`let rows: [[integer]] = [[10, 20], [30, 40]];`) typed only its outer
//! level from the literal, so `rows[0]` was lowered as a fixed element of a
//! runtime array and the test stopped. Every unconstrained level takes the
//! literal's length (vec phase 5): it is an `[[integer; 2]; 2]`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile(name: &str, source: &str, emit: Emit) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_issue_423_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            emit,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

#[test]
fn a_nested_literal_sizes_every_level() {
    let (ok, diagnostics, binary) = compile(
        "rows",
        "module m;\n\
         #[test] entity Tb {}\n\
         impl Tb { process {\n\
             let rows: [[integer]] = [[10, 20], [30, 40]];\n\
             print!(\"{} {} {} {}\\n\", rows[0][1], rows::length, rows[1]::length, rows[1][0]);\n\
             rows[0][1] = 7;\n\
             print!(\"{}\\n\", rows[0][1]);\n\
         } }\n",
        Emit::TestExecutable,
    );
    assert!(ok, "{diagnostics}");
    let run = Command::new(&binary).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(out.contains("20 2 2 30"), "{out}");
    assert!(out.contains("\n7\n"), "{out}");
}

#[test]
fn a_ragged_or_growing_row_is_reported() {
    let (_, text, _) = compile(
        "ragged",
        "module m;\n\
         #[test] entity Tb {}\n\
         impl Tb { process {\n\
             let ragged: [[integer]] = [[1, 2], [3]];\n\
             let rows: [[integer]] = [[1, 2]];\n\
             rows[0].push(3);\n\
         } }\n",
        Emit::Metadata,
    );
    assert!(
        text.contains("this row has 1 element(s), the first has 2"),
        "{text}"
    );
    assert!(text.contains("has no method `push`"), "{text}");
}
