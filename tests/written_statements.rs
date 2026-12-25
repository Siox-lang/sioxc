//! Whatever a function body writes runs, once and in order, when it is
//! reached: a `let` whose value nothing reads, an assignment nothing reads
//! afterwards, a statement that is an expression. `let d: integer = 7 / z;`
//! with `z` 0 stops, though the function returns before it reads `d`; after a
//! `return` that was taken, or in an arm that was not, it does not run.
#![cfg(feature = "llvm")]

use std::process::Command;

fn directory(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_written_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Build `source`'s tests with and without `-g` and run them: whether they
/// passed and what they printed, the same of both.
fn run(name: &str, source: &str) -> Option<(bool, String)> {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return None;
    }
    let dir = directory(name);
    let file = dir.join("app.siox");
    std::fs::write(&file, source).unwrap();
    let mut results = Vec::new();
    for flags in [&[][..], &["-g"][..]] {
        let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args([
                "--std",
                concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
                "--test",
            ])
            .args(flags)
            .arg("-o")
            .arg(dir.join("test"))
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{name} {flags:?} did not build:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let ran = Command::new(dir.join("test")).output().unwrap();
        let text = String::from_utf8_lossy(&ran.stdout).to_string();
        results.push((ran.status.success(), text));
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(results[0], results[1], "{name} differs with -g");
    results.pop()
}

/// Functions that stop with `z` 0 on a statement their result does not read,
/// with the check that fails.
const STOPPING: [(&str, &str); 14] = [
    (
        "fn f(z: integer) -> integer { let d: integer = 7 / z; if z == 0 { return 0; } return d; }",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer { let d: integer = 7 / z; return z; }",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer { if z == 0 { let d: integer = 7 / z; return 3; } return z; }",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer { if z == 0 { let d: integer = 7 / z; } return z; }",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer {
    if z == 1 { return 4; }
    let a: integer = z + 1; let d: integer = a / z;
    if a == 1 { return 5; }
    return d;
}",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer {
    match z { 0 => { let d: integer = 7 / z; return 3; } _ => { return z; } }
}",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer { match 7 / z { _ => { return 3; } } }",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer {
    let v: [integer; 2] = [1, 2]; let d: integer = v[z + 5]; return z;
}",
        "is outside declared range 0..1",
    ),
    (
        "fn f(z: integer) -> integer { let d: integer = (z + 9) * 9223372036854775807; return z; }",
        "does not fit in 64 bits",
    ),
    (
        "fn f(z: integer) -> integer { let d: unsigned<4> = (z + 9) * 100; return z; }",
        "a number does not fit the vector it is stored in",
    ),
    (
        "fn f(z: integer) -> integer { let d: Pair = Pair { .x = 1, .y = 7 / z }; return d.x; }",
        "division by zero",
    ),
    (
        "fn g(z: integer) -> integer { let d: integer = 7 / z; return 1; }
fn f(z: integer) -> integer { let e: integer = g(z); return z; }",
        "division by zero",
    ),
    (
        "fn g(z: integer) -> Pair { let d: integer = 7 / z; return Pair { .x = 1, .y = d }; }
fn f(z: integer) -> integer { return g(z).x; }",
        "division by zero",
    ),
    (
        "fn f(z: integer) -> integer { let d: integer = 1; d = 7 / z; return z; }",
        "division by zero",
    ),
];

const DECLARATIONS: &str = "module app;
use std::bits::*;
struct Pair { pub x: integer, pub y: integer }
";

fn process(functions: &str, body: &str) -> String {
    format!(
        "{DECLARATIONS}{functions}
#[test] entity T {{}}
impl T {{ process {{
    let z: integer = 5; while z > 0 {{ z = z - 1; }}
{body}
}} }}
"
    )
}

#[test]
fn a_statement_whose_value_is_not_read_runs() {
    for (at, (function, message)) in STOPPING.iter().enumerate() {
        for (way, inline) in ["", "#[inline(never)]\n", "#[inline(always)]\n"]
            .iter()
            .enumerate()
        {
            let functions = function.replace("fn f(", &format!("{inline}fn f("));
            let source = process(&functions, "    print!(\"{}\", f(z));");
            let Some((passed, text)) = run(&format!("process{at}_{way}"), &source) else {
                return;
            };
            assert!(!passed, "{functions} passed:\n{text}");
            assert!(text.contains(message), "{functions}:\n{text}");
        }
    }
}

