//! The reduction: a testbench's
//! control flow, simplified by what its source fixes before it runs.
//!
//! The simulation runs a process as the code it is, as GHDL and NVC do, and
//! leaves loops to LLVM. What the source decides goes: a local is read as
//! the value last written to it, decided branches become jumps, and an index
//! whose range is known to fit is not checked again at each read: a loop's
//! variable lies in its range, a ranged local in its own, and a check that
//! passed holds until its index changes.
//!
//! What a testbench prints, fails on and waits for stays the same; a
//! debugger build keeps the testbench as written.

use std::process::Command;

fn sioxc(arguments: &[&str], name: &str, source: &str) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!("siox_reduction_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(arguments)
        .arg(&file)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    (text, output.status.success())
}

/// The index checks the LLVM IR of `source`'s test executable makes in
/// process `process`.
#[cfg(feature = "llvm")]
fn index_checks(name: &str, source: &str, process: u32, debug: bool) -> usize {
    let mut arguments = vec!["--test", "--emit", "llvm-ir"];
    if debug {
        arguments.push("--debug");
    }
    let (text, built) = sioxc(&arguments, name, source);
    assert!(built, "{text}");
    let body = text
        .split(&format!("define internal i8 @sx.process.{process}("))
        .nth(1)
        .and_then(|body| body.split("\n}\n").next())
        .expect("the process");
    body.lines()
        .filter(|line| line.contains("store") && line.contains("@index_error"))
        .count()
}

/// Compile `source` as a test, run it, and return what both printed.
fn run(name: &str, source: &str) -> String {
    let binary = std::env::temp_dir()
        .join(format!("siox_reduction_{}", std::process::id()))
        .join(name);
    let (mut text, built) = sioxc(&["--test", "-o", binary.to_str().unwrap()], name, source);
    if built {
        let ran = Command::new(&binary).output().unwrap();
        text += &String::from_utf8_lossy(&ran.stdout);
        text += &String::from_utf8_lossy(&ran.stderr);
    }
    text
}

fn have_clang() -> bool {
    let found = Command::new("clang").arg("--version").output().is_ok();
    if !found {
        eprintln!("skipping: clang not found");
    }
    found
}

/// Bit methods of a value only the run knows.
const BITS: &str = r#"module bits;
#[test]
entity T {}
impl T {
    let x: unsigned<8>;
    drive: process {
        x = 0b1011_0110;
        await 2ns;
        x = 0b0001_1000;
        await 10ns;
    }
    check: process {
        await 1ns;
        print!("ones={} lz={} tz={}", x.count_ones(), x.leading_zeros(), x.trailing_zeros());
        await 2ns;
        print!("ones={} lz={} tz={}", x.count_ones(), x.leading_zeros(), x.trailing_zeros());
    }
}
"#;

