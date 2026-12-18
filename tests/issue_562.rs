//! Regression for sioxc #562: a process local of a value-generic newtype
//! (`let v: MyVec<4>;` of `struct MyVec<N: integer>(unsigned<N>)`) is laid
//! out as its base with the arguments put in; it had no layout and the
//! test did not lower.

use std::process::Command;

fn runs(name: &str, source: &str, expect: &str) {
    let dir = std::env::temp_dir().join(format!("siox_i562_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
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
        "{name}: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && stdout.contains(expect),
        "{name}: {stdout}"
    );
}

#[cfg(feature = "llvm")]
#[test]
fn value_generic_newtype_locals_run() {
    runs("unset", UNSET, "done");
    runs("assigned", ASSIGNED, "v=9");
}

#[cfg(feature = "llvm")]
#[test]
fn nested_generic_record_result_keeps_renamed_types_and_value_bounds() {
    runs(
        "nested",
        r#"module nested_generic_value_bounds;

struct Row<T, W: integer> { pub items: [T; W..1] }
struct Packet<Elem, N: integer> { pub row: Row<Elem, N> }
impl<A, Size: integer> Packet<A, Size> {
    pub fn sample() -> Row<A, Size> { return self.row; }
}

#[test] entity TB {}
impl TB {
    process {
        let packet: Packet<integer, 3> = { .row = { .items = [5, 7, 11] } };
        let row: Row<integer, 3> = packet.sample();
        assert!(row.items[3] == 5 and row.items[1] == 11);
        print!("labelled\n");
    }
}
"#,
        "labelled",
    );
}

const UNSET: &str = r#"module generic_newtype_local;

use std::bits::unsigned;

struct MyVec<N: integer>(unsigned<N>);

#[test]
entity TB {}
impl TB {
    run: process {
        let v: MyVec<4>;
        print!("done\n");
    }
}
"#;

const ASSIGNED: &str = r#"module p562;

use std::bits::unsigned;

struct MyVec<N: integer>(unsigned<N>);

#[test]
entity TB {}
impl TB {
    run: process {
        let v: MyVec<4>;
        let w: MyVec<4> = MyVec(9);
        v = w;
        print!("v={}\n", unsigned<4>(v));
        assert!(unsigned<4>(v) == 9);
    }
}
"#;
