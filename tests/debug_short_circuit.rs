//! A program built with `-g` evaluates what one built without it does: an
//! operand of `and`/`or`, or an argument, that can fail (`7 / z`, `a[i]`) runs
//! only where it is selected. A debug build made each call a native one, whose
//! arguments were all evaluated before its body chose between them.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Build and run `source` with and without `-g`: both print `expected` and
/// pass, and record one waveform.
fn same(name: &str, source: &str, expected: &[&str]) {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "siox_debug_short_circuit_{}_{name}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    std::fs::write(&file, source).unwrap();
    let run = |flags: &[&str]| {
        let binary = dir.join(format!("test{}", flags.concat()));
        let wave = dir.join(format!("wave{}.vcd", flags.concat()));
        let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(flags)
            .args(["--test", "-o"])
            .arg(&binary)
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{name} {flags:?} did not build:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let ran = Command::new(&binary).arg("-o").arg(&wave).output().unwrap();
        let text = String::from_utf8_lossy(&ran.stdout).to_string()
            + &String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{name} {flags:?} failed:\n{text}");
        (text, std::fs::read_to_string(&wave).unwrap())
    };
    let plain = run(&[]);
    let printed: Vec<&str> = plain.0.lines().collect();
    assert!(
        printed
            .windows(expected.len())
            .any(|lines| lines == expected),
        "{name} did not print {expected:?}:\n{}",
        plain.0
    );
    let debug = run(&["-g"]);
    assert_eq!(plain.0, debug.0, "{name} prints something else with -g");
    assert_eq!(plain.1, debug.1, "{name} records other waves with -g");
    std::fs::remove_dir_all(dir).unwrap();
}

/// `z` is 0 and `i` is 9, neither known when compiling.
const VALUES: &str = "
    let z: integer = 5; while z > 0 { z = z - 1; }
    let i: integer = z + 9;
    let a: [integer; 4] = [1, 2, 3, 4];";

fn process(items: &str, body: &str) -> String {
    format!(
        "module app;
use std::logic::*;
use std::bits::*;
{items}
#[test] entity T {{}}
impl T {{ process {{ {VALUES}
{body}
}} }}
"
    )
}

#[test]
fn a_right_operand_that_can_fail_runs_only_where_it_matters() {
    same(
        "operands",
        &process(
            "",
            r#"
    assert!(z == 0 or 7 / z == 1);
    print!("{}", z == 0 or a[i] == 1);
    print!("{}", z != 0 and 7 % z == 1);
    print!("{}", (z == 0 or 7 / z == 1) and (z == 0 or (i < 4 and a[i] == 1)));
    print!("{}", z != 0 and (7 / z == 1 or a[i] == 1) or i == 9);
    print!("{}", z == 0 and not (z != 0 and 7 / z == 0));
    let n: natural = 0;
    print!("{}", n == 0 or n - 1 == 5);
    print!("{}", n != 0 and natural(z - 1) == 5);
    let r: real = 1000000000000000000000.0;
    print!("{}", z == 0 or integer(r) == 5);"#,
        ),
        &[
            "true", "false", "true", "true", "true", "true", "false", "true",
        ],
    );
}

#[test]
fn conditions_and_selections_run_only_what_they_select() {
    same(
        "conditions",
        &process(
            "",
            r#"
    if z == 0 or a[i] == 1 { print!("if"); }
    if i < 4 and a[i] == 1 { print!("wrong"); } else { print!("else"); }
    let n: integer = 0;
    while n < 4 and a[n] < 9 { n = n + 1; }
    print!("up {}", n);
    let m: integer = 3;
    while not (m < 0 or a[m] == 9) { m = m - 1; }
    print!("down {}", m);
    let q: integer = if z != 0 and 7 / z == 1 { 5 } else { 6 };
    let t: integer = if z == 0 { 1 } else { 7 / z };
    let r: integer = match z { 0 => 4, _ => 7 / z };
    print!("{} {} {}", q, t, r);"#,
        ),
        &["if", "else", "up 4", "down -1", "6 1 4"],
    );
}

#[test]
fn a_right_operand_with_an_effect_runs_only_where_it_matters() {
    same(
        "effects",
        &process(
            r#"
fn loud(a: integer) -> Bool { print!("loud {}", a); return true; }
fn ends(a: integer) -> Bool { return a == 0 or ends(a - 1); }"#,
            r#"
    print!("{}", z == 0 or loud(1));
    print!("{}", z != 0 and loud(2));
    print!("{}", z == 0 and loud(3));
    print!("{}", z != 0 and 7 / z == 1 or loud(4));
    print!("{}", ends(3));"#,
        ),
        &["true", "false", "loud 3", "true", "loud 4", "true", "true"],
    );
}

/// `Logic` operators read both operands: a metavalue on either side counts.
#[test]
fn logic_operands_are_both_read() {
    same(
        "logic",
        &process(
            "",
            r#"
    let x: Logic = 'X'; let o: Logic = '1';
    print!("{} {} {} {}", x or o, o or x, x and '0', x and o);
    let v: unsigned<4> = "1X0Z"; let w: unsigned<4> = "1100";
    for k in 0..3 { print!("{} {}", v[k] and w[k], v[k] or w[k]); }
    let k: integer = 1;
    print!("{}", (z == 0 or v[i] == '1') and (v[k] or v[3]) == '1');"#,
        ),
        &[
            "'1' '1' '0' 'X'",
            "'0' 'X'",
            "'0' '0'",
            "'X' '1'",
            "'1' '1'",
            "true",
        ],
    );
}

