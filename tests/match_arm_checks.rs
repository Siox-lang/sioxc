//! A check in an arm of a `match` or `if` counts only where the arm is
//! chosen: `match z { 0 => a[1], _ => a[i] }` with `z` 0 never reads `a[i]`.
//! The codes of a logic vector are built beside its value, and their build of
//! a `match` checked every arm.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Build `source`'s tests and run them: whether they passed, and what they
/// printed.
fn run(name: &str, source: &str) -> Option<(bool, String)> {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("siox_match_arms_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    std::fs::write(&file, source).unwrap();
    let binary = dir.join("test");
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "-o"])
        .arg(&binary)
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{name} did not build:\n{}\n{source}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&binary).output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let text = String::from_utf8_lossy(&ran.stdout).to_string();
    Some((ran.status.success(), text))
}

const DECLARATIONS: &str = "module app;
use std::logic::*;
use std::bits::*;
struct Rec { pub v: unsigned<4>, pub n: integer, pub l: Logic, pub r: real }
struct Wrap<T> { pub x: T, pub k: integer }
enum Msg { Empty, Word(unsigned<4>), Pair(integer, Logic) }
type Both = (unsigned<4>, integer);
";

type Check = (&'static str, &'static str, &'static str);

/// An element of `a` that no build may read, each index failing another check.
/// Where the index that failed is out of range too, that is what is reported.
const CHECKS: [Check; 7] = [
    ("index", "a[i]", "index 9 is outside declared range 0..1"),
    ("division", "a[7 / y]", "division by zero"),
    ("natural", "a[integer(n - 1)]", "index -1 is outside"),
    ("real", "a[integer(r)]", "does not fit in 64 bits"),
    (
        "negative",
        "a[integer(natural(y - 1))]",
        "index -1 is outside",
    ),
    (
        "overflow",
        "a[i * 9223372036854775807]",
        "index 9223372036854775799",
    ),
    ("word", "a[integer(huge)]", "index -1 is outside"),
];

/// Ways to choose `a[1]` over the element `BAD` of type `T` where `z` is 0.
const STATEMENTS: [&str; 7] = [
    "let q: T = match z { 0 => a[1], _ => BAD };",
    "let q: T = match z { 1 => BAD, 0 => a[1], _ => BAD };",
    "let q: T = if z == 0 { a[1] } else { BAD };",
    "let q: T = if z != 0 { BAD } else { match z { 0 => a[z + 1], _ => BAD } };",
    "let q: T = a[0]; q = match z { 0 => a[1], _ => BAD };",
    "let w: Wrap<T> = match z { 0 => Wrap { .x = a[1], .k = 1 }, _ => Wrap { .x = BAD, .k = 2 } }; let q: T = w.x;",
    "let w: [T; 2] = match z { 0 => [a[0], a[1]], _ => [BAD, BAD] }; let q: T = w[1];",
];

const HARDWARE: [&str; 4] = [
    "q = match z { 0 => a[1], _ => BAD };",
    "q = if z == 0 { a[1] } else { BAD };",
    "process { q = match z { 0 => a[1], _ => BAD }; }",
    "process { let w: T = a[0]; w = match z { 0 => a[1], _ => BAD }; q = w; }",
];

/// The forms of `statements` and `hardware` over an array of `ty` holding
/// `first` and `second`, each with the checks `checks`, with `z` as given.
/// `shown` are the parts of a value printed, `$` the value.
struct Program<'a> {
    ty: &'a str,
    first: &'a str,
    second: &'a str,
    shown: &'a [&'a str],
}

