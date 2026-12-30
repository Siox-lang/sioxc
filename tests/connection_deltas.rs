//! A connection takes no delta cycle, whether it is of a whole signal, of a
//! part or converts, and neither does the resolution of several drivers. So
//! VHDL has it: a port gets its value in the update that gives the signal its
//! own. An expression in a connection is a process, one delta later.

use std::path::PathBuf;
use std::process::Command;

fn run(name: &str, src: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_connection_deltas_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file: PathBuf = dir.join(format!("{name}.siox"));
    std::fs::write(&file, src).unwrap();
    let bin = dir.join(format!("{name}.bin"));
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&file)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&bin).output().unwrap();
    let text =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    (ran.status.success(), text)
}

/// Counts the changes of `v` in the delta in which `whole` changes, and those
/// in another one.
const WATCH: &str = "\
entity Watch { v: unsigned<2> in, whole: unsigned<4> in, same: integer out, later: integer out }
impl Watch {
    process {
        if v::event {
            if whole::event { same = same + 1; } else { later = later + 1; }
        }
    }
}
";

fn watched(connection: &str) -> String {
    format!(
        "module m;
use std::bits::unsigned;
use std::bits::signed;
fn flip(x: unsigned<2>) -> unsigned<2> {{ return x xor 3; }}
{WATCH}
entity Inner {{ v: unsigned<2> in, whole: unsigned<4> in, same: integer out, later: integer out }}
impl Inner {{ let w: Watch = {{ .v = v, .whole = whole, .same = same, .later = later }}; }}
entity Top {{ ck: unsigned<4> in, same: integer out, later: integer out }}
impl Top {{ let i: Inner = {{ .v = {connection}, .whole = ck, .same = same, .later = later }}; }}
#[test] entity T {{}}
impl T {{
    let ck: unsigned<4> = 0; let same: integer; let later: integer;
    let t: Top = {{ .ck = ck, .same = same, .later = later }};
    process {{
        await 1ns;
        for k in 1..3 {{ ck = 8; await 1ns; ck = 0; await 1ns; }}
        print!(\"end {{}} {{}}\", same, later);
    }}
}}
"
    )
}

#[test]
fn a_part_and_a_conversion_change_with_the_signal() {
    for (name, connection) in [
        ("part", "ck[3..2]"),
        ("cast", "unsigned<2>(signed<2>(ck[3..2]))"),
        ("function", "flip(ck[3..2])"),
    ] {
        let (ok, out) = run(name, &watched(connection));
        assert!(ok, "{out}");
        assert!(out.contains("end 6 0"), "{connection}: {out}");
    }
}

#[test]
fn the_value_a_port_starts_with_is_no_event() {
    let (ok, out) = run(
        "start",
        &format!(
            "module m;
use std::bits::unsigned;
{WATCH}
entity Top {{ same: integer out, later: integer out }}
impl Top {{
    let k: unsigned<4> = 8;
    let w: Watch = {{ .v = k[3..2], .whole = k, .same = same, .later = later }};
}}
#[test] entity T {{}}
impl T {{
    let same: integer; let later: integer;
    let t: Top = {{ .same = same, .later = later }};
    process {{ await 1ns; print!(\"start {{}} {{}}\", same, later); }}
}}
"
        ),
    );
    assert!(ok, "{out}");
    assert!(out.contains("start 0 0"), "{out}");
}

#[test]
fn an_expression_is_a_process_and_takes_a_delta() {
    let (ok, out) = run("expression", &watched("ck[3..2] xor 1"));
    assert!(ok, "{out}");
    assert!(out.contains("end 0 "), "{out}");
}

#[test]
fn a_clock_through_a_part_does_not_race_with_the_data() {
    let (ok, out) = run(
        "shift",
        "module m;
use std::logic::Logic;
use std::bits::unsigned;
use std::bits::signed;
entity Reg { clk: Logic in, d: unsigned<4> in, q: unsigned<4> out }
impl Reg { process { if clk.rising() { q = d; } } }
entity Deep { v: unsigned<2> in, d: unsigned<4> in, q: unsigned<4> out }
impl Deep { let r: Reg = { .clk = v[1], .d = d, .q = q }; }
entity Top { ck: unsigned<4> in, d: unsigned<4> in, a: unsigned<4> out, b: unsigned<4> out, y: unsigned<8> out }
impl Top {
    let r1: Reg = { .clk = ck[3], .d = d, .q = a };
    let r2: Deep = { .v = ck[3..2], .d = a, .q = b };
    let r3: Reg = { .clk = ck[3], .d = unsigned<4>(signed<4>(b)), .q = y[3..0] };
    let r4: Deep = { .v = ck[3..2], .d = y[3..0], .q = y[7..4] };
}
#[test] entity T {}
impl T {
    let ck: unsigned<4> = 0; let d: unsigned<4> = 0;
    let a: unsigned<4>; let b: unsigned<4>; let y: unsigned<8>;
    let t: Top = { .ck = ck, .d = d, .a = a, .b = b, .y = y };
    process {
        for k in 1..5 { d = k; await 1ns; ck = 8; await 1ns; ck = 0; await 1ns; }
        print!(\"stages {} {} {} {}\", a, b, y[3..0], y[7..4]);
    }
}
",
    );
    assert!(ok, "{out}");
    assert!(out.contains("stages 5 4 3 2"), "{out}");
}

#[test]
fn a_resolved_signal_changes_with_its_drivers() {
    let (ok, out) = run(
        "resolved",
        "module m;
use std::logic::Logic;
entity Off { y: Logic out }
impl Off { y = 'Z'; }
entity Top { c: Logic in, n: integer out, late: integer out }
impl Top {
    let bus: Logic; let one: Logic;
    let off: Off = { .y = bus };
    process { bus = c; one = c; }
    process { if bus::event { if one::event { n = n + 1; } else { late = late + 1; } } }
}
#[test] entity T {}
impl T {
    let c: Logic = '0'; let n: integer; let late: integer;
    let t: Top = { .c = c, .n = n, .late = late };
    process {
        await 1ns; let before: integer = n; c = '1'; await 1ns; c = '0'; await 1ns;
        print!(\"count {} {}\", n - before, late);
    }
}
",
    );
    assert!(ok, "{out}");
    assert!(out.contains("count 2 0"), "{out}");
}

#[test]
fn a_loop_through_a_conversion_meets_the_delta_limit() {
    let (ok, out) = run(
        "loops",
        "module m;
use std::bits::unsigned;
fn flip(x: unsigned<2>) -> unsigned<2> { return x xor 3; }
entity Pass { go: Bit in, a: unsigned<2> in, y: unsigned<2> out }
impl Pass { y = if go == '1' { a } else { 0 }; }
entity Top { go: Bit in, y: unsigned<2> out }
impl Top { let q: unsigned<2> = 0; let p: Pass = { .go = go, .a = flip(q), .y = q }; y = q; }
#[test] entity T {}
impl T { let go: Bit = '0'; let y: unsigned<2>; let t: Top = { .go = go, .y = y }; process { await 1ns; go = '1'; await 1ns; print!(\"unreachable\"); } }
",
    );
    assert!(!ok, "{out}");
    assert!(out.contains("the design did not settle"), "{out}");
    assert!(!out.contains("unreachable"), "{out}");
}

#[test]
fn a_failure_in_a_conversion_ends_the_test() {
    let (ok, out) = run(
        "fails",
        "module m;
use std::bits::unsigned;
fn small(x: unsigned<4>) -> unsigned<4> { assert!(x < 5, \"too big {}\", x); return x; }
entity E { a: unsigned<4> in, y: unsigned<4> out }
impl E { y = a; }
#[test] entity T {}
impl T {
    let a: unsigned<4> = 0; let y: unsigned<4>;
    let e: E = { .a = small(a), .y = y };
    process { await 1ns; a = 3; await 1ns; print!(\"got {}\", y); a = 6; await 1ns; print!(\"unreachable\"); }
}
",
    );
    assert!(!ok, "{out}");
    assert!(out.contains("got 3") && out.contains("too big 6"), "{out}");
    assert!(!out.contains("unreachable"), "{out}");
}
