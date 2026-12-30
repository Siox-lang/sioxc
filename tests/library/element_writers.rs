//! Elements of one packed vector, each with a writer, a reader or an event of
//! its own, behave as signals of their own do. Every expected line was printed
//! by the compiler that gave each element of `[Bit; 8]` its own signal.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// The lines the testbench prints with a vector written as `vector`, and the
/// warnings about loops.
fn run(name: &str, vector: &str, element: &str, body: &str) -> (Vec<String>, usize) {
    let source = format!(
        "module {name};\nuse std::logic::{{Bit, Logic, ClockLike}};\nuse std::bits::unsigned;\n\
         #[vector] struct Bits([Bit]);\n{}",
        body.replace("VEC", vector).replace("ELEM", element)
    );
    let form = vector.replace(|c: char| !c.is_alphanumeric(), "");
    let dir = std::env::temp_dir().join(format!("siox_{name}_{form}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let executable = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&executable),
    );
    let report = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{vector}: {report}");
    let output = Command::new(&executable).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(
        output.status.success(),
        "{vector}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let printed = (String::from_utf8_lossy(&output.stdout).lines())
        .filter_map(|line| Some(line.strip_prefix("| ")?.replace('\'', "")))
        .collect();
    (printed, report.matches("W-P010").count())
}

/// `[Bit; 8]`, a packed vector of `Bit` and one whose elements have unknowns.
fn every_form(name: &str, body: &str, expected: &[&str]) {
    for (vector, element) in [
        ("[Bit; 8]", "Bit"),
        ("Bits<8>", "Bit"),
        ("unsigned<8>", "Logic"),
    ] {
        let (printed, loops) = run(name, vector, element, body);
        assert_eq!(printed, expected, "{vector}");
        assert_eq!(loops, 0, "{vector} has no loop");
    }
}

/// An instance for each element, processes with an element each on either edge,
/// and clocked elements beside continuous ones.
#[test]
fn separate_elements_have_separate_writers() {
    every_form(
        "writers",
        r#"entity Inv { a: ELEM in, y: ELEM out }
impl Inv { y = not a; }
entity E {
    clk: Bit in, a: VEC in, v: ELEM in,
    inst: VEC out, procs: VEC out, mixed: VEC out, gen: VEC out
}
impl E {
    for i in 0..7 { let s: Inv = { .a = a[i], .y = inst[i] }; }
    p0: process { if clk.rising() { procs[0] = v; } }
    p1: process { if clk.rising() { procs[2..1] = a[2..1]; } }
    p2: process { if clk.falling() { procs[3] = v; } }
    procs[7..4] = a[3..0];
    mixed[0] = v; mixed[3..2] = a[3..2]; mixed[7..5] = a[7..5];
    p3: process { mixed[1] = a[6]; if clk.rising() { mixed[4] = a[4]; } }
    for i in 0..7 { if clk.rising() { gen[i] = a[7 - i]; } }
}
#[test]
entity T {}
impl T {
    let clk: Bit = '0'; let a: VEC; let v: ELEM;
    let inst: VEC; let procs: VEC; let mixed: VEC; let gen: VEC;
    let e: E = {
        .clk = clk, .a = a, .v = v, .inst = inst, .procs = procs, .mixed = mixed, .gen = gen
    };
    run: process {
        for i in 0..7 { a[i] = '0'; } v = '0'; await 1ns;
        clk = '1'; await 1ns; clk = '0'; await 1ns;
        for step in 0..3 {
            a[step] = '1'; a[7 - step] = '1'; v = if step == 2 { '0' } else { '1' }; await 1ns;
            print!("| {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{}", inst[0], inst[1], inst[2], inst[3], inst[4], inst[5], inst[6], inst[7], procs[0], procs[1], procs[2], procs[3], procs[4], procs[5], procs[6], procs[7], mixed[0], mixed[1], mixed[2], mixed[3], mixed[4], mixed[5], mixed[6], mixed[7], gen[0], gen[1], gen[2], gen[3], gen[4], gen[5], gen[6], gen[7]);
            clk = not clk; await 1ns;
            print!("| {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{}", inst[0], inst[1], inst[2], inst[3], inst[4], inst[5], inst[6], inst[7], procs[0], procs[1], procs[2], procs[3], procs[4], procs[5], procs[6], procs[7], mixed[0], mixed[1], mixed[2], mixed[3], mixed[4], mixed[5], mixed[6], mixed[7], gen[0], gen[1], gen[2], gen[3], gen[4], gen[5], gen[6], gen[7]);
        }
    }
}
"#,
        &[
            "01111110 00001000 10000001 00000000",
            "01111110 10001000 10000001 10000001",
            "00111100 10001100 11000011 10000001",
            "00111100 10011100 11000011 10000001",
            "00011000 10011110 01100111 10000001",
            "00011000 01111110 01100111 11100111",
            "00000000 01111111 11110111 11100111",
            "00000000 01111111 11110111 11100111",
        ],
    );
}

/// Elements that feed one another, through instances or a process, are no loop.
#[test]
fn an_element_may_depend_on_another() {
    every_form(
        "chains",
        r#"entity Adder { a: ELEM in, b: ELEM in, ci: ELEM in, s: ELEM out, co: ELEM out }
impl Adder { s = (a xor b) xor ci; co = (a and b) or (ci and (a xor b)); }
entity E { a: VEC in, b: VEC in, s: VEC out, c: VEC out, x: VEC out, p: VEC out, r: VEC out }
impl E {
    let g: ELEM;
    let first: Adder = { .a = a[0], .b = b[0], .ci = '0', .s = s[0], .co = c[0] };
    for i in 1..7 {
        let next: Adder = { .a = a[i], .b = b[i], .ci = c[i - 1], .s = s[i], .co = c[i] };
    }
    x[0] = a[0]; for i in 1..7 { x[i] = x[i - 1] xor a[i]; }
    process {
        p[7] = a[7];
        for i in 1..7 {
            if b[i] == '1' { p[7 - i] = p[8 - i] xor a[7 - i]; } else { p[7 - i] = '0'; }
        }
    }
    g = r[2]; r[0] = a[0]; r[2..1] = a[2..1]; r[3] = not g; r[7..4] = r[3..0];
}
#[test]
entity T {}
impl T {
    let a: VEC; let b: VEC; let s: VEC; let c: VEC; let x: VEC; let p: VEC; let r: VEC;
    let e: E = { .a = a, .b = b, .s = s, .c = c, .x = x, .p = p, .r = r };
    run: process {
        for i in 0..7 { a[i] = '0'; b[i] = '0'; } await 1ns;
        for k in 0..5 {
            a[(k * 3) % 8] = '1'; a[(k * 5 + 1) % 8] = if k % 2 == 0 { '0' } else { '1' };
            b[(k * 5) % 8] = if k % 3 == 0 { '0' } else { '1' }; await 1ns;
            print!("| {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{}", s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], x[0], x[1], x[2], x[3], x[4], x[5], x[6], x[7], p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]);
        }
    }
}
"#,
        &[
            "10000000 00000000 11111111 00000000 10011001",
            "10010110 00000000 11100011 00000000 10011001",
            "10100110 00000000 11111100 00000000 10011001",
            "11100110 00000000 10000011 00000000 11011101",
            "11100001 00001110 10001100 00000000 11011101",
            "10110000 01101111 10110010 00100001 11101110",
        ],
    );
}

