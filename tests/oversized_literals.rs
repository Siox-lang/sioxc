//! A decimal literal past `integer` (signed 64-bit) is one error at the
//! literal when nothing gives it a wider type, and exact when something does.
//! A radix literal is a bit pattern its type reads: 64 bits are an `integer`
//! (`0xFFFF_FFFF_FFFF_FFFF` is -1), more are an error.

use std::process::Command;

fn compile(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_oversized_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text, dir.join("t.bin"))
}

/// Every `~`-marked literal in `source`, and nothing else, is an error there.
fn rejects(name: &str, source: &str) {
    let mut clean = String::new();
    let mut expected = Vec::new();
    for (line, text) in source.lines().enumerate() {
        let mut rest = text;
        let mut column = 1;
        while let Some((before, after)) = rest.split_once('~') {
            column += before.chars().count();
            expected.push(format!("{name}.siox:{}:{column}\n", line + 1));
            clean.push_str(before);
            rest = after;
        }
        clean.push_str(rest);
        clean.push('\n');
    }
    let (ok, text, _) = compile(name, &clean);
    assert!(!ok, "{text}");
    for place in &expected {
        assert_eq!(text.matches(place.as_str()).count(), 1, "{place}{text}");
    }
    assert_eq!(
        text.matches("does not fit `").count(),
        expected.len(),
        "{text}"
    );
    assert_eq!(text.matches("error").count(), expected.len() + 1, "{text}");
}

#[test]
fn a_literal_nothing_types_is_an_error() {
    rejects("untyped", UNTYPED);
}

const UNTYPED: &str = r#"module untyped;

const C: integer = ~9223372036854775808;
const H: integer = ~0x1_0000_0000_0000_0000;
const N: natural = ~18446744073709551616;

struct Rec { pub i: integer, pub n: natural }

fn id<T>(x: T) -> T { return x; }
fn whole(x: integer) -> integer { return x; }
fn back() -> integer { return ~9223372036854775808; }

entity Child { i: integer in, q: integer out }
impl Child { q = i; }

entity Hardware { a: unsigned<8> in, q: integer out, b: Bool out }
impl Hardware {
    let c: Child = { .i = ~9223372036854775808 };
    q = ~18446744073709551615;
    b = ~18446744073709551615 > 0;
}

#[test]
entity T {}
impl T {
    main: process {
        print!("{}", ~18446744073709551615);
        print!("{}", ~9223372036854775808);
        print!("{}", -~9223372036854775809);
        print!("{}", ~18446744073709551616 + 1);
        print!("{}", 1 + ~18446744073709551615);
        print!("{}", ~680564733841876926926749214863536422912);
        print!("{}", ~0x1_FFFF_FFFF_FFFF_FFFF);
        print!("{}", ~0b1_00000000_00000000_00000000_00000000_00000000_00000000_00000000_00000000);
        if ~18446744073709551615 > 0 { print!("yes"); }
        let i: integer = ~18446744073709551615;
        let small: integer<0..10> = ~18446744073709551615;
        i = ~18446744073709551615;
        i = if small == 0 { ~18446744073709551615 } else { 1 };
        if i == ~18446744073709551615 { print!("minus one"); }
        i = whole(~9223372036854775808);
        i = id(~9223372036854775808);
        i = integer(~9223372036854775808);
        let n: natural = ~18446744073709551616;
        n = ~0x1_0000_0000_0000_0000;
        n = natural(~18446744073709551615);
        let r: real = 1.0;
        r = r * ~18446744073709551616;
        let rec: Rec = { .i = ~9223372036854775808, .n = ~18446744073709551616 };
        let cells: [integer; 2] = [~9223372036854775808, 1];
        let grow: Vec<integer> = [~9223372036854775808];
        grow.push(~9223372036854775808);
        let pair: (integer, unsigned<64>) = (~9223372036854775808, 9223372036854775808);
        i = cells[~18446744073709551615];
        for k in 0..~18446744073709551615 { print!("{}", k); }
        match i {
            ~18446744073709551615 => print!("a"),
            _ => print!("b"),
        }
        let some: Option<integer> = Some(~9223372036854775808);
        finish();
    }
}
"#;

