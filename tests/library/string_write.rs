//! `write!(s, "..", args)` appends to a `String`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Compile `source` as a test executable and run it: whether every test
/// passed, and its output. An `Err` holds the diagnostics.
fn run(name: &str, source: &str) -> Result<(bool, String), String> {
    let binary = std::env::temp_dir().join(format!("siox_write_{}_{name}", std::process::id()));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(format!("{name}.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    if !compilation.succeeded() {
        return Err(compilation.render_diagnostics());
    }
    let run = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_file(&binary);
    let out = String::from_utf8_lossy(&run.stdout).into_owned();
    Ok((run.status.success(), out))
}

#[test]
fn write_appends_to_every_place_that_holds_a_string() {
    let (passed, out) = run(
        "places",
        r#"module m;
struct Log { pub text: String, pub lines: integer }
impl Log { pub fn add(n: integer) { write!(self.text, "[{}]", n); self.lines = self.lines + 1; } }
enum Msg { Quit, Say(String) }
fn put(target: String, n: integer) { write!(target, "<{}>", n); }
fn seen(n: integer) -> integer { print!("seen {}", n); return n; }
macro row($s: expr, $a: expr) { write!($s, "{},", $a); write!($s, "{}|", format!("{}", $a)); }
#[test] entity Tb {}
impl Tb { process {
    let s: String = "a";
    write!(s, "b{}{{}}", 3);
    write!(s, "é");
    let copy: String = s;
    write!(s, "{}{}", s, s.len());
    print!("1 {} {}", copy, s);

    let unset: String;
    write!(unset, "{:>3}|{:?}", 7, copy);
    write!(unset, "");
    print!("2 {}", unset);

    let log: Log = { .text = "", .lines = 0 };
    log.add(4); log.add(5);
    write!(log.text, "end");
    print!("3 {} {}", log.text, log.lines);

    let names: Vec<String> = ["p", "q"];
    write!(names[seen(1)], "{}", 9);
    print!("4 {:?}", names);

    put(copy, 1);
    print!("5 {}", copy);

    let rows: String;
    for k in 0..1 { row!(rows, k); }
    print!("6 {}", rows);

    match Msg::Say("m") {
        Msg::Say(text) => { write!(text, "!"); print!("7 {}", text); }
        Msg::Quit => {}
    }
} }
"#,
    )
    .unwrap();
    assert!(passed, "{out}");
    for expected in [
        "1 ab3{}é ab3{}éab3{}é6\n",
        "2   7|\"ab3{}é\"\n",
        "3 [4][5]end 2\n",
        "4 [\"p\", \"q9\"]\n",
        "5 ab3{}é<1>\n",
        "6 0,0|1,1|\n",
        "7 m!\n",
    ] {
        assert!(out.contains(expected), "{expected} in {out}");
    }
    assert_eq!(out.matches("seen 1").count(), 1, "{out}");
}

#[test]
fn a_failing_argument_stops_the_test_before_the_text_is_written() {
    let (passed, out) = run(
        "failing",
        r#"module m;
#[test] entity Tb {}
impl Tb { process {
    let zero: integer = 0;
    let s: String = "a";
    write!(s, "{}", 1 / zero);
    print!("went on {}", s);
} }
"#,
    )
    .unwrap();
    assert!(
        !passed && out.contains("division by zero") && !out.contains("\nwent on"),
        "{out}"
    );
}

#[test]
fn write_refuses_what_holds_no_text() {
    let diagnostics = run(
        "wrong",
        r#"module m;
const FIXED: String = "a";
fn text() -> String { return "a"; }
#[test] entity Tb {}
impl Tb { process {
    let n: integer = 1; let s: String;
    write!(n, "x");
    write!(FIXED, "x");
    write!(text(), "x");
    write!(s, "{}");
    write!(s, n);
    print!("{}", format!(n));
} }
"#,
    )
    .unwrap_err();
    for expected in [
        "`write!` writes to a `Formatter` or a `String`",
        "cannot assign to `FIXED`, which is a `const`",
        "`text()` cannot be assigned to",
        "format string takes 1 argument(s) but 0 were given",
        "`write!` needs a string-literal format after what it writes to",
        "`format!` needs a string-literal format",
    ] {
        assert!(
            diagnostics.contains(expected),
            "{expected} in {diagnostics}"
        );
    }
    assert_eq!(diagnostics.matches("error").count(), 6, "{diagnostics}");
}
