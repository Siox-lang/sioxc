//! `x::old` is the value of `x` before its last change, as VHDL's
//! `'last_value`: it stays until `x` changes again. It was the value before
//! the present delta cycle, so a while after a change it read as `x` itself.
//!
//! `tests/mirror/old_as_last_value.siox` reads it at the change and a time
//! later, of a signal of the test and of one of the design, and
//! `tests/mirror/old_as_last_value.vhd` has the same testbenches in VHDL:
//! NVC 1.23.1 reports the same lines, and is run here where it is installed.
//!
//! A value that several signals hold together has one value before: a vector
//! with a metavalue (its value plane and its codes), and an enum with a
//! payload (its tag and its fields), which VHDL has no like of. When one of
//! the signals changes, the others have their present value as the value
//! before, so that it is a value the whole had.

use std::process::Command;

const SOURCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/mirror/old_as_last_value.siox"
);
const MIRROR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/mirror/old_as_last_value.vhd"
);

/// Each test of the source with what it reports, in order.
const REPORTED: [(&str, &[&str]); 3] = [
    (
        "Kept",
        &[
            "at first old 1",
            "at the change old 1",
            "a time later old 1",
            "at the next change old 2",
            "a time later old 2",
        ],
    ),
    (
        "Design",
        &["in the design old 0 '0'", "after the next change old 4 '1'"],
    ),
    (
        "Vector",
        &[
            "in the test old '0''0''0''1'",
            "with a metavalue old '0''0''0''1'",
            "without it again old '0''0''X''1'",
        ],
    ),
];

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "siox_old_as_last_value_{name}_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_old_value_stays_until_the_next_change() {
    let bin = scratch("siox").join("tests.bin");
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", SOURCE, "-o"])
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&bin).output().unwrap();
    let out =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    let expected: String = (REPORTED.iter())
        .map(|(test, lines)| format!("{}\ntest m::{test} ... ok\n", lines.join("\n")))
        .collect();
    assert!(out.contains(&expected), "{out}");
}

/// The same testbenches in VHDL report the same, where NVC is installed.
#[test]
fn nvc_reports_the_same() {
    let work = format!("--work=work:{}", scratch("nvc").join("work").display());
    let analysed = Command::new("nvc")
        .args(["--std=2008", &work, "-a", MIRROR])
        .output();
    let Ok(analysed) = analysed else {
        eprintln!("nvc is not installed: the mirror is not run");
        return;
    };
    assert!(
        analysed.status.success(),
        "{}",
        String::from_utf8_lossy(&analysed.stderr)
    );
    for (test, lines) in REPORTED {
        let ran = Command::new("nvc")
            .args(["--std=2008", &work, "-e", &test.to_lowercase(), "-r"])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&ran.stdout).to_string()
            + &String::from_utf8_lossy(&ran.stderr);
        // `** Note: 1ns+0: reader sees 0`
        let reported: Vec<&str> = (out.lines())
            .filter_map(|line| line.strip_prefix("** Note: "))
            .filter_map(|line| line.split_once(": "))
            .map(|(_, message)| message)
            .collect();
        assert_eq!(reported, lines, "{test}:\n{out}");
    }
}

/// An enum with a payload is one value: when only its payload changes, the
/// value before has the tag it had then, not the one before the tag's own
/// last change.
#[test]
fn a_payload_enum_has_one_old_value() {
    let dir = scratch("enum");
    let source = dir.join("payload.siox");
    std::fs::write(
        &source,
        r#"module m;
use std::logic::Bit;
use std::bits::unsigned;
enum Msg { Idle, Small(unsigned<8>), Big(unsigned<16>) }
entity Watch { d: Msg in, t: Bit in, before: Msg out }
impl Watch { process { if t::event { before = d::old; } } }
#[test] entity Payload {}
impl Payload {
    let d: Msg = Msg::Idle; let t: Bit = '0'; let before: Msg;
    let u: Watch = { .d = d, .t = t, .before = before };
    process {
        await 1ns; d = Msg::Small(7);
        await 1ns; d = Msg::Big(300);
        await 1ns; d = Msg::Big(5);
        await 1ns; t = '1';
        await 1ns; print!("payload changed: {}", before);
        d = Msg::Small(0);
        await 1ns; t = '0';
        await 1ns; print!("tag changed: {}", before);
    }
}
"#,
    )
    .unwrap();
    let bin = dir.join("payload.bin");
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&source)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&bin).output().unwrap();
    let out =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    let expected = ["payload changed: Big(300)", "tag changed: Big(5)", ""].join("\n");
    assert!(out.contains(&expected), "{out}");
}
