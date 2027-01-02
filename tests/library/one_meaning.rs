//! One expression has one value wherever it is computed: when the design is
//! built (a constant, a signal's initial value, a constant function), in a test
//! process and in hardware (continuous, clocked, in a function). The rows are
//! what a generator that crossed types, operators and places found to differ.
#![cfg(feature = "cli")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

const PRELUDE: &str = "module m;
use std::bits::*; use std::fixed::*; use std::float::*; use std::logic::*;
#[derive(Eq)] struct Num(integer);
#[derive(Eq)] struct Byt(unsigned<8>);
#[inline(never)] fn number(v: unsigned<8>) -> integer { return integer(v); }
fn low(x: unsigned<8>) -> unsigned<4> { return x[3..0]; }
fn tripled(n: unsigned) -> unsigned {
    let sum: unsigned<n::length> = 0; for k in 0..3 { sum = sum + n; } return sum;
}
";

/// The operands, the expression, its type, the format it prints with, and what
/// that gives.
type Row = (
    &'static [(&'static str, &'static str, &'static str)],
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Rows whose value the constant evaluator has too. There the expression is a
/// function's, whose parameters no check knows the values of.
const FOLDED: &[Row] = &[
    // A number past the kernel's word goes on by its sign, a literal too.
    (
        &[("n", "integer", "-300")],
        "unsigned<65>(n)",
        "unsigned<65>",
        "{}",
        "36893488147419102932",
    ),
    (
        &[("k", "unsigned<65>", "0")],
        "unsigned<65>(-300) + k",
        "unsigned<65>",
        "{}",
        "36893488147419102932",
    ),
    (
        &[("k", "unsigned<65>", "0")],
        "unsigned<65>(0xFFFF_FFFF_FFFF_FFFF) + k",
        "unsigned<65>",
        "{}",
        "18446744073709551615",
    ),
    (
        &[("k", "unsigned<66>", "0")],
        "unsigned<66>(36893488147419103231) + k",
        "unsigned<66>",
        "{}",
        "36893488147419103231",
    ),
    (
        &[("a", "signed<13>", "-900"), ("n", "integer", "-300")],
        "a / (-n)",
        "signed<13>",
        "{}",
        "-3",
    ),
    // A written conversion of a number and of another vector.
    (
        &[("n", "integer", "200")],
        "unsigned<8>(n)",
        "unsigned<8>",
        "{}",
        "200",
    ),
    (
        &[("n", "integer", "-300")],
        "signed<13>(-n)",
        "signed<13>",
        "{}",
        "300",
    ),
    (
        &[("a", "signed<8>", "-128")],
        "unsigned<65>(a)",
        "unsigned<65>",
        "{}",
        "128",
    ),
    (
        &[("a", "signed<8>", "-128")],
        "signed<65>(a)",
        "signed<65>",
        "{}",
        "-128",
    ),
    // The numbers are compared: no `unsigned` is below a negative `integer`.
    (
        &[("a", "unsigned<8>", "0"), ("n", "integer", "-5")],
        "a < n",
        "Bool",
        "{}",
        "false",
    ),
    (
        &[("a", "unsigned<8>", "0")],
        "a < -5",
        "Bool",
        "{}",
        "false",
    ),
    (
        &[("a", "unsigned<8>", "251")],
        "a == -5",
        "Bool",
        "{}",
        "false",
    ),
    (
        &[("a", "signed<8>", "-56")],
        "a == 200",
        "Bool",
        "{}",
        "false",
    ),
    (
        &[("a", "signed<8>", "-56")],
        "a == 0xC8",
        "Bool",
        "{}",
        "true",
    ),
    // A negative `signed` that a function returns keeps its sign.
    (
        &[("a", "signed<8>", "0"), ("n", "integer", "5")],
        "a - n",
        "signed<8>",
        "{}",
        "-5",
    ),
    (
        &[("a", "signed<65>", "0"), ("n", "integer", "5")],
        "a - n",
        "signed<65>",
        "{}",
        "-5",
    ),
    // An `unsigned` beside a `signed` is a number of the `signed` they meet in.
    (
        &[("a", "unsigned<8>", "0"), ("b", "signed<8>", "-1")],
        "a + b",
        "signed<9>",
        "{}",
        "-1",
    ),
    (
        &[("a", "unsigned<8>", "200"), ("b", "signed<8>", "100")],
        "a + b",
        "signed<9>",
        "{}",
        "-212",
    ),
    // A negative `integer` beside a vector past the kernel's word.
    (
        &[("a", "signed<65>", "-5"), ("n", "integer", "-5")],
        "a + n",
        "signed<65>",
        "{}",
        "-10",
    ),
    (
        &[("a", "signed<200>", "7"), ("n", "integer", "-5")],
        "a * n",
        "signed<200>",
        "{}",
        "-35",
    ),
    (
        &[("a", "unsigned<65>", "5"), ("n", "integer", "-5")],
        "a + n",
        "unsigned<65>",
        "{}",
        "0",
    ),
    (
        &[("a", "signed<65>", "35"), ("n", "integer", "-5")],
        "a / n",
        "signed<65>",
        "{}",
        "-7",
    ),
    // The number may be on the left.
    (
        &[("a", "signed<8>", "2"), ("n", "integer", "-7")],
        "n / a",
        "signed<8>",
        "{}",
        "-3",
    ),
    (
        &[("a", "signed<8>", "2"), ("n", "integer", "-7")],
        "n % a",
        "signed<8>",
        "{}",
        "-1",
    ),
    (
        &[("a", "unsigned<65>", "5"), ("n", "integer", "-5")],
        "n - a",
        "unsigned<65>",
        "{}",
        "36893488147419103222",
    ),
    // What is divided and what divides count in full, as numeric_std's.
    (
        &[("a", "unsigned<8>", "200"), ("n", "integer", "300")],
        "a / n",
        "unsigned<8>",
        "{}",
        "0",
    ),
    (
        &[("a", "unsigned<8>", "200"), ("n", "integer", "256")],
        "a % n",
        "unsigned<8>",
        "{}",
        "200",
    ),
    (
        &[("a", "signed<8>", "-128"), ("n", "integer", "300")],
        "a % n",
        "signed<8>",
        "{}",
        "-128",
    ),
    (
        &[("a", "unsigned<8>", "200"), ("n", "integer", "300")],
        "n / a",
        "unsigned<8>",
        "{}",
        "1",
    ),
    (
        &[("a", "signed<8>", "-128"), ("n", "integer", "300")],
        "n / a",
        "signed<8>",
        "{}",
        "-2",
    ),
    (
        &[("a", "signed<8>", "-128")],
        "a / 200",
        "signed<8>",
        "{}",
        "0",
    ),
    (
        &[("a", "signed<8>", "-56")],
        "200 / a",
        "signed<8>",
        "{}",
        "-3",
    ),
    // The bits of a literal are the vector's beside it.
    (
        &[("a", "signed<8>", "0")],
        "a < x\"FB\"",
        "Bool",
        "{}",
        "false",
    ),
    (
        &[("a", "signed<8>", "-5")],
        "x\"FB\" == a",
        "Bool",
        "{}",
        "true",
    ),
    // std's own functions run on a constant.
    (
        &[("a", "unsigned<8>", "200")],
        "a.count_zeros()",
        "integer",
        "{}",
        "5",
    ),
    (
        &[("a", "unsigned<8>", "200")],
        "a.reverse_bits()",
        "unsigned<8>",
        "{}",
        "19",
    ),
    (
        &[("a", "signed<8>", "-5")],
        "a.reverse_bits()",
        "signed<8>",
        "{}",
        "-33",
    ),
    (
        &[("a", "unsigned<65>", "4")],
        "a.trailing_zeros() + a.leading_zeros()",
        "integer",
        "{}",
        "64",
    ),
    (
        &[("a", "unsigned<8>", "200")],
        "a.reverse_bits().count_ones()",
        "integer",
        "{}",
        "3",
    ),
    (
        &[("a", "unsigned<8>", "200")],
        "a.pow(3)",
        "unsigned<8>",
        "{}",
        "0",
    ),
    (
        &[("a", "unsigned<8>", "200"), ("b", "unsigned<8>", "13")],
        "a xor b",
        "unsigned<8>",
        "{}",
        "197",
    ),
    (
        &[("a", "signed<8>", "-5"), ("n", "integer", "5")],
        "a nand n",
        "signed<8>",
        "{}",
        "-2",
    ),
    (
        &[("a", "signed<65>", "-5"), ("n", "integer", "-5")],
        "a xor n",
        "signed<65>",
        "{}",
        "0",
    ),
    // A negative count shifts everything out.
    (
        &[("a", "unsigned<8>", "200"), ("n", "integer", "-1")],
        "a >> n",
        "unsigned<8>",
        "{}",
        "0",
    ),
    (
        &[("a", "signed<8>", "-5"), ("n", "integer", "-1")],
        "a >> n",
        "signed<8>",
        "{}",
        "-1",
    ),
    (
        &[
            ("a", "integer", "-9223372036854775807 - 1"),
            ("n", "integer", "-1"),
        ],
        "a % n",
        "integer",
        "{}",
        "0",
    ),
];

