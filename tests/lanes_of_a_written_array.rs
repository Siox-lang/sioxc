//! A write of one element leaves the others as they are.
//!
//! Twelve `unsigned<8>` with their codes are six words. A write by an index put
//! a word in, and LLVM then read the codes of another element from that word:
//! an element nobody wrote became 255 (see `src/llvm/lanes.rs`).
//!
//! LLVM did so only where it found the index and the compiler had not: a
//! signal that keeps its first value. An index that the compiler knows is not
//! written by its lane, and one known only as the test runs is no place to
//! read from. So the values are checked for both kinds of signal, and the
//! code for the shape that LLVM misreads, which does not depend on the index.
#![cfg(feature = "llvm")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// `FIRST` is the first value of `at`, and `WRITTEN` the places it then gets.
const ROWS: &str = "module m; use std::logic::*; use std::bits::*;
entity Reg { d: unsigned<8> in, q: unsigned<8> out }
impl Reg { q = d; }
#[test] entity Rows {}
impl Rows {
  let at: integer = FIRST;
  let d: [unsigned<8>; COUNT]; let q: [unsigned<8>; COUNT];
  for i in 0..LAST { let u: Reg = { .d = d[i], .q = q[i] }; }
  process {
    await 1ns;
    WRITTEN
    await 1ns;
    for i in 0..LAST { print!(\"= {}\", q[i]); }
  }
}
";

fn rows(elements: usize, first: usize, written: &str) -> String {
    ROWS.replace("COUNT", &elements.to_string())
        .replace("LAST", &(elements - 1).to_string())
        .replace("FIRST", &first.to_string())
        .replace("WRITTEN", written)
}

fn base(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "siox_lanes_of_a_written_array_{name}_{}",
        std::process::id()
    ))
}

fn compile(name: &str, source: &str, options: &[&str], out: &Path) {
    let file = base(name).with_extension("siox");
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(options)
        .arg(&file)
        .arg("-o")
        .arg(out)
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{name}: {errors}");
}

/// The elements at `places` of `elements` are 1, and nobody wrote the others.
fn check(name: &str, source: &str, elements: usize, places: &[usize]) {
    let binary = base(name).with_extension("bin");
    compile(name, source, &["--test"], &binary);
    let ran = Command::new(&binary).output().unwrap();
    std::fs::remove_file(binary).unwrap();
    let text = String::from_utf8_lossy(&ran.stdout);
    let rows: Vec<&str> = (text.lines())
        .filter_map(|line| line.strip_prefix("= "))
        .collect();
    let mut expected = vec!["UUUUUUUU"; elements];
    for &place in places {
        expected[place] = "1";
    }
    assert_eq!(rows, expected, "{name}");
}

#[test]
fn the_elements_beside_a_written_one_keep_their_value() {
    for elements in [5, 6, 10, 12, 20, 24] {
        for at in [0, 1] {
            let source = rows(elements, at, "d[at] = 1;");
            check(&format!("found_{elements}_{at}"), &source, elements, &[at]);
        }
    }
}

#[test]
fn so_do_those_beside_ones_written_as_the_test_runs() {
    for elements in [6, 12, 24] {
        let places = [elements - 1, 0, 2];
        let written = format!("for k in {places:?} {{ at = k; await 1ns; d[at] = 1; }}");
        let source = rows(elements, 1, &written);
        check(&format!("run_{elements}"), &source, elements, &places);
    }
}

/// The casts to a number of a vector of words that one was put in, of a
/// number of words that is no power of two.
fn misread(ir: &str) -> Vec<&str> {
    let put_in: Vec<&str> = (ir.lines())
        .filter_map(|line| line.trim().split_once(" = insertelement "))
        .map(|(name, _)| name)
        .collect();
    (ir.lines())
        .filter(|line| {
            let Some((_, cast)) = line.split_once(" = bitcast <") else {
                return false;
            };
            let (count, rest) = cast.split_once(" x i64> ").unwrap_or(("1", cast));
            let (vector, to) = rest.split_once(" to ").unwrap_or((rest, "<"));
            let count: usize = count.parse().unwrap();
            !to.starts_with('<') && !count.is_power_of_two() && put_in.contains(&vector)
        })
        .collect()
}

#[test]
fn no_number_is_read_from_such_a_vector_of_words() {
    // `sx_set_word` puts a word in a signal of the design.
    let design = "module m; use std::logic::*; use std::bits::*;
pub entity Wide { d: unsigned<384> in, q: unsigned<384> out }
impl Wide { q = d; }
";
    let written = "for k in [3, 0] { at = k; await 1ns; d[at] = 1; }";
    for (name, source, options) in [
        ("ir_design", design.to_string(), &[][..]),
        ("ir_found", rows(12, 0, "d[at] = 1;"), &["--test"]),
        ("ir_run", rows(12, 1, written), &["--test"]),
    ] {
        let out = base(name).with_extension("ll");
        let options = [options, &["--emit", "llvm-ir"]].concat();
        compile(name, &source, &options, &out);
        let ir = std::fs::read_to_string(&out).unwrap();
        std::fs::remove_file(out).unwrap();
        if cfg!(not(feature = "bitpack")) {
            assert!(ir.contains(" = insertelement <6 x i64>"), "{name}");
        }
        assert_eq!(misread(&ir), Vec::<&str>::new(), "{name}");
    }
}
