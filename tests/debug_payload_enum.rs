//! An enum with payloads in a program built with `-g`: its variants share their bits,
//! and the copy a debugger reads took them for one after another, which stopped the
//! compiler.
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = r#"module app;
use std::bits::unsigned;
pub enum Shape { Round(integer), Box { w: integer, h: integer }, Flat }
pub enum Word { Bits(unsigned<4>), Pair(Logic, Shape), Empty }
pub trait Score { fn score() -> integer; }
impl Score for Shape {
    fn score() -> integer {
        return match self {
            Shape::Round(r) => r,
            Shape::Box { w, h } => w * h,
            Shape::Flat => 0
        };
    }
}
pub fn read(word: Word) -> integer {
    return match word {
        Word::Bits(b) => integer(b),
        Word::Pair(l, s) => s.score() + 100,
        Word::Empty => -1
    };
}
#[test] entity Tb {}
impl Tb { process {
    let shape: Shape = Shape::Round(-3);
    print!("{}", shape.score());
    shape = Shape::Box { .w = 2, .h = 21 };
    print!("{}", shape.score());
    let word: Word = Word::Pair('Z', shape);
    print!("{} {} {}", read(word), read(Word::Bits(9)), read(Word::Empty));
} }
"#;

#[test]
fn a_debug_build_runs_it() {
    if Command::new("clang").arg("--version").output().is_err() {
        eprintln!("skipping: clang not found");
        return;
    }
    let dir = std::env::temp_dir().join(format!("siox_debug_payload_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.siox");
    std::fs::write(&file, SOURCE).unwrap();
    for flags in [&[][..], &["-g"]] {
        let binary = dir.join("app.bin");
        let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(flags)
            .args(["--test", "-o"])
            .args([&binary, &file])
            .output()
            .unwrap();
        let messages = String::from_utf8_lossy(&built.stderr);
        assert!(built.status.success(), "{flags:?}: {messages}");
        let ran = Command::new(&binary).output().unwrap();
        let printed = String::from_utf8_lossy(&ran.stdout);
        assert!(
            printed.contains("-3\n42\n142 9 -1\n"),
            "{flags:?}: {printed}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
