//! Hardware writes of a part of a packed value: only its own bits change,
//! also where it crosses a machine word, and nested arrays are assigned by
//! position whatever their labels are.

use std::process::Command;

fn run(name: &str, src: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_written_parts_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, src).unwrap();
    let bin = dir.join(format!("{name}.bin"));
    let built = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&file)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let ran = Command::new(&bin).output().unwrap();
    String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr)
}

#[test]
fn a_part_across_a_word_leaves_its_neighbours() {
    let out = run(
        "words",
        "module m;
use std::bits::unsigned;
use std::logic::Bit;
entity Put {
    clk: Bit in, at: integer<0..25> in, v: unsigned<5> in, w: unsigned<65> in,
    cells: [unsigned<5>; 26] out, bits: unsigned<128> out,
}
impl Put {
    process { if clk.rising() { cells[at] = v; bits[127..63] = w; bits[at] = '1'; } }
}
#[test] entity T {}
impl T {
    let clk: Bit = '0'; let at: integer<0..25> = 0; let v: unsigned<5> = 0; let w: unsigned<65> = 0;
    let cells: [unsigned<5>; 26]; let bits: unsigned<128>;
    let p: Put = { .clk = clk, .at = at, .v = v, .w = w, .cells = cells, .bits = bits };
    process {
        await 1ns;
        for k in 0..25 { at = k; v = 31 - k; clk = '1'; await 1ns; clk = '0'; await 1ns; }
        at = 12; v = 0; w = 5; clk = '1'; await 1ns;
        print!(\"cells {} {} {} {} {}\", cells[0], cells[11], cells[12], cells[13], cells[25]);
        print!(\"bits {} {} {}\", bits[25..0], bits[62..26], bits[127..63]);
    }
}
",
    );
    assert!(out.contains("cells 31 20 0 18 6\n"), "{out}");
    let unset = "U".repeat(37);
    assert!(out.contains(&format!("bits 67108863 {unset} 5\n")), "{out}");
}

#[test]
fn nested_arrays_are_assigned_by_position() {
    let out = run(
        "nested",
        "module m;
use std::bits::unsigned;
entity E { a: [[unsigned<4>; 0..1]; 3..2] in, y: [[unsigned<4>; 7..6]; 4..5] out }
impl E { y = a; }
#[test] entity T {}
impl T {
    let a: [[unsigned<4>; 0..1]; 3..2]; let y: [[unsigned<4>; 7..6]; 4..5];
    let e: E = { .a = a, .y = y };
    process {
        a[3][0] = 1; a[3][1] = 2; a[2][0] = 3; a[2][1] = 4; await 1ns;
        print!(\"at {} {} {} {}\", y[4][7], y[4][6], y[5][7], y[5][6]);
    }
}
",
    );
    assert!(out.contains("at 1 2 3 4\n"), "{out}");
}
