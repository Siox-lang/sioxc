//! #775: packed vectors over plain enums. An enum past 16 variants (or of
//! one) was silently truncated to its value bit; disjoint top-level element
//! writes to an unresolved vector were E-P014, though each drives only its
//! elements (VHDL's longest static prefix).

#![cfg(feature = "llvm")]

use std::process::Command;

/// Build `source` as a test executable; run it when the build succeeds.
fn run(name: &str, source: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("siox_issue_775_{name}_{}", std::process::id()));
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
    let mut text = String::from_utf8_lossy(&build.stderr).to_string();
    if !build.status.success() {
        return (false, text);
    }
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    text += &String::from_utf8_lossy(&run.stdout);
    (run.status.success(), text)
}

#[test]
fn disjoint_top_level_element_writes_drive_one_vector() {
    let (ok, text) = run("disjoint", DISJOINT);
    assert!(ok, "{text}");
    assert!(text.contains("o=true p=true b0='1' n=9"), "{text}");
}

#[test]
fn overlapping_top_level_element_writes_still_conflict() {
    let (ok, text) = run("overlap", OVERLAP);
    assert!(!ok, "{text}");
    assert!(
        text.contains("`Tb.dut.b[0]` is driven by 2 conflicting sources"),
        "{text}"
    );
}

#[test]
fn a_sixteen_variant_enum_packs_every_variant() {
    let (ok, text) = run("sixteen", SIXTEEN);
    assert!(ok, "{text}");
    assert!(text.contains("v5=true v15=true"), "{text}");
}

#[test]
fn an_unpackable_enum_family_is_reported() {
    for (name, source, message) in [
        (
            "seventeen",
            SEVENTEEN,
            "`Ops17` packs `Op17`, which has 17 variants; a packed vector holds an enum of 2 to 16 variants",
        ),
        (
            "one",
            ONE,
            "`Units` packs `Unit`, which has one variant; a packed vector holds an enum of 2 to 16 variants",
        ),
    ] {
        let (ok, text) = run(name, source);
        assert!(!ok, "{name}: {text}");
        assert!(text.contains(message), "{name}: {text}");
    }
}

const DISJOINT: &str = r#"module i775b;
enum State { Idle, Run, Done }
#[vector] struct States([State; 2]);
#[vector] struct Bits([Bit; 3]);
entity Top { o: State out, p: State out, b0: Bit out, n: unsigned<4> out }
impl Top {
    let s: States;
    s[0] = State::Done;
    s[1] = State::Run;
    o = s[0];
    p = s[1];
    let b: Bits;
    b[0] = '1';
    b[1] = '0';
    b[2] = '1';
    b0 = b[2];
    let x: unsigned<4>;
    x[0] = '1';
    x[3] = '1';
    x[1..2] = "00";
    n = x;
}
#[test] entity Tb {}
impl Tb {
    let o: State; let p: State; let b0: Bit; let n: unsigned<4>;
    let dut: Top = { .o = o, .p = p, .b0 = b0, .n = n };
    process { await 1ns; print!("o={} p={} b0={} n={}\n", o == State::Done, p == State::Run, b0, n); }
}
"#;

const OVERLAP: &str = r#"module i775d;
#[vector] struct Bits([Bit; 3]);
entity Top { b0: Bit out }
impl Top {
    let b: Bits;
    b[0] = '1';
    b[1] = '0';
    b[0] = '0';
    b0 = b[0];
}
#[test] entity Tb {}
impl Tb { let b0: Bit; let dut: Top = { .b0 = b0 }; process { await 1ns; } }
"#;

const SIXTEEN: &str = r#"module i775e;
enum Op16 { V0, V1, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15 }
#[vector] struct Ops16([Op16; 2]);
entity Hw { o_op: Op16 out, p_op: Op16 out }
impl Hw {
    let ops: Ops16;
    process { ops[0] = Op16::V5; ops[1] = Op16::V15; }
    o_op = ops[0];
    p_op = ops[1];
}
#[test] entity Tb {}
impl Tb {
    let o_op: Op16; let p_op: Op16;
    let dut: Hw = { .o_op = o_op, .p_op = p_op };
    process { await 1ns; print!("v5={} v15={}\n", o_op == Op16::V5, p_op == Op16::V15); }
}
"#;

const SEVENTEEN: &str = r#"module i775a;
enum Op17 { V0, V1, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16 }
#[vector] struct Ops17([Op17; 2]);
enum Unit { Only }
#[vector] struct Units([Unit; 2]);
entity Hw { o_op: Op17 out, u: Unit out }
impl Hw {
    let ops: Ops17;
    let us: Units;
    process { ops[0] = Op17::V5; ops[1] = Op17::V16; us[1] = Unit::Only; }
    o_op = ops[0];
    u = us[1];
}
#[test] entity Tb {}
impl Tb {
    let o_op: Op17; let u: Unit;
    let dut: Hw = { .o_op = o_op, .u = u };
    process { await 1ns; print!("v5={} v1={} only={}\n", o_op == Op17::V5, o_op == Op17::V1, u == Unit::Only); }
}
"#;

const ONE: &str = r#"module i775f;
enum Unit { Only }
#[vector] struct Units([Unit; 2]);
entity Hw { u: Unit out }
impl Hw {
    let us: Units;
    process { us[1] = Unit::Only; }
    u = us[1];
}
#[test] entity Tb {}
impl Tb {
    let u: Unit;
    let dut: Hw = { .u = u };
    let tb: Units;
    process { tb[0] = Unit::Only; await 1ns; print!("only={} tb={}\n", u == Unit::Only, tb[0] == Unit::Only); }
}
"#;
