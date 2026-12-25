//! A number stored in an `unsigned` or a `signed` must be one it has, unless a
//! conversion is written, which keeps the low bits. `integer(v)` and
//! `natural(v)` give the number the vector holds, or stop the test.
#![cfg(feature = "llvm")]

use std::process::{Command, Output};

const STORED: &str = "a number does not fit the vector it is stored in";
const INTEGER: &str = "an `integer` result does not fit in 64 bits";
const NATURAL: &str = "a `natural` result is outside 0 to 2^64 - 1";

struct Case {
    dir: std::path::PathBuf,
    built: Output,
}

/// `big` is 300 and `less` -5, neither known when compiling.
fn build(name: &str, items: &str, statements: &str, flags: &[&str]) -> Case {
    let dir = std::env::temp_dir().join(format!(
        "siox_strict_{}_{name}{}",
        std::process::id(),
        flags.concat()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    std::fs::write(
        &file,
        format!(
            "module app;\nuse std::bits::*;\n{items}\n#[test] entity T {{}}\nimpl T {{ process {{\n\
             let z: integer = 5; while z > 0 {{ z = z - 1; }}\n\
             let big: integer = z + 300; let less: integer = z - 5;\n{statements}\n}} }}\n"
        ),
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(flags)
        .args(["--test", "-o"])
        .arg(dir.join("app"))
        .arg(&file)
        .output()
        .unwrap();
    Case { dir, built }
}

/// Whether the test passes, and what it prints. `None` without a linker.
fn run(name: &str, items: &str, statements: &str, flags: &[&str]) -> Option<(bool, String)> {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return None;
    }
    let Case { dir, built } = build(name, items, statements, flags);
    assert!(
        built.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(dir.join("app"))
        .arg("-o")
        .arg(dir.join("wave.vcd"))
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let text =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    Some((ran.status.success(), text))
}

fn stops(name: &str, items: &str, statements: &str, message: &str) {
    for flags in [&[][..], &["-g"]] {
        let after = format!("{statements} print!(\"AF{{}}\", \"TER\");");
        let Some((passed, text)) = run(name, items, &after, flags) else {
            return;
        };
        assert!(!passed, "{name} {flags:?} passed: {text}");
        assert!(text.contains(message), "{name} {flags:?}: {text}");
        assert!(!text.contains("AFTER"), "{name} {flags:?}: {text}");
    }
}

fn prints(name: &str, items: &str, statements: &str, expected: &str) {
    for flags in [&[][..], &["-g"]] {
        let Some((passed, text)) = run(name, items, statements, flags) else {
            return;
        };
        assert!(passed, "{name} {flags:?}: {text}");
        assert!(
            text.contains(&format!("\n{expected}\n")),
            "{name} {flags:?}: {text}"
        );
    }
}

#[test]
fn a_stored_number_must_fit() {
    let items = "struct S { pub v: unsigned<8> }\n\
                 fn take(v: unsigned<8>) -> integer { return integer(v); }\n\
                 fn give(n: integer) -> unsigned<8> { return n; }";
    for (name, statements) in [
        ("let", "let u: unsigned<8> = big;"),
        ("assign", "let u: unsigned<8> = 0; u = big;"),
        ("negative", "let u: unsigned<8> = less;"),
        ("wide_negative", "let u: unsigned<100> = less;"),
        ("signed", "let s: signed<8> = big;"),
        (
            "branch",
            "let u: unsigned<8> = if big > 0 { big } else { 1 };",
        ),
        ("element", "let a: [unsigned<8>; 2] = [1, big];"),
        ("tuple", "let t: (Bool, unsigned<8>) = (true, big);"),
        ("field", "let s: S = S { .v = big };"),
        ("argument", "print!(\"{}\", take(big));"),
        ("result", "print!(\"{}\", give(big));"),
    ] {
        stops(name, items, statements, STORED);
    }
}

#[test]
fn what_fits_and_what_is_converted_is_stored() {
    prints(
        "stored",
        "",
        "let u: unsigned<8> = big - 45; let s: signed<8> = less; let w: signed<70> = less;\n\
         let pattern: signed<8> = 0xFF; let least: signed<8> = -128;\n\
         let cut: unsigned<8> = unsigned<8>(big); let low: unsigned<8> = unsigned<8>(less);\n\
         let sign: signed<70> = signed<70>(less);\n\
         print!(\"{} {} {} {} {} {} {} {}\", u, s, w, pattern, least, cut, low, sign == w);",
        "255 -5 -5 -1 -128 44 251 true",
    );
    // An unselected branch stores nothing.
    prints(
        "unselected",
        "",
        "let u: unsigned<8> = if big < 0 { big } else { 7 }; print!(\"{}\", u);",
        "7",
    );
}

/// `unsigned` arithmetic with an `integer` wraps, also with a negative one.
#[test]
fn arithmetic_with_an_integer_keeps_wrapping() {
    prints(
        "mixed",
        "",
        "let u: unsigned<8> = 10; let s: signed<8> = 3;\n\
         print!(\"{} {} {}\", u + less, u + big, s + less);",
        "5 54 -2",
    );
}

#[test]
fn a_vector_reads_as_the_number_it_holds() {
    prints(
        "numbers",
        "fn unsized(x: signed) -> integer { return integer(x); }",
        "let s: signed<8> = -5; let w: signed<70> = -5; let u: unsigned<70> = 5;\n\
         let top: unsigned<64> = 0xffff_ffff_ffff_ffff;\n\
         print!(\"{} {} {} {} {} {}\", integer(s), unsized(s), integer(w), integer(u), natural(top), real(s));",
        "-5 -5 -5 5 18446744073709551615 -5",
    );
    let top = "let u: unsigned<64> = 0xffff_ffff_ffff_ffff;";
    let wide = "let u: unsigned<70> = 5; u[69] = '1';";
    let far = "let s: signed<70> = -5; s[68] = '0';";
    let negative = "let s: signed<8> = -5;";
    for (name, declared, read, message) in [
        ("top", top, "integer(u)", INTEGER),
        ("wide", wide, "integer(u)", INTEGER),
        ("far", far, "integer(s)", INTEGER),
        ("wide_natural", wide, "natural(u)", NATURAL),
        ("negative_natural", negative, "natural(s)", NATURAL),
    ] {
        stops(
            name,
            "",
            &format!("{declared} print!(\"{{}}\", {read});"),
            message,
        );
    }
}

#[test]
fn hardware_reads_and_stores_the_same() {
    prints(
        "hardware",
        "use std::logic::*;\n\
         entity E { clk: Logic in, d: signed<8> in, n: integer in, sum: signed<16> out, v: integer out, w: unsigned<4> out }\n\
         impl E { let a: signed<16> = 0; if clk.rising() { a = a + signed<16>(integer(d)); } sum = a; v = integer(d); w = n; }\n\
         #[test] entity Bench {}\n\
         impl Bench { let clk: Logic = '0'; let d: signed<8> = -3; let n: integer = 9;\n\
         let sum: signed<16>; let v: integer; let w: unsigned<4>;\n\
         let e: E = { .clk = clk, .d = d, .n = n, .sum = sum, .v = v, .w = w };\n\
         process { await 1ns; clk = '1'; await 1ns; print!(\"{} {} {}\", sum, v, w); } }",
        "",
        "-3 -3 9",
    );
}

#[test]
fn a_literal_that_cannot_fit_is_an_error() {
    for (statement, message) in [
        (
            "let s: signed<8> = 200;",
            "`200` does not fit in signed<8>, which holds -128 to 127",
        ),
        (
            "let s: signed<8> = 127 + 1;",
            "`128` does not fit in signed<8>, which holds -128 to 127",
        ),
        (
            "let u: unsigned<8> = -1;",
            "`-1` does not fit in unsigned<8>, which holds 0 to 255",
        ),
        (
            "let u: unsigned<4> = 16;",
            "`16` does not fit in unsigned<4>, which holds 0 to 15",
        ),
        (
            "let s: signed<4> = 0xFF;",
            "`255` does not fit in a 4-bit vector",
        ),
    ] {
        let case = build("literal", "", statement, &[]);
        let text = String::from_utf8_lossy(&case.built.stderr).to_string();
        assert!(!case.built.status.success(), "{statement} was accepted");
        assert!(text.contains(message), "{statement}: {text}");
        std::fs::remove_dir_all(case.dir).unwrap();
    }
}

#[test]
fn a_radix_literal_is_a_number_as_a_real() {
    prints(
        "real",
        "const K: real = 0x10;",
        "let r: real = 0x1_0; let h: real = 0b11 + 0.5; print!(\"{} {} {}\", r, h, K);",
        "16 3.5 16",
    );
}

/// The one draw whose bounds only a `natural` has.
#[test]
fn a_draw_over_every_natural_is_a_whole_word() {
    prints(
        "draw",
        "use std::rand::*;",
        "seed(9); let a: unsigned<64> = unsigned<64>(rand());\n\
         seed(9); let b: unsigned<64> = unsigned<64>(randint(0, 18446744073709551615));\n\
         print!(\"{}\", a == b);",
        "true",
    );
}
