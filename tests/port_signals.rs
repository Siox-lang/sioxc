//! A port connected to a signal is that signal, as in VHDL: it changes in the
//! same delta cycle, however many instances the connection passes.
//!
//! Each connection used to copy, a delta cycle later. A clock then reached a
//! register behind a port after the data it was to sample had changed, so the
//! register was a cycle early.

use std::path::PathBuf;
use std::process::Command;

fn build(name: &str, src: &str, arguments: &[&str]) -> (PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_port_signals_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, src).unwrap();
    let bin = dir.join(format!("{name}.bin"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
    command
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test"])
        .arg(&file)
        .args(arguments);
    if arguments.is_empty() {
        command.arg("-o").arg(&bin);
    }
    let built = command.output().unwrap();
    let text = String::from_utf8_lossy(&built.stdout).to_string();
    assert!(
        built.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&built.stderr)
    );
    (bin, text)
}

fn run(name: &str, src: &str) -> String {
    let (bin, _) = build(name, src, &[]);
    let ran = Command::new(bin).output().unwrap();
    String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr)
}

// `Reg` only listens on its `inout` port, so it releases it: a port of that
// mode that nothing assigns drives `'U'`, as in VHDL.
const RACE: &str = "module m;
use std::logic::{Bit, Logic};
entity Reg { clk: Bit in, d: Logic inout, q: Logic out }
impl Reg { d = 'Z'; process { if clk.rising() { q = d; } } }
entity Mid { clk: Bit in, d: Logic inout, q: Logic out }
impl Mid { let r: Reg = { .clk = clk, .d = d, .q = q }; }
entity Top { clk: Bit in, q0: Logic out, q2: Logic out }
impl Top {
    let net: Logic;
    let cnt: Logic = '0';
    process { if clk.rising() { cnt = not cnt; } }
    net = cnt;
    let a: Reg = { .clk = clk, .d = net, .q = q0 };
    let b: Mid = { .clk = clk, .d = net, .q = q2 };
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let q0: Logic; let q2: Logic;
    let t: Top = { .clk = clk, .q0 = q0, .q2 = q2 };
    process {
        await 1ns;
        for i in 0..2 { clk = '1'; await 1ns; print!(\"{} {}\", q0, q2); clk = '0'; await 1ns; }
    }
}
";

#[test]
fn a_clock_reaches_every_depth_in_the_same_delta() {
    let out = run("race", RACE);
    assert!(
        out.contains("'0' '0'\n'1' '1'\n'0' '0'\n"),
        "every register samples the same edge:\n{out}"
    );
}

#[test]
fn a_connection_is_no_process() {
    let (_, ir) = build("race_ir", RACE, &["--emit", "ir"]);
    assert!(!ir.contains("Combinational"), "{ir}");
}

/// The clock leaves one instance through an `out` port and enters another, and
/// a struct port and an array port carry data beside it.
#[test]
fn out_ports_and_composite_ports_add_no_delta() {
    let out = run(
        "composite",
        "module m;
use std::logic::{Bit, Logic};
use std::bits::unsigned;
struct Beat { pub data: unsigned<8>, pub last: Logic }
entity Source { clk: Bit in, clkOut: Bit out, beat: Beat out, lanes: [unsigned<4>; 2] out }
impl Source {
    let n: unsigned<8> = 0;
    clkOut = clk;
    process { if clk.rising() { n = n + 1; } }
    beat.data = n; beat.last = n[0]; lanes[0] = n[3..0]; lanes[1] = n[3..0] + 1;
}
entity Sink { clk: Bit in, beat: Beat in, lanes: [unsigned<4>; 2] in, got: unsigned<8> out, last: Logic out, sum: unsigned<4> out }
impl Sink {
    process { if clk.rising() { got = beat.data; last = beat.last; sum = lanes[0] + lanes[1]; } }
}
entity Wrap { clk: Bit in, beat: Beat in, lanes: [unsigned<4>; 2] in, got: unsigned<8> out, last: Logic out, sum: unsigned<4> out }
impl Wrap {
    let s: Sink = { .clk = clk, .beat = beat, .lanes = lanes, .got = got, .last = last, .sum = sum };
}
entity Top { clk: Bit in, got: unsigned<8> out, last: Logic out, sum: unsigned<4> out }
impl Top {
    let late: Bit; let beat: Beat; let lanes: [unsigned<4>; 2];
    let s: Source = { .clk = clk, .clkOut = late, .beat = beat, .lanes = lanes };
    let w: Wrap = { .clk = clk, .beat = beat, .lanes = lanes, .got = got, .last = last, .sum = sum };
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let got: unsigned<8>; let last: Logic; let sum: unsigned<4>;
    let t: Top = { .clk = clk, .got = got, .last = last, .sum = sum };
    process {
        await 1ns;
        for i in 0..2 { clk = '1'; await 1ns; print!(\"{} {} {}\", got, last, sum); clk = '0'; await 1ns; }
    }
}
",
    );
    for line in ["0 '0' 1\n", "1 '1' 3\n", "2 '0' 5\n"] {
        assert!(out.contains(line), "`{line}` is missing:\n{out}");
    }
}

/// The port numbers its elements itself, whatever the signal's range is.
#[test]
fn a_port_keeps_its_own_index_range() {
    let out = run(
        "ranges",
        "module m;
use std::logic::Bit;
entity Pick { v: [Bit; 0..3] in, k: integer<0..3> in, first: Bit out, at: Bit out }
impl Pick { first = v[0]; at = v[k]; }
entity Top { v: [Bit; 3..0] in, k: integer<0..3> in, first: Bit out, at: Bit out, own: Bit out }
impl Top {
    own = v[0];
    let p: Pick = { .v = v, .k = k, .first = first, .at = at };
}
#[test] entity T {}
impl T {
    let v: [Bit; 3..0] = ['1', '0', '0', '0']; let k: integer<0..3> = 0;
    let first: Bit; let at: Bit; let own: Bit;
    let t: Top = { .v = v, .k = k, .first = first, .at = at, .own = own };
    process { await 1ns; print!(\"{} {} {}\", first, at, own); k = 3; await 1ns; print!(\"{} {} {}\", first, at, own); }
}
",
    );
    assert!(out.contains("'1' '1' '0'\n'1' '0' '0'\n"), "{out}");
}

/// A ranged port still checks what arrives, and names itself.
#[test]
fn a_ranged_port_is_still_checked() {
    let out = run(
        "ranged",
        "module m;
entity Small { v: integer<0..7> in, y: integer out }
impl Small { y = v; }
entity Top { v: integer in, y: integer out }
impl Top { let s: Small = { .v = v, .y = y }; }
#[test] entity T {}
impl T {
    let v: integer = 3; let y: integer;
    let t: Top = { .v = v, .y = y };
    process { await 1ns; print!(\"{}\", y); v = 9; await 1ns; print!(\"unreachable\"); }
}
",
    );
    assert!(out.contains("3\n") && !out.contains("unreachable"), "{out}");
    assert!(out.contains("`T.t.s.v` left its range 0..7"), "{out}");
}

/// Every name of a shared signal shows its value in a waveform.
#[test]
fn a_waveform_shows_every_connected_name() {
    let (bin, _) = build("wave", RACE, &[]);
    let vcd = bin.with_extension("vcd");
    let ran = Command::new(&bin).arg("-o").arg(&vcd).output().unwrap();
    assert!(ran.status.success());
    let text = std::fs::read_to_string(&vcd).unwrap();
    let mut scope: Vec<&str> = Vec::new();
    let (mut clocks, mut data) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["$scope", _, name, "$end"] => scope.push(name),
            ["$upscope", "$end"] => {
                scope.pop();
            }
            ["$var", _, _, id, "clk", ..] => clocks.push((scope.join("."), id.to_string())),
            ["$var", _, _, id, "d" | "net", ..] => data.push(id.to_string()),
            _ => {}
        }
    }
    assert!(clocks.len() >= 4, "{text}");
    for (name, id) in clocks {
        let rises = text
            .lines()
            .filter(|line| *line == format!("1{id}"))
            .count();
        assert_eq!(rises, 3, "{name}\n{text}");
    }
    // An `inout` port is its net, whose waveform it had not shown.
    assert_eq!(data.len(), 4, "{text}");
    assert!(data.iter().all(|id| *id == data[0]), "{text}");
}

/// Instances in an array share the clock, though a runtime index selects one
/// of them to write, which names the signals of all as its place.
#[test]
fn an_instance_array_shares_its_clock() {
    let source = "module m;
use std::logic::Bit;
use std::bits::unsigned;
entity Cell { clk: Bit in, d: unsigned<4> in, q: unsigned<4> out }
impl Cell {
    let v: unsigned<4> = 0;
    let we: Bit;
    let din: unsigned<4>;
    pub fn load(n: unsigned<4>) { we = '1'; din = n; }
    store: process { if clk.rising() { q = d + v; if we == '1' { v = din; } } }
}
entity Top { clk: Bit in, k: integer<0..1> in, first: unsigned<4> out, last: unsigned<4> out }
impl Top {
    let n: unsigned<4> = 0;
    let cells: [Cell; 2];
    for i in 0..1 { cells[i] = { .clk = clk, .d = n }; }
    count: process { if clk.rising() { n = n + 1; } }
    go: process { if k > 0 { cells[k].load(5); } }
    first = cells[0].q;
    last = cells[1].q;
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let k: integer<0..1> = 0; let first: unsigned<4>; let last: unsigned<4>;
    let t: Top = { .clk = clk, .k = k, .first = first, .last = last };
    process {
        await 1ns;
        for i in 0..2 { clk = '1'; await 1ns; print!(\"{} {}\", first, last); clk = '0'; k = 1; await 1ns; }
    }
}
";
    let out = run("cells", source);
    assert!(out.contains("0 0\n1 1\n2 7\n"), "{out}");
    let (_, ir) = build("cells_ir", source, &["--emit", "ir"]);
    assert!(!ir.contains("<hardware:T.t.cells[0].clk>"), "{ir}");
}

/// `v::event` of a connected port is a `Bool`, not as wide as the port.
#[test]
fn an_event_of_a_vector_port_is_one_bit() {
    let out = run(
        "event",
        "module m;
use std::bits::unsigned;
entity Count { v: unsigned<4> in, n: integer out }
impl Count { process { if v::event { n = n + 1; } } }
entity Inner { v: unsigned<4> in, n: integer out }
impl Inner { let c: Count = { .v = v, .n = n }; }
entity Top { a: unsigned<4> in, n: integer out }
impl Top { let v: unsigned<4> = 0; v = a; let i: Inner = { .v = v, .n = n }; }
#[test] entity T {}
impl T {
    let a: unsigned<4> = 0; let n: integer;
    let t: Top = { .a = a, .n = n };
    process { await 1ns; a = 2; await 1ns; a = 3; await 1ns; print!(\"events {}\", n); }
}
",
    );
    assert!(out.contains("events 2"), "{out}");
}
