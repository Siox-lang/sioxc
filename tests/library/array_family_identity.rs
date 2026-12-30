#![cfg(feature = "llvm")]
//! An array family is a declaration identity, and its numeric meaning comes
//! from the lang role std registers for it, never from its spelling: a user
//! namesake of `signed` is an ordinary family, a renamed import of std's is
//! std's, and std's `signed` under another name keeps its numeric meaning.

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use std::path::{Path, PathBuf};

/// A user `signed` that is not std's: its only behaviour is its own impls,
/// whose kernel `<` compares words that carry no sign.
const USER_WORDS: &str = "module words;
use std::logic::Logic;
#[vector] pub struct signed([Logic]);
impl Ord<signed> for signed {
    fn lt(rhs: signed) -> Bool { return self < rhs; }
    fn le(rhs: signed) -> Bool { return self <= rhs; }
}
";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "siox_array_family_identity_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile(dir: &Path, std: &Path, source: &str, emit: Emit) -> Compilation {
    std::fs::write(dir.join("words.siox"), USER_WORDS).unwrap();
    Compiler::new(std).compile(
        CompileRequest::new(SourceInput::memory(dir.join("input.siox"), source), emit)
            .with_output(dir.join("test")),
    )
}

/// Build and run a test executable; its standard output.
fn run(name: &str, std: &Path, source: &str) -> String {
    let dir = scratch(name);
    let compilation = compile(&dir, std, source, Emit::TestExecutable);
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(dir.join("test"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(dir).unwrap();
    stdout
}

/// The checker's error messages for a source, built no further.
fn errors(name: &str, source: &str) -> Vec<String> {
    let dir = scratch(name);
    let compilation = compile(&dir, &std_dir(), source, Emit::Metadata);
    std::fs::remove_dir_all(dir).unwrap();
    compilation
        .diagnostics
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == siox::diag::Severity::Error)
        .map(|diagnostic| diagnostic.message.clone())
        .collect()
}

fn std_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

#[test]
fn a_user_namesake_of_signed_keeps_its_own_semantics() {
    let report = run(
        "namesake",
        &std_dir(),
        "module probe;
use S = std::bits::signed;
use W = words::signed;
use std::logic::Bit;
entity Cmp { a: W<8> in, b: W<8> in, sa: S<8> in, sb: S<8> in, q: [Bit; 2] out }
impl Cmp {
    q[0] = if a < b { '1' } else { '0' };
    q[1] = if sa < sb { '1' } else { '0' };
}
#[test] entity T {}
impl T {
    let a: W<8> = 255; let b: W<8> = 1;
    let sa: S<8> = -1; let sb: S<8> = 1;
    let e: Cmp = { .a = a, .b = b, .sa = sa, .sb = sb };
    check: process {
        await 1ns;
        let hq: [Bit; 2] = e.q;
        print!(\"|TB {} {} {} {}\", a < b, sa < sb, a, sa);
        print!(\"|HW {}{}\", hq[0], hq[1]);
    }
}
",
    );
    // The namesake's words carry no sign: 255 is not below 1, and, being a
    // plain logic vector, prints its symbols rather than a number.
    assert!(report.contains("|TB false true 11111111 -1"), "{report}");
    assert!(report.contains("|HW '0''1'"), "{report}");
}

#[test]
fn checker_rules_follow_the_std_role_not_the_name() {
    // A one-bit std `signed` holds only its sign; the namesake has no such rule.
    let one_bit = errors(
        "one_bit",
        "module probe; use W = words::signed;
         fn f() { let x: W<1> = 0; let y: std::bits::signed<1> = 0; }",
    );
    assert_eq!(
        one_bit
            .iter()
            .filter(|message| message.contains("one-bit `signed`"))
            .count(),
        1,
        "{one_bit:?}"
    );
    // std's words promote to a common type (spec 3.17); the namesake is not
    // on the numeric ladder, so mixing it with std's is not a promotion.
    let promoted = errors(
        "promoted",
        "module probe; use S = std::bits::signed; use U = std::bits::unsigned;
         fn f(sa: S<8>, ua: U<8>) -> S<9> { return sa + ua; }",
    );
    assert!(promoted.is_empty(), "{promoted:?}");
    let namesake = errors(
        "not_promoted",
        "module probe; use S = std::bits::signed; use W = words::signed;
         fn f(sa: S<8>, wa: W<8>) -> S<9> { return sa + wa; }",
    );
    assert!(!namesake.is_empty(), "the namesake must not promote");
}

#[test]
fn renamed_imports_of_std_families_are_the_same_families() {
    let report = run(
        "renamed",
        &std_dir(),
        "module probe;
use U = std::bits::unsigned;
use S = std::bits::signed;
#[test] entity T {}
impl T {
    check: process {
        let u: U<8> = 250;
        let wrapped: U<8> = u + 10;
        let plain: std::bits::unsigned<8> = wrapped;
        let s: S<8> = -3;
        let wide: S<16> = resize(s, 16);
        let mixed: S<9> = s + u;
        print!(\"|R {} {} {} {} {}\", wrapped, plain == wrapped, wide, mixed, s < S<8>(1));
        await 1ns;
    }
}
",
    );
    assert!(report.contains("|R 4 true -3 247 true"), "{report}");
}

/// Copy a directory tree, renaming the std family `signed` to `twos`
/// everywhere it is a whole word.
fn copy_renaming(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_renaming(&entry.path(), &target);
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap();
        let mut renamed = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(at) = rest.find("signed") {
            let before = rest[..at].chars().next_back();
            let after = rest[at + "signed".len()..].chars().next();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            renamed.push_str(&rest[..at]);
            renamed.push_str(if word(before) || word(after) {
                "signed"
            } else {
                "twos"
            });
            rest = &rest[at + "signed".len()..];
        }
        renamed.push_str(rest);
        std::fs::write(target, renamed).unwrap();
    }
}

#[test]
fn a_renamed_std_family_keeps_its_numeric_role() {
    let renamed_std = scratch("renamed_std").join("std");
    copy_renaming(&std_dir(), &renamed_std);
    let bits = std::fs::read_to_string(renamed_std.join("bits.siox")).unwrap();
    assert!(bits.contains("attr lang for twos = \"signed_word\";"));
    assert!(!bits.contains("pub struct signed"));
    let report = run(
        "renamed_role",
        &renamed_std,
        "module probe;
use T = std::bits::twos;
use U = std::bits::unsigned;
use std::logic::Bit;
entity Ext { a: T<8> in, y: T<16> out, q: Bit out }
impl Ext {
    y = resize(a, 16);
    q = if a < T<8>(1) { '1' } else { '0' };
}
#[test] entity Probe {}
impl Probe {
    let a: T<8> = -3;
    let e: Ext = { .a = a };
    check: process {
        let wide: T<16> = resize(a, 16);
        let u: U<8> = 250;
        let mixed: T<9> = a + u;
        await 1ns;
        let hy: T<16> = e.y;
        print!(\"|N {} {} {} {} {}\", a, wide, mixed, hy, e.q);
    }
}
",
    );
    std::fs::remove_dir_all(renamed_std.parent().unwrap()).unwrap();
    assert!(report.contains("|N -3 -3 247 -3 '1'"), "{report}");
}
