//! `integer(v)` of a vector that holds a metavalue is 0, as numeric_std's
//! `to_integer` (the mirror pair `logic_to_integer_metavalue` holds that
//! against NVC). A vector that cannot hold one does not pay for the rule: no
//! test of its elements is emitted where its number is read.

#![cfg(feature = "llvm")]

use std::process::Command;

fn llvm_ir(name: &str, body: &str) -> String {
    let source = format!(
        "module m;\nuse std::bits::{{unsigned, signed}};\n#[test] entity T {{}}\nimpl T {{\n    \
         process {{\n{body}\n    }}\n}}\n"
    );
    let dir = std::env::temp_dir().join(format!("siox_metanum_{name}_{}", std::process::id()));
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
fn a_vector_of_numbers_alone_reads_its_number_untested() {
    let text = llvm_ir(
        "binary",
        "        let a: unsigned<8> = 200; let s: signed<8> = -3; let n: integer = 300;\n        \
         await 1ns;\n        n = integer(a) + integer(s);\n        print!(\"{}\", n);",
    );
    assert!(!text.contains("pv.number.known"), "{text}");
}

#[test]
fn a_vector_that_may_hold_a_metavalue_is_tested_where_its_number_is_read() {
    let text = llvm_ir(
        "meta",
        "        let a: unsigned<8> = \"0000X001\"; let s: signed<8> = \"1Z000000\"; let n: integer = 300;\n        \
         await 1ns;\n        n = integer(a) + integer(s);\n        print!(\"{}\", n);",
    );
    assert!(text.matches("pv.number.known").count() >= 2, "{text}");
}
