//! A check that fails in what a statement computes stops the process before
//! the statement does anything outside it: nothing is printed or reported and
//! no C function runs. `print!("value {}", 7 / z)` printed `value 0` first.
#![cfg(feature = "llvm")]

use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What every program here can call. `poke` says on standard output that it
/// ran, and `note` leaves a file.
const DECLARED: &str = r#"module effects;
use std::sim::*;
extern "C" { fn poke(x: integer) -> integer; fn note(x: integer) -> integer; }
fn inverse(x: integer) -> integer { return 7 / x; }
#[inline(never)] fn kept(x: integer) -> integer { return 7 / x + x * 3 - x * x + 5 * x; }
fn looped(x: integer) -> integer {
    let n: integer = 0;
    for i in 0..2 { n = n + i; if n > 90 { return n; } }
    return n + 7 / x;
}
fn digit(d: integer<0..9>) -> integer { return d + 1; }
fn told(x: integer) -> integer {
    let n: integer = 0;
    for i in 0..2 { n = n + i; if n > 90 { return n; } }
    print!("EFFECT {}", x);
    return n + poke(x);
}
"#;

const HELPER: &str = r#"#include <stdio.h>
long long poke(long long x) { printf("EFFECT poke %lld\n", x); fflush(stdout); return x + 1; }
long long note(long long x) {
    FILE *file = fopen("noted", "a");
    if (file) { fprintf(file, "%lld\n", x); fclose(file); }
    return x + 1;
}
"#;

fn directory(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_no_effect_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The C functions compiled, or `None` where there is no clang.
fn helper(dir: &Path) -> Option<PathBuf> {
    let (source, object) = (dir.join("helper.c"), dir.join("helper.o"));
    std::fs::write(&source, HELPER).unwrap();
    let Ok(built) = (Command::new("clang").arg("-c").arg(&source))
        .arg("-o")
        .arg(&object)
        .output()
    else {
        eprintln!("skipping: clang not found");
        return None;
    };
    assert!(built.status.success(), "{built:?}");
    Some(object)
}

/// Build `source` in `dir` and run it there: what each test printed, its
/// result line and the error included, by its entity's name. No name may be
/// part of another.
fn run(
    dir: &Path,
    helper: &Path,
    source: &str,
    calls: Calls,
    debug: bool,
) -> Vec<(String, String)> {
    let binary = dir.join("tests");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("effects.siox"), source),
            Emit::TestExecutable,
        )
        .with_tests(true)
        .with_debug(debug)
        .with_calls(calls)
        .with_link(vec![helper.to_path_buf()])
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let names = (source.lines())
        .filter_map(|line| line.strip_prefix("#[test] entity ")?.strip_suffix(" {}"))
        .map(str::to_string);
    names
        .map(|name| {
            let output = Command::new(&binary)
                .current_dir(dir)
                .arg(&name)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout).to_string()
                + &String::from_utf8_lossy(&output.stderr);
            assert!(text.contains("running 1 test"), "{name}: {text}");
            (name, text)
        })
        .collect()
}

/// Each way of running a call: chosen, never expanded, always, for a debugger.
const WAYS: [(Calls, bool); 4] = [
    (Calls::Chosen, false),
    (Calls::Called, false),
    (Calls::InPlace, false),
    (Calls::Chosen, true),
];

/// `name`, what it declares, an expression that fails, and what is reported.
const FAILURES: [(&str, &str, &str, &str); 9] = [
    ("Div", "let z: integer = 0;", "7 / z", "division by zero"),
    ("Rem", "let z: integer = 0;", "7 % z", "division by zero"),
    (
        "Index",
        "let a: [integer; 3] = [1, 2, 3]; let i: integer = 5;",
        "a[i]",
        "index 5 is outside declared range 0..2",
    ),
    (
        "Range",
        "let i: integer = 12;",
        "digit(i)",
        "value 12 is outside declared range 0..9",
    ),
    (
        "Overflow",
        "let x: real = 1000000000000.0;",
        "integer(x * x * x)",
        "does not fit in 64 bits",
    ),
    (
        "Natural",
        "let n: natural = 1; let m: natural = 3;",
        "integer(n - m)",
        "a `natural` result is outside",
    ),
    (
        "Called",
        "let z: integer = 0;",
        "inverse(z)",
        "division by zero",
    ),
    ("Kept", "let z: integer = 0;", "kept(z)", "division by zero"),
    (
        "Body",
        "let z: integer = 0;",
        "looped(z)",
        "division by zero",
    ),
];

