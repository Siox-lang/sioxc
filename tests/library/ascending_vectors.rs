//! An ascending vector's left index is its MSB, as VHDL's `unsigned(0 to 7)`
//! (#853): indexing, slicing, slice and bit writes, runtime indices and bit
//! patterns agree, in a process and in hardware.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn issue_853_ascending_left_index_is_the_msb() {
    let dir = std::env::temp_dir().join(format!("siox_ascending_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("asc");
    let source = r#"module asc;
use std::bits::unsigned;

entity Hw { x: unsigned<0..7> in, i: integer<0..7> in, hi: unsigned<0..3> out,
            b0: Logic out, dyn: Logic out, y: unsigned<0..7> out, z: unsigned<0..7> out, m: Bit out }
impl Hw {
    hi = x[0..3];
    b0 = x[0];
    dyn = x[i];
    process {
        let t: unsigned<0..7> = 0;
        t[0..3] = 0x5;
        t[7] = '1';
        y = t;
        let u: unsigned<0..7> = 0;
        u[i] = '1';
        z = u;
        m = match x { "1---0000" => '1', _ => '0' };
    }
}

#[test]
entity Tb {}
impl Tb {
    let x: unsigned<0..7>;
    let i: integer<0..7>;
    let hi: unsigned<0..3>;
    let b0: Logic;
    let dyn: Logic;
    let y: unsigned<0..7>;
    let z: unsigned<0..7>;
    let m: Bit;
    let h: Hw = { .x = x, .i = i, .hi = hi, .b0 = b0, .dyn = dyn, .y = y, .z = z, .m = m };
    process {
        let v: unsigned<0..7> = 0x80;
        let k: integer = 0;
        let full: unsigned<0..7> = v[0..7];
        let lo: unsigned<0..3> = v[4..7];
        let rev: unsigned<7..0> = v[7..0];
        print!("P {} {} {} 0x{:x} 0x{:x} 0x{:x}\n", v[0], v[7], v[k], full, lo, rev);
        v[0..3] = 0x5;
        v[7] = '1';
        k = 2;
        v[k] = '1';
        let pm: Bit = match v { "0111---1" => '1', _ => '0' };
        print!("W 0x{:x} {} {} {}\n", v, pm, v.leading_zeros(), v.reverse_bits());
        x = 0x80;
        i = 0;
        await 1ns;
        print!("H 0x{:x} {} {} 0x{:x} 0x{:x} {}\n", hi, b0, dyn, y, z, m);
        i = 6;
        await 1ns;
        print!("H {} 0x{:x}\n", dyn, z);
    }
}
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("asc.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "P '1' '0' '1' 0x80 0x0 0x1\n",
        "W 0x71 '1' 1 142\n",
        "H 0x8 '1' '1' 0x51 0x80 '1'\n",
        "H '0' 0x2\n",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in:\n{out}");
    }
}