impl Program<'_> {
    fn text(&self, checks: &[Check], statements: &[&str], hardware: &[&str], z: u32) -> String {
        let Self { ty, shown, .. } = self;
        let mut text = DECLARATIONS.to_string();
        let one = |value: &str| {
            let parts = shown.iter().map(|part| part.replace('$', value));
            parts.collect::<Vec<_>>().join(", ")
        };
        let braces = vec!["{}"; shown.len()].join(" ");
        let print = format!(
            "print!(\"{braces} = {braces}\", {}, {});",
            one("q"),
            one("a[1]")
        );
        let array = format!("let a: [{ty}; 2] = [{}, {}];", self.first, self.second);
        for (check, bad, _) in checks {
            for (form, body) in statements.iter().enumerate() {
                let body = body.replace("BAD", bad).replace('T', ty);
                text += &format!(
                    "#[test] entity S{form}_{check} {{}}
impl S{form}_{check} {{ process {{
    let y: integer = 5; while y > 0 {{ y = y - 1; }}
    let z: integer = y + {z}; let i: integer = y + 9; let n: natural = 0;
    let r: real = 1000000000000000000000.0; let huge: unsigned<80> = 0; huge = huge - unsigned<80>(1);
    {array}
    {body}
    {print}
}} }}
"
                );
            }
            for (form, body) in hardware.iter().enumerate() {
                let body = body.replace("BAD", bad).replace('T', ty);
                text += &format!(
                    "entity D{form}_{check} {{ z: integer in, y: integer in, i: integer in, n: natural in,
    r: real in, huge: unsigned<80> in, a: [{ty}; 2] in, q: {ty} out }}
impl D{form}_{check} {{ {body} }}
#[test] entity H{form}_{check} {{}}
impl H{form}_{check} {{
    let z: integer = {z}; let y: integer = 0; let i: integer = 9; let n: natural = 0;
    let r: real = 1000000000000000000000.0; let huge: unsigned<80> = \"1{:079}\";
    {array}
    let q: {ty};
    let d: D{form}_{check} = {{ .z = z, .y = y, .i = i, .n = n, .r = r, .huge = huge, .a = a, .q = q }};
    process {{ await 1ns; {print} }}
}}
",
                    0
                );
            }
        }
        text
    }
}

/// With `z` 0 every form gives `a[1]`; with `z` 2 every one stops, on the
/// check it reads.
fn chosen(name: &str, ty: &str, first: &str, second: &str, shown: &[&str]) {
    let program = Program {
        ty,
        first,
        second,
        shown,
    };
    let source = program.text(&CHECKS, &STATEMENTS, &HARDWARE, 0);
    let Some((passed, text)) = run(name, &source) else {
        return;
    };
    assert!(passed, "{name}:\n{text}");
    let printed = text.lines().filter_map(|line| line.split_once(" = "));
    let printed = printed.collect::<Vec<_>>();
    let tests = CHECKS.len() * (STATEMENTS.len() + HARDWARE.len());
    assert_eq!(printed.len(), tests, "{name}:\n{text}");
    assert!(
        printed.iter().all(|(value, expected)| value == expected),
        "{name}:\n{text}"
    );
    let source = program.text(&CHECKS, &STATEMENTS, &[], 2);
    let (_, text) = run(name, &source).unwrap();
    for (check, _, message) in CHECKS {
        let failed = text.split("test app::").filter(|test| {
            let (head, rest) = test.split_once('\n').unwrap_or((test, ""));
            head.contains(&format!("_{check} ... FAILED")) && rest.contains(message)
        });
        assert_eq!(failed.count(), STATEMENTS.len(), "{name} {check}:\n{text}");
    }
    // Hardware is part of every test of a program: one form in each.
    for check in [CHECKS[0], CHECKS[1], CHECKS[3]] {
        for form in &HARDWARE {
            let source = program.text(&[check], &[], &[*form], 2);
            let (passed, text) = run(name, &source).unwrap();
            assert!(!passed && text.contains(check.2), "{name} {form}:\n{text}");
        }
    }
}

#[test]
fn logic_vectors() {
    let bits = ["$[3]", "$[2]", "$[1]", "$[0]"];
    chosen("vector", "unsigned<4>", "\"0000\"", "\"1X0Z\"", &bits);
    chosen("logic", "Logic", "'0'", "'X'", &["$"]);
}