/// A small function runs in place, so its arguments run as operands do; one
/// that returns a struct builds its fields together.
#[test]
fn arguments_of_functions_run_in_place_run_where_they_are_read() {
    same(
        "arguments",
        &process(
            r#"
struct Flags { pub a: Bool, pub b: Bool }
fn both(a: Bool, b: Bool) -> Bool { return a and b; }
fn flags(a: Bool, b: Bool, c: Bool) -> Flags { return Flags { .a = a and b, .b = c or b }; }
fn pick(a: integer, b: integer) -> integer { if a == 0 { return 0; } return b; }
fn twice(a: integer, b: integer) -> integer { if a == 0 { return b + 1; } return b * 2; }"#,
            r#"
    print!("{}", both(z != 0, 7 / z == 1));
    let f: Flags = flags(z != 0, 7 / z == 1, z == 0);
    print!("{} {}", f.a, f.b);
    print!("{}", pick(z, 7 / z));
    let s: integer = 0;
    for k in 0..3 { s = twice(s, twice(s, twice(s, a[k]))); }
    print!("{}", s);"#,
        ),
        &["false", "false true", "0", "32"],
    );
}

/// A function that is called reads its parameters in calls of its own, one
/// within another, and a structure's fields and vectors run as numbers do.
#[test]
fn nested_calls_run_only_the_arguments_they_read() {
    same(
        "nested",
        &process(
            r#"
struct Pair { pub q: integer, pub r: integer }
fn pick(a: integer, b: integer) -> integer { if a == 0 { return 0; } return b; }
fn part(a: integer, p: Pair) -> integer { if a == 0 { return p.q; } return p.r; }
fn pair(a: integer, b: integer) -> Pair {
    if a == 0 { return Pair { .q = 1, .r = 2 }; }
    return Pair { .q = b, .r = b + 1 };
}
fn code(a: integer, v: Logic) -> Logic { if a == 0 { return '0'; } return v; }
fn byte(a: integer, v: unsigned<8>) -> unsigned<8> { if a == 0 { return 7; } return v; }
#[inline(never)]
fn called(z: integer, i: integer, m: [integer; 4], v: unsigned<8>) -> integer {
    let c: Bool = z == 0 or m[i] == 7 / z;
    let d: integer = pick(z, 7 / z + pick(z + 1, m[i]));
    let e: integer = pick(z + 1, pick(z, 7 / z) + 5);
    if c and (z == 0 or v[i] == '1') { return d + e; }
    return 99;
}"#,
            r#"
    let v: unsigned<8> = "1X0Z1100";
    print!("{}", called(z, i, a, v));
    print!("{}", part(z, Pair { .q = 3, .r = 7 / z }));
    let p: Pair = pair(z, 7 / z);
    print!("{} {}", p.q, p.r);
    print!("{}", byte(z, unsigned<8>(7 / z)));
    print!("{} {}", code(z, v[i]), code(z + 1, v[z + 4]));"#,
        ),
        &["5", "3", "1 2", "7", "'0' 'Z'"],
    );
}

/// An argument read in two places is built once, not once more in each at
/// every level: ten of these divided a thousand times.
#[test]
fn an_argument_read_in_two_places_is_built_once() {
    let mut nested = "60 / (z + 1)".to_string();
    for level in 0..10 {
        nested = format!("step(i + {level}, {nested})");
    }
    let source = process(
        "fn step(a: integer, b: integer) -> integer {
    if a > 100 { return b + 1; }
    if a > 5 { return b * 2; }
    return 0;
}",
        &format!("print!(\"{{}}\", {nested});"),
    );
    same("levels", &source, &["61440"]);
    let file = std::env::temp_dir().join(format!("siox_debug_levels_{}.siox", std::process::id()));
    std::fs::write(&file, &source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["-g", "--test", "--emit", "llvm-ir"])
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(built.status.success());
    let divisions = String::from_utf8_lossy(&built.stdout)
        .matches(" sdiv ")
        .count();
    assert!((1..8).contains(&divisions), "{divisions} divisions");
}

#[test]
fn hardware_runs_only_the_operands_that_matter() {
    same(
        "hardware",
        r#"module app;
entity Div { n: integer<0..15> in, d: integer<0..15> in, i: integer<0..15> in,
    hit: Bit out, y: Bit out, w: Bit out }
impl Div {
    let mem: [integer<0..15>; 4] = [1, 2, 3, 4];
    hit = if d != 0 and n / d == 2 { '1' } else { '0' };
    process { if i > 3 or mem[i] == 2 { y = '1'; } else { y = '0'; } }
    w = if d == 0 or not (n % d == 0) { '1' } else { '0' };
}
#[test] entity T {}
impl T {
    let n: integer<0..15> = 6; let d: integer<0..15> = 0; let i: integer<0..15> = 7;
    let hit: Bit; let y: Bit; let w: Bit;
    let u: Div = { .n = n, .d = d, .i = i, .hit = hit, .y = y, .w = w };
    process {
        await 1ns; print!("{} {} {}", hit, y, w);
        d = 3; i = 1; await 1ns; print!("{} {} {}", hit, y, w);
        d = 4; i = 2; await 1ns; print!("{} {} {}", hit, y, w);
        d = 0; i = 15; await 1ns; print!("{} {} {}", hit, y, w);
    }
}
"#,
        &["'0' '1' '1'", "'1' '1' '0'", "'0' '0' '1'", "'0' '1' '1'"],
    );
}
