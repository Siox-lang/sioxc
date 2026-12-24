//! Bitwise expressions on vectors, whose metavalue companions are built for
//! every element at once.
//!
//! Each element of the operands is one of the 81 pairs of `std_logic` values.
//! The answer element by element comes from IEEE 1164's rules written out
//! here, not from the compiler: a whole expression becomes one truth table,
//! whatever operators std or a user spells it with, and a wrong table would
//! agree with itself at every width and in both engines. Arithmetic is
//! all-or-nothing on an unknown anywhere in its operands, including one far
//! from the low word, and treats `'L'`/`'H'` as definite.

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> String {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_wide_planes_{name}_{}", std::process::id()));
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
    String::from_utf8_lossy(&output.stdout).replace('\'', "")
}

/// The value printed after `|tag `.
#[cfg(feature = "llvm")]
fn field<'a>(report: &'a str, tag: &str) -> &'a str {
    let start = report
        .find(&format!("|{tag} "))
        .unwrap_or_else(|| panic!("no |{tag} in {report}"))
        + tag.len()
        + 2;
    let rest = &report[start..];
    let end = rest.find(['|', '\n']).unwrap_or(rest.len());
    rest[..end].trim_end()
}

/// IEEE 1164's level of a value: `'L'` and `'H'` are weak 0 and 1.
#[cfg(feature = "llvm")]
fn level(value: char) -> Option<bool> {
    match value {
        '0' | 'L' => Some(false),
        '1' | 'H' => Some(true),
        _ => None,
    }
}

/// `'U'` wins over the other unknowns, which all give `'X'`.
#[cfg(feature = "llvm")]
fn unknown(values: &[char]) -> char {
    if values.contains(&'U') {
        'U'
    } else {
        'X'
    }
}

#[cfg(feature = "llvm")]
fn bit(value: bool) -> char {
    if value {
        '1'
    } else {
        '0'
    }
}

#[cfg(feature = "llvm")]
fn not(a: char) -> char {
    level(a).map_or(unknown(&[a]), |a| bit(!a))
}

#[cfg(feature = "llvm")]
fn and(a: char, b: char) -> char {
    match (level(a), level(b)) {
        (Some(false), _) | (_, Some(false)) => '0',
        (Some(true), Some(true)) => '1',
        _ => unknown(&[a, b]),
    }
}

#[cfg(feature = "llvm")]
fn or(a: char, b: char) -> char {
    not(and(not(a), not(b)))
}

#[cfg(feature = "llvm")]
fn xor(a: char, b: char) -> char {
    match (level(a), level(b)) {
        (Some(a), Some(b)) => bit(a != b),
        _ => unknown(&[a, b]),
    }
}

