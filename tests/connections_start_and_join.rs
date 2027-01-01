//! What a connection of a test makes of the values its signals start with,
//! and of a signal that several connections write.

use std::process::Command;

/// What the tests of `source` print.
fn printed(name: &str, source: &str, options: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("siox_start_and_join_{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (file, binary) = (dir.join("m.siox"), dir.join("m.out"));
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .args(options)
        .arg("-o")
        .arg(&binary)
        .arg(&file)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{name}: {errors}");
    let ran = Command::new(binary).output().unwrap();
    assert!(ran.status.success(), "{name}: {ran:?}");
    let text = String::from_utf8_lossy(&ran.stdout);
    let lines = text.lines().filter(|line| line.starts_with('>'));
    lines.map(|line| format!("{line}\n")).collect()
}

/// A declaration gives a signal the value it starts with. That reaches the
/// instances, and is no event there, nor an edge, in the first test of a file
/// as in the second, and the value before is the same one.
#[test]
fn the_value_a_signal_starts_with_is_no_event() {
    let source = r#"module m;
use std::logic::*;
entity Count { a: integer in, clk: Logic in, old: integer out, events: integer out, rises: integer out }
impl Count {
    let e: integer = 0; let r: integer = 0;
    process { if a::event { e = e + 1; } }
    process { if clk.rising() { r = r + 1; } }
    old = a::old; events = e; rises = r;
}
#[test] entity First {}
impl First {
    let x: [integer; 4] = [7, 8, 9, 10]; let c: [Logic; 4] = ['1', '0', '1', '0'];
    let old: [integer; 4]; let events: [integer; 4]; let rises: [integer; 4];
    for i in 0..3 {
        let d: Count = { .a = x[i], .clk = c[i], .old = old[i], .events = events[i], .rises = rises[i] };
    }
    process {
        await 1ns; print!("> {:?} {:?} {:?}", old, events, rises);
        x[0] = 70; x[3] = 100; c[1] = '1'; c[2] = '0';
        await 1ns; print!("> {:?} {:?} {:?}", old, events, rises);
        x = [1, 2, 3, 4]; c = ['0', '0', '1', '1'];
        await 1ns; print!("> {:?} {:?} {:?}", old, events, rises);
    }
}
#[test] entity Second {}
impl Second {
    let x: [integer; 4] = [70, 80, 90, 100]; let c: [Logic; 4] = ['1', '0', '1', '0'];
    let old: [integer; 4]; let events: [integer; 4]; let rises: [integer; 4];
    let d: [Count; 4];
    for i in 0..3 {
        d[i].a = x[i]; d[i].clk = c[i];
        old[i] = d[i].old; events[i] = d[i].events; rises[i] = d[i].rises;
    }
    process {
        await 1ns; print!("> {:?} {:?} {:?}", old, events, rises);
        x[1] = 8; c[3] = '1';
        await 1ns; print!("> {:?} {:?} {:?}", old, events, rises);
    }
}
"#;
    let expected = "\
> [7, 8, 9, 10] [0, 0, 0, 0] [0, 0, 0, 0]
> [7, 8, 9, 10] [1, 0, 0, 1] [0, 1, 0, 0]
> [70, 8, 9, 100] [2, 1, 1, 2] [0, 1, 1, 1]
> [70, 80, 90, 100] [0, 0, 0, 0] [0, 0, 0, 0]
> [70, 80, 90, 100] [0, 1, 0, 0] [0, 0, 0, 1]
";
    for (name, options) in [("start", &[][..]), ("start_debug", &["-g"][..])] {
        assert_eq!(printed(name, source, options), expected, "{name}");
    }
}

/// Connections that one array wakes run as one, and with others write one
/// port or one bus. It is committed once, after the last of them: no element
/// stays behind, one change of them all is one event, and the value before is
/// the whole one.
#[test]
fn what_several_connections_write_is_committed_once() {
    let source = r#"module m;
use std::logic::*;
entity Seen { d: [Logic; 8] in, old: [Logic; 8] out, q: [Logic; 8] out, n: integer out }
impl Seen {
    let c: integer = 0;
    process { if d::event { c = c + 1; } }
    old = d::old; q = d; n = c;
}
entity Drive { a: Logic in, on: Logic in, y: Logic out }
impl Drive { y = if on == '1' { a } else { 'Z' }; }
#[test] entity T {}
impl T {
    let a: [Logic; 4] = ['0', '1', '0', '1']; let b: [Logic; 4] = ['1', '1', '0', '0'];
    let on: [Logic; 3] = ['1', '0', '0'];
    let old: [Logic; 8]; let q: [Logic; 8]; let n: integer; let bus: Logic;
    let s: Seen = {};
    for i in 0..3 { s.d[i] = a[i]; s.d[7 - i] = b[i]; }
    old = s.old; q = s.q; n = s.n;
    for i in 0..2 { let u: Drive = { .a = a[i], .on = on[i], .y = bus }; }
    process {
        await 1ns; print!("> {:?} {:?} {} {:?}", old, q, n, bus);
        a = ['1', '0', '1', '0'];
        await 1ns; print!("> {:?} {:?} {} {:?}", old, q, n, bus);
        b = ['0', '0', '1', '1'];
        await 1ns; print!("> {:?} {:?} {} {:?}", old, q, n, bus);
        a[0] = '0'; b[3] = '0';
        await 1ns; print!("> {:?} {:?} {} {:?}", old, q, n, bus);
        a[1] = '1'; on[1] = '1';
        await 1ns; print!("> {:?} {:?} {} {:?}", old, q, n, bus);
        on = ['0', '0', '0'];
        await 1ns; print!("> {:?} {:?} {} {:?}", old, q, n, bus);
    }
}
"#;
    let expected = "\
> 01010011 01010011 0 '0'
> 01010011 10100011 1 '1'
> 10100011 10101100 2 '1'
> 10101100 00100100 3 '0'
> 00100100 01100100 4 'X'
> 00100100 01100100 4 'Z'
";
    for (name, options) in [("join", &[][..]), ("join_debug", &["-g"][..])] {
        assert_eq!(printed(name, source, options), expected, "{name}");
    }
}
