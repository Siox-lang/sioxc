//! An `integer` is a mathematical number, as VHDL's: `+ - *`, a negation and
//! the least one divided by -1 stop the test where the result leaves 64 bits.
//! `unsigned` and `signed` wrap, as numeric_std's do.
#![cfg(feature = "llvm")]

use std::process::Command;

const MOST: &str = "const MOST: integer = 0x7fff_ffff_ffff_ffff;";

/// What `source` prints when its tests run, and whether they pass.
fn run(name: &str, source: &str, flags: &[&str]) -> Option<(bool, String)> {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return None;
    }
    let dir = std::env::temp_dir().join(format!(
        "siox_integer_overflow_{}_{name}{}",
        std::process::id(),
        flags.concat()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    std::fs::write(&file, source).unwrap();
    let binary = dir.join("app");
    let built = compile(&file, &binary, flags);
    assert!(
        built.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&binary)
        .arg("-o")
        .arg(dir.join("wave.vcd"))
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    std::fs::remove_dir_all(dir).unwrap();
    Some((ran.status.success(), text))
}

fn compile(
    file: &std::path::Path,
    binary: &std::path::Path,
    flags: &[&str],
) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(flags)
        .args(["--test", "-o"])
        .arg(binary)
        .arg(file)
        .output()
        .unwrap()
}

/// The statements stop the test, at the line they are written on.
fn stops(name: &str, statements: &str) {
    let source = format!(
        "module app;\n{MOST}\n#[test] entity T {{}}\nimpl T {{ process {{\n{statements}\nprint!(\"AFTER\");\n}} }}\n"
    );
    for flags in [&[][..], &["-g"]] {
        let Some((passed, text)) = run(name, &source, flags) else {
            return;
        };
        assert!(!passed, "{name} {flags:?}: {text}");
        assert!(
            text.contains("an `integer` result does not fit in 64 bits"),
            "{name} {flags:?}: {text}"
        );
        assert!(text.contains("app.siox:6:"), "{name} {flags:?}: {text}");
        assert!(!text.contains("AFTER"), "{name} {flags:?}: {text}");
    }
}

/// The items and statements run to their end and print `expected`.
fn prints(name: &str, items: &str, statements: &str, expected: &str) {
    let source = format!(
        "module app;\nuse std::bits::*;\nuse std::fixed::*;\n{MOST}\n{items}\n#[test] entity T {{}}\nimpl T {{ process {{\n{statements}\n}} }}\n"
    );
    for flags in [&[][..], &["-g"]] {
        let Some((passed, text)) = run(name, &source, flags) else {
            return;
        };
        assert!(passed, "{name} {flags:?}: {text}");
        assert!(text.contains(expected), "{name} {flags:?}: {text}");
    }
}

#[test]
fn a_result_outside_64_bits_stops_the_test() {
    for (name, declared, failing) in [
        ("add", "let a: integer = MOST;", "a = a + 1;"),
        ("sub", "let a: integer = -MOST;", "a = a - 2;"),
        ("mul", "let a: integer = MOST;", "a = a * 2;"),
        ("neg", "let a: integer = -MOST - 1;", "a = -a;"),
        (
            "div",
            "let a: integer = -MOST - 1; let by: integer = -1;",
            "a = a / by;",
        ),
        ("div_literal", "let a: integer = -MOST - 1;", "a = a / -1;"),
        // Back in range after the overflow is too late, as in VHDL.
        ("between", "let a: integer = MOST;", "a = a + 1 - 1;"),
        ("literals", "let a: integer = 0;", "a = MOST + 1;"),
    ] {
        stops(name, &format!("{declared}\n{failing}"));
    }
}

/// The operator is std's, and `#[track_caller]`: the line is the program's.
#[test]
fn time_overflows_as_an_integer() {
    let source = "module app;\n#[test] entity T {}\nimpl T { process { let a: time = 9000s; a = a + a;\nprint!(\"AFTER\"); } }\n";
    let Some((passed, text)) = run("time", source, &[]) else {
        return;
    };
    assert!(!passed && !text.contains("AFTER"), "{text}");
    assert!(text.contains("does not fit in 64 bits"), "{text}");
    assert!(text.contains("app.siox:3:45\n"), "{text}");
}

