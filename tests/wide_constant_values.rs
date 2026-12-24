//! Packed constants wider than 128 bits fold exactly in the shared
//! evaluator: the checker's shapes, elaboration's generate branches and IR
//! lowering all read the same number, and the native run computes the same
//! value from the same expression at runtime (compiler-foundations §3).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_wval_{name}_{}", std::process::id()));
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
            values.len() == 2 && values.iter().all(|v| v == value),
            "{name}: expected {value} twice, printed {line}"
        );
    }
}

const WIDE: &str = r#"module wide_constant_values;

use std::bits::{unsigned, signed};

pub const U129A: unsigned<129> = 1 << 128;
pub const U129B: unsigned<129> = U129A + U129A - 1;
pub const U129W: unsigned<129> = U129B + 2;
pub const U200A: unsigned<200> = (1 << 199) + 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF;
pub const U200M: unsigned<200> = U200A * 3;
pub const U200D: unsigned<200> = U200A / 7;
pub const U200R: unsigned<200> = U200A % 1000;
pub const U256T: unsigned<256> = 1 << 255;
pub const U256MAX: unsigned<256> = U256T + (U256T - 1);
pub const U256W: unsigned<256> = U256MAX + 1;
pub const U256SH: unsigned<256> = U256MAX >> 200;
pub const U256AND: unsigned<256> = U256MAX and (U256T - 1);
pub const S129: signed<129> = -(1 << 128);
pub const S129P: signed<129> = S129 - 1;
pub const S200: signed<200> = (1 << 198) * 2;
pub const S200D: signed<200> = S200 / 3;
pub const S200R: signed<200> = S200 % 7;
pub const S200SH: signed<200> = S200 >> 190;
pub const S256: signed<256> = -(1 << 255);
pub const S256P: signed<256> = S256 + 1;
pub const S256N: signed<256> = -S256P;
pub const S256M: signed<256> = S256P * -3;

entity Leaf { val: Bit out }
impl Leaf { val = '1'; }

entity Top { a: Bit out, b: Bit out, c: Bit out, d: Bit out, e: Bit out,
             f: Bit out, g: Bit out, h: Bit out, i: Bit out, j: Bit out }
impl Top {
    if U129A == 0x1_0000_0000_0000_0000_0000_0000_0000_0000 { let c_a: Leaf = {}; a = c_a.val; } else { a = '0'; }
    if U129W == 1 { let c_b: Leaf = {}; b = c_b.val; } else { b = '0'; }
    if U200M > U200A { let c_c: Leaf = {}; c = c_c.val; } else { c = '0'; }
    if (U256MAX >> 255) == 1 { let c_d: Leaf = {}; d = c_d.val; } else { d = '0'; }
    if S256 < 0 { let c_e: Leaf = {}; e = c_e.val; } else { e = '0'; }
    if S200SH == -512 { let c_f: Leaf = {}; f = c_f.val; } else { f = '0'; }
    if U256W == 0 { let c_g: Leaf = {}; g = c_g.val; } else { g = '0'; }
    if S256N > S256P { let c_h: Leaf = {}; h = c_h.val; } else { h = '0'; }
    if U200R == 415 { let c_i: Leaf = {}; i = c_i.val; } else { i = '0'; }
    if U129B < U129A { j = '0'; } else { let c_j: Leaf = {}; j = c_j.val; }
}

#[test] entity Probe {}
impl Probe {
    let a: Bit; let b: Bit; let c: Bit; let d: Bit; let e: Bit;
    let f: Bit; let g: Bit; let h: Bit; let i: Bit; let j: Bit;
    let top: Top = { .a = a, .b = b, .c = c, .d = d, .e = e,
                     .f = f, .g = g, .h = h, .i = i, .j = j };
    let one129: unsigned<129> = 1;
    let one200: unsigned<200> = 1;
    let one256: unsigned<256> = 1;
    let sone129: signed<129> = 1;
    let sone200: signed<200> = 1;
    let sone256: signed<256> = 1;
    let lanes: [Bit; U256T >> 250];
    let ranged: [Logic; (U200A >> 195)..(S129P >> 125)];
    // The same shapes written as literals.
    let lanes_twin: [Bit; 32];
    let ranged_twin: [Logic; 16..7];
    process {
        await 1ns;
        print!("gen {}{}{}{}{}{}{}{}{}{}\n", a, b, c, d, e, f, g, h, i, j);
        print!("u129a {} {}\n", one129 << 128, U129A);
        print!("u129b {} {}\n", (one129 << 128) + (one129 << 128) - 1, U129B);
        print!("u129w {} {}\n", (one129 << 128) + (one129 << 128) - 1 + 2, U129W);
        print!("u200a {} {}\n", (one200 << 199) + 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF, U200A);
        print!("u200m {} {}\n", ((one200 << 199) + 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF) * 3, U200M);
        print!("u200d {} {}\n", ((one200 << 199) + 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF) / 7, U200D);
        print!("u200r {} {}\n", ((one200 << 199) + 0x7FFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF) % 1000, U200R);
        print!("u256t {} {}\n", one256 << 255, U256T);
        print!("u256max {} {}\n", (one256 << 255) + ((one256 << 255) - 1), U256MAX);
        print!("u256w {} {}\n", (one256 << 255) + ((one256 << 255) - 1) + 1, U256W);
        print!("u256sh {} {}\n", ((one256 << 255) + ((one256 << 255) - 1)) >> 200, U256SH);
        print!("u256and {} {}\n", ((one256 << 255) + ((one256 << 255) - 1)) and ((one256 << 255) - 1), U256AND);
        print!("s129 {} {}\n", -(sone129 << 128), S129);
        print!("s129p {} {}\n", -(sone129 << 128) - 1, S129P);
        print!("s200 {} {}\n", (sone200 << 198) * 2, S200);
        print!("s200d {} {}\n", ((sone200 << 198) * 2) / 3, S200D);
        print!("s200r {} {}\n", ((sone200 << 198) * 2) % 7, S200R);
        print!("s200sh {} {}\n", ((sone200 << 198) * 2) >> 190, S200SH);
        print!("s256 {} {}\n", -(sone256 << 255), S256);
        print!("s256p {} {}\n", -(sone256 << 255) + 1, S256P);
        print!("s256n {} {}\n", -(-(sone256 << 255) + 1), S256N);
        print!("s256m {} {}\n", (-(sone256 << 255) + 1) * -3, S256M);
        print!("lanes {} {}\n", lanes::length, U256T >> 250);
        print!("ranged {} {}\n", ranged::left, ranged::right);
    }
}
"#;

