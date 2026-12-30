//! `[value; count]`, an array of one value repeated, as Rust writes it and as
//! VHDL's `(others => value)`: the value form of the type `[T; N]`.
#![cfg(feature = "cli")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};
use siox::syntax::ast::{Expr, ImplItem, Item, Stmt};
use std::process::Command;

fn compile(name: &str, source: &str) -> (Compilation, std::path::PathBuf) {
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("siox_array_fill_{name}_{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    let source = SourceInput::memory(dir.join("m.siox"), source);
    let request = CompileRequest::new(source, Emit::TestExecutable).with_output(dir.join("m"));
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(request);
    (compilation, dir.join("m"))
}

/// Runs the test in `source`: whether it passes, and all it prints.
fn run(name: &str, source: &str) -> (bool, String) {
    let (compilation, binary) = compile(name, source);
    let said = compilation.render_diagnostics();
    let failure = &compilation.failure;
    assert!(
        compilation.succeeded(),
        "{name}: {source}\n{said}{failure:?}"
    );
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text)
}

const DECLARED: &str = "module m;
use std::bits::*; use std::fixed::*; use std::logic::*; use std::linalg::*;
enum Color { Red, Green, Blue }
struct P { pub a: integer, pub b: Logic }
struct Q { pub xs: [integer; 2], pub v: unsigned<4> }
#[vector] struct Byte([Logic; 8]);
const N: integer = 3;
const ONE: Bit = '1';
const A: [integer; 3] = [4; N];
const V: unsigned<8> = ['1'; 8];
const W: Byte = { [ONE; 1], \"Z1Z\", ['0'; 4] };
const M: [[integer; 2]; 2] = [[9; 2]; 2];
fn next() -> integer { static let n: integer = 0; n = n + 1; return n; }
fn flip() -> Bit { static let n: Bit = '0'; n = not n; return n; }
fn sum(a: [integer]) -> integer { let s: integer = 0; for x in a { s = s + x; } return s; }
fn ends(a: [integer]) -> integer { return a::left * 10 + a::right; }
fn zeros() -> [integer; 2] { return [0; 2]; }
fn same<W: integer>(v: integer) -> [integer; W] { return [v; W]; }
";

/// What a process prints with an array filled in each kind of place.
#[test]
fn a_value_is_repeated_wherever_an_array_is_written() {
    let cases = [
        ("let a: [integer; 4] = [7; 4]; print!(\"{} {} {}\", a[0], a[3], a::length);", "7 7 4"),
        ("let m: [unsigned<8>; 2..5] = [0xAB; 2..5]; print!(\"{} {} {} {}\", m[2], m[5], m::low, m::high);", "171 171 2 5"),
        // Single bits into any vector, and into arrays of them.
        ("let v: unsigned<8> = ['1'; 8]; let s: signed<4> = ['1'; 4]; let f: ufixed<4, 2> = ['1'; 4]; let b: Byte = ['Z'; 8]; print!(\"{} {} {} {:?}\", v, s, real(f), b[7]);", "255 -1 3.75 'Z'"),
        ("let v: [Logic; 3] = ['X'; 3]; let b: [Bit; 3] = ['1'; 3]; print!(\"{} {}\", v, b);", "XXX 111"),
        ("let x: Bit = '1'; let l: Logic = 'Z'; let v: unsigned<4>; v = [x; 4]; let w: unsigned<4>; w = [l; 4]; let a: [Logic; 3]; a = [l; 3]; print!(\"{} {:?}{:?} {}\", v, w[0], w[3], a);", "15 'Z''Z' ZZZ"),
        ("let a: [[integer; 4]; 2] = [[0; 4]; 2]; a[1][2] = 5; print!(\"{} {} {}\", a[0][2], a[1][2], a[1][3]);", "0 5 0"),
        ("let c: [Color; 2] = [Color::Blue; 2]; let p: [P; 2] = [P { .a = 4, .b = 'Z' }; 2]; let o: [Option<integer>; 2] = [Option::Some(6); 2]; print!(\"{:?} {} {:?} {:?}\", c[1], p[1].a, p[0].b, o[1]);", "Blue 4 'Z' Some(6)"),
        // The count is any constant, and a range gives its labels.
        ("let a: [integer; 3] = [1; N]; let b: [integer; 6] = [2; N * 2]; let c: [integer; 3] = [3; a::length]; print!(\"{} {} {}\", a[2], b[5], c[2]);", "1 2 3"),
        ("let a: [integer] = [1; 3]; let b: [integer] = [1; 2..5]; let c: [integer] = [1; 5..2]; print!(\"{} {}{} {}{}\", a::length, b::left, b::right, c::left, c::right);", "3 25 52"),
        ("print!(\"{} {} {}\", sum([2; 3]), sum(zeros()), ends([1; 5..2]));", "6 0 52"),
        ("let a: [integer; 5] = same(8); print!(\"{} {}\", a[4], a::length);", "8 5"),
        // Text and vectors of a run-time length are copied for each element.
        ("let v: Vec<integer> = [4; 3]; v.push(1); let s: [String; 2] = [\"ab\"; 2]; s[0].push('c'); print!(\"{} {} {} {}\", v::length, v[2], s[0], s[1]);", "4 4 abc ab"),
        ("let x: Bit = '1'; let y: unsigned<2> = 1; let v: unsigned<6> = { [x; 4], y }; let w: [Logic; 3] = { ['Z'; 2], '0' }; let i: [integer; 3] = { [5; 2], 6 }; print!(\"{} {} {} {}\", v, w, i[1], i[2]);", "61 ZZ0 5 6"),
        ("let b: Byte = Byte(['1'; 8]); let u: unsigned<4> = unsigned<4>(['1'; 4]); let w: unsigned<8> = unsigned<8>(['1'; 4]); print!(\"{:?} {} {}\", b[0], u, w);", "'1' 15 15"),
        ("let a: [integer; 5] = [1; 5]; a[1..3] = [9; 3]; print!(\"{} {} {} {}\", a[0], a[1], a[3], a[4]);", "1 9 9 1"),
        ("let q: Q = Q { .xs = [3; 2], .v = ['1'; 4] }; print!(\"{} {}\", q.xs[1], q.v);", "3 15"),
        ("let s: integer = 0; for x in [4; 3] { s = s + x; } print!(\"{}\", s);", "12"),
        ("let a: [integer; 3] = [4; 3]; let v: unsigned<4> = 15; print!(\"{} {}\", a == [4; 3], v == ['1'; 4]);", "true true"),
        ("let v: Vector<integer, 3> = [2; 3]; print!(\"{}\", v[1]);", "2"),
        ("print!(\"{} {} {:?}{:?} {}\", A[2], V, W[0], W[1], M[1][1]);", "4 255 '1''Z' 9"),
        // The type `[T; N]`, told from a value by what follows it.
        ("print!(\"{} {}\", [Logic; 8]::length, [integer; 2..5]::left);", "8 2"),
        // Evaluated once, then copied.
        ("let a: [integer; 3] = [next(); 3]; let v: unsigned<3>; v = [flip(); 3]; print!(\"{} {} {} {} {:?}\", a[0], a[2], next(), v, flip());", "1 1 2 7 '0'"),
    ];
    let body: String = (cases.iter())
        .map(|(statements, _)| format!("    if true {{ {statements} }}\n"))
        .collect();
    let source = format!("{DECLARED}#[test] entity Tb {{}}\nimpl Tb {{ process {{\n{body}}} }}\n");
    let (passed, text) = run("places", &source);
    assert!(passed, "{text}");
    for ((statements, expected), line) in cases.iter().zip(text.lines().skip(2)) {
        assert_eq!(&line, expected, "{statements}");
    }
}

/// The value is worked out once: one that fails stops the test there, once.
#[test]
fn a_value_that_fails_fails_once() {
    let source = format!(
        "{DECLARED}#[test] entity Tb {{}}
impl Tb {{ process {{
    let d: unsigned<4> = 0; print!(\"before\");
    let a: [unsigned<4>; 3] = [unsigned<4>(1) / d; 3];
    print!(\"after {{}}\", a[0]);
}} }}
"
    );
    let (passed, text) = run("fails", &source);
    assert!(!passed && text.contains("before"), "{text}");
    assert!(!text.contains("\nafter"), "{text}");
    assert_eq!(text.matches("division by zero").count(), 1, "{text}");
}

/// In a design: a driver, a register, its first value and a connection, also
/// of a length that is the entity's parameter.
#[test]
fn a_design_fills_its_arrays() {
    let source = format!(
        "{DECLARED}entity E<W: integer> {{
    clk: Bit in, x: Logic in, n: integer in, a: [integer; 3] out, v: unsigned<W> out,
    r: [unsigned<4>; 3] out, k: [integer; W] out, p: [P; 2] out, i: unsigned<W> out
}}
impl<W: integer> E<W> {{
    a = [n; 3]; v = [x; W]; p = [P {{ .a = n, .b = x }}; 2];
    let q: [unsigned<4>; 3] = [5; 3]; let g: unsigned<W> = ['1'; W]; let m: [integer; W] = [2; W];
    r = q; i = g; k = m;
    process {{ if clk.rising() {{ q = [unsigned<4>(n); 3]; m = [n; W]; }} }}
}}
entity F {{ a: [integer; 4] in, v: unsigned<4> in, s: integer out, t: unsigned<4> out }}
impl F {{ s = a[0] + a[3]; t = v; }}
entity G {{ s: integer out }}
impl G {{ let n: integer = 7; let t: unsigned<4>; let f: F = {{ .a = [n; 4], .v = ['1'; 4], .s = s, .t = t }}; }}
#[test] entity Tb {{}}
impl Tb {{
    let clk: Bit = '0'; let x: Logic = 'Z'; let n: integer = 6;
    let a: [integer; 3]; let v: unsigned<4>; let r: [unsigned<4>; 3]; let k: [integer; 4];
    let p: [P; 2]; let i: unsigned<4>; let s: integer; let t: unsigned<4>; let u: integer;
    let e: E<4> = {{ .clk = clk, .x = x, .n = n, .a = a, .v = v, .r = r, .k = k, .p = p, .i = i }};
    let f: F = {{ .a = [4; 4], .v = ['1'; 4], .s = s, .t = t }}; let g: G = {{ .s = u }};
    process {{
        await 1ns;
        print!(\"{{}} {{:?}}{{:?}} {{}} {{}} {{}} {{:?}} {{}}\", a[2], v[3], v[0], r[2], k[3], p[1].a, p[1].b, i);
        print!(\"{{}} {{}} {{}}\", s, t, u);
        clk = '1'; x = '1'; await 1ns;
        print!(\"{{}} {{}} {{}}\", v, r[2], k[3]);
    }}
}}
"
    );
    let (passed, text) = run("design", &source);
    assert!(passed, "{text}");
    let lines: Vec<_> = text.lines().skip(2).take(3).collect();
    assert_eq!(lines, ["6 'Z''Z' 5 2 6 'Z' 15", "8 15 14", "15 6 6"]);
}

#[test]
fn what_is_no_fill_is_said() {
    for (statement, message) in [
        (
            "let a: [integer; 4] = [1; 3];",
            "cannot initialize [integer; 4] with [integer; 3]",
        ),
        (
            "let a: unsigned<4> = ['1'; 3];",
            "cannot initialize unsigned<4> with unsigned<3>",
        ),
        // Not a concatenation of four bytes: an array of them.
        (
            "let b: unsigned<8> = 1; let a: unsigned<32> = [b; 4];",
            "cannot initialize unsigned<32> with [unsigned<8>; 4]",
        ),
        (
            "let a: [integer; 2] = [1.5; 2];",
            "cannot initialize [integer; 2] with [real; 2]",
        ),
        (
            "let a: [unsigned<4>; 2] = [20; 2];",
            "`20` does not fit in unsigned<4>",
        ),
        (
            "let n: integer = 3; let a: [integer] = [1; n];",
            "the length of an array must be constant, and this is known only when the design runs",
        ),
        (
            "let a: [integer] = [1; 2.5];",
            "the length of an array must be constant, and this is not an `integer`",
        ),
        (
            "let a: [integer] = [1; 0];",
            "an array has at least 1 element",
        ),
        (
            "let a: [integer] = [1; 0 - 2];",
            "an array cannot have -2 elements",
        ),
        (
            "let a: [integer; 4] = [; 4];",
            "expected the value to repeat before `;`",
        ),
        (
            "let a: [integer; 4] = [7;];",
            "expected how many times after `;`",
        ),
        (
            "let a: [integer; 4] = [7; 4; 2];",
            "an array repeats one value",
        ),
        (
            "let a: [integer; 3]; a[0..1] = [next(); 2];",
            "a slice cannot be assigned the call",
        ),
    ] {
        let source =
            format!("{DECLARED}#[test] entity Tb {{}}\nimpl Tb {{ process {{ {statement} }} }}\n");
        let (compilation, _) = compile("refused", &source);
        let said = compilation.render_diagnostics();
        assert!(!compilation.succeeded(), "{statement}");
        let errors = said.lines().filter(|line| line.starts_with("error"));
        assert_eq!(errors.count(), 1, "{statement}: {said}");
        assert!(said.contains(message), "{statement}: {said}");
    }
}

/// A length that is a parameter is known where the entity is built.
#[test]
fn a_length_of_another_instance_is_said() {
    for (fill, count) in [
        ("v = ['1'; 2]; a = [1; W];", 2),
        ("v = ['1'; W]; a = [1; W + 1];", 5),
    ] {
        let source = format!(
            "{DECLARED}entity E<W: integer> {{ v: unsigned<W> out, a: [integer; W] out }}
impl<W: integer> E<W> {{ {fill} }}
#[test] entity Tb {{}}
impl Tb {{ let v: unsigned<4>; let a: [integer; 4]; let e: E<4> = {{ .v = v, .a = a }}; process {{ await 1ns; }} }}
"
        );
        let said = compile("instance", &source).0.render_diagnostics();
        let message = format!("has {count} elements, and the place it is written to has 4");
        assert_eq!(said.matches(&message).count(), 1, "{fill}: {said}");
    }
}

/// The value the first `let` of the process in `statement` is given.
fn parsed(statement: &str) -> Expr {
    let mut map = siox::diag::SourceMap::new();
    let text = format!("module m;\nimpl T {{ process {{ {statement} }} }}\n");
    let file = map.add("m.siox", text.clone());
    let mut sink = siox::diag::DiagnosticSink::default();
    let module = siox::syntax::parse_module(file, &text, &mut sink);
    assert!(!sink.has_errors(), "{statement}");
    let Item::Impl(body) = &module.items[0] else {
        panic!("{statement}");
    };
    let ImplItem::Process(process) = &body.items[0] else {
        panic!("{statement}");
    };
    let Stmt::Let(declaration) = &process.body.stmts[0] else {
        panic!("{statement}");
    };
    declaration.value.clone().unwrap()
}

/// `[T; N]` before `(` or `::` is the type, and `[T]` before `(` stays an
/// array of one name that is called.
#[test]
fn what_follows_the_bracket_tells_the_type() {
    assert!(matches!(parsed("let a: B = [x; 4];"), Expr::Repeat { .. }));
    assert!(matches!(
        parsed("let a: B = [x; 2..5];"),
        Expr::Repeat { .. }
    ));
    let Expr::Call { callee, .. } = parsed("let a: B = [Bit; 4](x);") else {
        panic!("a call");
    };
    assert!(matches!(*callee, Expr::Index { .. }));
    let Expr::Call { callee, .. } = parsed("let a: B = [[Bit; 4]; 2](x);") else {
        panic!("a call");
    };
    assert!(matches!(*callee, Expr::Index { base, .. } if matches!(*base, Expr::Index { .. })));
    let Expr::SysAttr { base, .. } = parsed("let a: B = [Logic; 8]::length;") else {
        panic!("an attribute");
    };
    assert!(matches!(*base, Expr::Index { .. }));
    let Expr::Call { callee, .. } = parsed("let a: B = [Logic](x);") else {
        panic!("a call");
    };
    assert!(matches!(*callee, Expr::Array { elems, .. } if elems.len() == 1));
    // An index stays one, of a fill too.
    let Expr::Index { base, .. } = parsed("let a: B = [x; 4][1];") else {
        panic!("an index");
    };
    assert!(matches!(*base, Expr::Repeat { .. }));
}

#[test]
fn it_is_printed_as_it_is_written() {
    for written in [
        "[x; 4]",
        "[[0; 4]; 2]",
        "[x + 1; N * 2]",
        "[0xAB; 2..5]",
        "{ [x; 4], y }",
    ] {
        let value = parsed(&format!("let a: B = {written};"));
        assert_eq!(siox::syntax::pretty::expr_string(&value), written);
    }
}

/// The value is in the design once, however often it is repeated.
#[test]
fn a_long_fill_is_no_larger_than_a_short_one() {
    let values = |count: &str| {
        let source = format!(
            "{DECLARED}#[test] entity Tb {{}}
impl Tb {{ process {{ let n: integer = next(); let a: {count}; print!(\"{{}}\", n); }} }}
"
        );
        let (compilation, _) = compile("long", &source);
        assert!(compilation.succeeded(), "{:?}", compilation.failure);
        compilation.design.unwrap().process_ir.values.len()
    };
    let short = values("[integer; 2] = [n + 1; 2]");
    assert_eq!(values("[integer; 65536] = [n + 1; 65536]"), short);
    let short = values("[[integer; 2]; 2] = [[n + 1; 2]; 2]");
    assert_eq!(values("[[integer; 256]; 256] = [[n + 1; 256]; 256]"), short);
}
