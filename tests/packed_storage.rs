//! A value's stored code is the compiler's own (`docs/proposals/packed-storage.md`).
//! What a design can see stays what its source declares: the number an explicit
//! conversion gives, the symbol that prints, and the numbers C code exchanges.
//!
//! The expected numbers are read from the enum's declaration, not from the
//! compiled design: a wrong code mapped back by the same wrong table would agree
//! with itself.

#[cfg(feature = "llvm")]
use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

/// A user's logic type whose tables are unlike std's: `'Z'` dominates
/// `and`, `'X'` dominates `or`, and `not` swaps `'X'` and `'Z'`.
#[cfg(feature = "llvm")]
const OWN_LOGIC: &str = r#"enum Q { 'X' = 7, '0' = 3, '1' = 10, 'Z' = 12 }
impl LogicEncoding for Q {
    fn to_bool() -> Bool { return self == '1'; }
    fn is_binary() -> Bool { return self == '0' or self == '1'; }
    fn is_high_impedance() -> Bool { return self == 'Z'; }
    fn to_x01() -> Q { if self == 'Z' { return 'X'; } return self; }
}
impl And<Q, Q> for Q {
    fn and(rhs: Q) -> Q {
        if self == 'Z' or rhs == 'Z' { return 'Z'; }
        if self == 'X' or rhs == 'X' { return 'X'; }
        if self == '1' and rhs == '1' { return '1'; }
        return '0';
    }
}
impl Or<Q, Q> for Q {
    fn or(rhs: Q) -> Q {
        if self == 'X' or rhs == 'X' { return 'X'; }
        if self == '1' or rhs == '1' { return '1'; }
        if self == 'Z' or rhs == 'Z' { return 'Z'; }
        return '0';
    }
}
impl Not<Q> for Q {
    fn not() -> Q {
        if self == '0' { return '1'; }
        if self == '1' { return '0'; }
        if self == 'X' { return 'Z'; }
        return 'X';
    }
}
"#;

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

/// `"1X0Z"` spells the elements of the vector it is stored into, wherever it is
/// written. Hardware read each as std's logic enum, so a vector of any other
/// type lost its unknowns. `one` starts from a vector without unknowns.
#[cfg(feature = "llvm")]
#[test]
fn a_literal_spells_its_vectors_own_elements() {
    let design = |imports: &str, element: &str| {
        format!(
            r#"module literals;
{imports}
use std::logic::{{Bit, ClockLike}};
#[vector] struct Word([{element}]);
struct Pair {{ pub v: Word<4>, pub n: integer }}
fn pick(c: Bool, v: Word<4>) -> Word<4> {{ return if c {{ v }} else {{ "ZZ01" }}; }}
entity E {{
    clk: Bit in, c: Bool in, i: integer in, a: Word<4> in,
    whole: Word<4> out, branch: Word<4> out, call: Word<4> out, argument: Word<4> out,
    arm: Word<4> out, field: Pair out, start: Word<4> out, part: Word<4> out, one: Word<4> out,
    any: Word<4> out
}}
impl E {{
    let init: Word<4> = "Z0X1";
    whole = "1Z0X";
    branch = if c {{ a }} else {{ "XZ10" }};
    call = pick(c, a);
    argument = pick(not c, "Z10X");
    arm = match i {{ 2 => "X1Z0", _ => "0000" }};
    field = {{ .v = "1X0Z", .n = 1 }};
    start = init;
    if clk.rising() {{
        part = "1111"; part[2..1] = "Z0";
        one = "1111"; one[0] = 'Z';
        any = "1111"; any[i] = 'X';
    }}
}}
#[test] entity T {{}}
impl T {{
    let clk: Bit = '0'; let c: Bool = false; let i: integer = 2; let a: Word<4> = "1111";
    let whole: Word<4>; let branch: Word<4>; let call: Word<4>; let argument: Word<4>;
    let arm: Word<4>; let field: Pair; let start: Word<4>; let part: Word<4>; let one: Word<4>;
    let any: Word<4>;
    let dut: E = {{
        .clk = clk, .c = c, .i = i, .a = a, .whole = whole, .branch = branch, .call = call,
        .argument = argument, .arm = arm, .field = field, .start = start, .part = part,
        .one = one, .any = any
    }};
    run: process {{
        await 1ns; clk = '1'; await 1ns;
        print!("| {{}} {{}} {{}} {{}} {{}}", whole, branch, call, argument, arm);
        print!("| {{}} {{}} {{}} {{}} {{}}", field.v, start, part, one, any);
        let w: Word<4> = "X0Z1"; let v: Word<4> = if c {{ w }} else {{ "Z1X0" }};
        w[3..2] = "0X"; w[0] = 'Z';
        print!("| {{}} {{}}", w, v);
    }}
}}
"#
        )
    };
    let users = r#"use core::ops::LogicEncoding;
enum Level { 'X' = 7, '0' = 3, '1' = 10, 'Z' = 12 }
impl LogicEncoding for Level {
    fn to_bool() -> Bool { return self == '1'; }
    fn is_binary() -> Bool { return self == '0' or self == '1'; }
    fn is_high_impedance() -> Bool { return self == 'Z'; }
    fn to_x01() -> Level { if self == 'Z' { return 'X'; } return self; }
}"#;
    for (name, imports, element) in [
        ("literals_std", "use std::logic::Logic;", "Logic"),
        ("literals_user", users, "Level"),
    ] {
        assert_eq!(
            run(name, &design(imports, element)),
            [
                "1Z0X XZ10 ZZ01 Z10X X1Z0",
                "1X0Z Z0X1 1Z01 111Z 1X11",
                "0XZZ Z1X0",
            ],
            "{element}"
        );
    }
}

