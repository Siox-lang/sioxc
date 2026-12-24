//! Rust's integer methods on `unsigned`/`signed` (std::bits) and
//! `std::math::{cmp, clamp}`, run in hardware and in a testbench, plus the
//! function-body forms they rely on: loops, reassignment and width-generic
//! locals.

#[cfg(feature = "llvm")]
use std::process::Command;

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> String {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_{name}_{}", std::process::id()));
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
    let output = Command::new(&binary)
        .output()
        .expect("test executable runs");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.success(), "{stdout}");
    stdout
}

#[cfg(feature = "llvm")]
#[test]
fn bit_methods_agree_in_hardware_and_testbench() {
    let stdout = run(
        "bit_methods",
        r#"
module bit_methods;
use std::math::{clamp, cmp};
entity Dut { a: unsigned<8> in, b: unsigned<8> in, s: signed<8> in, t: signed<8> in,
    co: integer out, lz: integer out, tz: integer out, lo: integer out, to: integer out,
    rev: unsigned<8> out, rl: unsigned<8> out, rr: unsigned<8> out, p2: Bool out,
    np: unsigned<8> out, pw: unsigned<8> out, ad: unsigned<8> out, sa: unsigned<8> out,
    ss: unsigned<8> out, sco: integer out, slz: integer out, ssa: signed<8> out,
    sss: signed<8> out, spw: signed<8> out, cl: integer out }
impl Dut {
    co = a.count_ones(); lz = a.leading_zeros(); tz = a.trailing_zeros();
    lo = a.leading_ones(); to = a.trailing_ones();
    rev = a.reverse_bits(); rl = a.rotate_left(3); rr = a.rotate_right(3);
    p2 = b.is_power_of_two(); np = b.next_power_of_two(); pw = b.pow(3);
    ad = a.abs_diff(b); sa = a.saturating_add(b); ss = b.saturating_sub(a);
    sco = s.count_ones(); slz = s.leading_zeros();
    ssa = s.saturating_add(t); sss = s.saturating_sub(t); spw = t.pow(3);
    cl = clamp(integer(b), 10, 20);
}
#[test] entity T {}
impl T {
    let a: unsigned<8> = 0; let b: unsigned<8> = 0; let s: signed<8> = 0; let t: signed<8> = 0;
    let co: integer; let lz: integer; let tz: integer; let lo: integer; let to: integer;
    let rev: unsigned<8>; let rl: unsigned<8>; let rr: unsigned<8>; let p2: Bool;
    let np: unsigned<8>; let pw: unsigned<8>; let ad: unsigned<8>; let sa: unsigned<8>;
    let ss: unsigned<8>; let sco: integer; let slz: integer; let ssa: signed<8>;
    let sss: signed<8>; let spw: signed<8>; let cl: integer;
    let d: Dut = { .a = a, .b = b, .s = s, .t = t, .co = co, .lz = lz, .tz = tz, .lo = lo,
        .to = to, .rev = rev, .rl = rl, .rr = rr, .p2 = p2, .np = np, .pw = pw, .ad = ad,
        .sa = sa, .ss = ss, .sco = sco, .slz = slz, .ssa = ssa, .sss = sss, .spw = spw,
        .cl = cl };
    check: process {
        a = 200; b = 5; s = 0 - 100; t = 0 - 50;
        await 1ns;
        print!("hw {} {} {} {} {} {:08b} {:08b} {:08b} {} {} {} {} {} {} {} {} {} {} {} {}",
            co, lz, tz, lo, to, rev, rl, rr, p2, np, pw, ad, sa, ss, sco, slz, ssa, sss, spw, cl);
        let x: unsigned<8> = 200; let y: unsigned<8> = 5;
        let u: signed<8> = 0 - 100; let v: signed<8> = 0 - 50;
        print!("tb {} {} {} {} {} {:08b} {:08b} {:08b} {} {} {} {} {} {} {} {} {} {} {} {}",
            x.count_ones(), x.leading_zeros(), x.trailing_zeros(), x.leading_ones(),
            x.trailing_ones(), x.reverse_bits(), x.rotate_left(3), x.rotate_right(3),
            y.is_power_of_two(), y.next_power_of_two(), y.pow(3), x.abs_diff(y),
            x.saturating_add(y), y.saturating_sub(x), u.count_ones(), u.leading_zeros(),
            u.saturating_add(v), u.saturating_sub(v), v.pow(3), clamp(integer(y), 10, 20));
        let big: unsigned<8> = 129; let one: unsigned<8> = 64; let z: unsigned<8> = 0;
        print!("edge {} {} {} {} {} {} {}", big.next_power_of_two(), one.next_power_of_two(),
            z.next_power_of_two(), z.leading_zeros(), one.is_power_of_two(),
            x.saturating_add(x), u.saturating_sub(0 - v - v));
        let w: unsigned<80> = 1;
        print!("wide {} {} {}", w.leading_zeros(), w.rotate_right(1), w.rotate_left(79));
        print!("cmp {} {} {} {}", cmp(1, 2), cmp(2.5, 2.5), cmp(u, v), clamp(0 - 5, 0, 9));
    }
}
"#,
    );
    let row = "3 0 3 2 0 00010011 01000110 00011001 false 8 125 195 205 0 4 0 -128 -50 -72 10";
    for line in [
        format!("hw {row}"),
        format!("tb {row}"),
        "edge 0 64 1 8 true 255 -128".to_string(),
        "wide 79 604462909807314587353088 604462909807314587353088".to_string(),
        "cmp Less Equal Less 0".to_string(),
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// The function-body forms behind those methods, each of which was wrong or
/// unlowered before: a width-generic local written by element, a literal
/// operand of a `signed` parameter, a sized local with an `integer`
/// initializer, and a loop with reassignment and a return-free `if` in
/// hardware.
#[cfg(feature = "llvm")]
#[test]
fn function_bodies_keep_widths_and_loop_in_hardware() {
    let stdout = run(
        "function_bodies",
        r#"
module function_bodies;
fn set_low(v: unsigned) -> unsigned { let r: unsigned = v; r[v::low] = '1'; return r; }
fn dec(x: signed) -> signed { return x - 1; }
fn ones(v: unsigned) -> integer {
    let n: integer = 0;
    for k in 0..v::length - 1 { if v[v::low + k] == '1' { n = n + 1; } }
    return n;
}
entity Dut { a: unsigned<8> in, r: integer out }
impl Dut { r = ones(a); }
#[test] entity T {}
impl T {
    let a: unsigned<8> = 0; let r: integer;
    let d: Dut = { .a = a, .r = r };
    check: process {
        a = 200;
        await 1ns;
        let x: unsigned<8> = 200;
        let five: signed<8> = 5;
        let u: signed<8> = 0 - 100;
        print!("bodies {} {} {} {} {}", set_low(x), dec(five), u.count_ones(), r, ones(x));
    }
}
"#,
    );
    assert!(
        stdout.lines().any(|line| line == "bodies 201 4 4 3 3"),
        "{stdout}"
    );
}

/// Hardware function bodies agree with the testbench on the shapes that used
/// to differ or fail: a comparison on a reassigned `let` (it compared
/// unsigned), element writes to a local, and width-generic conversions,
/// including a method on one.
#[cfg(feature = "llvm")]
#[test]
fn hardware_function_locals_match_the_testbench() {
    let stdout = run(
        "function_locals",
        r#"
module function_locals;
fn below(x: signed) -> integer { let m: signed = x; m = x - 1; if m < 0 { return 1; } return 0; }
fn wrap(x: integer) -> integer { let m: integer = x; m = m - 300; if m < 0 { return 1; } return 0; }
fn set_low(v: unsigned) -> unsigned { let r: unsigned = v; r[v::low] = '1'; return r; }
fn reversed(v: unsigned) -> unsigned {
    let r: unsigned = v;
    for k in 0..v::length - 1 { r[v::low + k] = v[v::high - k]; }
    return r;
}
fn as_unsigned(v: signed) -> unsigned { return unsigned(v); }
fn ones(v: signed) -> integer { return unsigned(v).count_ones(); }
entity Dut { s: signed<8> in, a: unsigned<8> in,
    b: integer out, w: integer out, l: unsigned<8> out, r: unsigned<8> out,
    c: unsigned<8> out, o: integer out }
impl Dut {
    b = below(s); w = wrap(integer(a)); l = set_low(a); r = reversed(a);
    c = as_unsigned(s); o = ones(s);
}
#[test] entity T {}
impl T {
    let s: signed<8> = 0; let a: unsigned<8> = 0;
    let b: integer; let w: integer; let l: unsigned<8>; let r: unsigned<8>;
    let c: unsigned<8>; let o: integer;
    let d: Dut = { .s = s, .a = a, .b = b, .w = w, .l = l, .r = r, .c = c, .o = o };
    check: process {
        s = 0 - 100; a = 200;
        await 1ns;
        let u: signed<8> = 0 - 100; let x: unsigned<8> = 200;
        print!("hw {} {} {} {} {} {}", b, w, l, r, c, o);
        print!("tb {} {} {} {} {} {}", below(u), wrap(integer(x)), set_low(x), reversed(x),
            as_unsigned(u), ones(u));
    }
}
"#,
    );
    for line in ["hw 1 1 201 19 156 4", "tb 1 1 201 19 156 4"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// `%` is the remainder with the dividend's sign (Rust's and Verilog's `%`,
/// VHDL's `rem`), the same in hardware and testbenches, on kernel integers,
/// reals, `unsigned` and `signed`; `%=` desugars like `/=`.
#[cfg(feature = "llvm")]
#[test]
fn remainder_takes_the_dividends_sign() {
    let stdout = run(
        "remainder",
        r#"
module remainder;
entity Dut { a: unsigned<8> in, b: unsigned<8> in, s: signed<8> in, t: signed<8> in,
    i: integer in, ur: unsigned<8> out, sr: signed<8> out, ir: integer out }
impl Dut { ur = a % b; sr = s % t; ir = i % 4 + 1; }
#[test] entity T {}
impl T {
    let a: unsigned<8> = 0; let b: unsigned<8> = 1; let s: signed<8> = 0; let t: signed<8> = 1;
    let i: integer = 0;
    let ur: unsigned<8>; let sr: signed<8>; let ir: integer;
    let d: Dut = { .a = a, .b = b, .s = s, .t = t, .i = i, .ur = ur, .sr = sr, .ir = ir };
    check: process {
        a = 200; b = 7; s = 0 - 7; t = 2; i = 0 - 9;
        await 1ns;
        print!("hw {} {} {}", ur, sr, ir);
        s = 7; t = 0 - 2; await 1ns; let p: signed<8> = sr;
        s = 0 - 128; t = 0 - 1; await 1ns; let q: signed<8> = sr;
        print!("hw signs {} {}", p, q);
        let x: unsigned<8> = 200; let u: signed<8> = 0 - 7; let v: signed<8> = 2;
        let n: integer = 0 - 9;
        let w: signed<8> = 7; let m: signed<8> = 0 - 2;
        let k: integer = 17;
        k %= 5;
        print!("tb {} {} {} {} {} {} {}", x % 7, u % v, n % 4 + 1, w % m, 7.5 % 2.0,
            0.0 - 7.5 % 2.0, k);
    }
}
"#,
    );
    for line in ["hw 4 -1 0", "hw signs 1 0", "tb 4 -1 0 1 1.5 -1.5 2"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A function returning `[Logic]` returns a vector of the size its body sets:
/// a returned sized `let`, or a returned argument. Hardware and testbenches
/// agree, including a slice written into the local.
#[cfg(feature = "llvm")]
#[test]
fn logic_vector_results_take_their_size_from_the_body() {
    let stdout = run(
        "vector_results",
        r#"
module vector_results;
fn same(v: [Logic]) -> [Logic] { return v; }
fn make() -> [Logic] { let r: [Logic; 3..0] = "10XZ"; return r; }
fn widen(v: [Logic]) -> [Logic] { let r: [Logic; 5..0] = "000000"; r[3..0] = v; return r; }
entity Dut { a: [Logic; 3..0] in, x: [Logic; 3..0] out, y: [Logic; 3..0] out, z: [Logic; 5..0] out }
impl Dut { x = same(a); y = make(); z = widen(a); }
#[test] entity T {}
impl T {
    let a: [Logic; 3..0] = "1010"; let x: [Logic; 3..0]; let y: [Logic; 3..0]; let z: [Logic; 5..0];
    let d: Dut = { .a = a, .x = x, .y = y, .z = z };
    check: process {
        await 1ns;
        let b: [Logic; 3..0] = "1010";
        print!("hw {} {} {}", x, y, z);
        print!("tb {} {} {}", same(b), make(), widen(b));
    }
}
"#,
    );
    for line in ["hw 1010 10XZ 001010", "tb 1010 10XZ 001010"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A `Logic` vector compared with a string literal or another vector, in
/// hardware (one signal per element) and testbenches: identity per element,
/// as VHDL's predefined `=` on `std_logic_vector`. Compared as text, the
/// literal was never equal; in hardware the vector had no scalar form.
#[cfg(feature = "llvm")]
#[test]
fn logic_vectors_compare_with_literals_and_vectors() {
    let stdout = run(
        "vector_compare",
        r#"
module vector_compare;
entity Pass { a: [Logic; 3..0] in, b: [Logic; 3..0] in, e: Bool out, n: Bool out, s: Bool out }
impl Pass { e = a == "1010"; n = a != b; s = a == b; }
#[test] entity T {}
impl T {
    let a: [Logic; 3..0] = "1010"; let b: [Logic; 3..0] = "10X0";
    let e: Bool; let n: Bool; let s: Bool;
    let d: Pass = { .a = a, .b = b, .e = e, .n = n, .s = s };
    check: process {
        await 1ns;
        let q: [Logic; 3..0] = "10XZ";
        let text: String = "1010";
        print!("hw {} {} {}", e, n, s);
        print!("tb {} {} {} {} {}", q == "10XZ", "10XZ" == q, q != "10XZ", q == "1010", text == "1010");
    }
}
"#,
    );
    for line in ["hw true true false", "tb true true false false true"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A vector element holds whatever value of its enum is written, metavalues
/// included, as in VHDL: only a resolver gives `'X'` meaning. Packed
/// `unsigned` (value plane plus companion), and array `Logic`, `Bit` and user
/// enum vectors, written in hardware functions and testbenches alike; an
/// element also reads back into a scalar.
#[cfg(feature = "llvm")]
#[test]
fn enum_vector_elements_take_any_value() {
    let stdout = run(
        "element_values",
        r#"
module element_values;
enum State { Idle, Run, Done }
fn marks(v: unsigned) -> unsigned {
    let r: unsigned = v;
    r[v::low] = 'X'; r[v::low + 1] = 'Z'; r[v::low + 2] = 'H'; r[v::low + 3] = 'U';
    return r;
}
fn copies(v: unsigned) -> unsigned {
    let r: unsigned = v;
    r[v::low] = v[v::high]; r[v::low + 1] = v[v::high - 1];
    return r;
}
fn states(v: [State]) -> [State] { let r: [State; 3..0] = v; r[0] = State::Done; r[3] = State::Run; return r; }
fn logics(v: [Logic]) -> [Logic] { let r: [Logic; 3..0] = v; r[2] = 'W'; r[0] = '-'; return r; }
entity Dut { a: unsigned<8> in, z: unsigned<8> in, st: [State; 3..0] in, lg: [Logic; 3..0] in,
    m: unsigned<8> out, c: unsigned<8> out, so: [State; 3..0] out, lo: [Logic; 3..0] out }
impl Dut { m = marks(a); c = copies(z); so = states(st); lo = logics(lg); }
#[test] entity T {}
impl T {
    let a: unsigned<8> = 0; let z: unsigned<8> = "ZH000000";
    let st: [State; 3..0] = [State::Idle, State::Idle, State::Idle, State::Idle];
    let lg: [Logic; 3..0] = "1010";
    let m: unsigned<8>; let c: unsigned<8>; let so: [State; 3..0]; let lo: [Logic; 3..0];
    let d: Dut = { .a = a, .z = z, .st = st, .lg = lg, .m = m, .c = c, .so = so, .lo = lo };
    check: process {
        await 1ns;
        print!("hw {}{}{}{} {}{} {} {}", m[3], m[2], m[1], m[0], c[1], c[0], so, lo);
        let x: unsigned<8> = 0; let y: unsigned<8> = "ZH000000";
        let s: [State; 3..0] = [State::Idle, State::Idle, State::Idle, State::Idle];
        let g: [Logic; 3..0] = "1010";
        let mm: unsigned<8> = marks(x); let cc: unsigned<8> = copies(y);
        print!("tb {}{}{}{} {}{} {} {}", mm[3], mm[2], mm[1], mm[0], cc[1], cc[0], states(s), logics(g));
        let e: Logic = mm[0];
        print!("read {}", e);
    }
}
"#,
    );
    let row = "'U''H''Z''X' 'H''Z' [Run, Idle, Idle, Done] 1W1-";
    for line in [
        format!("hw {row}"),
        format!("tb {row}"),
        "read 'X'".to_string(),
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// Bit patterns match through the element type's `Match` (`std_match` for
/// `Logic`: `'H'`/`'L'` read as `'1'`/`'0'`, a metavalue matches only a
/// `-`), and ranges take any constant bounds of the scrutinee's type, open
/// ends and either order, through its `Ord`, in hardware (also inside a
/// function) and testbenches.
#[cfg(feature = "llvm")]
#[test]
fn bit_patterns_match_like_std_match_and_ranges_take_expressions() {
    let stdout = run(
        "match_patterns",
        r#"
module match_patterns;
const DEPTH: integer = 8;
fn decode(op: unsigned<4>) -> integer {
    match op {
        "00--" => { return 1; }
        "01-1" => { return 2; }
        _ => { return 0; }
    }
}
fn bucket(n: integer) -> integer {
    match n {
        ..-1 => { return 0; }
        0..DEPTH - 1 => { return 1; }
        DEPTH.. => { return 2; }
    }
    return 9;
}
entity Dut { op: unsigned<4> in, n: integer in, d: integer out, b: integer out, e: integer out,
    w: integer out }
impl Dut {
    d = decode(op);
    b = bucket(n);
    e = match n { 9..3 => 7, _ => 0 };
    w = match op { "01-1" => 2, _ => 0 };
}
#[test] entity T {}
impl T {
    let op: unsigned<4> = 0; let n: integer = 0;
    let d: integer; let b: integer; let e: integer; let w: integer;
    let dut: Dut = { .op = op, .n = n, .d = d, .b = b, .e = e, .w = w };
    check: process {
        op = "0011"; n = 0 - 5; await 1ns; print!("hw {} {} {} {}", d, b, e, w);
        op = "0H11"; n = 5; await 1ns; print!("hw {} {} {} {}", d, b, e, w);
        op = "0X11"; n = 12; await 1ns; print!("hw {} {} {} {}", d, b, e, w);
        op = "0LH1"; n = 8; await 1ns; print!("hw {} {} {} {}", d, b, e, w);
        let a: unsigned<4> = "0011"; let h: unsigned<4> = "0H11"; let x: unsigned<4> = "0X11";
        print!("tb {} {} {} {} {} {} {}", decode(a), decode(h), decode(x), bucket(0 - 5),
            bucket(5), bucket(12), bucket(8));
        let t: time = 15ns;
        let slot: integer = match t { 0ns..9ns => 1, 10ns..19ns => 2, _ => 3 };
        let r: real = 2.5;
        let k: integer = match r { ..0.0 => 0, 0.0..1.0 => 1, 1.0.. => 2 };
        print!("typed {} {}", slot, k);
    }
}
"#,
    );
    for line in [
        "hw 1 0 0 0",
        "hw 2 1 7 2",
        "hw 0 2 0 0",
        "hw 1 2 7 0",
        "tb 1 2 0 0 1 2 2",
        "typed 2 2",
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// `T<args>::f(x)` calls an associated function with `T<args>` as `Self`:
/// fixed-point `resize` with VHDL's overflow and rounding styles, and float
/// `resize`/`From<float>` between formats, in hardware and a testbench.
#[cfg(feature = "llvm")]
#[test]
fn fixed_and_float_resize_take_the_qualifier_as_self() {
    let stdout = run(
        "resize_styles",
        r#"
module resize_styles;
use std::fixed::{ufixed, sfixed};
use std::float::float;
use std::numeric::{Overflow, Rounding};

entity Dut {
    x: ufixed<8, 4> in, y: sfixed<8, 4> in, z: float<32, 23> in,
    a: ufixed<6, 2> out, b: ufixed<6, 2> out, c: ufixed<5, 2> out, d: ufixed<5, 2> out,
    e: sfixed<6, 2> out, f: sfixed<6, 2> out, g: sfixed<5, 2> out, h: sfixed<5, 2> out,
    p: float<16, 10> out, q: float<16, 10> out, r: float<16, 10> out,
}
impl Dut {
    a = ufixed<6, 2>::resize(x, Overflow::Saturate, Rounding::Nearest);
    b = ufixed<6, 2>::resize(x, Overflow::Wrap, Rounding::Truncate);
    c = ufixed<5, 2>::resize(x, Overflow::Saturate, Rounding::Nearest);
    d = ufixed<5, 2>::resize(x, Overflow::Wrap, Rounding::Truncate);
    e = sfixed<6, 2>::resize(y, Overflow::Saturate, Rounding::Nearest);
    f = sfixed<6, 2>::resize(y, Overflow::Saturate, Rounding::Truncate);
    g = sfixed<5, 2>::resize(y, Overflow::Saturate, Rounding::Nearest);
    h = sfixed<5, 2>::resize(y, Overflow::Wrap, Rounding::Truncate);
    p = float<16, 10>::resize(z, Rounding::Nearest);
    q = float<16, 10>::resize(z, Rounding::Truncate);
    r = float<16, 10>(z);
}

#[test] entity T {}
impl T {
    let x: ufixed<8, 4>; let y: sfixed<8, 4>; let z: float<32, 23>;
    let a: ufixed<6, 2>; let b: ufixed<6, 2>; let c: ufixed<5, 2>; let d: ufixed<5, 2>;
    let e: sfixed<6, 2>; let f: sfixed<6, 2>; let g: sfixed<5, 2>; let h: sfixed<5, 2>;
    let p: float<16, 10>; let q: float<16, 10>; let r: float<16, 10>;
    let dut: Dut = { .x = x, .y = y, .z = z, .a = a, .b = b, .c = c, .d = d, .e = e, .f = f,
        .g = g, .h = h, .p = p, .q = q, .r = r };
    check: process {
        x = ufixed<8, 4>(2.6875); y = sfixed<8, 4>(0.0 - 2.5625); z = float<32, 23>(1.000732421875);
        await 1ns;
        print!("hw1 {} {} {} {} | {} {} {} {} | {} {} {}", a, b, c, d, e, f, g, h, p, q, r);
        x = ufixed<8, 4>(13.5); y = sfixed<8, 4>(0.0 - 7.0); z = float<32, 23>(70000.0);
        await 1ns;
        print!("hw2 {} {} {} {} | {} {} {} {} | {} {} {}", a, b, c, d, e, f, g, h, p, q, r);
        let tx: ufixed<8, 4> = ufixed<8, 4>(13.5);
        let ty: sfixed<8, 4> = sfixed<8, 4>(0.0 - 2.5625);
        let tz: float<32, 23> = float<32, 23>(0.0 - 70000.0);
        let t1: ufixed<5, 2> = ufixed<5, 2>::resize(tx, Overflow::Saturate, Rounding::Nearest);
        let t2: ufixed<5, 2> = ufixed<5, 2>::resize(tx, Overflow::Wrap, Rounding::Truncate);
        let t3: sfixed<6, 2> = sfixed<6, 2>::resize(ty, Overflow::Saturate, Rounding::Nearest);
        let t4: sfixed<6, 2> = sfixed<6, 2>::resize(ty, Overflow::Wrap, Rounding::Truncate);
        let t5: float<16, 10> = float<16, 10>::resize(tz, Rounding::Nearest);
        let t6: float<16, 10> = float<16, 10>::resize(tz, Rounding::Truncate);
        print!("tb {} {} {} {} {} {} {}", t1, t2, t3, t4, t5, t6,
            ufixed<6, 2>::resize(tx, Overflow::Wrap, Rounding::Nearest));
    }
}
"#,
    );
    for line in [
        "hw1 2.75 2.5 2.75 2.5 | -2.5 -2.75 -2.5 -2.75 | 1.0009765625 1 1.0009765625",
        "hw2 13.5 13.5 7.75 5.5 | -7 -7 -4 1 | inf 65504 inf",
        "tb 7.75 5.5 -2.5 -2.75 -inf -65504 13.5",
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A type attribute (`pub attr integers: integer = self::high + 1;` in an
/// implementation) answers for every value of the type and for `Self`, in
/// hardware and a testbench, nested ones included; a qualified call that
/// returns `integer` keeps its width rather than the format's.
#[cfg(feature = "llvm")]
#[test]
fn type_attributes_answer_for_values_and_self() {
    let stdout = run(
        "type_attrs",
        r#"
module type_attrs;
use std::fixed::{ufixed, sfixed};
use std::float::float;

#[vector] struct Q<W: integer, F: integer>([Logic; W - F - 1 .. 0 - F]);
impl Q {
    pub attr ints: integer = self::high + 1;
    attr double: integer = self::ints * 2;
    pub static fn probe(v: Q) -> integer { return Self::ints * 100 + v::ints * 10 + v::double; }
}

entity Dut { x: ufixed<8, 4> in, z: float<32, 23> in, q: Q<10, 3> in,
    i: integer out, f: integer out, b: integer out, p: integer out }
impl Dut {
    i = x::integers;
    f = x::fractions;
    b = z::bias;
    p = Q<6, 2>::probe(q);
}

#[test] entity T {}
impl T {
    let x: ufixed<8, 4>; let z: float<32, 23>; let q: Q<10, 3>;
    let i: integer; let f: integer; let b: integer; let p: integer;
    let dut: Dut = { .x = x, .z = z, .q = q, .i = i, .f = f, .b = b, .p = p };
    check: process {
        await 1ns;
        let s: sfixed<12, 5> = sfixed<12, 5>(1.0);
        let d: float<64, 52> = float<64, 52>(1.0);
        print!("hw {} {} {} {}", i, f, b, p);
        print!("tb {} {} {} {} {}", s::integers, s::fractions, d::exponent, d::bias, Q<6, 2>::probe(q));
    }
}
"#,
    );
    for line in ["hw 4 4 127 484", "tb 7 5 11 1023 484"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// Float division is IEEE-754 (correctly rounded words, infinities, NaN),
/// and fixed and float convert both ways, in hardware and a testbench; a
/// float operator's result keeps its format as a conversion's argument.
#[cfg(feature = "llvm")]
#[test]
fn float_division_and_fixed_conversions() {
    let stdout = run(
        "float_division",
        r#"
module float_division;
use std::fixed::{ufixed, sfixed};
use std::float::float;

entity Dut { a: float<32, 23> in, b: float<32, 23> in, x: ufixed<8, 4> in, q: float<32, 23> out,
    xf: float<32, 23> out, back: sfixed<8, 4> out }
impl Dut {
    q = a / b;
    xf = float<32, 23>(x);
    back = sfixed<8, 4>(a);
}

#[test] entity T {}
impl T {
    let a: float<32, 23>; let b: float<32, 23>; let x: ufixed<8, 4>;
    let q: float<32, 23>; let xf: float<32, 23>; let back: sfixed<8, 4>;
    let dut: Dut = { .a = a, .b = b, .x = x, .q = q, .xf = xf, .back = back };
    check: process {
        a = float<32, 23>(1.0); b = float<32, 23>(3.0); x = ufixed<8, 4>(2.6875);
        await 1ns;
        print!("hw1 {} {} {}", integer(q), xf, back);
        a = float<32, 23>(0.0 - 3.14159); b = float<32, 23>(0.0);
        await 1ns;
        print!("hw2 {} {}", q, back);
        let one: float<32, 23> = float<32, 23>(1.0);
        let two: float<32, 23> = float<32, 23>(2.0);
        let three: float<32, 23> = float<32, 23>(3.0);
        let zero: float<32, 23> = float<32, 23>(0.0);
        let inf: float<32, 23> = one / zero;
        let r1: float<32, 23> = two / three;
        let r2: float<32, 23> = float<32, 23>(7.5) / float<32, 23>(2.5);
        let r3: float<32, 23> = zero / zero;
        let r4: float<32, 23> = inf / inf;
        let r5: float<32, 23> = float<32, 23>(5.0) / inf;
        let r6: float<32, 23> = (zero - one) / zero;
        print!("tb32 {} {} {} {} {} {}", integer(r1), r2, r3.is_nan(), r4.is_nan(), r5, r6);
        let s: sfixed<8, 4> = sfixed<8, 4>(0.0 - 2.5625);
        let sf: float<32, 23> = float<32, 23>(s);
        let big: float<32, 23> = float<32, 23>(100.0);
        let tie: float<32, 23> = float<32, 23>(0.03125);
        let u1: ufixed<8, 4> = ufixed<8, 4>(float<32, 23>(3.14159));
        let u2: ufixed<8, 4> = ufixed<8, 4>(big);
        let u3: ufixed<8, 4> = ufixed<8, 4>(tie);
        let s1: sfixed<8, 4> = sfixed<8, 4>(big);
        let s2: sfixed<8, 4> = sfixed<8, 4>(zero - big);
        let s3: sfixed<8, 4> = sfixed<8, 4>(r3);
        print!("conv {} {} {} {} {} {} {}", sf, u1, u2, u3, s1, s2, s3);
    }
}
"#,
    );
    for line in [
        "hw1 1051372203 2.6875 1",
        "hw2 -inf -3.125",
        "tb32 1059760811 3 true true 0 -inf",
        "conv -2.5625 3.125 15.9375 0.0625 7.9375 -8 0",
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A function with a loop, called from an operator body: its bound may read
/// a negative `'low` (hardware unrolls it), and shifting a kernel integer in
/// it keeps one word (a testbench stores it in its 64-bit local).
#[cfg(feature = "llvm")]
#[test]
fn loops_in_functions_called_from_operator_bodies() {
    let stdout = run(
        "loops_in_operators",
        r#"
module loops_in_operators;
#[vector] struct G<W: integer, M: integer>([Logic; W - M - 1 .. 0 - M]);

// Restoring division with a bound read off a negative `'low`.
fn loopdiv<T>(a: integer, b: integer, format: T) -> integer {
    let rest: integer = a;
    let q: integer = 0;
    for k in 0..(0 - format::low) + 1 {
        if rest >= b {
            q = (q << 1) + 1;
            rest = (rest - b) << 1;
        } else {
            q = q << 1;
            rest = rest << 1;
        }
    }
    return q;
}

impl From<integer> for G {
    static fn from(value: integer) -> G { return value; }
}

impl Div<G, G> for G {
    fn div(rhs: G) -> G {
        let f: integer = 0 - self::low;
        return loopdiv((1 << f) + integer(self), (1 << f) + integer(rhs), self);
    }
}

entity Dut { a: G<8, 4> in, b: G<8, 4> in, y: G<8, 4> out }
impl Dut { y = a / b; }

#[test] entity T {}
impl T {
    let a: G<8, 4>; let b: G<8, 4>; let y: G<8, 4>;
    let dut: Dut = { .a = a, .b = b, .y = y };
    check: process {
        a = G<8, 4>(3); b = G<8, 4>(9);
        await 1ns;
        let t: G<8, 4> = a / b;
        print!("loops {} {}", integer(y), integer(t));
    }
}
"#,
    );
    assert!(
        stdout.lines().any(|printed| printed == "loops 24 24"),
        "{stdout}"
    );
}

/// A testbench local of a user struct over a sized vector (`struct
/// W(Logic[7..0])`) has that vector's width and range, as a signal does.
#[cfg(feature = "llvm")]
#[test]
fn newtype_testbench_locals_take_the_wrapped_range() {
    let stdout = run(
        "newtype_locals",
        r#"
module newtype_locals;
#[vector] struct W([Logic; 7..0]);
#[vector] struct H([Logic; 8]);
struct Word(unsigned<16>);
fn top(v: W) -> Logic { return v[7]; }
entity Dut { a: W in, y: W out }
impl Dut { y = a; }
#[test] entity T {}
impl T {
    let a: W; let y: W;
    let dut: Dut = { .a = a, .y = y };
    check: process {
        let w: W;
        let h: H;
        let x: Word;
        w = W(165);
        h = H(3);
        x = Word(1000);
        a = w;
        await 1ns;
        print!("nt {} {} {} {} {} {} {}", integer(w), w::high, w::low, w::length, w[7], w[1], top(w));
        print!("nt2 {} {} {} {}", integer(h), h::length, integer(x), integer(y));
    }
}
"#,
    );
    for line in ["nt 165 7 0 8 '1' '0' '1'", "nt2 3 8 1000 165"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// `x.sqrt()` is IEEE `squareRoot` (correctly rounded words in binary32 and
/// binary16, NaN, -0, infinity) in hardware and a testbench, and its result
/// works directly as a receiver or `print!` argument.
#[cfg(feature = "llvm")]
#[test]
fn float_square_root() {
    let stdout = run(
        "float_sqrt",
        r#"
module float_sqrt;
use std::float::float;
entity Dut { a: float<32, 23> in, r: float<32, 23> out }
impl Dut { r = a.sqrt(); }
#[test] entity T {}
impl T {
    let a: float<32, 23>; let r: float<32, 23>;
    let dut: Dut = { .a = a, .r = r };
    check: process {
        a = float<32, 23>(2.0); await 1ns;
        print!("hw {}", integer(r));
        let x2: float<32, 23> = float<32, 23>(2.0);
        let x3: float<32, 23> = float<32, 23>(3.0);
        let x9: float<32, 23> = float<32, 23>(9.0);
        let xq: float<32, 23> = float<32, 23>(0.25);
        let xt: float<32, 23> = float<32, 23>(0.00000000000000000001);
        let xb: float<32, 23> = float<32, 23>(12345.678);
        print!("tb32 {} {} {} {} {} {}", integer(x2.sqrt()), integer(x3.sqrt()), integer(x9.sqrt()),
            integer(xq.sqrt()), integer(xt.sqrt()), integer(xb.sqrt()));
        let h2: float<16, 10> = float<16, 10>(2.0);
        let h3: float<16, 10> = float<16, 10>(3.0);
        let h1: float<16, 10> = float<16, 10>(0.1);
        print!("tb16 {} {} {}", integer(h2.sqrt()), integer(h3.sqrt()), integer(h1.sqrt()));
        let zero: float<32, 23> = float<32, 23>(0.0);
        let one: float<32, 23> = float<32, 23>(1.0);
        let neg: float<32, 23> = zero - one;
        let inf: float<32, 23> = one / zero;
        let mz: float<32, 23> = -zero;
        print!("special {} {} {} {} {}", neg.sqrt().is_nan(), integer(mz.sqrt()), inf.sqrt(), zero.sqrt(),
            real(one.sqrt()));
    }
}
"#,
    );
    for line in [
        "hw 1068827891",
        "tb32 1068827891 1071494103 1077936128 1056964608 786163455 1121859811",
        "tb16 15784 16110 13583",
        "special true 2147483648 inf 0 1",
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// `std::math`'s `real` functions are compiler built-ins (`core::intrinsics`,
/// LLVM's `llvm.<fn>.f64`), in hardware and a testbench, with no C
/// declaration in source.
#[cfg(feature = "llvm")]
#[test]
fn real_math_is_built_in() {
    let stdout = run(
        "real_intrinsics",
        r#"
module real_intrinsics;
use std::math::{sqrt, sin, cos, exp, log, pow, floor, ceil, round, PI};
entity Dut { x: real in, a: real out, b: real out, c: real out, d: real out }
impl Dut { a = sqrt(x); b = pow(x, 0.5); c = floor(x + 0.7) + ceil(x + 0.2) + round(x + 0.5); d = sin(PI / 2.0) + cos(0.0) + log(exp(x)); }
#[test] entity T {}
impl T {
    let x: real = 0.0; let a: real; let b: real; let c: real; let d: real;
    let dut: Dut = { .x = x, .a = a, .b = b, .c = c, .d = d };
    check: process {
        x = 16.0; await 1ns;
        print!("hw {} {} {} {}", a, b, c, d);
        let y: real = 2.0;
        print!("tb {} {} {} {} {} {}", sqrt(y), pow(y, 10.0), floor(2.7), ceil(2.2), round(2.5), log(exp(3.0)));
    }
}
"#,
    );
    for line in ["hw 4 4 50 18", "tb 1.4142135623730951 1024 2 3 3 3"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A `real` beside any number whose type has `impl From<T> for real`
/// promotes it: `r + u - s`, `v * r + f`, `s < r`, in hardware and a
/// testbench, and `sqrt(i + r + u - s)`.
#[cfg(feature = "llvm")]
#[test]
fn real_promotes_every_number_beside_it() {
    let stdout = run(
        "numeric_promotion",
        r#"
module numeric_promotion;
use std::fixed::sfixed;
use std::float::float;
use std::math::sqrt;
entity Dut { r: real in, u: unsigned<8> in, s: sfixed<8, 4> in, v: signed<8> in, f: float<32, 23> in,
    y: real out, z: real out, lt: Bool out }
impl Dut { y = r + u - s; z = v * r + f; lt = s < r; }
#[test] entity T {}
impl T {
    let r: real; let u: unsigned<8>; let s: sfixed<8, 4>; let v: signed<8>; let f: float<32, 23>;
    let y: real; let z: real; let lt: Bool;
    let dut: Dut = { .r = r, .u = u, .s = s, .v = v, .f = f, .y = y, .z = z, .lt = lt };
    check: process {
        r = 2.5; u = 4; s = sfixed<8, 4>(1.5); v = 0 - 3; f = float<32, 23>(0.25);
        await 1ns;
        print!("hw {} {} {}", y, z, lt);
        let i: integer = 3;
        let tr: real = 2.5;
        let tu: unsigned<8> = 4;
        let ts: sfixed<8, 4> = sfixed<8, 4>(1.5);
        print!("tb {} {} {} {}", sqrt(i + tr + tu - ts), tr * ts, ts - tr, tu > tr);
    }
}
"#,
    );
    for line in ["hw 5 -7.25 true", "tb 2.8284271247461903 3.75 -1 true"] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// Mixed numbers below `real` promote along the ladder by exact widening
/// (`core::convert::Widen`): `unsigned + signed`, `ufixed + sfixed`,
/// `sfixed + unsigned`, formats widened to cover both, `float` beside fixed,
/// and an integer beside a fixed format as its value (`s + 1` adds 1.0), in
/// hardware and a testbench, comparisons included.
#[cfg(feature = "llvm")]
#[test]
fn numbers_promote_along_the_ladder() {
    let stdout = run(
        "numeric_ladder",
        r#"
module numeric_ladder;
use std::fixed::{ufixed, sfixed};
use std::float::float;
entity Dut {
    u: unsigned<8> in, v: signed<8> in, a: ufixed<8, 4> in, s: sfixed<8, 4> in, p: sfixed<12, 6> in,
    f: float<32, 23> in,
    uv: signed<9> out, as_: sfixed<9, 4> out, su: sfixed<13, 4> out, sp: sfixed<12, 6> out,
    fs: float<32, 23> out, s1: sfixed<8, 4> out, lt: Bool out,
}
impl Dut {
    uv = u + v;
    as_ = a + s;
    su = s + u;
    sp = s + p;
    fs = f + s;
    s1 = s + 1;
    lt = s < u;
}
#[test] entity T {}
impl T {
    let u: unsigned<8>; let v: signed<8>; let a: ufixed<8, 4>; let s: sfixed<8, 4>; let p: sfixed<12, 6>;
    let f: float<32, 23>;
    let uv: signed<9>; let as_: sfixed<9, 4>; let su: sfixed<13, 4>; let sp: sfixed<12, 6>;
    let fs: float<32, 23>; let s1: sfixed<8, 4>; let lt: Bool;
    let dut: Dut = { .u = u, .v = v, .a = a, .s = s, .p = p, .f = f, .uv = uv, .as_ = as_, .su = su,
        .sp = sp, .fs = fs, .s1 = s1, .lt = lt };
    check: process {
        u = 200; v = 0 - 3; a = ufixed<8, 4>(2.5); s = sfixed<8, 4>(0.0 - 1.25);
        p = sfixed<12, 6>(1.015625); f = float<32, 23>(0.5);
        await 1ns;
        print!("hw {} {} {} {} {} {} {}", uv, as_, su, sp, fs, s1, lt);
        print!("tb {} {} {} {} {} {} {} {} {}", u + v, a + s, s + u, s + p, f + s, f + u, s + 1, a * 2, s < u);
    }
}
"#,
    );
    for line in [
        "hw 197 1.25 198.75 -0.234375 -0.75 -0.25 true",
        "tb 197 1.25 198.75 -0.234375 -0.75 200.5 -0.25 5 true",
    ] {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// A method declared `-> float` that returns an `integer` local on some path
/// lowers in a testbench: the result is a word of the float, not a 64-bit
/// integer wearing the float's type (its layout disagreed with its width).
#[cfg(feature = "llvm")]
#[test]
fn an_integer_local_returned_as_a_family() {
    let stdout = run(
        "integer_local_return",
        r#"
module r1;
use std::float::float;

trait Keep { fn keep_or_zero() -> Self; }

impl Keep for float {
    fn keep_or_zero() -> float {
        let a: integer = integer(self);
        if a == 0 { return a; }
        return a;
    }
}

#[test]
entity T {}
impl T {
    let x: float<32, 23> = float<32, 23>(1.5);
    await 1ns;
    print!("{} {}\n", x.keep_or_zero().is_zero(), real(x.keep_or_zero()));
}
"#,
    );
    assert!(stdout.lines().any(|line| line == "false 1.5"), "{stdout}");
}

/// A hardware loop whose bound is not constant simulates as a procedural
/// process (W-P019 warns it has no RTL form): in a function a concurrent
/// assignment calls, directly in a process, and in a clocked process, in a
/// generic entity; each re-runs when a signal it reads changes.
#[cfg(feature = "llvm")]
#[test]
fn a_non_constant_hardware_loop_simulates() {
    let stdout = run(
        "procedural_loops",
        r#"
module procedural_loops;

fn sum_to(n: integer) -> integer {
    let s: integer = 0;
    for k in 0..n { s = s + k; }
    return s;
}

entity Dut<W: integer> { clk: Bit in, a: unsigned<4> in, y: unsigned<W> out, q: unsigned<W> out, z: unsigned<4> out }
impl<W: integer> Dut<W> {
    y = unsigned<W>(sum_to(integer(a)));
    z = a;
    reg: process {
        if clk.rising() {
            let s: integer = 0;
            for k in 0..integer(a) { s = s + 2; }
            q = unsigned<W>(s);
        }
    }
}

#[test]
entity T {}
impl T {
    let clk: Bit = '0';
    let a: unsigned<4> = 4;
    let y: unsigned<8>; let q: unsigned<8>; let z: unsigned<4>;
    let dut: Dut<8> = { .clk = clk, .a = a, .y = y, .q = q, .z = z };
    await 1ns;
    print!("{} {} {}\n", y, q, z);
    a = 5;
    await 1ns;
    print!("{} {} {}\n", y, q, z);
    clk = '1';
    await 1ns;
    print!("{} {} {}\n", y, q, z);
    a = 2;
    await 1ns;
    print!("{} {} {}\n", y, q, z);
}
"#,
    );
    let lines: Vec<&str> = stdout.lines().filter(|line| !line.is_empty()).collect();
    for expected in ["10 0 4", "15 0 5", "15 12 5", "3 12 2"] {
        assert!(
            lines.contains(&expected),
            "missing `{expected}` in:\n{stdout}"
        );
    }
}

/// The non-constant bound is a warning (W-P019, `non_constant_loop_bound`),
/// not an error: the design still compiles.
#[test]
fn a_non_constant_hardware_loop_bound_warns() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_loop_bound_{}", std::process::id()));
    let source = "module loop_bound;\n\
        fn sum_to(n: integer) -> integer {\n\
            let s: integer = 0;\n\
            for k in 0..n { s = s + k; }\n\
            return s;\n\
        }\n\
        entity Dut { a: unsigned<4> in, y: unsigned<8> out }\n\
        impl Dut { y = unsigned<8>(sum_to(integer(a))); }\n";
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory(dir.join("loop_bound.siox"), source),
            Emit::Metadata,
        ));
    let rendered = compilation.render_diagnostics();
    assert!(
        rendered.contains("warning[W-P019]") && rendered.contains("0..n"),
        "{rendered}"
    );
    assert!(
        compilation.succeeded(),
        "{rendered} {:?}",
        compilation.failure
    );
}

#[test]
/// A generic entity checked on its own has no values for its parameters.
/// Its loops over `N`, its arrays of length `N` and its run-time indices are
/// incomplete, not wrong: no W-P019, no E-P017, no projection failure.
fn a_generic_entity_checks_clean_without_its_parameters() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    let dir = std::env::temp_dir().join(format!("siox_parametric_{}", std::process::id()));
    let source = "module parametric;\n\
        pub entity Pick<N: integer, SHIFT: integer> {\n\
            sel: unsigned<8> in, xs: [unsigned<8>; N] in, y: unsigned<8> out, clk: Bit in\n\
        }\n\
        impl<N: integer, SHIFT: integer> Pick<N, SHIFT> {\n\
            let held: [unsigned<8>; N];\n\
            let index: unsigned<8>;\n\
            index = sel >> SHIFT;\n\
            for i in 0..N - 1 { if clk.rising() { held[i] = xs[i]; } }\n\
            y = if index >= N { 0 } else { held[index] };\n\
        }\n";
    let compilation =
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
            SourceInput::memory(dir.join("parametric.siox"), source),
            Emit::Metadata,
        ));
    let rendered = compilation.render_diagnostics();
    assert!(
        compilation.succeeded() && !rendered.contains("warning") && !rendered.contains("error"),
        "{rendered} {:?}",
        compilation.failure
    );
}

/// The elements of a 64-element step, the most significant first: `bits`
/// with the elements of `set` replaced.
#[cfg(feature = "llvm")]
fn wide_elements(bits: u64, set: &[(u32, char)]) -> Vec<char> {
    (0..64u32)
        .rev()
        .map(|k| {
            set.iter()
                .rev()
                .find(|(at, _)| *at == k)
                .map_or(if bits >> k & 1 == 1 { '1' } else { '0' }, |(_, code)| {
                    *code
                })
        })
        .collect()
}

/// `count_ones`, `leading_zeros`, `trailing_zeros`, `leading_ones` and
/// `trailing_ones` of `elements` as std defines them: only `'1'` is one.
#[cfg(feature = "llvm")]
fn wide_counts(elements: &[char]) -> [usize; 5] {
    let one = |code: &&char| **code == '1';
    let from_low = || elements.iter().rev();
    [
        elements.iter().filter(one).count(),
        elements.iter().take_while(|code| !one(code)).count(),
        from_low().take_while(|code| !one(code)).count(),
        elements.iter().take_while(one).count(),
        from_low().take_while(one).count(),
    ]
}

/// The bit counts of 64-element vectors, and a loop of their shape written
/// out (a flag that ends the count at the first `'1'`), compile in a moment
/// and agree in both engines. Each step of such a loop chooses between two
/// values that both lead to the step before; hardware's check of which
/// values it can lower walked every path through that chain, twice as many
/// per element, and 64 elements did not compile in ten minutes.
#[cfg(feature = "llvm")]
#[test]
fn bit_counts_of_64_elements_compile_in_a_moment() {
    let steps: [(u64, &[(u32, char)]); 6] = [
        (0, &[]),
        (u64::MAX, &[]),
        (0x0000_0100_0000_8000, &[]),
        (0xF000_0000_0000_000F, &[(62, 'H'), (1, 'X')]),
        (0x00FF_0000_0000_FF00, &[(55, 'U'), (8, 'L'), (40, 'Z')]),
        (0x8000_0000_0000_0001, &[(63, '-'), (0, 'W')]),
    ];
    let mut body = String::new();
    let mut expected = Vec::new();
    for (n, (bits, set)) in steps.iter().enumerate() {
        body.push_str(&format!("        a = {bits};\n"));
        for (at, code) in *set {
            body.push_str(&format!("        a[{at}] = '{code}';\n"));
        }
        body.push_str(&format!(
            "        for k in 0..63 {{ s[k] = a[k]; }}\n\
             \x20       await 1ns;\n\
             \x20       print!(\"hw{n} {{}} {{}} {{}} {{}} {{}} {{}} {{}} {{}}\", co, lz, tz, lo, to, f, slz, sto);\n\
             \x20       print!(\"tb{n} {{}} {{}} {{}} {{}} {{}} {{}} {{}} {{}}\", a.count_ones(), a.leading_zeros(),\n\
             \x20           a.trailing_zeros(), a.leading_ones(), a.trailing_ones(), first_one(a),\n\
             \x20           s.leading_zeros(), s.trailing_ones());\n"
        ));
        let [co, lz, tz, lo, to] = wide_counts(&wide_elements(*bits, set));
        let row = format!("{co} {lz} {tz} {lo} {to} {lz} {lz} {to}");
        expected.push(format!("hw{n} {row}"));
        expected.push(format!("tb{n} {row}"));
    }
    let source = format!(
        r#"
module wide_counts;
fn first_one(v: unsigned) -> integer {{
    let n: integer = 0;
    let done: Bool = false;
    for i in v::left..v::right {{ if v[i] == '1' {{ done = true; }} else if not done {{ n = n + 1; }} }}
    return n;
}}
entity Dut {{ a: unsigned<64> in, s: signed<64> in, co: integer out, lz: integer out,
    tz: integer out, lo: integer out, to: integer out, f: integer out, slz: integer out,
    sto: integer out }}
impl Dut {{
    co = a.count_ones(); lz = a.leading_zeros(); tz = a.trailing_zeros();
    lo = a.leading_ones(); to = a.trailing_ones(); f = first_one(a);
    slz = s.leading_zeros(); sto = s.trailing_ones();
}}
#[test] entity T {{}}
impl T {{
    let a: unsigned<64> = 0; let s: signed<64> = 0;
    let co: integer; let lz: integer; let tz: integer; let lo: integer; let to: integer;
    let f: integer; let slz: integer; let sto: integer;
    let d: Dut = {{ .a = a, .s = s, .co = co, .lz = lz, .tz = tz, .lo = lo, .to = to,
        .f = f, .slz = slz, .sto = sto }};
    check: process {{
{body}    }}
}}
"#
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(run("wide_counts", &source)));
    // Debug builds take seconds; the exponential walk took past ten minutes.
    let stdout = receiver
        .recv_timeout(std::time::Duration::from_secs(120))
        .expect("64-element bit counts compile and run within two minutes");
    for line in expected {
        assert!(
            stdout.lines().any(|printed| printed == line),
            "missing `{line}` in:\n{stdout}"
        );
    }
}

/// What the compiler emits for one bit count of `unsigned<width>`: the
/// values the design computes it from, and the instructions of its hardware
/// processes as emitted for LLVM, before LLVM's own passes.
#[cfg(feature = "llvm")]
fn emitted(width: u32, method: &'static str) -> (usize, usize) {
    // Lowering a vector's unknown elements recurses per element.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || emitted_on_this_thread(width, method))
        .unwrap()
        .join()
        .unwrap()
}

#[cfg(feature = "llvm")]
fn emitted_on_this_thread(width: u32, method: &str) -> (usize, usize) {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
    // The testbench gives `a` unknown elements, which the count must skip.
    let source = format!(
        "module counts;\nuse std::bits::unsigned;\nuse std::logic::Logic;\n\
         entity E {{ a: unsigned<{width}> in, n: integer out }}\n\
         impl E {{ n = a.{method}(); }}\n\
         #[test] entity T {{}}\n\
         impl T {{ let a: unsigned<{width}>; let n: integer; let e: E = {{ .a = a, .n = n }};\n\
         run: process {{ a[0] = 'X'; await 1ns; }} }}\n"
    );
    let name = format!("{method}{width}");
    let dir = std::env::temp_dir().join(format!("siox_bit_counts_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let request = CompileRequest::new(
        SourceInput::memory(dir.join(format!("{name}.siox")), &source),
        Emit::LlvmIr,
    )
    .with_output(dir.join(&name))
    // The evaluator's driver graph, kept for comparison: as processes the
    // count is ~300 instructions whatever the width, std's loops kept as
    // loops rather than unrolled and folded.
    .with_hardware_processes(false);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let design = compilation.design.expect("a design");
    let mut seen = std::collections::HashSet::new();
    let mut pending: Vec<_> = design
        .drivers
        .iter()
        .map(|driver| match &driver.expr {
            siox::ir::Expr::Canonical { value, .. } => *value,
            other => panic!("{other:?}"),
        })
        .collect();
    while let Some(value) = pending.pop() {
        if seen.insert(value) {
            let kind = &design.process_ir.values[value.0 as usize].kind;
            siox::ir::for_each_process_value_dependency(kind, |value| pending.push(value));
        }
    }
    let ir = siox::llvm::emit_module_ir(&design).unwrap();
    let mut inside = false;
    let mut instructions = 0;
    for line in ir.lines() {
        if line.starts_with("define") {
            inside = line.contains("@sx.process.") && !line.contains("@sx.process.stage");
        } else if line.starts_with('}') {
            inside = false;
        } else if inside && line.starts_with("  ") {
            instructions += 1;
        }
    }
    (seen.len(), instructions)
}

/// Each bit count is a few operations on the vector's words, as emitted
/// and not only once LLVM is done: its elements are found in one loop that
/// becomes word operations, and counted in as many steps as the length has
/// bits.
#[cfg(feature = "llvm")]
#[test]
fn bit_counts_emit_a_few_word_operations() {
    for method in [
        "count_ones",
        "leading_zeros",
        "trailing_zeros",
        "leading_ones",
        "trailing_ones",
    ] {
        let narrow = emitted(8, method);
        let wide = emitted(64, method);
        eprintln!("{method}: {narrow:?} {wide:?}");
        // Eight times the elements, under twice the size: what grows is the
        // constant masks, one doubling step per bit of the length.
        // The values include one boundary per typed local, which emits nothing.
        assert!(wide.0 <= 240 && wide.1 <= 70, "{method}: {wide:?}");
        assert!(
            wide.0 < 2 * narrow.0 && wide.1 < 2 * narrow.1,
            "{method}: {narrow:?} at 8 bits, {wide:?} at 64"
        );
    }
}
