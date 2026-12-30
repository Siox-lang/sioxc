//! An index known to be out of range stops the test where it is first used, and
//! the program builds. A second use needs no check of its own, and the element
//! that is not there had "no native lowering".
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;

const WAYS: [(Calls, bool); 4] = [
    (Calls::Chosen, false),
    (Calls::Called, false),
    (Calls::InPlace, false),
    (Calls::Chosen, true),
];

/// What the one test of `source` prints, the same in each of [`WAYS`].
fn run(name: &str, source: &str) -> String {
    let source = format!("module app;\nuse std::bits::*;\nuse std::logic::*;\n{source}");
    let mut all = WAYS.iter().enumerate().map(|(way, &(calls, debug))| {
        let file = format!("siox_known_index_{name}_{way}_{}", std::process::id());
        let binary = std::env::temp_dir().join(file);
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory("app.siox", source.clone()),
                Emit::TestExecutable,
            )
            .with_tests(true)
            .with_debug(debug)
            .with_calls(calls)
            .with_output(&binary),
        );
        let said = compilation.render_diagnostics();
        assert!(compilation.succeeded(), "{name} {calls:?} {debug}: {said}");
        let output = std::process::Command::new(&binary).output().unwrap();
        let _ = std::fs::remove_file(&binary);
        String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
    });
    let first = all.next().unwrap();
    for other in all {
        assert_eq!(first, other, "{name}");
    }
    first
}

fn process(declared: &str, body: &str) -> String {
    format!("{declared}\n#[test] entity T {{}}\nimpl T {{ process {{\n{body}\n}} }}\n")
}

/// The element types an array holds each in its own way.
const ARRAYS: [(&str, &str, &str); 5] = [
    ("integer", "[1, 2, 3]", "2 1 3"),
    ("unsigned<8>", "[1, 2, 3]", "2 1 3"),
    ("Logic", "['1', '0', 'X']", "'0' '1' 'X'"),
    (
        "(integer, Bool)",
        "[(1, true), (2, false), (3, true)]",
        "(2, false) (1, true) (3, true)",
    ),
    (
        "[integer; 2]",
        "[[1, 2], [3, 4], [5, 6]]",
        "[3, 4] [1, 2] [5, 6]",
    ),
];

#[test]
fn swap_takes_any_index_and_element() {
    for (at, (ty, value, swapped)) in ARRAYS.iter().enumerate() {
        let lets = format!("let a: [{ty}; 3] = {value};");
        let show = "print!(\"{} {} {}\", a[0], a[1], a[2]);";
        for (way, call) in [
            "a.swap(0, 1);",
            "let i: integer = 1; a.swap(0, i);",
            "let i: integer = 0; a.swap(i, i + 1);",
        ]
        .iter()
        .enumerate()
        {
            let text = run(
                &format!("swap_{at}_{way}"),
                &process("", &format!("{lets} {call} {show}")),
            );
            assert!(
                text.contains(&format!("\n{swapped}\n")),
                "{ty} {call}: {text}"
            );
        }
        for (way, call) in [
            "a.swap(0, 7);",
            "let i: integer = 7; a.swap(0, i);",
            "let i: integer = -1; a.swap(i, 0);",
        ]
        .iter()
        .enumerate()
        {
            let body = format!("{lets}\n{call} {show}");
            let text = run(&format!("past_{at}_{way}"), &process("", &body));
            assert!(
                text.contains("is outside declared range 0..2"),
                "{ty} {call}: {text}"
            );
            // At the call: `swap` is `#[track_caller]`.
            assert!(text.contains("--> app.siox:8:"), "{ty} {call}: {text}");
        }
    }
}

#[test]
fn a_function_of_the_program_uses_such_an_index_twice() {
    let declared =
        "fn raise(a: [integer; 3], at: integer) { let k: integer = a[at]; a[at] = k + 1; }
struct Bank { pub words: [unsigned<8>; 4] }
impl Bank { pub fn bump(at: integer) { words[at] = words[at] + 1; words[at] = words[at] + 1; } }";
    for (name, body, line) in [
        ("plain", "let a: [integer; 3] = [1, 2, 3]; raise(a, 7); print!(\"{}\", a[0]);", 4),
        ("method", "let b: Bank = { .words = [1, 2, 3, 4] }; b.bump(4); print!(\"{}\", b.words[0]);", 6),
        ("statement", "let a: [integer; 3] = [1, 2, 3]; let i: integer = 7;\na[0] = a[i]; a[i] = 1; print!(\"{}\", a[0]);", 10),
        ("vector", "let v: unsigned<8> = 0; let i: integer = 9; let b: Logic;\nb = v[i]; v[i] = '1'; print!(\"{} {}\", b, v);", 10),
    ] {
        let text = run(name, &process(declared, body));
        assert!(text.contains("is outside declared range"), "{name}: {text}");
        assert!(text.contains(&format!("--> app.siox:{line}:")), "{name}: {text}");
    }
    let text = run(
        "fits",
        &process(declared, "let a: [integer; 3] = [1, 2, 3]; raise(a, 2); let b: Bank = { .words = [1, 2, 3, 4] }; b.bump(0);\nprint!(\"{} {}\", a[2], b.words[0]);"),
    );
    assert!(text.contains("\n4 3\n"), "{text}");
}

/// In a design the index is a signal. (One known when the design is built is an
/// error of the build.)
#[test]
fn swap_works_in_hardware() {
    let design = |value: &str| {
        format!(
            "entity D {{ at: integer in, q: integer out, r: integer out }}
impl D {{ process {{ let a: [integer; 3] = [1, 2, 3]; a.swap(0, at); q = a[0]; r = a[1]; }} }}
#[test] entity T {{}}
impl T {{ let at: integer = 1; let q: integer; let r: integer;
    let d: D = {{ .at = at, .q = q, .r = r }};
    process {{ await 1ns; print!(\"{{}} {{}}\", q, r); at = {value}; await 1ns; print!(\"{{}} {{}}\", q, r); }} }}
"
        )
    };
    let text = run("signal", &design("0"));
    assert!(text.contains("\n2 1\n1 2\n"), "{text}");
    let text = run("signal_past", &design("3"));
    assert!(
        text.contains("\n2 1\n") && text.contains("index 3 is outside declared range 0..2"),
        "{text}"
    );
    assert!(text.contains("--> app.siox:5:"), "{text}");
}
