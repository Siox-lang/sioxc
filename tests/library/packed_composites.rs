//! An array of vectors or structs is one signal, each element in a field of
//! it: a vector's value plane, then its companion, and a struct's fields in
//! turn. Its elements still read,
//! write, hold, resolve and connect as signals of their own, in either engine,
//! and the debugger and waves show them as digits. Each expected line is
//! worked out here from the elements, never from another form of the same
//! design.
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
        // `i` and `d` are signals: the process reads them after a wait.
        await 1ns;
        mem = ["1XZ0", "UWLH", "0000", "----"];
        mem[i] = d;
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
#[vector]
struct W([Bit]);
struct P { pub x: unsigned<3>, pub f: Bit }
struct B { pub s: Bit, pub r: Bit }
view Req for B { s out, r in }
entity E {
    i: integer<0..3> in, v: unsigned<8> in, s: Bit in, y: unsigned<8> out, q: P out,
    wide: [unsigned<128>; 2] out, bits: [W<8>; 4] out, bus: [B; 2] Req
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
    bus[0].s = s; bus[1].s = s;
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
    // An array of structs too: three digits and their nine-bit companion, then
    // a bit, in a 16-bit field.
    assert_eq!(width("E.ps"), Some(32));
    assert_eq!(paths("E.ps"), 1);
    // A view gives each field of each element its own direction: a signal
    // per leaf.
    assert_eq!(paths("E.bus"), 4);
    // A runtime index writes the one signal, in one process.
    let mem = design
        .signals
        .iter()
        .position(|signal| signal.path == "E.mem");
    let writers = (design.procedural_items.iter())
        .filter(|item| (item.writes.iter()).any(|signal| Some(signal.0 as usize) == mem));
    assert_eq!(writers.count(), 1);
}

/// An array of structs, one with a struct in it, read and written by element
/// and by field at a runtime index and at a constant one, in hardware and in
/// a testbench, gives the same fields: a vector's metavalues, a character, a
/// number, and the whole element read into a struct.
#[test]
fn engines_agree_on_struct_elements_and_their_fields() {
    let printed = run(
        "structs",
        r#"module t;
use std::bits::unsigned;
struct In { pub a: unsigned<4>, pub n: integer }
struct P { pub x: unsigned<4>, pub tag: Char, pub inner: In }
entity E {
    clk: Logic in, i: integer in, d: unsigned<4> in,
    q: P out, x: unsigned<4> out, n: integer out, all: [P; 3] out
}
impl E {
    let ps: [P; 3] = [
        { .x = "1XZ0", .tag = 'a', .inner = { .a = 1, .n = 10 } },
        { .x = 2, .tag = 'b', .inner = { .a = 2, .n = 20 } },
        { .x = 3, .tag = 'c', .inner = { .a = 3, .n = 30 } }
    ];
    if clk.rising() { ps[i].x = d; ps[i].inner.n = ps[i].inner.n + 1; ps[2].tag = 'z'; }
    q = ps[i];
    x = ps[i].x;
    n = ps[0].inner.n;
    all = ps;
}
#[test]
entity T {}
impl T {
    let clk: Logic = '0'; let i: integer = 0; let d: unsigned<4> = 0;
    let q: P; let x: unsigned<4>; let n: integer; let all: [P; 3];
    let e: E = { .clk = clk, .i = i, .d = d, .q = q, .x = x, .n = n, .all = all };
    run: process {
        let ps: [P; 3] = [
            { .x = "1XZ0", .tag = 'a', .inner = { .a = 1, .n = 10 } },
            { .x = 2, .tag = 'b', .inner = { .a = 2, .n = 20 } },
            { .x = 3, .tag = 'c', .inner = { .a = 3, .n = 30 } }
        ];
        await 1ns;
        print!("| {}{}{}{} {} {} {} {} {}", x[3], x[2], x[1], x[0], q.tag, q.inner.n, n, all[2].tag, all[1].inner.a);
        let p: P = ps[i];
        print!("| {}{}{}{} {} {} {} {} {}", ps[i].x[3], ps[i].x[2], ps[i].x[1], ps[i].x[0], p.tag, p.inner.n, ps[0].inner.n, ps[2].tag, ps[1].inner.a);
        for k in 1..2 {
            i = k; d = unsigned<4>(k + 4);
            await 1ns; clk = '1'; await 1ns; clk = '0';
            ps[i].x = d; ps[i].inner.n = ps[i].inner.n + 1; ps[2].tag = 'z';
        }
        await 1ns;
        print!("| {} {} {} {} {} {} {}", x, q.tag, q.inner.n, n, all[2].tag, all[1].x, all[1].inner.n);
        let r: P = ps[i];
        print!("| {} {} {} {} {} {} {}", ps[i].x, r.tag, r.inner.n, ps[0].inner.n, ps[2].tag, ps[1].x, ps[1].inner.n);
    }
}
"#,
    );
    // Element 1 takes 5 and counts 20 up to 21, element 2 takes 6, counts 30
    // up to 31 and its tag becomes 'z'; element 0 keeps its metavalues.
    assert_eq!(
        printed,
        [
            "1XZ0 a 10 10 c 2",
            "1XZ0 a 10 10 c 2",
            "6 z 31 10 z 5 21",
            "6 z 31 10 z 5 21"
        ]
    );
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

/// A waveform shows each field of each element of an array of structs under
/// its label and name: a vector by its digits, a nested struct's fields in
/// its own scope.
#[test]
fn waveforms_show_struct_elements_by_field() {
    let dir = build(
        "struct_waves",
        r#"module t;
use std::bits::unsigned;
struct In { pub a: unsigned<2> }
struct P { pub x: unsigned<4>, pub inner: In }
entity E { i: integer in, d: unsigned<4> in, all: [P; 2] out }
impl E {
    let ps: [P; 2] = [{ .x = "1XZ0", .inner = { .a = 1 } }, { .x = 0, .inner = { .a = 2 } }];
    ps[i].x = d;
    all = ps;
}
#[test] entity T {}
impl T {
    let i: integer = 1; let d: unsigned<4> = "Z01X";
    let all: [P; 2];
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
    // The changes of the variable `name` in the scope `scope`, its parents'
    // `$scope module` lines in order.
    let changes = |scopes: &[&str], name: &str| {
        let mut open = Vec::new();
        let mut id = None;
        for line in text.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["$scope", "module", scope, "$end"] => open.push(*scope),
                ["$upscope", "$end"] => {
                    open.pop();
                }
                ["$var", "wire", _, code, var, "$end"]
                    if *var == name && open.ends_with(scopes) =>
                {
                    assert!(id.replace(code.to_string()).is_none(), "two {name}: {text}");
                }
                _ => {}
            }
        }
        let id = id.unwrap_or_else(|| panic!("no {name}: {text}"));
        let values = text.lines().filter_map(|line| {
            let (value, of) = line.split_once(' ')?;
            (of == id).then(|| value.trim_start_matches('b').to_string())
        });
        values.collect::<Vec<_>>()
    };
    assert_eq!(changes(&["all[0]"], "x"), ["1xz0"]);
    assert_eq!(changes(&["all[1]"], "x"), ["z01x", "0110"]);
    assert_eq!(changes(&["all[0]", "inner"], "a"), ["01"]);
    assert_eq!(changes(&["all[1]", "inner"], "a"), ["10"]);
}

/// An array of vectors in a field of each element of an array of structs
/// shows in a waveform by its elements, each by its digits, as it did when
/// every element had signals of its own; stored in the element's field, it
/// showed as one word of its value planes and codes.
#[test]
fn waveforms_show_arrays_in_fields_of_elements_by_element() {
    let dir = build(
        "nested_waves",
        r#"module t;
use std::bits::unsigned;
struct P { pub x: unsigned<4>, pub arr: [unsigned<2>; 2] }
entity E { p: [P; 2] in, all: [P; 2] out }
impl E { all = p; }
#[test] entity T {}
impl T {
    let p: [P; 2] = [{ .x = "1XZ0", .arr = ["1X", "Z0"] }, { .x = 0, .arr = [1, 2] }];
    let all: [P; 2];
    let e: E = { .p = p, .all = all };
    run: process { await 1ns; p[1].arr[1] = "Z1"; await 1ns; }
}
"#,
    );
    let wave = dir.join("waves.vcd");
    let status = Command::new(dir.join("test")).arg("-o").arg(&wave).output();
    assert!(status.unwrap().status.success());
    let text = std::fs::read_to_string(wave).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    // The changes of the variable `name` in the scope `scope`, its parents'
    // `$scope module` lines in order.
    let changes = |scopes: &[&str], name: &str| {
        let mut open = Vec::new();
        let mut id = None;
        for line in text.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["$scope", "module", scope, "$end"] => open.push(*scope),
                ["$upscope", "$end"] => {
                    open.pop();
                }
                ["$var", "wire", _, code, var, "$end"]
                    if *var == name && open.ends_with(scopes) =>
                {
                    assert!(id.replace(code.to_string()).is_none(), "two {name}: {text}");
                }
                _ => {}
            }
        }
        let id = id.unwrap_or_else(|| panic!("no {name}: {text}"));
        let values = text.lines().filter_map(|line| {
            let (value, of) = line.split_once(' ')?;
            (of == id).then(|| value.trim_start_matches('b').to_string())
        });
        values.collect::<Vec<_>>()
    };
    for scope in ["all[0]", "p[0]"] {
        assert_eq!(changes(&[scope], "x"), ["1xz0"]);
        assert_eq!(changes(&[scope], "arr[0]"), ["1x"]);
        assert_eq!(changes(&[scope], "arr[1]"), ["z0"]);
    }
    for scope in ["all[1]", "p[1]"] {
        assert_eq!(changes(&[scope], "arr[0]"), ["01"]);
        assert_eq!(changes(&[scope], "arr[1]"), ["10", "z1"]);
    }
}