/// A vector's operators are its elements' own: `and`, `or` and `not` of a
/// vector of a user's logic type give, per element, what that type's impls
/// give, in hardware as in a testbench. Hardware once took std's tables for
/// every vector, so `'X' and '0'` was `'0'` here too, and `not 'X'` was
/// `'X'`. The tables are unlike std's on purpose: `'Z'` dominates `and`,
/// `'X'` dominates `or`, and `not` swaps `'X'` and `'Z'`.
#[cfg(feature = "llvm")]
#[test]
fn a_vector_of_a_users_logic_type_uses_its_tables() {
    let lines = run(
        "own_tables",
        r#"module own_tables;
use core::ops::LogicEncoding;
enum Q { 'X' = 7, '0' = 3, '1' = 10, 'Z' = 12 }
impl LogicEncoding for Q {
    fn to_bool() -> Bool { return self == '1'; }
    fn is_binary() -> Bool { return self == '0' or self == '1'; }
    fn is_high_impedance() -> Bool { return self == 'Z'; }
    fn to_x01() -> Q { if self == 'Z' { return 'X'; } return self; }
}
impl And<Q, Q> for Q {
    fn and(rhs: Q) -> Q {
        if self == 'Z' or rhs == 'Z' { return 'Z'; }
        if self == 'X' or rhs == 'X' { return 'X'; }
        if self == '1' and rhs == '1' { return '1'; }
        return '0';
    }
}
impl Or<Q, Q> for Q {
    fn or(rhs: Q) -> Q {
        if self == 'X' or rhs == 'X' { return 'X'; }
        if self == '1' or rhs == '1' { return '1'; }
        if self == 'Z' or rhs == 'Z' { return 'Z'; }
        return '0';
    }
}
impl Not<Q> for Q {
    fn not() -> Q {
        if self == '0' { return '1'; }
        if self == '1' { return '0'; }
        if self == 'X' { return 'Z'; }
        return 'X';
    }
}
#[vector]
struct Word([Q]);
entity E {
    a: Word<4> in, b: Word<4> in,
    y: Word<4> out, z: Word<4> out, n: Word<4> out, m: Word<4> out
}
impl E { y = a and b; z = a or b; n = not a; m = not (a and b); }
#[test] entity T {}
impl T {
    let a: Word<4> = "0X1Z"; let b: Word<4> = "0001";
    let y: Word<4>; let z: Word<4>; let n: Word<4>; let m: Word<4>;
    let dut: E = { .a = a, .b = b, .y = y, .z = z, .n = n, .m = m };
    run: process {
        for step in 0..1 {
            if step == 1 { a = "Z10X"; b = "1Z1Z"; }
            await 1ns;
            print!("| {} {} {} {}", y, z, n, m);
            let la: Word<4> = a; let lb: Word<4> = b;
            let ly: Word<4> = la and lb; let lz: Word<4> = la or lb;
            let ln: Word<4> = not la; let lm: Word<4> = not (la and lb);
            print!("| {} {} {} {}", ly, lz, ln, lm);
        }
    }
}
"#,
    );
    let first = "0X0Z 0X11 1Z0X 1Z1X";
    let second = "ZZ0Z 111X X01Z XX1X";
    assert_eq!(lines, [first, first, second, second]);
}

