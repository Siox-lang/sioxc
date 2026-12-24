//! Signed and wide packed constants mean one thing everywhere: the checker
//! and elaboration fold them through the shared evaluator at their declared
//! width, IR lowering stores the same value, and the native run computes the
//! same result from the same expression at runtime (compiler-foundations §3).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_sgc_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("input.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test.bin")),
    );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    (dir, compilation)
}

/// The instance names elaboration placed under the first `entity` instance.
fn children(compilation: &Compilation, entity: &str) -> Vec<String> {
    let hierarchy = compilation.hierarchy.as_ref().unwrap();
    let parent = hierarchy
        .instances
        .iter()
        .find(|instance| instance.entity == entity)
        .unwrap_or_else(|| panic!("{entity} instance"));
    parent
        .children
        .iter()
        .map(|child| hierarchy.instances[child.0 as usize].name.clone())
        .collect()
}

/// Run the test binary and return its printed lines.
fn run(dir: &std::path::Path) -> Vec<String> {
    let output = std::process::Command::new(dir.join("test.bin"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
    stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Each `name runtime folded` line printed both values equal to `expected`.
fn assert_pairs(lines: &[String], expected: &[(&str, &str)]) {
    for (name, value) in expected {
        let line = lines
            .iter()
            .find(|line| line.split(' ').next() == Some(name))
            .unwrap_or_else(|| panic!("no `{name}` line in {lines:?}"));
        let values: Vec<&str> = line.split(' ').skip(1).collect();
        assert!(
            !values.is_empty() && values.iter().all(|v| v == value),
            "{name}: expected {value}, printed {line}"
        );
    }
}

const SIGNED: &str = r#"module signed_constant_parity;

use std::bits::{unsigned, signed};

pub const SA: signed<8> = -100;
pub const SB: signed<8> = 3;
pub const SMUL: signed<8> = SA * SB;
pub const SDIV: signed<8> = SA / SB;
pub const SREM: signed<8> = SA % SB;
pub const SSHR: signed<8> = SA >> 2;
pub const SSHR9: signed<8> = SA >> 9;
pub const SSHL: signed<8> = SB << 6;
pub const SNEG: signed<8> = -SA;
pub const SMIN: signed<8> = -128;
pub const SNEGMIN: signed<8> = -SMIN;
pub const SOVF: signed<8> = 127 + 1;
pub const SBIG: signed<8> = 200;
pub const SAND: signed<8> = SA and 0x0F;
pub const SSUB: signed<8> = SB - SA;
pub const LANES: signed<8> = SNEG / 20;
pub const HI: signed<8> = SB + 4;
pub const LO: signed<8> = SB - 3;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { neg: Bit out, mul: Bit out, shr: Bit out, ovf: Bit out, lt: Bit out }
impl Top {
    if SA < 0 { let c_neg: Leaf = {}; neg = c_neg.val; } else { neg = '0'; }
    if SMUL == -44 { let c_mul: Leaf = {}; mul = c_mul.val; } else { mul = '0'; }
    if SSHR9 == -1 { let c_shr: Leaf = {}; shr = c_shr.val; } else { shr = '0'; }
    if SOVF < SMIN + 1 { let c_ovf: Leaf = {}; ovf = c_ovf.val; } else { ovf = '0'; }
    if SDIV < SREM { let c_lt: Leaf = {}; lt = c_lt.val; } else { lt = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let neg: Bit; let mul: Bit; let shr: Bit; let ovf: Bit; let lt: Bit;
    let top: Top = { .neg = neg, .mul = mul, .shr = shr, .ovf = ovf, .lt = lt };
    let sa: signed<8> = SA;
    let sb: signed<8> = SB;
    let smin: signed<8> = SMIN;
    let lanes: [Bit; LANES];
    let ranged: [Logic; HI..LO];
    process {
        await 1ns;
        print!("gen {}{}{}{}{}\n", neg, mul, shr, ovf, lt);
        print!("mul {} {}\n", sa * sb, SMUL);
        print!("div {} {}\n", sa / sb, SDIV);
        print!("rem {} {}\n", sa % sb, SREM);
        print!("shr {} {}\n", sa >> 2, SSHR);
        print!("shr9 {} {}\n", sa >> 9, SSHR9);
        print!("shl {} {}\n", sb << 6, SSHL);
        print!("neg {} {}\n", -sa, SNEG);
        print!("negmin {} {}\n", -smin, SNEGMIN);
        print!("ovf {} {}\n", smin, SOVF);
        print!("big {}\n", SBIG);
        print!("and {} {}\n", sa and 0x0F, SAND);
        print!("sub {} {}\n", sb - sa, SSUB);
        print!("lt {} {}\n", sa < sb, SA < SB);
        print!("lanes {} {}\n", lanes::length, LANES);
        print!("ranged {} {}\n", ranged::left, ranged::right);
    }
}
"#;

#[test]
fn signed_constants_fold_at_their_width_in_every_stage() {
    let (dir, compilation) = compile("signed", SIGNED);

    // Elaboration took each branch the signed values select.
    let placed = children(&compilation, "Top");
    for name in ["c_neg", "c_mul", "c_shr", "c_ovf", "c_lt"] {
        assert!(placed.iter().any(|child| child == name), "{placed:?}");
    }

    // The checker's shapes from signed widths and bounds.
    let design = compilation.design.as_ref().unwrap();
    for (name, len, low) in [("lanes", 5, 0), ("ranged", 8, 0)] {
        let storage = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == name)
            .unwrap_or_else(|| panic!("storage {name}"));
        match storage.ty.as_ref() {
            Some(siox::types::Ty::Array { len: l, low: o, .. }) => {
                assert_eq!((*l, *o), (len, low), "checker shape of {name}")
            }
            other => panic!("{name}: {other:?}"),
        }
    }

    // Lowering took the same branches, and every folded constant is the
    // value its expression computes at runtime.
    let lines = run(&dir);
    assert_pairs(
        &lines,
        &[
            ("gen", "'1''1''1''1''1'"),
            ("mul", "-44"),
            ("div", "-33"),
            ("rem", "-1"),
            ("shr", "-25"),
            ("shr9", "-1"),
            ("shl", "-64"),
            ("neg", "100"),
            ("negmin", "-128"),
            ("ovf", "-128"),
            ("big", "-56"),
            ("and", "12"),
            ("sub", "103"),
            ("lt", "true"),
            ("lanes", "5"),
        ],
    );
    assert!(lines.iter().any(|line| line == "ranged 7 0"), "{lines:?}");
}

const WIDE: &str = r#"module wide_constant_parity;

use std::bits::{unsigned, signed};

pub const U63: unsigned<64> = 0x8000_0000_0000_0000;
pub const U64MAX: unsigned<64> = 0xFFFF_FFFF_FFFF_FFFF;
pub const U64W: unsigned<64> = U64MAX + 1;
pub const U65: unsigned<65> = 0x1_0000_0000_0000_0000;
pub const U65M: unsigned<65> = U65 - 1;
pub const U127: unsigned<128> = 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
pub const U128TOP: unsigned<128> = 0x8000_0000_0000_0000_0000_0000_0000_0001;
pub const U200: unsigned<200> = 1 << 150;
pub const U200S: unsigned<200> = U200 + 5;
pub const S64MAX: signed<64> = 9223372036854775807;
pub const S64MIN: signed<64> = -9223372036854775808;
pub const S64W: signed<64> = S64MAX + 1;
pub const S65: signed<65> = -18446744073709551616;
pub const S65P: signed<65> = 18446744073709551615;
pub const S128: signed<128> = -1;
pub const S128MIN: signed<128> = -170141183460469231731687303715884105728;
pub const S128MAX: signed<128> = 170141183460469231731687303715884105727;
pub const S128W: signed<128> = S128MAX + 1;
pub const S200: signed<200> = -5;
pub const I63: integer = 9223372036854775807;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { a: Bit out, b: Bit out, c: Bit out, d: Bit out, e: Bit out,
             f: Bit out, g: Bit out, h: Bit out, i: Bit out, j: Bit out }
impl Top {
    if U63 == 0x8000_0000_0000_0000 { let c_a: Leaf = {}; a = c_a.val; } else { a = '0'; }
    if U65 > U64MAX { let c_b: Leaf = {}; b = c_b.val; } else { b = '0'; }
    if U65M == U64MAX { let c_c: Leaf = {}; c = c_c.val; } else { c = '0'; }
    if U64W == 0 { let c_d: Leaf = {}; d = c_d.val; } else { d = '0'; }
    if S64MIN < 0 { let c_e: Leaf = {}; e = c_e.val; } else { e = '0'; }
    if S65 < S64MIN { let c_f: Leaf = {}; f = c_f.val; } else { f = '0'; }
    if S64W == S64MIN { let c_g: Leaf = {}; g = c_g.val; } else { g = '0'; }
    if U127 > U65 { let c_h: Leaf = {}; h = c_h.val; } else { h = '0'; }
    if I63 > 0 { let c_i: Leaf = {}; i = c_i.val; } else { i = '0'; }
    // A literal past `i64` is a number, not a wrapped native word.
    if 0x8000_0000_0000_0000 > 0 { let c_j: Leaf = {}; j = c_j.val; } else { j = '0'; }
}

#[test] entity Probe {}
impl Probe {
    let a: Bit; let b: Bit; let c: Bit; let d: Bit; let e: Bit;
    let f: Bit; let g: Bit; let h: Bit; let i: Bit; let j: Bit;
    let top: Top = { .a = a, .b = b, .c = c, .d = d, .e = e,
                     .f = f, .g = g, .h = h, .i = i, .j = j };
    let u63: unsigned<64> = U63;
    let u64max: unsigned<64> = U64MAX;
    let u65: unsigned<65> = U65;
    let u200: unsigned<200> = 1;
    let s64max: signed<64> = S64MAX;
    let s65: signed<65> = S65;
    let s128: signed<128> = 170141183460469231731687303715884105727;
    process {
        await 1ns;
        print!("gen {}{}{}{}{}{}{}{}{}{}\n", a, b, c, d, e, f, g, h, i, j);
        print!("u63 {} {}\n", u63, U63);
        print!("u64max {} {}\n", u64max, U64MAX);
        print!("u64w {} {}\n", u64max + 1, U64W);
        print!("u65 {} {}\n", u65, U65);
        print!("u65m {} {}\n", u65 - 1, U65M);
        print!("u127 {}\n", U127);
        print!("u128top {}\n", U128TOP);
        print!("u200 {} {}\n", u200 << 150, U200);
        print!("u200s {} {}\n", (u200 << 150) + 5, U200S);
        print!("s64max {} {}\n", s64max, S64MAX);
        print!("s64min {}\n", S64MIN);
        print!("s64w {} {}\n", s64max + 1, S64W);
        print!("s65 {} {}\n", s65, S65);
        print!("s65p {}\n", S65P);
        print!("s128 {}\n", S128);
        print!("s128min {}\n", S128MIN);
        print!("s128w {} {}\n", s128 + 1, S128W);
        print!("s200 {}\n", S200);
        print!("i63 {}\n", I63);
    }
}
"#;

#[test]
fn wide_constants_agree_across_the_word_boundaries() {
    let (dir, compilation) = compile("wide", WIDE);
    let placed = children(&compilation, "Top");
    for name in [
        "c_a", "c_b", "c_c", "c_d", "c_e", "c_f", "c_g", "c_h", "c_i", "c_j",
    ] {
        assert!(placed.iter().any(|child| child == name), "{placed:?}");
    }
    let lines = run(&dir);
    assert_pairs(
        &lines,
        &[
            ("gen", "'1''1''1''1''1''1''1''1''1''1'"),
            ("u63", "9223372036854775808"),
            ("u64max", "18446744073709551615"),
            ("u64w", "0"),
            ("u65", "18446744073709551616"),
            ("u65m", "18446744073709551615"),
            ("u127", "170141183460469231731687303715884105727"),
            ("u128top", "170141183460469231731687303715884105729"),
            ("u200", "1427247692705959881058285969449495136382746624"),
            ("u200s", "1427247692705959881058285969449495136382746629"),
            ("s64max", "9223372036854775807"),
            ("s64min", "-9223372036854775808"),
            ("s64w", "-9223372036854775808"),
            ("s65", "-18446744073709551616"),
            ("s65p", "18446744073709551615"),
            ("s128", "-1"),
            ("s128min", "-170141183460469231731687303715884105728"),
            ("s128w", "-170141183460469231731687303715884105728"),
            ("s200", "-5"),
            ("i63", "9223372036854775807"),
        ],
    );
}
