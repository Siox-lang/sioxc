//! What the process lowering does with a generate that builds instances,
//! and what the evaluator's lowering of such a generate had kept from it:
//!
//! - a statement reads an instance of its generate by the name it is
//!   declared by, each iteration its own (`s_0`, `stages[0].s`): the
//!   evaluator had no name for one, and `w[k + 1] = s.o;` was E-P017;
//! - an array literal of vectors a parameter sizes (`[d, d]` of
//!   `unsigned<W>`s) is as wide as the place it is written to;
//! - a struct update reads of its base only what it keeps.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> String {
    let dir =
        std::env::temp_dir().join(format!("siox_generate_reads_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("g.siox");
    std::fs::write(&file, source).unwrap();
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
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(run.status.success(), "{stdout}");
    stdout
}

#[cfg(feature = "llvm")]
#[test]
fn a_statement_reads_its_own_iterations_instance() {
    // Three stages in a chain: each iteration's statement reads the stage
    // that iteration built. One name for all of them would add one.
    let out = run(
        "chain",
        r#"module chain;
use std::bits::unsigned;
entity Stage { i: unsigned<8> in, o: unsigned<8> out }
impl Stage { o = i + 1; }
entity Chain<D: integer> { a: unsigned<8> in, y: unsigned<8> out, z: unsigned<8> out }
impl<D: integer> Chain<D> {
    let w: [unsigned<8>; 0..3];
    w[0] = a;
    for k in 0..2 {
        let s: Stage = { .i = w[k] };
        w[k + 1] = s.o;
    }
    y = w[3];
    tap: if D == 1 {
        let t: Stage = { .i = w[3] };
        z = t.o;
    } else {
        z = 0;
    }
}
#[test] entity T {}
impl T {
    let a: unsigned<8> = 5;
    let y: unsigned<8>;
    let z: unsigned<8>;
    let c: Chain<1> = { .a = a, .y = y, .z = z };
    await 1ns;
    print!("y={} z={}\n", y, z);
}
"#,
    );
    assert!(out.contains("y=8 z=9"), "{out}");
}

#[cfg(feature = "llvm")]
#[test]
fn an_array_literal_takes_a_parameters_width_from_its_place() {
    let out = run(
        "literal",
        r#"module literal;
entity Pipe<W: integer> { clk: Bit in, d: unsigned<W> in, z: [unsigned<W>; 2] out }
impl<W: integer> Pipe<W> {
    let x: [unsigned<W>; 2];
    process { if clk.rising() { x = [d, d + 1]; } }
    z = x;
}
#[test] entity Tb {}
impl Tb {
    let clk: Bit = '0'; let d: unsigned<8> = 10;
    let z: [unsigned<8>; 2];
    let p: Pipe<8> = { .clk = clk, .d = d, .z = z };
    clk = '1'; await 1ns; clk = '0'; await 1ns;
    print!("z={} {}\n", z[0], z[1]);
}
"#,
    );
    assert!(out.contains("z=10 11"), "{out}");
}

#[test]
fn a_struct_update_reads_only_what_it_keeps() {
    let path = std::env::temp_dir().join("siox_generate_reads_update.siox");
    let out = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(
                path,
                "module update;\n\
                 use std::bits::unsigned;\n\
                 struct A { pub x: Bit, pub y: unsigned<4> }\n\
                 struct B { pub a: A, pub z: unsigned<4> }\n\
                 entity E { v: Bit in, oy: unsigned<4> out, oz: unsigned<4> out }\n\
                 impl E {\n\
                     let base: B;\n\
                     base = B { .a = A { .x = v, .y = 9 }, .z = 2 };\n\
                     let upd: B;\n\
                     upd = B { ..base, .z = 7 };\n\
                     oy = upd.a.y;\n\
                     oz = upd.z;\n\
                 }\n\
                 #[test] entity T {}\n\
                 impl T {\n\
                     let v: Bit = '1';\n\
                     let oy: unsigned<4>;\n\
                     let oz: unsigned<4>;\n\
                     let e: E = { .v = v, .oy = oy, .oz = oz };\n\
                     await 1ns;\n\
                     assert!(oy == 9 and oz == 7);\n\
                 }\n",
            ),
            Emit::Ir,
        ))
        .render_diagnostics();
    assert!(out.contains("`T.e.base.z` is never read"), "{out}");
    assert!(!out.contains("`T.e.base.a.y` is never read"), "{out}");
}
