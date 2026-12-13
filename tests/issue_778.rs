//! #778: fixed text (`[Char; N]`) in testbenches. A `match` of strings had no
//! width or layout; a `-> [Char]` function's branches lost their length to
//! the unsized return type; a `[Char]` parameter written with text of another
//! length stopped the run.

#![cfg(feature = "llvm")]

use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_issue_778_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sioxc"))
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
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        dir,
    )
}

#[test]
fn text_from_match_and_branches_prints() {
    let (ok, text, dir) = build("print", PRINT);
    assert!(ok, "{text}");
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{out}");
    for line in ["pm=one", "m=two", "p=pos", "s_call=pos"] {
        assert!(out.contains(line), "`{line}`:\n{out}");
    }
}

#[test]
fn a_parameter_written_with_another_length_is_reported() {
    let (ok, text, _) = build("length", LENGTH);
    assert!(!ok, "{text}");
    assert!(
        text.contains("`s` holds 5 characters here, but this writes 2"),
        "{text}"
    );
}

const PRINT: &str = r#"module i778;
fn label(a: integer) -> [Char] { if a > 0 { return "pos"; } else { return "neg"; } }
struct Pair { pub a: integer }
impl Display for Pair { fn fmt(f: Formatter) { let s: [Char] = label(self.a); write!(f, "{}", s); } }
struct PairMatch { pub a: integer }
impl Display for PairMatch {
    fn fmt(f: Formatter) { let s: [Char] = match self.a { 1 => "one", _ => "two" }; write!(f, "{}", s); }
}
#[test] entity Tb {}
impl Tb {
    process {
        let pm: PairMatch = PairMatch { .a = 1 };
        print!("pm={}\n", pm);
        let m: [Char] = match 2 { 1 => "one", _ => "two" };
        print!("m={}\n", m);
        let p: Pair = Pair { .a = 1 };
        print!("p={}\n", p);
        let s_call: [Char] = label(1);
        print!("s_call={}\n", s_call);
    }
}
"#;

const LENGTH: &str = r#"module i778y;
fn modify_diff(s: [Char]) -> [Char] { s = "hi"; return s; }
#[test] entity Tb {}
impl Tb { process { let orig: [Char] = "hello"; let o: [Char] = modify_diff(orig); print!("o={}\n", o); } }
"#;