/// An event on one element is not one on its neighbours.
#[test]
fn an_element_has_its_own_events() {
    every_form(
        "edges",
        r#"entity Register { clk: ELEM in, d: ELEM in, q: ELEM out }
impl Register { if clk.rising() { q = d; } }
entity E { c: VEC in, d: VEC in, q: VEC out, r: VEC out, w: VEC out, n: integer out }
impl E {
    for i in 0..7 { if c[i].rising() { q[i] = d[i]; } }
    for i in 0..7 { let x: Register = { .clk = c[i], .d = d[i], .q = r[i] }; }
    for i in 0..7 { if c[i]::event and c[i]::old == '1' { w[i] = not c[i]; } }
    if c[2]::event { n = n + 1; }
}
#[test]
entity T {}
impl T {
    let c: VEC = "00000000"; let d: VEC; let q: VEC; let r: VEC; let w: VEC; let n: integer;
    let e: E = { .c = c, .d = d, .q = q, .r = r, .w = w, .n = n };
    run: process {
        for i in 0..7 { c[i] = '1'; d[i] = '0'; } await 1ns;
        for i in 0..7 { c[i] = '0'; } await 1ns;
        for i in 0..7 { c[i] = '1'; } await 1ns;
        for k in 0..11 {
            // The data changes after the clock's edge, not with it: written in one
            // delta cycle the register would take the new data, as in VHDL.
            c[(k * 3) % 8] = not c[(k * 3) % 8]; await 1ns;
            d[(k * 5) % 8] = not d[(k * 5) % 8]; await 1ns;
            print!("| {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}", q[0], q[1], q[2], q[3], q[4], q[5], q[6], q[7], r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7], n);
        }
    }
}
"#,
        &[
            "00000000 00000000 11111111 3",
            "00000000 00000000 11111111 3",
            "00000000 00000000 11111111 3",
            "00000000 00000000 11111111 3",
            "00000000 00000000 11111111 3",
            "00000000 00000000 11111111 3",
            "00000000 00000000 11111111 4",
            "00000000 00000000 11111111 4",
            "10000000 10000000 11111111 4",
            "10010000 10010000 11111111 4",
            "10010010 10010010 11111111 4",
            "11010010 11010010 11111111 4",
        ],
    );
}

