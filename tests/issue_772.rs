//! #772: comparisons of plain arrays and tuples. `<` on a plain array and
//! `==` on an array of elements without `Eq` passed the checker and failed
//! to lower; a tuple with a `natural` position was refused `==`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn plain_array_comparisons_are_checked() {
    let path = std::env::temp_dir().join("siox_issue_772.siox");
    let text = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, ISSUE),
            Emit::Metadata,
        ))
        .render_diagnostics();
    for message in [
        "integer[2] has no `<`: a plain array has no ordering",
        "Bit[4] has no `<`: a plain array has no ordering",
        "NoEq[2] has no `==`: its elements of type NoEq cannot be compared",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    assert!(!text.contains("position of type natural"), "{text}");
    assert_eq!(text.matches("error[").count(), 3, "{text}");
}

#[cfg(feature = "llvm")]
#[test]
fn comparable_arrays_and_tuples_compare() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("siox_issue_772_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cmp.siox");
    std::fs::write(&file, RUN).unwrap();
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
    // ponytail: a tuple comparison prints as 1/0, not true/false (its own
    // display bug); the values are what this pins.
    assert!(out.contains("a=true c=false tn=1 t=1 w=true"), "{out}");
}

const ISSUE: &str = r#"module test_array_cmp_bugs;

struct NoEq {
    pub x: integer,
}

entity Hw {
    lt_int: Bool out,
    lt_bit: Bool out,
    eq_noeq: Bool out,
}

impl Hw {
    let ai: integer[2] = [1, 2];
    let bi: integer[2] = [1, 3];
    lt_int = (ai < bi);

    let ab: Bit[4];
    let bb: Bit[4];
    lt_bit = (ab < bb);

    let an: NoEq[2];
    let bn: NoEq[2];
    eq_noeq = (an == bn);

    let tn1: (natural, integer) = (1, 2);
    let tn2: (natural, integer) = (1, 2);
    let eq_nat_tuple: Bool = (tn1 == tn2);
}
"#;

const RUN: &str = r#"module i772b;
#[derive(Eq)]
struct WithEq { pub x: integer }
#[test] entity Tb {}
impl Tb {
    process {
        let a: integer[2] = [1, 2];
        let b: integer[2] = [1, 2];
        let c: Bit[4] = ['1', '0', '1', '0'];
        let d: Bit[4] = ['1', '0', '1', '1'];
        let tn1: (natural, integer) = (1, 2);
        let tn2: (natural, integer) = (1, 2);
        let t3: (Bit[2], integer) = (['1', '0'], 2);
        let t4: (Bit[2], integer) = (['1', '0'], 2);
        let w1: WithEq[2]; let w2: WithEq[2];
        print!("a={} c={} tn={} t={} w={}\n", a == b, c == d, tn1 == tn2, t3 == t4, w1 == w2);
    }
}
"#;
