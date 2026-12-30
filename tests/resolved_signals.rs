//! A signal that several items drive has what `Resolve` makes of the values
//! they drive: in part, in structs and arrays, and through ports.

#![cfg(feature = "llvm")]

use std::process::Command;

/// The lines starting with `|` that the test in `source` prints.
fn printed(name: &str, modules: &[(&str, &str)], source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("siox_resolved_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (module, source) in modules {
        std::fs::write(dir.join(format!("{module}.siox")), source).unwrap();
    }
    let file = dir.join(format!("{name}.siox"));
    let binary = dir.join(name);
    std::fs::write(&file, source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{errors}");
    let run = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(run.status.success(), "{text}");
    (text.lines())
        .filter(|line| line.starts_with('|'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn drivers_of_parts_structs_arrays_and_ports_resolve() {
    let lines = printed("every", &[], EVERY);
    assert_eq!(
        lines,
        [
            "|0 ZZZZZZZZ '0''0''0''W' '0''0' Weak ZZZZ Off 9 Strong ZZZZ",
            "|1 ZZ101010 'X''1''0''W' 'X''X' Strong 5 Off 9 Strong 3",
            "|2 11111ZZZ 'X''0''1''W' 'X''X' Weak ZZ11 Weak 9 Strong 9",
            "|3 111X1010 '1''1''1''W' '1''1' Strong 01X1 Weak 9 Strong X0X1",
        ]
    );
}

/// Two enums of one name each resolve through their own `Resolve`.
#[test]
fn a_namesake_resolves_by_its_own_contract() {
    let lines = printed("namesakes", &[("up", UP), ("down", DOWN)], NAMESAKES);
    assert_eq!(lines, ["|High Low"]);
}

const EVERY: &str = r#"module e1;
use std::logic::Logic;
use std::bits::unsigned;
use std::ops::Resolve;
enum Lvl { Off, Weak, Strong }
impl Resolve for Lvl {
    fn resolve(other: Self) -> Self {
        return if self == Lvl::Strong or other == Lvl::Strong { Lvl::Strong } else if self == Lvl::Weak or other == Lvl::Weak { Lvl::Weak } else { Lvl::Off };
    }
}
struct Cell { pub v: unsigned<4>, pub l: Lvl }
entity Drive { on: Logic in, d: unsigned<4> in, y: unsigned<4> out }
impl Drive { y = if on == '1' { d } else { "ZZZZ" }; }
entity E { a: Logic in, b: Logic in, part: unsigned<8> out, codes: [Logic; 4] out, one: Logic out, two: Logic out, lvl: Lvl out, cells: [Cell; 2] out, bus: unsigned<4> out }
impl E {
    part[5..0] = if a == '1' { "101010" } else { "ZZZZZZ" };
    part[7..3] = if b == '1' { "11111" } else { "ZZZZZ" };
    codes = [a, a, 'Z', 'L'];
    codes = [b, 'Z', b, 'H'];
    one = a; one = b;
    two = b; two = 'Z'; two = a;
    lvl = if a == '1' { Lvl::Strong } else { Lvl::Off };
    lvl = Lvl::Weak;
    cells[0].v = if a == '1' { "0101" } else { "ZZZZ" };
    cells[0].v[1..0] = if b == '1' { "11" } else { "ZZ" };
    cells[0].l = Lvl::Off; cells[0].l = if b == '1' { Lvl::Weak } else { Lvl::Off };
    cells[1].v = 9; cells[1].l = Lvl::Strong;
    let x: Drive = { .on = a, .d = 3, .y = bus };
    let y: Drive = { .on = b, .d = 9, .y = bus };
}
#[test] entity T {}
impl T {
    let a: Logic = '0'; let b: Logic = '0'; let part: unsigned<8>; let codes: [Logic; 4]; let one: Logic; let two: Logic; let lvl: Lvl; let cells: [Cell; 2]; let bus: unsigned<4>;
    let e: E = { .a = a, .b = b, .part = part, .codes = codes, .one = one, .two = two, .lvl = lvl, .cells = cells, .bus = bus };
    process {
        for n in 0..3 {
            a = if n == 1 or n == 3 { '1' } else { '0' }; b = if n >= 2 { '1' } else { '0' };
            await 1ns;
            print!("|{} {} {}{}{}{} {}{} {:?} {} {:?} {} {:?} {}\n", n, part, codes[0], codes[1], codes[2], codes[3], one, two, lvl, cells[0].v, cells[0].l, cells[1].v, cells[1].l, bus);
        }
    }
}
"#;

const UP: &str = "module up;
use std::ops::Resolve;
pub enum Mark { Low, High }
impl Resolve for Mark {
    fn resolve(other: Self) -> Self { return if self == Mark::High { self } else { other }; }
}
";

const DOWN: &str = "module down;
use std::ops::Resolve;
pub enum Mark { Low, High }
impl Resolve for Mark {
    fn resolve(other: Self) -> Self { return if self == Mark::Low { self } else { other }; }
}
";

const NAMESAKES: &str = r#"module namesakes;
use Up = up::Mark;
use Down = down::Mark;
entity E { u: Up out, d: Down out }
impl E { u = Up::Low; u = Up::High; d = Down::High; d = Down::Low; }
#[test] entity T {}
impl T {
    let u: Up; let d: Down;
    let e: E = { .u = u, .d = d };
    process { await 1ns; print!("|{:?} {:?}\n", u, d); }
}
"#;