/// An element nothing writes keeps its value while others are written. Where
/// drivers resolve, a vector lets go of it instead, so `unsigned` is not here.
#[test]
fn an_unwritten_element_keeps_its_value() {
    let body = r#"entity E { s: integer in, a: VEC in, y: VEC out, z: VEC out, q: VEC out }
impl E {
    process { if s == 0 { y[0] = a[0]; } if s == 1 { y[1] = a[1]; } y[2] = a[2]; }
    process { if s == 0 { z = a; } if s == 1 { z[1] = a[1]; } }
    process { q[s] = a[0]; }
}
#[test]
entity T {}
impl T {
    let s: integer = 0; let a: VEC; let y: VEC; let z: VEC; let q: VEC;
    let e: E = { .s = s, .a = a, .y = y, .z = z, .q = q };
    run: process {
        for i in 0..7 { a[i] = '1'; } await 1ns;
        for k in 0..5 {
            s = k % 3; await 1ns; a[k % 3] = if k % 2 == 0 { '0' } else { '1' }; await 1ns;
            print!("| {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{} {}{}{}{}{}{}{}{}", y[0], y[1], y[2], y[3], y[4], y[5], y[6], y[7], z[0], z[1], z[2], z[3], z[4], z[5], z[6], z[7], q[0], q[1], q[2], q[3], q[4], q[5], q[6], q[7]);
        }
    }
}
"#;
    for vector in ["[Bit; 8]", "Bits<8>"] {
        let (printed, _) = run("latches", vector, "Bit", body);
        assert_eq!(
            printed,
            [
                "00100000 01111111 00000000",
                "01100000 01111111 00000000",
                "01000000 01111111 00000000",
                "11000000 11011111 10000000",
                "10000000 10011111 11000000",
                "10100000 10011111 11100000",
            ],
            "{vector}"
        );
    }
}

/// Two processes clock a half each, one of them only when enabled.
#[test]
fn two_processes_clock_a_half_each() {
    let body = r#"entity E { clk: Bit in, en: Bit in, a: unsigned<4> in, b: unsigned<4> in, s: VEC out }
impl E {
    let v: VEC = 0;
    pa: process { if clk.rising() { v[3..0] = a; } }
    pb: process { if clk.rising() { if en == '1' { v[7..4] = b; } } }
    s = v;
}
#[test]
entity T {}
impl T {
    let clk: Bit = '0'; let en: Bit = '0';
    let a: unsigned<4> = 0; let b: unsigned<4> = 0; let s: VEC;
    let e: E = { .clk = clk, .en = en, .a = a, .b = b, .s = s };
    run: process {
        await 1ns;
        for k in 0..7 {
            a = k + 1; b = 9 - k; en = if k % 3 == 1 { '1' } else { '0' }; await 1ns;
            clk = '1'; await 1ns; clk = '0'; await 1ns;
            print!("| {}", s);
        }
    }
}
"#;
    // By hand: the low half is always k + 1, the high one 9 - k after the
    // last step whose k is 1, 4 or 7.
    let expected: Vec<String> = (0..8)
        .map(|k| {
            let high = [0, 8, 8, 8, 5, 5, 5, 2][k];
            (high * 16 + k + 1).to_string()
        })
        .collect();
    let (printed, _) = run("halves", "unsigned<8>", "Logic", body);
    assert_eq!(printed, expected);
}
