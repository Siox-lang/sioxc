//! Signals declared in a generate `for` or `if` (`syntax::generate`), named
//! the way the generate's instances are: a labelled generate is a scope, one
//! per iteration (`stages[0].r`, nested `rows[0].cols[1].cell`); an
//! unlabelled loop indexes the signal itself (`v[1]`); a signal that is an
//! array keeps its own index (`stages[0].w[1]`).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn metadata(name: &str, source: &str) -> String {
    let path = std::env::temp_dir().join(format!("siox_generate_signals_{name}.siox"));
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, source),
            Emit::Metadata,
        ))
        .render_diagnostics()
}

#[cfg(feature = "llvm")]
#[test]
fn generate_signals_are_scoped_like_their_instances() {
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
    let stderr = String::from_utf8_lossy(&build.stderr);
    assert!(build.status.success(), "{stderr}");
    // `debug` is not built for W = 8: its signal is no forgotten assignment.
    assert!(!stderr.contains("warning"), "{stderr}");
    let run = Command::new(dir.join("t.bin"))
        .args(["-o", "t.vcd"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{stdout}");
    assert!(
        stdout.contains("q=10 11 z=10 11 o=10 11 20 21 t=7 u=10 11 11 12"),
        "{stdout}"
    );
    // One scope per iteration, holding its signals and its instance.
    let vcd = std::fs::read_to_string(dir.join("t.vcd")).unwrap();
    let stage = vcd
        .split("$scope module stages[0] $end")
        .nth(1)
        .and_then(|rest| rest.split("$scope module stages[1] $end").next())
        .unwrap_or_else(|| panic!("no stages[0] scope:\n{vcd}"));
    for var in [" r $end", " w[1] $end", "$scope module s $end"] {
        assert!(stage.contains(var), "`{var}` in stages[0]:\n{stage}");
    }
    for scope in ["rows[1]", "cols[0]", "grid[0]", "tap"] {
        assert!(
            vcd.contains(&format!("$scope module {scope} $end")),
            "{scope}:\n{vcd}"
        );
    }
    assert!(vcd.contains(" v[1] $end"), "{vcd}");
}

/// A scoped block inside a generate body: labelled, a scope of its own in
/// each iteration (`stages[0].acc.n`); unlabelled, its members in the
/// iteration's scope.
#[cfg(feature = "llvm")]
#[test]
fn blocks_inside_a_generate_are_scopes() {
    let dir = std::env::temp_dir().join(format!("siox_generate_blocks_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("g.siox");
    std::fs::write(&file, BLOCKS).unwrap();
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
    let run = Command::new(dir.join("t.bin"))
        .args(["-o", "t.vcd"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(out.contains("q=10 11 r=10 20"), "{out}");
    let vcd = std::fs::read_to_string(dir.join("t.vcd")).unwrap();
    let stage = vcd
        .split("$scope module stages[0] $end")
        .nth(1)
        .and_then(|rest| rest.split("$scope module stages[1] $end").next())
        .unwrap_or_else(|| panic!("no stages[0] scope:\n{vcd}"));
    assert!(stage.contains(" m $end"), "{stage}");
    assert!(stage.contains("$scope module acc $end"), "{stage}");
    assert!(stage.contains(" n $end"), "{stage}");
}

/// Initializers, types naming a loop variable, and one name declared twice.
#[test]
fn generate_signal_shapes_are_checked() {
    let text = metadata("shapes", SHAPES);
    for message in [
        "a generate signal's type cannot depend on the loop variable `k`",
        "a generate signal's type cannot depend on the loop variable `i`",
        "a signal in a generate `for` or a labelled generate cannot have an initializer yet",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    // The branches of a generate `if` may each declare `a`.
    assert!(!text.contains("both named"), "{text}");
    assert!(
        !text.contains("cannot find value"),
        "reported twice:\n{text}"
    );
}

/// A generate's signals are private to it, and an unlabelled generate's
/// share the implementation's namespace.
#[test]
fn generate_signals_are_private_and_unique() {
    let text = metadata("private", PRIVATE);
    for message in [
        "`stages` is private to its generate",
        "`r` is private to its generate",
        "two signals are both named `r`",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
    assert!(!text.contains("#stages"), "internal name leaked:\n{text}");
}

const SOURCE: &str = r#"module rec;
entity Leaf { a: unsigned<8> in, y: unsigned<8> out }
impl Leaf { y = a; }
entity Pipe<W: integer> { clk: Bit in, d: unsigned<W> in, q: [unsigned<W>; 2] out, z: [unsigned<W>; 2] out,
    o: [[unsigned<W>; 2]; 2] out, t: unsigned<W> out, u: [[unsigned<W>; 2]; 2] out }
impl<W: integer> Pipe<W> {
    stages: for k in 0..1 {
        let r: unsigned<W>;
        let w: [unsigned<W>; 2];
        tick: process { if clk.rising() { r = d + k; w = [d, d]; } }
        let s: Leaf = { .a = r, .y = z[k] };
        q[k] = r + w[1] + w[0] - d - d;
    }
    rows: for i in 0..1 {
        cols: for j in 0..1 {
            let cell: unsigned<W>;
            c: process { if clk.rising() { cell = d + i * 10 + j; } }
            o[i][j] = cell;
        }
    }
    tap: if W == 8 {
        let seen: unsigned<W>;
        p: process { if clk.rising() { seen = 7; } }
        t = seen;
    }
    debug: if W == 16 {
        let seen: unsigned<W>;
        dp: process { if clk.rising() { seen = 1; } }
    }
    grid: for i in 0..1 {
        for j in 0..1 {
            let v: unsigned<W>;
            g: process { if clk.rising() { v = d + i + j; } }
            u[i][j] = v;
        }
    }
}
#[test] entity Tb {}
impl Tb {
    let clk: Bit = '0'; let d: unsigned<8> = 10;
    let q: [unsigned<8>; 2]; let z: [unsigned<8>; 2]; let o: [[unsigned<8>; 2]; 2]; let t: unsigned<8>; let u: [[unsigned<8>; 2]; 2];
    let p: Pipe<8> = { .clk = clk, .d = d, .q = q, .z = z, .o = o, .t = t, .u = u };
    clk = '1'; await 1ns; clk = '0'; await 1ns;
    print!("q={} {} z={} {} o={} {} {} {} t={} u={} {} {} {}\n", q[0], q[1], z[0], z[1], o[0][0], o[0][1], o[1][0], o[1][1], t, u[0][0], u[0][1], u[1][0], u[1][1]);
}
"#;

const SHAPES: &str = r#"module dep;
entity E { clk: Bit in, o: [unsigned<8>; 2] out }
impl E {
    for k in 0..1 {
        let r: unsigned<k + 4>;
        tick: process { if clk.rising() { r = 1; } }
    }
    rows: for i in 0..1 {
        tri: for j in 0..i {
            let c: Bit;
            p: process { if clk.rising() { c = '1'; } }
        }
    }
    sel: if true {
        let a: Bit = '1';
        p1: process { if clk.rising() { a = '0'; } }
    } else {
        let a: Bit;
        p2: process { if clk.rising() { a = '1'; } }
    }
}
"#;

const PRIVATE: &str = r#"module private;
entity V { clk: Bit in, d: unsigned<8> in, q: [unsigned<8>; 2] out, x: unsigned<8> out,
           y: unsigned<8> out }
impl V {
    stages: for k in 0..1 {
        let r: unsigned<8>;
        tick: process { if clk.rising() { r = d + k; } }
        q[k] = r;
    }
    x = stages[0].r;
    for k in 0..1 {
        let r: unsigned<8>;
        tock: process { if clk.rising() { r = d; } }
    }
    for k in 0..1 {
        let r: unsigned<8>;
        tack: process { if clk.rising() { r = d; } }
    }
    y = r[0];
    other: process { let r: unsigned<8> = 3; }
}
"#;

const BLOCKS: &str = r#"module genb2;
entity Pipe { clk: Bit in, d: unsigned<8> in, q: [unsigned<8>; 2] out, r: [unsigned<8>; 2] out }
impl Pipe {
    stages: for k in 0..1 {
        acc: {
            let n: unsigned<8>;
            tick: process { if clk.rising() { n = d + k; } }
            q[k] = n;
        }
        {
            let m: unsigned<8>;
            tock: process { if clk.rising() { m = d + 10 * k; } }
            r[k] = m;
        }
    }
}
#[test] entity Tb {}
impl Tb {
    let clk: Bit = '0'; let d: unsigned<8> = 10; let q: [unsigned<8>; 2]; let r: [unsigned<8>; 2];
    let p: Pipe = { .clk = clk, .d = d, .q = q, .r = r };
    clk = '1'; await 1ns; clk = '0'; await 1ns;
    print!("q={} {} r={} {}\n", q[0], q[1], r[0], r[1]);
}
"#;