#[test]
fn wide_packed_constants_agree_in_every_stage() {
    let (dir, compilation) = compile("wide", WIDE);

    // Elaboration placed every branch the wide values select.
    let hierarchy = compilation.hierarchy.as_ref().unwrap();
    let top = hierarchy
        .instances
        .iter()
        .find(|instance| instance.entity == "Top")
        .expect("Top instance");
    let placed: Vec<&str> = top
        .children
        .iter()
        .map(|child| hierarchy.instances[child.0 as usize].name.as_str())
        .collect();
    for name in [
        "c_a", "c_b", "c_c", "c_d", "c_e", "c_f", "c_g", "c_h", "c_i", "c_j",
    ] {
        assert!(placed.contains(&name), "{placed:?}");
    }

    // The checker's shapes from widths and bounds derived from them are
    // the shapes the same numbers written as literals give.
    let design = compilation.design.as_ref().unwrap();
    let shape = |name: &str| {
        let storage = design
            .process_ir
            .storages
            .iter()
            .find(|storage| storage.name == name)
            .unwrap_or_else(|| panic!("storage {name}"));
        match storage.ty.as_ref() {
            Some(siox::types::Ty::Array { len, low, .. }) => (*len, *low),
            other => panic!("{name}: {other:?}"),
        }
    };
    for (name, len) in [("lanes", 32), ("ranged", 10)] {
        assert_eq!(shape(name).0, len, "checker length of {name}");
        assert_eq!(shape(name), shape(&format!("{name}_twin")), "{name}");
    }

    // Lowering took the same branches and shapes, and each folded constant
    // is the value its expression computes at runtime.
    let lines = run(&dir);
    assert!(
        lines
            .iter()
            .any(|line| line == "gen '1''1''1''1''1''1''1''1''1''1'"),
        "{lines:?}"
    );
    assert!(lines.iter().any(|line| line == "ranged 16 7"), "{lines:?}");
    assert_pairs(
        &lines,
        &[
            ("u129a", "340282366920938463463374607431768211456"),
            ("u129b", "680564733841876926926749214863536422911"),
            ("u129w", "1"),
            (
                "u200a",
                "803469022129495137771151187354041770492833184195112301756415",
            ),
            (
                "u200m",
                "803469022129495137771491469720962708956296558802544069967869",
            ),
            (
                "u200d",
                "114781288875642162538735883907720252927547597742158900250916",
            ),
            ("u200r", "415"),
            (
                "u256t",
                "57896044618658097711785492504343953926634992332820282019728792003956564819968",
            ),
            (
                "u256max",
                "115792089237316195423570985008687907853269984665640564039457584007913129639935",
            ),
            ("u256w", "0"),
            ("u256sh", "72057594037927935"),
            (
                "u256and",
                "57896044618658097711785492504343953926634992332820282019728792003956564819967",
            ),
            ("s129", "-340282366920938463463374607431768211456"),
            ("s129p", "340282366920938463463374607431768211455"),
            (
                "s200",
                "-803469022129495137770981046170581301261101496891396417650688",
            ),
            (
                "s200d",
                "-267823007376498379256993682056860433753700498963798805883562",
            ),
            ("s200r", "-2"),
            ("s200sh", "-512"),
            (
                "s256",
                "-57896044618658097711785492504343953926634992332820282019728792003956564819968",
            ),
            (
                "s256p",
                "-57896044618658097711785492504343953926634992332820282019728792003956564819967",
            ),
            (
                "s256n",
                "57896044618658097711785492504343953926634992332820282019728792003956564819967",
            ),
            (
                "s256m",
                "57896044618658097711785492504343953926634992332820282019728792003956564819965",
            ),
            ("lanes", "32"),
        ],
    );
}
