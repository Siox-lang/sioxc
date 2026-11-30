//! #780: 64-bit `std::fixed` formats. A negative `sfixed<64, F>` product or
//! quotient lost bit 63, `F = 63` formats flipped sign through `1 << 63`, and
//! an `unsigned[64]` at or above 2^63 read negative.

#![cfg(feature = "llvm")]

use std::process::Command;

#[test]
fn sixty_four_bit_fixed_formats_keep_sign_and_range() {
    let dir = std::env::temp_dir().join(format!("siox_issue_780_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("fixed64.siox");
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
    for line in [
        "hw: prod=-5 quot=-1.25",
        "tb: prod=-5 quot=-1.25",
        "f63=1.5 (sf63 < sf63_pos)=true",
        // 2^63, and `sfixed<64, 4>`'s largest value: saturated.
        "uf64_from_u=9223372036854776000 sf64_from_u=576460752303423500",
    ] {
        assert!(out.contains(line), "`{line}`:\n{out}");
    }
}

const SOURCE: &str = r#"module test_fixed_bugs;

use std::fixed::{ufixed, sfixed};

entity Hw {
    a: sfixed<64, 32> in,
    b: sfixed<64, 32> in,
    prod: sfixed<64, 32> out,
    quot: sfixed<64, 32> out,
}

impl Hw {
    prod = a * b;
    quot = a / b;
}

#[test]
entity Tb {}
impl Tb {
    let a: sfixed<64, 32> = sfixed<64, 32>(-2.5);
    let b: sfixed<64, 32> = sfixed<64, 32>(2.0);
    let prod: sfixed<64, 32>;
    let quot: sfixed<64, 32>;
    let dut: Hw = { .a = a, .b = b, .prod = prod, .quot = quot };

    process {
        await 1ns;
        // Bug 1: prints prod=2147483643 quot=2147483646.75 instead of -5 and -1.25!
        print!("hw: prod={} quot={}\n", prod, quot);
        let tb_prod: sfixed<64, 32> = a * b;
        let tb_quot: sfixed<64, 32> = a / b;
        print!("tb: prod={} quot={}\n", tb_prod, tb_quot);

        // Bug 2: prints f63=-0, and (sf63 < sf63_pos)=false because signs are inverted!
        let f63: ufixed<64, 63> = ufixed<64, 63>(1.5);
        let sf63: sfixed<64, 63> = sfixed<64, 63>(-0.5);
        let sf63_pos: sfixed<64, 63> = sfixed<64, 63>(0.5);
        print!("f63={} (sf63 < sf63_pos)={}\n", f63, sf63 < sf63_pos);

        // Bug 3: prints uf64_from_u=-9223372036854776000 sf64_from_u=0!
        let u64_val: unsigned[64] = 0x8000_0000_0000_0000;
        let uf64_from_u: ufixed<64, 0> = ufixed<64, 0>(u64_val);
        let sf64_from_u: sfixed<64, 4> = sfixed<64, 4>(u64_val);
        print!("uf64_from_u={} sf64_from_u={}\n", uf64_from_u, sf64_from_u);
    }
}
"#;
