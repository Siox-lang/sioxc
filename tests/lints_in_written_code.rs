//! A lint is about what the user wrote: never about `core`, `std` or code that
//! the compiler wrote, whether they are read from source or were stored.
#![cfg(feature = "llvm")]

use std::process::Command;

#[test]
fn a_stored_std_has_no_lints() {
    let dir = std::env::temp_dir().join(format!("siox_written_code_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = r#"module m;
#[derive(Eq, Ord)] struct Pt { pub x: integer, pub y: integer }
enum Op { Nop, Add { by: integer }, Pair(integer, integer) }
fn is_nop(o: Op) -> Bool { return match o { Op::Nop => true, _ => false }; }
fn result(x: integer) -> Result<integer, String> { return if x > 0 { Ok(x) } else { Err("no") }; }
#[test] entity Tb {}
impl Tb { process {
    let o: Option<integer> = Some(3);
    let p: Op = Op::Add { .by = 2 };
    let v: Vec<(integer, Bool)>;
    v.push((1, true));
    match o { Some(x) => { print!("{}", x); } None => {} }
    assert!(not is_nop(p) and Pt { .x = 1, .y = 2 } < Pt { .x = 1, .y = 3 } and result(1).is_ok() and v.pop().is_some());
} }
"#;
    std::fs::write(dir.join("m.siox"), source).unwrap();
    // Without a cache, with one that is written, and with one that is read.
    for cache in ["", "cache", "cache"] {
        // The lint that the compiler's own literals would meet, even forbidden.
        for level in ["-W", "-F"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
                .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
                .args(["--test", "m.siox", "-o", "m", level, "warnings"])
                .env("SIOX_CACHE_DIR", cache)
                .current_dir(&dir)
                .output()
                .unwrap();
            let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
            assert!(output.status.success(), "{level} `{cache}`: {text}");
            assert!(!text.contains("W-P"), "{level} `{cache}`: {text}");
        }
    }
}