/// A testbench applies an operator on an array of a logic enum through the
/// table hardware applies, the one its enum's impl folds to: both give the
/// same, for a user's logic type too. Element by element, a testbench `not`
/// of an array of vectors failed to compile.
#[cfg(feature = "llvm")]
#[test]
fn an_operator_on_an_array_gives_the_same_in_either_engine() {
    let lines = run(
        "array_tables",
        &format!(
            r#"module array_tables;
use core::ops::LogicEncoding;
use std::bits::unsigned;
{own}entity E {{
    a: [Q; 4] in, b: [Q; 4] in, l: [Logic; 5] in, m: [Logic; 5] in,
    v: [unsigned<4>; 2] in, w: [unsigned<4>; 2] in,
    y: [Q; 4] out, n: [Q; 4] out, x: [Logic; 5] out, o: [Logic; 5] out,
    p: [unsigned<4>; 2] out, q: [unsigned<4>; 2] out
}}
impl E {{ y = a and b; n = not (a or b); x = l xnor m; o = (not l) and m; p = v xor w; q = not v; }}
#[test] entity T {{}}
impl T {{
    let a: [Q; 4] = ['0', 'X', '1', 'Z']; let b: [Q; 4] = ['1', '1', 'Z', '0'];
    let l: [Logic; 5] = ['0', 'X', '1', 'Z', 'W']; let m: [Logic; 5] = ['1', '1', 'U', 'H', '0'];
    let v: [unsigned<4>; 2] = ["01XZ", "LH-U"]; let w: [unsigned<4>; 2] = ["1100", "0X1Z"];
    let y: [Q; 4]; let n: [Q; 4]; let x: [Logic; 5]; let o: [Logic; 5];
    let p: [unsigned<4>; 2]; let q: [unsigned<4>; 2];
    let dut: E = {{ .a = a, .b = b, .l = l, .m = m, .v = v, .w = w,
                   .y = y, .n = n, .x = x, .o = o, .p = p, .q = q }};
    run: process {{
        await 1ns;
        print!("| {{}} {{}} {{}} {{}}", y, n, x, o);
        let ly: [Q; 4] = a and b; let ln: [Q; 4] = not (a or b);
        let lx: [Logic; 5] = l xnor m; let lo: [Logic; 5] = (not l) and m;
        print!("| {{}} {{}} {{}} {{}}", ly, ln, lx, lo);
        let lp: [unsigned<4>; 2] = v xor w; let lq: [unsigned<4>; 2] = not v;
        for i in 0..1 {{
            for j in 0..3 {{
                print!("| {{}} {{}} {{}} {{}}", p[i][j], lp[i][j], q[i][j], lq[i][j]);
            }}
        }}
    }}
}}
"#,
            own = OWN_LOGIC,
        ),
    );
    // `'Z'` dominates the user's `and`, `'X'` its `or`; `not` swaps them.
    let first = "0XZZ 0Z0X 0XUXX 1X0X0";
    assert_eq!(lines[..2], [first, first]);
    let vectors = [
        "'X' 'X' 'X' 'X'",
        "'X' 'X' 'X' 'X'",
        "'0' '0' '0' '0'",
        "'1' '1' '1' '1'",
        "'U' 'U' 'U' 'U'",
        "'X' 'X' 'X' 'X'",
        "'X' 'X' '0' '0'",
        "'0' '0' '1' '1'",
    ];
    assert_eq!(lines[2..], vectors);
}

