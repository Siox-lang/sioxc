//! `for e in v` over an array in hardware: a process goes over the elements a
//! function body and a test process do, and a generate loop over a constant
//! array builds one copy per element. What has no fixed length stays an error.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_for_in_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Build and run `source`: its diagnostics, and what it printed to lines
/// that start with `|`.
fn run_with(name: &str, source: &str, arguments: &[&str]) -> (String, Vec<String>) {
    let dir = scratch(name);
    let binary = dir.join("tests");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("tests.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    let diagnostics = compilation.render_diagnostics();
    assert!(
        compilation.succeeded(),
        "{name}: {diagnostics} {:?}",
        compilation.failure
    );
    let output = std::process::Command::new(&binary)
        .current_dir(&dir)
        .args(arguments)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {text}");
    let lines = text.lines().filter_map(|line| line.strip_prefix('|'));
    (diagnostics, lines.map(str::to_string).collect())
}

fn run(name: &str, source: &str) -> (String, Vec<String>) {
    run_with(name, source, &[])
}

/// The diagnostics of `source`, which does not compile.
fn rejected(name: &str, source: &str) -> String {
    let dir = scratch(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("tests.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("tests")),
    );
    assert!(!compilation.succeeded(), "{name} compiled");
    compilation.render_diagnostics()
}

const TYPES: &str = r#"module app;
use std::bits::unsigned;
use std::logic::Logic;
enum Op { Nop, Add, Sub }
struct P { pub x: integer, pub y: unsigned<4> }
struct Q { pub ps: [P; 2], pub ls: [Logic; 3] }
"#;

#[test]
fn a_clocked_process_adds_up_a_local() {
    let (diagnostics, lines) = run(
        "sum",
        r#"module app;
entity Sum { clk: Bit in, s: integer out }
impl Sum { process { if clk.rising() { let v: [integer; 3] = [1, 2, 3]; let t: integer = 0; for e in v { t = t + e; } s = t; } } }
#[test] entity T {}
impl T { let clk: Bit; let s: integer; let d: Sum = Sum { .clk = clk, .s = s };
  process { await 1ns; clk = '1'; await 1ns; print!("|{}\n", s); } }
"#,
    );
    assert_eq!(lines, ["6"]);
    assert!(!diagnostics.contains("[W-"), "{diagnostics}");
}

/// Each kind of element, in a hardware process, in a function hardware calls
/// and in the test process: one body, three places, before and after the
/// inputs change (so the process wakes on each element it reads).
#[test]
fn hardware_functions_and_tests_agree() {
    let cases = [
        ("integers", "[integer; 3]", "[1, 2, 3]", "t = t * 10 + e;", "x[1] = 7;", "123", "173"),
        ("vectors", "[unsigned<8>; 3]", "[4, 5, 6]", "t = t * 10 + integer(e);", "x[2] = 9;", "456", "459"),
        ("ascending", "[integer; 2..5]", "[1, 2, 3, 4]", "t = t * 10 + e;", "x[2] = 7;", "1234", "7234"),
        ("descending", "[integer; 5..2]", "[1, 2, 3, 4]", "t = t * 10 + e;", "x[5] = 7;", "1234", "7234"),
        ("structs", "[P; 2]", "[P { .x = 1, .y = 2 }, P { .x = 3, .y = 4 }]", "t = t * 100 + e.x * 10 + integer(e.y);", "x[1].y = 9;", "1234", "1239"),
        ("enums", "[Op; 3]", "[Op::Add, Op::Sub, Op::Nop]", "match e { Op::Add => { t = t + 1; }, Op::Sub => { t = t * 5; }, _ => { t = t + 100; } }", "x[0] = Op::Nop;", "105", "600"),
        ("nested", "[[integer; 2]; 3]", "[[1, 2], [3, 4], [5, 6]]", "for f in e { t = t * 10 + f; }", "x[1][1] = 9;", "123456", "123956"),
        ("logic", "[Logic; 4]", "['1', 'X', 'Z', '0']", "t = t * 10; if e == '1' { t = t + 1; } else if e == 'X' { t = t + 2; } else if e == 'Z' { t = t + 3; }", "x[0] = 'Z';", "1230", "3230"),
        ("bits", "[Bit; 4]", "['1', '0', '0', '0']", "t = t * 2; if e == '1' { t = t + 1; }", "x[3] = '1';", "8", "9"),
        ("a_vector", "unsigned<4>", "\"1X0Z\"", "t = t * 10; if e == '1' { t = t + 1; } else if e == 'X' { t = t + 2; }", "x[0] = '1';", "1200", "1201"),
        ("in_structs", "[Q; 1]", "[Q { .ps = [P { .x = 1, .y = 2 }, P { .x = 3, .y = 4 }], .ls = ['X', '1', 'Z'] }]",
         "for p in e.ps { t = t * 10 + p.x; } for l in e.ls { t = t * 2; if l == 'X' { t = t + 1; } }", "x[0].ls[2] = 'X';", "108", "109"),
    ];
    for (name, ty, value, body, change, before, after) in cases {
        let source = format!(
            r#"{TYPES}
fn f(x: {ty}) -> integer {{ let t: integer = 0; for e in x {{ {body} }} return t; }}
entity E {{ clk: Bit in, x: {ty} in, port: integer out, held: integer out, local: integer out, func: integer out }}
impl E {{
  let r: {ty};
  process {{ let t: integer = 0; for e in x {{ {body} }} port = t; }}
  process {{ if clk.rising() {{ r = x; }} }}
  process {{ let t: integer = 0; for e in r {{ {body} }} held = t; }}
  process {{ let v: {ty} = x; let t: integer = 0; for e in v {{ {body} }} local = t; }}
  func = f(x);
}}
#[test] entity T {{}}
impl T {{
  let clk: Bit; let x: {ty} = {value};
  let d: E = E {{ .clk = clk, .x = x }};
  process {{
    await 1ns; clk = '1'; await 1ns; clk = '0';
    let t: integer = 0; for e in x {{ {body} }}
    print!("|{{}} {{}} {{}} {{}} {{}} {{}}\n", t, f(x), d.port, d.held, d.local, d.func);
    {change}
    await 1ns; clk = '1'; await 1ns;
    t = 0; for e in x {{ {body} }}
    print!("|{{}} {{}} {{}} {{}} {{}} {{}}\n", t, f(x), d.port, d.held, d.local, d.func);
  }}
}}
"#
        );
        let (_, lines) = run(name, &source);
        let same = |value: &str| [value; 6].join(" ");
        assert_eq!(lines, [same(before), same(after)], "{name}");
    }
}

/// A local copy of a vector the entity drives itself keeps its metavalues,
/// whether a loop makes the copy or a `let` does.
#[test]
fn metavalues_of_a_driven_vector() {
    let (_, lines) = run(
        "driven",
        r#"module app;
use std::bits::unsigned;
fn unknown(x: unsigned<4>) -> integer { let t: integer = 0; for e in x { t = t * 10; if e == 'X' { t = t + 1; } } return t; }
entity E { x: unsigned<4> in, a: integer out, b: integer out, c: Bool out }
impl E {
  let r: unsigned<4>;
  r = x;
  process { let t: integer = 0; for e in r { t = t * 10; if e == 'X' { t = t + 1; } } a = t; }
  b = unknown(r);
  process { let v: unsigned<4> = r; c = v[2] == 'X'; }
}
#[test] entity T {}
impl T { let x: unsigned<4> = "1X0Z"; let d: E = E { .x = x };
  process { await 1ns; print!("|{} {} {}\n", d.a, d.b, d.c); x = "X10X"; await 1ns; print!("|{} {} {}\n", d.a, d.b, d.c); } }
"#,
    );
    assert_eq!(lines, ["100 100 true", "1001 1001 false"]);
}

/// Constants, literals, a slice, a call's result and a named constant of the
/// implementation.
#[test]
fn other_iterables() {
    let (_, lines) = run(
        "iterables",
        r#"module app;
const K: [integer; 4] = [7, 1, 9, 2];
fn rev(v: [integer; 3]) -> [integer; 3] { return [v[2], v[1], v[0]]; }
struct H { pub v: [integer; 3] }
entity E { a: [integer; 3] in, h: H in, o: [integer; 7] out }
impl E {
  const L: [integer; 2] = [4, 8];
  process {
    let t: integer = 0;
    for e in K { t = t * 10 + e; } o[0] = t; t = 0;
    for e in L { t = t * 10 + e; } o[1] = t; t = 0;
    for e in [a[0], 4] { t = t * 10 + e; } o[2] = t; t = 0;
    for e in a[1..2] { t = t * 10 + e; } o[3] = t; t = 0;
    for e in rev(a) { t = t * 10 + e; } o[4] = t; t = 0;
    for e in h.v { t = t * 10 + e; } o[5] = t; t = 0;
    for c in "abb" { t = t * 2; if c == 'b' { t = t + 1; } } o[6] = t;
  }
}
#[test] entity T {}
impl T { let a: [integer; 3] = [1, 2, 3]; let h: H = H { .v = [6, 5, 4] }; let d: E = E { .a = a, .h = h };
  process { await 1ns; print!("|{} {} {} {} {} {} {}\n", d.o[0], d.o[1], d.o[2], d.o[3], d.o[4], d.o[5], d.o[6]);
    a[2] = 9; h.v[0] = 1; await 1ns; print!("|{} {} {} {} {} {} {}\n", d.o[0], d.o[1], d.o[2], d.o[3], d.o[4], d.o[5], d.o[6]); } }
"#,
    );
    assert_eq!(
        lines,
        ["7192 48 14 23 321 654 3", "7192 48 14 29 921 154 3"]
    );
}

/// The loop goes over the elements as they were when it started, over a
/// packed vector as over an array, in hardware and in a test.
#[test]
fn the_body_may_write_the_array() {
    let (_, lines) = run(
        "snapshot",
        r#"module app;
use std::bits::unsigned;
entity E { a: [integer; 3] in, w: unsigned<4> in, o: integer out, n: integer out }
impl E {
  process { let v: [integer; 3] = a; let t: integer = 0; for e in v { v[2] = 50; t = t * 10 + e; } o = t; }
  process { let v: unsigned<4> = w; let t: integer = 0; for b in v { v = not v; t = t * 2; if b == '1' { t = t + 1; } } n = t; }
}
#[test] entity T {}
impl T { let a: [integer; 3] = [1, 2, 3]; let w: unsigned<4> = 0b1011; let d: E = E { .a = a, .w = w };
  process { await 1ns;
    let v: unsigned<4> = w; let t: integer = 0; for b in v { v = not v; t = t * 2; if b == '1' { t = t + 1; } }
    print!("|{} {} {}\n", d.o, d.n, t); } }
"#,
    );
    assert_eq!(lines, ["123 11 11"]);
}

/// Bounds a generic entity takes from its parameters.
#[test]
fn generic_entities() {
    let (diagnostics, lines) = run(
        "generic",
        r#"module app;
use std::bits::unsigned;
struct P { pub x: integer, pub y: unsigned<4> }
fn ones(v: unsigned) -> integer { let n: integer = 0; for b in v { if b == '1' { n = n + 1; } } return n; }
entity G<N: integer, W: integer> { m: [[unsigned<W>; 2]; N] in, ps: [P; N] in, w: unsigned<W> in, c: [integer; N] out,
  o: integer out, p: integer out, z: unsigned<W> out, n: integer out }
impl<N: integer, W: integer> G<N, W> {
  process { let t: integer = 0; for row in m { for e in row { t = t * 10 + integer(e); } } o = t; }
  process { let t: integer = 0; for e in ps { t = t * 100 + e.x * 10 + integer(e.y); } p = t; }
  process { let k: integer = 0; for e in ps { c[k] = e.x; k = k + 1; } }
  process { let k: integer = w::high; let v: unsigned<W> = w; for b in v { v[0] = '1'; z[k] = b; k = k - 1; } }
  n = ones(w);
}
#[test] entity T {}
impl T { let m: [[unsigned<4>; 2]; 3] = [[1, 2], [3, 4], [5, 6]]; let w: unsigned<4> = 0b0110;
  let ps: [P; 3] = [P { .x = 1, .y = 2 }, P { .x = 3, .y = 4 }, P { .x = 5, .y = 6 }];
  let d: G<3, 4> = G<3, 4> { .m = m, .ps = ps, .w = w };
  process { await 1ns; print!("|{} {} {} {} {} {} {}\n", d.o, d.p, d.c[0], d.c[1], d.c[2], d.z, d.n); } }
"#,
    );
    assert_eq!(lines, ["123456 123456 1 3 5 6 2"]);
    // Each element of `c` and `z` is written, whatever the elements are.
    assert!(!diagnostics.contains("W-P002"), "{diagnostics}");
}

/// A generate over a constant array builds one copy per element: instances,
/// signals, processes and concurrent statements, by the elements' values.
#[test]
fn generate_loops_over_constants() {
    let (_, lines) = run_with(
        "generate",
        r#"module app;
use std::bits::unsigned;
struct P { pub n: integer, pub on: Bool }
const V: [integer; 3] = [5, 6, 7];
const D: [integer; 5..3] = [1, 2, 3];
const M: [[integer; 2]; 3] = [[1, 2], [3, 4], [5, 6]];
const S: [P; 2] = [P { .n = 1, .on = true }, P { .n = 2, .on = false }];
const B: unsigned<4> = 0b1010;
const C: unsigned<4> = 0b0100;
entity Add<N: integer> { x: integer in, y: integer out }
impl<N: integer> Add<N> { y = x + N; }
entity E { x: integer in, a: [integer; 5..7] out, q: [integer; 5..7] out, m: integer out, d: [integer; 1..5] out,
  r: integer out, b: integer out, s: integer out, k: integer out, w8: unsigned<8> out, twice: integer out, one: integer out }
impl E {
  const W: [integer; 2] = [40, 50];
  for n in V { let s: Add<n> = Add<n> { .x = x, .y = a[n] }; }
  taps: for n in V { let w: integer; process { w = x * n; } q[n] = w; }
  for row in M { for e in row { if e == 4 { m = e * 100 + x; } } }
  rows: for row in M { process { let t: integer = 0; for e in row { t = t * 10 + e; } d[row[0]] = t + x; } }
  d[2] = 0; d[4] = 0;
  for w in W { if w == 40 { r = w + x; } }
  for e in D { if e == 1 { b = e + x; } }
  for p in S { if p.on { s = p.n * 10; } }
  process { let t: integer = 0; for e in B { t = t * 2; if e == '1' { t = t + 1; } } k = t; }
  for n in V { for j in 0..1 { if n == 6 and j == 1 { w8 = unsigned<8>(n); } } }
  for e in C { if e == '1' { one = x; } }
  for n in V { let t: integer = n * 2; if n == 7 { twice = t + x; } }
}
#[test] entity T {}
impl T { let x: integer = 1; let d: E = E { .x = x };
  process { for i in 1..2 { x = i; await 1ns; print!("|{} {} {} / {} {} {} / {} / {} {} {} / {} {} {} {} {} {} {}\n",
    d.a[5], d.a[6], d.a[7], d.q[5], d.q[6], d.q[7], d.m, d.d[1], d.d[3], d.d[5], d.r, d.b, d.s, d.k, d.w8, d.twice, d.one); } } }
"#,
        &["-o", "trace.vcd"],
    );
    assert_eq!(
        lines,
        [
            "6 7 8 / 5 6 7 / 401 / 13 35 57 / 41 2 10 10 6 15 1",
            "7 8 9 / 10 12 14 / 402 / 14 36 58 / 42 3 10 10 6 16 2",
        ]
    );
    // Its parts are named by index, as those of a loop over a range are.
    let trace = std::env::temp_dir()
        .join(format!("siox_for_in_generate_{}", std::process::id()))
        .join("trace.vcd");
    let trace = std::fs::read_to_string(trace).unwrap();
    assert!(trace.contains("taps[2]"), "{trace}");
    assert!(trace.contains("s_0"), "{trace}");
}

/// What the checks on drivers find follows the elements.
#[test]
fn drivers_latches_and_loops() {
    let entity = |body: &str| {
        format!(
            "module app;\nconst V: [integer; 3] = [0, 1, 2];\n\
             entity E {{ a: [integer; 3] in, o: [integer; 3] out, y: integer out }}\n\
             impl E {{ {body} }}\n\
             #[test] entity T {{}}\nimpl T {{ let a: [integer; 3] = [4, 5, 6]; let d: E = E {{ .a = a }};\n\
             process {{ await 1ns; print!(\"|{{}} {{}}\\n\", d.o[2], d.y); }} }}\n"
        )
    };
    let run = |name: &str, body: &str| run(name, &entity(body));
    // Every element written once: by a count, and by a constant's elements.
    for (name, body) in [
        (
            "count",
            "y = 1; process { let k: integer = 0; for e in a { o[k] = e; k = k + 1; } }",
        ),
        ("values", "y = 1; process { for k in V { o[k] = a[k]; } }"),
        ("generated", "y = 1; for k in V { o[k] = a[k]; }"),
    ] {
        let (diagnostics, lines) = run(name, body);
        assert_eq!(lines, ["6 1"], "{name}");
        assert!(!diagnostics.contains("[W-"), "{name}: {diagnostics}");
    }
    // Written only for some elements: a latch.
    let latch = "for k in V { o[k] = a[k]; } process { for e in a { if e == 5 { y = e; } } }";
    let (diagnostics, lines) = run("latch", latch);
    assert_eq!(lines, ["6 5"]);
    assert!(diagnostics.contains("W-P002"), "{diagnostics}");
    // Reading elements of what the process drives is a loop.
    let feedback = "for k in V { o[k] = a[k]; } process { let t: integer = 0; for e in o { t = t + e; } y = t + y; }";
    let found = scratch("feedback");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(found.join("tests.siox"), entity(feedback)),
            Emit::TestExecutable,
        )
        .with_output(found.join("tests")),
    );
    let diagnostics = compilation.render_diagnostics();
    assert!(diagnostics.contains("W-P010"), "{diagnostics}");
    let twice = rejected(
        "twice",
        &entity("for e in V { y = e; } for k in V { o[k] = 0; }"),
    );
    assert!(twice.contains("E-P014"), "{twice}");
}

