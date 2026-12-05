//! `vec` phase 4: a runtime array prints as `[a, b]` with `{}` and `{:?}`
//! (#439, #646), and its `'low`, `'high`, `'left`, `'right` and
//! `'ascending` count from 0 up (#471).

#![cfg(feature = "llvm")]

use std::process::Command;

#[test]
fn runtime_arrays_print_and_answer_their_attributes() {
    let dir = std::env::temp_dir().join(format!("siox_vec_phase4_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("p4.siox");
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
    for line in [
        // A `Vec<Char>` is stored as text, and prints as it.
        "v=[3, -4] u=[200, 7] s=[-5] r=[1.5] c=ab n=[hi, yo] b=[true, false] e=[]",
        "dbg c=\"ab\" n=[\"hi\", \"yo\"]",
        "low=0 high=1 left=0 right=1 asc=true elow=0 ehigh=-1",
    ] {
        assert!(out.contains(line), "`{line}`:\n{out}");
    }
}

const SOURCE: &str = r#"module p4all;
use std::vec::Vec;
use std::bits::{unsigned, signed};
#[test] entity T {}
impl T {
    process {
        let v: Vec<integer>; v.push(3); v.push(-4);
        let u: Vec<unsigned<8>>; u.push(200); u.push(7);
        let s: Vec<signed<8>>; s.push(0 - 5);
        let r: Vec<real>; r.push(1.5);
        let c: Vec<Char>; c.push('a'); c.push('b');
        let n: Vec<String>; n.push("hi"); n.push("yo");
        let b: Vec<Bool>; b.push(true); b.push(false);
        let e: Vec<integer>;
        print!("v={} u={} s={} r={} c={} n={} b={} e={}\n", v, u, s, r, c, n, b, e);
        print!("dbg c={:?} n={:?}\n", c, n);
        print!("low={} high={} left={} right={} asc={} elow={} ehigh={}\n", v::low, v::high, v::left, v::right, v::ascending, e::low, e::high);
        assert!(v.len() == 2, "v={}", v);
    }
}
"#;
