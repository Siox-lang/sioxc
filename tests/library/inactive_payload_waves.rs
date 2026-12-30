//! The variants of a payload enum share their storage. A waveform shows the
//! fields of a variant as zero while another one is active, never the bits of
//! that one; and it declares each port of an instance array once.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

/// What a signal showed, from which nanosecond on.
type Changes = HashMap<String, Vec<(u64, String)>>;

/// The changes of every signal of a VCD, by its path. A signal declared twice
/// is a failure.
fn changes(vcd: &str) -> Changes {
    let mut scopes: Vec<&str> = Vec::new();
    let mut names: HashMap<&str, Vec<String>> = HashMap::new();
    let mut out = Changes::new();
    let mut now = 0;
    let mut defined = false;
    for line in vcd.lines() {
        let words = line.split_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["$scope", _, name, _] => scopes.push(name),
            ["$upscope", ..] => {
                scopes.pop();
            }
            ["$var", _, _, id, name, ..] => {
                let path = format!("{}.{name}", scopes.join("."));
                assert!(
                    out.insert(path.clone(), Vec::new()).is_none(),
                    "{path} is declared twice:\n{vcd}"
                );
                names.entry(id).or_default().push(path);
            }
            ["$enddefinitions", ..] => defined = true,
            _ if !defined => {}
            [time] if time.starts_with('#') => now = time[1..].parse::<u64>().unwrap(),
            [value, id] if value.starts_with(['b', 's', 'r']) => {
                for name in &names[id] {
                    let changes = out.get_mut(name).unwrap();
                    changes.push((now / 1_000_000, value[1..].to_string()));
                }
            }
            [change] if change.starts_with(['0', '1', 'x', 'z']) => {
                for name in &names[&change[1..]] {
                    let changes = out.get_mut(name).unwrap();
                    changes.push((now / 1_000_000, change[..1].to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// Decode an FST with the reader GTKWave uses, as a VCD.
fn decode_fst(fst: &Path) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = root.join("third_party/libfst/src");
    let decoder = fst.with_extension("fst-dump");
    let build = Command::new("clang")
        .arg(root.join("tests/fixtures/fst_dump.c"))
        .args(["fstapi.c", "fastlz.c", "lz4.c"].map(|file| source.join(file)))
        .arg("-I")
        .arg(&source)
        .args(["-O2", "-lz", "-o"])
        .arg(&decoder)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let decoded = Command::new(&decoder).arg(fst).output().unwrap();
    assert!(decoded.status.success(), "{decoded:?}");
    String::from_utf8(decoded.stdout).unwrap()
}

/// Run the test in `source`: what it printed, and the changes both waveform
/// formats show, which are the same.
fn trace(name: &str, source: &str) -> (String, Changes) {
    let dir = std::env::temp_dir().join(format!("siox_inactive_{name}_{}", std::process::id()));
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
    let (vcd, fst) = (dir.join("trace.vcd"), dir.join("trace.fst"));
    let run = Command::new(&binary)
        .arg("-o")
        .arg(&vcd)
        .arg("-o")
        .arg(&fst)
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let shown = changes(&std::fs::read_to_string(&vcd).unwrap());
    assert_eq!(shown, changes(&decode_fst(&fst)), "VCD and FST differ");
    let _ = std::fs::remove_dir_all(dir);
    (String::from_utf8_lossy(&run.stdout).into_owned(), shown)
}

#[track_caller]
fn shows(trace: &Changes, path: &str, expected: &[(u64, &str)]) {
    let expected = expected
        .iter()
        .map(|&(time, value)| (time, value.to_string()))
        .collect::<Vec<_>>();
    let Some(shown) = trace.get(path) else {
        panic!("no {path} in {:?}", trace.keys());
    };
    assert_eq!(shown, &expected, "{path}");
}

#[test]
fn an_inactive_variant_shows_zero_and_the_simulation_keeps_its_values() {
    let (printed, trace) = trace(
        "variants",
        r#"module m;
enum Msg { Idle, Small(unsigned<8>), Big(unsigned<16>), Pair { lo: unsigned<4>, hi: unsigned<8>, ok: Bool } }
entity E { d: Msg in, q: Msg out, seen: unsigned<16> out }
impl E {
    process {
        match d {
            Msg::Idle => { q = Msg::Big(0xFFFF); seen = 1; }
            Msg::Small(v) => { q = Msg::Pair { .lo = 0xF, .hi = v, .ok = true }; seen = 2; }
            Msg::Big(v) => { q = Msg::Small(0x81); seen = v; }
            Msg::Pair { lo, hi, ok } => { q = Msg::Idle; seen = 4; }
        }
    }
}
#[test] entity Top {}
impl Top {
    let d: Msg; let q: Msg; let seen: unsigned<16>;
    let dut: E = { .d = d, .q = q, .seen = seen };
    process {
        await 1ns; d = Msg::Small(0x34);
        await 1ns; print!("<{}>", q); d = Msg::Big(0xABCD);
        await 1ns; print!("<{} {}>", q, seen); d = Msg::Pair { .lo = 5, .hi = 0x7E, .ok = true };
        await 1ns; print!("<{}>", q); d = Msg::Big(0x0034);
        await 1ns; d = Msg::Small(0x34);
        await 1ns; d = Msg::Idle;
        await 1ns;
    }
}
"#,
    );
    for text in [
        "<Pair { lo: 15, hi: 52, ok: true }>",
        "<Small(129) 43981>",
        "<Idle>",
    ] {
        assert!(printed.contains(text), "{printed}");
    }

    let tags = [
        (0, "Idle"),
        (1, "Small"),
        (2, "Big"),
        (3, "Pair"),
        (4, "Big"),
        (5, "Small"),
        (6, "Idle"),
    ];
    shows(&trace, "Top.dut.d.tag", &tags);
    // From `Big(0x0034)` to `Small(0x34)` no stored bit of the payload
    // changes, and both fields do.
    let small = [
        (0, "00000000"),
        (1, "00110100"),
        (2, "00000000"),
        (5, "00110100"),
        (6, "00000000"),
    ];
    shows(&trace, "Top.dut.d.Small.v0", &small);
    let big = [
        (0, "0000000000000000"),
        (2, "1010101111001101"),
        (3, "0000000000000000"),
        (4, "0000000000110100"),
        (5, "0000000000000000"),
    ];
    shows(&trace, "Top.dut.d.Big.v0", &big);
    shows(
        &trace,
        "Top.dut.d.Pair.lo",
        &[(0, "0000"), (3, "0101"), (4, "0000")],
    );
    let hi = [(0, "00000000"), (3, "01111110"), (4, "00000000")];
    shows(&trace, "Top.dut.d.Pair.hi", &hi);
    let ok = [(0, "false"), (3, "true"), (4, "false")];
    shows(&trace, "Top.dut.d.Pair.ok", &ok);

    // What the design writes, from its first value on.
    let small = [
        (0, "00000000"),
        (2, "10000001"),
        (3, "00000000"),
        (4, "10000001"),
        (5, "00000000"),
    ];
    shows(&trace, "Top.dut.q.Small.v0", &small);
    let big = [
        (0, "1111111111111111"),
        (1, "0000000000000000"),
        (6, "1111111111111111"),
    ];
    shows(&trace, "Top.dut.q.Big.v0", &big);
}

#[test]
fn nested_and_generic_sum_types_show_only_the_active_path() {
    let (_, trace) = trace(
        "nested",
        r#"module m;
enum Inner { A(unsigned<4>), B(unsigned<8>) }
enum Outer { Off, One(Inner), Two { x: Inner, y: unsigned<4> }, Raw(unsigned<16>) }
struct Pkt { pub id: unsigned<4>, pub m: Outer }
entity E {
    d: Outer in, o: Option<unsigned<8>> in, r: Result<unsigned<8>, unsigned<4>> in,
    p: Pkt in, a: [Option<unsigned<4>>; 2] in,
}
impl E {}
#[test] entity Top {}
impl Top {
    let d: Outer; let o: Option<unsigned<8>>; let r: Result<unsigned<8>, unsigned<4>> = Ok(0);
    let p: Pkt = { .id = 0, .m = Outer::Off }; let a: [Option<unsigned<4>>; 2];
    let dut: E = { .d = d, .o = o, .r = r, .p = p, .a = a };
    process {
        await 1ns;
        d = Outer::One(Inner::B(0xA5)); o = Some(0xC3); r = Err(0x9);
        p.id = 3; p.m = Outer::Raw(0xFFFF); a[0] = Some(0xF);
        await 1ns;
        d = Outer::Two { .x = Inner::A(0x6), .y = 0xF }; o = None; r = Ok(0x81);
        p.m = Outer::One(Inner::A(1)); a[1] = Some(3); a[0] = None;
        await 1ns;
        d = Outer::Raw(0xFFFF); o = Some(0xC3);
        await 1ns;
    }
}
"#,
    );
    let zero = "00000000";
    let expected: &[(&str, &[(u64, &str)])] = &[
        ("d.One.v0.tag", &[(0, "A"), (1, "B"), (2, "A")]),
        ("d.One.v0.A.v0", &[(0, "0000")]),
        ("d.One.v0.B.v0", &[(0, zero), (1, "10100101"), (2, zero)]),
        ("d.Two.x.tag", &[(0, "A")]),
        ("d.Two.x.A.v0", &[(0, "0000"), (2, "0110"), (3, "0000")]),
        ("d.Two.x.B.v0", &[(0, zero)]),
        ("d.Two.y", &[(0, "0000"), (2, "1111"), (3, "0000")]),
        (
            "d.Raw.v0",
            &[(0, "0000000000000000"), (3, "1111111111111111")],
        ),
        (
            "o.Some.v0",
            &[(0, zero), (1, "11000011"), (2, zero), (3, "11000011")],
        ),
        ("r.Ok.v0", &[(0, zero), (2, "10000001")]),
        ("r.Err.v0", &[(0, "0000"), (1, "1001"), (2, "0000")]),
        ("p.id", &[(0, "0000"), (1, "0011")]),
        ("p.m.One.v0.A.v0", &[(0, "0000"), (2, "0001")]),
        ("p.m.One.v0.B.v0", &[(0, zero)]),
        ("p.m.Two.y", &[(0, "0000")]),
        (
            "p.m.Raw.v0",
            &[
                (0, "0000000000000000"),
                (1, "1111111111111111"),
                (2, "0000000000000000"),
            ],
        ),
        ("a[0].Some.v0", &[(0, "0000"), (1, "1111"), (2, "0000")]),
        ("a[1].Some.v0", &[(0, "0000"), (2, "0011")]),
    ];
    for (path, values) in expected {
        shows(&trace, &format!("Top.dut.{path}"), values);
    }
}

#[test]
fn payloads_of_every_kind_show_zero_while_inactive() {
    let (_, trace) = trace(
        "kinds",
        r#"module m;
enum State { Zero, One, Two }
enum W {
    Wide(unsigned<100>), Bits(unsigned<8>), One(Logic), R(real), S(State),
    Arr([unsigned<8>; 2]), St([State; 2]),
}
entity E { d: W in, l: Option<unsigned<4>> in }
impl E {}
#[test] entity Top {}
impl Top {
    let d: W = W::Bits("1X0Z1100"); let l: Option<unsigned<4>> = Some("ZX01");
    let dut: E = { .d = d, .l = l };
    process {
        await 1ns; d = W::Wide(0xFEDCBA9876543210FEDCBA987); l = None;
        await 1ns; d = W::Bits("ZZZZXXXX");
        await 1ns; d = W::One('Z');
        await 1ns; d = W::R(1.5);
        await 1ns; d = W::S(State::Two);
        await 1ns; d = W::Arr(["1111ZZZZ", 0x81]);
        await 1ns; d = W::St([State::Two, State::One]);
        await 1ns;
    }
}
"#,
    );
    let zero = "00000000";
    let wide_zero = "0".repeat(100);
    let wide = format!("{:0100b}", 0xF_EDCB_A987_6543_210F_EDCB_A987u128);
    let expected: &[(&str, &[(u64, &str)])] = &[
        ("d.Wide.v0", &[(0, &wide_zero), (1, &wide), (2, &wide_zero)]),
        (
            "d.Bits.v0",
            &[(0, "1x0z1100"), (1, zero), (2, "zzzzxxxx"), (3, zero)],
        ),
        ("d.One.v0", &[(0, "0"), (3, "z"), (4, "0")]),
        ("d.R.v0", &[(0, "0"), (4, "1.5"), (5, "0")]),
        ("d.S.v0", &[(0, "Zero"), (5, "Two"), (6, "Zero")]),
        ("d.Arr.v0[0]", &[(0, zero), (6, "1111zzzz"), (7, zero)]),
        ("d.Arr.v0[1]", &[(0, zero), (6, "10000001"), (7, zero)]),
        ("d.St.v0[0]", &[(0, "Zero"), (7, "Two")]),
        ("d.St.v0[1]", &[(0, "Zero"), (7, "One")]),
        ("l.Some.v0", &[(0, "zx01"), (1, "0000")]),
    ];
    for (path, values) in expected {
        shows(&trace, &format!("Top.dut.{path}"), values);
    }
}

#[test]
fn a_declared_slot_filled_without_connections_is_one_instance() {
    let (_, trace) = trace(
        "slots",
        r#"module m;
entity Cell { din: unsigned<8> in, dout: unsigned<8> out }
impl Cell { dout = not din; }
#[test] entity Top {}
impl Top {
    let stage: [Cell; 2];
    for i in 0..1 { stage[i] = Cell {}; stage[i].din = 42; }
    process { await 1ns; }
}
"#,
    );
    // `trace` fails where a path is declared twice.
    assert_eq!(trace.len(), 4, "{:?}", trace.keys());
    for slot in 0..2 {
        for (port, value) in [("din", "00101010"), ("dout", "11010101")] {
            let shown = trace[&format!("Top.stage[{slot}].{port}")].last();
            assert_eq!(shown, Some(&(0, value.to_string())), "{slot} {port}");
        }
    }
}

/// A sample looks at what changed: a change of the codes alone, one of an
/// element, one through a connection, and in a second test every signal anew.
#[test]
fn a_waveform_shows_each_change_and_starts_anew_with_each_test() {
    let (_, trace) = trace(
        "changes",
        r#"module m;
use std::logic::Logic;
use std::bits::unsigned;
entity E { d: unsigned<2> in, n: unsigned<4> in, q: unsigned<2> out }
impl E {
    let still: unsigned<4> = 5;
    let regs: [unsigned<4>; 2] = [1, 2];
    process { regs[1] = n + still; }
    q = d;
}
#[test] entity First {}
impl First {
    let a: unsigned<2> = "00"; let b: unsigned<2>; let n: unsigned<4> = 1;
    let e: E = { .d = a, .n = n, .q = b };
    process {
        await 1ns; a = "Z0";
        await 1ns; a = "X0";
        await 1ns; n = 2;
        await 1ns; a = "10"; n = 2;
        await 1ns;
    }
}
#[test] entity Second {}
impl Second {
    let a: unsigned<2> = "11"; let b: unsigned<2>; let n: unsigned<4> = 3;
    let e: E = { .d = a, .n = n, .q = b };
    process { await 1ns; n = 4; await 1ns; }
}
"#,
    );
    // The second test starts just after the last change of the first, whose
    // design is then no longer there.
    let values = [(0, "00"), (1, "z0"), (2, "x0"), (4, "10"), (4, "xx")];
    for port in ["d", "q"] {
        shows(&trace, &format!("First.e.{port}"), &values);
    }
    shows(&trace, "First.e.still", &[(0, "0101"), (4, "0101")]);
    let first = [(0, "0110"), (3, "0111"), (4, "0010")];
    shows(&trace, "First.e.regs[1]", &first);
    let second = [(0, "0010"), (4, "1000"), (5, "1001")];
    shows(&trace, "Second.e.regs[1]", &second);
    shows(&trace, "Second.e.q", &[(0, "xx"), (4, "11")]);
}

/// Values wider than a word, with metavalues on both sides of its end, and a
/// number that is not a multiple of eight digits long.
#[test]
fn wide_values_show_each_digit() {
    let digits = |at: &[(usize, char)]| {
        let mut text = vec!['0'; 131];
        for &(bit, digit) in at {
            text[130 - bit] = digit;
        }
        text.into_iter().collect::<String>()
    };
    let (_, trace) = trace(
        "wide",
        r#"module m;
use std::bits::unsigned;
entity E { d: unsigned<131> in, q: unsigned<131> out }
impl E { q = d; }
#[test] entity T {}
impl T {
    let a: unsigned<131> = 0; let b: unsigned<131>; let e: E = { .d = a, .q = b };
    process {
        await 1ns; a[130] = '1'; a[64] = 'Z'; a[63] = 'X'; a[7] = '1';
        await 1ns; a[64] = 'H'; a[63] = 'L'; a[0] = 'W'; a[129] = '-';
        await 1ns;
    }
}
"#,
    );
    let first = digits(&[(130, '1'), (64, 'z'), (63, 'x'), (7, '1')]);
    let second = digits(&[(130, '1'), (129, 'x'), (64, '1'), (7, '1'), (0, 'x')]);
    let expected = [(0, digits(&[])), (1, first), (2, second)];
    let expected: Vec<_> = expected
        .iter()
        .map(|(at, text)| (*at, text.as_str()))
        .collect();
    shows(&trace, "T.e.d", &expected);
    shows(&trace, "T.e.q", &expected);
}
