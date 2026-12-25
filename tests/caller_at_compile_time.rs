//! What fails in a `#[track_caller]` function when the design is built is
//! reported at the call, as what fails when it runs is.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const DECLARED: &str = "module app;
use std::bits::*;
#[track_caller] fn low(a: [integer; 3], i: integer) -> integer { return a[i]; }
#[track_caller] fn both(a: [integer; 3], i: integer) -> integer { return low(a, i) + 1; }
#[track_caller] fn part(v: unsigned<8>, i: integer) -> Logic { return v[i]; }
#[track_caller] fn inverse(x: integer) -> integer { return 7 / x; }
fn plain(a: [integer; 3], i: integer) -> integer { return a[i]; }
fn through(a: [integer; 3], i: integer) -> integer { return low(a, i); }
";

/// Stands before what is blamed.
const HERE: &str = "/*!*/";

fn said(items: &str) -> (String, String) {
    let source = format!("{DECLARED}{items}\n");
    let at = source.rfind(HERE).map(|at| at + HERE.len()).unwrap_or(0);
    let line = source[..at].matches('\n').count() + 1;
    let column = at - source[..at].rfind('\n').unwrap_or(0);
    let said = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory("app.siox", source),
            Emit::Ir,
        ))
        .render_diagnostics();
    (said, format!("--> app.siox:{line}:{column}\n"))
}

/// The place of the error, after any warnings.
fn reported(said: &str) -> &str {
    let error = &said[said.find("error").unwrap_or(0)..];
    error.split_inclusive('\n').nth(1).unwrap_or_default()
}

#[test]
fn an_index_known_when_the_design_is_built() {
    let a = "let a: [integer; 3] = [1, 2, 3];";
    for (body, name) in [
        (
            format!("process {{ {a} a./*!*/swap(0, 7); q = a[0]; }}"),
            "swap",
        ),
        (
            format!("process {{ {a} a./*!*/swap(7, 0); q = a[0]; }}"),
            "swap",
        ),
        (format!("{a} q = 1 + /*!*/low(a, 7);"), "low"),
        // The caller of `low` is `both`, whose caller is this.
        (format!("{a} q = /*!*/both(a, -1);"), "low"),
        (
            "let v: unsigned<8> = 5; process { q = 0; if /*!*/part(v, 9) == '1' { q = 1; } }"
                .into(),
            "part",
        ),
        (
            format!("process {{ {a} for k in 2..3 {{ q = /*!*/low(a, k); }} }}"),
            "low",
        ),
    ] {
        let (said, place) = said(&format!(
            "entity E {{ q: integer out }}\nimpl E {{\n{body}\n}}"
        ));
        assert_eq!(said.matches("error").count(), 1, "{body}: {said}");
        assert!(said.contains("is outside `"), "{body}: {said}");
        let first = reported(&said);
        assert_eq!(first.trim_start(), place, "{body}: {said}");
        assert!(said.contains(&format!("in `{name}`")), "{body}: {said}");
        assert!(
            said.contains(&format!("`{name}` is `#[track_caller]`")),
            "{body}: {said}"
        );
    }
}

/// Without the directive, and at the end of a chain, the function is blamed.
#[test]
fn a_function_without_the_directive_is_blamed_itself() {
    let a = "let a: [integer; 3] = [1, 2, 3];";
    for (call, line, column) in [("plain(a, 7)", 7, 61), ("through(a, 7)", 8, 61)] {
        let (said, _) = said(&format!(
            "entity E {{ q: integer out }}\nimpl E {{ {a} q = {call}; }}"
        ));
        assert_eq!(said.matches("error").count(), 1, "{call}: {said}");
        let first = reported(&said);
        assert_eq!(
            first.trim(),
            format!("--> app.siox:{line}:{column}"),
            "{call}: {said}"
        );
    }
}

#[test]
fn a_constant() {
    for constant in [
        "/*!*/inverse(0)",
        "/*!*/low([1, 2, 3], 7)",
        "/*!*/both([1, 2, 3], 7)",
    ] {
        let (said, place) = said(&format!(
            "const K: integer = {constant};\nentity E {{ q: integer out }}\nimpl E {{ q = K; }}"
        ));
        assert!(
            said.contains("the value of `K` could not be computed"),
            "{constant}: {said}"
        );
        assert!(said.contains(&place), "{constant}: want {place}{said}");
        // Where it is read says so too, there again.
        assert_eq!(
            said.matches("--> ").count(),
            said.matches(&place).count(),
            "{said}"
        );
    }
}

/// The function of the note may be in another file.
#[test]
fn the_note_names_the_file() {
    let (said, _) = said(
        "entity E { q: integer out }\nimpl E {\nprocess { let a: [integer; 3] = [1, 2, 3]; a.swap(0, 7); q = a[0]; }\n}",
    );
    assert!(
        said.contains("= in `swap` (at <core>/array.siox:"),
        "{said}"
    );
}
