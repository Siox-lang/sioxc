//! A real literal may have an exponent, as in Rust and VHDL: `1.5e3`,
//! `2.5e-1`, and without a fraction `1e3`, which is a real too. A hex digit
//! `e` stays a digit, a unit after the exponent scales the number, and an
//! exponent of more than four digits is reported.

use std::process::Command;

fn sioxc(name: &str, source: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_exponent_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, source).unwrap();
    let text = |output: &std::process::Output| {
        String::from_utf8_lossy(&output.stdout).to_string()
            + &String::from_utf8_lossy(&output.stderr)
    };
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "-o", "m.bin"])
        .arg(&file)
        .current_dir(&dir)
        .output()
        .unwrap();
    let mut out = (built.status.success(), text(&built));
    if out.0 && cfg!(feature = "llvm") {
        let run = Command::new(dir.join("m.bin")).output().unwrap();
        out = (run.status.success(), out.1 + &text(&run));
    }
    let _ = std::fs::remove_dir_all(dir);
    out
}

#[cfg(feature = "llvm")]
#[test]
fn exponents_are_read_in_every_place_of_a_real() {
    let (ok, text) = sioxc(
        "run",
        r#"module m;
const K: real = 2.5e-1;
#[test] entity T {}
impl T {
    process {
        let a: real = 1e3; let b: real = 1.5E+3; let c: real = 6.022_140_76e2_3;
        let d: real = 1e-3 * 4.0;
        let x: integer = 0x1e3; let y: integer = 0xe - 1;
        print!("{} {} {} {} {} {} {}", a, b, c, d, K, x, y);
        await 1.5e3ns; print!("at {}", std::sim::now());
        await 2.5e-1ns; print!("at {}", std::sim::now());
    }
}
"#,
    );
    assert!(ok, "{text}");
    assert!(
        text.contains("1000 1500 602214076000000000000000 0.004 0.25 483 13"),
        "{text}"
    );
    assert!(text.contains("at 1500000000\nat 1500250000"), "{text}");
}

#[test]
fn a_number_with_an_exponent_is_a_real() {
    let (ok, text) = sioxc(
        "integer",
        "module m;\n#[test] entity T {}\nimpl T { process { let n: integer = 1e3; print!(\"{}\", n); } }\n",
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("cannot initialize integer with real"),
        "{text}"
    );
}

#[test]
fn an_exponent_of_five_digits_is_reported() {
    let (ok, text) = sioxc(
        "long",
        "module m;\n#[test] entity T {}\nimpl T { process { let a: real = 1e12345; print!(\"{}\", a); } }\n",
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("the exponent of a real literal has at most four digits"),
        "{text}"
    );
}
