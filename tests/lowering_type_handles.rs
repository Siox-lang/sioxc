#![cfg(feature = "llvm")]

//! Lowering recovers a type from its key, and compares an implementation's
//! written return type with its owner, by resolved identity: a namesake in
//! another module (a user `Logic` beside std's, two modules' `Word`) never
//! changes which type a value has, in hardware or in a testbench process,
//! however the names are imported.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Build `input` (with sibling module files) as a test executable, run it,
/// and return its standard output.
fn run(name: &str, files: &[(&str, &str)], input: &str) -> String {
    let directory = std::env::temp_dir().join(format!(
        "siox_lowering_type_handles_{name}_{}",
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

const BUS: &str = "module bus;
use std::logic::Logic;
#[vector] pub struct Bus([Logic]);
";

/// A user enum named `Logic` beside std's: std's keeps its own key, and a
/// vector of std `Logic` still renders and matches its elements as `Logic`.
#[test]
fn a_user_logic_namesake_leaves_std_logic_elements_alone() {
    for shadow in ["pub enum Logic { A, B, C }", "pub enum Other { A, B, C }"] {
        let leaf = if shadow.contains("Logic") {
            "Logic"
        } else {
            "Other"
        };
        let input = format!(
            r#"module probe;
use bus::Bus;
use std::logic::Bit;
use Shadow = shadow::{leaf};
entity Dut {{ x: Bus<4> in, m: Bit out, k: Bit out }}
impl Dut {{
    m = match x {{ "1000" => '1', _ => '0' }};
    k = match x {{ "1-00" => '1', _ => '0' }};
}}
#[test] entity T {{}}
impl T {{
    let x: Bus<4> = "1X00";
    let d: Dut = {{ .x = x }};
    process {{
        let s: Shadow = Shadow::B;
        let y: Bus<4> = "1X0Z";
        let m: Bool = match x {{ "1000" => true, _ => false }};
        let k: Bool = match x {{ "1-00" => true, _ => false }};
        await 1ns;
        let hm: Bit = d.m;
        let hk: Bit = d.k;
        print!("|TB {{:?}} {{}} {{}} {{:?}}|", y, m, k, s);
        print!("|HW {{:?}} {{:?}}|", hm, hk);
    }}
}}"#
        );
        let report = run(
            leaf,
            &[
                ("bus.siox", BUS),
                ("shadow.siox", &format!("module shadow;\n{shadow}\n")),
            ],
            &input,
        );
        // `std_match`: the metavalue `X` matches only `-`.
        assert!(
            report.contains("|TB 1X0Z false true B|"),
            "{leaf}: {report}"
        );
        assert!(report.contains("|HW '0' '1'|"), "{leaf}: {report}");
    }
}

/// An operator on `b::Word` (imported as `B`) declared to return `a::Word`
/// (imported as `Word`) does not return "its own type" because the leaves
/// agree: its 16-bit result is not cut to the operand's 8 bits. Spelled
/// through renamed imports, the same program gives the same value.
#[test]
fn a_return_type_namesake_of_the_owner_is_not_the_owner() {
    let word = |module: &str| {
        format!("module {module};\nuse std::logic::Logic;\n#[vector] pub struct Word([Logic]);\n")
    };
    for (imports, a) in [
        ("use a::Word; use B = b::Word;", "Word"),
        ("use A = a::Word; use B = b::Word;", "A"),
    ] {
        let input = format!(
            r#"module probe;
use std::ops::Add;
{imports}
impl Add<B, {a}> for B {{
    fn add(rhs: B) -> {a} {{
        let r: {a}<16> = "1010101111001101";
        return r;
    }}
}}
entity Dut {{ x: B<8> in, y: B<8> in, q: {a}<16> out }}
impl Dut {{
    q = x + y;
}}
#[test] entity T {{}}
impl T {{
    let x: B<8> = "00000001";
    let y: B<8> = "00000010";
    let d: Dut = {{ .x = x, .y = y }};
    process {{
        let t: {a}<16> = x + y;
        await 1ns;
        let h: {a}<16> = d.q;
        print!("|TB {{:?}}|HW {{:?}}|", t, h);
    }}
}}"#
        );
        let report = run(a, &[("a.siox", &word("a")), ("b.siox", &word("b"))], &input);
        assert!(
            report.contains("|TB 1010101111001101|HW 1010101111001101|"),
            "{imports}: {report}"
        );
    }
}

/// A struct `a::Foo` and a view `v::Foo` share a lowering key spelling; a
/// testbench selects the struct's operator and method by the value's own
/// declaration, not by that spelling (which named both and so neither).
#[test]
fn a_view_namesake_of_a_struct_leaves_its_impls_selectable() {
    let struct_module = "module a;
use std::ops::Add;
pub struct Foo { pub value: integer }
impl Add<Foo, integer> for Foo {
    fn add(rhs: Foo) -> integer { return self.value + rhs.value + 100; }
}
impl Foo {
    pub fn get() -> integer { return self.value * 3; }
}
";
    let view_module = "module v;
pub struct Wire { pub data: integer }
pub view Foo for Wire { data out }
";
    let report = run(
        "view",
        &[("a.siox", struct_module), ("v.siox", view_module)],
        "module probe;
use a::Foo;
use V = v::Foo;
use v::Wire;
#[test] entity T {}
impl T {
    process {
        let x: Foo = { .value = 5 };
        let w: Wire V;
        let s: integer = x + x;
        let g: integer = x.get();
        print!(\"|TB {} {}|\", s, g);
    }
}",
    );
    assert!(report.contains("|TB 110 15|"), "{report}");
}
