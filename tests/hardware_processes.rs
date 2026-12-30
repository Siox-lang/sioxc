//! Every process and concurrent statement of the hardware is simulated as a
//! procedural process, as a testbench's are.
//! Each design here runs at a form that path had to learn: several
//! processes driving one resolved signal, the elements a process leaves
//! unwritten, an `inout` port sharing its parent's net, an element's
//! `::event` and `::old`, a function parameter named as a signal of the
//! instance, an integer promoted to `real`, element-wise operators on arrays,
//! a write through a runtime index into a row of a 2-D array, a trait method
//! called through a view port, and a write through a runtime index into one
//! packed signal. A process that can make no metavalue writes no codes.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Build `source`'s tests, run them and give what they printed. `wave` also
/// records a waveform there.
fn run(name: &str, source: &str, wave: Option<&std::path::Path>) -> String {
    let dir = std::env::temp_dir().join(format!("siox_hw_processes_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(name);
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "-o"])
        .arg(&binary)
        .arg(&file)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&built.stdout).to_string()
        + &String::from_utf8_lossy(&built.stderr);
    if built.status.success() {
        let mut test = Command::new(&binary);
        if let Some(wave) = wave {
            test.arg("-o").arg(wave);
        }
        let ran = test.output().unwrap();
        text += &String::from_utf8_lossy(&ran.stdout);
        text += &String::from_utf8_lossy(&ran.stderr);
    }
    text
}

/// The IR `source`'s tests are built from.
fn ir(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_hw_processes_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "ir"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(built.status.success(), "{name} did not lower");
    String::from_utf8_lossy(&built.stdout).to_string()
}

fn have_clang() -> bool {
    let found = Command::new("clang").arg("--version").output().is_ok();
    if !found {
        eprintln!("skipping: clang not found");
    }
    found
}

/// Run `source`: it prints `expected` and passes.
fn runs(name: &str, source: &str, expected: &[&str]) {
    if !have_clang() {
        return;
    }
    let out = run(name, source, None);
    for line in expected {
        assert!(out.contains(line), "{name} did not print `{line}`:\n{out}");
    }
    assert!(out.contains("test result: ok"), "{name} failed:\n{out}");
}

