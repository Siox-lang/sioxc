//! A whole payload enum copied in hardware. The variants share bits, so the
//! value is narrower than the signals of its fields are together, and a read of
//! it takes the active variant's fields only. Each hardware result is printed
//! beside what the same code gives in the test's own process (`<a|b>`).
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// What each `<...>` a test in `source` prints holds, and its waveform.
fn run(name: &str, source: &str) -> (Vec<String>, String) {
    let dir = std::env::temp_dir().join(format!("siox_copy_sum_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (binary, vcd) = (dir.join(name), dir.join("trace.vcd"));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = Command::new(&binary).arg("-o").arg(&vcd).output().unwrap();
    assert!(output.status.success(), "{name}: {output:?}");
    let trace = std::fs::read_to_string(&vcd).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    let lines = text
        .lines()
        .filter_map(|line| line.strip_prefix('<')?.strip_suffix('>'));
    (lines.map(str::to_string).collect(), trace)
}

/// The same, where all parts of each line are to be equal.
#[track_caller]
fn agree(name: &str, source: &str, lines: usize) -> (Vec<String>, String) {
    let (printed, trace) = run(name, source);
    assert_eq!(printed.len(), lines, "{name}: {printed:?}");
    for line in &printed {
        let mut parts = line.split('|');
        let first = parts.next().unwrap();
        assert!(parts.all(|part| part == first), "{name}: {line}");
    }
    (printed, trace)
}

/// The values a VCD gives the signal at `path`, in order.
fn waveform(vcd: &str, path: &str) -> Vec<String> {
    let mut scopes: Vec<&str> = Vec::new();
    let mut id = None;
    let mut values = Vec::new();
    for line in vcd.lines() {
        let words = line.split_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["$scope", _, name, _] => scopes.push(name),
            ["$upscope", ..] => {
                scopes.pop();
            }
            ["$var", _, _, name_id, name, ..] => {
                if format!("{}.{name}", scopes.join(".")) == path {
                    id = Some(*name_id);
                }
            }
            [value, of] if Some(*of) == id => values.push(value[1..].to_string()),
            [change] if id.is_some_and(|id| change[1..] == *id) => {
                values.push(change[..1].to_string())
            }
            _ => {}
        }
    }
    assert!(id.is_some(), "no {path}");
    values
}

const MSG: &str = r#"module m;
use std::bits::unsigned;
enum Msg { Idle, Small(unsigned<8>), Big(unsigned<16>) }
struct Pack { pub m: Msg, pub n: unsigned<4> }
fn same(m: Msg) -> Msg { return m; }
entity Inner { d: Msg in, q: Msg out }
impl Inner { q = d; }
impl Eq<Msg> for Msg {
    fn eq(rhs: Msg) -> Bool {
        return match self {
            Msg::Idle => match rhs { Msg::Idle => true, _ => false },
            Msg::Small(a) => match rhs { Msg::Small(b) => a == b, _ => false },
            Msg::Big(a) => match rhs { Msg::Big(b) => a == b, _ => false },
        };
    }
}
"#;

/// The body of an entity from `d: T in` to `q: T out`, and what its `q` is.
/// The variant changes between every two reads, so a wrong width or bits left
/// of the one before show as a wrong value.
#[test]
fn every_way_to_copy_a_value_gives_the_value() {
    const MSGS: &str =
        "[Msg::Small(7), Msg::Big(300), Msg::Small(1), Msg::Idle, Msg::Big(0xABCD), Msg::Small(255)]";
    const PACKS: &str =
        "[Pack { .m = Msg::Small(7), .n = 3 }, Pack { .m = Msg::Big(300), .n = 15 }, \
         Pack { .m = Msg::Small(1), .n = 0 }, Pack { .m = Msg::Idle, .n = 9 }]";
    const PAIRS: &str = "[[Msg::Small(7), Msg::Big(300)], [Msg::Big(300), Msg::Small(1)], \
         [Msg::Idle, Msg::Big(0xFFFF)], [Msg::Small(1), Msg::Idle]]";
    let forms = [
        ("direct", "Msg", "q = d;", "d"),
        ("signal", "Msg", "let k: Msg; k = d; q = k;", "d"),
        ("process", "Msg", "process { q = d; }", "d"),
        (
            "local",
            "Msg",
            "process { let v: Msg = Msg::Big(9); v = d; q = v; }",
            "d",
        ),
        ("call", "Msg", "q = same(d);", "d"),
        ("calls", "Msg", "process { q = same(same(d)); }", "d"),
        (
            "port",
            "Msg",
            "let i: Inner = Inner { .d = d, .q = q };",
            "d",
        ),
        (
            "select",
            "Msg",
            "q = if s == '1' { d } else { Msg::Idle };",
            "if s == '1' { d } else { Msg::Idle }",
        ),
        (
            "select_values",
            "Msg",
            "let k: Msg; k = Msg::Big(0xFFFF); process { if s == '1' { q = d; } else { q = k; } }",
            "if s == '1' { d } else { Msg::Big(0xFFFF) }",
        ),
        (
            "match_values",
            "Msg",
            "process { q = match d { Msg::Idle => Msg::Small(9), _ => d }; }",
            "match d { Msg::Idle => Msg::Small(9), _ => d }",
        ),
        (
            "equal",
            "Msg",
            "q = if d == Msg::Small(1) { Msg::Big(1) } else { d };",
            "if d == Msg::Small(1) { Msg::Big(1) } else { d }",
        ),
        ("struct", "Pack", "q = d;", "d"),
        ("fields", "Pack", "q.m = d.m; q.n = d.n;", "d"),
        (
            "struct_local",
            "Pack",
            "process { let v: Pack = d; q = v; }",
            "d",
        ),
        ("array", "[Msg; 2]", "q = d;", "d"),
        (
            "elements",
            "[Msg; 2]",
            "q[0] = d[1]; q[1] = d[0];",
            "[d[1], d[0]]",
        ),
        (
            "run_time_index",
            "[Msg; 2]",
            "process { q = d; let i: integer = if s == '1' { 1 } else { 0 }; q[i] = d[1 - i]; }",
            "if s == '1' { [d[0], d[0]] } else { [d[1], d[1]] }",
        ),
    ];
    for (name, ty, body, expected) in forms {
        let (values, count) = match ty {
            "Msg" => (MSGS, 6),
            "Pack" => (PACKS, 4),
            _ => (PAIRS, 4),
        };
        let source = format!(
            r#"{MSG}
entity E {{ s: Bit in, d: {ty} in, q: {ty} out }}
impl E {{ {body} }}
#[test] entity Top {{}}
impl Top {{
    let s: Bit; let d: {ty}; let q: {ty};
    let e: E = {{ .s = s, .d = d, .q = q }};
    process {{
        for v in {values} {{
            d = v;
            for k in 0..1 {{ s = not s; await 1ns; let want: {ty} = {expected}; print!("<{{}}|{{}}>", want, q); }}
        }}
    }}
}}
"#
        );
        let (printed, trace) = agree(name, &source, 2 * count);
        if name == "direct" {
            assert_eq!(printed[0], "Small(7)|Small(7)");
            assert_eq!(printed[2], "Big(300)|Big(300)");
            // The first value is written at time zero and is what the
            // waveform holds there, as a VHDL simulator's does.
            let small = ["00000111", "00000000", "00000001", "00000000", "11111111"];
            assert_eq!(waveform(&trace, "Top.e.q.Small.v0"), small);
            let big = [0, 300, 0, 0xABCD, 0].map(|value| format!("{value:016b}"));
            assert_eq!(waveform(&trace, "Top.e.q.Big.v0"), big);
        }
    }
}

#[test]
fn registers_events_and_old_values_are_of_the_whole_value() {
    let source = format!(
        r#"{MSG}
entity E {{ clk: Bit in, d: Msg in, r: Msg out, before: Msg out, n: integer out }}
impl E {{
    let count: integer;
    process {{ if clk.rising() {{ r = d; }} }}
    process {{ if d::event {{ before = d::old; count = count + 1; }} }}
    n = count;
}}
#[test] entity Top {{}}
impl Top {{
    let clk: Bit; let d: Msg; let r: Msg; let before: Msg; let n: integer;
    let e: E = {{ .clk = clk, .d = d, .r = r, .before = before, .n = n }};
    process {{
        let last: Msg = Msg::Idle; let held: Msg = Msg::Idle; let changes: integer = 0;
        for v in [Msg::Small(7), Msg::Big(300), Msg::Big(300), Msg::Small(44), Msg::Idle, Msg::Big(0), Msg::Small(0)] {{
            if v != d {{ changes += 1; last = d; }}
            d = v; await 1ns;
            print!("<{{}} {{}} {{}}|{{}} {{}} {{}}>", held, last, changes, r, before, n);
            clk = '1'; held = v; await 1ns; clk = '0'; await 1ns;
            print!("<{{}}|{{}}>", held, r);
        }}
    }}
}}
"#
    );
    // `Big(300)` to `Small(44)` keeps the payload's low bits, and `Big(0)` to
    // `Small(0)` all of them: only the tag changes.
    agree("registers", &source, 14);
}

/// Signals start with each field at its own first value: the inactive ones do
/// not hold the shared bits. `Bit`'s is not zero, and `Num(0)` must stay so.
#[test]
fn initial_values_and_constants_are_not_disturbed_by_inactive_fields() {
    let (printed, _) = run(
        "initial",
        r#"module m;
enum L { None, Bit(Logic), Num(integer), Pair(Logic, Bool) }
const K: L = L::Num(0);
entity E { s: Bit in, q: L out, c: L out, n: integer out, e: L out }
impl E {
    let r: L = L::Num(0); let w: L = L::Num(0); let cnt: integer;
    q = r; c = K; r = if s == '1' { L::Bit('1') } else { L::Num(0) };
    process { if s::event { w = L::Num(0); } }
    process { if w::event { cnt = cnt + 1; } }
    n = cnt; e = w;
}
#[test] entity Top {}
impl Top {
    let s: Bit; let q: L; let c: L; let n: integer; let e: L;
    let dut: E = { .s = s, .q = q, .c = c, .n = n, .e = e };
    process {
        await 1ns;
        for t in 0..3 { print!("<{}|{}|{}|{}>", q, c, e, n); s = not s; await 1ns; } }
}
"#,
    );
    // The last number counts events of `w`, which is written its own value.
    let expected = [
        "Num(0)|Num(0)|Num(0)|0",
        "Bit('1')|Num(0)|Num(0)|0",
        "Num(0)|Num(0)|Num(0)|0",
        "Bit('1')|Num(0)|Num(0)|0",
    ];
    assert_eq!(printed, expected);
}

/// Numbers print without their metavalues, so the waveform is read as well.
#[test]
fn wide_real_and_metavalue_payloads_are_copied() {
    let (_, trace) = agree(
        "payloads",
        r#"module m;
use std::bits::unsigned;
enum W { Bits(unsigned<8>), One(Logic), Wide(unsigned<100>), Real(real), Text { a: Logic, b: unsigned<4> } }
fn same(w: W) -> W { return w; }
entity E { clk: Bit in, d: W in, q: W out, r: W out, l: W out, f: W out }
impl E { q = d; process { if clk.rising() { r = d; } } process { let v: W = d; l = v; } f = same(d); }
#[test] entity Top {}
impl Top {
    let clk: Bit; let d: W = W::Bits("1X0Z1100"); let q: W; let r: W; let l: W; let f: W;
    let e: E = { .clk = clk, .d = d, .q = q, .r = r, .l = l, .f = f };
    process {
        for w in [W::Bits("1X0Z1100"), W::Wide(0xFEDCBA9876543210FEDCBA987), W::One('Z'), W::Bits(3), W::Text { .a = 'X', .b = "Z01X" }, W::Real(1.5), W::One('1'), W::Bits("XXXXZZZZ")] {
            d = w; await 1ns; clk = '1'; await 1ns; clk = '0'; print!("<{}|{}|{}|{}|{}>", d, q, r, l, f);
        }
    }
}
"#,
        8,
    );
    for port in ["d", "q", "r", "l", "f"] {
        let field = |field: &str| waveform(&trace, &format!("Top.e.{port}.{field}"));
        let mut bits = field("Bits.v0");
        // The register starts before it has a value.
        if port == "r" {
            assert_eq!(bits.remove(0), "00000000");
        }
        let expected = ["1x0z1100", "00000000", "00000011", "00000000", "xxxxzzzz"];
        assert_eq!(bits, expected, "{port}");
        assert_eq!(field("One.v0"), ["0", "z", "0", "1", "0"], "{port}");
        assert_eq!(field("Text.a"), ["0", "x", "0"], "{port}");
        assert_eq!(field("Text.b"), ["0000", "z01x", "0000"], "{port}");
    }
}

#[test]
fn nested_and_generic_sum_types_are_copied() {
    let (printed, _) = agree(
        "nested",
        r#"module m;
use std::bits::unsigned;
enum Inner { A(unsigned<4>), B(unsigned<8>) }
enum Outer { Off, One(Inner), Two { x: Inner, y: unsigned<4> }, Raw(unsigned<16>), Opt(Option<unsigned<8>>) }
struct Wrap { pub m: Outer }
entity E { d: Outer in, w: Wrap in, o: Option<Inner> in, r: Result<unsigned<8>, unsigned<4>> in, q: Outer out, wq: Wrap out, oq: Option<Inner> out, rq: Result<unsigned<8>, unsigned<4>> out, wm: Outer out }
impl E { q = d; process { let k: Wrap = w; wq = k; } oq = o; process { rq = r; } wm = w.m; }
#[test] entity Top {}
impl Top {
    let d: Outer; let w: Wrap; let o: Option<Inner>; let r: Result<unsigned<8>, unsigned<4>>;
    let q: Outer; let wq: Wrap; let oq: Option<Inner>; let rq: Result<unsigned<8>, unsigned<4>>; let wm: Outer;
    let e: E = { .d = d, .w = w, .o = o, .r = r, .q = q, .wq = wq, .oq = oq, .rq = rq, .wm = wm };
    process {
        for v in [Outer::One(Inner::B(0xA5)), Outer::Raw(0xFFFF), Outer::Two { .x = Inner::A(6), .y = 15 }, Outer::Opt(Some(9)), Outer::One(Inner::A(1)), Outer::Opt(None), Outer::Off] {
            d = v; w.m = v;
            o = match v { Outer::One(i) => Some(i), _ => None };
            r = match v { Outer::Off => Err(5), Outer::Raw(x) => Err(3), _ => Ok(0x81) };
            await 1ns; print!("<{}|{}|{}|{}>", d, q, wq.m, wm); print!("<{}|{}>", o, oq); print!("<{}|{}>", r, rq);
        }
    }
}
"#,
        21,
    );
    assert_eq!(printed[0].split('|').next(), Some("One(B(165))"));
    assert_eq!(printed[6].split('|').next(), Some("Two { x: A(6), y: 15 }"));
}

#[test]
fn array_payloads_in_a_struct_pass_through_instances_and_functions() {
    let (_, trace) = agree(
        "bank",
        r#"module m;
use std::bits::unsigned;
enum State { Zero, One, Two }
enum W { None, Lanes([unsigned<4>; 2]), St([State; 3]), Big(unsigned<130>), P { s: State, l: [Logic; 2] } }
struct Bank { pub slots: [Option<unsigned<8>>; 3], pub w: W, pub t: unsigned<2> }
fn pick(a: W, b: W, s: Bit) -> W { if s == '1' { return a; } return match a { W::None => b, W::Lanes(l) => W::None, _ => a }; }
entity Pass { b: Bank in, o: Bank out }
impl Pass { o = b; }
entity E { i: unsigned<2> in, s: Bit in, b: Bank in, q: Bank out, r: Bank out, x: Option<unsigned<8>> out, p: W out, z: [W; 2] out }
impl E {
    let mid: Bank;
    let a: Pass = { .b = b, .o = mid };
    let c: Pass = { .b = mid, .o = q };
    process { r = b; r.slots[integer(i)] = b.slots[0]; r.w = pick(b.w, W::St([State::Two, State::One, State::Two]), s); }
    process { x = b.slots[integer(i)]; }
    p = pick(W::None, b.w, s);
    process { for k in 0..1 { z[k] = if k == 0 { b.w } else { W::None }; } }
}
#[test] entity Top {}
impl Top {
    let i: unsigned<2>; let s: Bit; let b: Bank; let q: Bank; let r: Bank; let x: Option<unsigned<8>>; let p: W; let z: [W; 2];
    let e: E = { .i = i, .s = s, .b = b, .q = q, .r = r, .x = x, .p = p, .z = z };
    process {
        for w in [W::Lanes([5, 10]), W::Big(0x3_0000_0000_0000_0001_8000_0000_0000_0003), W::St([State::One, State::Two, State::One]), W::P { .s = State::Two, .l = ['Z', '1'] }, W::Lanes(["XZ01", 3]), W::None] {
            b.w = w; b.slots[integer(i)] = Some(integer(i) + 20); b.slots[2 - integer(i)] = None; b.t = i;
            await 1ns;
            let want: Bank = b; want.slots[integer(i)] = b.slots[0]; want.w = pick(b.w, W::St([State::Two, State::One, State::Two]), s);
            print!("<{}|{}>", b, q); print!("<{}|{}>", want, r); print!("<{}|{}>", b.slots[integer(i)], x); print!("<{}|{}>", pick(W::None, b.w, s), p); print!("<{}|{}>", b.w, z[0]);
            i = if i == 2 { 0 } else { i + 1 }; s = not s;
        }
    }
}
"#,
        30,
    );
    for port in ["b", "mid", "q"] {
        let lanes = waveform(&trace, &format!("Top.e.{port}.w.Lanes.v0[0]"));
        // `Lanes([5, 10])` is written at time zero: the waveform starts there.
        assert_eq!(lanes, ["0101", "0000", "xz01", "0000"], "{port}");
    }
}

#[test]
fn instance_arrays_and_run_time_indices_keep_whole_values() {
    let source = format!(
        r#"{MSG}
entity Reg {{ clk: Bit in, d: Msg in, q: Msg out }}
impl Reg {{ process {{ if clk.rising() {{ q = d; }} }} }}
entity Mux {{ i: unsigned<2> in, d: [Msg; 3] in, q: Msg out }}
impl Mux {{ process {{ q = d[integer(i)]; }} }}
entity E {{ clk: Bit in, i: unsigned<2> in, d: Msg in, q: Msg out, m: Msg out, eq: Bit out }}
impl E {{
    let mem: [Msg; 3];
    let stage: [Reg; 2];
    stage[0] = Reg {{ .clk = clk, .d = d }};
    stage[1] = Reg {{ .clk = clk, .d = stage[0].q, .q = q }};
    process {{ if clk.rising() {{ mem[integer(i)] = d; }} }}
    let mux: Mux = {{ .i = i, .d = mem, .q = m }};
    eq = if q == m {{ '1' }} else {{ '0' }};
}}
#[test] entity Top {{}}
impl Top {{
    let clk: Bit; let i: unsigned<2>; let d: Msg; let q: Msg; let m: Msg; let eq: Bit;
    let e: E = {{ .clk = clk, .i = i, .d = d, .q = q, .m = m, .eq = eq }};
    process {{
        let first: Msg = Msg::Idle; let second: Msg = Msg::Idle; let model: [Msg; 3];
        for v in [Msg::Small(7), Msg::Big(300), Msg::Small(1), Msg::Idle, Msg::Big(0xABCD), Msg::Small(2), Msg::Small(2)] {{
            d = v; await 1ns; clk = '1'; second = first; first = v; model[integer(i)] = v;
            await 1ns; clk = '0';
            let both: Bit = if second == model[integer(i)] {{ '1' }} else {{ '0' }};
            print!("<{{}} {{}} {{}}|{{}} {{}} {{}}>", second, model[integer(i)], both, q, m, eq);
            i = if i == 2 {{ 0 }} else {{ i + 1 }}; await 1ns;
            print!("<{{}}|{{}}>", model[integer(i)], m);
        }}
    }}
}}
"#
    );
    agree("instances", &source, 14);
}