#[test]
fn hardware_runs_every_statement() {
    for (at, (function, message)) in STOPPING.iter().enumerate() {
        for (way, body) in ["y = f(z);", "process { y = f(z); }"].iter().enumerate() {
            let source = format!(
                "{DECLARATIONS}{function}
entity D {{ z: integer in, y: integer out }}
impl D {{ {body} }}
#[test] entity T {{}}
impl T {{
    let z: integer = 1; let y: integer;
    let d: D = {{ .z = z, .y = y }};
    process {{ await 1ns; z = 0; await 1ns; print!(\"never\"); }}
}}
"
            );
            let Some((passed, text)) = run(&format!("hardware{at}_{way}"), &source) else {
                return;
            };
            assert!(!passed, "{function} passed:\n{text}");
            assert!(text.contains(message), "{function}:\n{text}");
        }
    }
}

/// What is not reached does not run, and what is reached runs once, in order.
#[test]
fn a_statement_runs_where_it_is_reached() {
    let source = process(
        r#"fn after(z: integer) -> integer { if z == 0 { return 1; } let d: integer = 7 / z; return d; }
fn arm(z: integer) -> integer {
    if z != 0 { let d: integer = 7 / z; return d; }
    match z { 1 => { let d: integer = 7 / z; return 2; } _ => { return 3; } }
}
fn passed(z: integer) -> integer {
    if z == 0 { let a: integer = z + 1; } else { let b: integer = 7 / z; }
    return 4;
}
fn say(n: integer) -> integer { print!("say {}", n); return n; }
fn told(z: integer) -> integer {
    let a: integer = say(1);
    if z == 1 { let b: integer = say(2); return b; }
    let c: integer = say(3);
    if z == 0 { let d: integer = say(4); return 5; }
    let e: integer = say(6);
    return a + c + e;
}
fn twice(z: integer) -> integer { let a: integer = say(7); return a + a + told(z + 1); }"#,
        r#"    print!("{} {} {}", after(z), arm(z), passed(z));
    print!("{}", told(z));
    print!("{}", told(z + 2));
    print!("{}", twice(z));"#,
    );
    let Some((passed, text)) = run("reached", &source) else {
        return;
    };
    assert!(passed, "{text}");
    let printed: Vec<_> = text.lines().skip(2).take(13).collect();
    assert_eq!(
        printed,
        [
            "1 3 4", "say 1", "say 3", "say 4", "5", "say 1", "say 3", "say 6", "10", "say 7",
            "say 1", "say 2", "16"
        ],
        "{text}"
    );
}

/// The first statement that fails is the one reported.
#[test]
fn statements_run_in_order() {
    let source = process(
        "fn f(z: integer) -> integer {
    let a: integer = 7 / z;
    let b: integer = 8 / z;
    return b;
}
fn g(z: integer) -> integer {
    if z == 0 {
        let a: integer = 5 / z;
        let b: integer = 6 / z;
        return b;
    }
    return 1;
}",
        "    print!(\"{}\", f(z));
}} }}
#[test] entity U {{}}
impl U {{ process {{
    let z: integer = 5; while z > 0 {{ z = z - 1; }}
    print!(\"{}\", g(z));"
            .replace("}}", "}")
            .replace("{{", "{")
            .as_str(),
    );
    let Some((passed, text)) = run("order", &source) else {
        return;
    };
    assert!(!passed);
    let shown: Vec<_> = text.lines().filter(|line| line.contains(" / z")).collect();
    assert_eq!(shown.len(), 2, "{text}");
    assert!(
        shown[0].contains("7 / z") && shown[1].contains("5 / z"),
        "{text}"
    );
}

/// In a `#[track_caller]` function a `let` fails at the call, and an argument
/// where it is written.
#[test]
fn a_tracked_function_fails_at_its_caller() {
    for (at, inline) in ["", "#[inline(never)]\n"].iter().enumerate() {
        let source = process(
            &format!(
                "#[track_caller]
{inline}fn f(z: integer, a: integer) -> integer {{
    let d: integer = 7 / z;
    if z == 0 {{ return 0; }}
    return d + a;
}}"
            ),
            "    print!(\"{}\", f(z, 1)); // the let
} }
#[test] entity U {}
impl U { process {
    let z: integer = 5; while z > 0 { z = z - 1; }
    print!(\"{}\", f(1, 2) + f(1,
        8 / z)); // the argument",
        );
        let Some((passed, text)) = run(&format!("tracked{at}"), &source) else {
            return;
        };
        assert!(!passed);
        assert!(
            text.contains("print!(\"{}\", f(z, 1)); // the let"),
            "{text}"
        );
        assert!(text.contains("8 / z)); // the argument"), "{text}");
        assert!(!text.contains("let d: integer"), "{text}");
    }
}

/// A `let` evaluated ahead of a call is a local that the rest reads: this one
/// was built five times, once ahead and once in each block that read it.
#[test]
fn a_let_before_a_call_is_built_once() {
    let source = process(
        "fn count(n: integer) -> integer {
    let k: integer = 0;
    while k * k < n { k = k + 1; }
    return k;
}
fn f(x: integer, y: integer) -> integer {
    if x == 1 { return 0; }
    let q: integer = x / y;
    if x == 2 { return 1; }
    if x == 3 { return count(q + 1) + q; }
    return count(q) + q;
}",
        "    print!(\"{}\", f(z + 40, z + 2));",
    );
    let Some((passed, text)) = run("once", &source) else {
        return;
    };
    assert!(passed && text.lines().any(|line| line == "25"), "{text}");
    let dir = directory("once_ir");
    let file = dir.join("app.siox");
    std::fs::write(&file, &source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "llvm-ir"])
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let ir = String::from_utf8_lossy(&built.stdout);
    assert_eq!(ir.matches(" sdiv ").count(), 1, "{ir}");
}
