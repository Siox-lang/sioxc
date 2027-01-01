//! A signal or an instance is declared above its first use, as in VHDL, in
//! every body that declares one: `y = s; let s: integer;` ran, and in a test
//! `let a: integer = b + 1; let b: integer = 4;` gave 1.
#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use siox::diag::{Applicability, Diagnostic, Severity};
use std::process::Command;

const HEAD: &str = "module m; use std::logic::*;
entity Ev { a: integer in, y: integer out } impl Ev { y = a; }
";

const UNBUILT_PROCESS: &str =
    "a process inside a generate block is not supported in a testbench yet";

fn compile(name: &str, source: &str, emit: Emit) -> Compilation {
    let dir = std::env::temp_dir().join(format!("siox_declare_above_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
            emit,
        )
        .with_output(dir.join(name)),
    )
}

/// What the tests of `source` print.
#[track_caller]
fn run(name: &str, source: &str) -> Vec<String> {
    let compilation = compile(name, source, Emit::TestExecutable);
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{name}: {said}\n{source}");
    let binary = std::env::temp_dir()
        .join(format!("siox_declare_above_{}", std::process::id()))
        .join(name);
    let output = Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_file(binary);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    (text.lines())
        .filter_map(|line| line.strip_prefix("> "))
        .map(str::to_string)
        .collect()
}

fn errors(compilation: &Compilation) -> Vec<&Diagnostic> {
    (compilation.diagnostics.diagnostics().iter())
        .filter(|it| it.severity == Severity::Error)
        .collect()
}

/// A kind of use: its name, the declaration, the use, and what gives `y` the
/// value 2 after both.
const USES: [(&str, &str, &str, &str); 8] = [
    ("read", "let s: integer = 2;", "y = s;", ""),
    ("write", "let s: integer;", "s = 2;", "y = s;"),
    (
        "connection",
        "let s: integer;",
        "let e: Ev = { .a = s };",
        "s = 2; y = e.y;",
    ),
    ("input", "let s: Ev;", "s.a = 2;", "y = s.y;"),
    ("output", "let s: Ev = { .a = 2 };", "y = s.y;", ""),
    (
        "value",
        "let s: unsigned<2>;",
        "let t: integer = s::length;",
        "y = t;",
    ),
    (
        "type",
        "let s: unsigned<2>;",
        "let t: unsigned<s::length>;",
        "y = t::length;",
    ),
    ("process", "let s: integer;", "process { y = s; }", "s = 2;"),
];

/// A body with a declaration `$d`, a use `$u` above or below it and the rest.
const BODIES: [(&str, &str); 10] = [
    ("plain", "$1 $2 $r"),
    ("block", "b: { $1 $2 $r }"),
    ("unlabelled", "{ $1 $2 $r }"),
    ("blocks", "b: { c: { $1 $2 $r } }"),
    ("for", "for i in 0..0 { $1 $2 $r }"),
    ("if", "g: if 1 == 1 { $1 $2 $r }"),
    ("else", "if 1 == 2 { } else { $1 $2 $r }"),
    ("nested", "if 1 == 1 { for i in 0..0 { $1 $2 $r } }"),
    ("from_block", "$1 b: { $2 $r }"),
    ("from_for", "$1 for i in 0..0 { $2 $r }"),
];

/// Each legal or illegal body, with a name.
fn bodies(in_test: bool, above: bool) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for (place, body) in BODIES {
        for (kind, declaration, user, rest) in USES {
            let apart = place.starts_with("from_");
            let body = match (apart, above) {
                (_, true) => body.replace("$1", declaration).replace("$2", user),
                (false, false) => body.replace("$1", user).replace("$2", declaration),
                // The use and its body, and the declaration after them.
                (true, false) => body.replace("$1", "").replace("$2", user) + " " + declaration,
            };
            // A test's process runs once, from time zero.
            let body = match in_test {
                true => body.replace("process {", "process { await 1ns;"),
                false => body,
            };
            all.push((format!("{place}_{kind}"), body.replace("$r", rest)));
        }
    }
    all
}

