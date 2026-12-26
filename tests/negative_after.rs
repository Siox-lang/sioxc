//! A delayed write with a negative delay is an error where the assignment is
//! made, as in VHDL (the mirror pair `waits_negative_after` holds that against
//! NVC). Only a delay computed at run time can be negative, so a literal one
//! does not pay for the test.

#![cfg(feature = "llvm")]

use std::process::Command;

fn llvm_ir(name: &str, body: &str) -> String {
    let source = format!(
        "module m;\nuse std::sim::time;\n#[test] entity T {{}}\nimpl T {{\n    \
         let x: integer = 0;\n    process {{\n{body}\n    }}\n}}\n"
    );
    let dir = std::env::temp_dir().join(format!("siox_negafter_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.siox");
    std::fs::write(&file, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--test", "--emit", "llvm-ir"])
        .arg(&file)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
    let _ = std::fs::remove_dir_all(dir);
    text
}

#[test]
fn a_literal_delay_is_scheduled_untested() {
    let text = llvm_ir("literal", "        await 1ns;\n        x = 1 after 2ns;");
    assert!(text.contains("@sx_runtime_schedule("), "{text}");
    assert!(!text.contains("sx_runtime_schedule_signed"), "{text}");
}

#[test]
fn a_computed_delay_is_tested_and_the_process_leaves_when_it_is_refused() {
    let text = llvm_ir(
        "computed",
        "        let a: time = 3ns; let b: time = 1ns;\n        await 1ns;\n        \
         x = 1 after b - a;\n        print!(\"after\");",
    );
    let call = text
        .find("call void @sx_runtime_schedule_signed(")
        .expect(&text);
    let rest = &text[call..];
    let left = rest.find("pv.read.failed").expect(&text);
    let print = rest.find("@sx_runtime_print").expect(&text);
    assert!(left < print, "{text}");
}
