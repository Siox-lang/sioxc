//! Entity methods called from a testbench: a call strobes the child until
//! the process next waits, any number of calls may follow one another, and
//! a result is read once the call has settled.

#![cfg(feature = "llvm")]

use std::process::Command;

#[test]
fn a_testbench_drives_a_child_through_its_methods() {
    let dir = std::env::temp_dir().join(format!("siox_tb_methods_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("tb.siox");
    std::fs::write(&file, SOURCE).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{out}");
    // Two pushes, one each clock; the first pop reads 7, the second 9; the
    // FIFO is empty before and after.
    assert!(out.contains("e0='1' e1='0' a=7 b=9 e2='1'"), "{out}");
}

const SOURCE: &str = r#"module tb_methods;

entity Fifo { clk: Bit in }

impl Fifo {
    let buf: [unsigned<8>; 4];
    let wp: unsigned<2>;
    let rp: unsigned<2>;
    let count: unsigned<3>;
    let wr_en: Bit;
    let din: unsigned<8>;
    let rd_en: Bit;

    store: process {
        if clk.rising() {
            if wr_en == '1' and count != 4 {
                buf[wp] = din;
                wp = wp + 1;
            }
            if rd_en == '1' and count != 0 {
                rp = rp + 1;
            }
            if wr_en == '1' and rd_en == '0' and count != 4 { count = count + 1; }
            if rd_en == '1' and wr_en == '0' and count != 0 { count = count - 1; }
        }
    }

    pub fn is_empty() -> Bit { return if count == 0 { '1' } else { '0' }; }
    pub fn push(v: unsigned<8>) { wr_en = '1'; din = v; }
    pub fn pop() -> unsigned<8> { rd_en = '1'; return buf[rp]; }
}

#[test]
entity Tb {}
impl Tb {
    let clk: Bit = '0';
    let fifo: Fifo = { .clk = clk };
    clock: process { clk = not clk after 5ns; }
    check: process {
        await clk.falling();
        let e0: Bit = fifo.is_empty();
        fifo.push(7);
        await clk.rising();
        await clk.falling();
        fifo.push(9);
        await clk.rising();
        await clk.falling();
        let e1: Bit = fifo.is_empty();
        let a: unsigned<8> = fifo.pop();
        await clk.rising();
        await clk.falling();
        let b: unsigned<8> = fifo.pop();
        await clk.rising();
        await clk.falling();
        let e2: Bit = fifo.is_empty();
        print!("e0={} e1={} a={} b={} e2={}\n", e0, e1, a, b, e2);
    }
}
"#;
