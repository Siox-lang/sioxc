//! `--test` with `--emit ir` or `--emit llvm-ir` prints the IR a test
//! executable is built from: its `#[test]` entities lowered under
//! `cfg(test)`, as `--test` alone links them. Without `--test` a testbench
//! is not lowered at all, so its IR could not be read or measured.

use std::process::Command;

const TEST: &str = r#"module shown;
#[test]
entity T {}
impl T {
    check: process {
        let n: integer = 3;
        await 1ns;
        print!("n={}", n);
    }
}
"#;

fn sioxc(arguments: &[&str], name: &str) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!("siox_test_ir_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, TEST).unwrap();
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

#[test]
fn test_ir_shows_the_testbench() {
    let (text, built) = sioxc(&["--test", "--emit", "ir"], "shown_ir");
    assert!(built, "{text}");
    assert!(text.contains("test @shown::T"), "{text}");
    assert!(text.contains("[T::check] TimeZero Procedural"), "{text}");
    // Without `--test`, the test entity is not a root.
    let (text, built) = sioxc(&["--emit", "ir"], "shown_plain_ir");
    assert!(built, "{text}");
    assert!(!text.contains("[T::check]"), "{text}");
}

#[cfg(feature = "llvm")]
#[test]
fn test_llvm_ir_is_the_test_executables() {
    let (text, built) = sioxc(&["--test", "--emit", "llvm-ir"], "shown_ll");
    assert!(built, "{text}");
    assert!(text.contains("define internal i8 @sx.process.0("), "{text}");
}

#[test]
fn test_takes_an_object_or_ir() {
    let (text, built) = sioxc(&["--test", "--emit", "metadata"], "shown_meta");
    assert!(!built, "{text}");
    assert!(
        text.contains("--test requires --emit object, --emit ir or --emit llvm-ir"),
        "{text}"
    );
}