/// A literal operand of an operator on an array of vectors is stored as the
/// array keeps it, each element's codes in its field, and the operator is
/// the element enum's table over all of them: the metavalues the literal
/// spells, `'X'` and `'Z'`, are kept, and a number has none. Element by
/// element, each was inlined on its own.
#[cfg(feature = "llvm")]
#[test]
fn a_literal_operand_of_an_array_of_vectors_keeps_its_codes() {
    let lines = run(
        "literal_operands",
        r#"module literal_operands;
use std::bits::unsigned;
entity E {
    m: [unsigned<4>; 2] in,
    p: [unsigned<4>; 2] out, q: [unsigned<4>; 2] out, r: [unsigned<4>; 2] out
}
impl E {
    p = m and ["1111", "1XZ0"];
    q = m xor [unsigned<4>(15), unsigned<4>(5)];
    r = [unsigned<4>(3), unsigned<4>(12)] or m;
}
#[test] entity T {}
impl T {
    let m: [unsigned<4>; 2] = ["01XZ", "UWLH"];
    let p: [unsigned<4>; 2]; let q: [unsigned<4>; 2]; let r: [unsigned<4>; 2];
    let dut: E = { .m = m, .p = p, .q = q, .r = r };
    run: process {
        await 1ns;
        let lq: [unsigned<4>; 2] = m xor [unsigned<4>(15), unsigned<4>(5)];
        let lr: [unsigned<4>; 2] = [unsigned<4>(3), unsigned<4>(12)] or m;
        for i in 0..1 {
            for j in 0..3 {
                print!("| {} {} {} {} {}", p[i][j], q[i][j], lq[i][j], r[i][j], lr[i][j]);
            }
        }
    }
}
"#,
    );
    // Each bit of each element, lowest first: `p`, then `q` and `r` in
    // hardware and in the testbench. "01XZ" and "1111" is "01XX", "UWLH" and
    // "1XZ0" is "UX00".
    let expected = [
        "'X' 'X' 'X' '1' '1'",
        "'X' 'X' 'X' '1' '1'",
        "'1' '0' '0' '1' '1'",
        "'0' '1' '1' '0' '0'",
        "'0' '0' '0' '1' '1'",
        "'0' '0' '0' '0' '0'",
        "'X' 'X' 'X' '1' '1'",
        "'U' 'U' 'U' '1' '1'",
    ];
    assert_eq!(lines, expected);
}

/// A clocked register reads, at its edge, what it computes from the values
/// before it. An operand of `or` that lowering bound to a signal of its own,
/// driven at the edge, was read a clock late: the SPI loopback of the corpus
/// shifted in a bit every second clock, and an `'X'` shifted in was gone the
/// clock after. The testbench does the same shift each clock to compare.
#[cfg(feature = "llvm")]
#[test]
fn a_clocked_register_reads_its_operands_at_its_edge() {
    let lines = run(
        "clocked_operands",
        r#"module clocked_operands;
use std::bits::unsigned;
entity R { clk: Bit in, m: unsigned<1> in, r: unsigned<8> out }
impl R {
    let a: unsigned<8> = 0;
    if clk.rising() { a = (a << 1) or unsigned<8>(m); }
    r = a;
}
#[test] entity T {}
impl T {
    let clk: Bit = '0';
    let m: unsigned<1>;
    let r: unsigned<8>;
    let d: R = { .clk = clk, .m = m, .r = r };
    clk = not clk after 5ns;
    check: process {
        let e: unsigned<8> = 0;
        for k in 0..5 {
            if k == 3 { m = "X"; } else { m = 1; }
            await 10ns;
            e = (e << 1) or unsigned<8>(m);
            print!("| {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{}",
                r[7], r[6], r[5], r[4], r[3], r[2], r[1], r[0],
                e[7], e[6], e[5], e[4], e[3], e[2], e[1], e[0]);
        }
    }
}
"#,
    );
    let expected = [
        "00000001", "00000011", "00000111", "0000111X", "000111X1", "00111X11",
    ];
    let expected = expected.map(|bits| bits.chars().map(|bit| format!("'{bit}'")).collect());
    let expected: Vec<String> = expected
        .iter()
        .map(|bits: &String| format!("{bits} {bits}"))
        .collect();
    assert_eq!(lines, expected);
}

