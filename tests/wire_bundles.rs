//! An array that a design only names by a constant index is a bundle of
//! wires, and each element is a signal: `w[i]` between generated instances,
//! the stages of a shift register. As one signal, every reader of any element
//! woke for a change of any other and every writer put the whole back: a chain
//! of 64 stages through such an array took 33 us a step, and takes 1 us. An
//! array that is indexed at run time is a memory, and stays one signal.
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity Pass { a: unsigned<8> in, y: unsigned<8> out }
impl Pass { y = a; }
entity Chain { a: unsigned<8> in, y: unsigned<8> out, mid: unsigned<8> out }
impl Chain { let w: [unsigned<8>; 4]; w[0] = a;
  for i in 0..2 { let u: Pass = { .a = w[i], .y = w[i+1] }; }
  y = w[3]; mid = w[2]; }
entity Shift { clk: Logic in, d: unsigned<8> in, q: unsigned<8> out }
impl Shift { let r: [unsigned<8>; 3];
  if clk.rising() { r[0] = d; r[1] = r[0]; r[2] = r[1]; }
  q = r[2]; }
entity Mem { clk: Logic in, at: unsigned<2> in, d: unsigned<8> in, q: unsigned<8> out }
impl Mem { let m: [unsigned<8>; 4];
  if clk.rising() { m[integer(at)] = d; }
  q = m[integer(at)]; }
