//! Large arrays in registers, and the time to build them.
//!
//! An array of vectors is one signal, and one integer of all its bits to LLVM;
//! an array of numbers is a signal for each. Both took a time that grew with
//! the square of the array: every whole value was split into words that LLVM
//! then compared pair by pair, and one element of an array of numbers was
//! written in a chain of tests and read out of all of them side by side. Here
//! the code of a design does not grow with its arrays, and what it does is
//! the same at every size.
#![cfg(feature = "llvm")]

use std::process::{Command, Output};

/// Memories, whole copies, fills, slices and reads of the last value, of `N`
/// elements each: written at the first, the last and a computed element, by
/// labels that count up from a negative one and down.
const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity Mem { clk: Bit in, we: Bit in, a: integer in, d: integer in,
  q: integer out, v: unsigned<8> out, r: integer out, s: signed<12> out, k: integer out }
impl Mem {
  let ints: [integer; N] = [3; N];
  let vecs: [unsigned<8>; N] = [0; N];
  let small: [integer<0..200>; -1..L] = [9; N];
  let sign: [signed<12>; H..0] = [-5; N];
  let copy: [integer; N] = [0; N];
  let vcopy: [unsigned<8>; N] = [0; N];
  let changed: integer = 0;
  let q0: integer = 0; let v0: unsigned<8> = 0; let r0: integer = 0; let s0: signed<12> = 0;
  process {
    if clk.rising() {
      if we == '1' {
        ints[a] = d + ints[a];
        vecs[a] = unsigned<8>(d);
        small[a - 1] = d;
        sign[a] = signed<12>(-d);
      }
      q0 = ints[a]; v0 = vecs[a]; r0 = small[a - 1]; s0 = sign[a];
    }
  }
  process { if clk.falling() { copy = ints; vcopy = vecs; } }
  process { if vcopy::event { changed = changed + 1; } }
  q = q0 + copy[0] * 1000; v = v0; r = r0 + integer(vcopy[N - 1]) * 1000; s = s0; k = changed;
}
#[test] entity Works {}
impl Works {
  let clk: Bit = '0'; let we: Bit = '0'; let a: integer = 0; let d: integer = 0;
  let q: integer; let v: unsigned<8>; let r: integer; let s: signed<12>; let k: integer;
  let u: Mem = { .clk = clk, .we = we, .a = a, .d = d, .q = q, .v = v, .r = r, .s = s, .k = k };
  process {
    await 1ns;
    let at: [integer; 4] = [0, 1, N / 2, N - 1];
    for w in 0..1 {
      for i in 0..3 {
        a = at[i]; d = 20 * w + i + 1; we = if w == 0 { '1' } else { '0' };
        await 1ns; clk = '1'; await 1ns; clk = '0'; await 1ns;
        print!(\"{} {}: {} {} {} {} {}\", w, i, q, v, r, s, k);
      }
    }
  }
}
#[test] #[should_fail] entity Outside {}
impl Outside {
  let clk: Bit = '0'; let we: Bit = '1'; let a: integer = N; let d: integer = 1;
  let q: integer; let v: unsigned<8>; let r: integer; let s: signed<12>; let k: integer;
  let u: Mem = { .clk = clk, .we = we, .a = a, .d = d, .q = q, .v = v, .r = r, .s = s, .k = k };
  process { await 1ns; clk = '1'; await 1ns; }
}
#[test] #[should_fail] entity LeavesRange {}
impl LeavesRange {
  let clk: Bit = '0'; let we: Bit = '1'; let a: integer = 2; let d: integer = 201;
  let q: integer; let v: unsigned<8>; let r: integer; let s: signed<12>; let k: integer;
  let u: Mem = { .clk = clk, .we = we, .a = a, .d = d, .q = q, .v = v, .r = r, .s = s, .k = k };
  process { await 1ns; clk = '1'; await 1ns; }
}
";

fn source(elements: u32) -> String {
    let number = |name: &str, value: u32| (name.to_string(), value.to_string());
    let mut source = SOURCE.replace("..L]", &format!("..{}]", elements - 2));
    source = source.replace(
        "[signed<12>; H..0]",
        &format!("[signed<12>; {}..0]", elements - 1),
    );
    for (from, to) in [
        number("; N]", elements),
        number("N - 1", elements - 1),
        number("N / 2", elements / 2),
        number("= N;", elements),
    ] {
        let to = match from.as_str() {
            "; N]" => format!("; {to}]"),
            "= N;" => format!("= {to};"),
            _ => to,
        };
        source = source.replace(&from, &to);
    }
    source
}

fn sioxc(name: &str, source: &str, arguments: &[&str]) -> (Output, std::path::PathBuf) {
    let base = std::env::temp_dir().join(format!(
        "siox_array_registers_{name}_{}",
        std::process::id()
    ));
    let file = base.with_extension("siox");
    std::fs::write(&file, source).unwrap();
    let binary = base.with_extension("bin");
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .args(arguments)
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {errors}");
    (output, binary)
}

/// What the tests print, and the reasons `Outside` and `LeavesRange` fail for.
fn run(name: &str, source: &str, arguments: &[&str]) -> String {
    let (_, binary) = sioxc(name, source, arguments);
    let ran = Command::new(&binary).output().unwrap();
    std::fs::remove_file(binary).unwrap();
    let text = String::from_utf8(ran.stdout).unwrap();
    assert!(ran.status.success(), "{name}: {text}");
    text
}

const EXPECTED: &str = "0 0: 4003 0 9 -5 1
0 1: 4003 0 9 -5 2
0 2: 4003 0 9 -5 3
0 3: 4003 0 4009 -5 4
1 0: 4004 1 4001 -1 4
1 1: 4005 2 4002 -2 4
1 2: 4006 3 4003 -3 4
1 3: 4007 4 4004 -4 4
";

#[test]
fn large_arrays_do_what_small_ones_do() {
    for elements in [8, 40, 4096] {
        let text = run(&format!("run{elements}"), &source(elements), &[]);
        let printed: String = (text.lines())
            .filter(|line| line.starts_with(['0', '1']))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(printed, EXPECTED, "{elements} elements");
    }
    // With the debugger's copies of every element.
    let text = run("debug", &source(300), &["-g"]);
    assert!(text.contains("1 3: 4007 4 4004 -4 4\n"), "{text}");
}

/// An array whose elements an instance each drives is put together from them
/// in the test: of 5 bytes with their unknown digits, and of 2 without.
#[test]
fn an_element_of_each_instance_comes_to_its_own_place() {
    let source = "module m; use std::logic::*; use std::bits::*;
entity Drive<I: integer> { clk: Bit in, n: unsigned<16> out, w: unsigned<40> out, l: [Logic; 8] out }
impl<I: integer> Drive<I> {
  let r: integer = 0;
  process { if clk.rising() { r = I + 1; } }
  n = unsigned<16>(r); w = unsigned<40>(r * 1000003);
  l = if r == 0 { \"UX01ZWLH\" } else { \"1X0ZHL-U\" };
}
#[test] entity Each {}
impl Each {
  let clk: Bit = '0';
  let n: [unsigned<16>; 150]; let w: [unsigned<40>; 150]; let l: [[Logic; 8]; 150];
  for i in 0..149 { let u: Drive<i> = { .clk = clk, .n = n[i], .w = w[i], .l = l[i] }; }
  process {
    await 1ns; print!(\"{} {}\", l[0], l[149]);
    clk = '1'; await 1ns;
    let wrong: integer = 0;
    for i in 0..149 {
      if integer(n[i]) != i + 1 or integer(w[i]) != (i + 1) * 1000003 { wrong = wrong + 1; }
    }
    print!(\"{} {} {} {} {}\", wrong, n[149], w[149], l[0], l[149]);
  }
}
";
    let text = run("each", source, &[]);
    assert!(
        text.contains("UX01ZWLH UX01ZWLH\n0 150 150000450 1X0ZHL-U 1X0ZHL-U\n"),
        "{text}"
    );
}

/// The code of a design by the size of its arrays.
fn ir(elements: u32, arguments: &[&str]) -> String {
    let arguments = [&["--emit", "llvm-ir"][..], arguments].concat();
    let (_, written) = sioxc(&format!("ir{elements}"), &source(elements), &arguments);
    let ir = std::fs::read_to_string(&written).unwrap();
    std::fs::remove_file(written).unwrap();
    assert!(ir.contains("define i8 @sx_process_commit()"), "{ir}");
    ir
}

#[test]
fn the_code_of_a_design_does_not_grow_with_its_arrays() {
    let code = |ir: &str| {
        let within = ir.lines().filter(|line| line.starts_with("  "));
        within.count()
    };
    let (small, large) = (ir(100, &[]), ir(2000, &[]));
    assert_eq!(code(&small), code(&large));
    // Nor is one large value taken through registers.
    let wide = |line: &&str| {
        let operand = ["store i", "icmp ne i", "icmp eq i"]
            .iter()
            .find_map(|start| line.split_once(start))
            .and_then(|(_, rest)| rest.split_once(' '));
        operand.is_some_and(|(bits, _)| bits.parse::<u32>().is_ok_and(|bits| bits > 1024))
    };
    let wide: Vec<_> = large.lines().filter(wide).collect();
    assert!(wide.is_empty(), "{wide:#?}");
}
