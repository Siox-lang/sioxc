//! A port that is connected after its instance is declared (language 3.12)
//! follows what it is connected to, in a test as in an entity, as one that is
//! connected where the instance is built. In a test it had the first value for
//! good.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[track_caller]
fn prints(name: &str, source: &str, lines: &str) {
    let dir = std::env::temp_dir().join(format!("siox_post_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(dir.join("m")),
    );
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{said} {:?}", compilation.failure);
    let output = Command::new(dir.join("m")).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains(lines), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

const SCALE: &str = "module m;
struct Pair { pub v: integer, pub w: integer }
entity Scale { a: integer in, p: Pair in, y: integer out } impl Scale { y = a * 10 + p.w; }
entity Reg { clk: Bit in, d: integer in, q: integer out }
impl Reg { process { if clk.rising() { q = d; } } }
";

#[test]
fn a_test_connects_after_the_declaration() {
    let source = format!(
        "{SCALE}
#[test] entity Tb {{}}
impl Tb {{
    let a: integer = 1; let p: Pair = {{ .v = 0, .w = 2 }}; let y: integer; let sum: integer;
    let s: Scale = {{}};
    s.a = a;
    s.p = p;
    y = s.y;
    let t: Scale = {{ .p = p }};
    t.a = s.y;
    sum = t.y + a;
    process {{
        await 1ns; print!(\"{{}} {{}}\", y, sum);
        a = 3; await 1ns; print!(\"{{}} {{}}\", y, sum);
        p.w = 5; await 1ns; print!(\"{{}} {{}}\", y, sum);
    }}
}}
"
    );
    prints("test", &source, "12 123\n32 325\n35 358\n");
}

/// A range of its own, a loop over an array of instances, and a slot that is
/// filled.
#[test]
fn so_do_the_slots_of_an_array() {
    let source = format!(
        "{SCALE}
entity Small {{ n: integer<0..9> in, y: integer out }} impl Small {{ y = n + 1; }}
#[test] entity Tb {{}}
impl Tb {{
    let a: [integer; 2] = [1, 2]; let p: Pair; let y: [integer; 2]; let z: integer;
    let s: [Scale; 2];
    for i in 0..1 {{ s[i].a = a[i]; s[i].p = p; y[i] = s[i].y; }}
    let f: [Small; 1];
    f[0] = {{ .n = a[1] }};
    z = f[0].y;
    process {{
        await 1ns; print!(\"{{}} {{}} {{}}\", y[0], y[1], z);
        a[0] = 7; a[1] = 8; await 1ns; print!(\"{{}} {{}} {{}}\", y[0], y[1], z);
    }}
}}
"
    );
    prints("array", &source, "10 20 3\n70 80 9\n");
}

/// It takes no delta cycle: a clock that arrives so does not race with data.
#[test]
fn a_clock_does_not_arrive_late() {
    let source = format!(
        "{SCALE}
entity Two {{ clk: Bit in, d: integer in, q: integer out }}
impl Two {{
    let m: integer;
    let one: Reg = {{ .clk = clk, .d = d, .q = m }};
    let two: Reg = {{}};
    two.clk = clk;
    two.d = m;
    q = two.q;
}}
#[test] entity Tb {{}}
impl Tb {{
    let clk: Bit = '0'; let d: integer = 1; let m: integer; let q: integer; let r: integer;
    let e: Two = {{ .clk = clk, .d = d, .q = q }};
    let one: Reg = {{ .clk = clk, .d = d, .q = m }};
    let two: Reg = {{}};
    two.clk = clk;
    two.d = one.q;
    r = two.q;
    process {{
        for _ in 0..2 {{
            clk = '1'; await 1ns; print!(\"{{}} {{}}\", q, r);
            clk = '0'; d = d + 1; await 1ns;
        }}
    }}
}}
"
    );
    prints("clock", &source, "0 0\n1 1\n2 2\n");
}

/// A test with other statements outside a process runs all of them in order.
#[test]
fn a_test_without_a_process_stays_a_sequence() {
    let source = format!(
        "{SCALE}
#[test] entity Tb {{}}
impl Tb {{
    let x: integer = 1; let before: integer; let p: Pair;
    let s: Scale = {{ .p = p }};
    s.a = x;
    before = s.y;
    x = 4;
    s.a = 2;
    print!(\"{{}} {{}} {{}}\", before, s.y, x);
}}
"
    );
    prints("sequence", &source, "10 20 4\n");
}
