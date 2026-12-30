#![cfg(feature = "llvm")]

//! The checker picks attribute value types, rejected array constructors and
//! kernel conversions by the declaration a type resolves to, never by how it
//! is spelled: an alias of a kernel type (`type I = integer;`) is that type.
//! Format arguments that are `-> [Char]` calls print as text.

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Compile `input` as a test executable.
fn compile(name: &str, input: &str) -> (PathBuf, Compilation) {
    let directory =
        std::env::temp_dir().join(format!("siox_last_spellings_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let compilation = Compiler::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std")))
        .compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), input),
                Emit::TestExecutable,
            )
            .with_output(directory.join("test.bin")),
        );
    (directory, compilation)
}

/// Build and run `input`, which must pass; return its output.
fn run(name: &str, input: &str) -> String {
    let (directory, compilation) = compile(name, input);
    assert!(
        compilation.succeeded(),
        "{name}: {}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure,
    );
    let output = std::process::Command::new(directory.join("test.bin"))
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    let _ = std::fs::remove_dir_all(directory);
    assert!(output.status.success(), "{name}: {report}");
    report
}

/// Compile `input`, which must fail; return its rendered diagnostics.
fn rejected(name: &str, input: &str) -> String {
    let (directory, compilation) = compile(name, input);
    let report = compilation.render_diagnostics();
    let _ = std::fs::remove_dir_all(directory);
    assert!(!compilation.succeeded(), "{name} compiled:\n{report}");
    report
}

/// An attribute declared with an alias of `integer` or `[Char]` takes that
/// value type. By head name both were `Other`, so any value passed.
#[test]
fn attribute_value_types_hold_through_aliases() {
    for (ty, value, want) in [
        ("I", "\"x\"", "expects an integer value"),
        ("integer", "\"x\"", "expects an integer value"),
        ("[C]", "3", "expects a string value"),
        ("[Char]", "3", "expects a string value"),
    ] {
        let out = rejected(
            "attr_value",
            &format!(
                "module probe;\ntype I = integer;\ntype C = Char;\n\
                 attr tag: {ty} for entity = {value};\n#[test] entity T {{}}\n"
            ),
        );
        assert!(out.contains(want), "{ty}: {out}");
    }
}

/// `[I; 2](x)`, `[B; 2](x)`, `[C; 2](x)` are arrays of kernel types and have
/// no constructor, as `[integer; 2](x)` has none. By spelling the alias
/// skipped the error.
#[test]
fn an_array_of_a_kernel_alias_has_no_constructor() {
    for (alias, value) in [("I", "1"), ("B", "true"), ("C", "'a'"), ("integer", "1")] {
        let out = rejected(
            "kernel_array_constructor",
            &format!(
                "module probe;\ntype I = integer;\ntype B = Bool;\ntype C = Char;\n\
                 #[test] entity T {{}}\nimpl T {{\n    process {{\n        \
                 let a: [{alias}; 2] = [{value}, {value}];\n        \
                 let b: [{alias}; 2] = [{alias}; 2](a);\n    }}\n}}\n"
            ),
        );
        assert!(
            out.contains(&format!("`[{alias}; 2]` is an array, not a vector family")),
            "{alias}: {out}"
        );
    }
}

/// A conversion through an alias of a kernel type (`R(u)`, `type R = real`)
/// dispatches by its argument's type, as `real(u)` does.
#[test]
fn kernel_conversions_through_aliases() {
    let out = run(
        "kernel_conversion",
        r#"module probe;
use std::bits::unsigned;
type R = real;
type I = integer;
type N = natural;
#[test] entity T {}
impl T {
    process {
        let u: unsigned<8> = unsigned<8>(5);
        let r: real = R(u);
        let i: integer = I(u);
        let n: natural = N(u);
        print!("|{} {} {}|", r, i, n);
    }
}
"#,
    );
    assert!(
        out.contains("|5.0 5 5|") || out.contains("|5 5 5|"),
        "{out}"
    );
}

/// A `-> [Char]` call is a format argument directly, through an alias too.
/// It had no native lowering unless stored in a local first.
#[test]
fn a_text_call_prints_directly() {
    for text in ["Char", "C"] {
        let out = run(
            &format!("text_call_{text}"),
            &format!(
                r#"module probe;
type C = Char;
fn pick(b: Bool) -> [{text}] {{ if b {{ return "ab"; }} return "xyz"; }}
#[test] entity T {{}}
impl T {{
    process {{
        let f: Bool = false;
        print!("|{{}}|{{}}|{{}}|{{:?}}|", pick(true), pick(false), pick(f), pick(true));
    }}
}}
"#
            ),
        );
        assert!(out.contains("|ab|xyz|xyz|\"ab\"|"), "{text}: {out}");
    }
}

/// Implementing `Resolve` for a struct with fields is rejected for the core
/// trait, through a renamed import too, and only for it: a user trait named
/// `Resolve` is an ordinary trait. By leaf spelling the renamed import passed
/// and the user trait was rejected.
#[test]
fn struct_resolve_is_selected_by_the_core_trait() {
    let program = |head: &str, tr: &str| {
        format!(
            "module probe;\n{head}\nstruct Packet {{ pub x: integer }}\n\
             impl {tr} for Packet {{ fn resolve(rhs: Packet) -> Packet {{ \
             return {{ .x = self.x + rhs.x }}; }} }}\n#[test] entity T {{}}\n"
        )
    };
    let out = rejected(
        "resolve_renamed",
        &program("use R = core::ops::Resolve;", "R"),
    );
    assert!(out.contains("a struct with fields"), "{out}");
    let user = "trait Resolve { fn resolve(rhs: Self) -> Self; }";
    let (directory, compilation) = compile("resolve_user", &program(user, "Resolve"));
    let _ = std::fs::remove_dir_all(directory);
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
}
