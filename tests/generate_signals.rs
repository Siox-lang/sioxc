//! Signals declared in a generate `for` or `if` (`syntax::generate`): one per
//! iteration in a loop, named through the label (`rows.cols.cell[i][j]`),
//! one in a generate `if`, read and written by the body as its own.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[cfg(feature = "llvm")]
#[test]
fn generate_bodies_declare_signals_per_iteration() {
    let dir = std::env::temp_dir().join(format!("siox_generate_signals_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("g.siox");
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
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{stdout}");
    assert!(stdout.contains("o=10 11 20 21 t=7 q=10 11"), "{stdout}");
}

#[test]
fn a_loop_signal_with_an_initializer_is_reported() {
    let path = std::env::temp_dir().join("siox_generate_signals_init.siox");
    let text = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, INITIALIZED),
            Emit::Metadata,
        ))
        .render_diagnostics();
    assert!(
        text.contains("a signal in a generate `for` cannot have an initializer yet"),
        "{text}"
    );
}

/// A generate's signals are private to it, and an unlabelled generate's
/// share the implementation's namespace.
#[test]
fn generate_signals_are_private_and_unique() {
    let path = std::env::temp_dir().join("siox_generate_signals_private.siox");
    let text = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, PRIVATE),
            Emit::Metadata,
        ))
        .render_diagnostics();
    for message in [
        "`stages.r` is private to its generate",
        "`r` is private to its generate",
        "two signals are both named `r`",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    assert!(!text.contains("unknown value"), "reported twice:\n{text}");
}

const PRIVATE: &str = r#"module private;
entity V { clk: Bit in, d: unsigned[8] in, q: unsigned[8][2] out, x: unsigned[8] out,
           y: unsigned[8] out }
impl V {
    stages: for k in 0..1 {
        let r: unsigned[8];
        tick: process { if clk.rising() { r = d + k; } }
        q[k] = r;
    }
    x = stages.r[0];
    for k in 0..1 {
        let r: unsigned[8];
        tock: process { if clk.rising() { r = d; } }
    }
    for k in 0..1 {
        let r: unsigned[8];
        tack: process { if clk.rising() { r = d; } }
    }
    y = r[0];
    other: process { let r: unsigned[8] = 3; }
}
"#;

const SOURCE: &str = r#"module gen2;
entity Grid { clk: Bit in, d: unsigned[8] in, o: unsigned[8][2][2] out, t: unsigned[8] out }
impl Grid {
    rows: for i in 0..1 {
        cols: for j in 0..1 {
            let cell: unsigned[8];
            tick: process { if clk.rising() { cell = d + i * 10 + j; } }
            o[i][j] = cell;
        }
    }
    tap: if true {
        let seen: unsigned[8] = 7;
        t = seen;
    }
}
entity Flat { clk: Bit in, d: unsigned[8] in, q: unsigned[8][2] out }
impl Flat {
    for k in 0..1 {
        let r: unsigned[8];
        tick: process { if clk.rising() { r = d + k; } }
        q[k] = r;
    }
}
#[test] entity Tb {}
impl Tb {
    let clk: Bit = '0'; let d: unsigned[8] = 10;
    let o: unsigned[8][2][2]; let t: unsigned[8]; let q: unsigned[8][2];
    let g: Grid = { .clk = clk, .d = d, .o = o, .t = t };
    let f: Flat = { .clk = clk, .d = d, .q = q };
    clk = '1'; await 1ns; clk = '0'; await 1ns;
    print!("o={} {} {} {} t={} q={} {}\n", o[0][0], o[0][1], o[1][0], o[1][1], t, q[0], q[1]);
}
"#;

const INITIALIZED: &str = r#"module gen3;
entity E { clk: Bit in, o: unsigned[8][2] out }
impl E {
    for k in 0..1 {
        let r: unsigned[8] = k;
        tick: process { if clk.rising() { r = r + 1; } }
        o[k] = r;
    }
}
"#;
