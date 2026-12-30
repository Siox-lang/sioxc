//! A number pattern does not take a vector with an unknown element, in the
//! forms VHDL's `case` has no counterpart for. `tests/mirror/logic_match_unknown`
//! has the others.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// The lines a testbench prints, without the quotes of its characters.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir =
        std::env::temp_dir().join(format!("siox_match_unknown_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test")),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = Command::new(dir.join("test")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {text}");
    let lines = text.lines().filter_map(|line| line.strip_prefix("| "));
    lines.map(|line| line.replace('\'', "")).collect()
}

const SOURCE: &str = r#"module m;
use std::bits::unsigned;
const K: unsigned<4> = "1X0Z";
const J: integer = match K { 8 => 8, _ => 1 };
struct Pair { pub u: unsigned<4>, pub n: integer }
fn pick(b: unsigned<2>) -> integer { return match b { 0 => 0, 1 => 1, 2 => 2, 3 => 3 }; }
#[test] entity T {}
impl T { process {
    let l: unsigned<4> = "1X0Z"; let low: unsigned<4> = 1; let high: unsigned<4> = 9;
    let p: Pair; let a: [unsigned<4>; 2]; let two: unsigned<2>;
    match K { 8 => { print!("| constant taken"); } _ => { print!("| constant {}", J); } }
    match p.u { 0 => { print!("| field taken"); } _ => { print!("| field"); } }
    match a[1] { 0 | 3 => { print!("| element taken"); } _ => { print!("| element"); } }
    match l[3..2] { 2 => { print!("| slice taken"); } _ => { print!("| slice"); } }
    match l[3..3] { 1 => { print!("| known slice"); } _ => { print!("| known slice missed"); } }
    match l { 0..15 => { print!("| range taken"); } _ => { print!("| range"); } }
    match l { low..high => { print!("| bounds taken"); } _ => { print!("| bounds"); } }
    match (l, p.u) { (8, 0) => { print!("| tuple taken"); } _ => { print!("| tuple"); } }
    match two { 0 => { print!("| last 0"); } 1 => { print!("| last 1"); } 2 => { print!("| last 2"); } 3 => { print!("| last {}", pick(two)); } }
    match two { 0 => { print!("| none taken"); } 1 => { print!("| none taken"); } }
    print!("| end");
} }
"#;

/// Without an arm for anything, patterns that cover every number leave the
/// last arm for the rest, in a statement as in a value.
#[test]
fn a_number_pattern_does_not_take_an_unknown_element() {
    let expected = [
        "constant 1",
        "field",
        "element",
        "slice",
        "known slice",
        "range",
        "bounds",
        "tuple",
        "last 3",
        "end",
    ];
    assert_eq!(run("forms", SOURCE), expected);
}
