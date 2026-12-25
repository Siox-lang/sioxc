//! A literal that an `if` or a `match` chooses takes the type of the operand beside it, as
//! one that stands alone does: `a == if c { '1' } else { '0' }` compared `a` with a `Char`
//! and was always false.
#![cfg(feature = "llvm")]

use std::path::PathBuf;
use std::process::Command;

/// Declarations, a value that uses them, and what it prints.
const VALUES: &[(&str, &str, &str)] = &[
    (
        "let a: Logic = '1';",
        "a == if c { '1' } else { '0' }",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "a != if c { '1' } else { '0' }",
        "false",
    ),
    (
        "let a: Logic = '1';",
        "(if c { '1' } else { '0' }) == a",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "((if c { '1' } else { '0' })) == (a)",
        "true",
    ),
    (
        "let a: Bit = '1';",
        "a == if c { '1' } else { '0' }",
        "true",
    ),
    (
        "let a: Logic = '0';",
        "a == if d { '1' } else if c { '0' } else { 'X' }",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "a == match n { 1 => '1', _ => '0' }",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "a == match n { 1 => if c { '1' } else { '0' }, _ => 'X' }",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "a and if c { '1' } else { '0' }",
        "'1'",
    ),
    (
        "let a: Logic = '1';",
        "(if c { '1' } else { '0' }) and a",
        "'1'",
    ),
    (
        "let a: Logic = '1';",
        "(a xor if c { '1' } else { '0' }) == '0'",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "a nand if c { '1' } else { '0' }",
        "'0'",
    ),
    ("let a: Bit = '1';", "a or if c { '1' } else { '0' }", "'1'"),
    (
        "let a: Char = '1';",
        "a == if c { '1' } else { '0' }",
        "true",
    ),
    (
        "let a: Bool = true;",
        "a == if c { true } else { false }",
        "true",
    ),
    (
        "let a: unsigned<2> = 1;",
        "a == if c { \"01\" } else { \"10\" }",
        "true",
    ),
    (
        "let a: unsigned<2> = 1;",
        "(if c { \"01\" } else { \"10\" }) == a",
        "true",
    ),
    (
        "let a: unsigned<2> = 1;",
        "a or if c { \"10\" } else { \"00\" }",
        "3",
    ),
    (
        "let a: unsigned<2> = 1;",
        "a + if c { \"10\" } else { \"00\" }",
        "3",
    ),
    (
        "let a: [Logic; 2] = \"01\";",
        "a == if c { \"01\" } else { \"10\" }",
        "true",
    ),
    (
        "let a: [Logic; 2] = \"01\";",
        "a == if c { ['0', '1'] } else { ['1', '0'] }",
        "true",
    ),
    (
        "let a: [Logic; 2] = \"01\";",
        "a[1] == if c { '1' } else { '0' }",
        "true",
    ),
    (
        "let a: [Char; 2] = \"01\";",
        "a == if c { \"01\" } else { \"10\" }",
        "true",
    ),
    (
        "let a: String = \"01\";",
        "a == if c { \"01\" } else { \"10\" }",
        "true",
    ),
    (
        "let a: unsigned<8> = 7;",
        "a == if c { 7 } else { 3 }",
        "true",
    ),
    ("let a: unsigned<8> = 7;", "a + if c { 1 } else { 2 }", "8"),
    (
        "let a: unsigned<8> = 7;",
        "(if c { 1 } else { 2 }) + a",
        "8",
    ),
    (
        "let a: unsigned<8> = 200;",
        "a > if c { 100 } else { 2 }",
        "true",
    ),
    (
        "let a: signed<8> = -3;",
        "a == if c { -3 } else { 2 }",
        "true",
    ),
    (
        "let a: signed<8> = -3;",
        "a < match n { 1 => 1, _ => 0 }",
        "true",
    ),
    ("let a: natural = 7;", "a == if c { 7 } else { 3 }", "true"),
    ("let a: real = 7.0;", "a == if c { 7 } else { 3 }", "true"),
    ("let a: real = 7.0;", "a + if c { 1 } else { 3 }", "8"),
    (
        "let a: sfixed<8, 4> = sfixed<8, 4>(1.5);",
        "a == if c { 1.5 } else { 3.0 }",
        "true",
    ),
    (
        "let a: Option<Logic> = Some('1');",
        "a == Some(if c { '1' } else { '0' })",
        "true",
    ),
    (
        "let a: Option<Logic> = Some('1');",
        "a == if c { Some('1') } else { None }",
        "true",
    ),
    (
        "let a: Option<Logic> = Some('1');",
        "Some(if c { '1' } else { '0' }) == a",
        "true",
    ),
    (
        "let a: Option<integer> = Some(1);",
        "a == Some(if c { 1 } else { 0 })",
        "true",
    ),
    (
        "let a: Option<unsigned<4>> = Some(1);",
        "a == Some(if c { 1 } else { 0 })",
        "true",
    ),
    (
        "let a: Option<Logic> = Some(if c { '1' } else { '0' });",
        "a == Some('1')",
        "true",
    ),
    (
        "let a: Step = Step::B;",
        "a == if c { Step::B } else { Step::A }",
        "true",
    ),
    (
        "let a: (Logic, integer) = ('1', 2);",
        "a == (if c { '1' } else { '0' }, 2)",
        "true",
    ),
    (
        "let a: (Logic, integer) = ('1', 2);",
        "a == if c { ('1', 2) } else { ('0', 2) }",
        "true",
    ),
    (
        "let a: (Logic, integer) = ('1', 2);",
        "a == ('1', 2)",
        "true",
    ),
    (
        "let a: Logic = '1'; let b: Logic = '0';",
        "a == if c { '1' } else { b }",
        "true",
    ),
    (
        "let a: [Logic; 4] = \"0110\";",
        "a.contains(if c { '1' } else { '0' })",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "same(a, if c { '1' } else { '0' })",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "eq2(a, if c { '1' } else { '0' })",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "eq2(if c { '1' } else { '0' }, a)",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "(if c { '1' } else { '0' }) == if c { '1' } else { '0' }",
        "true",
    ),
    (
        "let a: String = \"01\";",
        "(if c { \"01\" } else { \"10\" }) == a",
        "true",
    ),
    (
        "let a: Logic = '1'; let b: Logic = '0';",
        "a == if d { b } else { if c { '1' } else { '0' } }",
        "true",
    ),
    (
        "let a: Logic = '1'; let b: Logic = '0';",
        "a == if c { if c { '1' } else { '0' } } else { b }",
        "true",
    ),
    (
        "let a: [Logic; 4] = \"0110\";",
        "a.position(if c { '1' } else { '0' })",
        "Some(1)",
    ),
    (
        "let a: (Logic, unsigned<4>) = ('1', 2);",
        "a == (if c { '1' } else { '0' }, 2)",
        "true",
    ),
    (
        "let a: [Logic; 2] = \"01\";",
        "a == ['0', if c { '1' } else { '0' }]",
        "true",
    ),
    (
        "let a: Box<Logic> = { .v = '1' };",
        "a.is(if c { '1' } else { '0' })",
        "true",
    ),
    (
        "let a: [[Logic; 2]; 2] = [\"01\", \"10\"];",
        "a == [if c { \"01\" } else { \"10\" }, \"10\"]",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "pick(if c { '1' } else { '0' }, a)",
        "'1'",
    ),
    (
        "let a: unsigned<4> = 1;",
        "{ a, a } == if c { \"00010001\" } else { \"00000000\" }",
        "true",
    ),
    (
        "let a: Logic = '1';",
        "a == '1' and a == if c { '1' } else { '0' }",
        "true",
    ),
    (
        "let a: Logic = '1'; let r: Logic = a and if c { '0' } else { '1' };",
        "r",
        "'0'",
    ),
    (
        "let a: Vec<Logic>; a.push('1');",
        "a[0] == if c { '1' } else { '0' }",
        "true",
    ),
];