/// Rows that a constant is not computed for: read where they are used.
const RUN: &[Row] = &[
    // A slice of an argument that is worked out.
    (
        &[("a", "unsigned<8>", "83"), ("b", "unsigned<8>", "3")],
        "low(if a < b { a } else { not b })",
        "unsigned<4>",
        "{}",
        "12",
    ),
    (
        &[
            ("a", "unsigned<8>", "\"000000X1\""),
            ("b", "unsigned<8>", "3"),
        ],
        "low(if b == b { a } else { not b })",
        "unsigned<4>",
        "{:?}",
        "00X1",
    ),
    // One element is the scalar itself; more count its number.
    (
        &[("l", "Logic", "'X'")],
        "unsigned<1>(l)",
        "unsigned<1>",
        "{:?}",
        "X",
    ),
    (
        &[("l", "Logic", "'X'")],
        "unsigned<8>(l)",
        "unsigned<8>",
        "{}",
        "3",
    ),
    // Shifted out entirely, by a constant count too.
    (
        &[("a", "signed<8>", "\"1111X000\"")],
        "a >> -1",
        "signed<8>",
        "{}",
        "-1",
    ),
    (
        &[("a", "signed<8>", "\"1111X000\"")],
        "a.checked_shr(-1)",
        "Option<signed<8>>",
        "{:?}",
        "None",
    ),
    // A step that checks its operands, inside an operator made of others.
    (
        &[("a", "signed<8>", "7"), ("b", "signed<8>", "99")],
        "b xor (b / a)",
        "signed<8>",
        "{}",
        "109",
    ),
    (
        &[("a", "unsigned<65>", "7"), ("b", "unsigned<65>", "99")],
        "(b % a) nand b",
        "unsigned<65>",
        "{}",
        "36893488147419103230",
    ),
    (
        &[("a", "unsigned<8>", "127"), ("b", "unsigned<16>", "65236")],
        "unsigned<16>(a.count_ones()) xor b",
        "unsigned<16>",
        "{}",
        "65235",
    ),
    (
        &[
            ("a", "unsigned<65>", "44"),
            ("b", "unsigned<8>", "255"),
            ("c", "unsigned<65>", "0"),
        ],
        "(a - b.count_ones()) xnor c",
        "unsigned<65>",
        "{}",
        "36893488147419103195",
    ),
    // A number kept in the bits of its range.
    (
        &[("a", "integer<0..15>", "15")],
        "unsigned<65>(a)",
        "unsigned<65>",
        "{}",
        "15",
    ),
    (
        &[("a", "integer<-8..7>", "-3")],
        "unsigned<65>(a)",
        "unsigned<65>",
        "{}",
        "36893488147419103229",
    ),
    // Beside an unknown element a comparison is false, whatever is called.
    (
        &[
            ("a", "unsigned<8>", "3"),
            (
                "s",
                "signed<65>",
                "\"XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX\"",
            ),
        ],
        "s <= a.count_ones()",
        "Bool",
        "{}",
        "false",
    ),
    (
        &[("a", "unsigned<8>", "\"X0000001\"")],
        "a <= tripled(a)",
        "Bool",
        "{}",
        "false",
    ),
    // A number is worked out as a number under every operator.
    (
        &[
            ("a", "unsigned<8>", "128"),
            ("s", "signed<13>", "-4096"),
            ("n", "integer", "13"),
        ],
        "a - integer(s) / (n + n)",
        "unsigned<8>",
        "{}",
        "29",
    ),
    (
        &[("a", "unsigned<8>", "1"), ("n", "integer", "150")],
        "a << (n + n)",
        "unsigned<8>",
        "{}",
        "0",
    ),
    // What divides is worked out as the number it is, not in the vector.
    (
        &[("a", "unsigned<8>", "200"), ("n", "integer", "296")],
        "a / (n + 4)",
        "unsigned<8>",
        "{}",
        "0",
    ),
    (
        &[("a", "unsigned<8>", "7"), ("n", "integer", "296")],
        "(n + 4) / a",
        "unsigned<8>",
        "{}",
        "42",
    ),
    // Vectors past the kernel's word, as fixed-point numbers.
    (
        &[("a", "unsigned<64>", "0xFFFF_FFFF_FFFF_FFFF")],
        "sfixed<70, 3>(a)",
        "sfixed<70, 3>",
        "{}",
        "18446744073709552000",
    ),
    (
        &[("a", "unsigned<65>", "18446744073709551616")],
        "ufixed<8, 0>(a)",
        "ufixed<8, 0>",
        "{}",
        "255",
    ),
    (
        &[("a", "signed<65>", "-5")],
        "sfixed<70, 2>(a)",
        "sfixed<70, 2>",
        "{}",
        "-5",
    ),
    // `{:x}` has the number, not the bits its range takes.
    (
        &[("a", "integer<-3..4>", "-3")],
        "a",
        "integer<-3..4>",
        "{:x}",
        "fffffffffffffffd",
    ),
    (
        &[("a", "integer<-3..4>", "-3")],
        "unsigned<8>(a)",
        "unsigned<8>",
        "{}",
        "253",
    ),
    // So does what a number of a range is converted to.
    (
        &[("a", "integer<0..15>", "15")],
        "float<32, 23>(a)",
        "float<32, 23>",
        "{:?}",
        "01000001011100000000000000000000",
    ),
    (
        &[("a", "integer<0..15>", "15")],
        "Num(a) == Num(15)",
        "Bool",
        "{}",
        "true",
    ),
    (
        &[("a", "integer<-3..4>", "-3")],
        "Byt(a) == Byt(253)",
        "Bool",
        "{}",
        "true",
    ),
    // A shifted number keeps its sign in a comparison: a format saturates.
    (
        &[("n", "integer", "-1")],
        "ufixed<8, 0>(n)",
        "ufixed<8, 0>",
        "{:?}",
        "00000000",
    ),
    (
        &[("n", "integer", "-1"), ("k", "integer", "1")],
        "(n << k) < 5",
        "Bool",
        "{}",
        "true",
    ),
    (
        &[("n", "integer", "4")],
        "integer<0..15>(n)",
        "integer<0..15>",
        "{}",
        "4",
    ),
    (
        &[("a", "unsigned<8>", "4")],
        "integer<-3..4>(a) + 200",
        "integer",
        "{}",
        "204",
    ),
    // A format wider than an `integer` holds what one does.
    (
        &[("a", "float<32, 23>", "float<32, 23>(1.5)")],
        "sfixed<70, 3>(a)",
        "sfixed<70, 3>",
        "{}",
        "1.5",
    ),
    (
        &[("a", "float<32, 23>", "float<32, 23>(-1.5)")],
        "sfixed<64, 3>(a)",
        "sfixed<64, 3>",
        "{}",
        "-1.5",
    ),
    // A called function reads the metavalues it is given.
    (
        &[("a", "unsigned<8>", "\"1X0Z01HL\"")],
        "number(a)",
        "integer",
        "{}",
        "0",
    ),
    (
        &[
            ("a", "ufixed<8, 3>", "\"11001000\""),
            ("b", "ufixed<8, 3>", "\"1X0Z01HL\""),
        ],
        "a / b",
        "ufixed<8, 3>",
        "{:?}",
        "00000000",
    ),
    (
        &[("a", "signed<8>", "\"X1111111\"")],
        "sfixed<8, 4>(a)",
        "sfixed<8, 4>",
        "{:?}",
        "00000000",
    ),
    // A comparison with a metavalue is the same in std's body, inlined or not.
    (
        &[
            ("a", "unsigned<8>", "\"1X0Z01HL\""),
            ("b", "unsigned<8>", "0"),
        ],
        "a.checked_mul(b)",
        "Option<unsigned<8>>",
        "{}",
        "None",
    ),
    (
        &[("a", "unsigned<8>", "5")],
        "\"11111011\" xor a",
        "unsigned<8>",
        "{}",
        "254",
    ),
];

