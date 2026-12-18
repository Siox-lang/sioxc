//! An array of vectors is one signal, each element in a field of it: its
//! value plane, then its companion (`docs/proposals/packed-storage.md`, step
//! 6). Its elements still read, write, hold, resolve and connect as signals of
//! their own, in either engine, and the debugger and waves show them as digits.
//! Each expected line is worked out here from the elements, never from another
//! form of the same design.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;
use std::process::Command;

/// A directory with the test executable `test` of `source`.
fn build(name: &str, source: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_composites_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test")),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    dir
}

/// The lines the testbench prints, without the quotes of its characters.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir = build(name, source);
    let output = Command::new(dir.join("test")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {text}");
    let lines = text.lines().filter_map(|line| line.strip_prefix("| "));
    lines.map(|line| line.replace('\'', "")).collect()
}

/// A register file read and written at a runtime index and at a constant one,
/// in hardware and in a testbench, gives the same elements.
#[test]
fn engines_agree_on_element_reads_and_writes() {
    let printed = run(
        "engines",
        r#"module t;
use std::bits::unsigned;
entity E {
    clk: Logic in, i: unsigned<2> in, d: unsigned<8> in,
    q: unsigned<8> out, c: unsigned<8> out, all: [unsigned<8>; 4] out
}
impl E {
    let mem: [unsigned<8>; 4] = [1, 2, 3, 4];
    if clk.rising() { mem[i] = d; mem[3] = mem[0] + 1; }
    q = mem[i];
    c = mem[2];
    all = mem;
}
#[test]
entity T {}
impl T {
    let clk: Logic = '0'; let i: unsigned<2> = 0; let d: unsigned<8> = 0;
    let q: unsigned<8>; let c: unsigned<8>; let all: [unsigned<8>; 4];
    let e: E = { .clk = clk, .i = i, .d = d, .q = q, .c = c, .all = all };
    run: process {
        let mem: [unsigned<8>; 4] = [1, 2, 3, 4];
        await 1ns;
        print!("| {} {} {} {} {} {}", q, c, all[0], all[1], all[2], all[3]);
        print!("| {} {} {} {} {} {}", mem[i], mem[2], mem[0], mem[1], mem[2], mem[3]);
        for k in 0..2 {
            i = unsigned<2>(k); d = unsigned<8>(10 * k + 7);
            await 1ns; clk = '1'; await 1ns; clk = '0';
            mem[i] = d; mem[3] = mem[0] + 1;
        }
        await 1ns;
        print!("| {} {} {} {} {} {}", q, c, all[0], all[1], all[2], all[3]);
        print!("| {} {} {} {} {} {}", mem[i], mem[2], mem[0], mem[1], mem[2], mem[3]);
    }
}
"#,
    );
    // Writes 7, 17 and 27 at 0, 1 and 2; the register's `mem[3]` reads the
    // old `mem[0]` (1, then 7), the process's the new one (7): 8 both ways.
    assert_eq!(
        printed,
        [
            "1 3 1 2 3 4",
            "1 3 1 2 3 4",
            "27 27 7 17 27 8",
            "27 27 7 17 27 8"
        ]
    );
}