/// The bodies as entities with an output `y`, or as tests with a signal `y`.
fn program(in_test: bool, bodies: &[(String, String)]) -> String {
    let mut source = HEAD.to_string();
    for (name, body) in bodies {
        let (head, ports) = match in_test {
            true => ("#[test] ", ""),
            false => ("", "y: integer out"),
        };
        let (first, last) = match in_test {
            true => (
                "let y: integer; ",
                format!(" process {{ await 2ns; print!(\"> {name} {{}}\", y); }}"),
            ),
            false => ("", String::new()),
        };
        source += &format!("{head}entity T_{name} {{ {ports} }} impl T_{name} {{\n");
        source += &format!("{first}{body}{last} }}\n");
    }
    if !in_test {
        source += "#[test] entity All {} impl All {";
        for (name, _) in bodies {
            source +=
                &format!("let y_{name}: integer; let t_{name}: T_{name} = {{ .y = y_{name} }}; ");
        }
        source += "process { await 1ns;";
        for (name, _) in bodies {
            source += &format!(" print!(\"> {name} {{}}\", y_{name});");
        }
        source += " } }\n";
    }
    source
}

#[test]
fn declared_above_it_is_known() {
    for in_test in [false, true] {
        let mut bodies = bodies(in_test, true);
        if in_test {
            // Known there, and not built yet: a generate's signal of a fixed
            // value, its process, and a length of a signal.
            let (unbuilt, built) = bodies.into_iter().partition(|(name, body)| {
                let generate = body.contains("for i") || body.contains("if 1");
                let own = !name.starts_with("from_") && name.ends_with("_read");
                let kinds = ["_value", "_type", "_process"];
                generate && (own || kinds.iter().any(|kind| name.ends_with(kind)))
            });
            bodies = built;
            let compilation = compile("unbuilt", &program(true, &unbuilt), Emit::Ir);
            let unknown = |it: &&Diagnostic| it.code == Some("E-P001");
            assert!(!errors(&compilation).iter().any(unknown));
        }
        let name = format!("legal_{in_test}");
        let mut printed = run(&name, &program(in_test, &bodies));
        let mut expected: Vec<String> =
            bodies.iter().map(|(name, _)| format!("{name} 2")).collect();
        printed.sort();
        expected.sort();
        assert_eq!(printed, expected);
    }
}

#[test]
fn declared_below_it_is_an_error() {
    for in_test in [false, true] {
        let bodies = bodies(in_test, false);
        let source = program(in_test, &bodies);
        let compilation = compile("illegal", &source, Emit::Ir);
        let mut errors = errors(&compilation);
        errors.retain(|it| it.message != UNBUILT_PROCESS);
        // One for each body, at the use and with the line of the declaration.
        let line = |at: u32| source[..at as usize].matches('\n').count();
        let first = HEAD.lines().count();
        for (at, (name, body)) in bodies.iter().enumerate() {
            let own = first + 2 * at + 1;
            let of: Vec<_> = (errors.iter())
                .filter(|it| line(it.primary.unwrap().start) == own)
                .collect();
            let said = compilation.render_diagnostics();
            assert_eq!(of.len(), 1, "{in_test} {name}: {body}\n{said}");
            let error = of[0];
            assert_eq!(error.code, Some("E-P001"), "{name}");
            assert_eq!(error.message, "unknown value `s`", "{name}");
            let start = error.primary.unwrap().start as usize;
            let declared = error.labels[0].span.start as usize;
            assert_eq!(error.labels[0].message, "declared here, below its use");
            assert!(source[..declared].ends_with("let "), "{name}");
            assert!(start < declared, "{name}");
        }
        assert_eq!(errors.len(), bodies.len());
    }
}

/// The source after the first fix of its one error, which has to be one that a
/// tool may apply.
#[track_caller]
fn fixed(source: &str) -> String {
    let compilation = compile("fixed", source, Emit::Ir);
    let errors = errors(&compilation);
    assert_eq!(errors.len(), 1, "{}", compilation.render_diagnostics());
    let [fix] = errors[0].suggestions.as_slice() else {
        panic!("no fix: {source}");
    };
    assert_eq!(fix.applicability, Applicability::MachineApplicable);
    let mut edits = fix.edits.clone();
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
    let mut text = source.to_string();
    for edit in edits {
        text.replace_range(
            edit.span.start as usize..edit.span.end as usize,
            &edit.replacement,
        );
    }
    text
}