/// Where a row is computed.
#[derive(Clone, Copy, Debug)]
enum Place {
    Constant,
    ConstantFunction,
    Initial,
    Process,
    Continuous,
    Clocked,
    Function,
}

/// The source of row `at` in `place`: what prints it is the test `T<at>`.
fn written(at: usize, row: &Row, place: Place) -> String {
    let (operands, expression, ty, format, _) = row;
    let each = |separator: &str, one: &dyn Fn(&str, &str, &str) -> String| {
        let parts: Vec<_> = (operands.iter())
            .map(|(name, ty, value)| one(name, ty, value))
            .collect();
        parts.join(separator)
    };
    let constants = each(" ", &|name, ty, value| {
        format!("const K{at}{name}: {ty} = {value};")
    });
    let signals = each(" ", &|name, ty, value| {
        format!("let {name}: {ty} = {value};")
    });
    let inputs = each(", ", &|name, ty, _| format!("{name}: {ty}"));
    let ports = each(", ", &|name, ty, _| format!("{name}: {ty} in"));
    let names = each(", ", &|name, _, _| name.to_string());
    let ends = each(", ", &|name, _, _| format!(".{name} = {name}"));
    let known = each(", ", &|name, _, _| format!("K{at}{name}"));
    let function = format!("fn f{at}({inputs}) -> {ty} {{ return {expression}; }}");
    let test = |signals: &str, value: &str| {
        format!(
            "#[test] entity T{at} {{}} impl T{at} {{ {signals}
             process {{ await 1ns; ck = '1'; await 1ns; print!(\"{format}\", {value}); }} }}"
        )
    };
    let clock = "let ck: Bit = '0';";
    let hardware = |body: &str| {
        format!(
            "entity E{at} {{ {ports}, ck: Bit in, y: {ty} out }} impl E{at} {{ {body} }} {}",
            test(
                &format!(
                    "{signals} {clock} let y: {ty}; let e: E{at} = {{ {ends}, .ck = ck, .y = y }};"
                ),
                "y"
            )
        )
    };
    match place {
        Place::Constant => format!(
            "{constants} {function} const R{at}: {ty} = f{at}({known}); {}",
            test(clock, &format!("R{at}"))
        ),
        Place::ConstantFunction => format!(
            "{constants} {function} entity E{at} {{ y: {ty} out }}
             impl E{at} {{ y = f{at}({known}); }} {}",
            test(
                &format!("{clock} let y: {ty}; let e: E{at} = {{ .y = y }};"),
                "y"
            )
        ),
        Place::Initial => format!(
            "{constants} {function} entity E{at} {{ y: {ty} out }}
             impl E{at} {{ let c: {ty} = f{at}({known}); y = c; }} {}",
            test(
                &format!("{clock} let y: {ty}; let e: E{at} = {{ .y = y }};"),
                "y"
            )
        ),
        Place::Process => test(&format!("{signals} {clock}"), expression),
        Place::Continuous => hardware(&format!("y = {expression};")),
        Place::Clocked => hardware(&format!(
            "let q: {ty}; process {{ if ck.rising() {{ q = {expression}; }} }} y = q;"
        )),
        Place::Function => format!("{function} {}", hardware(&format!("y = f{at}({names});"))),
    }
}

/// Check that each of `rows` prints what it says in `place`.
fn agrees(rows: &[Row], place: Place, debug: bool) {
    let name = format!("siox_one_meaning_{place:?}_{debug}_{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let rows_written: String = (rows.iter().enumerate())
        .map(|(at, row)| written(at, row, place))
        .collect();
    let source = format!("{PRELUDE}{rows_written}");
    let request = CompileRequest::new(
        SourceInput::memory(dir.join("m.siox"), source),
        Emit::TestExecutable,
    )
    .with_output(dir.join("m"))
    .with_debug(debug);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    assert!(
        compilation.succeeded(),
        "{place:?}: {}{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = Command::new(dir.join("m")).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let printed: Vec<&str> = (text.lines().skip(2))
        .filter(|line| !line.is_empty() && !line.starts_with("test "))
        .collect();
    let wrong: Vec<_> = (rows.iter().zip(&printed))
        .filter(|(row, printed)| row.4 != **printed)
        .map(|(row, printed)| format!("{:?} |- {} = {}, not {printed}", row.0, row.1, row.4))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success() && printed.len() == rows.len() && wrong.is_empty(),
        "{place:?}, debug {debug}: {wrong:#?}\n{text}"
    );
}

#[test]
fn a_process_and_hardware_agree() {
    let rows: Vec<Row> = FOLDED.iter().chain(RUN).copied().collect();
    for place in [
        Place::Process,
        Place::Continuous,
        Place::Clocked,
        Place::Function,
        Place::ConstantFunction,
    ] {
        agrees(&rows, place, false);
    }
}

#[test]
fn a_debug_build_agrees() {
    let rows: Vec<Row> = FOLDED.iter().chain(RUN).copied().collect();
    agrees(&rows, Place::Process, true);
    agrees(&rows, Place::Function, true);
}

#[test]
fn what_the_build_computes_agrees() {
    agrees(FOLDED, Place::Constant, false);
    agrees(FOLDED, Place::Initial, false);
}

/// What the test in `source` prints, or the errors it has.
fn result(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_one_meaning_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let request = CompileRequest::new(
        SourceInput::memory(dir.join("m.siox"), format!("{PRELUDE}{source}")),
        Emit::TestExecutable,
    )
    .with_output(dir.join("m"));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    let text = match compilation.succeeded() {
        true => {
            let output = Command::new(dir.join("m")).output().unwrap();
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        false => compilation.render_diagnostics(),
    };
    let _ = std::fs::remove_dir_all(&dir);
    text
}

/// A start value that is not computed is an error, never 0.
#[test]
fn no_start_value_is_zero_in_silence() {
    for (ty, value) in [
        ("Option<unsigned<8>>", "K.checked_neg()"),
        ("integer", "O.unwrap()"),
        ("integer", "O.unwrap_or_default()"),
    ] {
        let source = format!(
            "const K: unsigned<8> = 200; const O: Option<integer> = Option::None;
             entity E {{ y: {ty} out }} impl E {{ let c: {ty} = {value}; y = c; }}
             #[test] entity T {{}}
             impl T {{ let y: {ty}; let e: E = {{ .y = y }}; process {{ await 1ns; print!(\"{{}}\", y); }} }}"
        );
        let text = result("start", &source);
        assert!(text.contains("E-P021"), "{value}: {text}");
    }
}

/// Constants that hold a metavalue, or a variant with a payload.
#[test]
fn constants_read_as_variables_do() {
    let text = result(
        "constants",
        "enum Shape { Dot, Circle(integer) }
         const S: Shape = Shape::Circle(7);
         const R: integer = match S { Shape::Dot => 0, Shape::Circle(r) => r + 1 };
         const X: unsigned<8> = \"1X0Z01HL\"; const W: unsigned<8> = \"HHLL0000\";
         const F: sfixed<8, 4> = \"0X101000\";
         #[test] entity T {}
         impl T {
             let x: unsigned<8> = X; let w: unsigned<8> = W; let f: sfixed<8, 4> = F;
             process {
                 await 1ns;
                 print!(\"{} {}\", R, integer(X));
                 print!(\"{} {:#b} {} {}\", X, X, W, F);
                 print!(\"{} {:#b} {} {}\", x, x, w, f);
             }
         }",
    );
    let row = "1X0Z01HL 0b1X0Z01HL 192 0";
    assert!(text.contains(&format!("8 0\n{row}\n{row}\n")), "{text}");
}

/// A number that divides, or is divided by, an `unsigned` is a `natural`, as in
/// numeric_std: a negative one is an error, and stops the test it is computed in.
#[test]
fn a_negative_number_beside_an_unsigned_does_not_divide() {
    for expression in ["U / N", "U % N", "N / U", "N % U", "U / -5", "-5 % u"] {
        let source = format!(
            "const U: unsigned<8> = 200; const N: integer = -5;
             #[test] entity T {{}}
             impl T {{ process {{ let u: unsigned<8> = 200; print!(\"{{}}\", {expression}); }} }}"
        );
        let text = result("negative_constant", &source);
        assert!(
            text.contains("E-P003") && text.contains("`-5` is negative"),
            "{expression}: {text}"
        );
    }
    let text = result(
        "negative_folded",
        "fn f(u: unsigned<8>, n: integer) -> unsigned<8> { return u / n; }
         const R: unsigned<8> = f(200, -5);
         #[test] entity T {}
         impl T { process { print!(\"{}\", R); } }",
    );
    assert!(text.contains("`-5` is negative"), "{text}");
    // What is never chosen never divides.
    let text = result(
        "negative_unselected",
        "const N: integer = -5; const U: unsigned<8> = 7;
         const R: unsigned<8> = if N > 0 { U / N } else { 3 };
         #[test] entity T {}
         impl T { process { let u: unsigned<8> = 7; print!(\"{} {}\", R, if N > 0 { u / N } else { 4 }); } }",
    );
    assert!(text.contains("3 4"), "{text}");
    for expression in ["u / n", "u % n", "n / u", "n % u", "u / (n + 1)"] {
        let source = format!(
            "entity E {{ u: unsigned<8> in, n: integer in, y: unsigned<8> out }}
             impl E {{ y = {expression}; }}
             #[test] entity T {{}}
             impl T {{ process {{
                 let u: unsigned<8> = 200; let n: integer = -5; print!(\"{{}}\", {expression});
             }} }}
             #[test] entity H {{}}
             impl H {{
                 let u: unsigned<8> = 200; let n: integer = 1; let y: unsigned<8>;
                 let e: E = {{ .u = u, .n = n, .y = y }};
                 process {{ await 1ns; n = -5; await 1ns; }}
             }}"
        );
        let text = result("negative", &source);
        assert!(text.contains("2 failed"), "{expression}: {text}");
        assert!(text.contains("is negative"), "{expression}: {text}");
    }
}

/// Constants are worked out as numbers before a vector is compared with them.
#[test]
fn a_computed_constant_is_compared_as_a_number() {
    let text = result(
        "compared",
        "const B: unsigned<8> = 0; const K: integer = 13; const M: integer = 1099511627776;
         const C: Bool = B == K % M;
         #[test] entity T {}
         impl T { process {
             let b: unsigned<8> = 13; print!(\"{} {} {} {}\", C, b == K % M, K % M == b, b < K % M);
         } }",
    );
    assert!(text.contains("false true true false"), "{text}");
}

/// A choice between constants is one, also of more than 64 bits.
#[test]
fn a_long_start_value_may_be_chosen() {
    let text = result(
        "chosen_start",
        "const A: unsigned<65> = 4; const B: unsigned<65> = 36893488147419103231;
         entity E { y: unsigned<65> out }
         impl E { let c: unsigned<65> = if A > B { A } else { B }; y = c; }
         #[test] entity T {}
         impl T {
             let y: unsigned<65>; let e: E = { .y = y };
             process { await 1ns; print!(\"{}\", y); }
         }",
    );
    assert!(text.contains("36893488147419103231"), "{text}");
}

/// A number that leaves 64 bits stops the test, however long the vector is that
/// it is used beside.
#[test]
fn a_product_past_an_integer_stops_beside_any_vector() {
    for width in [8, 65, 200] {
        for expression in ["b >> (n * n)", "b * (n * n)", "b + n * n"] {
            let source = format!(
                "#[test] entity T {{}}
                 impl T {{ process {{
                     let b: signed<{width}> = 1; let n: integer = 1099511627776;
                     let r: signed<{width}> = {expression}; print!(\"{{}}\", r);
                 }} }}"
            );
            let text = result("product", &source);
            assert!(
                text.contains("does not fit in 64 bits"),
                "{width} {expression}: {text}"
            );
        }
    }
    let text = result(
        "product_folded",
        "fn f(b: unsigned<8>, n: integer) -> unsigned<8> { return b + n * n; }
         const R: unsigned<8> = f(1, 1099511627776);
         #[test] entity T {}
         impl T { process { print!(\"{}\", R); } }",
    );
    assert!(text.contains("error["), "{text}");
}

/// A constant number that the vector beside it has not is an error wherever
/// the two meet, also where both are constants.
#[test]
fn a_constant_number_fits_the_vector_beside_it() {
    for item in [
        "const R: unsigned<8> = 300 + K;",
        "entity E { y: unsigned<8> out } impl E { let c: unsigned<8> = 300 + K; y = c; }",
        "fn f(k: unsigned<8>) -> unsigned<8> { return 300 + k; }",
    ] {
        let text = result(
            "constant_fits",
            &format!("const K: unsigned<8> = 5; {item} #[test] entity T {{}} impl T {{}}"),
        );
        assert!(text.contains("`300` does not fit"), "{item}: {text}");
    }
}

/// What the rules refuse is an error of the type checker, not of the backend.
#[test]
fn what_has_no_meaning_is_a_type_error() {
    for (declared, value) in [
        ("let a: Word<4>; let b: Word<4>;", "a xor b"),
        ("let a: ufixed<8, 4>; let b: ufixed<8, 4>;", "a xor b"),
        ("let a: [Bit; 8];", "Num(a)"),
        ("let a: [Logic; 8];", "Bit(a)"),
    ] {
        let source = format!(
            "#[vector] struct Word([Logic]);
             #[test] entity T {{}}
             impl T {{ process {{ {declared} print!(\"{{:?}}\", {value}); }} }}"
        );
        let text = result("refused", &source);
        assert!(text.contains("E-P003"), "{value}: {text}");
    }
}