#[test]
fn values_of_many_words() {
    chosen(
        "wide",
        "signed<200>",
        "0",
        "signed<200>(-5)",
        &["$", "$[199]"],
    );
}

#[test]
fn numbers() {
    chosen("integer", "integer", "3", "-4", &["$"]);
    chosen("real", "real", "0.5", "2.25", &["$"]);
}

#[test]
fn structs_and_arrays() {
    chosen(
        "struct",
        "Rec",
        "Rec { .v = \"0000\", .n = 1, .l = '0', .r = 1.0 }",
        "Rec { .v = \"1X0Z\", .n = 2, .l = 'Z', .r = 2.5 }",
        &["$", "$.v[2]", "$.v[0]"],
    );
    chosen(
        "array",
        "[unsigned<4>; 2]",
        "[\"0000\", \"0001\"]",
        "[\"1X0Z\", \"ZZ01\"]",
        &["$", "$[0][2]", "$[1][3]"],
    );
    chosen(
        "tuple",
        "Both",
        "(\"0000\", 1)",
        "(\"1X0Z\", 2)",
        &["$.0[2]", "$.0[0]", "$.1"],
    );
}

#[test]
fn enums_with_payload() {
    chosen(
        "payload",
        "Msg",
        "Msg::Empty",
        "Msg::Word(\"1X0Z\")",
        &["$"],
    );
}

/// A number stored in a vector must fit it, where the store is chosen.
#[test]
fn stored_numbers() {
    let source = |z: u32| {
        let mut text = String::from("module app;\nuse std::bits::*;\n");
        for (at, body) in [
            "let q: unsigned<4> = match z { 0 => 5, _ => i * 100 };",
            "let q: unsigned<4> = if z == 0 { 5 } else { i * 100 };",
            "let q: unsigned<4> = 1; q = match z { 0 => 5, _ => i * 100 };",
            "let v: [unsigned<4>; 2] = match z { 0 => [1, 5], _ => [1, i * 100] }; let q: unsigned<4> = v[1];",
        ]
        .iter()
        .enumerate()
        {
            text += &format!(
                "#[test] entity T{at} {{}}
impl T{at} {{ process {{
    let y: integer = 5; while y > 0 {{ y = y - 1; }}
    let z: integer = y + {z}; let i: integer = y + 9;
    {body}
    print!(\"stored {{}}\", q);
}} }}
"
            );
        }
        text
    };
    let Some((passed, text)) = run("stored", &source(0)) else {
        return;
    };
    assert!(passed, "{text}");
    assert_eq!(text.matches("stored 5").count(), 4, "{text}");
    let (_, text) = run("stored", &source(2)).unwrap();
    let message = "a number does not fit the vector it is stored in";
    assert_eq!(text.matches(message).count(), 4, "{text}");
    let hardware = |z: u32, body: &str| {
        format!(
            "module app;
use std::bits::*;
entity D {{ z: integer in, i: integer in, q: unsigned<4> out }}
impl D {{ {body} }}
#[test] entity T {{}}
impl T {{
    let z: integer = {z}; let i: integer = 9; let q: unsigned<4>;
    let d: D = {{ .z = z, .i = i, .q = q }};
    process {{ await 1ns; print!(\"stored {{}}\", q); }}
}}
"
        )
    };
    for body in [
        "q = match z { 0 => 5, _ => i * 100 };",
        "process { q = if z == 0 { 5 } else { i * 100 }; }",
    ] {
        let (passed, text) = run("stored", &hardware(0, body)).unwrap();
        assert!(passed && text.contains("stored 5"), "{body}:\n{text}");
        let (passed, text) = run("stored", &hardware(2, body)).unwrap();
        assert!(!passed && text.contains(message), "{body}:\n{text}");
    }
}
