#![cfg(feature = "llvm")]

//! Hardware lowering types an operand by its resolved declaration, never by
//! a type key spelled back into a name: a user type that shares a kernel
//! builtin's name (`Char`, `real`) is neither the builtin nor mistaken for
//! it, and a kernel reached through an alias (`type I = integer`) is the
//! kernel, in hardware as in a testbench process.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Build `input` (with sibling module files) as a test executable, run it,
/// and return its standard output.
fn run(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let directory = std::env::temp_dir().join(format!(
        "siox_operand_owner_identity_{name}_{}",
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

/// A user struct named `Char` in another module: a kernel `Char` right
/// operand still selects the impl declared for the kernel `Char`.
#[test]
fn a_user_char_struct_leaves_kernel_char_operands_alone() {
    for name in ["Char", "Other"] {
        let user = format!("module u;\npub struct {name} {{ pub v: integer }}\n");
        let input = &format!(
            r#"module probe;
use std::ops::Add;
use U = u::{name};
pub struct Foo {{ pub v: integer }}
impl Add<Char, integer> for Foo {{
    fn add(rhs: Char) -> integer {{ return self.v + 1000; }}
}}
impl Add<integer, integer> for Foo {{
    fn add(rhs: integer) -> integer {{ return self.v + 2000; }}
}}
entity Dut {{ n: integer in, s: integer out }}
impl Dut {{
    let x: Foo;
    x = {{ .v = n }};
    let c: Char = 'a';
    s = x + c;
}}
#[test] entity T {{}}
impl T {{
    let n: integer = 5;
    let d: Dut = {{ .n = n }};
    process {{
        let x: Foo = {{ .v = 7 }};
        let c: Char = 'a';
        let t: integer = x + c;
        await 1ns;
        let s: integer = d.s;
        print!("|TB {{}}|HW {{}}|", t, s);
    }}
}}"#
        );
        let report = run(name, &[("u.siox", &user)], input);
        assert!(report.contains("|TB 1007|HW 1005|"), "{name}: {report}");
    }
}

/// A user struct named `Char`, with its own operator, used as a hardware
/// operand through a renamed import: it is the struct, not the kernel.
#[test]
fn a_user_struct_named_char_is_not_the_kernel() {
    for name in ["Char", "Other"] {
        let user = format!(
            "module u;
use std::ops::Add;
pub struct {name} {{ pub v: integer }}
impl Add<{name}, {name}> for {name} {{
    fn add(rhs: {name}) -> {name} {{ return {name} {{ .v = self.v + rhs.v + 100 }}; }}
}}
"
        );
        let input = format!(
            r#"module probe;
use U = u::{name};
fn twice(x: U) -> integer {{
    let y: U = x + x;
    return y.v;
}}
entity Dut {{ n: integer in, s: integer out, t: integer out }}
impl Dut {{
    let x: U;
    x = {{ .v = n }};
    let y: U;
    y = x + x;
    s = y.v;
    t = twice(x);
}}
#[test] entity T {{}}
impl T {{
    let n: integer = 5;
    let d: Dut = {{ .n = n }};
    process {{
        await 1ns;
        let s: integer = d.s;
        let t: integer = d.t;
        print!("|HW {{}} {{}}|", s, t);
    }}
}}"#
        );
        let report = run(&format!("struct_{name}"), &[("u.siox", &user)], &input);
        assert!(report.contains("|HW 110 110|"), "{name}: {report}");
    }
}

/// A kernel `integer` reached through an alias is signed in a hardware
/// function's body, as when written directly.
#[test]
fn an_integer_alias_parameter_is_the_kernel_integer() {
    for ty in ["I", "integer"] {
        let input = format!(
            r#"module probe;
type I = integer;
fn negative(x: {ty}) -> Bool {{ return x < 0; }}
fn half(x: {ty}) -> {ty} {{ return x / 2; }}
entity Dut {{ n: integer in, q: Bool out, h: integer out }}
impl Dut {{
    q = negative(n);
    h = half(n);
}}
#[test] entity T {{}}
impl T {{
    let n: integer = -6;
    let d: Dut = {{ .n = n }};
    process {{
        await 1ns;
        let q: Bool = d.q;
        let h: integer = d.h;
        print!("|HW {{}} {{}}|", q, h);
    }}
}}"#
        );
        let report = run(&format!("alias_{ty}"), &[], &input);
        assert!(report.contains("|HW true -3|"), "{ty}: {report}");
    }
}

/// Inside its own module a user struct `Char` is written `Char`: an array of
/// it, its elements' operator and a function over it are the struct's.
#[test]
fn a_user_char_struct_spelled_char_in_its_module_is_the_struct() {
    for name in ["Char", "Other"] {
        let user = format!(
            "module u;
use std::ops::Add;
pub struct {name} {{ pub v: integer }}
impl Add<{name}, {name}> for {name} {{
    fn add(rhs: {name}) -> {name} {{ return {name} {{ .v = self.v + rhs.v + 100 }}; }}
}}
fn twice(x: {name}) -> integer {{
    let y: {name} = x + x;
    return y.v;
}}
pub entity Dut {{ n: integer in, s: integer out, t: integer out }}
impl Dut {{
    let xs: [{name}; 2];
    xs[0] = {{ .v = n }};
    xs[1] = {{ .v = n + 1 }};
    let y: {name};
    y = xs[0] + xs[1];
    s = y.v;
    t = twice(xs[1]);
}}
"
        );
        let input = r#"module probe;
use u::Dut;
#[test] entity T {}
impl T {
    let n: integer = 5;
    let d: Dut = { .n = n };
    process {
        await 1ns;
        let s: integer = d.s;
        let t: integer = d.t;
        print!("|HW {} {}|", s, t);
    }
}"#;
        let report = run(&format!("own_{name}"), &[("u.siox", &user)], input);
        assert!(report.contains("|HW 111 112|"), "{name}: {report}");
    }
}

/// A testbench `T::f` call selects `T`'s member by the owner its path
/// resolves to, and a trait's static default by the implementing owner and
/// the trait: same-named structs in two modules, one named like the kernel
/// `Char`, each keep their own.
#[test]
fn testbench_associated_calls_select_by_owner() {
    for name in ["Char", "Other"] {
        let module = |module: &str, value: i64| {
            format!(
                "module {module};
pub trait Meter {{ static fn tag() -> integer {{ return {value} + 1; }} }}
pub struct {name} {{ pub v: integer }}
impl {name} {{ pub static fn label() -> integer {{ return {value}; }} }}
impl Meter for {name} {{}}
"
            )
        };
        let input = format!(
            r#"module probe;
use A = a::{name};
use B = b::{name};
use a::Meter;
#[test] entity T {{}}
impl T {{
    process {{
        let x: integer = A::label();
        let y: integer = B::label();
        let z: integer = A::tag();
        let c: Char = 'a';
        print!("|TB {{}} {{}} {{}} {{}}|", x, y, z, c);
    }}
}}"#
        );
        let report = run(
            &format!("associated_{name}"),
            &[("a.siox", &module("a", 10)), ("b.siox", &module("b", 20))],
            &input,
        );
        assert!(report.contains("|TB 10 20 11 a|"), "{name}: {report}");
    }
}

/// A testbench function taking a user struct named `Char` and returning the
/// kernel `Char` returns a character, not its argument's shape; one
/// returning the struct returns the struct.
#[test]
fn testbench_kernel_char_result_is_not_a_user_char_argument() {
    for name in ["Char", "Other"] {
        let user = format!("module u;\npub struct {name} {{ pub v: integer }}\n");
        let input = format!(
            r#"module probe;
use U = u::{name};
fn code(c: U) -> Char {{ if c.v > 0 {{ return 'z'; }} return 'y'; }}
fn same(c: U) -> U {{ return {{ .v = c.v + 1 }}; }}
#[test] entity T {{}}
impl T {{
    process {{
        let x: U = {{ .v = 7 }};
        let c: Char = code(x);
        let y: U = same(x);
        print!("|TB {{}} {{}}|", c, y.v);
    }}
}}"#
        );
        let report = run(&format!("char_result_{name}"), &[("u.siox", &user)], &input);
        assert!(report.contains("|TB z 8|"), "{name}: {report}");
    }
}
