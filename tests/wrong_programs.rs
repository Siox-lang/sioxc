//! Programs that were accepted, or rejected, wrongly:
//!
//! - An entity instantiated inside a `process` was accepted and never
//!   elaborated (a `match` arm and a function already were E-P020).
//! - `[1, 20]` into `[unsigned<4>; 2]` stored 4: an array literal's elements
//!   skipped the constant-fit check a single value gets.
//! - `p = { .x = 3 }` warned that `y` keeps its default (W-P016), then failed
//!   with E-P017; the missing field now takes its default.
//! - A register clocked from two processes was accepted, last-wins (E-P014
//!   held only for combinational drivers): disjoint slices of an `unsigned`
//!   clobbered each other's half. Of a type with a `Resolve` the two are
//!   drivers that resolve, as in VHDL.

use std::process::Command;

fn compile(name: &str, source: &str, test: bool) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_wrong_programs_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    let binary = dir.join(name);
    std::fs::write(&file, source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
    command.args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")]);
    if test {
        command.arg("--test").arg(&file).arg("-o").arg(&binary);
    } else {
        command.args(["--emit", "metadata"]).arg(&file);
    }
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text, binary)
}

#[test]
fn an_entity_cannot_be_instantiated_in_a_process() {
    let (ok, text, _) = compile(
        "process",
        "module m;\nuse std::logic::Bit;\nentity A { a: Bit in }\nimpl A {}\n\
         entity E { a: Bit in }\nimpl E { p: process { let i: A = { .a = a }; } }\n",
        false,
    );
    assert!(
        !ok && text.contains("an entity cannot be instantiated in a process"),
        "{text}"
    );
}

#[test]
fn array_literal_elements_must_fit() {
    let program = |values: &str| {
        format!(
            "module m;\nuse std::bits::unsigned;\nentity E {{ y: [unsigned<4>; 2] out }}\n\
             impl E {{ y = [{values}]; }}\n"
        )
    };
    let (ok, text, _) = compile("unfit", &program("1, 20"), false);
    assert!(
        !ok && text.contains("`20` does not fit in unsigned<4>"),
        "{text}"
    );
    let (ok, text, _) = compile("fit", &program("1, 15"), false);
    assert!(ok, "{text}");
}

#[cfg(feature = "llvm")]
#[test]
fn a_partial_struct_literal_defaults_the_rest() {
    let (ok, text, binary) = compile(
        "partial",
        "module m;\nuse std::bits::unsigned;\nuse std::logic::Bit;\nenum K { A = 5, B = 9 }\n\
         struct P { pub x: unsigned<4>, pub y: Bit, pub k: K }\n\
         entity E { p: P out }\nimpl E { p = { .x = 3 }; }\n\
         #[test] entity T {}\nimpl T { let p: P; let e: E = { .p = p }; \
         check: process { await 1ns; print!(\"|{} {} {:?}\\n\", p.x, p.y, p.k); } }\n",
        true,
    );
    assert!(ok, "{text}");
    let output = Command::new(&binary).output().unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("|3 '0' A\n"), "{report}");
}

#[test]
fn a_register_clocked_from_two_processes_conflicts() {
    // Writers of separate halves do not conflict (tests/library/element_writers.rs).
    for (ty, contested) in [("Bit", "`E.v`"), ("[Bit; 8]", "`E.v[4]`")] {
        let body = if ty == "Bit" {
            "pa: process { if clk.rising() { v = a; } }\npb: process { if clk.rising() { v = a; } }"
        } else {
            "pa: process { if clk.rising() { v[4] = a; v[0] = a; } }\npb: process { if clk.rising() { v[7] = a; v[4] = a; } }"
        };
        let (ok, text, _) = compile(
            "clocked",
            &format!(
                "module m;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n\
                 entity E {{ clk: Bit in, a: Bit in, s: {ty} out }}\n\
                 impl E {{ let v: {ty};\n{body}\ns = v; }}\n"
            ),
            false,
        );
        assert!(
            !ok && text.contains("E-P014")
                && text.contains(&format!("{contested} is written by 2 processes"))
                && text.contains("only one source may drive"),
            "{ty}: {text}"
        );
    }
}

/// A test is a driver of what it declares, as a VHDL testbench is: two
/// processes of it, or a process beside an output of an instance, are two
/// sources of the name, which a type without `Resolve` does not have. The
/// last write stood, or the test's was lost against the instance.
#[cfg(feature = "llvm")]
#[test]
fn a_name_of_a_test_with_two_sources_conflicts() {
    for (name, body) in [
        (
            "x",
            "let x: integer = 0;\n\
             one: process { await 1ns; x = 1; }\n\
             two: process { await 2ns; x = 2; }",
        ),
        (
            "y",
            "let a: integer = 1; let y: integer = 0;\n\
             let u: Inc = { .a = a, .y = y };\n\
             process { await 1ns; y = 50; }",
        ),
        (
            "b",
            "let b: Bit = '0';\n\
             b = not b after 5ns;\n\
             process { await 20ns; b = '0'; }",
        ),
    ] {
        let (ok, text, _) = compile(
            "test_sources",
            &format!(
                "module m;\nuse std::logic::Bit;\n\
                 entity Inc {{ a: integer in, y: integer out }}\nimpl Inc {{ y = a + 1; }}\n\
                 #[test] entity T {{}}\nimpl T {{\n{body}\n}}\n"
            ),
            true,
        );
        assert!(
            !ok && text.contains("E-P014")
                && text.contains(&format!("`T.{name}` is driven by 2 conflicting sources")),
            "{name}: {text}"
        );
    }
}

/// Of a resolved type they are two drivers, as in VHDL: the element both
/// write resolves, and each holds between the edges. It was E-P014.
#[cfg(feature = "llvm")]
#[test]
fn a_resolved_register_clocked_from_two_processes_resolves() {
    let (ok, text, binary) = compile(
        "clocked_resolved",
        "module m;\nuse std::logic::Bit;\nuse std::bits::unsigned;\n\
         entity E { clk: Bit in, low: unsigned<5> in, s: unsigned<8> out }\n\
         impl E { let v: unsigned<8> = \"ZZZZZZZZ\";\n\
         pa: process { if clk.rising() { v[4..0] = low; } }\n\
         pb: process { if clk.rising() { v[7..4] = 2; } }\ns = v; }\n\
         #[test] entity T {}\nimpl T { let clk: Bit = '0'; let low: unsigned<5> = 1; let s: unsigned<8>;\n\
         let e: E = { .clk = clk, .low = low, .s = s };\n\
         check: process { await 1ns; clk = '1'; await 1ns; print!(\"|{} {}\", s, s[4]);\n\
         clk = '0'; low = 17; await 1ns; print!(\"|{}\", s[4]);\n\
         clk = '1'; await 1ns; print!(\"|{} {}\", s[4], s[0]); } }\n",
        true,
    );
    assert!(ok, "{text}");
    let output = Command::new(&binary).output().unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("|33 '0'\n|'0'\n|'X' '1'\n"), "{report}");
}
