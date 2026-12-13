//! #457: a fixed array assigned or initialized from a runtime array took
//! the handle's bits (`fixed[0]` became the handle). It is copied element by
//! element, and the lengths must agree.

#![cfg(feature = "llvm")]

use std::process::Command;

#[test]
fn a_runtime_array_copies_into_a_fixed_one() {
    let dir = std::env::temp_dir().join(format!("siox_issue_457_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("copy.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(out.contains("f=10 20 30 40 f2=10 40 f3=20 40"), "{out}");
    // A runtime array of 4 into an `[integer; 3]` stops the test.
    assert!(
        out.contains("a runtime array copied into a fixed array of 3 elements must have 3"),
        "{out}"
    );
    assert!(!out.contains("unreachable"), "{out}");
}

const SOURCE: &str = r#"module i457b;
#[test] entity T {}
impl T {
    check: process {
        let xs: Vec<integer>;
        xs.push(10); xs.push(20); xs.push(30); xs.push(40);
        let fixed: [integer; 4] = [0, 0, 0, 0];
        fixed = xs;
        let fixed2: [integer; 4] = [0, 0, 0, 0];
        fixed2 = xs[0..3];
        let fixed3: [integer; 4] = xs;
        print!("f={} {} {} {} f2={} {} f3={} {}\n", fixed[0], fixed[1], fixed[2], fixed[3], fixed2[0], fixed2[3], fixed3[1], fixed3[3]);
        let short: [integer; 3] = xs;
        print!("unreachable\n");
    }
}
"#;