/// `name` and a statement that shows `EFFECT`, or leaves a file, when its `@`
/// has a value.
const EFFECTS: [(&str, &str); 17] = [
    ("Print", r#"print!("EFFECT {}", @);"#),
    ("Error", r#"eprint!("EFFECT {}", @);"#),
    ("Second", r#"print!("EFFECT {} {}", 1, @);"#),
    ("Message", r#"assert!(never, "EFFECT {}", @);"#),
    ("Condition", r#"assert!(@ == 123, "EFFECT");"#),
    ("Warning", r#"warn!(never, "EFFECT {}", @);"#),
    ("Warned", r#"warn!(@ == 123, "EFFECT");"#),
    ("C", "let r: integer = poke(@);"),
    ("Statement", "poke(@);"),
    ("Beside", "let r: integer = @ + poke(1);"),
    ("File", "let r: integer = note(@);"),
    ("Text", r#"let t: String = format!("{} {}", @, poke(1));"#),
    (
        "Nested",
        r#"print!("EFFECT {} {}", @, format!("<{}>", poke(1)));"#,
    ),
    (
        "Selected",
        "let r: integer = if never { 1 } else { poke(@) };",
    ),
    ("Function", "let r: integer = told(@);"),
    ("Loop", r#"for k in 0..3 { print!("EFFECT {}", @ + k); }"#),
    ("Bound", r#"for k in 0..(@) { print!("EFFECT {}", k); }"#),
];

#[test]
fn a_failed_check_stops_the_process_before_the_effect() {
    let dir = directory("each");
    let Some(helper) = helper(&dir) else { return };
    let mut source = DECLARED.to_string();
    for (failure, declared, value, _) in FAILURES {
        for (effect, statement) in EFFECTS {
            let statement = statement.replace('@', value);
            source.push_str(&format!(
                "#[test] entity {failure}{effect}Test {{}}\n\
                 impl {failure}{effect}Test {{ process {{ let never: Bool = false; {declared}\n    \
                 {statement}\n    print!(\"after\"); }} }}\n"
            ));
        }
    }
    for (calls, debug) in WAYS {
        let ran = run(&dir, &helper, &source, calls, debug);
        let failures = FAILURES
            .iter()
            .flat_map(|failure| EFFECTS.map(|_| failure.3));
        let wrong = (ran.iter().zip(failures))
            .filter(|((_, text), message)| {
                // The source line shown is quoted after a `|`.
                let said = |part: &str| {
                    (text.lines()).any(|line| !line.contains(" | ") && line.contains(part))
                };
                !said(message) || said("EFFECT") || said("after")
            })
            .map(|((name, text), _)| format!("{name}: {text}"))
            .collect::<Vec<_>>();
        assert!(wrong.is_empty(), "{calls:?} {debug}:\n{}", wrong.join("\n"));
        assert!(!dir.join("noted").exists(), "{calls:?} {debug}");
    }
}

/// The failure is reported where it is, whichever argument it is in.
#[test]
fn the_failure_is_reported_where_it_is() {
    let dir = directory("place");
    let Some(helper) = helper(&dir) else { return };
    let mut source = DECLARED.to_string();
    let line = source.lines().count() + 3;
    source.push_str(
        "#[test] entity First {}\n\
         impl First { process { let z: integer = 0;\n\
         print!(\"{} {} {}\", 1, 7 / z, z); } }\n",
    );
    for (calls, debug) in WAYS {
        let ran = run(&dir, &helper, &source, calls, debug);
        let text = &ran[0].1;
        assert!(text.contains("division by zero\n"), "{text}");
        assert!(text.contains(&format!("effects.siox:{line}:23")), "{text}");
    }
}

/// What is not selected does not fail, and what follows a report that did not
/// happen is still checked.
#[test]
fn only_what_is_selected_stops_the_process() {
    let dir = directory("selected");
    let Some(helper) = helper(&dir) else { return };
    let source = DECLARED.to_string()
        + r#"#[test] entity Unselected {}
impl Unselected { process {
    let z: integer = 0; let a: [integer; 3] = [1, 2, 3]; let i: integer = 5; let safe: Bool = false;
    print!("one {}", if safe { 7 / z } else { 1 });
    print!("two {}", if safe { a[i] + kept(z) } else { 2 });
    print!("three {}", poke(if safe { inverse(z) } else { 3 }));
    let r: integer = if safe { poke(7 / z) } else { 4 };
    print!("four {}", r);
    assert!(not safe, "EFFECT {}", 7 / z);
    warn!(z == 0, "EFFECT {}", a[i]);
    print!("done");
} }
#[test] entity Later {}
impl Later { process {
    let z: integer = 0; let k: integer = 1;
    warn!(k == 1, "EFFECT {}", 7 / z);
    print!("reached");
    print!("EFFECT {}", 7 / z);
} }
#[test] entity Works {}
impl Works { process {
    let z: integer = 7;
    for k in 1..2 { print!("{} {}", 7 / k, format!("<{}>", poke(z / k))); }
    print!("{}", told(z / 7));
} }
#[test] entity Short {}
impl Short { process {
    let z: integer = 0;
    print!("{}", z != 0 and 7 / z == 1);
    assert!(z == 0 or 7 / z == 1, "EFFECT");
} }
"#;
    for (calls, debug) in WAYS {
        let ran = run(&dir, &helper, &source, calls, debug);
        let said = |at: usize, text: &str| {
            assert!(ran[at].1.contains(text), "{text:?} in {}", ran[at].1);
        };
        said(0, "one 1\ntwo 2\nEFFECT poke 3\nthree 4\nfour 4\ndone\n");
        said(0, "1 passed");
        said(1, "reached\n");
        said(1, "division by zero\n");
        assert!(!ran[1].1.contains("EFFECT 0"), "{}", ran[1].1);
        said(
            2,
            "EFFECT poke 7\n7 <8>\nEFFECT poke 3\n3 <4>\nEFFECT 1\nEFFECT poke 1\n",
        );
        said(2, "1 passed");
        // For a debugger, both operands are built before the call of `or`.
        if !debug {
            said(3, "false\n");
            said(3, "1 passed");
        }
    }
}

/// A test waits for no time that is not one.
#[test]
fn a_wait_for_a_time_that_failed_does_not_start() {
    let dir = directory("wait");
    let Some(helper) = helper(&dir) else { return };
    let source = DECLARED.to_string()
        + r#"#[test] entity Waited {}
impl Waited { process { let z: integer = 0; await (7 / z) * 1ns; print!("after"); } }
#[test] entity Timeout {}
impl Timeout { let s: Bit; process { let z: integer = 0; await s == '1' for (7 / z) * 1ns; print!("after"); } }
"#;
    for (_, text) in run(&dir, &helper, &source, Calls::Chosen, false) {
        assert!(text.contains("division by zero\n"), "{text}");
        assert!(!text.contains("after\n"), "{text}");
    }
}

/// The initial value of a `let` outside a process is one too.
#[test]
fn an_initial_value_calls_nothing_with_a_value_that_failed() {
    let dir = directory("initial");
    let Some(helper) = helper(&dir) else { return };
    let source = DECLARED.to_string()
        + "#[test] entity Initial {}\n\
           impl Initial { let z: integer = 0; let y: integer = poke(7 / z); process { print!(\"{}\", y); } }\n";
    let ran = run(&dir, &helper, &source, Calls::Chosen, false);
    let text = &ran[0].1;
    assert!(text.contains("division by zero\n"), "{text}");
    assert!(!text.contains("EFFECT"), "{text}");
}

/// Only a statement whose values can fail tests for it, and once.
#[test]
fn a_statement_that_cannot_fail_tests_nothing() {
    let tests = |statement: &str| {
        let source = format!(
            "{DECLARED}#[test] entity T {{}}\n\
             impl T {{ let a: integer = 4; let z: integer = 2; process {{ {statement} }} }}\n"
        );
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(SourceInput::memory("effects.siox", source), Emit::LlvmIr)
                .with_tests(true),
        );
        assert!(
            compilation.succeeded(),
            "{}",
            compilation.render_diagnostics()
        );
        let Some(Artifact::Text(ir)) = compilation.artifact else {
            panic!("no LLVM IR for {statement}");
        };
        ir.matches("br i1 %pv.latched").count()
    };
    for (statement, expected) in [
        (r#"print!("{} {}", a % 5 + 1, z);"#, 0),
        (r#"poke(a % 5 + 1);"#, 0),
        (r#"poke(a + 1);"#, 1),
        (r#"assert!(a == 4, "{}", a);"#, 0),
        (r#"print!("{} {}", a / z, a % z);"#, 1),
        (r#"poke(a / z);"#, 1),
        (r#"assert!(a / z == 2, "{}", a);"#, 1),
        (r#"assert!(a == 4, "{}", a / z);"#, 1),
    ] {
        assert_eq!(tests(statement), expected, "{statement}");
    }
}