/// Delayed writes of elements, of their fields and of digits of those keep
/// each digit's codes with it, and each scalar has one waveform whichever
/// statement writes it: a digit written to change sooner cancels the later
/// change a write of its whole field scheduled for it, and for it alone. A
/// delayed write of an element bound to a port drives the port.
#[test]
fn delayed_writes_keep_codes_and_one_waveform_per_scalar() {
    let printed = run(
        "delayed",
        r#"module t;
use std::bits::unsigned;
struct In { pub a: unsigned<4>, pub c: Char }
struct Pk { pub x: unsigned<6>, pub inner: In, pub t: Logic }
entity Inv { a: [unsigned<4>; 2] in, y: [unsigned<4>; 2] out }
impl Inv { y = not a; }
#[test] entity Test {}
impl Test {
    let ps: [Pk; 0..2] = [{.x=0,.inner={.a=0,.c='a'},.t='0'}, {.x=0,.inner={.a=0,.c='b'},.t='0'}, {.x=0,.inner={.a=0,.c='c'},.t='0'}];
    let vs: [unsigned<8>; 2..0] = [0, 0, 0];
    let a: [unsigned<4>; 2] = ["0011", "0000"];
    let inv: Inv = { .a = a };
    process {
        let i: integer = 1;
        let k: integer = 2;
        ps[i] = {.x=5,.inner={.a=9,.c='q'},.t='Z'} after 3ns;
        ps[2].inner.a = 7 after 3ns;
        ps[2].inner.c = 'w' after 4ns;
        ps[0].x[5..2] = "1X0Z" after 2ns;
        ps[0].inner.a[k] = 'W' after 2ns;
        vs[i][7..4] = "Z01X" after 1ns;
        vs[k] = 200 after 1ns;
        a[i][2] = 'Z' after 1ns;
        a[0] = "1X01" after 2ns;
        await 5ns;
        print!("| {} {} {} {} {}", ps[1].x, ps[1].inner.a, ps[1].inner.c, ps[1].t, ps[0].t);
        print!("| {} {} {} {}", ps[2].inner.a, ps[2].inner.c, ps[2].x, ps[0].inner.c);
        print!("| {} {} {} {} {} {}", ps[0].x[5], ps[0].x[4], ps[0].x[3], ps[0].x[2], ps[0].x[1], ps[0].inner.a[2]);
        print!("| {} {} {} {} {} {}", vs[1][7], vs[1][6], vs[1][5], vs[1][4], vs[1][3], vs[2]);
        print!("| {}{}{}{} {}{}{}{}", inv.y[0][3], inv.y[0][2], inv.y[0][1], inv.y[0][0], inv.y[1][3], inv.y[1][2], inv.y[1][1], inv.y[1][0]);
        ps[i].inner = {.a=3,.c='z'} after 2ns;
        ps[i].inner.a[1] = 'X' after 1ns;
        await 3ns;
        print!("| {} {} {} {}", ps[1].inner.a[1], ps[1].inner.a[0], ps[1].inner.c, ps[1].x);
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "5 9 q Z 0",
            "7 w 0 a",
            "1 X 0 Z 0 W",
            "Z 0 1 X 0 200",
            // `not "1X01"` and `not "0Z00"`.
            "0X10 1X11",
            // `inner.a[1]` turns X at 1ns, which cancels its part of the
            // write of 3 at 2ns.
            "X 1 z 5",
        ]
    );
}

/// A constant table of structs seeds a signal with every field's codes, a
/// vector's companion too: seeded with the value planes alone, a field of
/// `"1X0Z"` read `1000`. At a constant index and at a run-time one, in
/// hardware, a vector wider than a word among them, and in a testbench.
#[test]
fn constant_tables_of_structs_keep_their_codes() {
    let printed = run(
        "tables",
        r#"module t;
use std::bits::unsigned;
enum Mode { Idle, Run, Halt }
struct Entry { pub val: unsigned<8>, pub t: Logic, pub m: Mode, pub v: unsigned<4>, pub wide: unsigned<20> }
const TABLE: [Entry; 2] = [
    Entry { .val = 42, .t = '1', .m = Mode::Halt, .v = "1X0Z", .wide = "1X00000000000000000Z" },
    Entry { .val = 99, .t = 'Z', .m = Mode::Run, .v = 5, .wide = 3 },
];
entity E {
    i: integer<0..1> in, val: unsigned<8> out, t: Logic out, run: Bit out,
    v: unsigned<4> out, w: unsigned<4> out, wide: unsigned<20> out
}
impl E {
    let tab: [Entry; 2] = TABLE;
    val = tab[i].val;
    t = tab[i].t;
    run = if tab[i].m == Mode::Run { '1' } else { '0' };
    v = tab[i].v;
    w = tab[0].v;
    wide = tab[i].wide;
}
#[test]
entity T {}
impl T {
    let i: integer<0..1> = 0;
    let val: unsigned<8>; let t: Logic; let run: Bit; let v: unsigned<4>; let w: unsigned<4>; let wide: unsigned<20>;
    let e: E = { .i = i, .val = val, .t = t, .run = run, .v = v, .w = w, .wide = wide };
    process {
        let local: [Entry; 2] = TABLE;
        let k: integer<0..1> = 0;
        await 1ns;
        print!("| {} {} {} {}{}{}{} {}{}{}{} {}{}{}{}", val, t, run, v[3], v[2], v[1], v[0], w[3], w[2], w[1], w[0], wide[19], wide[18], wide[1], wide[0]);
        print!("| {} {} {}{}{}{} {}{}{}{} {}{}{}{}", local[k].val, local[k].t, local[k].v[3], local[k].v[2], local[k].v[1], local[k].v[0], local[0].v[3], local[0].v[2], local[0].v[1], local[0].v[0], local[k].wide[19], local[k].wide[18], local[k].wide[1], local[k].wide[0]);
        i = 1;
        k = 1;
        await 1ns;
        print!("| {} {} {} {} {}", val, t, run, v, wide);
        print!("| {} {} {} {}", local[k].val, local[k].t, local[k].v, local[k].wide);
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "42 1 0 1X0Z 1X0Z 1X0Z",
            "42 1 1X0Z 1X0Z 1X0Z",
            "99 Z 1 5 3",
            "99 Z 5 3"
        ]
    );
}

/// A table of structs with an array field (`d: [unsigned<4>; 2]`) keeps the
/// codes of that array's elements in their fields, so a signal that starts
/// with one reads it as it would after a write: `"1X0Z"` read `1000`. From a
/// constant table and from a literal, in hardware and in a testbench, and
/// through a port a testbench drives.
#[test]
fn tables_of_structs_with_array_fields_keep_their_codes() {
    let printed = run(
        "array_fields",
        r#"module t;
use std::bits::unsigned;
struct R { pub tag: Bit, pub d: [unsigned<4>; 2] }
const TABLE: [R; 2] = [
    R { .tag = '1', .d = [3, 12] },
    R { .tag = '0', .d = [5, "1X0Z"] },
];
entity E {
    i: integer<0..1> in, p: [R; 2] in,
    tag: Bit out, d0: unsigned<4> out, d1: unsigned<4> out, c: unsigned<4> out, q: unsigned<4> out
}
impl E {
    let tab: [R; 2] = TABLE;
    let lit: [R; 2] = [R { .tag = '1', .d = ["Z01X", 1] }, R { .tag = '0', .d = [2, 4] }];
    tag = tab[i].tag;
    d0 = tab[i].d[0];
    d1 = tab[i].d[1];
    c = lit[0].d[0];
    q = p[i].d[1];
}
#[test]
entity T {}
impl T {
    let i: integer<0..1> = 0;
    let p: [R; 2] = TABLE;
    let tag: Bit; let d0: unsigned<4>; let d1: unsigned<4>; let c: unsigned<4>; let q: unsigned<4>;
    let e: E = { .i = i, .p = p, .tag = tag, .d0 = d0, .d1 = d1, .c = c, .q = q };
    process {
        let local: [R; 2] = TABLE;
        let k: integer<0..1> = 0;
        await 1ns;
        print!("| {} {} {} {}{}{}{}", tag, d0, d1, c[3], c[2], c[1], c[0]);
        i = 1;
        k = 1;
        await 1ns;
        print!("| {} {} {}{}{}{} {}{}{}{}", tag, d0, d1[3], d1[2], d1[1], d1[0], q[3], q[2], q[1], q[0]);
        print!("| {} {} {}{}{}{}", local[k].tag, local[0].d[0], local[k].d[1][3], local[k].d[1][2], local[k].d[1][1], local[k].d[1][0]);
        p[1].d[1] = "Z0X1";
        await 1ns;
        print!("| {}{}{}{}", q[3], q[2], q[1], q[0]);
    }
}
"#,
    );
    assert_eq!(
        printed,
        ["1 3 12 Z01X", "0 5 1X0Z 1X0Z", "0 3 1X0Z", "Z0X1"]
    );
}

/// A field of a constant table of structs read straight from the table at a
/// run-time index, `TABLE[i].v`, is the mux over its elements that a read
/// through a signal (`tab[i].v` with `tab = TABLE`) is: a vector's codes,
/// a `Logic`, an enum, a field of a nested struct, a table over `1..2`. It
/// had no hardware form.
#[test]
fn constant_tables_read_at_a_run_time_index() {
    let printed = run(
        "table_index",
        r#"module t;
use std::bits::unsigned;
enum Mode { Idle, Run, Halt }
struct In { pub a: unsigned<2>, pub m: Mode }
struct Entry { pub val: unsigned<8>, pub t: Logic, pub inner: In, pub v: unsigned<4> }
const TABLE: [Entry; 3] = [
    Entry { .val = 42, .t = '1', .inner = { .a = "X1", .m = Mode::Halt }, .v = "1X0Z" },
    Entry { .val = 99, .t = 'Z', .inner = { .a = 2, .m = Mode::Run }, .v = 5 },
    Entry { .val = 7, .t = '0', .inner = { .a = 3, .m = Mode::Idle }, .v = "ZZ01" },
];
const SHIFTED: [In; 1..2] = [{ .a = 1, .m = Mode::Run }, { .a = 2, .m = Mode::Halt }];
entity E {
    i: integer<0..2> in, k: integer in, val: unsigned<8> out, t: Logic out,
    a: unsigned<2> out, m: Mode out, v: unsigned<4> out, s: unsigned<2> out, sm: Mode out
}
impl E {
    val = TABLE[i].val;
    t = TABLE[i].t;
    a = TABLE[i].inner.a;
    m = TABLE[i].inner.m;
    v = TABLE[i].v;
    s = SHIFTED[k].a;
    sm = SHIFTED[k].m;
}
#[test]
entity T {}
impl T {
    let i: integer<0..2> = 0; let k: integer = 1;
    let val: unsigned<8>; let t: Logic; let a: unsigned<2>; let m: Mode; let v: unsigned<4>;
    let s: unsigned<2>; let sm: Mode;
    let e: E = { .i = i, .k = k, .val = val, .t = t, .a = a, .m = m, .v = v, .s = s, .sm = sm };
    process {
        await 1ns;
        print!("| {} {} {}{} {} {}{}{}{} {} {}", val, t, a[1], a[0], m, v[3], v[2], v[1], v[0], s, sm);
        i = 1; k = 2;
        await 1ns;
        print!("| {} {} {}{} {} {}{}{}{} {} {}", val, t, a[1], a[0], m, v[3], v[2], v[1], v[0], s, sm);
        i = 2;
        await 1ns;
        print!("| {} {} {}{} {} {}{}{}{} {} {}", val, t, a[1], a[0], m, v[3], v[2], v[1], v[0], s, sm);
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "42 1 X1 Halt 1X0Z 1 Run",
            "99 Z 10 Run 0101 2 Halt",
            "7 0 11 Idle ZZ01 2 Halt"
        ]
    );
}

/// An element of an array in a field of a constant table's element, at
/// constant and run-time indices, and a whole element read into a struct
/// signal, in a process too: muxes over the folded leaves, as `TABLE[i].v`.
#[test]
fn constant_tables_read_nested_elements_and_whole_elements() {
    let printed = run(
        "table_nested",
        r#"module t;
use std::bits::unsigned;
struct P { pub a: unsigned<2>, pub b: unsigned<2> }
struct Entry { pub val: unsigned<8>, pub arr: [unsigned<2>; 2], pub ps: [P; 2] }
const TABLE: [Entry; 2] = [
    Entry { .val = 42, .arr = ["1X", "Z0"], .ps = [P { .a = 1, .b = 2 }, P { .a = 3, .b = "Z0" }] },
    Entry { .val = 99, .arr = [1, 2], .ps = [P { .a = 2, .b = 1 }, P { .a = 0, .b = 3 }] },
];
entity E {
    i: integer<0..1> in, j: integer<0..1> in, c: unsigned<2> out, r: unsigned<2> out,
    rc: unsigned<2> out, rr: unsigned<2> out, pb: unsigned<2> out, e: Entry out, q: Entry out
}
impl E {
    c = TABLE[1].arr[1];
    r = TABLE[i].arr[1];
    rc = TABLE[1].arr[j];
    rr = TABLE[i].arr[j];
    pb = TABLE[i].ps[j].b;
    e = TABLE[i];
    process {
        q = TABLE[i];
    }
}
#[test]
entity T {}
impl T {
    let i: integer<0..1> = 0; let j: integer<0..1> = 0;
    let c: unsigned<2>; let r: unsigned<2>; let rc: unsigned<2>; let rr: unsigned<2>;
    let pb: unsigned<2>; let e: Entry; let q: Entry;
    let d: E = { .i = i, .j = j, .c = c, .r = r, .rc = rc, .rr = rr, .pb = pb, .e = e, .q = q };
    process {
        for y in 0..1 {
            for z in 0..1 {
                i = y; j = z;
                await 1ns;
                print!("| {}{} {}{} {}{} {}{} {}{} {} {}{} {}{} {}{} {} {}{}",
                    c[1], c[0], r[1], r[0], rc[1], rc[0], rr[1], rr[0], pb[1], pb[0],
                    e.val, e.arr[0][1], e.arr[0][0], e.arr[1][1], e.arr[1][0],
                    e.ps[1].b[1], e.ps[1].b[0], q.val, q.ps[0].a[1], q.ps[0].a[0]);
            }
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "10 Z0 01 1X 10 42 1X Z0 Z0 42 01",
            "10 Z0 10 Z0 Z0 42 1X Z0 Z0 42 01",
            "10 10 01 01 01 99 01 10 11 99 10",
            "10 10 10 10 11 99 01 10 11 99 10"
        ]
    );
}

/// A field of an element of an array of structs in a block local of a
/// hardware process (`t.ps[j].a`), at a run-time index and a constant one,
/// whatever the local holds: an array of structs is one value, so its element
/// is the field the index selects, apart into its leaves, codes and all.
#[test]
fn block_locals_read_fields_of_elements_of_arrays_of_structs() {
    let printed = run(
        "block_local_elements",
        r#"module t;
use std::bits::unsigned;
struct P { pub a: unsigned<2>, pub b: unsigned<2> }
struct S { pub n: unsigned<4>, pub ps: [P; 2], pub xs: [unsigned<2>; 2] }
const K: S = S { .n = 5, .ps = [P { .a = 1, .b = 2 }, P { .a = 3, .b = "Z0" }], .xs = [0, 1] };
entity E {
    j: integer<0..1> in, s: S in, o: unsigned<2> out, p: unsigned<2> out, q: unsigned<2> out,
    r: unsigned<2> out, c: unsigned<2> out
}
impl E {
    let w: S;
    w = s;
    process {
        let t: S = w;
        let u: S = K;
        let arr: [P; 2] = s.ps;
        o = t.ps[j].a;
        p = u.ps[j].b;
        q = arr[j].b;
        r = t.xs[j];
        c = t.ps[1].a;
    }
}
#[test]
entity T {}
impl T {
    let j: integer<0..1> = 0;
    let s: S = S { .n = 1, .ps = [P { .a = 1, .b = "Z0" }, P { .a = "X1", .b = 2 }], .xs = ["1X", 3] };
    let o: unsigned<2>; let p: unsigned<2>; let q: unsigned<2>; let r: unsigned<2>; let c: unsigned<2>;
    let e: E = { .j = j, .s = s, .o = o, .p = p, .q = q, .r = r, .c = c };
    process {
        for z in 0..1 {
            j = z;
            await 1ns;
            print!("| {}{} {}{} {}{} {}{} {}{}", o[1], o[0], p[1], p[0], q[1], q[0], r[1], r[0], c[1], c[0]);
        }
    }
}
"#,
    );
    assert_eq!(printed, ["01 10 Z0 1X X1", "X1 Z0 10 11 X1"]);
}

/// A signal seeded from a constant keeps the constant's metavalues: an array
/// of vectors (`R = ["X1", 2]`) its elements' codes, which only their value
/// planes reached and read `01`, and a struct its vectors' codes and an array
/// of vectors in a field, where a field with a metavalue was no number and
/// the initializer was reported as not constant. A testbench storage and
/// local seeded from the same constants read the same.
#[test]
fn signals_seeded_from_constants_keep_their_metavalues() {
    let printed = run(
        "seeded_codes",
        r#"module t;
use std::bits::unsigned;
struct P { pub a: unsigned<2>, pub b: unsigned<2> }
struct S { pub n: unsigned<2>, pub xs: [unsigned<2>; 2], pub p: P }
const R: [unsigned<2>; 2] = ["X1", 2];
const KP: P = P { .a = "X1", .b = "Z0" };
const KS: S = S { .n = "1Z", .xs = ["X1", "0W"], .p = { .a = 2, .b = "-1" } };
entity H { r: [unsigned<2>; 2] out, k: P out, ks: S out }
impl H {
    let sr: [unsigned<2>; 2] = R;
    let sk: P = KP;
    let sks: S = KS;
    r = sr; k = sk; ks = sks;
}
#[test]
entity T {}
impl T {
    let r: [unsigned<2>; 2]; let k: P; let ks: S;
    let h: H = { .r = r, .k = k, .ks = ks };
    let tr: [unsigned<2>; 2] = R;
    let tks: S = KS;
    process {
        await 1ns;
        print!("| {}{} {}{} {}{} {}{} {}{} {}{} {}{} {}{}", r[0][1], r[0][0], r[1][1], r[1][0],
            k.a[1], k.a[0], k.b[1], k.b[0], ks.n[1], ks.n[0], ks.xs[0][1], ks.xs[0][0],
            ks.xs[1][1], ks.xs[1][0], ks.p.b[1], ks.p.b[0]);
        let l: S = KS;
        print!("| {}{} {}{} {}{} {}{} {}{} {}{} {}{}", tr[0][1], tr[0][0], tks.n[1], tks.n[0],
            tks.xs[0][1], tks.xs[0][0], tks.p.b[1], tks.p.b[0], l.n[1], l.n[0],
            l.xs[1][1], l.xs[1][0], l.p.b[1], l.p.b[0]);
    }
}
"#,
    );
    assert_eq!(printed, ["X1 10 X1 Z0 1Z X1 0W -1", "X1 1Z X1 -1 1Z 0W -1"]);
}

/// The digital IR of `source`, compiled for `emit`.
fn design(name: &str, source: &str) -> siox::ir::Design {
    let dir = std::env::temp_dir().join(format!("siox_composites_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::Ir,
        )
        .with_output(dir.join(name)),
    );
    let _ = std::fs::remove_dir_all(dir);
    assert!(
        compilation.succeeded(),
        "{name}: {}",
        compilation.render_diagnostics()
    );
    compilation.design.expect("digital IR")
}

/// LLVM instructions of each hardware process of an entity reading constant
/// tables of `entries` elements at a run-time index: a field with metavalues,
/// a whole element, a `Logic` field, and an element of a table of vectors.
fn table_read_costs(entries: usize) -> Vec<usize> {
    let codes = ["0", "1", "X", "Z"];
    let rows: Vec<String> = (0..entries)
        .map(|k| {
            let (v, t) = ((k * 37 + 11) % 256, ["0", "1", "X"][k % 3]);
            let a = format!("{}{}", codes[k % 4], codes[k / 4 % 4]);
            format!("    Entry {{ .v = {v}, .t = '{t}', .a = \"{a}\" }}")
        })
        .collect();
    let words: Vec<String> = (0..entries)
        .map(|k| match k % 5 {
            0 => "\"X1\"".to_owned(),
            _ => (k % 4).to_string(),
        })
        .collect();
    let source = format!(
        "module t;\n\
         use std::bits::unsigned;\n\
         struct Entry {{ pub v: unsigned<8>, pub t: Logic, pub a: unsigned<2> }}\n\
         const TABLE: [Entry; {entries}] = [\n{}\n];\n\
         const WORDS: [unsigned<2>; {entries}] = [{}];\n\
         entity E {{\n\
         \x20   i: integer<0..{last}> in, v: unsigned<8> out, w: Entry out, t: Logic out,\n\
         \x20   c: unsigned<2> out\n\
         }}\n\
         impl E {{\n\
         \x20   process {{ v = TABLE[i].v; }}\n\
         \x20   process {{ w = TABLE[i]; }}\n\
         \x20   process {{ t = TABLE[i].t; }}\n\
         \x20   process {{ c = WORDS[i]; }}\n\
         }}\n",
        rows.join(",\n"),
        words.join(", "),
        last = entries - 1
    );
    let ir = siox::llvm::emit_module_ir(&design(&format!("table{entries}"), &source)).unwrap();
    let body = |process: usize| {
        // Its definition: `sx_settle` calls it too.
        let start = ir.find(&format!("define internal i8 @sx.process.{process}("))?;
        let body = &ir[start..];
        let body = &body[..body.find("\n}").unwrap()];
        Some(body.lines().filter(|line| line.starts_with("  ")).count())
    };
    (0..).map_while(body).collect()
}

/// A read of a constant table at a run-time index costs one lookup per leaf,
/// whatever the table's size: a field with metavalues, a whole element, a
/// `Logic`, a vector. A select per element took 226, 532, 124 and 258 LLVM
/// instructions over 8 elements and 4,066, 10,132, 2,044 and 4,098 over 128.
#[test]
fn constant_table_reads_cost_one_lookup() {
    let (few, many) = (table_read_costs(8), table_read_costs(128));
    assert_eq!(few.len(), 4, "{few:?}");
    for (read, (few, many)) in ["a field", "an element", "a Logic", "a vector"]
        .into_iter()
        .zip(few.into_iter().zip(many))
    {
        assert!(
            many <= few + 2 && many <= 100,
            "{read} of a table takes {few} instructions over 8 elements, {many} over 128"
        );
    }
}

/// Past three elements a constant table read at a run-time index is a lookup
/// per leaf, and reads what the selects over its elements read: a vector's
/// codes, a `Logic`, an enum, a field of a nested struct, an element of an
/// array in it, a whole element in a process too, and a table of vectors
/// over `3..0` and of `Logic` over `1..4`.
#[test]
fn constant_tables_of_more_elements_read_as_lookups() {
    let printed = run(
        "table_lookups",
        r#"module t;
use std::bits::unsigned;
enum Mode { Idle, Run, Halt }
struct P { pub a: unsigned<2>, pub m: Mode }
struct Entry { pub val: unsigned<8>, pub t: Logic, pub p: P, pub arr: [unsigned<2>; 2] }
const TABLE: [Entry; 4] = [
    Entry { .val = 42, .t = '1', .p = { .a = "X1", .m = Mode::Halt }, .arr = ["1X", 2] },
    Entry { .val = 99, .t = 'Z', .p = { .a = 2, .m = Mode::Run }, .arr = [3, "Z0"] },
    Entry { .val = 7, .t = 'U', .p = { .a = "-W", .m = Mode::Idle }, .arr = [0, "W1"] },
    Entry { .val = 255, .t = 'H', .p = { .a = 1, .m = Mode::Run }, .arr = ["LH", 1] },
];
const WORDS: [unsigned<2>; 4] = ["X1", 2, "Z0", 3];
const DOWN: [unsigned<2>; 3..0] = [1, "0X", 2, "LH"];
const FROM1: [Logic; 1..4] = ['W', '1', 'X', 'L'];
entity E {
    i: integer<0..7> in, val: unsigned<8> out, t: Logic out, a: unsigned<2> out, m: Mode out,
    r: unsigned<2> out, e: Entry out, q: Entry out, w: unsigned<2> out, d: unsigned<2> out,
    l: Logic out
}
impl E {
    val = TABLE[i].val;
    t = TABLE[i].t;
    a = TABLE[i].p.a;
    m = TABLE[i].p.m;
    r = TABLE[i].arr[1];
    e = TABLE[i];
    process {
        q = TABLE[i];
    }
    w = WORDS[i];
    d = DOWN[i];
    l = FROM1[i + 1];
}
#[test]
entity T {}
impl T {
    let i: integer<0..7> = 0;
    let val: unsigned<8>; let t: Logic; let a: unsigned<2>; let m: Mode; let r: unsigned<2>;
    let e: Entry; let q: Entry; let w: unsigned<2>; let d: unsigned<2>; let l: Logic;
    let dut: E = { .i = i, .val = val, .t = t, .a = a, .m = m, .r = r, .e = e, .q = q, .w = w,
        .d = d, .l = l };
    process {
        for k in 0..3 {
            i = k;
            await 1ns;
            print!("| {} {} {} {}{} {} {}{} {} {}{} {}{} {} {} {}{} {}{} {}", k, val, t, a[1], a[0],
                m, r[1], r[0], e.val, e.arr[0][1], e.arr[0][0], e.p.a[1], e.p.a[0], q.val, q.t,
                w[1], w[0], d[1], d[0], l);
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "0 42 1 X1 Halt 10 42 1X X1 42 1 X1 LH W",
            "1 99 Z 10 Run Z0 99 11 10 99 Z 10 10 1",
            "2 7 U -W Idle W1 7 00 -W 7 U Z0 0X X",
            "3 255 H 01 Run 01 255 LH 01 255 H 11 01 L"
        ]
    );
}

/// Every operation that moves, joins or computes elements keeps each one's
/// code, the unknown and the weak ones among them.
#[test]
fn elements_keep_their_codes_through_hardware() {
    let printed = run(
        "codes",
        r#"module packed;
use std::logic::{Bit, ClockLike, Logic};
use std::bits::unsigned;
entity E {
    a: unsigned<8> in, b: unsigned<8> in, k: unsigned<8> in, s: Logic in, c: Bit in,
    w: unsigned<8> in, i: integer in, y_put: unsigned<8> out, e_at: Logic out,
    y_both: unsigned<8> out, e_of: Logic out, clk: Bit in, q: unsigned<8> out, r: unsigned<8> out,
    u: unsigned<8> in, n: integer out, n_part: integer out,
    y_and: unsigned<8> out, y_or: unsigned<8> out, y_xor: unsigned<8> out,
    y_not: unsigned<8> out, y_copy: unsigned<8> out, y_slice: unsigned<4> out,
    y_shl: unsigned<8> out, y_shr: unsigned<8> out, y_sel: unsigned<8> out,
    y_add: unsigned<8> out, y_sum: unsigned<8> out, y_weak: unsigned<8> out,
    y_parts: unsigned<8> out, y_nest: unsigned<8> out, e: Logic out
}
impl E {
    y_and = a and b; y_or = a or b; y_xor = a xor b; y_not = not a;
    y_copy = a; y_slice = a[5..2]; y_shl = a << 2; y_shr = a >> 3;
    if c == '1' { y_sel = a; } else { y_sel = k; }
    y_add = a + k; y_sum = k + k; y_weak = w + k;
    y_parts[0] = a[7]; y_parts[3..1] = b[6..4]; y_parts[6..4] = k[2..0]; y_parts[7] = s;
    y_nest = (a and b) or (not k);
    e = a[3]; e_at = a[i]; e_of = (a and b)[2];
    y_both = a; n = integer(u); n_part = integer(u[2..0]);
    if clk.rising() { q = a xor b; r[i] = s; }
    put: process { y_put = a; y_put[i - 3] = s; }
}
impl E { y_both = "ZZZZ1111"; }
#[test]
entity T {}
impl T {
    let a: unsigned<8> = "01XZUWLH"; let b: unsigned<8> = "1U0X1HL-";
    let k: unsigned<8> = "00110101"; let s: Logic = 'W'; let c: Bit = '1';
    let w: unsigned<8> = "0000LH01"; let i: integer = 6; let y_put: unsigned<8>; let e_at: Logic;
    let y_both: unsigned<8>; let e_of: Logic; let clk: Bit;
    let u: unsigned<8> = "LHU1U0H0"; let n: integer; let n_part: integer;
    let q: unsigned<8> = "00000000"; let r: unsigned<8> = "0000LH01";
    let y_and: unsigned<8>; let y_or: unsigned<8>; let y_xor: unsigned<8>;
    let y_not: unsigned<8>; let y_copy: unsigned<8>; let y_slice: unsigned<4>;
    let y_shl: unsigned<8>; let y_shr: unsigned<8>; let y_sel: unsigned<8>;
    let y_add: unsigned<8>; let y_sum: unsigned<8>; let y_weak: unsigned<8>;
    let y_parts: unsigned<8>; let y_nest: unsigned<8>; let e: Logic;
    let dut: E = { .a = a, .b = b, .k = k, .s = s, .c = c,
        .w = w, .i = i, .y_put = y_put, .e_at = e_at,
        .y_both = y_both, .e_of = e_of, .clk = clk, .q = q, .r = r,
        .u = u, .n = n, .n_part = n_part,
        .y_and = y_and, .y_or = y_or, .y_xor = y_xor, .y_not = y_not, .y_copy = y_copy,
        .y_slice = y_slice, .y_shl = y_shl, .y_shr = y_shr, .y_sel = y_sel, .y_add = y_add,
        .y_sum = y_sum, .y_weak = y_weak, .y_parts = y_parts, .y_nest = y_nest, .e = e };
    run: process {
        await 1ns;
        print!("| y_and {}{}{}{}{}{}{}{}", y_and[7], y_and[6], y_and[5], y_and[4], y_and[3], y_and[2], y_and[1], y_and[0]);
        print!("| y_or {}{}{}{}{}{}{}{}", y_or[7], y_or[6], y_or[5], y_or[4], y_or[3], y_or[2], y_or[1], y_or[0]);
        print!("| y_xor {}{}{}{}{}{}{}{}", y_xor[7], y_xor[6], y_xor[5], y_xor[4], y_xor[3], y_xor[2], y_xor[1], y_xor[0]);
        print!("| y_not {}{}{}{}{}{}{}{}", y_not[7], y_not[6], y_not[5], y_not[4], y_not[3], y_not[2], y_not[1], y_not[0]);
        print!("| y_copy {}{}{}{}{}{}{}{}", y_copy[7], y_copy[6], y_copy[5], y_copy[4], y_copy[3], y_copy[2], y_copy[1], y_copy[0]);
        print!("| y_slice {}{}{}{}", y_slice[3], y_slice[2], y_slice[1], y_slice[0]);
        print!("| y_shl {}{}{}{}{}{}{}{}", y_shl[7], y_shl[6], y_shl[5], y_shl[4], y_shl[3], y_shl[2], y_shl[1], y_shl[0]);
        print!("| y_shr {}{}{}{}{}{}{}{}", y_shr[7], y_shr[6], y_shr[5], y_shr[4], y_shr[3], y_shr[2], y_shr[1], y_shr[0]);
        print!("| y_sel {}{}{}{}{}{}{}{}", y_sel[7], y_sel[6], y_sel[5], y_sel[4], y_sel[3], y_sel[2], y_sel[1], y_sel[0]);
        print!("| y_add {}{}{}{}{}{}{}{}", y_add[7], y_add[6], y_add[5], y_add[4], y_add[3], y_add[2], y_add[1], y_add[0]);
        print!("| y_sum {}{}{}{}{}{}{}{}", y_sum[7], y_sum[6], y_sum[5], y_sum[4], y_sum[3], y_sum[2], y_sum[1], y_sum[0]);
        print!("| y_weak {}{}{}{}{}{}{}{}", y_weak[7], y_weak[6], y_weak[5], y_weak[4], y_weak[3], y_weak[2], y_weak[1], y_weak[0]);
        print!("| y_parts {}{}{}{}{}{}{}{}", y_parts[7], y_parts[6], y_parts[5], y_parts[4], y_parts[3], y_parts[2], y_parts[1], y_parts[0]);
        print!("| y_nest {}{}{}{}{}{}{}{}", y_nest[7], y_nest[6], y_nest[5], y_nest[4], y_nest[3], y_nest[2], y_nest[1], y_nest[0]);
        print!("| y_put {}{}{}{}{}{}{}{}", y_put[7], y_put[6], y_put[5], y_put[4], y_put[3], y_put[2], y_put[1], y_put[0]);
        print!("| y_both {}{}{}{}{}{}{}{}", y_both[7], y_both[6], y_both[5], y_both[4], y_both[3], y_both[2], y_both[1], y_both[0]);
        print!("| n {} {}", n, n_part);
        print!("| e {} {} {}", e, e_at, e_of);
        clk = '1';
        await 1ns;
        print!("| q {}{}{}{}{}{}{}{}", q[7], q[6], q[5], q[4], q[3], q[2], q[1], q[0]);
        print!("| r {}{}{}{}{}{}{}{}", r[7], r[6], r[5], r[4], r[3], r[2], r[1], r[0]);
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "y_and 0U0XUX0X",
            "y_or 11XX1101",
            "y_xor 1UXXUX0X",
            "y_not 10XXUX10",
            "y_copy 01XZUWLH",
            "y_slice XZUW",
            "y_shl XZUWLH00",
            "y_shr 00001XZU",
            "y_sel 01XZUWLH",
            "y_add XXXXXXXX",
            "y_sum 01101010",
            "y_weak 00111010",
            "y_parts W101U0X0",
            "y_nest 110X1X1X",
            "y_put 01XZWWLH",
            "y_both 01XZU111",
            "n 0 2",
            "e U 1 X",
            "q 1UXXUX0X",
            "r UWUUUUUU",
        ]
    );
}

/// An array of tuples or structs prints as its elements, a local of the
/// testbench and a signal alike; stored as one value, it printed as one
/// number.
#[test]
fn arrays_of_structs_print_their_elements() {
    let printed = run(
        "prints",
        r#"module t;
use std::bits::unsigned;
enum K { Idle, Run }
struct S { pub k: K, pub n: unsigned<4>, pub ks: [K; 2] }
#[test] entity T {}
impl T {
    let sig: [S; 2];
    run: process {
        let pairs: [(Logic, Logic); 2] = [('1', '0'), ('Z', '1')];
        let kinds: [(unsigned<4>, K); 2] = [(3, K::Run), (4, K::Idle)];
        let nested: [[(K, Logic); 1]; 2] = [[(K::Run, '1')], [(K::Idle, 'X')]];
        sig[1] = S { .k = K::Run, .n = 8, .ks = [K::Idle, K::Run] };
        await 1ns;
        print!("| {:?}", pairs);
        print!("| {:?}", kinds);
        print!("| {:?}", nested);
        print!("| {:?}", sig[1]);
        print!("| {:?}", [sig[1], sig[1]]);
    }
}
"#,
    );
    let s = "S { k: Run, n: 8, ks: [Idle, Run] }";
    let twice = format!("[{s}, {s}]");
    let expected = [
        "[(1, 0), (Z, 1)]",
        "[(3, Run), (4, Idle)]",
        "[[(Run, 1)], [(Idle, X)]]",
        s,
        &twice,
    ];
    assert_eq!(printed, expected);
}

/// A waveform shows an enum, a `Logic`, a `real` and an array of an enum in
/// an element of an array of structs as it shows a signal of that type, not
/// as the bits of its code.
#[test]
fn waveforms_show_the_fields_of_elements_by_their_types() {
    let dir = build(
        "typed_waves",
        r#"module t;
enum K { Idle, Run }
struct In { pub kind: K, pub mark: Logic }
struct P { pub on: Bool, pub inner: In, pub r: real, pub ks: [K; 2] }
entity E { p: [P; 2] in, all: [P; 2] out }
impl E { all = p; }
#[test] entity T {}
impl T {
    let p: [P; 2] = [
        { .on = true, .inner = { .kind = K::Run, .mark = 'Z' }, .r = 1.5, .ks = [K::Run, K::Idle] },
        { .on = false, .inner = { .kind = K::Idle, .mark = '1' }, .r = -2.25, .ks = [K::Idle, K::Run] }
    ];
    let all: [P; 2];
    let e: E = { .p = p, .all = all };
    run: process { await 1ns; p[1].r = 0.5; await 1ns; }
}
"#,
    );
    let wave = dir.join("waves.vcd");
    let status = Command::new(dir.join("test")).arg("-o").arg(&wave).output();
    assert!(status.unwrap().status.success());
    let text = std::fs::read_to_string(wave).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    // What the variable at `path` is declared as, and its last value.
    let shown = |path: &str| {
        let mut open = Vec::new();
        let mut found = None;
        for line in text.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["$scope", "module", scope, "$end"] => open.push(*scope),
                ["$upscope", "$end"] => {
                    open.pop();
                }
                ["$var", kind, _, id, name, "$end"]
                    if format!("{}.{name}", open.join(".")).ends_with(path) =>
                {
                    assert!(found.replace((kind.to_string(), *id)).is_none(), "{text}");
                }
                _ => {}
            }
        }
        let (kind, id) = found.unwrap_or_else(|| panic!("no {path}: {text}"));
        let values = text.lines().filter(|line| !line.starts_with('$'));
        let last = values.filter_map(|line| line.strip_suffix(id)).next_back();
        format!("{kind} {}", last.unwrap_or("none").trim_end())
    };
    for (path, expected) in [
        ("all[0].on", "string strue"),
        ("all[0].inner.kind", "string sRun"),
        ("all[0].inner.mark", "wire z"),
        ("all[0].r", "real r1.5"),
        ("all[0].ks[0]", "string sRun"),
        ("all[0].ks[1]", "string sIdle"),
        ("all[1].on", "string sfalse"),
        ("all[1].inner.mark", "wire 1"),
        ("all[1].r", "real r0.5"),
        ("all[1].ks[1]", "string sRun"),
    ] {
        assert_eq!(shown(path), expected, "{path}\n{text}");
    }
}

/// One element of an array in a field of an element is written alone, at a
/// constant and at a runtime index, concurrently and in a clocked process,
/// and its neighbours keep theirs.
#[test]
fn an_element_of_an_array_in_an_element_is_written_alone() {
    let printed = run(
        "nested_writes",
        r#"module t;
use std::bits::unsigned;
use std::logic::Bit;
enum K { Idle, Run, Stop }
struct S { pub k: K, pub ks: [K; 2], pub w: [unsigned<4>; 2] }
entity A { a: [S; 2] out }
impl A { a[0].ks[1] = K::Run; a[0].ks[0] = K::Stop; a[0].w[1] = 3; a[0].w[0] = 5; a[0].k = K::Idle; a[1].w[0] = 6; a[1].w[1] = 7; a[1].ks[0] = K::Run; a[1].ks[1] = K::Idle; a[1].k = K::Stop; }
entity B { clk: Bit in, i: integer<0..1> in, j: integer<0..1> in, n: unsigned<4> in, a: [S; 2] out }
impl B { process { if clk.rising() { a[0].w[1] = n; a[1].w[j] = n + 1; a[i].w[0] = n + 2; a[i].ks[j] = K::Stop; } } }
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let i: integer<0..1> = 0; let j: integer<0..1> = 1; let n: unsigned<4> = 1; let x: [S; 2]; let y: [S; 2];
    let a: A = { .a = x }; let b: B = { .clk = clk, .i = i, .j = j, .n = n, .a = y };
    process {
        await 1ns; print!("| {:?} {:?}", x[0], x[1]);
        clk = '1'; await 1ns; print!("| {:?} {:?}", y[0], y[1]);
        clk = '0'; i = 1; j = 0; n = 8; await 1ns; clk = '1'; await 1ns; print!("| {:?} {:?}", y[0], y[1]);
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "S { k: Idle, ks: [Stop, Run], w: [5, 3] } S { k: Stop, ks: [Run, Idle], w: [6, 7] }",
            "S { k: Idle, ks: [Idle, Stop], w: [3, 1] } S { k: Idle, ks: [Idle, Idle], w: [UUUU, 2] }",
            "S { k: Idle, ks: [Idle, Stop], w: [3, 8] } S { k: Idle, ks: [Stop, Idle], w: [10, 2] }",
        ]
    );
}

/// Fields of one element that several processes write resolve field by
/// field: a process that writes one of them drives only that one, and the
/// others are whoever's write them. Such an element read as undriven. A
/// process holds what it wrote, and gives way by writing `'Z'`.
#[test]
fn shared_fields_of_an_element_resolve_by_field() {
    let printed = run(
        "shared_fields",
        r#"module t;
use std::logic::Logic;
use std::bits::unsigned;
struct P { pub a: unsigned<4>, pub b: unsigned<2> }
// A field each, and `b` of element 1 of both.
entity X { en: Logic in, e2: Logic in, r: [P; 2] out }
impl X {
    process { if en == '1' { r[1].a = 5; r[1].b = 1; r[0].a = 9; } else { r[1].b = "ZZ"; } }
    process { if e2 == '1' { r[1].b = 2; r[0].b = 3; } else { r[1].b = "ZZ"; } }
}
#[test] entity T {}
impl T {
    let en: Logic = '0'; let e2: Logic = '0'; let x: [P; 2];
    let ix: X = { .en = en, .e2 = e2, .r = x };
    process {
        for i in 0..5 {
            await 1ns;
            print!("| {} x1a {:?} x1b {:?} x0a {:?} x0b {:?}", i, [x[1].a[3], x[1].a[2], x[1].a[1], x[1].a[0]], [x[1].b[1], x[1].b[0]], [x[0].a[3], x[0].a[2], x[0].a[1], x[0].a[0]], [x[0].b[1], x[0].b[0]]);
            en = if i == 0 or i == 4 { '1' } else { '0' }; e2 = if i == 2 or i == 4 { '1' } else { '0' };
        }
        await 1ns;
        print!("| both x1b {:?}", [x[1].b[1], x[1].b[0]]);
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "0 x1a UUUU x1b ZZ x0a UUUU x0b UU",
            "1 x1a 0101 x1b 01 x0a 1001 x0b UU",
            "2 x1a 0101 x1b ZZ x0a 1001 x0b UU",
            "3 x1a 0101 x1b 10 x0a 1001 x0b 11",
            "4 x1a 0101 x1b ZZ x0a 1001 x0b 11",
            "5 x1a 0101 x1b XX x0a 1001 x0b 11",
            "both x1b ZZ",
        ]
    );
    // Concurrent drivers, a nested field, and an element a runtime index
    // names: `b` is 10, and 01 under `en`; `m` is 110 under `en` and 011
    // under `e2`; `a` of element `k` is 1001, of element 2 1100 under `en`.
    let printed = run(
        "shared_nested_fields",
        r#"module t;
use std::logic::Logic;
use std::bits::unsigned;
struct In { pub m: unsigned<3> }
struct P { pub a: unsigned<4>, pub b: unsigned<2>, pub n: In }
entity C { en: Logic in, e2: Logic in, k: integer<0..2> in, r: [P; 3] out }
impl C {
    r[1].b = 2;
    if en == '1' { r[1].b = 1; r[1].n.m = 6; r[2].a = 12; } else { r[1].b = "ZZ"; r[1].n.m = "ZZZ"; r[2].a = "ZZZZ"; }
    process { if e2 == '1' { r[1].n.m = 3; } else { r[1].n.m = "ZZZ"; } }
    process { r[2].a = "ZZZZ"; r[k].a = 9; }
    r[0].b = 3;
}
#[test] entity T {}
impl T {
    let en: Logic = '0'; let e2: Logic = '0'; let k: integer<0..2> = 0; let r: [P; 3];
    let c: C = { .en = en, .e2 = e2, .k = k, .r = r };
    process {
        for i in 0..4 {
            await 1ns;
            print!("| {} b1 {}{} m1 {}{}{} a2 {}{}{}{} a0 {}{}{}{} b0 {}{}", i, r[1].b[1], r[1].b[0], r[1].n.m[2], r[1].n.m[1], r[1].n.m[0], r[2].a[3], r[2].a[2], r[2].a[1], r[2].a[0], r[0].a[3], r[0].a[2], r[0].a[1], r[0].a[0], r[0].b[1], r[0].b[0]);
            en = if i == 0 or i == 2 { '1' } else { '0' }; e2 = if i == 1 or i == 2 { '1' } else { '0' }; k = if i == 2 { 2 } else { 0 };
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "0 b1 10 m1 ZZZ a2 ZZZZ a0 1001 b0 11",
            "1 b1 XX m1 110 a2 1100 a0 1001 b0 11",
            "2 b1 10 m1 011 a2 ZZZZ a0 1001 b0 11",
            "3 b1 XX m1 X1X a2 1X0X a0 1001 b0 11",
            "4 b1 10 m1 ZZZ a2 ZZZZ a0 1001 b0 11",
        ]
    );
    // Two fields through one runtime index and one through another, beside a
    // driver of every `b` and one of `r[1].c`, both 101.
    let printed = run(
        "indexed_fields",
        r#"module t;
use std::logic::Logic;
use std::bits::unsigned;
struct P { pub a: unsigned<4>, pub b: unsigned<2>, pub c: unsigned<3> }
// Two fields through one index, one twice, beside a driver of each other one.
entity C { en: Logic in, k: integer<0..2> in, j: integer<0..2> in, r: [P; 3] out }
impl C {
    process { r[1].c = "ZZZ"; if en == '1' { r[k].a = 9; r[k].c = 5; r[j].a = 6; } }
    r[0].b = 3; r[1].b = 1; r[2].b = 2;
    process { r[1].c = 5; }
}
#[test] entity T {}
impl T {
    let en: Logic = '1'; let k: integer<0..2> = 0; let j: integer<0..2> = 1; let r: [P; 3];
    let c: C = { .en = en, .k = k, .j = j, .r = r };
    process {
        for i in 0..3 {
            await 1ns;
            for e in 0..2 { print!("| {} {} a {}{}{}{} b {}{} c {}{}{}", i, e, r[e].a[3], r[e].a[2], r[e].a[1], r[e].a[0], r[e].b[1], r[e].b[0], r[e].c[2], r[e].c[1], r[e].c[0]); }
            // The indices move while `en` is still set, and `en` falls after
            // them: written together they would change in one delta cycle, and
            // the last round would write nothing.
            k = if i == 0 { 2 } else { 1 }; j = if i == 1 { 1 } else { 0 }; await 1ns;
            en = if i == 2 { '0' } else { '1' };
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "0 0 a 1001 b 11 c 101",
            "0 1 a 0110 b 01 c 101",
            "0 2 a UUUU b 10 c UUU",
            "1 0 a 0110 b 11 c 101",
            "1 1 a 0110 b 01 c 101",
            "1 2 a 1001 b 10 c 101",
            "2 0 a 0110 b 11 c 101",
            "2 1 a 0110 b 01 c 101",
            "2 2 a 1001 b 10 c 101",
            "3 0 a 0110 b 11 c 101",
            "3 1 a 1001 b 01 c 101",
            "3 2 a 1001 b 10 c 101",
        ]
    );
}

/// The same of slices of one vector of an array: bits 2 and 1 have two
/// drivers, and bits 3 and 0 one, which holds.
#[test]
fn shared_bits_of_an_element_resolve_by_bit() {
    let printed = run(
        "shared_bits",
        r#"module t;
use std::logic::Logic;
use std::bits::unsigned;
entity Y { en: Logic in, e2: Logic in, r: [unsigned<4>; 2] out }
impl Y {
    process { if en == '1' { r[1][3..1] = "101"; } else { r[1][2..1] = "ZZ"; } }
    process { if e2 == '1' { r[1][2..0] = "011"; } else { r[1][2..1] = "ZZ"; } r[0] = 6; }
}
#[test] entity T {}
impl T {
    let en: Logic = '0'; let e2: Logic = '0'; let y: [unsigned<4>; 2];
    let iy: Y = { .en = en, .e2 = e2, .r = y };
    process {
        for i in 0..5 {
            await 1ns;
            print!("| {} {:?} {}", i, [y[1][3], y[1][2], y[1][1], y[1][0]], y[0]);
            en = if i == 0 or i == 4 { '1' } else { '0' }; e2 = if i == 2 or i == 4 { '1' } else { '0' };
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        ["0 UZZU 6", "1 101U 6", "2 1ZZU 6", "3 1011 6", "4 1ZZ1 6", "5 1011 6"]
    );
}

/// Writes of some bits of a vector in an array leave the others as the
/// writes before them did, whether they name them by constants or at run
/// time: each wrote the whole vector back as it was before the first.
#[test]
fn writes_of_bits_of_an_element_add_up() {
    let printed = run(
        "element_bits",
        r#"module t;
use std::logic::Logic;
use std::logic::Bit;
use std::bits::unsigned;
enum K { A, B }
struct N { pub p: unsigned<3>, pub b: unsigned<6>, pub k: K }
entity D { clk: Bit in, i: integer<0..1> in, j: integer<0..5> in, r: [N; 2] out, t: [unsigned<6>; 2] out, w: [unsigned<70>; 2] out }
impl D {
    process { if clk.rising() { r[i].b[j] = '1'; r[i].b[5] = 'X'; r[1].p = 5; t[1][0] = '1'; t[1][3] = '0'; t[1][5..4] = "1Z"; t[i][j] = 'X'; w[i][69..66] = "10X1"; w[i][j] = '1'; w[i][65] = 'Z'; } }
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let i: integer<0..1> = 1; let j: integer<0..5> = 1;
    let r: [N; 2]; let t: [unsigned<6>; 2]; let w: [unsigned<70>; 2];
    let u: D = { .clk = clk, .i = i, .j = j, .r = r, .t = t, .w = w };
    process {
        for n in 0..1 {
            await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns;
            print!("| {}{}{}{}{}{} {} | {}{}{}{}{}{} | {}{}{}{}{} {}{}{}", r[1].b[5], r[1].b[4], r[1].b[3], r[1].b[2], r[1].b[1], r[1].b[0], r[1].p, t[1][5], t[1][4], t[1][3], t[1][2], t[1][1], t[1][0], w[1][69], w[1][68], w[1][67], w[1][66], w[1][65], w[1][2], w[1][1], w[1][0]);
            j = 2;
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "XUUU1U 5 | 1Z0UX1 | 10X1Z U1U",
            "XUU11U 5 | 1Z0XX1 | 10X1Z 11U",
        ]
    );
}

/// The bits nothing writes of a vector in an array keep what they are
/// declared with when others of it are written, by one process or several
/// statements and beside any field: they have no driver, as in VHDL. So does
/// a vector or an element of codes nothing writes. They read `'Z'`.
#[test]
fn bits_of_an_element_that_nothing_writes_keep_their_declared_value() {
    let printed = run(
        "unwritten_bits",
        r#"module t;
use std::logic::Logic;
use std::bits::unsigned;
enum K { A, B }
struct M { pub k: K, pub b: unsigned<4> }
entity C { r: [M; 2] out, t: [unsigned<4>; 2] out, l: [Logic; 3] out }
impl C {
    let rr: [M; 2] = [M { .k = K::A, .b = "HHHH" }, M { .k = K::A, .b = "LLLL" }];
    let tt: [unsigned<4>; 2] = ["HHHH", "LHLH"];
    let ll: [Logic; 3] = ['L', 'L', 'H'];
    rr[1].k = K::B; rr[1].b[0] = '1'; rr[1].b[3] = '1'; tt[1][0] = '1'; tt[1][3] = '1'; ll[1] = '1';
    r = rr; t = tt; l = ll;
}
entity P { r: [M; 2] out, t: [unsigned<4>; 2] out, l: [Logic; 3] out }
impl P {
    let rr: [M; 2] = [M { .k = K::A, .b = "HHHH" }, M { .k = K::A, .b = "LLLL" }];
    let tt: [unsigned<4>; 2] = ["HHHH", "LHLH"];
    let ll: [Logic; 3] = ['L', 'L', 'H'];
    process { rr[1].k = K::B; rr[1].b[0] = '1'; rr[1].b[3] = '1'; tt[1][0] = '1'; tt[1][3] = '1'; ll[1] = '1'; }
    r = rr; t = tt; l = ll;
}
#[test] entity T {}
impl T {
    let a: [M; 2]; let b: [unsigned<4>; 2]; let c: [Logic; 3]; let x: C = { .r = a, .t = b, .l = c };
    let d: [M; 2]; let e: [unsigned<4>; 2]; let f: [Logic; 3]; let y: P = { .r = d, .t = e, .l = f };
    await 1ns;
    print!("| {:?} {}{}{}{} {}{}{}{} | {}{}{}{} {}{}{}{} | {}{}{}", a[1].k, a[1].b[3], a[1].b[2], a[1].b[1], a[1].b[0], a[0].b[3], a[0].b[2], a[0].b[1], a[0].b[0], b[1][3], b[1][2], b[1][1], b[1][0], b[0][3], b[0][2], b[0][1], b[0][0], c[0], c[1], c[2]);
    print!("| {:?} {}{}{}{} {}{}{}{} | {}{}{}{} {}{}{}{} | {}{}{}", d[1].k, d[1].b[3], d[1].b[2], d[1].b[1], d[1].b[0], d[0].b[3], d[0].b[2], d[0].b[1], d[0].b[0], e[1][3], e[1][2], e[1][1], e[1][0], e[0][3], e[0][2], e[0][1], e[0][0], f[0], f[1], f[2]);
}
"#,
    );
    assert_eq!(
        printed,
        [
            "B 1LL1 HHHH | 1HL1 HHHH | L1H",
            "B 1LL1 HHHH | 1HL1 HHHH | L1H",
        ]
    );
}

/// What several processes write of an element resolves by its own type: a
/// vector, one code, an element of an array of codes or of vectors, beside an
/// enum field that one process writes. A tri-state line in an array of buses.
#[test]
fn every_kind_of_shared_field_resolves() {
    let printed = run(
        "shared_kinds",
        r#"module t;
use std::logic::Logic;
use std::bits::unsigned;
enum K { A, B }
struct M { pub k: K, pub l: Logic, pub b: unsigned<2>, pub ls: [Logic; 2], pub vs: [unsigned<2>; 2] }
entity C { en: Logic in, e2: Logic in, i: integer<0..1> in, r: [M; 2] out }
impl C {
    process { if en == '1' { r[1].l = '1'; r[1].b = 1; r[1].ls[0] = '1'; r[1].vs[1] = 2; r[0].l = '0'; } else { r[1].l = 'Z'; r[1].b = "ZZ"; r[1].ls[0] = 'Z'; r[1].vs[1] = "ZZ"; } r[1].k = K::B; }
    process { if e2 == '1' { r[1].l = '0'; r[1].b = 3; r[1].ls[0] = '1'; r[1].ls[1] = '0'; r[1].vs[1] = 1; r[i].vs[0] = 3; } else { r[1].l = 'Z'; r[1].b = "ZZ"; r[1].ls[0] = 'Z'; r[1].vs[1] = "ZZ"; } }
    r[0].b = 2;
}
struct W { pub l: Logic, pub d: unsigned<2> }
entity Tri { en: Logic in, v: Logic in, w: [W; 2] out }
impl Tri { w[0].l = if en == '1' { v } else { 'Z' }; w[0].l = if en == '0' { '1' } else { 'Z' }; w[1].l = 'H'; w[1].l = v; w[1].d = 2; }
#[test] entity T {}
impl T {
    let en: Logic = '0'; let e2: Logic = '0'; let i: integer<0..1> = 0; let r: [M; 2]; let c: C = { .en = en, .e2 = e2, .i = i, .r = r };
    let w: [W; 2]; let v: Logic = '0'; let t: Tri = { .en = en, .v = v, .w = w };
    process {
        for n in 0..5 {
            await 1ns;
            for e in 0..1 { print!("| {} r{} {:?} l {} b {}{} ls {}{} vs {}{} {}{}", n, e, r[e].k, r[e].l, r[e].b[1], r[e].b[0], r[e].ls[0], r[e].ls[1], r[e].vs[0][1], r[e].vs[0][0], r[e].vs[1][1], r[e].vs[1][0]); }
            print!("| {} w {} {} {}{}", n, w[0].l, w[1].l, w[1].d[1], w[1].d[0]);
            en = if n == 0 or n == 2 { '1' } else { '0' }; e2 = if n == 1 or n == 2 { '1' } else { '0' }; i = if n == 2 { 1 } else { 0 }; v = if n == 2 { '1' } else { '0' };
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "0 r0 A l U b 10 ls UU vs UU UU",
            "0 r1 B l Z b ZZ ls ZU vs UU ZZ",
            "0 w 1 0 10",
            "1 r0 A l 0 b 10 ls UU vs UU UU",
            "1 r1 B l 1 b 01 ls 1U vs UU 10",
            "1 w 0 0 10",
            "2 r0 A l 0 b 10 ls UU vs 11 UU",
            "2 r1 B l 0 b 11 ls 10 vs UU 01",
            "2 w 1 0 10",
            "3 r0 A l 0 b 10 ls UU vs 11 UU",
            "3 r1 B l X b X1 ls 10 vs 11 XX",
            "3 w 1 1 10",
            "4 r0 A l 0 b 10 ls UU vs 11 UU",
            "4 r1 B l Z b ZZ ls Z0 vs 11 ZZ",
            "4 w 1 0 10",
            "5 r0 A l 0 b 10 ls UU vs 11 UU",
            "5 r1 B l Z b ZZ ls Z0 vs 11 ZZ",
            "5 w 1 0 10",
        ]
    );
}

/// The same in a struct in a struct, with a user's own `Resolve`, at unknown
/// indices, and beside a field a clocked process writes.
#[test]
fn nested_and_user_resolved_fields_resolve() {
    let printed = run(
        "shared_nested",
        r#"module t;
use std::logic::Logic;
use std::logic::Bit;
use std::bits::unsigned;
use std::ops::Resolve;
enum Lvl { Off, Weak, Strong }
impl Resolve for Lvl { fn resolve(other: Self) -> Self { return if self == Lvl::Strong or other == Lvl::Strong { Lvl::Strong } else if self == Lvl::Weak or other == Lvl::Weak { Lvl::Weak } else { Lvl::Off }; } }
struct In { pub l: Logic, pub v: Lvl, pub d: [unsigned<2>; 2] }
struct M { pub id: unsigned<3>, pub n: In, pub ok: Bool }
entity C { clk: Bit in, en: Logic in, e2: Logic in, i: integer<0..2> in, j: integer<0..1> in, r: [M; 3] out }
impl C {
    process { if clk.rising() { r[1].id = 6; r[2].id = 5; } }
    process { r[1].n.l = 'Z'; r[1].n.v = Lvl::Off; r[1].n.d[1] = "ZZ"; if e2 == '1' { r[1].n.l = '1'; r[i].n.v = Lvl::Strong; r[i].n.d[j] = 1; } r[0].ok = true; }
    process { r[1].n.d[1] = if en == '1' { "10" } else { "ZZ" }; r[2].ok = true; r[0].n.l = 'L'; }
    r[1].n.v = Lvl::Weak; r[1].n.l = en;
    r[0].n.l = if en == '1' { '1' } else { 'Z' };
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let en: Logic = '0'; let e2: Logic = '0'; let i: integer<0..2> = 0; let j: integer<0..1> = 0; let r: [M; 3];
    let c: C = { .clk = clk, .en = en, .e2 = e2, .i = i, .j = j, .r = r };
    process {
        for n in 0..6 {
            await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns;
            for e in 0..2 { print!("| {} r{} id {}{}{} l {} v {:?} d {}{} {}{} ok {}", n, e, r[e].id[2], r[e].id[1], r[e].id[0], r[e].n.l, r[e].n.v, r[e].n.d[0][1], r[e].n.d[0][0], r[e].n.d[1][1], r[e].n.d[1][0], r[e].ok); }
            en = if n == 0 or n == 3 { '1' } else { '0' }; e2 = if n == 1 or n == 3 or n == 4 { '1' } else { '0' }; i = if n == 5 { 2 } else { 1 }; j = if n == 3 { 1 } else { 0 };
        }
    }
}
"#,
    );
    assert_eq!(
        printed,
        [
            "0 r0 id UUU l L v Off d UU UU ok true",
            "0 r1 id 110 l 0 v Weak d UU ZZ ok false",
            "0 r2 id 101 l U v Off d UU UU ok true",
            "1 r0 id UUU l 1 v Off d UU UU ok true",
            "1 r1 id 110 l 1 v Weak d UU 10 ok false",
            "1 r2 id 101 l U v Off d UU UU ok true",
            "2 r0 id UUU l L v Off d UU UU ok true",
            "2 r1 id 110 l X v Strong d 01 ZZ ok false",
            "2 r2 id 101 l U v Off d UU UU ok true",
            "3 r0 id UUU l L v Off d UU UU ok true",
            "3 r1 id 110 l 0 v Weak d 01 ZZ ok false",
            "3 r2 id 101 l U v Off d UU UU ok true",
            "4 r0 id UUU l 1 v Off d UU UU ok true",
            "4 r1 id 110 l 1 v Strong d 01 XX ok false",
            "4 r2 id 101 l U v Off d UU UU ok true",
            "5 r0 id UUU l L v Off d UU UU ok true",
            "5 r1 id 110 l X v Strong d 01 ZZ ok false",
            "5 r2 id 101 l U v Off d UU UU ok true",
            "6 r0 id UUU l L v Off d UU UU ok true",
            "6 r1 id 110 l 0 v Weak d 01 ZZ ok false",
            "6 r2 id 101 l U v Off d UU UU ok true",
        ]
    );
}