/// Where there is no such type, that is an error.
const REFUSED: &[(&str, &str)] = &[
    ("let a: integer = 1;", "a == if c { '1' } else { '0' }"),
    ("let a: Step = Step::B;", "a == if c { '1' } else { '0' }"),
    ("let a: Bit = '1';", "a == if c { 'X' } else { '0' }"),
    ("let a: Logic = '1';", "a == if c { \"1\" } else { \"0\" }"),
];

const DECLARATIONS: &str = "use std::logic::*; use std::bits::*; use std::fixed::*;
enum Step { A, B }
struct Box<T> { pub v: T }
impl<T: Eq> Box<T> { pub fn is(x: T) -> Bool { return self.v == x; } }
fn pick<T>(x: T, y: T) -> T { return x; }
fn same(x: Logic, y: Logic) -> Bool { return x == y; }
fn eq2<T>(x: T, y: T) -> Bool where T: Eq { return x == y; }
";

const HARDWARE: &str = r#"module hw; use std::logic::*; use std::bits::*;
const HIGH: Bool = true;
const ONE: Logic = '1';
const SAME: Bool = ONE == if HIGH { '1' } else { '0' };
const MIX: Logic = ONE and if HIGH { '0' } else { '1' };
fn level<T: Eq>(x: T, y: T, z: T, c: Bool) -> Bool { return x == if c { y } else { z }; }
fn known(x: Logic, c: Bool) -> Bool { return x == if c { '1' } else { '0' }; }
entity Gate { a: Logic in, c: Bool in, v: unsigned<2> in, s: integer in,
  eq: Bool out, conj: Logic out, sel: Bool out, vec: Bool out, clk: Logic in, q: Logic out, w: Bool out }
