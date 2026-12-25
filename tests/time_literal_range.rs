//! A `time` is counted in an `integer` of femtoseconds, and a literal longer
//! than that is an error where it is written: `let u: time = 10000s;` was
//! -8446744073709551616. A literal that is the whole delay of an `await` or
//! `after` may take all 64 bits of the timeline.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const TIMELINE: &str = "exceeds the native 64-bit femtosecond timeline";
const TIME: &str = "is longer than a `time` holds";

fn check(declared: &str, statement: &str) -> String {
    let source = format!(
        "module app;\nuse std::sim::*;\n{declared}\n#[test] entity T {{}}\n\
         impl T {{ let line: Bit; process {{ let u: time = 1ns;\n{statement}\nawait u;\n}} }}\n"
    );
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(
            CompileRequest::new(SourceInput::memory("app.siox", source), Emit::Ir).with_tests(true),
        )
        .render_diagnostics()
}

/// One error, which quotes `literal` and names the largest `time`.
fn refused(declared: &str, statement: &str, literal: &str, problem: &str) {
    let said = check(declared, statement);
    assert!(
        said.contains(&format!("`{literal}` {problem}")),
        "{statement}: {said}"
    );
    assert!(
        said.contains("the largest `time` is 9223372036854775807fs"),
        "{said}"
    );
    assert_eq!(said.matches("error").count(), 1, "{statement}: {said}");
}

#[test]
fn a_time_literal_longer_than_a_time_is_an_error() {
    for (statement, literal) in [
        ("let t: time = 10000s;", "10000s"),
        (
            "let t: time = 9223372036854775808fs;",
            "9223372036854775808fs",
        ),
        ("let t: time = 9223372036854776ps;", "9223372036854776ps"),
        ("let t: time = 9223372036855ns;", "9223372036855ns"),
        ("let t: time = 9223372037us;", "9223372037us"),
        ("let t: time = 9223373ms;", "9223373ms"),
        ("let t: time = 9223.4s;", "9223.4s"),
        ("let t: time = 12000.5s;", "12000.5s"),
        ("let t: time = -10000s;", "10000s"),
        (
            "let t: time = -9223372036854775809fs;",
            "9223372036854775809fs",
        ),
        ("let t: time = u + 10000s;", "10000s"),
        ("if u < 10000s { print!(\"0\"); }", "10000s"),
        ("print!(\"{}\", 10000s);", "10000s"),
        ("print!(\"{}\", integer(10000s));", "10000s"),
        // Only the literal by itself is a delay.
        ("await 10000s + 1ns;", "10000s"),
        ("await (10000s);", "10000s"),
        ("await line == '1' for (10000s);", "10000s"),
        ("line = '1' after (10000s);", "10000s"),
        ("line = '1' after 1ns + 10000s;", "10000s"),
    ] {
        refused("", statement, literal, TIME);
    }
    refused("const LONG: time = 10000s;", "await LONG;", "10000s", TIME);
    refused(
        "const ALL: [time; 2] = [1ns, 10000s];",
        "await ALL[0];",
        "10000s",
        TIME,
    );
    refused(
        "fn f(t: time) -> time { return t; }",
        "await f(10000s);",
        "10000s",
        TIME,
    );
    refused(
        "fn f() -> time { return 10000s; }",
        "await f();",
        "10000s",
        TIME,
    );
}

#[test]
fn a_delay_longer_than_the_timeline_is_an_error() {
    for (statement, literal, problem) in [
        ("await 40000s;", "40000s", TIMELINE),
        ("await 18446.8s;", "18446.8s", TIMELINE),
        ("line = '1' after 40000s;", "40000s", TIMELINE),
        ("let t: time = 99999s;", "99999s", TIMELINE),
        (
            "await 99999999999999999999ns;",
            "99999999999999999999ns",
            "does not fit the native 64-bit femtosecond timeline",
        ),
    ] {
        refused("", statement, literal, problem);
    }
}

