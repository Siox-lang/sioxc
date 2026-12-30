//! Conversions (language.md 3.17): `Default`, `From` and `Assign`.

use std::process::Command;

fn scratch() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_conversions_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(feature = "llvm")]
#[test]
fn raw_resize_scalar_inputs_keep_native_values_and_debug_waveforms() {
    use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

    let directory = scratch().join("resize_scalar");
    std::fs::create_dir_all(&directory).unwrap();
    let source = r#"module raw_resize_api;
const WIDTH: integer = 8;
use std::ffi::c_int;
extern "C" { fn putchar(value: c_int) -> c_int; }
entity Device { input: integer in, narrow: unsigned<8> out, wide: unsigned<16> out }
impl Device { narrow = resize(input, WIDTH); wide = resize(input, 16); }
#[test] entity Probe {}
impl Probe {
    let input: integer = 13;
    let narrow: unsigned<8>; let wide: unsigned<16>;
    let device: Device = { .input = input, .narrow = narrow, .wide = wide };
    process {
        let local: unsigned<8> = resize(input, WIDTH);
        let expanded: unsigned<128> = resize(input, 128);
        let effect: unsigned<8> = resize(putchar(35), WIDTH);
        assert!(integer(effect) == 35);
        assert!(integer(expanded[63..0]) == 13 and integer(expanded[127..64]) == 0);
        assert!(integer(local) == 13);
        await 1ns;
        assert!(integer(narrow) == 13 and integer(wide) == 13);
        input = 257;
        await 1ns;
        local = resize(input, WIDTH);
        expanded = resize(input, 128);
        assert!(integer(expanded[63..0]) == 257 and integer(expanded[127..64]) == 0);
        assert!(integer(local) == 1);
        assert!(integer(narrow) == 1 and integer(wide) == 257);
    }
}"#;
    let mut reference = None;
    for debug in [false, true] {
        let binary = directory.join(if debug { "debug.bin" } else { "ordinary.bin" });
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), source),
                Emit::TestExecutable,
            )
            .with_output(&binary)
            .with_debug(debug),
        );
        let mismatches: Vec<_> = compilation
            .design
            .iter()
            .flat_map(|design| {
                design
                    .process_ir
                    .values
                    .iter()
                    .zip(&design.process_ir.value_layouts)
                    .enumerate()
            })
            .filter(|(_, (value, layout))| {
                value
                    .bit_width
                    .zip(
                        layout
                            .as_ref()
                            .and_then(siox::ir::SourceLayout::packed_width),
                    )
                    .is_some_and(|(actual, required)| actual != required)
            })
            .collect();
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nrepresentation mismatches: {mismatches:#?}\nretained: {}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display()
        );
        let waveform = binary.with_extension("vcd");
        let output = Command::new(&binary)
            .arg("-o")
            .arg(&waveform)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}\nretained: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            directory.display()
        );
        assert_eq!(
            output.stdout.iter().filter(|byte| **byte == b'#').count(),
            1
        );
        let waveform = std::fs::read(waveform).unwrap();
        assert!(!waveform.is_empty());
        if let Some(reference) = &reference {
            assert_eq!(&waveform, reference, "ordinary/debug waveform parity");
        } else {
            reference = Some(waveform);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

/// Build `source` as a test binary and run it, returning everything printed.
fn run(name: &str, source: &str) -> String {
    let dir = scratch();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(name);
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
            "-o",
        ])
        .arg(&binary)
        .arg(&file)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        let ran = Command::new(&binary).output().unwrap();
        text += &String::from_utf8_lossy(&ran.stdout);
        text += &String::from_utf8_lossy(&ran.stderr);
    }
    text
}

