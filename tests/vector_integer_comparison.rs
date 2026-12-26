//! A vector compared with an `integer` compares the numbers, as numeric_std
//! does: the integer is not cut to the vector's bits first, so 200 in an
//! `unsigned<8>` is less than 300 and is not 456. The mirror pair
//! `numeric_compare_large_integer` holds this against NVC; here are the
//! places that pair cannot write in VHDL, and the cost: a vector whose every
//! number an `integer` has is one kernel comparison, not a call into std.

#![cfg(feature = "llvm")]

use std::process::Command;

fn sioxc(name: &str, source: &str, args: &[&str]) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_vecint_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(args)
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text, dir)
}

const PLACES: &str = r#"module m;
use std::bits::{unsigned, signed};

fn less(a: unsigned, n: integer) -> Bool { return a < n; }
fn above(a: signed, n: integer) -> Bool { return n > a; }
fn next_is(a: signed, n: integer) -> Bool { let k: integer = n + 1; return a + 1 == k; }
struct Pair { pub v: unsigned<8>, pub n: integer }
impl Pair { pub fn over() -> Bool { return v > n; } }

#[test] entity Places {}
impl Places {
    process {
        let a: unsigned<8> = 200; let b: signed<8> = -56; let k: integer = 456;
        print!("parameter {} {} {}", less(a, k), less(a, 100), less(a, 201));
        print!("signed parameter {} {} {}", above(b, 200), above(b, -57), above(b, -56));
        print!("computed {} {}", next_is(b, -56), next_is(b, 200));
        let p: Pair = Pair { .v = 200, .n = 456 };
        print!("field {}", p.over());
        let wide: unsigned<70> = 7;
        print!("long parameter {} {}", less(wide, 8), less(wide, -1));
        let row: [unsigned<4>; 3] = [1, 2, 3]; k = 18;
        print!("element {} {}", row[1] == k, row[1] < k);
        let x: unsigned<8> = 100; let turns: integer = 0;
        while x < k * 10 and turns < 10 { x = x + 50; turns = turns + 1; }
        print!("loop {} {}", x, turns);
        k = -1;
        print!("negative {} {} {}", a < k, a == k, a > k);
        let r: integer<0..500> = 300;
        print!("ranged {} {} {}", a < r, a == r, a > r);
        let big: unsigned<81> = 18446744073709551617; let low: signed<81> = -2;
        print!("long constant {} {} {}", big == 18446744073709551617, big < 18446744073709551618, low == -2);
    }
}
"#;

#[test]
fn the_numbers_are_compared_wherever_the_comparison_stands() {
    let (ok, text, dir) = sioxc("places", PLACES, &["--test", "-o", "m.bin"]);
    assert!(ok, "{text}");
    let run = Command::new(dir.join("m.bin")).output().unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).to_string() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}");
    for line in [
        "parameter true false true",
        "signed parameter true false false",
        "computed true false",
        "field false",
        "long parameter true false",
        "element false true",
        "loop 200 2",
        "negative false false true",
        "ranged true false false",
        "long constant true true true",
    ] {
        assert!(text.contains(line), "`{line}` in:\n{text}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_short_vector_is_one_kernel_comparison() {
    let source = "module m;\nuse std::bits::{unsigned, signed};\n#[test] entity T {}\nimpl T {\n    \
                  process {\n        let a: unsigned<8> = 200; let s: signed<8> = -3; let n: integer = 300;\n        \
                  await 1ns;\n        if a < n { print!(\"less\"); }\n        if n >= s { print!(\"more\"); }\n    }\n}\n";
    let (ok, text, dir) = sioxc("lean", source, &["--test", "--emit", "ir"]);
    assert!(ok, "{text}");
    // No operator or conversion of std is expanded for it: the vector is read
    // as its number, compared, and the result is false for a metavalue.
    assert!(!text.contains("std::bits::"), "{text}");
    assert!(
        text.contains("WordToNumber { width: 8, signed: true }"),
        "{text}"
    );
    assert!(text.contains("operation: SignedLt"), "{text}");
    assert!(text.contains("operation: SignedGe"), "{text}");
    let values = text
        .lines()
        .filter(|line| line.starts_with("value "))
        .count();
    assert!(values < 40, "{values} values:\n{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_constant_longer_than_an_integer_is_compared_in_the_bits_of_the_vector() {
    let source = "module m;\nuse std::bits::{unsigned, signed};\n#[test] entity T {}\nimpl T {\n    \
                  process {\n        let big: unsigned<81> = 18446744073709551617; let low: signed<81> = -2;\n        \
                  await 1ns;\n        if big == 18446744073709551617 { print!(\"same\"); }\n        \
                  if low == -2 { print!(\"low\"); }\n    }\n}\n";
    let (ok, text, dir) = sioxc("constant", source, &["--test", "--emit", "ir"]);
    assert!(ok, "{text}");
    // A literal is no `integer` read at run time, however long it is: neither
    // side is widened for it.
    assert!(!text.contains("WordToNumber"), "{text}");
    let values = text
        .lines()
        .filter(|line| line.starts_with("value "))
        .count();
    assert!(values < 40, "{values} values:\n{text}");
    let _ = std::fs::remove_dir_all(dir);
}