#[test]
fn the_error_names_a_type_that_fits() {
    let (ok, text, _) = compile("help", HELP);
    assert!(!ok, "{text}");
    for expected in [
        "error[E-P003]: `9223372036854775808` does not fit `integer`",
        "such as `natural` or `unsigned<64>`",
        "`18446744073709551616` does not fit `natural`",
        "such as `unsigned<65>`",
        "`-9223372036854775809` does not fit `integer`",
        "such as `signed<65>`",
        "`0x1_0000_0000_0000_0000_0000_0000_0000_0000` does not fit `integer`",
        "such as `unsigned<129>`",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
}

const HELP: &str = r#"module help;
#[test]
entity T {}
impl T {
    main: process {
        print!("{} {}", 9223372036854775808, -9223372036854775809);
        print!("{}", 0x1_0000_0000_0000_0000_0000_0000_0000_0000);
        let n: natural = 18446744073709551616;
        finish();
    }
}
"#;

#[cfg(feature = "llvm")]
fn passes(name: &str, source: &str) -> String {
    let (ok, text, binary) = compile(name, source);
    assert!(ok, "{text}");
    let run = Command::new(binary).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(run.status.success(), "{text}");
    text
}

/// Owner ruling, 2026-12-24.
#[cfg(feature = "llvm")]
#[test]
fn a_radix_literal_is_a_bit_pattern_its_type_reads() {
    let text = passes("radix", RADIX);
    for printed in [
        "hex -1\n",
        "bin -1\n",
        "zeros -1\n",
        "sum 0\n",
        "neg -9223372036854775808\n",
    ] {
        assert!(text.contains(printed), "{printed}{text}");
    }
}

const RADIX: &str = r#"module radix;

const MINUS: integer = 0xFFFF_FFFF_FFFF_FFFF;
const MOST: natural = 0xFFFF_FFFF_FFFF_FFFF;

entity Hardware { n: natural in, i: integer out, b: Bool out, most: Bool out, hex: Bool out }
impl Hardware {
    most = n == 18446744073709551615;
    hex = 0xFFFF_FFFF_FFFF_FFFF == n;
    i = 0xFFFF_FFFF_FFFF_FFFF;
    b = 0xFFFF_FFFF_FFFF_FFFF > 0;
}

#[test]
entity T {}
impl T {
    let top: natural = 0xFFFF_FFFF_FFFF_FFFF;
    let dut: Hardware = { .n = top };
    main: process {
        await 1ns;
        assert!(dut.most and dut.hex, "hardware beside a natural");
        assert!(dut.i == -1 and not dut.b, "hardware");
        let i: integer = 0xFFFF_FFFF_FFFF_FFFF;
        assert!(i == -1 and i == MINUS, "initializer");
        i = 0x8000_0000_0000_0000;
        assert!(i == -9223372036854775808, "least");
        if 0xFFFF_FFFF_FFFF_FFFF > 0 { assert!(false, "-1 is not positive"); }
        let n: natural = 0xFFFF_FFFF_FFFF_FFFF;
        assert!(n == MOST and n == 0xFFFF_FFFF_FFFF_FFFF, "natural");
        assert!(18446744073709551615 == n and n > 9223372036854775808, "decimal natural");
        assert!(n - 18446744073709551614 == 1, "natural difference");
        assert!(unsigned<64>(n) == 18446744073709551615, "natural value");
        let sum: unsigned<65> = 0xFFFF_FFFF_FFFF_FFFF + 1;
        assert!(sum == 18446744073709551616, "a wider target keeps the value");
        print!("hex {}\n", 0xFFFF_FFFF_FFFF_FFFF);
        print!("bin {}\n", 0b11111111_11111111_11111111_11111111_11111111_11111111_11111111_11111111);
        print!("zeros {}\n", 0x0000_FFFF_FFFF_FFFF_FFFF);
        print!("sum {}\n", 0xFFFF_FFFF_FFFF_FFFF + 1);
        print!("neg {}\n", -0x8000_0000_0000_0000);
        finish();
    }
}
"#;

#[cfg(feature = "llvm")]
#[test]
fn a_literal_with_a_wider_type_keeps_its_value() {
    passes("typed", TYPED);
}

const TYPED: &str = r#"module typed;

const SUM: unsigned<65> = 0xFFFF_FFFF_FFFF_FFFF + 1;
const TABLE: [unsigned<64>; 2] = [0xFFFF_FFFF_FFFF_FFFF, 1];
const MOST: natural = 18446744073709551615;
const LEAST: integer = -9223372036854775808;

struct Rec { pub w: unsigned<64>, pub n: natural }
struct Boxed<T> { pub value: T }

enum Far { High = 18446744073709551615, Low = 0 }
enum Below { Least = -9223372036854775808, Zero = 0 }

fn id<T>(x: T) -> T { return x; }
fn first<T>(a: T, b: T) -> T { return a; }
fn same(x: unsigned<64>) -> unsigned<64> { return x; }
fn full() -> unsigned<64> { return 0xFFFF_FFFF_FFFF_FFFF; }

entity Child<W: integer> { i: unsigned<W> in, q: unsigned<W> out }
impl<W: integer> Child<W> { q = i; }

entity Hardware {
    a: unsigned<64> in,
    sum: unsigned<65> out, less: unsigned<65> out, times: unsigned<65> out,
    pick: unsigned<65> out, through: unsigned<64> out, called: unsigned<64> out,
    equal: Bool out, matched: unsigned<8> out, least: integer out, wide: unsigned<128> out,
}
impl Hardware {
    let c: Child<64> = { .i = 0xFFFF_FFFF_FFFF_FFFF, .q = through };
    sum = 0xFFFF_FFFF_FFFF_FFFF + 1;
    less = 0x1_0000_0000_0000_0000 - 1;
    times = 0x8000_0000_0000_0000 * 2;
    pick = if a == 0xFFFF_FFFF_FFFF_FFFF { 0xFFFF_FFFF_FFFF_FFFF + 1 } else { 18446744073709551617 };
    called = same(0xFFFF_FFFF_FFFF_FFFF);
    equal = a == 0xFFFF_FFFF_FFFF_FFFF;
    matched = match a { 0xFFFF_FFFF_FFFF_FFFF => 1, 0x8000_0000_0000_0000..0x8000_0000_0000_0009 => 2, _ => 3 };
    least = -9223372036854775808;
    wide = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
}

#[test]
entity T {}
impl T {
    let a: unsigned<64> = 0xFFFF_FFFF_FFFF_FFFF;
    let dut: Hardware = { .a = a };
    main: process {
        await 1ns;
        assert!(dut.sum == 18446744073709551616, "sum");
        assert!(dut.less == 0xFFFF_FFFF_FFFF_FFFF, "difference");
        assert!(dut.times == 18446744073709551616, "product");
        assert!(dut.pick == 18446744073709551616, "first arm");
        assert!(dut.through == a, "port connection");
        assert!(dut.called == a, "hardware argument");
        assert!(dut.equal, "hardware comparison");
        assert!(dut.matched == 1, "hardware pattern");
        assert!(dut.least < 0 and dut.least + 1 == -9223372036854775807, "hardware least");
        assert!(dut.wide + 1 == 0, "128 ones");
        a = 0x8000_0000_0000_0005;
        await 1ns;
        assert!(dut.pick == 18446744073709551617, "second arm");
        assert!(dut.matched == 2, "hardware range pattern");
        a = 0xFFFF_FFFF_FFFF_FFFF;
        // `a` drives the design: a signal, which has the value after a wait.
        await 1ns;

        let w: unsigned<64> = 0xFFFF_FFFF_FFFF_FFFF;
        assert!(w + 1 == 0 and w == a, "initializer");
        let sum: unsigned<65> = 0xFFFF_FFFF_FFFF_FFFF + 1;
        assert!(sum == SUM and sum == 18446744073709551616, "exact sum");
        sum = if w == 0xFFFF_FFFF_FFFF_FFFF { 0xFFFF_FFFF_FFFF_FFFF } else { 0 };
        assert!(sum + 1 == 18446744073709551616, "assignment through arms");
        let big: unsigned<128> = 170141183460469231731687303715884105728;
        assert!(big >> 127 == 1, "128 bits");
        let low: signed<65> = -18446744073709551616;
        assert!(low + 1 == -18446744073709551615, "negative past integer");
        assert!(same(0xFFFF_FFFF_FFFF_FFFF) == w and full() == w, "argument and return");
        assert!(first(w, 0xFFFF_FFFF_FFFF_FFFF) == w, "generic beside a typed argument");
        assert!(first(0xFFFF_FFFF_FFFF_FFFF, w) == w, "generic before a typed argument");
        assert!(id(-9223372036854775808) == LEAST, "generic least");
        assert!(unsigned<64>(0xFFFF_FFFF_FFFF_FFFF) == w, "conversion");
        assert!((0xFFFF_FFFF_FFFF_FFFF and w) == w, "bits beside a typed operand");
        assert!((0xFFFF_FFFF_FFFF_FFFF - w) == 0, "literal on the left");
        let rec: Rec = { .w = 0xFFFF_FFFF_FFFF_FFFF, .n = 18446744073709551615 };
        assert!(rec.w == w and rec.n == MOST, "fields");
        let boxed: Boxed<unsigned<64>> = { .value = 0xFFFF_FFFF_FFFF_FFFF };
        assert!(boxed.value == w, "generic field");
        let some: Option<unsigned<64>> = Some(0xFFFF_FFFF_FFFF_FFFF);
        assert!(some.unwrap() == w, "payload");
        let cells: [unsigned<64>; 2] = [0xFFFF_FFFF_FFFF_FFFF, 1];
        assert!(cells[0] == w and cells == TABLE, "elements");
        let grow: Vec<unsigned<64>> = [0xFFFF_FFFF_FFFF_FFFF];
        grow.push(0xFFFF_FFFF_FFFF_FFFF);
        assert!(grow[0] == w and grow[1] == w, "growable elements");
        let pair: (unsigned<64>, integer) = (0xFFFF_FFFF_FFFF_FFFF, 1);
        assert!(pair == (0xFFFF_FFFF_FFFF_FFFF, 1), "tuple");
        let n: natural = 18446744073709551615;
        assert!(n == MOST, "natural");
        let i: integer = -9223372036854775808;
        assert!(i == LEAST and i < 0 and -9223372036854775808 < 0, "least integer");
        assert!(-0x8000_0000_0000_0000 == i, "least integer in hex");
        let seen: integer = match w { 0xFFFF_FFFF_FFFF_FFFF => 1, _ => 0 };
        assert!(seen == 1, "pattern");
        let far: Far = Far::High;
        let below: Below = Below::Least;
        assert!(far == Far::High and below == Below::Least, "discriminants");
        let bits: unsigned<64> = x"FFFFFFFFFFFFFFFF";
        assert!(bits == w, "bit string");
        let t: time = 5ns;
        assert!(t == 5000ps, "suffix");
        let r: real = 18446744073709551616;
        assert!(r == 18446744073709551616.0, "real");
        print!("{} {}", if w == 0 { 0xFFFF_FFFF_FFFF_FFFF } else { w }, w + 0xFFFF_FFFF_FFFF_FFFF);
        finish();
    }
}
"#;

/// Where an operand is missing the parser puts a number with no digits: the
/// missing operand is the error, and that number is none.
#[test]
fn a_missing_operand_is_not_a_literal_that_does_not_fit() {
    let source = "module gap;\nmacro broken($x: expr) { $x + }\nfn f() -> integer { return broken!(1); }\nfn g() -> integer { return 1 + ; }\n";
    let (ok, text, _) = compile("gap", source);
    assert!(!ok, "{text}");
    assert!(!text.contains("does not fit"), "{text}");
}