/// `T::default()` and `T()` build the default, `new` is a type's own
/// constructor, and an undeclared `T::new()` is an error (W-P020 retired).
#[test]
fn default_replaces_new() {
    let out = run(
        "default",
        r#"module d;
enum Phase { Idle, Run, }
struct Pair { pub a: integer, pub b: integer, }
struct S { pub v: integer, }
impl S { pub static fn new(x: integer) -> S { return S { .v = x }; } }
struct K { pub k: integer, }
impl Default for K { static fn default() -> K { return K { .k = 7 }; } }
#[test] entity T {}
impl T {
    let l: Logic;
    process {
        let p: Phase = Phase::default();
        let q: Pair = Pair::default();
        let r: Pair = Pair();
        let s: S = S::new(42);
        let k: K = K::default();
        print!("{:?} {} {} {} {}\n", p, q.a, r.b, s.v, l);
        assert!(p == Phase::Idle and q.a == 0 and s.v == 42 and l == 'U');
    }
}
"#,
    );
    assert!(out.contains("passed;") && !out.contains("FAILED"), "{out}");
    assert!(out.contains("Idle 0 0 42 'U'"), "{out}");
    let out = run(
        "old_new",
        r#"module o;
struct Pair { pub a: integer, pub b: integer, }
#[test] entity T {}
impl T { process { let old: Pair = Pair::new(); } }
"#,
    );
    assert!(
        out.contains("E-P001")
            && out.contains("has no function `new`")
            && out.contains("`Pair::default()`, or `Pair()`"),
        "{out}"
    );
}

/// `[Logic]` and the vector families over it convert both ways where the
/// conversion is written, through std's `impl From` (#298, #301).
#[test]
fn logic_arrays_and_vector_families_convert_where_written() {
    let out = run(
        "into",
        r#"module into;
use std::fixed::{ufixed, sfixed};
use std::float::float;
#[test] entity T {}
impl T { process {
    let arr: [Logic; 8] = "00011000";
    let u: unsigned<8> = unsigned(arr);
    let s: signed<8> = signed(arr);
    let f: ufixed<8, 4> = ufixed<8, 4>(arr);
    let g: sfixed<8, 4> = sfixed<8, 4>(arr);
    let b1: [Logic; 8] = [Logic](u);
    let b2: [Logic; 8] = [Logic; 8](f);
    let w: [Logic; 32] = "00111111110000000000000000000000";
    let x: float<32, 23> = float<32, 23>(w);
    let b3: [Logic; 32] = [Logic](x);
    let n: [Logic; 8] = "11101000";
    let ns: sfixed<8, 4> = sfixed<8, 4>(n);
    let bs: [Logic; 8] = x"80";
    print!("{} {} {} {} {} {} {} {} {} {}\n", u, s, real(f), real(g), b1, b2, real(x), b3, real(ns), bs);
    assert!(u == 24 and real(f) == 1.5 and real(g) == 1.5 and real(x) == 1.5 and real(ns) == -1.5);
    assert!(b1 == arr and b2 == arr and b3 == w and bs == "10000000");
} }
"#,
    );
    assert!(out.contains("passed;") && !out.contains("FAILED"), "{out}");
    assert!(
        out.contains(
            "24 24 1.5 1.5 00011000 00011000 1.5 00111111110000000000000000000000 -1.5 10000000"
        ),
        "{out}"
    );
}