/// A loop of no fixed length, or a generate over a signal, is an error that
/// says what to write.
#[test]
fn what_stays_an_error() {
    let entity = |body: &str| {
        format!(
            "module app;\nuse std::vec::Vec;\nuse std::string::String;\n\
             fn many(n: integer) -> Vec<integer> {{ let v: Vec<integer>; v.push(n); return v; }}\n\
             fn text() -> String {{ return \"abc\"; }}\n\
             entity E {{ a: [integer; 3] in, o: integer out }}\n\
             impl E {{ {body} }}\n#[test] entity T {{}}\nimpl T {{}}\n"
        )
    };
    for (name, body, message) in [
        ("vec", "process { let t: integer = 0; for e in many(a[0]) { t = t + e; } o = t; }",
         "a hardware `for` runs a fixed number of times, and `many(a[0])` (a Vec) decides its length at run time"),
        ("string", "process { let t: integer = 0; for c in text() { t = t + 1; } o = t; }",
         "a hardware `for` runs a fixed number of times, and `text()` (a String) decides its length at run time"),
        ("iterator", "process { let r: Range = 3..1; let t: integer = 0; for k in r { t = t + k; } o = t; }",
         "a hardware `for` runs a fixed number of times, and `r` (a Range) decides its length at run time"),
        ("signal", "for e in a { o = e; }",
         "a hardware `for` outside a process runs over a constant range or array, not `a`"),
        ("scalar", "for e in 5 { o = e; }", "a `for` loop needs a range or array, found integer"),
        ("write", "process { for e in a { e = 1; } o = 0; }", "cannot assign to `e`, which is a `for` loop variable"),
        ("element_type", "const V: [integer; 2] = [1, 2]; for e in V { let w: [integer; e]; process { w[0] = 1; } }",
         "a generate signal's type cannot depend on the loop variable `e`"),
    ] {
        let diagnostics = rejected(name, &entity(body));
        assert!(diagnostics.contains(message), "{name}: {diagnostics}");
    }
}
