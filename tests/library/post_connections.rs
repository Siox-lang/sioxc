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

/// What compiling a test of `body` after `SCALE` says, which has to fail.
#[track_caller]
fn rejected(name: &str, body: &str) -> String {
    let source = format!("{SCALE}#[test] entity Tb {{}}\nimpl Tb {{ {body} }}\n");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("m.siox", source), Emit::TestExecutable),
    );
    assert!(!compilation.succeeded(), "{name} compiled");
    compilation.render_diagnostics()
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
    await 1ns;
    before = s.y;
    x = 4;
    s.a = 2;
    await 1ns;
    print!(\"{{}} {{}} {{}}\", before, s.y, x);
}}
"
    );
    prints("sequence", &source, "10 20 4\n");
    // Also with no `await` among them: the names keep their values meanwhile,
    // as signals in a process of VHDL do.
    let source = "module m; #[test] entity Tb {}
impl Tb { let x: integer; let y: integer; x = 1; y = x; x = 4; print!(\"{} {}\", x, y); }
";
    prints("no_await", source, "\n0 0\n");
}

/// One statement that is not an assignment makes all of them a sequence, in
/// which a name may be written twice and `y` is not written again.
#[test]
fn one_await_makes_a_sequence() {
    for (name, body, lines) in [
        (
            "await_between",
            "x = 1; y = x + 1; await 1ns; x = 5; await 1ns; print!(\"{} {}\", x, y);",
            "\n5 1\n",
        ),
        (
            "await_alone",
            "x = 1; x = 2; await 1ns; y = x; process { await 2ns; print!(\"{} {}\", x, y); }",
            "\n2 2\n",
        ),
        (
            "concurrent",
            "y = x + 1; process { x = 1; await 1ns; x = 5; await 1ns; print!(\"{} {}\", x, y); }",
            "\n5 6\n",
        ),
    ] {
        let source = format!(
            "module m; #[test] entity Tb {{}}
impl Tb {{ let x: integer; let y: integer; {body} }}
"
        );
        prints(name, &source, lines);
    }
}

/// Without one, two assignments that share a bit are two drivers, as in an
/// entity. Those of a type that has `Resolve` resolve, as in VHDL.
#[test]
fn two_assignments_are_two_drivers() {
    for (name, body) in [
        ("scalar", "let x: integer; x = 1; x = 2;"),
        (
            "beside",
            "let x: integer; x = 1; process { await 1ns; } x = 2;",
        ),
        (
            "field",
            "let p: Pair; p.v = 1; p = Pair { .v = 1, .w = 2 };",
        ),
        (
            "slice",
            "let u: [Bit; 8]; u[0..4] = \"00110\"; u[4..7] = \"0100\";",
        ),
        (
            "generate",
            "let v: [integer; 4]; for i in 0..3 { v[i] = i; } v[2] = 5;",
        ),
        ("port", "let s: Scale; s.a = 1; s.a = 2;"),
    ] {
        let said = rejected(name, body);
        assert!(
            said.contains("E-P014") && said.contains("is driven by 2 conflicting sources"),
            "{name}: {said}"
        );
    }
    let source = "module m; #[test] entity Tb {}
impl Tb {
    let u: unsigned<8>; let v: [integer; 4];
    u[7..4] = 3; u[3..0] = 4;
    for i in 0..3 { v[i] = i; }
    process { await 1ns; print!(\"{} {}\", u, v[2]); }
}
";
    prints("parts", source, "\n52 2\n");
    let source = "module m; use std::logic::Logic; #[test] entity Tb {}
impl Tb {
    let l: Logic; let m: Logic;
    l = '0'; l = 'Z';
    m = '0'; m = '1';
    process { await 1ns; print!(\"{} {}\", l, m); }
}
";
    prints("resolved", source, "\n'0' 'X'\n");
}

/// A generate with an instance and other statements loses none of them.
#[test]
fn a_mixed_generate_keeps_its_statements() {
    let source = format!(
        "{SCALE}#[test] entity Tb {{}}
impl Tb {{
    let x: integer; let n: integer; let p: Pair; let s: [Scale; 2];
    for i in 0..1 {{ s[i] = Scale {{ .a = x + i, .p = p }}; n = n + 1; await 1ns; }}
    x = 1; await 1ns;
    print!(\"{{}} {{}} {{}}\", n, s[0].y, s[1].y);
}}
"
    );
    prints("mixed", &source, "\n2 10 20\n");
}
