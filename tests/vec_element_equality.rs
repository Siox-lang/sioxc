//! `Vec<T>` asks for `T: Eq` where elements are compared (`contains`, `dedup`,
//! `==`) and nowhere else, however deep the elements are: `Vec<T>` has `Eq`
//! when `T` has it, as in Rust.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

const DECLARATIONS: &str = r#"module equality;
use std::collections::VecDeque;
pub enum Color { Red, Green }
pub struct Raw { pub n: integer }
pub struct Equal { pub n: integer }
impl Eq<Equal> for Equal { fn eq(rhs: Equal) -> Bool { return self.n == rhs.n; } }
"#;

/// What building the test process `body` reports, or what it prints.
fn run(name: &str, body: &str) -> Result<String, String> {
    let source = format!(
        "{DECLARATIONS}#[test] entity T {{}}\nimpl T {{ process {{\n{body}\nprint!(\"end\"); }} }}\n"
    );
    let dir = std::env::temp_dir().join(format!("siox_equality_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let input = SourceInput::memory(dir.join(format!("{name}.siox")), source);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(input, Emit::TestExecutable)
            .with_tests(true)
            .with_output(&binary),
    );
    if !compilation.succeeded() {
        return Err(compilation.render_diagnostics());
    }
    let output = Command::new(&binary).output().expect("the test runs");
    let _ = std::fs::remove_file(&binary);
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[test]
fn elements_without_equality_are_held_at_any_depth() {
    let out = run(
        "held",
        r#"let v: Vec<Vec<Raw>> = [[Raw { .n = 1 }], []];
v.push([Raw { .n = 2 }, Raw { .n = 3 }]);
print!("a {} {}", v.len(), v[2][1].n);
let o: Vec<Vec<Option<integer>>> = [[None, Some(4)]];
print!("b {} {}", o[0][0].is_none(), o[0][1].unwrap());
let q: VecDeque<Vec<Raw>>;
q.push_back(v[0]);
print!("c {}", q.pop_front().unwrap()[0].n);"#,
    )
    .unwrap();
    for line in ["a 3 3", "b true 4", "c 1", "end"] {
        assert!(out.contains(line), "{line}: {out}");
    }
}

#[test]
fn comparing_elements_asks_for_equality_at_the_call() {
    for (name, body, message) in [
        (
            "contains",
            "let v: Vec<Vec<Raw>> = [[Raw { .n = 1 }]]; print!(\"{}\", v.contains(v[0]));",
            "`contains` needs `T: Eq<T>`",
        ),
        (
            "dedup",
            "let v: Vec<Raw> = [Raw { .n = 1 }]; v.dedup();",
            "`dedup` needs `T: Eq<T>`, and `Raw` is not",
        ),
        (
            "compare",
            "let v: Vec<Vec<Raw>> = [[Raw { .n = 1 }]]; let w: Vec<Vec<Raw>> = v; print!(\"{}\", v == w);",
            "cannot compare Vec with `==`",
        ),
    ] {
        let text = run(name, body).unwrap_err();
        assert!(text.contains(message), "{name}: {text}");
        // At the user's line, not in the body of std's method.
        assert!(!text.contains("vec.siox"), "{name}: {text}");
    }
}

#[test]
fn nested_elements_with_equality_are_compared() {
    let out = run(
        "compared",
        r#"let c: Vec<Vec<Color>> = [[Color::Red], [Color::Red], [Color::Green]];
c.dedup();
let e: Vec<Vec<Equal>> = [[Equal { .n = 1 }], [Equal { .n = 1 }]];
e.dedup();
let s: Vec<Vec<String>> = [["a"], ["a"], ["b"]];
s.dedup();
let t: Vec<Vec<(integer, Bool)>> = [[(1, true)], [(1, false)]];
print!("{} {} {} {}", c.len(), e.len(), s.len(), t.contains(t[1]));"#,
    )
    .unwrap();
    assert!(out.contains("2 1 2 true"), "{out}");
}