#[test]
fn a_counter_and_its_sum_overflow_where_they_do() {
    stops(
        "counter",
        "let far: integer = MOST - 5; for i in 0..9 {\nfar = far + i;\n}",
    );
}

#[test]
fn what_is_not_selected_does_not_overflow() {
    prints(
        "unselected",
        "fn guard(x: integer) -> Bool { return x == MOST or x + 1 > 0; }\n\
         fn pick(z: integer, x: integer) -> integer { return match z { 0 => 1, _ => x + 1 }; }\n\
         fn nested(on: Bool, x: integer) -> integer {\n\
             return if on { if x < 0 { x * 4 } else { 6 } } else { if x > 0 { x } else { x - 1 } };\n\
         }",
        "let x: integer = MOST; let z: integer = 0;\n\
         print!(\"{} {} {} {}\", if z == 1 { x * 2 } else { 3 }, pick(z, x), nested(true, x), nested(false, x));\n\
         assert!(x == MOST or x + 1 > 0, \"operator\"); assert!(guard(x), \"function\");",
        "3 1 6 9223372036854775807\n",
    );
}

/// The condition is known when compiling: all branches not taken were one, and
/// a check in one of them stood for that of another.
#[test]
fn a_check_in_a_branch_known_not_to_run_does_not_fail() {
    prints(
        "fixed",
        "",
        "print!(\"{}\", real(ufixed<64, 32>(2.0)));",
        "2\n",
    );
}

#[test]
fn the_ends_are_numbers_and_vectors_wrap() {
    prints(
        "ends",
        "",
        "let high: integer = MOST; let low: integer = -MOST;\n\
         let u: unsigned<8> = 255; let five: unsigned<8> = 5; let less: integer = -1;\n\
         print!(\"{} {}\", high - 1 + 1, low - 1);\n\
         print!(\"{} {}\", integer(u + 1), integer(five + less));",
        "9223372036854775807 -9223372036854775808\n0 4\n",
    );
}

#[test]
fn a_constant_that_overflows_is_an_error() {
    let dir = std::env::temp_dir().join(format!("siox_constant_overflow_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    for (value, ty) in [
        ("MOST + 1", "integer"),
        ("-MOST - 2", "integer"),
        ("MOST * 2", "integer"),
        ("next(MOST)", "integer"),
        ("9000s + 9000s", "time"),
    ] {
        std::fs::write(
            &file,
            format!(
                "module app;\n{MOST}\nfn next(x: integer) -> integer {{ return x + 1; }}\nconst A: {ty} = {value};\n#[test] entity T {{}}\nimpl T {{ process {{ print!(\"{{}}\", A); }} }}\n"
            ),
        )
        .unwrap();
        let built = compile(&file, &dir.join("app"), &[]);
        let text = String::from_utf8_lossy(&built.stderr);
        assert!(!built.status.success(), "{value} was accepted");
        assert!(
            text.contains(&format!("the value of `A` overflows its type `{ty}`")),
            "{value}: {text}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A loop's counter over known bounds is a small number, so arithmetic on it
/// needs no check.
#[test]
fn a_small_number_needs_no_check() {
    let dir = std::env::temp_dir().join(format!("siox_small_numbers_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    for (statement, checks) in [
        ("n = i * 7 + j;", 0),
        ("n = r * 100 - i;", 0),
        ("n = n % 1000 + i;", 0),
        ("n = n + i;", 1),
    ] {
        std::fs::write(
            &file,
            format!(
                "module app;\n#[test] entity T {{}}\nimpl T {{ let n: integer; let r: integer<0..9>; process {{\nfor i in 0..9 {{ for j in i..9 {{ {statement} }} }} await 1ns; }} }}\n"
            ),
        )
        .unwrap();
        let ir = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["--test", "--emit", "llvm-ir"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(ir.status.success());
        let ir = String::from_utf8_lossy(&ir.stdout);
        assert_eq!(
            ir.matches("%pv.overflow").count(),
            2 * checks,
            "{statement}\n{ir}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
