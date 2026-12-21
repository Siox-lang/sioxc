#![cfg(feature = "llvm")]

//! Hardware lowering selects a value's operators, methods and conversions by
//! the value's resolved declaration, never by its spelled type key: a view
//! in another module that shares a struct's or an enum's name (so both spell
//! the same key) leaves the struct's and the enum's impls selectable in
//! hardware, as it already does in a testbench process.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Build `input` (with sibling module files) as a test executable, run it,
/// and return its standard output.
fn run(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let directory = std::env::temp_dir().join(format!(
        "siox_hardware_type_handles_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }
    let binary = directory.join("test.bin");
    let compilation = Compiler::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std")))
        .compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), input),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}\nretained artifact: {}",
        compilation.render_diagnostics(),
        compilation.failure,
        directory.display()
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}\nretained artifact: {}",
        String::from_utf8_lossy(&output.stderr),
        directory.display()
    );
    std::fs::remove_dir_all(directory).unwrap();
    stdout
}

const VIEW_MODULE: &str = "module v;
pub struct Wire { pub data: integer }
pub view Foo for Wire { data out }
pub view State for Wire { data out }
";

/// A struct `a::Foo` beside a view `v::Foo`: hardware `x + x`, `x.get()`
/// and `Foo(n)` select the struct's operator, method and conversion.
#[test]
fn a_view_namesake_of_a_struct_leaves_its_hardware_impls_selectable() {
    let struct_module = "module a;
use std::ops::Add;
pub struct Foo { pub value: integer }
impl Add<Foo, integer> for Foo {
    fn add(rhs: Foo) -> integer { return self.value + rhs.value + 100; }
}
impl Foo {
    pub fn get() -> integer { return self.value * 3; }
}
impl From<integer> for Foo {
    static fn from(v: integer) -> Foo { return Foo { .value = v + 1 }; }
}
";
    for imports in [
        "use a::Foo; use V = v::Foo;",
        "use F = a::Foo; use Foo = v::Foo;",
    ] {
        let foo = if imports.starts_with("use a::Foo") {
            "Foo"
        } else {
            "F"
        };
        let input = format!(
            r#"module probe;
{imports}
use v::Wire;
entity Dut {{ n: integer in, s: integer out, g: integer out, c: integer out }}
impl Dut {{
    let x: {foo};
    x = {{ .value = n }};
    s = x + x;
    g = x.get();
    let y: {foo};
    y = {foo}(n);
    c = y.value;
}}
#[test] entity T {{}}
impl T {{
    let n: integer = 5;
    let d: Dut = {{ .n = n }};
    process {{
        await 1ns;
        let s: integer = d.s;
        let g: integer = d.g;
        let c: integer = d.c;
        print!("|HW {{}} {{}} {{}}|", s, g, c);
    }}
}}"#
        );
        let report = run(
            "struct",
            &[("a.siox", struct_module), ("v.siox", VIEW_MODULE)],
            &input,
        );
        assert!(report.contains("|HW 110 15 6|"), "{imports}: {report}");
        let control = run(
            "control",
            &[
                ("a.siox", struct_module),
                ("v.siox", &VIEW_MODULE.replace("Foo", "Other")),
            ],
            &input
                .replace("use V = v::Foo;", "")
                .replace("use Foo = v::Foo;", ""),
        );
        assert!(
            control.contains("|HW 110 15 6|"),
            "control {imports}: {control}"
        );
    }
}

/// An enum `a::State` beside a view `v::State`: a hardware method call on
/// the enum selects the enum's impl.
#[test]
fn a_view_namesake_of_an_enum_leaves_its_hardware_methods_selectable() {
    let enum_module = "module a;
pub enum State { Idle, Busy, Done }
impl State {
    pub fn next() -> State {
        return match self { State::Idle => State::Busy, State::Busy => State::Done, _ => State::Idle };
    }
}
";
    let report = run(
        "enum",
        &[("a.siox", enum_module), ("v.siox", VIEW_MODULE)],
        r#"module probe;
use a::State;
use V = v::State;
use v::Wire;
entity Dut { b: Bool in, q: Bool out }
impl Dut {
    let s: State;
    s = if b { State::Busy } else { State::Idle };
    q = s.next() == State::Done;
}
#[test] entity T {}
impl T {
    let b: Bool = true;
    let d: Dut = { .b = b };
    process {
        await 1ns;
        let q: Bool = d.q;
        print!("|HW {}|", q);
    }
}"#,
    );
    assert!(report.contains("|HW true|"), "{report}");
}

/// A hardware function's parameter is typed by the declaration its written
/// type resolves to, not by the type's spelled head: through a renamed
/// import (`B` for `b::Word`, beside an unrelated `c::B`) or a qualified
/// path (`b::Word`), a literal argument's operator is `b::Word`'s.
#[test]
fn a_parameter_spelled_through_an_import_selects_its_declared_type() {
    let word = |module: &str, name: &str, bits: &str| {
        format!(
            "module {module};
use std::logic::Logic;
use std::ops::Add;
#[vector]
pub struct {name}([Logic]);
impl Add<{name}, {name}> for {name} {{
    fn add(rhs: {name}) -> {name} {{
        let r: {name}<8> = \"{bits}\";
        return r;
    }}
}}
"
        )
    };
    for (imports, ty) in [("use B = b::Word;", "B"), ("use B = b::Word;", "b::Word")] {
        let input = format!(
            r#"module probe;
{imports}
use C = c::B;
fn twice(x: {ty}) -> {ty} {{ return x + x; }}
entity Dut {{ q: {ty}<8> out }}
impl Dut {{
    q = twice("00000001");
}}
#[test] entity T {{}}
impl T {{
    let d: Dut = {{}};
    process {{
        await 1ns;
        let h: {ty}<8> = d.q;
        print!("|HW {{:?}}|", h);
    }}
}}"#
        );
        let report = run(
            "parameter",
            &[
                ("b.siox", &word("b", "Word", "10100101")),
                ("c.siox", &word("c", "B", "11110000")),
            ],
            &input,
        );
        assert!(report.contains("|HW 10100101|"), "{imports}: {report}");
    }
}
