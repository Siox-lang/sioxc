//! `assert_eq!`, `assert_ne!`, `matches!`, `unreachable!` and `todo!` of
//! `core::macros`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Compile `source` as a test executable and run it: whether every test
/// passed, and its output. An `Err` holds the diagnostics.
fn run(name: &str, source: &str) -> Result<(bool, String), String> {
    let binary = std::env::temp_dir().join(format!("siox_asserts_{}_{name}", std::process::id()));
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

const SETUP: &str = r#"
enum Color { Red, Green }
#[derive(Eq)]
struct Point { pub x: integer, pub y: unsigned<8> }
enum Msg { Quit, Move(integer), Say(String) }
impl Eq<Msg> for Msg {
    fn eq(rhs: Msg) -> Bool {
        let same: Bool = false;
        match self {
            Msg::Quit => { same = matches!(rhs, Msg::Quit); }
            Msg::Move(a) => { match rhs { Msg::Move(b) => { same = a == b; } _ => {} } }
            Msg::Say(a) => { match rhs { Msg::Say(b) => { same = a == b; } _ => {} } }
        }
        return same;
    }
}
entity Add { a: unsigned<4> in, y: unsigned<4> out }
impl Add { y = a + 1; }
fn twice(n: integer) -> integer { return n * 2; }
fn sum(v: Vec<integer>) -> integer {
    let total: integer = 0;
    for x in v { total = total + x; }
    return total;
}
"#;

const LOCALS: &str = r#"
    let n: integer = 3; let i: integer = 1; let r: real = 1.5; let t: time = 5ns;
    let u: unsigned<8> = 200; let s: signed<8> = -5; let wide: unsigned<100> = 7;
    let l: Logic = 'X'; let word: [Logic; 4] = "10XZ"; let yes: Bool = true;
    let c: Color = Color::Green; let p: Point = { .x = 1, .y = 2 };
    let m: Msg = Msg::Move(3); let text: String = "héy"; let pair: (integer, Bool) = (1, true);
    let v: Vec<integer> = [1, 2]; let a: [integer; 3] = [1, 2, 3]; let some: Option<integer> = Option::Some(4);
    await 1ns;
"#;

/// Operands that are equal, with how they print.
const EQUAL: &[(&str, &str, &str)] = &[
    ("n", "3", "3"),
    ("twice(n)", "6", "6"),
    ("sum(v)", "n", "3"),
    ("some.unwrap()", "4", "4"),
    ("r", "1.5", "1.5"),
    ("r * 2.0", "3", "3.0"),
    ("t", "5ns", "5000000"),
    ("u", "200", "200"),
    ("u + 100", "44", "44"),
    ("s - 1", "-6", "-6"),
    ("wide", "7", "7"),
    ("dut.y", "6", "6"),
    ("u[3..0]", "8", "8"),
    ("l", "'X'", "'X'"),
    ("word", "\"10XZ\"", "10XZ"),
    ("word[1..2]", "\"0X\"", "0X"),
    ("yes", "n == 3", "true"),
    ("c", "Color::Green", "Green"),
    ("p", "{ .x = 1, .y = 2 }", "Point { x: 1, y: 2 }"),
    ("m", "Msg::Move(3)", "Move(3)"),
    ("text", "\"héy\"", "\"héy\""),
    ("pair", "(1, true)", "(1, true)"),
    ("v", "v", "[1, 2]"),
    ("v[i]", "2", "2"),
    ("a", "[1, 2, 3]", "[1, 2, 3]"),
];

fn cases(macro_name: &str) -> String {
    let mut source = format!("module m;\n{SETUP}");
    for (index, (left, right, _)) in EQUAL.iter().enumerate() {
        source.push_str(&format!(
            "#[test] entity T{index} {{}}\nimpl T{index} {{\n    let input: unsigned<4> = 5;\n    \
             let dut: Add = {{ .a = input }};\n    process {{{LOCALS}    \
             {macro_name}!({left}, {right});\n    }}\n}}\n"
        ));
    }
    source
}

#[test]
fn equal_operands_of_every_type_pass_assert_eq() {
    let (passed, out) = run("equal", &cases("assert_eq")).unwrap();
    assert!(passed, "{out}");
}

#[test]
fn equal_operands_fail_assert_ne_and_are_printed() {
    let (_, out) = run("not_equal", &cases("assert_ne")).unwrap();
    for (index, (left, right, printed)) in EQUAL.iter().enumerate() {
        let expected = format!(
            "test m::T{index} ... FAILED\n    assertion failed: left: {printed}, right: {printed}\n"
        );
        assert!(
            out.contains(&expected),
            "{left} != {right}: {expected} in {out}"
        );
    }
}

#[test]
fn a_failure_prints_both_with_the_message_and_the_line_of_the_caller() {
    let (_, out) = run(
        "message",
        r#"module m;
macro same($a: expr, $b: expr) { assert_eq!($a, $b); }
fn check(got: integer, want: integer) { assert_eq!(got, want, "step {} of {}", want, 9); }
#[test] entity Plain {}
impl Plain { process { let n: integer = 3; assert_eq!(n, 4); print!("went on"); } }
#[test] entity Message {}
impl Message { process { check(3, 3); check(3, 4); print!("went on"); } }
#[test] entity Macro {}
impl Macro { process { let n: integer = 3; same!(n, 5); } }
"#,
    )
    .unwrap();
    for expected in [
        "assertion failed: left: 3, right: 4\n",
        "step 4 of 9 (left: 3, right: 4)\n",
        "assertion failed: left: 3, right: 5\n",
        "message.siox:9:44\n",
    ] {
        assert!(out.contains(expected), "{expected} in {out}");
    }
    assert!(!out.contains("\nwent on"), "{out}");
}

#[test]
fn operands_are_evaluated_once_and_the_message_only_on_failure() {
    let (passed, out) = run(
        "once",
        r#"module m;
fn seen(n: integer) -> integer { print!("<{}>", n); return n; }
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer> = [1, 2, 3];
    assert_eq!(v.pop().unwrap(), 3);
    assert_eq!(v.len(), 2);
    assert_ne!(seen(7), 8, "{}", seen(9));
} }
#[test] entity Fails {}
impl Fails { process { assert_eq!(seen(5), 6, "{}", seen(4)); } }
"#,
    )
    .unwrap();
    assert!(!passed && out.contains("test m::Tb ... ok"), "{out}");
    let counts = [7, 9, 5, 4].map(|n| out.matches(&format!("<{n}>")).count());
    assert_eq!(counts, [1, 0, 1, 1], "{out}");
    assert!(out.contains("4 (left: 5, right: 6)"), "{out}");
}

