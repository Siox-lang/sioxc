//! `std::mem::take`: the value of a place, its default left behind.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_mem_take_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

/// What the test prints, line by line, without the runner's own lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let (ok, diagnostics, binary) = build(name, source);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{text}");
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn take_leaves_the_default() {
    let out = run(
        "takes",
        r#"module takes;
use std::mem::take;
enum Mode { Idle, Busy }
struct P { pub a: integer, pub b: Bool }
struct Q { pub a: integer }
impl Default for Q { static fn default() -> Q { return Q { .a = 42 }; } }
#[test] entity Tb {}
impl Tb { process {
    let n: integer = -7; let o: integer = take(n); print!("{} {}", o, n);
    print!("{} {}", take(n), n);
    let i: signed<8> = -3; let j: signed<8> = take(i); print!("{} {}", j, i);
    let r: real = 1.5; let t: real = take(r); print!("{} {}", t, r);
    let m: Mode = Mode::Busy; let k: Mode = take(m); print!("{} {}", k == Mode::Busy, m == Mode::Idle);
    let p: P = P { .a = 3, .b = true }; let z: P = take(p); print!("{} {} {} {}", z.a, z.b, p.a, p.b);
    let q: Q = Q { .a = 1 }; let y: Q = take(q); print!("{} {}", y.a, q.a);
    let xs: [integer; 2] = [1, 2]; let ys: [integer; 2] = take(xs); print!("{} {}", ys, xs);
    let g: Option<integer> = Some(3); let h: Option<integer> = take(g); print!("{} {}", h, g);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "-7 0",
            "0 0",
            "-3 0",
            "1.5 0",
            "true true",
            "3 true 0 false",
            "1 42",
            "[1, 2] [0, 0]",
            "Some(3) None",
        ]
    );
}

/// What is taken is the caller's own: filling the place again leaves it.
#[test]
fn take_empties_a_string_and_a_vec() {
    let out = run(
        "empties",
        r#"module empties;
use std::mem::take;
#[test] entity Tb {}
impl Tb { process {
    let s: String = "abc"; let t: String = take(s); s.push('x'); print!("{} {}", t, s);
    let v: Vec<integer> = [1, 2]; let w: Vec<integer> = take(v); print!("{} {}", w, v.len());
    v.push(3); print!("{} {}", v, w);
} }
"#,
    );
    assert_eq!(out, ["abc x", "[1, 2] 0", "[3] [1, 2]"]);
}
