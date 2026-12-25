//! `float<128, 112>(n)`: a number becomes a float of a format, or from a vector, wider
//! than 64 bits. The word was packed in an `integer`, which does not hold it, and the
//! test stopped once `integer` overflow was checked.
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = r#"module app;
use std::float::float;
use std::bits::{unsigned, signed};
use std::fixed::{ufixed, sfixed};
entity Wide { n: signed<8> in, q: float<80, 64> out }
impl Wide { q = float<80, 64>(n); }
#[test] entity Constants {}
impl Constants { process {
    assert_eq!(float<128, 112>(1), float<128, 112>(1.0));
    assert_eq!(float<80, 64>(-3), float<80, 64>(-3.0));
    assert_eq!(float<128, 112>(0), float<128, 112>(0.0));
} }
#[test] entity Values {}
impl Values {
    let n: signed<8> = -100;
    let q: float<80, 64>;
    let wide: Wide = { .n = n, .q = q };
    process {
        let n: integer = 1234567;
        assert_eq!(float<128, 112>(n), float<128, 112>(1234567.0));
        n = -9223372036854775807 - 1;
        assert_eq!(float<128, 112>(n), float<128, 112>(-9223372036854775808.0));
        let u: unsigned<8> = 200;
        assert_eq!(float<128, 112>(u), float<128, 112>(200.0));
        let s: signed<8> = -128;
        assert_eq!(float<80, 64>(s), float<80, 64>(-128.0));
        let a: ufixed<8, 4> = ufixed<8, 4>(10.25);
        assert_eq!(float<80, 64>(a), float<80, 64>(10.25));
        let b: sfixed<8, 4> = sfixed<8, 4>(-3.5);
        assert_eq!(float<128, 112>(b), float<128, 112>(-3.5));
        // A long vector, in a wide and in a narrow format.
        let long: unsigned<100> = unsigned<100>(3) << 98;
        assert_eq!(float<128, 112>(long), float<128, 112>(950737950171172051122527404032.0));
        assert_eq!(float<64, 52>(long), float<64, 52>(950737950171172051122527404032.0));
        let top: unsigned<64> = unsigned<64>(1) << 63;
        assert_eq!(float<32, 23>(top), float<32, 23>(9223372036854775808.0));
        let low: signed<64> = signed<64>(-5);
        assert_eq!(float<32, 23>(low), float<32, 23>(-5.0));
        await 1ns;
        assert_eq!(q, float<80, 64>(-100.0));
    }
}
"#;

#[test]
fn a_number_becomes_a_wide_float() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let dir = std::env::temp_dir().join(format!("siox_wide_float_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (file, binary) = (dir.join("app.siox"), dir.join("app.bin"));
    std::fs::write(&file, SOURCE).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "-o"])
        .args([&binary, &file])
        .output()
        .unwrap();
    let messages = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{messages}");
    let ran = Command::new(&binary).output().unwrap();
    let printed = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{printed}");
    assert!(printed.contains("2 passed"), "{printed}");
    let _ = std::fs::remove_dir_all(dir);
}