/// An expression over `a`, `b`, `c` and the constants `MASK` and `REST`, its
/// complement, and what it gives for one element of each.
#[cfg(feature = "llvm")]
type Shape = (&'static str, fn(char, char, char, char) -> char);

#[cfg(feature = "llvm")]
const SHAPES: &[Shape] = &[
    ("a and b", |a, b, _, _| and(a, b)),
    ("a or b", |a, b, _, _| or(a, b)),
    ("a xor b", |a, b, _, _| xor(a, b)),
    ("a nand b", |a, b, _, _| not(and(a, b))),
    ("a nor b", |a, b, _, _| not(or(a, b))),
    ("a xnor b", |a, b, _, _| not(xor(a, b))),
    ("not a", |a, _, _, _| not(a)),
    ("not (not a)", |a, _, _, _| not(not(a))),
    ("a and a", |a, _, _, _| and(a, a)),
    ("a xor a", |a, _, _, _| xor(a, a)),
    ("a or (not a)", |a, _, _, _| or(a, not(a))),
    // Spelled by a user, as an operator and as functions.
    ("a implies b", |a, b, _, _| or(not(a), b)),
    ("b implies a", |a, b, _, _| or(not(b), a)),
    ("same(a, b)", |a, b, _, _| {
        or(and(a, b), and(not(a), not(b)))
    }),
    ("(a and b) and (a or b) and (a xor b)", |a, b, _, _| {
        and(and(and(a, b), or(a, b)), xor(a, b))
    }),
    // Three inputs: a step is an input of the next.
    ("(a and b) or c", |a, b, c, _| or(and(a, b), c)),
    ("(a xor b) xor c", |a, b, c, _| xor(xor(a, b), c)),
    ("(a nand b) nand (b nand c)", |a, b, c, _| {
        not(and(not(and(a, b)), not(and(b, c))))
    }),
    ("majority(a, b, c)", |a, b, c, _| {
        or(or(and(a, b), and(a, c)), and(b, c))
    }),
    // A constant that is not the same in every element.
    ("a and MASK", |a, _, _, m| and(a, m)),
    ("a xor MASK", |a, _, _, m| xor(a, m)),
    ("(a and MASK) or (b and REST)", |a, b, _, m| {
        or(and(a, m), and(b, not(m)))
    }),
];

/// Every shape over `width` elements, in hardware and in a testbench.
#[cfg(feature = "llvm")]
fn check_shapes(width: usize) {
    const VALUES: &str = "UX01ZWLH-";
    let rotated = |k: usize| format!("{}{}", &VALUES[k % 9..], &VALUES[..k % 9]);
    let operand = |shift: &dyn Fn(usize) -> usize| {
        let all = (0..9).map(|k| rotated(shift(k))).collect::<String>();
        all[..width].to_string()
    };
    // Every pair of values between `a` and `b`, then `c` offset from `b`.
    let (a, b, c) = (operand(&|_| 0), operand(&|k| k), operand(&|k| 2 * k + 4));
    let mask = "0110".repeat(21)[..width].to_string();
    let (mut ports, mut drivers, mut prints) = (String::new(), String::new(), String::new());
    // `MASK` and its complement as number literals.
    let number = |set: char| {
        let bits = mask.chars().map(|bit| u128::from(bit == set));
        bits.fold(0u128, |number, bit| number << 1 | bit)
            .to_string()
    };
    for (index, (shape, _)) in SHAPES.iter().enumerate() {
        let shape = shape.replace("MASK", &number('1'));
        let shape = shape.replace("REST", &number('0'));
        ports.push_str(&format!(", y{index}: unsigned<{width}> out"));
        drivers.push_str(&format!("y{index} = {shape};\n"));
        prints.push_str(&format!("let t{index}: unsigned<{width}> = {shape};\n"));
        for (tag, value) in [("t", format!("t{index}")), ("h", format!("e.y{index}"))] {
            prints.push_str(&format!(
                "print!(\"|{tag}{index} \");\n\
                 for k in {}..0 {{ print!(\"{{}}\", {value}[k]); }}\n",
                width - 1
            ));
        }
    }
    prints.push_str("print!(\"|\");\n");
    let report = run(
        &format!("shapes_{width}"),
        &format!(
            r#"module g;
use std::bits::unsigned;
impl BinaryOperator<"implies", unsigned, unsigned> for unsigned {{
    attr precedence = 30;
    fn apply(rhs: unsigned) -> unsigned {{ return (not self) or rhs; }}
}}
fn same(a: unsigned<{width}>, b: unsigned<{width}>) -> unsigned<{width}> {{
    return (a and b) or ((not a) and (not b));
}}
fn majority(a: unsigned<{width}>, b: unsigned<{width}>, c: unsigned<{width}>) -> unsigned<{width}> {{
    let ab: unsigned<{width}> = a and b;
    return ab or (a and c) or (b and c);
}}
entity E {{ a: unsigned<{width}> in, b: unsigned<{width}> in, c: unsigned<{width}> in{ports} }}
impl E {{ {drivers} }}
#[test] entity T {{}}
impl T {{
    let a: unsigned<{width}> = "{a}"; let b: unsigned<{width}> = "{b}";
    let c: unsigned<{width}> = "{c}";
    let e: E = {{ .a = a, .b = b, .c = c }};
    check: process {{ await 1ns; {prints} }}
}}
"#
        ),
    );
    let columns = a.chars().zip(b.chars()).zip(c.chars()).zip(mask.chars());
    let columns = columns.collect::<Vec<_>>();
    for (index, (shape, expected)) in SHAPES.iter().enumerate() {
        let expected = columns
            .iter()
            .map(|(((a, b), c), mask)| expected(*a, *b, *c, *mask))
            .collect::<String>();
        for (engine, tag) in [("testbench", 't'), ("hardware", 'h')] {
            // Each element is printed on its own line.
            let tag = format!("|{tag}{index} ");
            let printed = report
                .split(&tag)
                .nth(1)
                .and_then(|rest| rest.split('|').next());
            assert_eq!(
                printed
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<String>(),
                expected,
                "{shape} over {width} elements in {engine}, of a = {a}, b = {b}, c = {c}"
            );
        }
    }
}

#[cfg(feature = "llvm")]
#[test]
fn every_bitwise_expression_follows_ieee_1164() {
    check_shapes(81);
    check_shapes(7);
}

#[cfg(feature = "llvm")]
#[test]
fn wide_arithmetic_is_unknown_only_for_unknowns() {
    let zeros = "0".repeat(36);
    let report = run(
        "arith",
        &format!(
            r#"module g;
use std::bits::unsigned;
entity E {{ a: unsigned<40> in, w: unsigned<40> in, x: unsigned<40> out, y: unsigned<40> out }}
impl E {{ x = a + 1; y = w + 1; }}
#[test] entity T {{}}
impl T {{
    let a: unsigned<40> = "00X{zeros}1"; let w: unsigned<40> = "{zeros}H01L";
    let e: E = {{ .a = a, .w = w }};
    check: process {{
        let x: unsigned<40> = a + 1; let y: unsigned<40> = w + 1;
        await 1ns;
        let hx: unsigned<40> = e.x; let hy: unsigned<40> = e.y;
        print!("|x {{}} {{}}|y {{}} {{}}|", x[39], hx[39], y, hy);
    }}
}}
"#
        ),
    );
    // numeric_std: an 'X' anywhere makes the sum all 'X'; 'H'/'L' are 1/0.
    assert_eq!(field(&report, "x"), "X X", "{report}");
    assert_eq!(field(&report, "y"), "11 11", "{report}");
}
