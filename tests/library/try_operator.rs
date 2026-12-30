//! `e?` (owner, 2026-12-02: no try/catch, errors are values): in a function
//! returning an `Option` or a `Result`, a `None`/`Err` returns early and
//! anything else is the value inside. `syntax::try_op` lowers it before
//! resolution.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str, emit: Emit) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_try_operator_{}", std::process::id()));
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

fn run(name: &str, source: &str) -> String {
    let (ok, diagnostics, binary) = build(name, source, Emit::TestExecutable);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).replace('\n', "")
}

#[test]
fn question_mark_returns_none_and_err_early() {
    let out = run(
        "early",
        r#"module m;
use std::collections::{BTreeMap, VecDeque};
fn route(m: BTreeMap<integer, integer>, a: integer) -> Option<integer> {
    let hop: integer = m.get(a)?;
    return Some(m.get(hop)? + 100);
}
fn digit(c: Char) -> Result<integer, [Char; 5]> {
    if c >= '0' and c <= '9' { return Ok(std::text::unicode(c) - 48); }
    return Err("digit");
}
fn number(a: Char, b: Char) -> Result<integer, [Char; 5]> {
    return Ok(digit(a)? * 10 + digit(b)?);
}
fn take2(q: VecDeque<integer>) -> Option<integer> {
    return Some(q.pop_front()? + q.pop_front()?);
}
#[test] entity Tb {}
impl Tb { process {
    let m: BTreeMap<integer, integer>;
    m.insert(1, 2); m.insert(2, 7);
    print!("<{} {} {}>", route(m, 1), route(m, 2), route(m, 5));
    print!("<{} {} {}>", number('4', '2'), number('x', '2'), number('4', 'y'));
    let q: VecDeque<integer>;
    q.push_back(3); q.push_back(4); q.push_back(5);
    print!("<{} {}>", take2(q), take2(q));
} }
"#,
    );
    assert!(
        out.contains("<Some(107) None None><Ok(42) Err(digit) Err(digit)><Some(7) None>"),
        "{out}"
    );
}

#[test]
fn question_mark_works_in_hardware() {
    let out = run(
        "hardware",
        r#"module m;
use std::bits::unsigned;
fn half(v: unsigned<8>) -> Option<unsigned<8>> { if v == 0 { return None; } return Some(v >> 1); }
fn quarter(v: unsigned<8>) -> Option<unsigned<8>> { return half(half(v)?); }
pub entity Q { a: unsigned<8> in, y: unsigned<8> out }
impl Q { process { let q: Option<unsigned<8>> = quarter(a); match q { Some(v) => { y = v; } None => { y = 0; } } } }
#[test] entity Tb {}
impl Tb {
    let a: unsigned<8> = 200;
    let y: unsigned<8>;
    let dut: Q = Q { .a = a, .y = y };
    process { await 1ns; print!("<{}>", y); }
}
"#,
    );
    assert!(out.contains("<50>"), "{out}");
}

#[test]
fn question_mark_needs_a_function_returning_option_or_result() {
    let (_, text, _) = build(
        "places",
        r#"module m;
fn f(o: Option<integer>) -> integer { return o? + 1; }
fn g(o: Option<integer>, b: Bool) -> Option<integer> {
    while o? > 0 { return None; }
    if b { return None; } else if o? > 1 { return None; }
    let x: integer = if b { o? } else { 0 };
    let y: Bool = b and o? > 0;
    return Some(x);
}
"#,
        Emit::Metadata,
    );
    for expected in [
        "`?` returns early, so it needs a function that returns an `Option` or a `Result`",
        "`?` is not supported in a `while` condition",
        "`?` is not supported in an `else if` condition",
        "`?` is not supported in an `if` expression's branch",
        "`?` is not supported in the right of `and`/`or`",
    ] {
        assert!(text.contains(expected), "{expected} in {text}");
    }
    // A reported `?` stands in as `unwrap()`, so nothing else follows.
    assert_eq!(text.matches("error[").count(), 5, "{text}");
}

#[test]
fn errors_convert_and_shared_functions_return_results() {
    // `?`'s error converts through an `Assign`; `pass` is big enough to be a
    // shared (not inlined) function, whose payload-enum result is built in
    // its layout.
    let out = run(
        "convert",
        r#"module m;
enum Small { Bad }
enum Big { Wrapped, Other }
impl Assign<Small> for Big { static fn assign(value: Small) -> Big { return Big::Wrapped; } }
fn low(x: integer) -> Result<integer, Small> { if x < 0 { return Err(Small::Bad); } return Ok(x); }
fn high(x: integer) -> Result<integer, Big> { return Ok(low(x)? + 1); }
fn same(x: integer) -> Result<integer, integer> { if x < 0 { return Err(1); } return Ok(x); }
fn pass(x: integer) -> Result<integer, integer> {
    let r: Result<integer, integer> = same(x);
    if r.is_err() { return Ok(6); }
    return Ok(5);
}
#[test] entity Tb {}
impl Tb { process {
    print!("<{} {} {} {}>", high(4), high(-1), pass(1), pass(-1));
} }
"#,
    );
    assert!(out.contains("<Ok(5) Err(Wrapped) Ok(5) Ok(6)>"), "{out}");
}
