//! An element of a few bits is stored in the one or two words it is in, not by writing its
//! whole array, and its neighbours stay as they are, also across the edge of a word.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Elements of 1, 3, 4 and 9 bits; those of 3 and 9 cross words, and the 43 of 3 bits end
/// one bit into a word.
const SOURCE: &str = "module narrow;
use std::logic::Logic;
use std::bits::unsigned;
enum Step { A, B, C, D, E }
fn step(n: integer) -> Step {
    return match n % 5 { 0 => Step::A, 1 => Step::B, 2 => Step::C, 3 => Step::D, _ => Step::E };
}
#[test] entity InProcess {}
impl InProcess { process {
    let bits: [Bool; 130]; let steps: [Step; 43]; let logic: [Logic; 33]; let words: [unsigned<9>; 15];
    for round in 0..7 {
        for i in 0..129 { bits[i] = (i + round) % 3 == 0; }
        for i in 0..42 { steps[i] = step(i + round); }
        for i in 0..32 { logic[i] = if (i + round) % 2 == 0 { '1' } else { '0' }; }
        for i in 0..14 { words[i] = 511 - i - round; }
        for i in 0..129 { assert!(bits[i] == ((i + round) % 3 == 0), \"bit\"); }
        for i in 0..42 { assert!(steps[i] == step(i + round), \"step\"); }
        for i in 0..32 { let level: Logic = if (i + round) % 2 == 0 { '1' } else { '0' }; assert!(logic[i] == level, \"logic\"); }
        for i in 0..14 { assert!(words[i] == 511 - i - round, \"word\"); }
    }
    // One alone, between others that stay.
    for i in 0..42 {
        let all: [Step; 43];
        for k in 0..42 { all[k] = Step::E; }
        all[i] = Step::B;
        for k in 0..42 { assert!(all[k] == if k == i { Step::B } else { Step::E }, \"alone\"); }
    }
} }
#[test] entity InState {}
impl InState { let steps: [Step; 43]; process {
    for round in 0..7 {
        for i in 0..42 { steps[i] = step(i + round); } await 0ns;
        for i in 0..42 { assert!(steps[i] == step(i + round), \"kept\"); }
        await 1ns;
        for i in 0..42 { assert!(steps[i] == step(i + round), \"after\"); }
    }
} }
";

#[test]
fn a_narrow_element_is_stored_alone() {
    let directory = std::env::temp_dir().join(format!("siox_narrow_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("narrow.siox"), SOURCE).unwrap();
    let sioxc = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["narrow.siox", "--test"])
            .args(arguments)
            .current_dir(&directory)
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(output.status.success(), "{text}");
        text
    };
    for debug in [&[][..], &["-g"]] {
        sioxc(&[debug, &["-o", "narrow"]].concat());
        let output = Command::new(directory.join("narrow")).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
    }
    let code = sioxc(&["--emit", "llvm-ir"]);
    std::fs::remove_dir_all(&directory).unwrap();
    // The width of each array.
    for width in [129, 130, 132, 135] {
        let whole = format!("store i{width} %");
        assert!(!code.contains(&whole), "{whole}");
    }
}
