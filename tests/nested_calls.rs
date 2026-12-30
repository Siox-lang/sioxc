//! Compile time that grew with the depth of the source, not its size.

use std::process::Command;
use std::time::{Duration, Instant};

/// 60 nested macro calls were 2^60 readings; a chain of 1,500 operands was
/// asked about at each of its levels.
#[test]
fn depth_costs_no_more_than_length() {
    let directory = std::env::temp_dir().join(format!("siox_nested_calls_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let source = format!(
        "module m;
macro same($a: expr) {{ $a }}
#[test] entity T {{}}
impl T {{ process {{
    let y: Bool = true;
    let z: Bool = {};
    print!(\"{{}} {{}}\", {}7{}, z);
}} }}
",
        vec!["y"; 1500].join(" and "),
        "same!(".repeat(60),
        ")".repeat(60),
    );
    std::fs::write(directory.join("m.siox"), source).unwrap();
    let start = Instant::now();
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
    // A second or two; the limit is for a machine that is busy.
    assert!(
        start.elapsed() < Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );
    let output = Command::new(directory.join("m")).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("7 true\n"), "{said}");
}
