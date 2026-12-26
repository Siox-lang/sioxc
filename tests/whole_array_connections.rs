//! An array handed whole to a port, `.a = w`, is connected element by
//! element where both sides are bundles of wires: the port's array is taken
//! apart with the one it is connected to, and each element of the port is the
//! element it copies. Kept whole, every process of a stage woke for a change
//! of any element: 16 stages over arrays of 16 took 3,292 ns a step and take
//! 428. Where one side is a memory, read by an index at run time, both stay
//! one signal.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Two levels of instances pass arrays on, by element inside.
const WIRES: &str = "module m; use std::logic::*; use std::bits::*;
entity Stage { a: [unsigned<8>; 4] in, y: [unsigned<8>; 4] out }
impl Stage { y[0] = a[0] + 1; y[1] = a[1] + 2; y[2] = a[2]; y[3] = a[3] + a[0]; }
entity Mid { a: [unsigned<8>; 4] in, y: [unsigned<8>; 4] out }
impl Mid { let m: [unsigned<8>; 4]; let s0: Stage = { .a = a, .y = m }; let s1: Stage = { .a = m, .y = y }; }
entity Top { a: unsigned<8> in, y: unsigned<8> out, z: unsigned<8> out }
impl Top { let w0: [unsigned<8>; 4] = [1, 2, 3, 4]; let w1: [unsigned<8>; 4]; let w2: [unsigned<8>; 4];
w0[0] = a; w0[2] = a + 3;
let s0: Mid = { .a = w0, .y = w1 }; let s1: Stage = { .a = w1, .y = w2 };
y = w2[0] + w2[3]; z = w2[1]; }
#[test] entity T {}
impl T { let a: unsigned<8> = 0; let y: unsigned<8>; let z: unsigned<8>; let t: Top = { .a = a, .y = y, .z = z };
process { await 1ns; print!(\"start {} {}\", y, z); for i in 1..5 { a = unsigned<8>(i % 256); await 1ns; print!(\"{} {}\", y, z); }
  a = \"X000000Z\"; await 1ns; print!(\"codes {} {} {}\", y[7] == 'X', y[0] == 'X', z); a = 9; await 1ns; print!(\"{} {}\", y, z); } }
";

/// `v` reaches a port that is read by an index at run time, so it and the
/// output that drives it stay whole; `w` and the input it feeds do not.
const MEMORY: &str = "module m; use std::logic::*; use std::bits::*;
entity Ram { m: [unsigned<8>; 4] in, at: unsigned<2> in, q: unsigned<8> out }
impl Ram { q = m[integer(at)]; }
entity Pass { a: [unsigned<8>; 4] in, y: [unsigned<8>; 4] out }
impl Pass { y[0] = a[0]; y[1] = a[1]; y[2] = a[2]; y[3] = a[3]; }
entity Top { a: unsigned<8> in, at: unsigned<2> in, q: unsigned<8> out }
impl Top { let w: [unsigned<8>; 4]; let v: [unsigned<8>; 4];
w[0] = a; w[1] = a + 1; w[2] = a + 2; w[3] = a + 3;
let p: Pass = { .a = w, .y = v };
let r: Ram = { .m = v, .at = at, .q = q }; }
#[test] entity T {}
impl T { let a: unsigned<8> = 0; let at: unsigned<2> = 0; let q: unsigned<8>; let t: Top = { .a = a, .at = at, .q = q };
process { for i in 1..5 { a = unsigned<8>(i * 10); at = unsigned<2>(i % 4); await 1ns; print!(\"{}\", q); } } }
";

/// Arrays of structs through ports, one element of them clocked.
const STRUCTS: &str = "module m; use std::logic::*; use std::bits::*;
enum Op { Idle, Go }
struct I { pub n: integer<0..9>, pub op: Op }
struct P { pub x: unsigned<8>, pub v: Logic, pub i: I }
entity Pass { a: [P; 3] in, y: [P; 3] out, clk: Logic in }
impl Pass { y[0].x = a[0].x + 1; y[0].v = a[0].v; y[0].i = a[0].i; y[1] = a[1];
  if clk.rising() { y[2] = a[2]; } }
entity Top { clk: Logic in, a: unsigned<8> in, n: integer<0..9> in, y: unsigned<8> out, m: integer<0..9> out, go: Logic out, r: unsigned<8> out }
impl Top { let w0: [P; 3]; let w1: [P; 3]; let w2: [P; 3];
w0[0].x = a; w0[0].v = '1'; w0[0].i.n = n; w0[0].i.op = Op::Go;
w0[1].x = a + 5; w0[1].v = '0'; w0[1].i.n = n; w0[1].i.op = Op::Idle;
w0[2].x = a + 7; w0[2].v = '0'; w0[2].i.n = 3; w0[2].i.op = Op::Idle;
let s0: Pass = { .a = w0, .y = w1, .clk = clk }; let s1: Pass = { .a = w1, .y = w2, .clk = clk };
y = w2[0].x + w2[1].x; m = w2[0].i.n; go = if w2[0].i.op == Op::Go { '1' } else { '0' }; r = w2[2].x; }
#[test] entity T {}
impl T { let clk: Logic = '0'; let a: unsigned<8> = 0; let n: integer<0..9> = 0;
let y: unsigned<8>; let m: integer<0..9>; let go: Logic; let r: unsigned<8>;
let t: Top = { .clk = clk, .a = a, .n = n, .y = y, .m = m, .go = go, .r = r };
process { for i in 1..4 { a = unsigned<8>(i); n = i; await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"{} {} {} {}\", y, m, go, r); }
  a = \"X000000Z\"; await 1ns; print!(\"codes {} {}\", y[7] == 'X', y[0] == 'X'); } }
";

/// The arrays on both sides count their elements differently: a port from
/// 3 down to 0 takes an array from 0 up, and gives one from -2 up.
const RANGES: &str = "module m; use std::logic::*; use std::bits::*;
entity Stage { a: [unsigned<8>; 3..0] in, y: [unsigned<8>; 4] out }
impl Stage { y[0] = a[0] + 1; y[1] = a[1] + 2; y[2] = a[2]; y[3] = a[3] + a[0]; }
entity Top { a: unsigned<8> in, y: unsigned<8> out, z: unsigned<8> out }
impl Top { let w0: [unsigned<8>; 4] = [1, 2, 3, 4]; let w1: [unsigned<8>; -2..1]; let w2: [unsigned<8>; 4];
w0[0] = a; w0[2] = a + 3;
let s0: Stage = { .a = w0, .y = w1 }; let s1: Stage = { .a = w1, .y = w2 };
y = w2[0] + w2[3]; z = w2[1] + w1[-2] + w1[1]; }
#[test] entity T {}
impl T { let a: unsigned<8> = 0; let y: unsigned<8>; let z: unsigned<8>; let t: Top = { .a = a, .y = y, .z = z };
process { await 1ns; print!(\"start {} {}\", y, z); for i in 1..5 { a = unsigned<8>(i % 256); await 1ns; print!(\"{} {}\", y, z); } } }
";

/// One array to three ports, and a register that shifts handed to a port.
const SHARED: &str = "module m; use std::logic::*; use std::bits::*;
entity Sum { a: [unsigned<8>; 4] in, y: unsigned<8> out }
impl Sum { y = a[0] + a[1] + a[2] + a[3]; }
entity Pick { a: [unsigned<8>; 4] in, clk: Logic in, y: unsigned<8> out }
impl Pick { let r: [unsigned<8>; 4] = [5, 6, 7, 8]; if clk.rising() { r[0] = a[3]; r[1] = r[0]; r[2] = r[1]; r[3] = r[2]; }
  let s: Sum = { .a = r, .y = y }; }
entity Top { clk: Logic in, a: unsigned<8> in, y: unsigned<8> out, z: unsigned<8> out, q: unsigned<8> out }
impl Top { let w: [unsigned<8>; 4] = [1, 2, 3, 4];
w[0] = a; w[3] = a + 1;
let s0: Sum = { .a = w, .y = y }; let s1: Sum = { .a = w, .y = z }; let p: Pick = { .a = w, .clk = clk, .y = q }; }
#[test] entity T {}
impl T { let clk: Logic = '0'; let a: unsigned<8> = 0; let y: unsigned<8>; let z: unsigned<8>; let q: unsigned<8>;
let t: Top = { .clk = clk, .a = a, .y = y, .z = z, .q = q };
process { await 1ns; print!(\"start {} {} {}\", y, z, q); for i in 1..5 { a = unsigned<8>(i % 256); await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"{} {} {}\", y, z, q); } } }
";

fn sioxc(name: &str, source: &str, arguments: &[&str]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_array_ports_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .args(arguments)
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    (dir, String::from_utf8_lossy(&built.stdout).into_owned())
}

fn ir(name: &str, source: &str) -> String {
    let (dir, ir) = sioxc(name, source, &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    ir
}

/// What the test prints, and its waveform.
fn run(name: &str, source: &str) -> (String, String) {
    let (dir, _) = sioxc(name, source, &["-o", "t"]);
    let output = Command::new(dir.join("t"))
        .arg("--output=w.vcd")
        .current_dir(&dir)
        .output()
        .unwrap();
    let waves = std::fs::read_to_string(dir.join("w.vcd")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(dir);
    (String::from_utf8_lossy(&output.stdout).into_owned(), waves)
}

fn width(ir: &str, path: &str) -> Option<String> {
    let line = format!("signal {path} : ");
    (ir.lines()).find_map(|found| found.strip_prefix(&line).map(str::to_string))
}

fn wiring(ir: &str) -> usize {
    (ir.lines())
        .filter(|line| line.starts_with("process ") && line.ends_with("Wiring {"))
        .count()
}

#[test]
fn an_array_on_a_port_is_connected_by_element() {
    let ir = ir("wires_ir", WIRES);
    for element in [
        "T.t.w0[0]",
        "T.t.w1[3]",
        "T.t.s0.a[1]",
        "T.t.s0.s1.y[2]",
        "T.t.s0.m[0]",
    ] {
        assert_eq!(
            width(&ir, element).as_deref(),
            Some("8"),
            "{element} in\n{ir}"
        );
    }
    for array in ["T.t.w1", "T.t.s0.a", "T.t.s0.s0.y", "T.t.s1.a"] {
        assert_eq!(width(&ir, array), None, "{array} in\n{ir}");
    }
    assert_eq!(wiring(&ir), 0, "{ir}");
    // A process of a stage wakes for the elements it reads and their codes:
    // one element in three of them, two in the fourth. No codes can reach
    // the second element, which nothing drives.
    let mut woken: Vec<usize> = (ir.lines())
        .filter(|line| line.starts_with("process ") && line.contains("[T.t.s1::"))
        .map(|line| line.matches("Signal(").count())
        .collect();
    woken.sort_unstable();
    assert_eq!(woken, [1, 2, 2, 4], "{ir}");
    let (printed, waves) = run("wires_run", WIRES);
    for line in ["start 10 8", "14 8", "30 8", "codes true true 8", "46 8"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert!(printed.contains("test result: ok"), "{printed}");
    // A waveform names the elements of each port as it did.
    assert_eq!(waves.matches(" a[0] $end").count(), 4, "{waves}");
    assert_eq!(waves.matches(" m[3] $end").count(), 1, "{waves}");
    assert!(!waves.contains("packed"), "{waves}");
}

#[test]
fn an_array_that_meets_a_memory_stays_whole() {
    let ir = ir("memory_ir", MEMORY);
    for array in ["T.t.v", "T.t.p.y", "T.t.r.m"] {
        assert_eq!(
            width(&ir, array).as_deref(),
            Some("128"),
            "{array} in\n{ir}"
        );
    }
    for element in ["T.t.w[0]", "T.t.p.a[3]"] {
        assert_eq!(
            width(&ir, element).as_deref(),
            Some("8"),
            "{element} in\n{ir}"
        );
    }
    assert_eq!(width(&ir, "T.t.v[0]"), None, "{ir}");
    assert_eq!(wiring(&ir), 0, "{ir}");
    let (printed, _) = run("memory_run", MEMORY);
    let lines: Vec<&str> = (printed.lines())
        .filter(|line| !line.is_empty() && line.len() < 4)
        .collect();
    assert_eq!(lines, ["11", "22", "33", "40", "51"], "{printed}");
}

#[test]
fn an_array_of_structs_on_a_port_is_connected_by_field() {
    let ir = ir("structs_ir", STRUCTS);
    for (field, bits) in [
        ("T.t.s0.a[0].x", "8"),
        ("T.t.s0.a[0].v", "4"),
        ("T.t.s1.y[2].i.n", "4"),
        ("T.t.w1[2].x", "8"),
    ] {
        assert_eq!(width(&ir, field).as_deref(), Some(bits), "{field} in\n{ir}");
    }
    assert_eq!(width(&ir, "T.t.w1"), None, "{ir}");
    assert_eq!(wiring(&ir), 0, "{ir}");
    let (printed, _) = run("structs_run", STRUCTS);
    for line in ["9 1 '1' 0", "11 2 '1' 8", "15 4 '1' 10", "codes true true"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert!(printed.contains("test result: ok"), "{printed}");
}

/// A connection pairs the elements by where they sit, whatever each side
/// calls them.
#[test]
fn an_array_on_a_port_keeps_its_own_labels() {
    let ir = ir("ranges_ir", RANGES);
    for element in ["T.t.w1[-2]", "T.t.w1[1]", "T.t.s1.a[3]", "T.t.s0.y[0]"] {
        assert_eq!(
            width(&ir, element).as_deref(),
            Some("8"),
            "{element} in\n{ir}"
        );
    }
    assert_eq!(width(&ir, "T.t.w1"), None, "{ir}");
    assert_eq!(wiring(&ir), 0, "{ir}");
    let (printed, waves) = run("ranges_run", RANGES);
    for line in ["start 14 13", "16 14", "24 18"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    for name in [" w1[-2] $end", " w1[1] $end"] {
        assert_eq!(waves.matches(name).count(), 1, "{name} in\n{waves}");
    }
}

#[test]
fn an_array_on_several_ports_is_one_set_of_signals() {
    let ir = ir("shared_ir", SHARED);
    for element in [
        "T.t.w[0]",
        "T.t.s1.a[2]",
        "T.t.p.a[3]",
        "T.t.p.r[1]",
        "T.t.p.s.a[0]",
    ] {
        assert_eq!(
            width(&ir, element).as_deref(),
            Some("8"),
            "{element} in\n{ir}"
        );
    }
    assert_eq!(wiring(&ir), 0, "{ir}");
    let (printed, _) = run("shared_run", SHARED);
    for line in ["start 6 6 26", "8 8 20", "12 12 14", "16 16 18"] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}