#[test]
fn the_fix_moves_the_declaration() {
    let source = format!(
        "{HEAD}#[test] entity T {{}}
impl T {{
    let y: integer;
    y = s;
    e.a = s;
    let s: integer = 2; // two
    let e: Ev;
    process {{
        await 1ns;
        print!(\"> {{}} {{}}\", y, e.y);
    }}
}}
"
    );
    // Two errors: each fix on its own.
    let compilation = compile("fix", &source, Emit::Ir);
    assert_eq!(errors(&compilation).len(), 2);
    let once = fixed(&source.replace("e.a = s;\n", "").replace(", e.y", ", y"));
    assert!(
        once.contains("    let y: integer;\n    let s: integer = 2; // two\n    y = s;\n"),
        "{once}"
    );
    assert_eq!(run("fix", &once), ["2 2"]);
    let local = "module m; #[test] entity T {} impl T { process { b = 1; let b: integer; print!(\"> {}\", b); } }";
    let local = fixed(local);
    assert!(local.contains("{ let b: integer; b = 1; print"), "{local}");
    assert_eq!(run("fix_local", &local), ["1"]);
}

/// Moving the `let` alone would not do, or would take a comment from its place.
#[test]
fn what_needs_thought_has_no_fix() {
    for (name, body) in [
        (
            "needs",
            "let y: integer; y = e.y; let x: integer = 1; let e: Ev = { .a = x };",
        ),
        ("own", "let a: integer = a + 1;"),
        (
            "comment",
            "let y: integer;\n// what y is\ny = s;\nlet s: integer = 1;",
        ),
        (
            "directive",
            "let y: integer; y = s;\n#[allow(unused_signal)]\nlet s: integer = 1;",
        ),
    ] {
        let source =
            format!("{HEAD}#[test] entity T {{}} impl T {{ {body} process {{ await 1ns; }} }}");
        let compilation = compile(name, &source, Emit::Ir);
        let errors = errors(&compilation);
        assert_eq!(
            errors.len(),
            1,
            "{name}: {}",
            compilation.render_diagnostics()
        );
        assert!(errors[0].suggestions.is_empty(), "{name}");
    }
}

/// A variable's type names what is above it too, and a name that is nowhere is
/// unknown in it: both had no native code.
#[test]
fn the_type_of_a_variable_names_what_is_above_it() {
    let test = |body: &str| {
        format!("module m; use std::logic::*; #[test] entity T {{}} impl T {{ process {{ {body} print!(\"> {{}}\", c::length); }} }}")
    };
    for (name, body) in [
        ("below", "let c: [integer; b::length]; let b: unsigned<4>;"),
        ("vector", "let c: unsigned<b::length>; let b: unsigned<4>;"),
        ("nowhere", "let c: [integer; b::length];"),
    ] {
        let compilation = compile(name, &test(body), Emit::Ir);
        let errors = errors(&compilation);
        assert_eq!(errors.len(), 1, "{name}");
        assert_eq!(errors[0].message, "unknown value `b`", "{name}");
        assert_eq!(errors[0].labels.is_empty(), name == "nowhere", "{name}");
    }
    let above = test("let b: unsigned<4>; let c: [integer; b::length];");
    assert_eq!(run("above", &above), ["4"]);
}

#[test]
fn an_initial_value_reads_what_is_above_it() {
    let test = |body: &str| {
        format!("{HEAD}#[test] entity T {{}} impl T {{ {body} process {{ await 1ns; print!(\"> {{}}\", a); }} }}")
    };
    let below = test("let a: integer = b + 1; let b: integer = 4;");
    let compilation = compile("initial", &below, Emit::Ir);
    assert_eq!(errors(&compilation)[0].message, "unknown value `b`");
    let above = test("let b: integer = 4; let a: integer = b + 1;");
    assert_eq!(run("initial", &above), ["5"]);
}

/// A name of a process, a loop or an enclosing body is no use of a signal
/// that is declared below.
#[test]
fn another_declaration_of_the_name_is_known() {
    let source = format!(
        "{HEAD}entity D {{ y: integer out }}
impl D {{
    let n: [integer; 2];
    for i in 0..1 {{ n[i] = i; }}
    process {{ let s: integer = 3; let t: integer = 0; for k in 0..1 {{ t = t + k; }} y = s + n[1] + t; }}
    let s: integer = 9;
    let k: integer = 9;
    let i: integer = s + k;
}}
#[test] entity T {{}} impl T {{
    let y: integer; let b: integer = 5; let d: D = {{ .y = y }};
    process {{ await 1ns; print!(\"> {{}} {{}}\", y, b); let b: integer = 2; print!(\"> {{}}\", b); }}
}}"
    );
    let source = source.replace("let i: integer = s + k;", "let i: integer; i = s + k;");
    assert_eq!(run("another", &source), ["5 5", "2"]);
}

/// Two instances that feed each other are declared first and then connected.
#[test]
fn instances_that_feed_each_other() {
    let head = format!(
        "{HEAD}entity Add {{ a: integer in, y: integer out, n: integer out }}
impl Add {{ y = if a < 3 {{ a + 1 }} else {{ a }}; n = a; }}\n"
    );
    let each = "let e1: Add = { .a = e2.y }; let e2: Add = { .a = e1.n };";
    let after = "let e1: Add; let e2: Add; e1.a = e2.y; e2.a = e1.n;";
    let signal = "let y: integer; let e1: Add = { .a = y }; let e2: Add = { .a = e1.n, .y = y };";
    let program = |body: &str, in_test: bool| {
        match in_test {
        true => format!(
            "{head}#[test] entity T {{}} impl T {{ {body} process {{ await 1ns; print!(\"> {{}}\", e1.y); }} }}"
        ),
        false => format!(
            "{head}entity D {{ o: integer out }} impl D {{ {body} o = e1.y; }}
#[test] entity T {{}} impl T {{ let o: integer; let d: D = {{ .o = o }}; process {{ await 1ns; print!(\"> {{}}\", o); }} }}"
        ),
    }
    };
    for in_test in [true, false] {
        let compilation = compile("each", &program(each, in_test), Emit::Ir);
        let errors = errors(&compilation);
        assert_eq!(errors.len(), 1, "{}", compilation.render_diagnostics());
        assert_eq!(errors[0].message, "unknown value `e2`");
        for (name, body) in [("after", after), ("signal", signal)] {
            assert_eq!(
                run(name, &program(body, in_test)),
                ["3"],
                "{name} {in_test}"
            );
        }
    }
}

/// Items of a module, and an implementation's `const`, have no order.
#[test]
fn items_have_no_order() {
    let source = "module m;
#[test] entity T {} impl T {
    let y: integer; let d: D = { .y = y };
    process { await 1ns; print!(\"> {}\", y); }
}
entity D { y: integer out } impl D { y = twice(K) + L; const L: integer = 1; }
fn twice(n: integer) -> integer { return n + same(n); }
fn same(n: integer) -> integer { return n; }
const K: integer = 2;";
    assert_eq!(run("items", source), ["5"]);
}

/// The place of a method of an entity counts as that of a process does.
#[test]
fn a_method_uses_what_is_above_it() {
    let source = |body: &str| {
        format!(
            "module m; entity D {{}} impl D {{ {body} }}
#[test] entity T {{}} impl T {{
    let d: D;
    process {{ await 1ns; print!(\"> {{}}\", d.get()); }}
}}"
        )
    };
    let (method, signal) = (
        "pub fn get() -> integer { return s; }",
        "let s: integer; s = 2;",
    );
    let below = compile("method", &source(&format!("{method} {signal}")), Emit::Ir);
    assert_eq!(errors(&below)[0].message, "unknown value `s`");
    assert_eq!(run("method", &source(&format!("{signal} {method}"))), ["2"]);
}

/// An attribute names what is above it. Ports and entities are above every
/// body.
#[test]
fn an_attribute_is_bound_below_what_it_is_on() {
    let source = |body: &str| {
        format!(
            "module m; attr kind: integer for entity, let, port = 1;
entity D {{ y: integer out }} impl D {{ attr kind for y = 3; {body} }}
attr kind for D = 9;
#[test] entity T {{}} impl T {{
    let y: integer; let d: D = {{ .y = y }};
    process {{ await 1ns; print!(\"> {{}}\", y); }}
}}"
        )
    };
    for (name, signal, attribute, rest) in [
        (
            "signal",
            "let s: integer;",
            "attr kind for s = 7;",
            "y = s::kind;",
        ),
        (
            "instance",
            "let e: E;",
            "attr kind for e = 7;",
            "y = e::kind;",
        ),
    ] {
        let entity = |body: String| source(&body) + "\nentity E {} impl E {}";
        for (at, (open, close)) in [("", ""), ("b: {", "}")].into_iter().enumerate() {
            let below = entity(format!("{open} {signal} {attribute} {rest} {close}"));
            assert_eq!(run(&format!("{name}{at}"), &below), ["7"], "{open}");
            let above = entity(format!("{open} {attribute} {signal} {rest} {close}"));
            assert_eq!(run(&format!("{name}{at}"), &fixed(&above)), ["7"], "{open}");
        }
    }
}
