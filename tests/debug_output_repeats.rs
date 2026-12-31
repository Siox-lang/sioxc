//! A debug build of one program is the same however often it is made. What a
//! branch saved for the debugger was joined in the order of a hash table that
//! each run of the compiler seeds anew.
#![cfg(feature = "llvm")]

use std::process::Command;

const DIVISION: &str = "module app;
use std::float::*;

#[test] entity T {}
impl T {
    let a: float<32, 23> = float<32, 23>(6.0);
    let b: float<32, 23> = float<32, 23>(1.5);
    process {
        await 1ns;
        assert!(a / b == float<32, 23>(4.0));
    }
}
";

#[test]
fn a_debug_build_repeats() {
    let file = std::env::temp_dir().join(format!("siox_debug_repeats_{}.siox", std::process::id()));
    std::fs::write(&file, DIVISION).unwrap();
    let build = || {
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .args(["--test", "-g", "--emit", "llvm-ir"])
            .arg(&file)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(output.status.success(), "{errors}");
        output.stdout
    };
    let first = build();
    // Three of four differed when they did.
    for _ in 0..5 {
        assert!(build() == first, "two debug builds differ");
    }
}
