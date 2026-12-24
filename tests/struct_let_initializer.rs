//! A struct-typed `let` initializer is evaluated at elaboration, or reported.
//!
//! The values themselves are covered by `initial_values.rs` and the corpus
//! regression `named_struct_literal_test.siox`. What belongs here is the half a
//! running testbench cannot assert: that an initializer that is no constant is
//! *reported* rather than quietly zeroed, and that constants stay silent.

use std::process::Command;

fn diagnostics(name: &str, body: &str) -> String {
    let src = format!(
        "module m;\n\
         use std::bits::{{unsigned}};\n\
         struct Pair {{ pub a: unsigned<8>, pub b: unsigned<8> }}\n\
         fn make(v: unsigned<8>) -> Pair {{ return Pair {{ .a = v, .b = v + 1 }}; }}\n\
         fn branchy(v: unsigned<8>) -> Pair {{\n\
             if v == 0 {{ return Pair {{ .a = 1, .b = 1 }}; }}\n\
             return Pair {{ .a = 2, .b = 2 }};\n\
         }}\n\
         entity E {{ y: unsigned<8> out }}\n\
         impl E {{\n{body}\n}}\n"
    );
    let dir = std::env::temp_dir().join(format!("siox_structinit_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .args(["--emit", "metadata"])
        .arg(&file)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr)
}

#[test]
fn a_call_that_reads_a_signal_is_reported() {
    for (name, body) in [
        (
            "readscall",
            "    let v: unsigned<8> = 1;\n    let p: Pair = branchy(v);\n    y = p.a;",
        ),
        (
            "readsfield",
            "    let v: unsigned<8> = 1;\n    let p: Pair = { .a = 7, .b = v + 1 };\n    y = p.a;",
        ),
    ] {
        let out = diagnostics(name, body);
        assert!(
            out.contains("E-P021"),
            "an initializer that reads a signal should be reported, got:\n{out}"
        );
        assert!(
            out.contains("the initializer for `p` is not a constant"),
            "and name the local, got:\n{out}"
        );
    }
}

#[test]
fn a_call_that_branches_is_a_constant() {
    let out = diagnostics("branchy", "    let p: Pair = branchy(1);\n    y = p.a;");
    assert!(!out.contains("E-P021"), "got:\n{out}");
}

#[test]
fn a_copy_from_another_struct_is_reported() {
    // Reading another signal is not folding, even when that signal's own
    // power-on value is constant. The scalar spelling of exactly this is
    // already E-P021 (see the control below), and the struct spelling used to
    // power on at zero in every field instead.
    let out = diagnostics(
        "copy",
        "    let src: Pair = { .a = 4, .b = 5 };\n\
         \x20   let copy: Pair = src;\n\
         \x20   y = copy.a;",
    );
    assert!(
        out.contains("E-P021"),
        "a copy from another struct is not a constant, got:\n{out}"
    );
    assert!(
        out.contains("the initializer for `copy` is not a constant"),
        "and names the local, got:\n{out}"
    );
}

#[test]
fn the_scalar_rule_it_mirrors_still_holds() {
    // The control the struct rule is derived from: if this ever stops being an
    // error, the struct behaviour above is no longer consistent with it and
    // should be revisited rather than left to drift.
    let out = diagnostics(
        "scalarcopy",
        "    let a: unsigned<8> = 5;\n\
         \x20   let b: unsigned<8> = a;\n\
         \x20   y = b;",
    );
    assert!(
        out.contains("E-P021"),
        "a scalar copy from a constant local is still not a constant, got:\n{out}"
    );
}

#[test]
fn a_foldable_call_is_not_reported() {
    // The control in the other direction: the fix must not have turned every
    // struct initializer into an error.
    let out = diagnostics("foldable", "    let p: Pair = make(6);\n    y = p.a;");
    assert!(
        !out.contains("E-P021"),
        "a foldable call must still be an initializer, got:\n{out}"
    );
}

#[test]
fn a_default_construction_stays_silent() {
    // `Pair::default()` and `Pair()` resolve to no declared function at all. Their
    // all-zero result is the structural default and is correct, so neither may
    // be mistaken for a body this cannot fold.
    for (name, body) in [
        (
            "defaultcall",
            "    let p: Pair = Pair::default();\n    y = p.a;",
        ),
        ("tycall", "    let p: Pair = Pair();\n    y = p.a;"),
    ] {
        let out = diagnostics(name, body);
        assert!(
            !out.contains("E-P021"),
            "a default construction is not an unfoldable call, got:\n{out}"
        );
    }
}

#[test]
fn a_struct_literal_initializer_stays_silent() {
    // The long-standing spelling, which the new branch must not intercept.
    let out = diagnostics(
        "literal",
        "    let p: Pair = { .a = 6, .b = 7 };\n    y = p.a;",
    );
    assert!(
        !out.contains("E-P021"),
        "a struct literal is a constant initializer, got:\n{out}"
    );
}
