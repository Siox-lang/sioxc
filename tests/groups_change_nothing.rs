//! Assignments that run as one group (`docs/proposals/assignment-grouping.md`)
//! give the same lines and the same waveform as each by itself. More designs,
//! made at random: `scripts/test-groups.py`.

use std::path::Path;
use std::process::Command;

/// What the tests of `source` print, and the waveform they write.
fn outcome(source: &Path, flags: &[&str]) -> (Option<i32>, String, Vec<u8>) {
    let way = flags.join("");
    let name = source.file_stem().unwrap().to_string_lossy();
    let dir = std::env::temp_dir().join(format!("siox_groups_{name}{way}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (program, waves) = (dir.join("tests.bin"), dir.join("waves.vcd"));
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .args(flags)
        .arg(source)
        .arg("-o")
        .arg(&program)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&program)
        .arg("-o")
        .arg(&waves)
        .output()
        .unwrap();
    let lines = String::from_utf8_lossy(&ran.stdout)
        .lines()
        .filter(|line| !line.contains("waves.vcd"))
        .collect::<Vec<_>>()
        .join("\n");
    let waves = std::fs::read(&waves).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    (ran.status.code(), lines, waves)
}

#[test]
fn a_group_gives_what_its_assignments_give() {
    let mirror = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mirror");
    for name in ["clocked_groups", "clocked_clocks", "clocked_fsm"] {
        let source = mirror.join(format!("{name}.siox"));
        for debug in [&[][..], &["--debug"]] {
            let with = outcome(&source, debug);
            let without = outcome(&source, &[debug, &["--no-groups"]].concat());
            assert_eq!(with.0, without.0, "{name} {debug:?}");
            assert_eq!(with.1, without.1, "{name} {debug:?}");
            assert!(with.2 == without.2, "{name} {debug:?}: another waveform");
        }
    }
}
