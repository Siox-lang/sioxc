//! A literal that a function returns as a `Vec` is one, also where the
//! function has locals or returns a variable on another path.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Build and run `source`; what it printed, whether it passed.
fn run(name: &str, source: &str) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!(
        "siox_returned_literal_{name}_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&file)
        .arg("-o")
        .arg(dir.join("bin"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&build.stderr).into_owned();
    assert!(build.status.success(), "{name}: {text}");
    let run = Command::new(dir.join("bin")).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    (text, run.status.success())
}

/// `source` passes and prints `lines`, in order and nothing else.
fn prints(name: &str, source: &str, lines: &[&str]) {
    let (text, passed) = run(name, source);
    assert!(passed, "{name}: {text}");
    let printed: Vec<&str> = (text.lines())
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .collect();
    assert_eq!(printed, lines, "{name}: {text}");
}

const FUNCTIONS: &str = r#"module returned;
use std::numeric::Byte;
pub struct Many<T> { pub v: Vec<T> }
fn early(x: integer) -> Vec<Byte> { if x > 2 { return [x]; } let v: Vec<integer> = [x, x]; return v; }
fn passed(x: integer, v: Vec<integer>) -> Vec<Byte> { if x > 2 { return [1]; } return v; }
fn after(x: integer) -> Vec<integer> { let w: integer = x; w = w + 1; if w > 2 { return [w]; } return []; }
fn texts(x: integer) -> Vec<String> { let w: integer = x; w = w + 1; if w > 2 { return ["a", "bc"]; } return ["d"]; }
fn nested(x: integer) -> Vec<Vec<integer>> { let w: integer = x; w = w + 1; if w > 2 { return [[w], []]; } return []; }
fn holders(x: integer) -> Vec<Many<Byte>> { let w: integer = x; w = w + 1; return [Many { .v = [w] }]; }
fn open(x: integer) -> [integer] { let w: integer = x; w = w + 1; return [w, 1]; }
"#;

#[test]
fn a_returned_literal_is_a_vector() {
    prints(
        "a_returned_literal_is_a_vector",
        &format!(
            "{FUNCTIONS}{}",
            r#"#[test] entity A {}
impl A { process {
    let a: Vec<Byte> = early(3); a.push(9); print!("{} {}", a, early(2));
    let v: Vec<integer> = [256]; let b: Vec<Byte> = passed(3, v); print!("{}", b);
    let c: Vec<integer> = after(3); c.push(5); print!("{} {}", c, after(0).len());
    let s: Vec<String> = texts(3); print!("{} {}", s.join("-"), texts(0)[0]);
    let n: Vec<Vec<integer>> = nested(3); n[1].push(7); print!("{} {} {}", n[0], n[1], nested(0).len());
    let h: Vec<Many<Byte>> = holders(3); print!("{}", h[0].v);
    let f: [integer; 2] = open(3); let g: Vec<integer> = open(4); print!("{} {}", f, g);
} }
"#
        ),
        &[
            "[3, 9] [2, 2]",
            "[1]",
            "[4, 5] 0",
            "a-bc d",
            "[4] [7] 0",
            "[4]",
            "[4, 1] [5, 1]",
        ],
    );
}

#[test]
fn its_elements_are_checked() {
    for (name, body) in [
        ("early", "let a: Vec<Byte> = early(256);"),
        (
            "passed",
            "let v: Vec<integer> = [256]; let a: Vec<Byte> = passed(1, v);",
        ),
        ("holders", "let a: Vec<Many<Byte>> = holders(255);"),
    ] {
        let source = format!("{FUNCTIONS}#[test] entity A {{}}\nimpl A {{ process {{ {body} print!(\"reached\"); }} }}\n");
        let (text, passed) = run(name, &source);
        assert!(
            !passed && !text.lines().any(|line| line == "reached"),
            "{name}: {text}"
        );
        assert!(
            text.contains("value 256 is outside declared range 0..255"),
            "{name}: {text}"
        );
    }
}
