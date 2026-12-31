//! A `static let` is known in its whole body: read above it, it had no native
//! code.

use std::process::Command;

#[test]
fn a_static_is_read_above_its_declaration() {
    let directory = std::env::temp_dir().join(format!("siox_early_static_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = "module m;
fn count() -> integer { n = n + 1; static let n: integer = 5; return n; }
#[test] entity T {}
impl T { process { print!(\"{} {} {}\", k, count(), count()); static let k: integer = 3; } }
";
    std::fs::write(directory.join("m.siox"), source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
            "m.siox",
            "-o",
            "m",
        ])
        .current_dir(&directory)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let output = Command::new(directory.join("m")).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("3 6 7\n"), "{said}");
}
