//! Programs computed both as a DUT output and as a testbench local, which
//! must agree:
//!
//! - `{ v[3..0], v[7..4] }` into a `[Bit; 8]` was rejected; it fills from
//!   `'left`, as VHDL's `&` does.
//! - `l and '0'` on a `Logic` was rejected: the char did not read through
//!   the other operand's enum, as it does in `l == '0'`.
//! - A `return` inside a `for` in a hardware function left the call
//!   unlowered.
//! - A loop whose iterations read the previous result over `v[k]` made LLVM
//!   lowering exponential (eight iterations took 7 GB).
//! - A ranged-integer DUT port printed directly failed to generate, and a
//!   negative `integer<-8..7>` copied into a local came out positive.
//! - A widening `resize` of a `signed` zero-extended (-3 into 16 bits read
//!   253); it is the family's conversion, as `signed<16>(s)` is.
//! - A method on a conversion (`unsigned<8>(x).reverse_bits()`) had no shape
//!   for `self`, and failed in both engines.
//! - An element of a computed vector lost its metavalue in hardware
//!   (`id(u)[2]` read `'0'` for an `'X'`), and failed to lower in the
//!   testbench (`(not u)[2]`).
//! - A conversion from `[Logic; N]` to another width (`unsigned<8>(a)` of a
//!   `[Logic; 4]`) did not lower in the testbench; it resizes the converted
//!   vector.
//! - A struct's own `Index` contract (`regs[2]`, `regs[1..3]`) did not lower
//!   in the testbench; it now selects the impl by the index's type, as
//!   hardware does. Spelled out (`regs.index(2)`) beside the `Range`
//!   overload, the checker rejected it and the testbench took the wrong one.
//! - `regs[1] = v` through `IndexAssign` did not lower in the testbench.
//! - A hardware call with a constant argument (`crc(0, 165)`, `f(0 - 3)`)
//!   bound the parameter as `integer`: a custom operator on it (`xor`,
//!   `nand`) found no impl and the call lowered to nothing.
//! - A `Logic` part of a concatenation (`{l, n}`) counted as its 4-bit
//!   discriminant: rejected in hardware, unlowerable in the testbench. And a
//!   hardware concatenation joined parts with the logic `or` table, so `'Z'`
//!   and `'W'` came out `'X'` and `'H'`/`'L'` came out `'1'`/`'0'`.
//! - `s >> k` of a `signed` by an `unsigned` count was logical in hardware
//!   (-21 >> 2 read 10): std had no impl for that count, and the hardware
//!   fallback is the raw shift.
//! - A hardware function whose `return` sat in a branch that otherwise falls
//!   through (`if a { if b { return x; } acc = acc + 1; }`) did not lower.
//! - A testbench call whose loop was left by a `return` kept that loop
//!   running: the next call's loop resumed where the last one stopped.
//! - An element of a call's aggregate result (`split3(x)[1]`, `mk(x).v[1]`)
//!   had no hardware form, and a hardware function returning an element
//!   read (`fn top(x: unsigned) -> Logic { return x[4]; }`) failed native
//!   generation.
//! - A runtime index into a call's aggregate result (`split3(x)[i]`) had no
//!   hardware form either, at entity level or inside a function.
//! - A slice of an element-wise array (`a[0..3]` of a `[Bit; 8]`) assigned
//!   whole had no hardware form, and as a testbench value (a `let`, a
//!   `print!` argument, a call argument) did not lower; inside a
//!   concatenation it already worked.
//! - An operand or receiver read through `'old` had no type: a method on it
//!   (`a::old.to_x01()`) did not lower, and `v xor v::old` on an `unsigned`
//!   dropped `v`'s metavalues.

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> String {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_both_engines_{name}_{}", std::process::id()));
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
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[cfg(feature = "llvm")]
#[test]
fn concatenation_loops_and_ranged_ports_agree() {
    let report = run(
        "agree",
        r#"module g;
use std::bits::unsigned;
use std::logic::{Bit, Logic};
fn first_set(v: [Bit; 8]) -> unsigned<8> { for k in 0..7 { if v[k] == '1' { return k; } } return 255; }
fn chain(v: [Bit; 8], i: unsigned<3>) -> unsigned<8> {
    let r: unsigned<8> = 255;
    for k in 0..7 { if v[k] == '1' { if r == 255 { r = k; } } if v[i] == '1' { r = r + 1; } }
    return r;
}
entity E {
    v: [Bit; 8] in, i: unsigned<3> in, l: Logic in, k: integer<0..15> in, n: integer<-8..7> in,
    c: [Bit; 8] out, d: [Bit; 4] out, a: Logic out, f: unsigned<8> out, h: unsigned<8> out,
    ko: integer<0..15> out, no: integer<-8..7> out,
}
impl E {
    c = { v[3..0], v[7..4] }; d = { v[0], '1', v[7], '0' }; a = l and '0';
    f = first_set(v); h = chain(v, i); ko = k; no = n;
}
#[test] entity T {}
impl T {
    let v: [Bit; 8] = "00010100"; let i: unsigned<3> = 3; let l: Logic = 'X';
    let k: integer<0..15> = 13; let n: integer<-8..7> = -5;
    let e: E = { .v = v, .i = i, .l = l, .k = k, .n = n };
    check: process {
        let c: [Bit; 8] = { v[3..0], v[7..4] }; let d: [Bit; 4] = { v[0], '1', v[7], '0' };
        let a: Logic = l and '0'; let f: unsigned<8> = first_set(v); let h: unsigned<8> = chain(v, i);
        let ko: integer<0..15> = k; let no: integer<-8..7> = n;
        await 1ns;
        print!("|TB {} {} {} {} {} {} {}\n", c, d, a, f, h, ko, no);
        print!("|HW {} {} {} {} {} {} {}\n", e.c, e.d, e.a, e.f, e.h, e.ko, e.no);
    }
}
"#,
    );
    // v = "00010100" is v[0]..v[7], so v[3] and v[5] are set.
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 10000010 0100 '0' 3 7 13 -5\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn signed_resize_and_methods_on_conversions() {
    let report = run(
        "resize",
        r#"module g;
use std::bits::{unsigned, signed};
entity E { s: signed<8> in, a: unsigned<8> in, w: signed<16> out, x: signed<70> out, r: unsigned<8> out, c: integer out, p: Bool out }
impl E {
    w = resize(s, 16); x = resize(s, 70); r = unsigned<8>(a + 1).reverse_bits();
    c = unsigned<8>(64).count_ones(); p = unsigned<8>(64).is_power_of_two();
}
#[test] entity T {}
impl T {
    let s: signed<8> = 0 - 3; let a: unsigned<8> = 200;
    let e: E = { .s = s, .a = a };
    check: process {
        let w: signed<16> = resize(s, 16); let x: signed<70> = resize(s, 70);
        let r: unsigned<8> = unsigned<8>(a + 1).reverse_bits();
        let c: integer = unsigned<8>(64).count_ones(); let p: Bool = unsigned<8>(64).is_power_of_two();
        await 1ns;
        print!("|TB {} {} {} {} {}\n", w, x, r, c, p);
        print!("|HW {} {} {} {} {}\n", e.w, e.x, e.r, e.c, e.p);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} -3 -3 147 1 true\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn elements_of_computed_vectors_keep_metavalues() {
    let report = run(
        "computed",
        r#"module g;
use std::bits::unsigned;
use std::logic::Logic;
fn id(u: unsigned<3>) -> unsigned<3> { return u; }
fn put(l: Logic) -> unsigned<1> { let r: unsigned<1> = 0; r[0] = l; return r; }
entity E { u: unsigned<3> in, l: Logic in, a: Logic out, b: Logic out, c: Logic out, d: Logic out, e: Logic out }
impl E { a = id(u)[2]; b = put(l)[0]; c = (not u)[2]; d = (u and u)[2]; e = id(u)[0]; }
#[test] entity T {}
impl T {
    let u: unsigned<3> = "X11"; let l: Logic = 'X';
    let dut: E = { .u = u, .l = l };
    check: process {
        let a: Logic = id(u)[2]; let b: Logic = put(l)[0]; let c: Logic = (not u)[2];
        let d: Logic = (u and u)[2]; let e: Logic = id(u)[0];
        await 1ns;
        print!("|TB {} {} {} {} {}\n", a, b, c, d, e);
        print!("|HW {} {} {} {} {}\n", dut.a, dut.b, dut.c, dut.d, dut.e);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 'X' 'X' 'X' 'X' '1'\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

/// An element of a function's result, read through the slice that cuts the
/// result to its declared width, at widths on both sides of one word.
#[cfg(feature = "llvm")]
#[test]
fn elements_of_function_results_keep_metavalues() {
    let report = run(
        "result_elements",
        r#"module g;
use std::bits::unsigned;
use std::logic::Logic;
fn narrow(u: unsigned<5>) -> unsigned<5> { return not u; }
fn wide(u: unsigned<70>) -> unsigned<70> { return not u; }
entity E { n: unsigned<5> in, w: unsigned<70> in, a: Logic out, b: Logic out, c: Logic out, d: Logic out, e: Logic out }
impl E { a = narrow(n)[4]; b = narrow(n)[3..1][1]; c = wide(w)[68]; d = wide(w)[69..60][3]; e = wide(w)[0]; }
#[test] entity T {}
impl T {
    let n: unsigned<5> = 0; let w: unsigned<70> = 0;
    let dut: E = { .n = n, .w = w };
    check: process {
        n[4] = 'X'; n[2] = 'U'; w[68] = 'Z'; w[63] = 'U'; w[0] = 'H';
        await 1ns;
        print!("|TB {} {} {} {} {}\n", narrow(n)[4], narrow(n)[3..1][1], wide(w)[68], wide(w)[69..60][3], wide(w)[0]);
        print!("|HW {} {} {} {} {}\n", dut.a, dut.b, dut.c, dut.d, dut.e);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 'X' 'U' 'X' 'U' '0'\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn logic_vector_conversions_change_width() {
    let report = run(
        "widths",
        r#"module g;
use std::bits::unsigned;
use std::logic::Logic;
entity E { a: [Logic; 4] in, w: unsigned<8> out, n: unsigned<2> out, x: Logic out }
impl E { w = unsigned<8>(a); n = unsigned<2>(a); x = unsigned<8>(a)[2]; }
#[test] entity T {}
impl T {
    let a: [Logic; 4] = "1X01";
    let e: E = { .a = a };
    check: process {
        let w: unsigned<8> = unsigned<8>(a); let n: unsigned<2> = unsigned<2>(a);
        let x: Logic = unsigned<8>(a)[2];
        await 1ns;
        print!("|TB {} {} {} {}\n", w, n, x, w[7]);
        print!("|HW {} {} {} {}\n", e.w, e.n, e.x, e.w[7]);
    }
}
"#,
    );
    // "1X01": the value plane reads 9, the `'X'` kept as an element.
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 9 1 'X' '0'\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn custom_index_contracts_agree() {
    let report = run(
        "index",
        r#"module g;
use std::bits::unsigned;
use std::ops::{Index, Range};
struct Regs { pub r: [unsigned<8>; 4] }
impl Index<integer, unsigned<8>> for Regs { fn index(i: integer) -> unsigned<8> { return self.r[i]; } }
impl Index<Range, unsigned<8>> for Regs { fn index(r: Range) -> unsigned<8> { return self.r[r.left] + self.r[r.right]; } }
entity E { g: Regs in, a: unsigned<8> out, b: unsigned<8> out, c: unsigned<8> out }
impl E { a = g[2]; b = g[1..3]; c = g.index(3); }
#[test] entity T {}
impl T {
    let g: Regs = { .r = [5, 6, 7, 8] };
    let e: E = { .g = g };
    check: process {
        let a: unsigned<8> = g[2]; let b: unsigned<8> = g[1..3]; let c: unsigned<8> = g.index(3);
        await 1ns;
        print!("|TB {} {} {}\n", a, b, c);
        print!("|HW {} {} {}\n", e.a, e.b, e.c);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 7 14 8\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn index_assign_contracts_agree() {
    let report = run(
        "index_assign",
        r#"module g;
use std::bits::unsigned;
use std::ops::{Index, IndexAssign};
struct Regs { pub r: [unsigned<8>; 4] }
impl Index<integer, unsigned<8>> for Regs { fn index(i: integer) -> unsigned<8> { return self.r[i]; } }
impl IndexAssign<integer, unsigned<8>> for Regs { fn index_assign(i: integer, v: unsigned<8>) { self.r[i] = v; } }
entity E { a: unsigned<8> in, o: Regs out }
impl E { p: process { o = { .r = [1, 2, 3, 4] }; o[2] = a; } }
#[test] entity T {}
impl T {
    let a: unsigned<8> = 99; let o: Regs;
    let e: E = { .a = a, .o = o };
    check: process {
        let g: Regs = { .r = [5, 6, 7, 8] };
        g[1] = 50; g[3] = g[1] + 1;
        await 1ns;
        print!("|TB {} {} {}\n", g[0], g[1], g[3]);
        print!("|HW {} {} {}\n", o[1], o[2], o[3]);
    }
}
"#,
    );
    assert!(report.contains("|TB 5 50 51\n"), "{report}");
    assert!(report.contains("|HW 2 99 4\n"), "{report}");
}

/// CRC-8 (polynomial 0x07) and a 16-bit Fibonacci LFSR, checked against
/// values computed independently in Python.
#[cfg(feature = "llvm")]
#[test]
fn constant_arguments_keep_their_parameter_type() {
    let report = run(
        "crc",
        r#"module g;
use std::bits::{unsigned, signed};
fn crc_byte(c: unsigned<8>, b: unsigned<8>) -> unsigned<8> {
    let r: unsigned<8> = c xor b;
    for k in 0..7 { if r[7] == '1' { r = (r << 1) xor 7; } else { r = r << 1; } }
    return r;
}
fn step(s: unsigned<16>) -> unsigned<16> {
    let bit: unsigned<16> = (s xor (s >> 2) xor (s >> 3) xor (s >> 5)) and 1;
    return (s >> 1) or (bit << 15);
}
fn len(b: unsigned<8>) -> integer { return b::length; }
fn sn(b: signed<8>) -> signed<8> { return b xor 1; }
entity E { d: [unsigned<8>; 9] in, s: unsigned<16> in, c9: unsigned<8> out, c1: unsigned<8> out, l5: unsigned<16> out, n: integer out, m: signed<8> out }
impl E {
    let acc: [unsigned<8>; 10];
    acc[0] = 0;
    bytes: for i in 0..8 { acc[i + 1] = crc_byte(acc[i], d[i]); }
    c9 = acc[9]; c1 = crc_byte(0, 165);
    let st: [unsigned<16>; 6];
    st[0] = s;
    steps: for i in 0..4 { st[i + 1] = step(st[i]); }
    l5 = st[5]; n = len(7); m = sn(0 - 3);
}
#[test] entity T {}
impl T {
    let d: [unsigned<8>; 9] = [49, 50, 51, 52, 53, 54, 55, 56, 57];
    let s: unsigned<16> = 44257;
    let e: E = { .d = d, .s = s };
    check: process {
        let c: unsigned<8> = 0;
        for i in 0..8 { c = crc_byte(c, d[i]); }
        let y: unsigned<16> = s;
        for i in 0..4 { y = step(y); }
        await 1ns;
        print!("|TB {} {} {} {} {}\n", c, crc_byte(0, 165), y, len(7), sn(0 - 3));
        print!("|HW {} {} {} {} {}\n", e.c9, e.c1, e.l5, e.n, e.m);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 244 114 5479 8 -4\n");
        assert!(report.contains(&expected), "{engine}: {report}");
    }
}

/// A call whose arguments are all constants ran on plain integers: `x or 1`
/// of 4 was the boolean 1, `not x` was 0, and `x - 5` of an `unsigned<8>` 4
/// was -1. A constant argument also kept only the bits it needs, so a user's
/// operator complemented three bits of `0 - 3`.
#[cfg(feature = "llvm")]
#[test]
fn functions_of_constants_are_the_functions_of_variables() {
    let calls = [
        ("either(4)", "5"),
        ("both(12)", "4"),
        ("flip(4)", "251"),
        ("flip(either(4))", "250"),
        ("wrap(4)", "127"),
        ("large(1)", "1"),
        ("mixed(0 - 3)", "-4"),
        ("wide(0 - 3)", "2"),
        ("kernel(8)", "7"),
        ("flags(false, true)", "true"),
    ];
    let types = [
        "unsigned<8>",
        "unsigned<8>",
        "unsigned<8>",
        "unsigned<8>",
        "unsigned<8>",
        "unsigned<8>",
        "signed<8>",
        "signed<70>",
        "integer",
        "Bool",
    ];
    let mut ports = Vec::new();
    let (mut drivers, mut prints) = (String::new(), String::new());
    for (index, ((call, _), ty)) in calls.iter().zip(types).enumerate() {
        ports.push(format!("y{index}: {ty} out"));
        drivers.push_str(&format!("y{index} = {call};\n"));
        prints.push_str(&format!(
            "print!(\"|t{index} {{}}|h{index} {{}}|\", {call}, e.y{index});\n"
        ));
    }
    let report = run(
        "constant_calls",
        &format!(
            r#"module g;
use std::bits::{{unsigned, signed}};
use std::numeric::clog2;
impl BinaryOperator<"mine", signed, signed> for signed {{
    attr precedence = 35;
    fn apply(rhs: signed) -> signed {{ return (self or rhs) and (not (self and rhs)); }}
}}
fn either(x: unsigned<8>) -> unsigned<8> {{ return x or 1; }}
fn both(x: unsigned<8>) -> unsigned<8> {{ return x and 6; }}
fn flip(x: unsigned<8>) -> unsigned<8> {{ return not x; }}
fn wrap(x: unsigned<8>) -> unsigned<8> {{ return (x - 5) / 2; }}
fn large(x: unsigned<8>) -> unsigned<8> {{ if (not x) > 200 {{ return 1; }} return 2; }}
fn mixed(x: signed<8>) -> signed<8> {{ return x mine 1; }}
fn wide(x: signed<70>) -> signed<70> {{ return not x; }}
fn kernel(x: integer) -> integer {{ return x / 2 + clog2(x); }}
fn flags(a: Bool, b: Bool) -> Bool {{ return (not a) and (a or b); }}
entity E {{ {} }}
impl E {{ {drivers} }}
#[test] entity T {{}}
impl T {{
    let e: E = {{}};
    check: process {{ await 1ns; {prints} }}
}}
"#,
            ports.join(", ")
        ),
    );
    for (index, (call, expected)) in calls.iter().enumerate() {
        for (engine, tag) in [("testbench", 't'), ("hardware", 'h')] {
            assert!(
                report.contains(&format!("|{tag}{index} {expected}|")),
                "{call} in {engine} is not {expected}: {report}"
            );
        }
    }
}

/// A custom operator in another operator's body found no impl in hardware
/// unless it was one of std's `xor`, `nand`, `nor` and `xnor`.
#[cfg(feature = "llvm")]
#[test]
fn custom_operators_compose_in_operator_bodies() {
    let report = run(
        "nested_operators",
        r#"module g;
use std::bits::unsigned;
impl BinaryOperator<"andn", unsigned, unsigned> for unsigned {
    attr precedence = 35;
    fn apply(rhs: unsigned) -> unsigned { return self and (not rhs); }
}
impl BinaryOperator<"differ", unsigned, unsigned> for unsigned {
    attr precedence = 35;
    fn apply(rhs: unsigned) -> unsigned { return (self andn rhs) or (rhs andn self); }
}
entity E { a: unsigned<8> in, b: unsigned<8> in, y: unsigned<8> out }
impl E { y = a differ b; }
#[test] entity T {}
impl T {
    let a: unsigned<8> = 12; let b: unsigned<8> = 10;
    let e: E = { .a = a, .b = b };
    check: process { await 1ns; print!("|TB {}|HW {}|", a differ b, e.y); }
}
"#,
    );
    assert!(report.contains("|TB 6|HW 6|"), "{report}");
}

#[cfg(feature = "llvm")]
#[test]
fn concatenations_keep_logic_parts_and_metavalues() {
    let report = run(
        "logic_concat",
        r#"module g;
use std::bits::unsigned;
use std::logic::Logic;
entity E { l: Logic in, a: unsigned<2> in, z: unsigned<3> out }
impl E { z = {l, a}; }
#[test] entity T {}
impl T {
    let l: Logic = 'H'; let a: unsigned<2> = "Z1";
    let dut: E = { .l = l, .a = a };
    check: process {
        await 1ns;
        let t: unsigned<3> = {l, a};
        print!("|TB {} {} {}\n", t[2], t[1], t[0]);
        print!("|HW {} {} {}\n", dut.z[2], dut.z[1], dut.z[0]);
        l = '1'; a = "01";
        await 1ns;
        let u: unsigned<3> = {l, a};
        print!("|TB {}\n", u);
        print!("|HW {}\n", dut.z);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        for expected in [format!("|{engine} 'H' 'Z' '1'\n"), format!("|{engine} 5\n")] {
            assert!(report.contains(&expected), "{expected}: {report}");
        }
    }
}

#[cfg(feature = "llvm")]
#[test]
fn signed_shift_by_an_unsigned_count_is_arithmetic() {
    let report = run(
        "signed_shift",
        r#"module g;
use std::bits::unsigned;
use std::bits::signed;
entity E { s: signed<6> in, k: unsigned<3> in, a: signed<6> out }
impl E { a = s >> k; }
#[test] entity T {}
impl T {
    let s: signed<6> = -21; let k: unsigned<3> = 2;
    let dut: E = { .s = s, .k = k };
    check: process {
        await 1ns;
        let t: signed<6> = s >> k;
        print!("|TB {}\n", t);
        print!("|HW {}\n", dut.a);
        k = 7;
        await 1ns;
        let u: signed<6> = s >> k;
        print!("|TB {}\n", u);
        print!("|HW {}\n", dut.a);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        for expected in [format!("|{engine} -6\n"), format!("|{engine} -1\n")] {
            assert!(report.contains(&expected), "{expected}: {report}");
        }
    }
}

#[cfg(feature = "llvm")]
#[test]
fn partial_returns_and_loops_left_by_a_return() {
    let report = run(
        "partial_returns",
        r#"module g;
use std::bits::unsigned;
fn a(v: unsigned<8>) -> unsigned<8> {
    let acc: unsigned<8> = 0;
    if v[0] == '1' { if v[1] == '1' { return 100; } acc = acc + 1; }
    if v[2] == '1' { acc = acc + 10; } else { if v[3] == '1' { return 200; } acc = acc + 20; }
    return acc;
}
fn b(v: unsigned<8>) -> unsigned<8> {
    let acc: unsigned<8> = 0;
    for k in 0..7 { if v[k] == '1' { acc = acc + k; if acc > 6 { return acc * 2; } } }
    return acc;
}
entity E { v: unsigned<8> in, x: unsigned<8> out, y: unsigned<8> out }
impl E { x = a(v); y = b(v); }
#[test] entity T {}
impl T {
    let v: unsigned<8> = 0;
    let dut: E = { .v = v };
    check: process {
        for n in 3..6 {
            v = n * 17;
            await 1ns;
            print!("|{} TB {} {} HW {} {}\n", n, a(v), b(v), dut.x, dut.y);
        }
    }
}
"#,
    );
    // v = 51, 68, 85, 102: Python's reading of the two bodies.
    for expected in [
        "|3 TB 100 20 HW 100 20\n",
        "|4 TB 10 16 HW 10 16\n",
        "|5 TB 11 24 HW 11 24\n",
        "|6 TB 10 16 HW 10 16\n",
    ] {
        assert!(report.contains(expected), "{expected}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn elements_of_call_results() {
    let report = run(
        "call_elements",
        r#"module g;
use std::bits::unsigned;
struct Q { pub tag: unsigned<2>, pub v: [unsigned<3>; 3] }
fn split3(x: unsigned<8>) -> [unsigned<3>; 3] { return [x[2..0], x[5..3], 5]; }
fn mk(x: unsigned<8>) -> Q { return { .tag = x[1..0], .v = split3(x) }; }
fn top(x: unsigned) -> Logic { return x[x::high]; }
entity E { x: unsigned<8> in, a: unsigned<3> out, b: unsigned<3> out, t: Logic out }
impl E { a = split3(x)[1]; b = mk(x).v[0]; t = top(x); }
#[test] entity T {}
impl T {
    let x: unsigned<8> = "X0110110";
    let dut: E = { .x = x };
    check: process {
        await 1ns;
        print!("|TB {} {} {}\n", split3(x)[1], mk(x).v[0], top(x));
        print!("|HW {} {} {}\n", dut.a, dut.b, dut.t);
    }
}
"#,
    );
    for engine in ["TB", "HW"] {
        let expected = format!("|{engine} 6 6 'X'\n");
        assert!(report.contains(&expected), "{expected}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn old_values_keep_their_type() {
    let report = run(
        "old_values",
        r#"module g;
use std::bits::unsigned;
use std::logic::Bit;
entity E { clk: Bit in, a: Logic in, v: unsigned<4> in, y: Logic out, z: integer out, d: unsigned<4> out }
impl E {
    let ry: Logic = '0'; let rz: integer = 0; let rd: unsigned<4> = 0;
    p: process { if v::event { ry = a::old.to_x01(); rz = v::old.count_ones(); rd = v xor v::old; } }
    y = ry; z = rz; d = rd;
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let a: Logic = 'H'; let v: unsigned<4> = 7;
    let dut: E = { .clk = clk, .a = a, .v = v };
    check: process {
        await 1ns;
        a = 'L';
        await 1ns;
        v = "1X01";
        await 1ns;
        print!("|HW {} {} {}{}{}{}", dut.y, dut.z, dut.d[3], dut.d[2], dut.d[1], dut.d[0]);
    }
}
"#,
    );
    // When `v` changes, `a` has been 'L' for a while: its value before is
    // still 'H' (-> '1'), as `'last_value` in VHDL. `v::old` = 0111 has three
    // ones, and 1X01 xor 0111 = 1X10.
    assert!(report.contains("|HW '1' 3 '1''X''1''0'"), "{report}");
}

#[cfg(feature = "llvm")]
#[test]
fn runtime_elements_of_call_results() {
    let report = run(
        "call_runtime_elements",
        r#"module g;
use std::bits::unsigned;
struct Q { pub tag: unsigned<2>, pub v: [unsigned<3>; 3] }
fn split3(x: unsigned<8>) -> [unsigned<3>; 3] { return [x[2..0], x[5..3], 5]; }
fn mk(x: unsigned<8>) -> Q { return { .tag = x[1..0], .v = split3(x) }; }
fn pick(x: unsigned<8>, k: unsigned<2>) -> unsigned<3> { return split3(x)[k]; }
entity E { x: unsigned<8> in, i: unsigned<2> in, a: unsigned<3> out, b: unsigned<3> out, c: unsigned<3> out }
impl E { a = split3(x)[i]; b = mk(x).v[i]; c = pick(x, i); }
#[test] entity T {}
impl T {
    let x: unsigned<8> = 0x9E; let i: unsigned<2> = 0;
    let dut: E = { .x = x, .i = i };
    check: process {
        for k in 0..2 {
            i = k; await 1ns;
            print!("|{} TB {} {} {} HW {} {} {}", k, split3(x)[i], mk(x).v[i], pick(x, i), dut.a, dut.b, dut.c);
        }
    }
}
"#,
    );
    // 0x9E: x[2..0] = 6, x[5..3] = 3.
    for (k, v) in [(0, 6), (1, 3), (2, 5)] {
        let expected = format!("|{k} TB {v} {v} {v} HW {v} {v} {v}\n");
        assert!(report.contains(&expected), "{expected}: {report}");
    }
}

#[cfg(feature = "llvm")]
#[test]
fn slices_of_element_arrays() {
    let report = run(
        "array_slices",
        r#"module g;
use std::logic::Bit;
fn ones(x: [Bit; 4]) -> integer { let n: integer = 0; for k in 0..3 { if x[k] == '1' { n = n + 1; } } return n; }
entity E { a: [Bit; 8] in, x: [Bit; 4] out, y: [Bit; 4] out }
impl E { x = a[0..3]; y = a[3..0]; }
#[test] entity T {}
impl T {
    let a: [Bit; 8] = "11010010";
    let dut: E = { .a = a };
    check: process {
        await 1ns;
        let x: [Bit; 4] = a[0..3]; let y: [Bit; 4] = a[3..0];
        print!("|TB {:?} {:?} {:?} {}", x, y, a[4..7], ones(a[4..7]));
        print!("|HW {:?} {:?}", dut.x, dut.y);
    }
}
"#,
    );
    // `[Bit; 8]` is ascending and a string fills it from 'left: a[0] = '1'.
    assert!(report.contains("|TB 1101 1011 0010 1\n"), "{report}");
    assert!(report.contains("|HW 1101 1011\n"), "{report}");
}