#[test]
fn what_fits_is_no_error() {
    for statement in [
        "let _t: time = 9223372036854775807fs;",
        "let _t: time = -9223372036854775807fs;",
        "let _t: time = -9223372036854775808fs;",
        "let _t: time = u + -9223372036854775808fs;",
        "let _t: time = 9223.372s;",
        "let _t: time = 9_223s;",
        "await 10000s;",
        "await 1_8446s;",
        "await 18446.5s;",
        "await 18446744073709551615fs;",
        "await line == '1' for 10000s;",
        "line = '1' after 10000s;",
        "await 1.5ns;",
    ] {
        assert_eq!(check("", statement), "", "{statement}");
    }
    let said = check("", "let t: time = 1.5fs;");
    assert!(said.contains("`1.5fs` is not a whole number"), "{said}");
}

/// Past the range of a `time` a test still runs, but cannot ask for the time.
#[cfg(feature = "llvm")]
#[test]
fn now_stops_where_a_time_ends() {
    for (wait, now) in [("9223s", Some("9223000000000000000")), ("10000s", None)] {
        for debug in [false, true] {
            let source = format!(
                "module app;\nuse std::sim::*;\n#[test] entity T {{}}\n\
                 impl T {{ process {{ await {wait}; print!(\"reached\");\n\
                 print!(\"now {{}}\", integer(now()));\n}} }}\n"
            );
            let name = format!("siox_time_range_{wait}_{debug}_{}", std::process::id());
            let binary = std::env::temp_dir().join(name);
            let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
                CompileRequest::new(
                    SourceInput::memory("app.siox", source),
                    Emit::TestExecutable,
                )
                .with_tests(true)
                .with_debug(debug)
                .with_output(&binary),
            );
            assert!(
                compilation.succeeded(),
                "{}",
                compilation.render_diagnostics()
            );
            let output = std::process::Command::new(&binary).output().unwrap();
            let _ = std::fs::remove_file(&binary);
            let text =
                String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
            assert!(text.contains("reached"), "{text}");
            match now {
                Some(now) => assert!(text.contains(&format!("now {now}\n")), "{text}"),
                None => {
                    assert!(text.contains("does not fit in 64 bits"), "{text}");
                    assert!(text.contains("app.siox:5:"), "{text}");
                    assert!(!text.lines().any(|line| line.starts_with("now ")), "{text}");
                }
            }
        }
    }
}

/// `-9223372036854775808fs` is a `time`, as the number is an `integer`.
#[cfg(feature = "llvm")]
#[test]
fn the_least_time_is_a_literal() {
    let source = "module app;
use std::sim::*;
const LEAST: time = -9223372036854775808fs;
const BOTH: [time; 2] = [-9223372036854775808fs, 1ns];
fn same(t: time) -> Bool { return t == -9223372036854775808fs; }
entity E { t: time out }
impl E { t = -9223372036854775808fs; }
#[test] entity T {}
impl T { let t: time; let e: E = { .t = t }; process { await 1ns;
    let u: time = -9223372036854775808fs;
    print!(\"{} {} {} {}\", integer(u), integer(LEAST), integer(BOTH[0]), integer(t));
    print!(\"{} {} {}\", same(u), u == LEAST, u < -9223372036854775807fs);
    print!(\"{}\", integer(u + 1fs)); } }
";
    for debug in [false, true] {
        let name = format!("siox_least_time_{debug}_{}", std::process::id());
        let binary = std::env::temp_dir().join(name);
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory("app.siox", source),
                Emit::TestExecutable,
            )
            .with_tests(true)
            .with_debug(debug)
            .with_output(&binary),
        );
        let said = compilation.render_diagnostics();
        assert!(compilation.succeeded(), "{said}");
        let output = std::process::Command::new(&binary).output().unwrap();
        let _ = std::fs::remove_file(&binary);
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let least = i64::MIN;
        assert!(
            text.contains(&format!(
                "\n{least} {least} {least} {least}\ntrue true true\n{}\n",
                least + 1
            )),
            "{debug}: {text}"
        );
    }
}
