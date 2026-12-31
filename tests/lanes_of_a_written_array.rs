//! A write of one element leaves the others as they are.
//!
//! Twelve `unsigned<8>` with their codes are six words. A write by an index put
//! a word in, and LLVM then read the codes of another element from that word:
//! an element nobody wrote became 255 (see `src/llvm/lanes.rs`).
#![cfg(feature = "llvm")]

use std::process::Command;

const SOURCE: &str = "module m; use std::logic::*; use std::bits::*;
entity Reg { d: unsigned<8> in, q: unsigned<8> out }
impl Reg { q = d; }
#[test] entity Rows {}
impl Rows {
  let at: integer = 0;
  let d: [unsigned<8>; N]; let q: [unsigned<8>; N];
  for i in 0..N - 1 { let u: Reg = { .d = d[i], .q = q[i] }; }
  process {
    await 1ns;
    d[at] = 1;
    await 1ns;
    for i in 0..N - 1 { print!(\"= {}\", q[i]); }
  }
}
";

#[test]
fn the_elements_beside_a_written_one_keep_their_value() {
    for elements in [5, 6, 10, 12, 20, 24] {
        let base = std::env::temp_dir().join(format!(
            "siox_lanes_of_a_written_array_{elements}_{}",
            std::process::id()
        ));
        let (file, binary) = (base.with_extension("siox"), base.with_extension("bin"));
        let source = SOURCE
            .replace("N - 1", &(elements - 1).to_string())
            .replace("; N]", &format!("; {elements}]"));
        std::fs::write(&file, source).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
            .arg("--test")
            .arg(&file)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&built.stderr);
        assert!(built.status.success(), "{errors}");
        let ran = Command::new(&binary).output().unwrap();
        std::fs::remove_file(file).unwrap();
        std::fs::remove_file(binary).unwrap();
        let text = String::from_utf8_lossy(&ran.stdout);
        let rows: Vec<&str> = (text.lines())
            .filter_map(|line| line.strip_prefix("= "))
            .collect();
        let mut expected = vec!["UUUUUUUU"; elements];
        expected[0] = "1";
        assert_eq!(rows, expected, "{elements} elements");
    }
}