/// Each element keeps its own metavalues, through a runtime write too. An
/// element no write reaches holds what it had, as a signal of its own does.
#[test]
fn metavalues_survive_per_element() {
    let printed = run(
        "metavalues",
        r#"module t;
use std::bits::unsigned;
entity E { i: unsigned<2> in, d: unsigned<4> in, all: [unsigned<4>; 4] out }
impl E {
    let mem: [unsigned<4>; 4] = ["1XZ0", "UWLH", "0000", "----"];
    mem[i] = d;
    all = mem;
}
#[test]
entity T {}
impl T {
    let i: unsigned<2> = 2; let d: unsigned<4> = "Z01X";
    let all: [unsigned<4>; 4];
    let e: E = { .i = i, .d = d, .all = all };
    run: process {
        let mem: [unsigned<4>; 4] = ["1XZ0", "UWLH", "0000", "----"];
        mem[i] = d;
        await 1ns;
        for k in 0..3 {
            print!("| {}{}{}{} {}{}{}{}", all[k][3], all[k][2], all[k][1], all[k][0], mem[k][3], mem[k][2], mem[k][1], mem[k][0]);
        }
        i = 1; d = "0110";
        mem = ["1XZ0", "UWLH", "0000", "----"];
        mem[i] = d;
        await 1ns;
        for k in 0..3 {
            print!("| {}{}{}{} {}{}{}{}", all[k][3], all[k][2], all[k][1], all[k][0], mem[k][3], mem[k][2], mem[k][1], mem[k][0]);
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "1XZ0 1XZ0",
            "UWLH UWLH",
            "Z01X Z01X",
            "---- ----",
            "1XZ0 1XZ0",
            "0110 0110",
            // The hardware's `mem[2]` is no longer written: it holds `Z01X`.
            // The process wrote its whole local again.
            "Z01X 0000",
            "---- ----",
        ]
    );
}

/// Elements written by different processes or statements are different
/// signals' writers: none conflicts with another. Ports and assignments meet
/// by position, whatever the labels.
#[test]
fn elements_have_their_own_writers_and_meet_by_position() {
    let printed = run(
        "writers",
        r#"module t;
use std::bits::unsigned;
entity Child { a: [unsigned<4>; 3..1] in, b: [unsigned<4>; 1..3] out }
impl Child { b = a; }
entity E { clk: Logic in, x: unsigned<4> in, y: unsigned<4> in, ins: [unsigned<4>; 0..2] in, outs: [unsigned<4>; 2..0] out, m: [unsigned<4>; 2] out, r: [unsigned<4>; 2] out }
impl E {
    m[0] = x;
    let c: Child = { .a = ins, .b = outs };
}
impl E { m[1] = y; }
impl E { if clk.rising() { r[0] = x; } }
impl E { if clk.rising() { r[1] = y; } }
#[test]
entity T {}
impl T {
    let clk: Logic = '0';
    let x: unsigned<4> = "1X01"; let y: unsigned<4> = "Z010";
    let ins: [unsigned<4>; 0..2] = [1, 2, 3];
    let outs: [unsigned<4>; 2..0];
    let m: [unsigned<4>; 2]; let r: [unsigned<4>; 2];
    let e: E = { .clk = clk, .x = x, .y = y, .ins = ins, .outs = outs, .m = m, .r = r };
    first: process { await 1ns; ins[0] = 9; await 1ns; clk = '1'; await 1ns; }
    second: process { await 1ns; ins[2] = "X1Z0"; await 2ns; }
    check: process {
        await 2ns;
        print!("| {} {} {}{}{}{}", outs[2], outs[1], outs[0][3], outs[0][2], outs[0][1], outs[0][0]);
        await 1ns;
        print!("| {}{}{}{} {}{}{}{}", m[0][3], m[0][2], m[0][1], m[0][0], m[1][3], m[1][2], m[1][1], m[1][0]);
        print!("| {}{}{}{} {}{}{}{}", r[0][3], r[0][2], r[0][1], r[0][0], r[1][3], r[1][2], r[1][1], r[1][0]);
    }
}
"#,
    );
    // `ins[0..2]` is `a[3..1]` is `b[1..3]` is `outs[2..0]`, first to first.
    assert_eq!(printed, ["9 2 X1Z0", "1X01 Z010", "1X01 Z010"]);
}

/// Drivers of the same elements resolve element by element, digit by digit,
/// as separate signals' drivers do; an element only one of them drives is
/// that one's.
#[test]
fn contested_elements_resolve_one_by_one() {
    let printed = run(
        "resolution",
        r#"module t;
use std::bits::unsigned;
entity Dut { a: [unsigned<4>; 2] in, en: Bit in, y: [unsigned<4>; 2] out }
impl Dut { y = not a; }
impl Dut { y = if en == '1' { ["0101", "1111"] } else { ["ZZZZ", "ZZZZ"] }; }
entity Two { a: [unsigned<4>; 2] in, y: [unsigned<4>; 2] out }
impl Two {
    p: process { y[0] = a[0]; }
    q: process { y[0] = "Z1Z0"; y[1] = a[1]; }
}
#[test] entity Test {}
impl Test {
    let a: [unsigned<4>; 2] = ["0011", "1X0Z"]; let en: Bit = '0';
    let dut: Dut = { .a = a, .en = en };
    let two: Two = { .a = a };
    process {
        await 1ns;
        print!("| {}{}{}{} {}{}{}{}", dut.y[0][3], dut.y[0][2], dut.y[0][1], dut.y[0][0], dut.y[1][3], dut.y[1][2], dut.y[1][1], dut.y[1][0]);
        print!("| {}{}{}{} {}{}{}{}", two.y[0][3], two.y[0][2], two.y[0][1], two.y[0][0], two.y[1][3], two.y[1][2], two.y[1][1], two.y[1][0]);
        en = '1'; await 1ns;
        print!("| {}{}{}{} {}{}{}{}", dut.y[0][3], dut.y[0][2], dut.y[0][1], dut.y[0][0], dut.y[1][3], dut.y[1][2], dut.y[1][1], dut.y[1][0]);
    }
}
"#,
    );
    // `not "0011"` is 1100 and `not "1X0Z"` 0X1X beside Z; 0011 meets Z1Z0
    // as 0X1X; 1100 meets 0101 as X10X, and 0X1X meets 1111 as XX1X.
    assert_eq!(printed, ["1100 0X1X", "0X1X 1X0Z", "X10X XX1X"]);
}

/// A local array of vectors in hardware, written at runtime indices, whole
/// elements and parts of them, keeps the digits written.
#[test]
fn hardware_locals_write_elements_and_their_parts() {
    let printed = run(
        "locals",
        r#"module t;
use std::bits::unsigned;
entity E { enable: Bit in, row: integer in, col: integer in, a: unsigned<8> in, y: unsigned<8> out, z: unsigned<4> out }
impl E {
    if enable == '1' {
        let matrix: [[unsigned<8>; 2]; 2] = [[1, 2], [3, 4]];
        matrix[row][col] = a;
        y = matrix[row][col] + matrix[0][1];
        let flat: [unsigned<4>; 2] = ["1XZ0", "0000"];
        flat[col] = "Z1X0";
        flat[1] = "0110";
        z = flat[0];
    } else { y = 0; z = 0; }
}
entity Top { x: unsigned<4> in, i: integer in, a_read: unsigned<4> out, whole: unsigned<8> out, other: unsigned<8> out, z: unsigned<4> out }
impl Top {
    process {
        let tarr: [unsigned<8>; 2] = [0xAA, 0x55];
        a_read = tarr[1][7..4];
        tarr[1][7..4] = x;
        tarr[i][3..0] = "1XZ0";
        whole = tarr[1];
        other = tarr[0];
        z = tarr[0][3..0];
    }
}
#[test]
entity T {}
impl T {
    let enable: Bit = '1'; let row: integer = 1; let col: integer = 0; let a: unsigned<8> = 50;
    let y: unsigned<8>; let z: unsigned<4>;
    let e: E = { .enable = enable, .row = row, .col = col, .a = a, .y = y, .z = z };
    let x: unsigned<4> = 0xC; let i: integer = 0;
    let top: Top = { .x = x, .i = i };
    process {
        await 1ns;
        print!("| {} {}{}{}{}", y, z[3], z[2], z[1], z[0]);
        print!("| {:x} {:x} {:x} {}{}{}{}", top.a_read, top.whole, top.other[7..4], top.z[3], top.z[2], top.z[1], top.z[0]);
        col = 1; await 1ns;
        print!("| {} {}{}{}{}", y, z[3], z[2], z[1], z[0]);
    }
}
"#,
    );
    // 50 at [1][0], then at [1][1], plus [0][1], which is 2.
    assert_eq!(printed, ["52 Z1X0", "5 c5 a 1XZ0", "52 1XZ0"]);
}

/// The signals an array of vectors makes: one, as wide as its fields. A field
/// holds a vector of digits with metavalues in four bits a digit, a power of
/// two up to 64 bits wide and whole 64-bit words above that; a vector of bits
/// in its own width.
#[test]
fn an_array_of_vectors_is_one_signal() {
    let source = r#"module t;
use std::bits::unsigned;
use std::logic::Bit;
struct W([Bit]);
struct P { pub x: unsigned<3>, pub f: Bit }
entity E {
    i: integer<0..3> in, v: unsigned<8> in, s: Bit in, y: unsigned<8> out, q: P out,
    wide: [unsigned<128>; 2] out, bits: [W<8>; 4] out
}
impl E {
    let mem: [unsigned<8>; 4];
    let ps: [P; 2];
    mem[i] = v;
    ps[0] = P { .x = unsigned<3>(v), .f = s };
    y = mem[i];
    q = ps[0];
    wide[0] = 5; wide[1] = 6;
    bits[0] = W(x"01"); bits[1] = W(x"02"); bits[2] = W(x"03"); bits[3] = W(x"04");
}
"#;
    let mut request = CompileRequest::new(SourceInput::memory("signals.siox", source), Emit::Ir);
    request.output = None;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    let design = compilation.design.expect("a design");
    let width = |path: &str| {
        let signal = design.signals.iter().find(|signal| signal.path == path);
        signal.map(|signal| signal.width)
    };
    // 8 digits and their 24-bit companion: 32 bits, four times.
    assert_eq!(width("E.mem"), Some(128));
    // 128 digits and 384 companion bits: 512, twice.
    assert_eq!(width("E.wide"), Some(1024));
    assert_eq!(width("E.bits"), Some(32));
    assert_eq!(width("E.mem[0]"), None);
    let paths = |prefix: &str| {
        (design.signals.iter())
            .filter(|signal| signal.path.starts_with(prefix))
            .count()
    };
    assert_eq!(paths("E.mem"), 1);
    // A runtime index writes the one signal, with one driver.
    let mem = design
        .signals
        .iter()
        .position(|signal| signal.path == "E.mem");
    let writers = design
        .drivers
        .iter()
        .filter(|driver| Some(driver.target.0 as usize) == mem);
    assert_eq!(writers.count(), 1);
}

/// A waveform shows each element under its label, by its digits.
#[test]
fn waveforms_show_the_elements_as_digits() {
    let dir = build(
        "waves",
        r#"module t;
use std::bits::unsigned;
entity E { i: unsigned<2> in, d: unsigned<4> in, all: [unsigned<4>; 4] out }
impl E {
    let mem: [unsigned<4>; 4] = ["1XZ0", "0000", "0000", "0101"];
    mem[i] = d;
    all = mem;
}
#[test] entity T {}
impl T {
    let i: unsigned<2> = 2; let d: unsigned<4> = "Z01X";
    let all: [unsigned<4>; 4];
    let e: E = { .i = i, .d = d, .all = all };
    run: process { await 1ns; d = "0110"; await 1ns; }
}
"#,
    );
    let wave = dir.join("waves.vcd");
    let status = Command::new(dir.join("test")).arg("-o").arg(&wave).output();
    assert!(status.unwrap().status.success());
    let text = std::fs::read_to_string(wave).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    // The changes of the variable declared `$var wire 4 <id> <name> $end`.
    let changes = |name: &str| {
        let named = format!(" {name} $end");
        let mut found = (text.lines())
            .filter(|line| line.starts_with("$var wire 4 ") && line.ends_with(&named));
        let (Some(line), None) = (found.next(), found.next()) else {
            panic!("not one {name}: {text}");
        };
        let id = line.split_whitespace().nth(3).unwrap().to_string();
        let values = text.lines().filter_map(|line| {
            let (value, of) = line.split_once(' ')?;
            (of == id).then(|| value.trim_start_matches('b').to_string())
        });
        values.collect::<Vec<_>>()
    };
    assert_eq!(changes("all[0]"), ["1xz0"]);
    assert_eq!(changes("all[1]"), ["0000"]);
    assert_eq!(changes("all[2]"), ["z01x", "0110"]);
    assert_eq!(changes("all[3]"), ["0101"]);
}