/// The failure of an argument is reported, not a comparison of the value
/// that stands in for it.
#[test]
fn a_failing_argument_stops_the_test_before_the_assertion() {
    let (_, out) = run(
        "arguments",
        r#"module m;
#[test] entity Operand {}
impl Operand { process { let zero: integer = 0; assert_eq!(10 / zero, 0); print!("went on"); } }
#[test] entity Message {}
impl Message { process {
    let zero: integer = 0;
    assert_eq!(zero, 0, "{}", 10 / zero);
    assert_eq!(zero, 1, "{}", 10 / zero);
} }
#[test] entity Element {}
impl Element { process { let v: Vec<integer> = [1]; let at: integer = 5; assert_eq!(v[at], 7); } }
"#,
    )
    .unwrap();
    assert!(
        out.matches("division by zero").count() == 2
            && out.contains("index 5 is outside")
            && !out.contains("left:")
            && !out.contains("\nwent on"),
        "{out}"
    );
}

#[test]
fn matches_tells_whether_a_value_has_a_pattern() {
    let (passed, out) = run(
        "matches",
        r#"module m;
enum Color { Red, Green, Blue }
entity IsGreen { c: Color in, y: Bool out }
impl IsGreen { y = matches!(c, Color::Green); }
#[test] entity Tb {}
impl Tb {
    let c: Color = Color::Green;
    let y: Bool;
    let dut: IsGreen = { .c = c, .y = y };
    process {
        let some: Option<integer> = Option::Some(4);
        assert!(matches!(some, Option::Some(_)) and not matches!(some, Option::None));
        assert_eq!(matches!(4, 1..3), false);
        await 1ns;
        print!("{} {}", y, matches!(c, Color::Red | Color::Blue));
        c = Color::Red;
        await 1ns;
        if not matches!(c, Color::Green) { print!("now {}", y); }
    }
}
"#,
    )
    .unwrap();
    assert!(
        passed && out.contains("true false\n") && out.contains("now false\n"),
        "{out}"
    );
}

#[test]
fn unreachable_and_todo_stop_the_test() {
    let (_, out) = run(
        "stops",
        r#"module m;
#[test] entity A {}
impl A { process { unreachable!(); print!("went on"); } }
#[test] entity B {}
impl B { process { let n: integer = 4; unreachable!("state {}", n); } }
#[test] entity C {}
impl C { process { todo!(); print!("went on"); } }
#[test] entity D {}
impl D { process { todo!("the {} part", "second"); } }
"#,
    )
    .unwrap();
    for expected in [
        "    internal error: entered unreachable code\n",
        "    internal error: entered unreachable code: state 4\n",
        "    not yet implemented\n",
        "    not yet implemented: the second part\n",
        "stops.siox:3:20\n",
    ] {
        assert!(out.contains(expected), "{expected:?} in {out}");
    }
    assert!(
        !out.contains("\nwent on") && out.contains("4 failed"),
        "{out}"
    );
}

#[test]
fn wrong_assertions_are_diagnosed_as_assert_is() {
    let diagnostics = run(
        "wrong",
        r#"module m;
struct Bare { pub a: integer }
entity E { a: Bit in }
impl E { process { assert_eq!(a, '1'); } }
#[test] entity Tb {}
impl Tb { process {
    let b: Bare = { .a = 1 }; let n: integer = 3; let text: String = "x";
    assert_eq!(b, b);
    assert_eq!(n, 3, text);
    assert_ne!(n, 4, "{}");
    assert_eq!(n);
    assert_eq!(n, "abc");
} }
"#,
    )
    .unwrap_err();
    for expected in [
        "`assert_eq` is only available in a testbench",
        "no `==` operator for `Bare`",
        "`assert_eq!` message must be a string literal",
        "format string takes 1 argument(s) but 0 were given",
        "no form of `assert_eq!` accepts these arguments",
        "cannot compare integer and [Char; 3] with `==`",
    ] {
        assert!(
            diagnostics.contains(expected),
            "{expected} in {diagnostics}"
        );
    }
}

#[test]
fn an_operand_without_a_printed_form_is_refused() {
    let diagnostics = run(
        "unprintable",
        r#"module m;
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer> = [1];
    let nested: Vec<Vec<integer>> = [v];
    assert_eq!(nested, nested);
} }
"#,
    )
    .unwrap_err();
    assert!(
        diagnostics.contains("this operand has no form to print")
            && diagnostics.contains("unprintable.siox:6:16"),
        "{diagnostics}"
    );
}
