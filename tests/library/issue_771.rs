//! #771: `#[derive(Eq, Ord)]` over array newtypes and tuples. A bound that
//! is a constant, a radix literal, a negative range or arithmetic, and an
//! element named through an alias, read as no plain array; tuple positions
//! and plain-array fields wrote an `Ord` that failed inside the impl.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

#[test]
fn unorderable_positions_are_reported_at_the_derive() {
    let path = std::env::temp_dir().join("siox_issue_771.siox");
    let text = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, ISSUE),
            Emit::Metadata,
        ))
        .render_diagnostics();
    for message in [
        "cannot derive `Ord` for `BitPair`: `Bit` has no ordering",
        "cannot derive `Ord` for `NestedTuple`: `tuple` has no ordering",
        "cannot derive `Ord` for `IntArrField`: `[integer; 2]` has no ordering",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    // Every other declaration derives; nothing fails inside a derived impl.
    assert_eq!(text.matches("error[").count(), 3, "{text}");
    assert!(!text.contains("<derive"), "{text}");
}

#[cfg(feature = "llvm")]
#[test]
fn array_newtypes_with_any_bound_derive_eq() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("siox_issue_771_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("derive.siox");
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
    assert!(
        out.contains("c=false h=true n=false a=true lt=true"),
        "{out}"
    );
}

const ISSUE: &str = r#"module test_derive_array_bugs;

const N: integer = 4;
type MyBit = Bit;

#[derive(Eq)]
#[vector] struct ConstArr([Bit; N]);

#[derive(Eq)]
#[vector] struct HexArr([Bit; 0x4]);

#[derive(Eq)]
#[vector] struct NegRange([Bit; -1..1]);

#[derive(Eq)]
#[vector] struct AliasArr([MyBit; 4]);

#[derive(Eq, Ord)]
struct BitPair((Bit, Bit));

#[derive(Eq, Ord)]
struct NestedTuple((integer, (integer, integer)));

#[derive(Eq, Ord)]
struct IntArrField {
    pub arr: [integer; 2],
}
"#;

const RUN: &str = r#"module i771b;
const N: integer = 4;
type MyBit = Bit;
#[derive(Eq)]
#[vector] struct ConstArr([Bit; N]);
#[derive(Eq)]
#[vector] struct HexArr([Bit; 0x4]);
#[derive(Eq)]
#[vector] struct NegRange([Bit; -1..1]);
#[derive(Eq)]
#[vector] struct AliasArr([MyBit; 4]);
#[derive(Eq, Ord)]
struct IntPair((integer, integer));
#[test] entity Tb {}
impl Tb {
    process {
        let a: ConstArr; let b: ConstArr;
        let h: HexArr; let g: HexArr;
        let n: NegRange; let m: NegRange;
        let x: AliasArr; let y: AliasArr;
        b[2] = '1'; m[-1] = '1';
        let p: IntPair = IntPair((1, 2)); let q: IntPair = IntPair((1, 3));
        print!("c={} h={} n={} a={} lt={}\n", a == b, h == g, n == m, x == y, p < q);
    }
}
"#;
