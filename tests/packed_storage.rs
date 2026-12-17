//! A value's stored code is the compiler's own (`docs/proposals/packed-storage.md`).
//! What a design can see stays what its source declares: the number an explicit
//! conversion gives, the symbol that prints, and the numbers C code exchanges.
//!
//! The expected numbers are read from the enum's declaration, not from the
//! compiled design: a wrong code mapped back by the same wrong table would agree
//! with itself.

#[cfg(feature = "llvm")]
use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_packed_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    let lines = text.lines().filter_map(|line| line.strip_prefix("| "));
    lines.map(str::to_string).collect()
}

/// The variants of std's logic enum and the numbers its declaration gives them.
#[cfg(feature = "llvm")]
fn logic() -> Vec<(String, u64)> {
    use siox::syntax::ast::{Expr, Item};
    let mut sink = siox::diag::DiagnosticSink::new();
    let source = include_str!("../std/logic.siox");
    let module = siox::syntax::parse_module(siox::diag::FileId(0), source, &mut sink);
    let mut enums = module.items.iter().filter_map(|item| match item {
        Item::Enum(declaration) => Some(declaration),
        _ => None,
    });
    let declaration = enums.find(|item| item.name.text == "ULogic").unwrap();
    let mut next = 0;
    let variants = declaration.variants.iter().map(|variant| {
        let number = match &variant.value {
            Some(Expr::Int { text, .. }) => text.parse().unwrap(),
            Some(other) => panic!("not a plain number: {other:?}"),
            None => next,
        };
        next = number + 1;
        (variant.name.text.clone(), number)
    });
    variants.collect()
}

/// Each conversion, in hardware (`y`, `w`, `e`) and in the testbench, and a
/// comparison with each number.
#[cfg(feature = "llvm")]
#[test]
fn a_logic_value_converts_to_its_declared_number() {
    let logic = logic();
    let symbols: Vec<_> = logic.iter().map(|(symbol, _)| symbol.as_str()).collect();
    let is = |value: &str| {
        let tests = logic
            .iter()
            .map(|(_, n)| format!("if {value} == {n} {{ {n} }} else "));
        tests.collect::<String>() + "{ 99 }"
    };
    let source = format!(
        r#"module logic;
use std::bits::unsigned;
use std::logic::Logic;
entity E {{ l: Logic in, v: unsigned<2> in, y: integer out, w: unsigned<6> out, e: integer out, is: integer out }}
impl E {{ y = integer(l); w = unsigned<6>(l); e = integer(v[1]); is = {hardware}; }}
#[test] entity T {{}}
impl T {{
    let l: Logic; let v: unsigned<2>; let y: integer; let w: unsigned<6>; let e: integer; let is: integer;
    let dut: E = {{ .l = l, .v = v, .y = y, .w = w, .e = e, .is = is }};
    let all: [Logic; {count}] = [{all}];
    run: process {{
        for i in 0..{last} {{
            l = all[i]; v[1] = all[i];
            await 1ns;
            let same: integer = {testbench};
            print!("| {{}} {{}} {{}} {{}} {{}}", l, y, w, e, is);
            print!("| {{}} {{}} {{}} {{}} {{}}", l, integer(l), unsigned<6>(l), integer(v[1]), same);
        }}
    }}
}}
"#,
        hardware = is("l"),
        testbench = is("l"),
        count = logic.len(),
        last = logic.len() - 1,
        all = symbols.join(", "),
    );
    let lines = run("logic", &source);
    let expected: Vec<String> = logic
        .iter()
        .flat_map(|(symbol, n)| vec![format!("{symbol} {n} {n} {n} {n}"); 2])
        .collect();
    assert_eq!(lines, expected);
}

/// A constant is folded before any engine runs, by a table of its own.
#[cfg(feature = "llvm")]
#[test]
fn a_constant_converts_to_its_declared_number() {
    let lines = run(
        "constants",
        r#"module constants;
use std::bits::unsigned;
use std::logic::Logic;
const X: Logic = 'X';
const ALL: [Logic; 3] = ['Z', 'U', '-'];
const DASH: Logic = ALL[2];
const WIDTH: integer = integer(X);
entity E { y: integer out, l: Logic out, w: unsigned<WIDTH> out }
impl E { y = integer(X) * 100 + integer(ALL[1]) * 10 + integer(DASH); l = X; w = 1; }
#[test] entity T {}
impl T {
    let y: integer; let l: Logic; let w: unsigned<WIDTH>;
    let dut: E = { .y = y, .l = l, .w = w };
    run: process {
        await 1ns;
        print!("| {} {} {}", y, l, w);
        print!("| {} {} {}", integer(X) * 100 + integer(ALL[1]) * 10 + integer(DASH), DASH, WIDTH);
    }
}
"#,
    );
    let logic = logic();
    let number = |symbol: &str| logic.iter().find(|(name, _)| name == symbol).unwrap().1;
    let (x, dash) = (number("'X'"), number("'-'"));
    let sum = x * 100 + number("'U'") * 10 + dash;
    assert_eq!(lines, [format!("{sum} 'X' 1"), format!("{sum} '-' {x}")]);
}