#[test] entity T {}
impl T { let clk: Logic = '0'; let a: unsigned<8> = 0; let at: unsigned<2> = 0;
  let y: unsigned<8>; let mid: unsigned<8>; let sq: unsigned<8>; let mq: unsigned<8>;
  let c: Chain = { .a = a, .y = y, .mid = mid };
  let s: Shift = { .clk = clk, .d = a, .q = sq };
  let m: Mem = { .clk = clk, .at = at, .d = a, .q = mq };
  process {
    a = 7; await 1ns; print!(\"chain {} {}\", y, mid);
    for i in 1..3 { a = unsigned<8>(10 + i); at = unsigned<2>(i); clk = '1'; await 1ns; clk = '0'; await 1ns;
      print!(\"step {} {} {}\", i, sq, mq); }
    a = \"X000000Z\"; await 1ns;
    print!(\"codes {} {} {}\", y[7] == 'X', y[0] == 'Z', mid[7] == 'X');
    a = 9; await 1ns; print!(\"clean {} {}\", y, mid);
  } }
";

/// Arrays that start with values and metavalues, count downward or from a
/// negative label, are clocked, never written, or written a part at a time.
const STARTS: &str = "module m; use std::logic::*; use std::bits::*;
entity Init { clk: Logic in, q: unsigned<8> out, k: unsigned<8> out, x: unsigned<4> out, hi: unsigned<4> out, b: Logic out }
impl Init {
  let r: [unsigned<8>; 3] = [1, 2, 3];
  let d: [unsigned<8>; 3..1] = [7, 8, 9];
  let c: [unsigned<8>; 2] = [40, 50];
  let meta: [unsigned<4>; -1..0] = [\"1XZ0\", \"0ZX1\"];
  let part: [unsigned<8>; 2];
  if clk.rising() { r[0] = r[2]; r[1] = r[0]; r[2] = r[1]; d[3] = d[1]; d[1] = d[2]; }
  q = r[2] + d[3];
  k = c[1] + d[2];
  x = meta[0];
  part[0][3..0] = r[0][3..0]; part[0][7..4] = d[1][3..0]; part[1] = r[1];
  hi = part[0][7..4];
  b = part[1][0];
}
#[test] entity T {}
impl T { let clk: Logic = '0';
  let q: unsigned<8>; let k: unsigned<8>; let x: unsigned<4>; let hi: unsigned<4>; let b: Logic;
  let u: Init = { .clk = clk, .q = q, .k = k, .x = x, .hi = hi, .b = b };
  process {
    await 1ns; print!(\"start {} {} {} {} {}\", q, k, x[1] == 'X', hi, b);
    for i in 1..3 { clk = '1'; await 1ns; clk = '0'; await 1ns; print!(\"step {} {} {} {} {}\", i, q, k, hi, b); }
  } }
";

fn sioxc(name: &str, source: &str, arguments: &[&str]) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("siox_wire_bundles_{name}_{}", std::process::id()));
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

/// The wires and the register stages are signals of their own with no
/// connection left to run; the memory is one signal.
#[test]
fn a_bundle_is_a_signal_for_each_element() {
    let (dir, ir) = sioxc("ir", SOURCE, &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    let signal = |path: &str| {
        let line = format!("signal {path} : ");
        (ir.lines()).find_map(|found| found.strip_prefix(&line).map(str::to_string))
    };
    for element in ["T.c.w[0]", "T.c.w[3]", "T.s.r[0]", "T.s.r[2]"] {
        assert_eq!(signal(element).as_deref(), Some("8"), "{element} in\n{ir}");
    }
    assert_eq!(signal("T.c.w"), None, "{ir}");
    assert_eq!(signal("T.m.m").as_deref(), Some("128"), "{ir}");
    assert_eq!(signal("T.m.m[0]"), None, "{ir}");
    let wiring = (ir.lines())
        .filter(|line| line.starts_with("process ") && line.ends_with("Wiring {"))
        .count();
    assert_eq!(wiring, 0, "{ir}");
    // A stage of the chain wakes for the wire it reads and for its codes.
    let stage = (ir.lines())
        .find(|line| line.starts_with("process ") && line.contains("[T.c.u_1::"))
        .unwrap_or_else(|| panic!("no second stage in\n{ir}"));
    assert_eq!(stage.matches("Signal(").count(), 2, "{stage}");
}

/// Values and metavalues pass the wires, the register shifts, and the
/// memory reads what was written.
#[test]
fn a_bundle_carries_what_the_array_did() {
    let (dir, _) = sioxc("run", SOURCE, &["-o", "t"]);
    let output = Command::new(dir.join("t"))
        .arg("--output=w.vcd")
        .current_dir(&dir)
        .output()
        .unwrap();
    let waves = std::fs::read_to_string(dir.join("w.vcd")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(dir);
    let printed = String::from_utf8_lossy(&output.stdout);
    for line in [
        "chain 7 7",
        "step 1 0 11",
        "step 2 0 12",
        "step 3 11 13",
        "codes true true true",
        "clean 9 9",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
    assert!(printed.contains("test result: ok"), "{printed}");
    // A waveform names the elements as it did, and not the emptied array.
    for name in [" w[0] $end", " w[3] $end", " r[1] $end", " m[2] $end"] {
        assert_eq!(waves.matches(name).count(), 1, "{name} in\n{waves}");
    }
    assert!(!waves.contains("packed"), "{waves}");
}

/// Each element starts as the array gave it, codes included, wherever it sits
/// in the array, and a write of some bits of one leaves its others.
#[test]
fn an_element_starts_as_the_array_had_it() {
    let (dir, ir) = sioxc("starts_ir", STARTS, &["--emit", "ir"]);
    let _ = std::fs::remove_dir_all(dir);
    for element in ["T.u.d[3]", "T.u.d[1]", "T.u.c[1]", "T.u.part[0]"] {
        let line = format!("signal {element} : 8");
        assert!(ir.lines().any(|found| found == line), "{element} in\n{ir}");
    }
    // Only an element that starts with a metavalue has its codes from the
    // start: `c`, which nothing writes, never has any.
    assert!(ir.contains("signal T.u.meta[-1]$meta : 12"), "{ir}");
    assert!(!ir.contains("signal T.u.c[0]$meta"), "{ir}");
    let (dir, _) = sioxc("starts_run", STARTS, &["-o", "t"]);
    let output = Command::new(dir.join("t")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let printed = String::from_utf8_lossy(&output.stdout);
    for line in [
        "start 10 58 true 9 '0'",
        "step 1 11 58 8 '1'",
        "step 2 9 58 8 '1'",
        "step 3 11 58 8 '0'",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}
