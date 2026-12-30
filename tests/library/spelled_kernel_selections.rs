#![cfg(feature = "llvm")]

//! Lowering and checking pick kernel and core behaviour (`Char` text,
//! `integer` ranges, `Display`/`Formatter`, call result types) by the
//! declaration a type resolves to, never by how its last segment is spelled:
//! a user namesake is its own type, and an alias or renamed import of the
//! kernel/core item is still that item.

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::path::{Path, PathBuf};

fn directory(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("siox_spelled_kernel_{name}_{}", std::process::id()))
}

/// Compile `input` (with sibling module files) as a test executable.
fn compile(name: &str, files: &[(&str, &str)], input: &str) -> (PathBuf, Compilation) {
    let directory = directory(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }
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

/// Build and run `input`; return whether it passed and its output.
fn execute(name: &str, files: &[(&str, &str)], input: &str) -> (bool, String) {
    let (directory, compilation) = compile(name, files, input);
    assert!(
        compilation.succeeded(),
        "{}\n{:?}\nretained artifact: {}",
        compilation.render_diagnostics(),
        compilation.failure,
        directory.display()
    );
    let output = std::process::Command::new(directory.join("test.bin"))
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    std::fs::remove_dir_all(directory).unwrap();
    (output.status.success(), report)
}

/// Build and run `input`, which must pass; return its output.
fn run(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let (passed, report) = execute(name, files, input);
    assert!(passed, "{name}: {report}");
    report
}

/// Compile `input`, which must fail; return its rendered diagnostics.
fn rejected(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let (directory, compilation) = compile(name, files, input);
    let report = compilation.render_diagnostics();
    assert!(!compilation.succeeded(), "{name} compiled:\n{report}");
    remove(&directory);
    report
}

fn remove(directory: &Path) {
    let _ = std::fs::remove_dir_all(directory);
}

/// `Display::fmt` is recognised by the core `Formatter` it takes, through a
/// renamed import, and only that: a `fmt` taking a user `Formatter` leaves
/// the built-in form, and a user trait named `Display` is an ordinary trait.
/// By leaf, `fn fmt(f: F)` printed the struct's built-in form, the user
/// `fmt` printed nothing, and the user trait's `if` was rejected as a
/// `Display::fmt` body.
#[test]
fn display_is_selected_by_core_formatter_and_display() {
    let user = "module u;
pub struct Formatter {}
pub trait Display { fn fmt(x: integer) -> integer; }
";
    let out = run(
        "display",
        &[("u.siox", user)],
        r#"module probe;
use F = core::fmt::Formatter;
use UserFormatter = u::Formatter;
use UserDisplay = u::Display;
pub struct P { pub v: integer }
impl Display for P {
    fn fmt(f: F) { write!(f, "P<{}>", self.v); }
}
pub struct Q { pub v: integer }
impl Q {
    pub fn fmt(f: UserFormatter) { }
}
pub struct R { pub v: integer }
impl UserDisplay for R {
    fn fmt(x: integer) -> integer { if x > 0 { return x; } return self.v - x; }
}
#[test] entity T {}
impl T {
    process {
        let p: P = { .v = 3 };
        let q: Q = { .v = 4 };
        let r: R = { .v = 5 };
        print!("|{}|{}|{}|", p, q, r.fmt(-4));
    }
}
"#,
    );
    assert!(out.contains("|P<3>|Q { v: 4 }|9|"), "{out}");
}

/// `[C]` for `type C = Char` is text, as `[Char]` is: a struct field of it
/// is sized by its value, and a `-> [C]` result is the returned branch's
/// text. By leaf, the field was rejected as unsized and the call's length
/// read 96.
#[test]
fn text_through_a_char_alias_is_text() {
    for text in ["C", "Char"] {
        let out = run(
            &format!("text_{text}"),
            &[],
            &format!(
                r#"module probe;
pub type C = Char;
pub struct S {{ pub name: [{text}] }}
fn pick(b: Bool) -> [{text}] {{ if b {{ return "ab"; }} return "xyz"; }}
#[test] entity T {{}}
impl T {{
    process {{
        let s: S = {{ .name = "abc" }};
        let t: [{text}; 3] = "def";
        let l: [{text}] = t;
        let n: integer = pick(true)::length;
        let m: integer = pick(false)::length;
        print!("|{{}}|{{}} {{}}|{{}} {{}}|", s.name, l::length, l, n, m);
    }}
}}
"#
            ),
        );
        assert!(out.contains("|abc|3 def|2 3|"), "{text}: {out}");
    }
}

/// An array of a user struct named `Char` is not text: an unsized local of
/// it takes its value's length, and an unsized field of it has no size. By
/// leaf, the local had no native lowering and the field was accepted.
#[test]
fn an_array_of_a_user_char_struct_is_not_text() {
    for name in ["Char", "Other"] {
        let user = format!("module u;\npub struct {name} {{ pub v: integer }}\n");
        let out = run(
            &format!("user_array_{name}"),
            &[("u.siox", &user)],
            &format!(
                r#"module probe;
use u::{name};
#[test] entity T {{}}
impl T {{
    process {{
        let a: [{name}; 2] = [{{ .v = 1 }}, {{ .v = 2 }}];
        let l: [{name}] = a;
        print!("|{{}} {{}}|", l::length, l[1].v);
    }}
}}
"#
            ),
        );
        assert!(out.contains("|2 2|"), "{name}: {out}");
        let report = rejected(
            &format!("user_field_{name}"),
            &[("u.siox", &user)],
            &format!(
                "module probe;\nuse u::{name};\npub struct S {{ pub cells: [{name}] }}\n\
                 #[test] entity T {{}}\nimpl T {{ process {{ print!(\"x\"); }} }}\n"
            ),
        );
        assert!(
            report.contains(&format!("field `cells` has no fixed size: `[{name}]`")),
            "{name}: {report}"
        );
    }
}

/// An imported function's result of a user struct named `Char` is that
/// struct in a testbench (its fields, its methods) and in hardware.
#[test]
fn an_imported_user_char_result_is_the_struct() {
    for name in ["Char", "Other"] {
        let user = format!(
            "module u;
pub struct {name} {{ pub v: integer }}
impl {name} {{
    pub fn bump() -> {name} {{ return {name} {{ .v = self.v + 1 }}; }}
}}
pub fn make(x: integer) -> {name} {{ return {name} {{ .v = x }}; }}
pub fn same(x: {name}) -> {name} {{ return x; }}
"
        );
        let out = run(
            &format!("result_{name}"),
            &[("u.siox", &user)],
            &format!(
                r#"module probe;
use U = u::{name};
entity Dut {{ n: integer in, s: integer out }}
impl Dut {{ s = u::make(n).v + u::same(u::make(n)).v; }}
#[test] entity T {{}}
impl T {{
    let n: integer = 5;
    let d: Dut = {{ .n = n }};
    process {{
        let c: U = u::make(4);
        let e: U = c.bump().bump();
        await 1ns;
        let s: integer = d.s;
        print!("|{{}} {{}} {{}} {{}}|HW {{}}|", e.v, u::make(9).v, c.bump().v,
            u::same(e).bump().v, s);
    }}
}}
"#
            ),
        );
        assert!(out.contains("|6 9 5 7|HW 10|"), "{name}: {out}");
    }
}

/// `integer<0..9>` reached through an alias keeps its range: a constant
/// outside it is rejected, and a local of it checks its value at run time.
#[test]
fn integer_ranges_hold_through_aliases() {
    for ty in ["R", "integer<0..9>"] {
        let report = rejected(
            "range_constant",
            &[],
            &format!(
                "module probe;\ntype R = integer<0..9>;\n#[test] entity T {{}}\n\
                 impl T {{ process {{ let x: {ty} = 12; print!(\"{{}}\", x); }} }}\n"
            ),
        );
        assert!(
            report.contains("value 12 is outside the range 0..9"),
            "{ty}: {report}"
        );
        let (passed, out) = execute(
            "range_runtime",
            &[],
            &format!(
                r#"module probe;
type R = integer<0..9>;
#[test] entity T {{}}
impl T {{
    let n: integer = 10;
    process {{
        let x: {ty} = 3;
        print!("|before {{}}|", x);
        x = x + n;
        print!("|after {{}}|", x);
    }}
}}
"#
            ),
        );
        assert!(
            !passed && out.contains("|before 3|") && out.contains("range 0..9 (it was 13)"),
            "{ty}: {out}"
        );
    }
}

/// A generic over values only (`<W: integer>`) is checked where it is
/// declared, also when its bound is an alias of `integer`.
#[test]
fn a_value_generic_bound_through_an_alias_is_checked() {
    for bound in ["I", "integer"] {
        let report = rejected(
            "value_generic",
            &[],
            &format!(
                "module probe;\ntype I = integer;\n\
                 fn f<W: {bound}>() -> integer {{ let b: Bool = 3; return W; }}\n\
                 #[test] entity T {{}}\nimpl T {{ process {{ print!(\"x\"); }} }}\n"
            ),
        );
        assert!(
            report.contains("cannot initialize Bool with integer"),
            "{bound}: {report}"
        );
    }
}

/// `write!` appends only to the core `Formatter`, and `From` for a type
/// parameter is rejected through a renamed import: by name, `write!` to a
/// user `Formatter` passed the checker, and `impl<T> Conv<Box<T>> for T`
/// was not seen as a `From`.
#[test]
fn write_and_from_checks_use_the_core_items() {
    let report = rejected(
        "write_user_formatter",
        &[("u.siox", "module u;\npub struct Formatter {}\n")],
        "module probe;\nuse u::Formatter;\npub struct Q { pub v: integer }\n\
         impl Q { pub fn show(f: Formatter) { write!(f, \"{}\", self.v); } }\n\
         #[test] entity T {}\nimpl T { process { print!(\"x\"); } }\n",
    );
    assert!(
        report.contains("`write!` writes to a `Formatter`"),
        "{report}"
    );
    let report = rejected(
        "from_parameter",
        &[],
        "module probe;\nuse Conv = core::convert::From;\nstruct Box<T> { pub val: T }\n\
         impl<T> Conv<Box<T>> for T { static fn from(b: Box<T>) -> T { return b.val; } }\n\
         #[test] entity T {}\nimpl T { process { print!(\"x\"); } }\n",
    );
    assert!(
        report.contains("cannot implement `From` for a type parameter"),
        "{report}"
    );
}