/// Nothing about the codes is std's alone: another logic type has numbers of
/// its own, with neither binary value at 0 or 1.
#[cfg(feature = "llvm")]
#[test]
fn a_logic_type_of_the_users_keeps_its_numbers() {
    let lines = run(
        "levels",
        r#"module levels;
use core::ops::LogicEncoding;
enum Level { 'X' = 7, '0' = 3, '1' = 40, 'Z' = 12 }
impl LogicEncoding for Level {
    fn to_bool() -> Bool { return self == '1'; }
    fn is_binary() -> Bool { return self == '0' or self == '1'; }
    fn is_high_impedance() -> Bool { return self == 'Z'; }
    fn to_x01() -> Level { if self == 'Z' { return 'X'; } return self; }
}
enum Pad(Level);
entity E { l: Level in, p: Pad in, y: integer out, z: integer out, o: Level out }
impl E { y = integer(l); z = integer(p); o = l; }
#[test] entity T {}
impl T {
    let l: Level; let p: Pad; let y: integer; let z: integer; let o: Level;
    let dut: E = { .l = l, .p = p, .y = y, .z = z, .o = o };
    let all: [Level; 4] = ['X', '0', '1', 'Z'];
    run: process {
        await 1ns;
        print!("| {} {} {} {}", l, o, y, integer(l));
        for i in 0..3 {
            l = all[i]; p = Pad(all[i]);
            await 1ns;
            print!("| {} {} {} {} {} {} {}", l, o, p, y, z, integer(l), integer(p));
        }
    }
}
"#,
    );
    assert_eq!(
        lines,
        [
            "'X' 'X' 7 7",
            "'X' 'X' 'X' 7 7 7 7",
            "'0' '0' '0' 3 3 3 3",
            "'1' '1' '1' 40 40 40 40",
            "'Z' 'Z' 'Z' 12 12 12 12",
        ]
    );
}

/// A growable array holds the same codes: an element read in a loop, by index
/// or from a file is the variant that was stored. A loop once read an element as
/// its position among the enum's symbols, which is right only for an enum that
/// counts up from 0.
#[cfg(feature = "llvm")]
#[test]
fn a_growable_array_gives_back_its_variants() {
    let file = std::env::temp_dir().join(format!("siox_packed_{}.txt", std::process::id()));
    std::fs::write(&file, "ca b").unwrap();
    let lines = run(
        "growable",
        &r#"module growable;
use std::logic::Logic;
enum Plain { 'a' = 5, 'b' = 2, 'c' = 9 }
#[test] entity T {}
impl T { run: process {
    await 1ns;
    let ps: Vec<Plain>; ps.push('a'); ps.push('b'); ps.push('c');
    for p in ps { print!("| {} {}", p, integer(p)); }
    ps[1] = ps[2];
    print!("| {} {} {}", ps[0], ps[1], ps[1] == 'c');
    let read_back: Vec<Plain> = read<Vec<Plain>>("FILE");
    for p in read_back { print!("| {} {}", p, integer(p)); }
    let ls: Vec<Logic>; ls.push('X'); ls.push('-');
    for l in ls { print!("| {} {} {}", l, l == 'X', l == '-'); }
} }
"#
        .replace("FILE", &file.display().to_string()),
    );
    let _ = std::fs::remove_file(file);
    assert_eq!(
        lines,
        [
            "'a' 5",
            "'b' 2",
            "'c' 9",
            "'a' 'c' true",
            "'c' 9",
            "'a' 5",
            "'b' 2",
            "'X' true false",
            "'-' false true",
        ]
    );
}

/// `sx_set` and `sx_read` speak the declared numbers to C. A number no variant
/// has, though it may be another's code, is none of them inside either.
#[cfg(feature = "llvm")]
#[test]
fn c_code_exchanges_declared_numbers() {
    let dir = std::env::temp_dir().join(format!("siox_packed_abi_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (object, harness, binary) = (dir.join("a.o"), dir.join("a.c"), dir.join("a"));
    let logic = logic();
    let tests: String = logic
        .iter()
        .map(|(symbol, number)| format!("if l == {symbol} {{ {number} }} else "))
        .collect();
    let declared: Vec<_> = logic.iter().map(|(_, number)| number.to_string()).collect();
    let source = format!(
        "module abi;\nuse std::logic::Logic;\n\
         entity E {{ l: Logic in, o: Logic out, y: integer out }}\n\
         impl E {{ o = l; y = {tests}{{ 99 }}; }}\n"
    );
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("abi.siox"), source),
            Emit::Object { top: None },
        )
        .with_output(&object),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let design = compilation.design.as_ref().unwrap();
    let id = |leaf: &str| {
        let named = |signal: &siox::ir::Signal| signal.path.ends_with(&format!(".{leaf}"));
        design.signals.iter().position(named).unwrap()
    };
    std::fs::write(
        &harness,
        format!(
            r#"
extern void sx_reset(void);
extern void sx_set(unsigned, unsigned long long);
extern unsigned long long sx_read(unsigned);
extern void sx_settle(void);
int main(void) {{
    sx_reset();
    const unsigned declared[] = {{ {declared} }};
    for (unsigned n = 0; n < 16; n++) {{
        int known = 0;
        for (unsigned i = 0; i < sizeof declared / sizeof *declared; i++) known |= declared[i] == n;
        sx_set({l}, n);
        sx_settle();
        if (sx_read({y}) != (known ? n : 99)) return 10 + n;
        if (known && (sx_read({l}) != n || sx_read({o}) != n)) return 40 + n;
    }}
    return 0;
}}
"#,
            declared = declared.join(", "),
            l = id("l"),
            o = id("o"),
            y = id("y"),
        ),
    )
    .unwrap();
    let link = std::process::Command::new("clang")
        .args([&harness, &object])
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let status = std::process::Command::new(&binary).status().unwrap();
    assert_eq!(status.code(), Some(0), "10+n: design, 40+n: read back");
    let _ = std::fs::remove_dir_all(dir);
}
