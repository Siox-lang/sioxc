//! #440: a `String` field of a struct or tuple, filled from fixed text in
//! the literal (`.s = "world"`, `(42, "hello")`), was stored as the text's
//! bits and stopped the test. It becomes a runtime string, as a `let` of it
//! does. (A hardware one is rejected since #773.)

#![cfg(feature = "llvm")]

use std::process::Command;

#[test]
fn string_fields_fill_from_fixed_text() {
    let dir = std::env::temp_dir().join(format!("siox_issue_440_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("fields.siox");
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
    assert!(run.status.success(), "{out}");
    assert!(out.contains("st=7 world p=42 hello v=2 two"), "{out}");
}

const SOURCE: &str = r#"module fields;
use std::vec::Vec;
struct S { pub id: integer, pub s: String }
#[test] entity T {}
impl T {
    process {
        let st: S = S { .id = 7, .s = "world" };
        let p: (integer, String) = (42, "hello");
        let v: Vec<S>;
        v.push(S { .id = 1, .s = "one" });
        v.push(S { .id = 2, .s = "two" });
        print!("st={} {} p={} {} v={} {}\n", st.id, st.s, p.0, p.1, v[1].id, v[1].s);
    }
}
"#;