/// The same conversions in a design: run under a test, and built as an
/// object (#298 did neither).
#[test]
fn logic_arrays_convert_in_hardware() {
    let out = run(
        "hardware",
        r#"module hw;
use std::fixed::ufixed;
entity Top {
    u: unsigned<8> in,
    arr_in: [Logic; 8] in,
    f: ufixed<8, 4> in,
    y1: Logic out,
    y2: unsigned<8> out,
    y3: [Logic; 4] out,
    y4: [Logic; 8] out,
    y5: ufixed<8, 4> out,
}
impl Top {
    let arr: [Logic; 8];
    arr = [Logic](u);
    y1 = arr[0];
    let u_out: unsigned<8>;
    u_out = unsigned(arr_in);
    y2 = u_out;
    y3 = [Logic](u[7..4]);
    y4 = [Logic; 8](f);
    y5 = ufixed<8, 4>(arr_in);
}
#[test] entity T {}
impl T {
    let u: unsigned<8> = 0xA5; let arr_in: [Logic; 8] = "00011000"; let f: ufixed<8, 4> = ufixed<8, 4>(2.75);
    let y1: Logic; let y2: unsigned<8>; let y3: [Logic; 4]; let y4: [Logic; 8]; let y5: ufixed<8, 4>;
    let t: Top = { .u = u, .arr_in = arr_in, .f = f, .y1 = y1, .y2 = y2, .y3 = y3, .y4 = y4, .y5 = y5 };
    process {
        await 1ns;
        print!("{} {} {} {} {}\n", y1, y2, y3, y4, real(y5));
        assert!(y1 == '1' and y2 == 24 and y3 == "1010" and y4 == "00101100" and real(y5) == 1.5);
    }
}
"#,
    );
    assert!(out.contains("passed;") && !out.contains("FAILED"), "{out}");
    assert!(out.contains("'1' 24 1010 00101100 1.5"), "{out}");
    let dir = scratch();
    let file = dir.join("design.siox");
    std::fs::write(&file, r#"module hw;
use std::fixed::ufixed;
entity Top {
    u: unsigned<8> in,
    arr_in: [Logic; 8] in,
    f: ufixed<8, 4> in,
    y1: Logic out,
    y2: unsigned<8> out,
    y3: [Logic; 4] out,
    y4: [Logic; 8] out,
    y5: ufixed<8, 4> out,
}
impl Top {
    let arr: [Logic; 8];
    arr = [Logic](u);
    y1 = arr[0];
    let u_out: unsigned<8>;
    u_out = unsigned(arr_in);
    y2 = u_out;
    y3 = [Logic](u[7..4]);
    y4 = [Logic; 8](f);
    y5 = ufixed<8, 4>(arr_in);
}
#[test] entity T {}
impl T {
    let u: unsigned<8> = 0xA5; let arr_in: [Logic; 8] = "00011000"; let f: ufixed<8, 4> = ufixed<8, 4>(2.75);
    let y1: Logic; let y2: unsigned<8>; let y3: [Logic; 4]; let y4: [Logic; 8]; let y5: ufixed<8, 4>;
    let t: Top = { .u = u, .arr_in = arr_in, .f = f, .y1 = y1, .y2 = y2, .y3 = y3, .y4 = y4, .y5 = y5 };
    process {
        await 1ns;
        print!("{} {} {} {} {}\n", y1, y2, y3, y4, real(y5));
        assert!(y1 == '1' and y2 == 24 and y3 == "1010" and y4 == "00101100" and real(y5) == 1.5);
    }
}
"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--top",
            "Top",
            "-o",
        ])
        .arg(dir.join("design.o"))
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// An operator's operand is never converted: `u + arr` read `arr`'s raw
/// storage and gave 1 for 1 + 2.
#[test]
fn an_operand_is_not_converted_implicitly() {
    let out = run(
        "operand",
        r#"module ops;
#[test] entity T {}
impl T { process {
    let u: unsigned<8> = 1; let arr: [Logic; 8] = "00000010";
    let s: unsigned<8> = u + arr;
    print!("{}\n", s);
} }
"#,
    );
    assert!(
        out.contains("`+` mixes unsigned<8> and [Logic; 8]"),
        "{out}"
    );
    assert!(out.contains("write `unsigned<8>(arr)`"), "{out}");
}

/// `Pkt { .data = [Logic](u) }` in a combinational assignment, a process local
/// and a testbench.
#[test]
fn logic_arrays_convert_into_struct_fields() {
    let out = run(
        "struct_fields",
        r#"module p;
use std::bits::unsigned;
struct Pkt { pub data: [Logic; 8], pub id: unsigned<4> }
entity Top { u: unsigned<8> in, pd: [Logic; 8] out, pr: [Logic; 8] out }
impl Top {
    let p: Pkt;
    p = Pkt { .data = [Logic](u), .id = 3 };
    q: process { let r: Pkt = Pkt { .data = [Logic](u), .id = 2 }; pr = r.data; }
    pd = p.data;
}
#[test] entity T {}
impl T {
    let u: unsigned<8> = 0xA5; let pd: [Logic; 8]; let pr: [Logic; 8];
    let t: Top = { .u = u, .pd = pd, .pr = pr };
    process {
        await 1ns;
        let q: Pkt = Pkt { .data = [Logic](u), .id = 1 };
        print!("{} {} {}\n", pd, pr, q.data);
        assert!(pd == "10100101" and pr == "10100101" and q.data == "10100101");
    }
}
"#,
    );
    assert!(
        out.contains("10100101 10100101 10100101") && out.contains("1 passed"),
        "{out}"
    );
}