impl Gate {
  eq = a == if c { '1' } else { '0' };
  conj = a and if c { '1' } else { '0' };
  sel = a == match s { 0 => '0', 1 => '1', _ => 'X' };
  vec = v == if c { "01" } else { "10" };
  w = known(a, c);
  let r: Logic = '0';
  if clk.rising() { if a == if c { '1' } else { '0' } { r = '1'; } else { r = '0'; } }
  q = r;
}
#[test] entity T {}
impl T {
  let a: Logic = '1'; let c: Bool = true; let v: unsigned<2> = 1; let s: integer = 1; let clk: Logic = '0';
  let eq: Bool; let conj: Logic; let sel: Bool; let vec: Bool; let q: Logic; let w: Bool;
  let g: Gate = { .a = a, .c = c, .v = v, .s = s, .eq = eq, .conj = conj, .sel = sel, .vec = vec, .clk = clk, .q = q, .w = w };
  process {
    print!("{} {} {}", SAME, MIX, level(a, '1', '0', c));
    await 1ns; clk = '1'; await 1ns; print!("{} {} {} {} {} {}", eq, conj, sel, vec, q, w);
    a = '0'; v = 2; clk = '0'; await 1ns; clk = '1'; await 1ns; print!("{} {} {} {} {} {}", eq, conj, sel, vec, q, w);
    c = false; s = 0; clk = '0'; await 1ns; clk = '1'; await 1ns; print!("{} {} {} {} {} {}", eq, conj, sel, vec, q, w);
  } }
"#;

fn test(number: usize, declarations: &str, value: &str) -> String {
    format!(
        "#[test] entity T{number} {{}} impl T{number} {{ process {{
            let c: Bool = true; let d: Bool = false; let n: integer = 1; {declarations}
            print!(\"T{number}={{}}\", {value}); }} }}\n"
    )
}

/// What the program prints with these options, or the compiler's messages.
fn run(name: &str, source: &str, options: &[&str]) -> Result<String, String> {
    let file = |end: &str| -> PathBuf {
        std::env::temp_dir().join(format!("siox_operand_{name}_{}{end}", std::process::id()))
    };
    std::fs::write(file(".siox"), source).unwrap();
    let compiled = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg(file(".siox"))
        .args(["--test", "-o"])
        .arg(file(""))
        .args(options)
        .output()
        .unwrap();
    std::fs::remove_file(file(".siox")).unwrap();
    if !compiled.status.success() {
        return Err(String::from_utf8([compiled.stdout, compiled.stderr].concat()).unwrap());
    }
    let output = Command::new(file("")).output().unwrap();
    std::fs::remove_file(file("")).unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    Ok(text)
}

#[test]
fn a_chosen_literal_has_the_type_of_the_other_operand() {
    let mut source = format!("module operands; {DECLARATIONS}");
    for (number, (declarations, value, _)) in VALUES.iter().enumerate() {
        source.push_str(&test(number, declarations, value));
    }
    for options in [&[][..], &["-g"]] {
        let printed = run("values", &source, options).unwrap();
        for (number, (declarations, value, expected)) in VALUES.iter().enumerate() {
            let line = format!("T{number}={expected}");
            let found = printed.lines().any(|printed| printed == line);
            assert!(found, "{declarations} {value}: {line} is not in\n{printed}");
        }
    }
}

#[test]
fn it_is_so_in_hardware_constants_and_generic_functions() {
    for options in [&[][..], &["-g"]] {
        let printed = run("hardware", HARDWARE, options).unwrap();
        for line in [
            "true '0' true",
            "true '1' true true '1' true",
            "false '0' false false '0' false",
            "true '0' true true '1' true",
        ] {
            assert!(printed.lines().any(|printed| printed == line), "{printed}");
        }
    }
}

#[test]
fn a_chosen_literal_without_a_fitting_type_is_refused() {
    for (number, (declarations, value)) in REFUSED.iter().enumerate() {
        let source = format!(
            "module operands; {DECLARATIONS}{}",
            test(number, declarations, value)
        );
        let messages = run("refused", &source, &[]).unwrap_err();
        assert!(messages.contains("E-P003"), "{value}: {messages}");
    }
}