#[test]
fn bit_methods_give_the_same_counts() {
    if !have_clang() {
        return;
    }
    let text = run("bits", BITS);
    assert!(text.contains("ones=5 lz=0 tz=1"), "{text}");
    assert!(text.contains("ones=2 lz=3 tz=3"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// Loops, nested, reversed, of one step, around an `await`, and through
/// functions; what they compute stays the same.
const LOOPS: &str = r#"module loops;

fn first_set(x: unsigned) -> integer {
    for i in 0..x::length - 1 {
        if x[i] == '1' { return i; }
    }
    return -1;
}

fn tri(n: integer) -> integer {
    let s: integer = 0;
    for i in 0..n {
        for j in i..n {
            s = s + j - i;
        }
    }
    return s;
}

#[test]
entity T {}
impl T {
    let x: unsigned<8>;
    drive: process {
        x = 0b0010_1000;
        await 5ns;
        x = 0b0000_0000;
        await 10ns;
    }
    check: process {
        await 1ns;
        let top: unsigned<8> = 0b1000_0000;
        print!("fs={} {}", first_set(x), first_set(top));
        print!("tri={} {}", tri(4), tri(0));
        let d: integer = 0;
        for k in 5..-2 { d = d * 3 + k; }
        print!("d={}", d);
        let one: integer = 0;
        for k in 3..3 { one = one + k; }
        print!("one={}", one);
        let m: integer = 2;
        match m * 2 {
            0 => print!("zero"),
            1..3 => print!("small"),
            4 | 5 => print!("four or five"),
            _ => print!("other"),
        }
        let w: integer = 0;
        for t in 0..2 {
            w = w + t;
            await 1ns;
            w = w + 10;
        }
        print!("w={}", w);
        let acc: integer = 0;
        for t in 0..3 {
            if x[t + 2] == '1' { acc = acc + t; } else { acc = acc - 1; }
        }
        print!("acc={}", acc);
        await 10ns;
        print!("fs0={}", first_set(x));
    }
}
"#;

#[test]
fn reduced_loops_compute_what_they_did() {
    if !have_clang() {
        return;
    }
    let text = run("loops", LOOPS);
    for expected in [
        "fs=3 7",
        "tri=20 0",
        "d=14764",
        "one=3",
        "four or five",
        "w=33",
        "acc=2",
        "fs0=-1",
        "1 passed",
    ] {
        assert!(text.contains(expected), "no `{expected}` in\n{text}");
    }
}

/// A local holds what was written to it then, whatever changes after.
const STALE: &str = r#"module stale;
#[test]
entity T {}
impl T {
    let x: unsigned<8> = 0b0000_0011;
    let y: unsigned<8>;
    // A second process that wrote `x` would be a second driver of it.
    watch: process {
        await x::event;
    }
    stale: process {
        await 1ns;
        let a: unsigned<8> = x;
        x = 0b1111_0000;
        // `x` is a signal, two processes use it: as in VHDL the write is
        // seen a delta cycle later.
        await 0fs;
        print!("a={} x={}", a, x);
        let b: unsigned<8> = y;
        await 1ns;
        print!("b={} y={}", b, y);
    }
    feed: process {
        await 1500ps;
        y = 0b0101_0101;
    }
}
"#;

#[test]
fn a_local_is_not_read_past_a_write_or_an_await() {
    if !have_clang() {
        return;
    }
    let text = run("stale", STALE);
    assert!(text.contains("a=3 x=240"), "{text}");
    assert!(text.contains("b=UUUUUUUU y=85"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// A string's type does not hold its length: `String` is an array of
/// length 0 to it. Read as 0, `from::length` in std's `replace` decided that
/// every place matched and that `at` never moved, and the loop grew its
/// result until memory ran out. The loop here stops on its own count.
const LENGTHS: &str = r#"module lengths;
fn length_of(s: String) -> integer {
    return s::length;
}
fn counted(s: String) -> integer {
    let n: integer = 0;
    for k in 0..63 {
        if k < s::length {
            n = n + 1;
        }
    }
    return n;
}
#[test]
entity T {}
impl T {
    check: process {
        print!("length={} counted={}", length_of("abcd"), counted("abcde"));
    }
}
"#;

#[test]
fn a_string_is_as_long_as_it_is() {
    if !have_clang() {
        return;
    }
    let text = run("lengths", LENGTHS);
    assert!(text.contains("length=4 counted=5"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// A struct or vector local is read from its place: built in an operand's
/// place, `Pair { .. }` or the bit string `"1011"` could not be emitted, and
/// the process failed as incomplete. A call with an effect runs in each
/// pass of a loop: one built once and shared made `calls` 0.
const PLACES: &str = r#"module places;
extern "C" { fn putchar(value: integer) -> integer; }
#[derive(Eq, Ord)]
pub struct Pair { pub a: unsigned<8>, pub b: unsigned<8> }
#[derive(Eq, Ord)]
pub struct Wrapped(Pair);
fn sum(p: Pair) -> unsigned<8> {
    return p.a + p.b;
}
fn bump(x: unsigned<8>) {
    x = x + 1;
}
fn ones(v: unsigned<4>) -> unsigned<8> {
    let n: unsigned<8> = 0;
    for i in 0..3 {
        match v[i] {
            '1' => { n = n + 1; }
            _ => {}
        }
    }
    bump(n);
    return n;
}
#[inline(always)]
fn echo(value: integer) -> integer {
    return putchar(value) - value;
}
#[test]
entity T {}
impl T {
    check: process {
        let w1: Wrapped = Wrapped(Pair { .a = 1, .b = 2 });
        let w2: Wrapped = Wrapped(Pair { .a = 1, .b = 3 });
        print!("sum={} less={} ones={}", sum(Pair(w1)), w1 < w2, ones("1011"));
        let calls: integer = 0;
        for k in 0..2 {
            calls = calls + 1 + echo(65 + k);
        }
        print!(" calls={}", calls);
    }
}
"#;

#[test]
fn places_and_effects_stay_where_they_are() {
    if !have_clang() {
        return;
    }
    let text = run("places", PLACES);
    // `bump` writes its parameter: three ones, and one more.
    assert!(text.contains("sum=3 less=true ones=4"), "{text}");
    assert!(text.contains("calls=3"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

/// An index the reduction computes still fails where it is written.
const FAILS: &str = r#"module fails;
#[test]
entity T {}
impl T {
    let x: unsigned<8>;
    check: process {
        await 1ns;
        let k: integer = 4;
        k = k * 2;
        print!("before");
        let e: Logic = x[k];
        print!("after {}", e);
    }
}
"#;

#[test]
fn a_constant_index_out_of_range_still_fails() {
    if !have_clang() {
        return;
    }
    let text = run("fails", FAILS);
    assert!(text.contains("before"), "{text}");
    assert!(!text.contains("after"), "{text}");
    assert!(
        text.contains("index 8 is outside declared range 7..0"),
        "{text}"
    );
}

/// Where an index's range is known, its reads need no check: a loop's
/// variable lies in the loop's range, a branch bounds what it compares, and
/// a check that passed holds until what it checked may change.
fn ranges(n: u32) -> String {
    format!(
        r#"module ranges;
#[test]
entity T {{}}
impl T {{
    let x: unsigned<8>;
    let y: unsigned<8>;
    let n: integer;
    drive: process {{
        x = 0b1011_0110;
        y = 0b0110_0011;
        n = {n};
        await 100ns;
    }}
    check: process {{
        await 1ns;
        let s: integer = 0;
        for i in 0..7 {{
            if x[i] == '1' {{ s = s + i; }}
            await 1ns;
        }}
        print!("s={{}}", s);
        let k: integer = 0;
        let c: integer = 0;
        while k < 8 {{
            if y[k] == '1' {{ c = c + 1; }}
            k = k + 1;
            await 1ns;
        }}
        print!("c={{}}", c);
        let j: integer = n;
        let a: Logic = x[j];
        let b: Logic = y[j];
        print!("a={{}} b={{}}", a, b);
        let r: integer<0..7> = n + 2;
        print!("r={{}} {{}}", x[r], y[r]);
    }}
}}
"#
    )
}

#[cfg(feature = "llvm")]
#[test]
fn an_index_whose_range_is_known_is_not_checked() {
    // Left: `x[j]`, since nothing before it bounds `n`; `y[j]` then needs
    // none. `r` holds a value of `0..7` once written, or its write stopped
    // the process. Process 0 gives `x` and `y` their start value, and 2 is
    // `check`.
    assert_eq!(index_checks("ranges_ll", &ranges(3), 2, false), 1);
}

#[cfg(feature = "llvm")]
#[test]
fn a_debug_build_keeps_every_check() {
    assert_eq!(index_checks("ranges_debug_ll", &ranges(3), 2, true), 6);
}

#[test]
fn known_ranges_read_what_they_did() {
    if !have_clang() {
        return;
    }
    let text = run("ranges", &ranges(3));
    for expected in ["s=19", "c=4", "a='0' b='0'", "r='1' '1'", "1 passed"] {
        assert!(text.contains(expected), "no `{expected}` in\n{text}");
    }
    // A ranged local written out of its range stops the process at the
    // write, before any read of it.
    let text = run("ranges_out", &ranges(6));
    assert!(
        text.contains("`r` left its range 0..7 (it was 8)"),
        "{text}"
    );
    assert!(!text.contains("r='"), "{text}");
}