#[test]
fn processes_driving_a_resolved_signal_resolve() {
    runs(
        "bus",
        "module bus;
use std::logic::Logic;
entity Bus { en_a: Bit in, a: Logic in, en_b: Bit in, b: Logic in, bus: Logic out }
impl Bus {
    if en_a { bus = a; } else { bus = 'Z'; }
}
impl Bus {
    if en_b { bus = b; } else { bus = 'Z'; }
}
#[test]
entity T {}
impl T {
    let en_a: Bit = '0'; let a: Logic = '1';
    let en_b: Bit = '0'; let b: Logic = '0';
    let bus: Logic;
    let d: Bus = { .en_a = en_a, .a = a, .en_b = en_b, .b = b, .bus = bus };
    await 1ns;
    print!(\"idle {}\", bus);
    en_a = '1';
    await 1ns;
    print!(\"a {}\", bus);
    en_a = '0'; en_b = '1';
    await 1ns;
    print!(\"b {}\", bus);
    en_a = '1';
    await 1ns;
    print!(\"both {}\", bus);
}
",
        &["idle 'Z'", "a '1'", "b '0'", "both 'X'"],
    );
}

/// An element no process writes has no driver, and keeps the value the
/// signal is declared with, as in VHDL. It read `'Z'`.
#[test]
fn an_element_nothing_writes_keeps_its_declared_value() {
    runs(
        "lanes",
        "module lanes;
use std::bits::unsigned;
entity Comb { lanes: unsigned<4> out }
impl Comb {
    let held: unsigned<4> = \"HLHL\";
    lanes_writes: process {
        held[1] = '1';
        held[3] = '0';
    }
    lanes = held;
}
#[test]
entity T {}
impl T {
    let comb: Comb = {};
    await 1ns;
    print!(\"lanes {} {} {} {}\", comb.lanes[3], comb.lanes[2], comb.lanes[1], comb.lanes[0]);
}
",
        &["lanes '0' 'L' '1' 'L'"],
    );
}

/// A process holds what it wrote while its condition is false, as a VHDL
/// driver does. It released a vector to `Z` instead, so `held` read 0 and a
/// process could not read what it had written.
#[test]
fn a_process_holds_what_it_wrote_under_a_condition() {
    runs(
        "holds",
        "module holds;
use std::bits::unsigned;
use std::logic::{Bit, Logic};
entity Latch { en: Bit in, d: unsigned<8> in, held: unsigned<8> out, low: unsigned<8> out, one: Logic out }
impl Latch {
    process { if en == '1' { held = d; } }
    process { if en == '1' { low[3..0] = d[3..0]; } }
    process { if en == '1' { one = d[0]; } }
}
entity Climb { top: unsigned<8> in, y: unsigned<8> out }
impl Climb {
    let count: unsigned<8> = 0;
    process { if count < top { count = count + 1; } }
    y = count;
}
#[test]
entity T {}
impl T {
    let en: Bit = '0'; let d: unsigned<8> = 0;
    let held: unsigned<8>; let low: unsigned<8>; let one: Logic;
    let l: Latch = { .en = en, .d = d, .held = held, .low = low, .one = one };
    let top: unsigned<8> = 0; let y: unsigned<8>;
    let c: Climb = { .top = top, .y = y };
    await 1ns;
    en = '1'; d = 9; top = 200;
    await 1ns;
    print!(\"on {} {} {} {}\", held, low[3..0], one, y);
    en = '0';
    await 1ns;
    d = 4;
    await 1ns;
    print!(\"off {} {} {} {}\", held, low[3..0], one, y);
}
",
        &["on 9 9 '1' 200", "off 9 9 '1' 200"],
    );
}

/// The same for each field of a struct, written whole or in part.
#[test]
fn a_process_holds_the_struct_it_wrote_under_a_condition() {
    runs(
        "struct_holds",
        "module struct_holds;
use std::bits::unsigned;
use std::logic::{Bit, Logic};
struct Beat { pub data: unsigned<8>, pub last: Logic }
entity Latch { en: Bit in, d: unsigned<8> in, whole: Beat out, field: Beat out }
impl Latch {
    process { if en == '1' { whole = Beat { .data = d, .last = d[0] }; } }
    process { if en == '1' { field.data[3..0] = d[3..0]; field.last = d[0]; } }
}
#[test]
entity T {}
impl T {
    let en: Bit = '0'; let d: unsigned<8> = 0;
    let whole: Beat; let field: Beat;
    let l: Latch = { .en = en, .d = d, .whole = whole, .field = field };
    await 1ns;
    en = '1'; d = 9;
    await 1ns;
    print!(\"on {} {} {} {}\", whole.data, whole.last, field.data[3..0], field.last);
    en = '0';
    await 1ns;
    d = 4;
    await 1ns;
    print!(\"off {} {} {} {}\", whole.data, whole.last, field.data[3..0], field.last);
}
",
        &["on 9 '1' 9 '1'", "off 9 '1' 9 '1'"],
    );
}

/// An element holds what each process that writes it last wrote, whoever
/// writes the elements beside it: one that several write resolves among what
/// they hold, and a process gives way by writing `'Z'`.
#[test]
fn each_element_holds_what_its_writers_last_wrote() {
    runs(
        "lanes_held",
        "module lanes_held;
use std::logic::{Bit, Logic};
use std::bits::unsigned;
// Two parts of one process.
entity B { en: Logic in, d: unsigned<8> in, r: unsigned<8> out }
impl B { process { if en == '1' { r[3..0] = d[3..0]; } r[7..4] = d[7..4]; } }
// A part each of two processes, and `r[3]` of neither.
entity C { en: Logic in, d: unsigned<8> in, r: unsigned<8> out }
impl C {
    process { if en == '1' { r[7..4] = d[7..4]; } }
    process { r[2..0] = d[2..0]; }
}
// Each element under an enable of its own.
entity D { en: unsigned<8> in, d: unsigned<8> in, r: unsigned<8> out }
impl D { process { for k in 0..7 { if en[k] == '1' { r[k] = d[k]; } } } }
// Bits 5..2 of both, and the rest of one.
entity G { en: Logic in, e2: Logic in, d: unsigned<8> in, r: unsigned<8> out }
impl G {
    process { if en == '1' { r[7..2] = d[7..2]; } else { r[5..2] = \"ZZZZ\"; } }
    process { if e2 == '1' { r[5..0] = not d[5..0]; } else { r[5..2] = \"ZZZZ\"; } }
}
// The same of an array of codes, labelled upwards.
entity A { en: Logic in, e2: Logic in, d: [Logic; 4] in, r: [Logic; 4] out }
impl A {
    process { if en == '1' { r[0] = d[0]; r[1] = d[1]; } else { r[1] = 'Z'; } }
    process { if e2 == '1' { r[1] = d[2]; r[2] = d[2]; } else { r[1] = 'Z'; } r[3] = d[3]; }
}
#[test] entity T {}
impl T {
    let en: Logic = '1'; let e2: Logic = '0'; let ev: unsigned<8> = 0xF0; let d: unsigned<8> = 0xA5;
    let e: [Logic; 4] = ['1', '0', '1', '0'];
    let b: unsigned<8>; let c: unsigned<8>; let l: unsigned<8>; let g: unsigned<8>; let a: [Logic; 4];
    let ib: B = { .en = en, .d = d, .r = b };
    let ic: C = { .en = en, .d = d, .r = c };
    let id: D = { .en = ev, .d = d, .r = l };
    let ig: G = { .en = en, .e2 = e2, .d = d, .r = g };
    let ia: A = { .en = en, .e2 = e2, .d = e, .r = a };
    process {
        await 1ns; ev = 0x0F; await 1ns;
        print!(\"on b {:?} c {:?} d {:?}\", b, [c[7], c[6], c[5], c[4], c[2], c[1], c[0]], l);
        print!(\"on g {:?} a {:?}\", [g[7], g[6], g[5], g[4], g[3], g[2]], a);
        en = '0'; ev = 0; await 1ns;
        print!(\"off b {:?} c {:?} d {:?}\", b, [c[7], c[6], c[5], c[4], c[2], c[1], c[0]], l);
        print!(\"off g {:?} a {:?}\", [g[7], g[6], g[5], g[4], g[3], g[2]], a);
        e2 = '1'; await 1ns;
        print!(\"two g {:?} a {:?}\", [g[7], g[6], g[5], g[4], g[3], g[2], g[1], g[0]], a);
        e2 = '0'; await 1ns;
        print!(\"end g {:?} a {:?}\", [g[7], g[6], g[5], g[4], g[3], g[2], g[1], g[0]], a);
    }
}
",
        &[
            "on b 165 c 1010101 d 165",
            "on g 101001 a 10U0",
            "off b 165 c 1010101 d 165",
            "off g 10ZZZZ a 1ZU0",
            "two g 10011010 a 1110",
            "end g 10ZZZZ10 a 1Z10",
        ],
    );
}

/// The same of the fields of an element of an array of structs, which is one
/// signal: `r[1].b` has two drivers, every other field one.
#[test]
fn each_field_of_an_element_holds_what_its_writers_last_wrote() {
    runs(
        "shared_fields",
        "module shared_fields;
use std::logic::{Bit, Logic};
use std::bits::unsigned;
struct P { pub a: unsigned<4>, pub b: unsigned<2> }
// A field each, and `b` of element 1 of both.
entity X { en: Logic in, e2: Logic in, r: [P; 2] out }
impl X {
    process { if en == '1' { r[1].a = 5; r[1].b = 1; r[0].a = 9; } else { r[1].b = \"ZZ\"; } }
    process { if e2 == '1' { r[1].b = 2; r[0].b = 3; } else { r[1].b = \"ZZ\"; } }
}
#[test] entity T {}
impl T {
    let en: Logic = '0'; let e2: Logic = '0'; let x: [P; 2];
    let ix: X = { .en = en, .e2 = e2, .r = x };
    process {
        for i in 0..5 {
            await 1ns;
            print!(\"{} x1a {:?} x1b {:?} x0a {:?} x0b {:?}\", i, [x[1].a[3], x[1].a[2], x[1].a[1], x[1].a[0]], [x[1].b[1], x[1].b[0]], [x[0].a[3], x[0].a[2], x[0].a[1], x[0].a[0]], [x[0].b[1], x[0].b[0]]);
            en = if i == 0 or i == 4 { '1' } else { '0' }; e2 = if i == 2 or i == 4 { '1' } else { '0' };
        }
        await 1ns;
        print!(\"both x1b {:?}\", [x[1].b[1], x[1].b[0]]);
    }
}
",
        &[
            "0 x1a UUUU x1b ZZ x0a UUUU x0b UU",
            "1 x1a 0101 x1b 01 x0a 1001 x0b UU",
            "2 x1a 0101 x1b ZZ x0a 1001 x0b UU",
            "3 x1a 0101 x1b 10 x0a 1001 x0b 11",
            "4 x1a 0101 x1b ZZ x0a 1001 x0b 11",
            "5 x1a 0101 x1b XX x0a 1001 x0b 11",
            "both x1b ZZ",
        ],
    );
}

/// Two processes that write the same field of an element of an array of
/// structs, whose type has no `Resolve`, conflict as they would on a signal
/// of that type; two that write a field each do not.
#[test]
fn processes_that_share_an_unresolved_field_conflict() {
    let source = |second: &str| {
        format!(
            "module fields;
enum K {{ A, B }}
struct M {{ pub k: K, pub on: Bool }}
entity C {{ en: Bit in, r: [M; 2] out }}
impl C {{
    process {{ if en == '1' {{ r[1].k = K::B; }} }}
    process {{ {second} }}
}}
#[test]
entity T {{}}
impl T {{
    let en: Bit = '1';
    let r: [M; 2];
    let c: C = {{ .en = en, .r = r }};
    await 1ns;
    print!(\"{{:?}}\", r[1]);
}}
"
        )
    };
    if !have_clang() {
        return;
    }
    let conflict = run("fields_shared", &source("r[1].k = K::A;"), None);
    assert!(
        conflict.contains("E-P014") && conflict.contains("r[1]"),
        "{conflict}"
    );
    assert_eq!(conflict.matches("E-P014").count(), 1, "{conflict}");
    runs(
        "fields_apart",
        &source("r[1].on = true;"),
        &["M { k: B, on: true }"],
    );
}

/// Every element an index may select has the process for its driver, which
/// holds the ones written before; a row it writes nowhere keeps its value.
#[test]
fn an_element_written_before_holds_while_another_is_written() {
    runs(
        "indexed",
        "module indexed;
use std::bits::unsigned;
use std::logic::Logic;
entity Set { k: unsigned<2> in, v: Logic in, any: unsigned<4> out, arms: unsigned<4> out, rows: [unsigned<4>; 3] out }
impl Set {
    process { any[k] = v; }
    process {
        match k {
            0 => { arms = 5; }
            1 => { arms[1] = '1'; }
            _ => {}
        }
    }
    process { if v == '1' { rows[0] = 7; } else { rows[1] = 3; } }
}
#[test]
entity T {}
impl T {
    let k: unsigned<2> = 0; let v: Logic = '1';
    let any: unsigned<4>; let arms: unsigned<4>; let rows: [unsigned<4>; 3];
    let s: Set = { .k = k, .v = v, .any = any, .arms = arms, .rows = rows };
    await 1ns;
    print!(\"first {} {} {} {}\", any[0], arms, rows[0], rows[2][0]);
    k = 1;
    await 1ns;
    print!(\"second {} {} {}\", any[0], any[1], arms);
    k = 2; v = '0';
    await 1ns;
    print!(\"third {} {} {} {} {} {}\", any[0], any[1], any[2], arms, rows[0], rows[1]);
}
",
        &["first '1' 5 7 'U'", "second '1' '1' 7", "third '1' '1' '0' 7 7 3"],
    );
}

#[test]
fn an_inout_port_drives_and_reads_the_shared_net() {
    runs(
        "pads",
        "module pads;
use std::logic::Logic;
entity Pad { drive: Logic in, en: Logic in, pin: Logic inout, sensed: Logic out }
impl Pad {
    pin = if en == '1' { drive } else { 'Z' };
    sensed = pin;
}
entity Pair { da: Logic in, ea: Logic in, db: Logic in, eb: Logic in, sa: Logic out, sb: Logic out }
impl Pair {
    let wire: Logic;
    let a: Pad = { .drive = da, .en = ea, .pin = wire, .sensed = sa };
    let b: Pad = { .drive = db, .en = eb, .pin = wire, .sensed = sb };
}
#[test]
entity T {}
impl T {
    let da: Logic = '1'; let ea: Logic = '1';
    let db: Logic = '0'; let eb: Logic = '0';
    let sa: Logic; let sb: Logic;
    let p: Pair = { .da = da, .ea = ea, .db = db, .eb = eb, .sa = sa, .sb = sb };
    await 1ns;
    print!(\"a drives {} {}\", sa, sb);
    eb = '1';
    await 1ns;
    print!(\"both drive {} {}\", sa, sb);
}
",
        &["a drives '1' '1'", "both drive 'X' 'X'"],
    );
}

#[test]
fn an_elements_event_and_old_are_its_own() {
    runs(
        "history",
        "module history;
use std::bits::unsigned;
entity Watch { xs: [unsigned<8>; 2] in, changed: unsigned<8> out, before: unsigned<8> out }
impl Watch {
    let count: unsigned<8> = 0;
    watch: process {
        if xs[1]::event { count = count + 1; before = xs[1]::old; }
    }
    changed = count;
}
#[test]
entity T {}
impl T {
    let xs: [unsigned<8>; 2] = [1, 2];
    let w: Watch = { .xs = xs };
    await 1ns;
    xs[0] = 5;
    await 1ns;
    print!(\"after the other {}\", w.changed);
    xs[1] = 7;
    await 1ns;
    print!(\"after its own {} was {}\", w.changed, w.before);
}
",
        // The value `xs` is declared with is the one the port starts with: no
        // event at time zero.
        &["after the other 0", "after its own 1 was 2"],
    );
}

#[test]
fn a_parameter_is_not_the_instances_signal_of_its_name() {
    runs(
        "shadow",
        "module shadow;
use std::bits::unsigned;
struct Pair { pub a: unsigned<8>, pub b: unsigned<8> }
fn makePair(k: unsigned<8>) -> Pair { return Pair { .a = k, .b = k + 1 }; }
fn takesPair(p: Pair) -> unsigned<8> { return p.a * 10 + p.b; }
entity Hw { own: unsigned<8> out, given: unsigned<8> out }
impl Hw {
    let p: Pair = makePair(1);
    own = p.a * 10 + p.b;
    given = takesPair({ 5, 6 });
}
#[test]
entity T {}
impl T {
    let own: unsigned<8>; let given: unsigned<8>;
    let h: Hw = { .own = own, .given = given };
    await 1ns;
    print!(\"own {} given {}\", own, given);
}
",
        &["own 12 given 56"],
    );
}

#[test]
fn an_integer_is_promoted_to_real_by_value() {
    runs(
        "promoted",
        "module promoted;
extern \"C\" { pub fn labs(value: integer) -> integer; }
entity Mixed { value: integer in, called: real out, shifted: real out }
impl Mixed {
    called = labs(value) + 0.5;
    shifted = (value >> 1) + 0.5;
}
#[test]
entity T {}
impl T {
    let value: integer = -7;
    let m: Mixed = { .value = value };
    await 1ns;
    print!(\"called {} shifted {}\", m.called, m.shifted);
}
",
        &["called 7.5 shifted -3.5"],
    );
}

#[test]
fn a_processes_contribution_is_no_waveform_signal() {
    if !have_clang() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("siox_hw_processes_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wave = dir.join("contribution.vcd");
    let source = "module contribution;
use std::logic::Logic;
entity Bus { a: Logic in, b: Logic in, bus: Logic out }
impl Bus {
    bus = a;
    bus = b;
}
#[test]
entity T {}
impl T {
    let a: Logic = '1'; let b: Logic = 'Z';
    let bus: Logic;
    let d: Bus = { .a = a, .b = b, .bus = bus };
    await 1ns;
    print!(\"bus {}\", bus);
}
";
    let out = run("contribution", source, Some(&wave));
    assert!(out.contains("bus '1'"), "{out}");
    let vcd = std::fs::read_to_string(&wave).unwrap();
    assert!(vcd.contains("bus"), "{vcd}");
    assert!(!vcd.contains("$driver"), "{vcd}");
}

#[test]
fn element_wise_operators_take_arrays_apart_by_position() {
    runs(
        "elementwise",
        "module elementwise;
use std::logic::Logic;
entity Ops {
    a: [Logic; -1..1] in,
    b: [Logic; 7..5] in,
    pick: Bit in,
    matrix: [[Logic; 9..7]; -1..0] in,
    chosen: [Logic; 12..10] out,
    flipped: [[Logic; -4..-2]; 7..6] out
}
impl Ops {
    chosen = a and if pick == '1' { b } else { ['0', 'X', 'Z'] };
    flipped = not matrix;
}
#[test]
entity T {}
impl T {
    let a: [Logic; -1..1] = ['0', 'X', '1'];
    let b: [Logic; 7..5] = ['1', '0', 'Z'];
    let pick: Bit = '1';
    let matrix: [[Logic; 9..7]; -1..0] = [['1', '1', '0'], ['X', '1', '1']];
    let dut: Ops = { .a = a, .b = b, .pick = pick, .matrix = matrix };
    await 1ns;
    print!(\"chosen {} {} {}\", dut.chosen[12], dut.chosen[11], dut.chosen[10]);
    pick = '0';
    await 1ns;
    print!(\"other {} {} {}\", dut.chosen[12], dut.chosen[11], dut.chosen[10]);
    print!(\"flipped {} {} {}\", dut.flipped[7][-2], dut.flipped[6][-4], dut.flipped[6][-3]);
}
",
        &[
            "chosen '0' '0' 'X'",
            "other '0' 'X' 'X'",
            "flipped '1' 'X' '0'",
        ],
    );
}

#[test]
fn a_runtime_index_writes_the_row_it_names() {
    runs(
        "rows",
        "module rows;
use std::bits::unsigned;
fn put(target: [unsigned<64>; 2], value: [unsigned<64>; 2]) { target = value; }
entity Rows { clk: Bit in, index: integer in, k: unsigned<64> in, low: unsigned<64> out, high: unsigned<64> out }
impl Rows {
    let matrix: [[unsigned<64>; 9..8]; -1..0] = [[0, 0], [0, 0]];
    if clk.rising() { put(matrix[index], [k + 7, k + 8]); }
    low = matrix[-1][8];
    high = matrix[0][9];
}
#[test]
entity T {}
impl T {
    let clk: Bit = '0';
    let index: integer = -1;
    let k: unsigned<64> = 1;
    let r: Rows = { .clk = clk, .index = index, .k = k };
    await 1ns;
    clk = '1';
    await 1ns;
    clk = '0';
    index = 0;
    k = 10;
    await 1ns;
    clk = '1';
    await 1ns;
    print!(\"rows {} {}\", r.low, r.high);
}
",
        &["rows 9 17"],
    );
}

#[test]
fn a_view_ports_method_is_its_views() {
    runs(
        "views",
        "module views;
use std::bits::unsigned;
trait Readable<T> { fn read() -> T; }
fn read<Bus: Readable, Value>(bus: Bus) -> Value { return bus.read(); }
struct Pipe { pub forward: unsigned<8>, pub back: unsigned<8> }
view Sender for Pipe { forward out, back in }
view Receiver for Pipe { forward in, back out }
impl Readable<unsigned<8>> for Pipe Sender { fn read() -> unsigned<8> { return self.back; } }
impl Readable<unsigned<8>> for Pipe Receiver { fn read() -> unsigned<8> { return self.forward; } }
entity Send { bus: Pipe Sender, value: unsigned<8> in, heard: unsigned<8> out }
impl Send { bus.forward = value; heard = read(bus); }
entity Receive { bus: Pipe Receiver, value: unsigned<8> in, heard: unsigned<8> out }
impl Receive { bus.back = value; heard = read(bus); }
#[test]
entity T {}
impl T {
    let wire: Pipe;
    let s: Send = { .bus = wire, .value = 3 };
    let r: Receive = { .bus = wire, .value = 40 };
    await 1ns;
    print!(\"sender heard {} receiver heard {}\", s.heard, r.heard);
}
",
        &["sender heard 40 receiver heard 3"],
    );
}

#[test]
fn a_runtime_index_into_one_signal_keeps_its_codes() {
    runs(
        "dynx",
        "module dynx;
use std::bits::unsigned;
use std::logic::Logic;
entity W { clk: Bit in, index: integer in, data: Logic in, q: Logic out }
impl W {
    let word: unsigned<7..0> = \"00000000\";
    if clk.rising() { word[index] = data; }
    q = word[index];
}
#[test]
entity T {}
impl T {
    let clk: Bit = '0';
    let index: integer = 2;
    let data: Logic = 'X';
    let q: Logic;
    let w: W = { .clk = clk, .index = index, .data = data, .q = q };
    await 1ns;
    clk = '1';
    await 1ns;
    print!(\"q {}\", q);
    index = 3;
    await 1ns;
    print!(\"other {}\", q);
}
",
        &["q 'X'", "other '0'"],
    );
}

#[test]
fn a_process_that_makes_no_metavalue_keeps_no_codes() {
    let source = "module clean;
use std::bits::unsigned;
entity Count { clk: Bit in, q: unsigned<8> out }
impl Count {
    let n: unsigned<8> = 0;
    if clk.rising() { n = n + 1; }
    q = n;
}
#[test]
entity T {}
impl T {
    let clk: Bit = '0';
    let c: Count = { .clk = clk };
    await 1ns;
    clk = '1';
    await 1ns;
    print!(\"q {}\", c.q);
}
";
    let lowered = ir("clean", source);
    // Its output does: a port has no start value, so it starts at all 'U'.
    assert!(
        !lowered.contains("signal T.c.n$meta"),
        "a counter of a `Bit` clock has no companion:\n{lowered}"
    );
    runs("clean", source, &["q 1"]);
}

/// A call bound by a `let`, or passed as an argument, runs where it stands,
/// once and whole, whichever of its fields are read afterwards and under
/// whatever selection: not once a read, and not never. A `let` in a branch
/// runs when its branch does.
#[test]
fn a_bound_call_runs_once_whatever_reads_it() {
    if !have_clang() {
        return;
    }
    let functions = r#"
extern "C" { fn putchar(value: integer) -> integer; }
struct Pair { pub left: integer, pub right: integer }
fn leaf(value: integer) -> integer { return putchar(value + 65) - 64; }
fn partial(value: integer) -> Pair { return Pair { .left = leaf(value), .right = leaf(value + 10) }; }
fn consume(value: integer, left: Bool, right: Bool) -> integer {
    let pair: Pair = partial(value);
    let a: integer = if left { pair.left } else { 0 };
    let b: integer = if right { pair.right } else { 0 };
    return a + b;
}
fn pick(pair: Pair, left: Bool, right: Bool) -> integer {
    return (if left { pair.left } else { 0 }) + (if right { pair.right } else { 0 });
}
fn inner(value: integer, flag: Bool) -> integer {
    if flag {
        let seen: integer = leaf(value + 20);
        return if value > 100 { seen } else { 7 };
    }
    return 3;
}
"#;
    // In a testbench: each line starts with what its calls printed.
    let out = run(
        "bound_calls",
        &format!(
            "module bound;{functions}#[test] entity T {{}}\n\
             impl T {{ run: process {{\n\
             print!(\"| both {{}}\", consume(1, true, true));\n\
             print!(\"| none {{}}\", consume(1, false, false));\n\
             print!(\"| picked {{}}\", pick(partial(1), true, true));\n\
             print!(\"| unpicked {{}}\", pick(partial(1), false, false));\n\
             print!(\"| inner {{}} {{}}\", inner(1, true), inner(1, false));\n\
             }} }}\n"
        ),
        None,
    );
    for line in [
        "BL| both 14",
        "BL| none 0",
        "BL| picked 14",
        "BL| unpicked 0",
        "V| inner 7 3",
    ] {
        assert!(
            out.lines().any(|printed| printed == line),
            "`{line}`:\n{out}"
        );
    }
    // In hardware: every evaluation prints its whole pair, whatever the
    // selections read of it, `BL` by the `let` and `DN` by the argument.
    let out = run(
        "bound_calls_hw",
        &format!(
            "module bound;{functions}\
             entity Probe {{ left: Bool in, right: Bool in, a: integer out, b: integer out }}\n\
             impl Probe {{ a = consume(1, left, right); b = pick(partial(3), left, right); }}\n\
             #[test] entity T {{}}\n\
             impl T {{\n\
             let left: Bool = false; let right: Bool = false; let a: integer; let b: integer;\n\
             let probe: Probe = {{ .left = left, .right = right, .a = a, .b = b }};\n\
             run: process {{\n\
             await 1ns; assert!(a == 0 and b == 0, \"neither\");\n\
             left = true; await 1ns; assert!(a == 2 and b == 4, \"left\");\n\
             left = false; right = true; await 1ns; assert!(a == 12 and b == 14, \"right\");\n\
             left = true; await 1ns; assert!(a == 14 and b == 18, \"both\");\n\
             }} }}\n"
        ),
        None,
    );
    assert!(out.contains("1 passed; 0 failed"), "{out}");
    let effects = (out.split("running 1 test\n").nth(1))
        .and_then(|rest| rest.split("test bound::T").next())
        .unwrap_or_else(|| panic!("{out}"));
    let pairs: Vec<&str> = (0..effects.len() / 2)
        .map(|at| &effects[2 * at..2 * at + 2])
        .collect();
    assert!(
        effects.len().is_multiple_of(2) && pairs.iter().all(|pair| ["BL", "DN"].contains(pair)),
        "{effects:?}"
    );
    for pair in ["BL", "DN"] {
        let evaluations = pairs.iter().filter(|printed| **printed == pair).count();
        assert!(
            evaluations >= 4,
            "{pair} printed {evaluations} times: {effects:?}"
        );
    }
}

/// A `match` arm may name its variant through a type alias, in a testbench
/// process as in hardware. An array's slot that a construction wires is one
/// instance: its ports are signals once, all driven.
#[test]
fn alias_patterns_and_wired_slots_lower_once() {
    let source = r#"module alias_pattern;
pub enum Base { Low = 9, High = 17 }
pub enum Mode(Base);
pub type Alias = Mode;
impl Mode {
    pub static fn new(v: integer) -> Self {
        if v == 0 { return Mode::Low; }
        return Mode::High;
    }
}
entity Select { value: integer in, code: integer out }
impl Select {
    code = match Alias::new(value) { Alias::Low => 9, Alias::High => 17 };
}
#[test]
entity Tb {}
impl Tb {
    let group: [Select; 2];
    group[0] = Select { .value = 0 };
    group[1] = Select { .value = 1 };
    process {
        let own: integer = match Alias::new(1) { Alias::Low => 9, Alias::High => 17 };
        await 1ns;
        print!("own {} {} {}", own, group[0].code, group[1].code);
    }
}
"#;
    let printed = run("alias_pattern", source, None);
    assert!(printed.contains("own 17 9 17"), "{printed}");
    let ir = ir("alias_pattern_ir", source);
    let ports = ir
        .lines()
        .filter(|line| line.starts_with("signal "))
        .count();
    assert_eq!(ports, 4, "{ir}");
}