/// A character the element has no variant for is an error where it is written.
/// `"1X10"` into a vector of `Bit` passed the checker, which knew only std's
/// nine symbols, and failed when the test ran.
#[cfg(feature = "llvm")]
#[test]
fn a_literal_with_another_types_symbol_is_refused() {
    let source = "module bits;\nuse std::logic::Bit;\n#[vector] struct Word([Bit]);\n\
                  entity E { y: Word<4> out }\nimpl E { y = \"1X10\"; }\n";
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("bits.siox", source), Emit::Metadata),
    );
    assert!(!compilation.succeeded());
    let report = compilation.render_diagnostics();
    assert!(report.contains("cannot assign"), "{report}");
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

/// A value takes the smallest field of 1, 2, 4, 8, ... bits that holds as many
/// values as its enum has; an array is its elements' fields side by side, in
/// whole 8-, 16-, 32- and 64-bit words; and a declared number comes back from
/// the stored index through one constant table of the enum's numbers.
#[cfg(feature = "llvm")]
#[test]
fn storage_follows_the_number_of_values() {
    let variants = |count: usize| {
        (0..count)
            .map(|index| format!("V{index}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let counts = [2, 3, 4, 5, 16, 17, 256, 257];
    let mut source = String::from("module counts;\nuse std::logic::Logic;\n");
    for count in counts {
        source.push_str(&format!("enum E{count} {{ {} }}\n", variants(count)));
    }
    source.push_str("enum Num { P = 1, Q = -5, R = 100 }\nentity M {\n");
    for count in counts {
        source.push_str(&format!("    s{count}: E{count} in,\n"));
    }
    let arrays = [
        ("E2", 8),
        ("E3", 8),
        ("E5", 8),
        ("E17", 8),
        ("Logic", 64),
        ("E3", 64),
    ];
    for (element, length) in arrays {
        source.push_str(&format!(
            "    a_{element}_{length}: [{element}; {length}] in,\n"
        ));
    }
    source.push_str(
        "    num: Num in,\n    number: integer out\n}\nimpl M {\n    number = integer(num);\n}\n",
    );

    let dir = std::env::temp_dir().join(format!("siox_counts_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("counts.siox"), source),
            Emit::Ir,
        )
        .with_output(dir.join("counts")),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let design = compilation.design.expect("digital IR");
    let width = |name: &str| {
        design
            .signals
            .iter()
            .find(|signal| signal.path == format!("M.{name}"))
            .unwrap_or_else(|| panic!("no signal {name}"))
            .width
    };
    for (count, field) in [
        (2, 1),
        (3, 2),
        (4, 2),
        (5, 4),
        (16, 4),
        (17, 8),
        (256, 8),
        (257, 16),
    ] {
        assert_eq!(
            width(&format!("s{count}")),
            field,
            "an enum of {count} values"
        );
    }
    // `Logic` has 9 values, so 4 bits; `E2` 1, `E3` 2, `E5` 4, `E17` 8.
    for (element, length, bits) in [
        ("E2", 8, 8),
        ("E3", 8, 16),
        ("E5", 8, 32),
        ("E17", 8, 64),
        ("Logic", 64, 256),
        ("E3", 64, 128),
    ] {
        assert_eq!(
            width(&format!("a_{element}_{length}")),
            bits,
            "[{element}; {length}]"
        );
    }
    // Three values: an index of 2 bits, not the numbers 1, -5 and 100.
    assert_eq!(width("num"), 2);

    let module = siox::llvm::emit_module_ir(&design).unwrap();
    // The state keeps whole words: a field of i8 to i256 for each signal, or,
    // with signals packed together (`bitpack`), one array of 64-bit words.
    let words = match module
        .lines()
        .find(|line| line.starts_with("%sx.state = type"))
    {
        Some(state) => ["i16", "i32", "i64", "i128", "i256"]
            .iter()
            .all(|word| state.contains(word)),
        None => module
            .lines()
            .any(|line| line.starts_with("@cur = internal global [") && line.contains(" x i64]")),
    };
    assert!(words, "{module}");
    // The numbers in the order of their codes, in one constant the process
    // reads by the index.
    use siox::ir::{ProcessNumber, ProcessValueKind};
    let numbers = [(-5i64) as u64, 1, 100];
    assert!(
        design.process_ir.values.iter().any(|value| matches!(
            &value.kind,
            ProcessValueKind::Number(ProcessNumber::Integer(words)) if words.as_slice() == numbers
        )),
        "{module}"
    );
}
