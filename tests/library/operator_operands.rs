//! An operator's own body, whatever is in it and whatever its operands are
//! written as: over the elements of an array, one after the other, where a
//! body that checks, prints or loops was an "invalid" value, and between
//! literals. A method that the operator's trait does not have is an error; it
//! was accepted, and the operator then had no lowering.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::ir::Calls;

/// Every way of running a call, and the debugger's.
const WAYS: [(Calls, bool); 4] = [
    (Calls::Chosen, false),
    (Calls::Called, false),
    (Calls::InPlace, false),
    (Calls::Chosen, true),
];

/// Compile `source` in a folder of its own and run it, or the diagnostics.
fn run(name: &str, source: &str, calls: Calls, debug: bool) -> Result<(bool, String), String> {
    let folder = format!(
        "siox_opbody_{name}_{calls:?}_{debug}_{}",
        std::process::id()
    );
    let dir = std::env::temp_dir().join(folder);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("tests");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("app.siox"), source),
            Emit::TestExecutable,
        )
        .with_tests(true)
        .with_debug(debug)
        .with_calls(calls)
        .with_output(&binary),
    );
    if !compilation.succeeded() {
        let diagnostics = compilation.render_diagnostics();
        return Err(format!("{diagnostics}{:?}", compilation.failure));
    }
    let output = std::process::Command::new(&binary).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = [output.stdout, output.stderr].concat();
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    ))
}

fn passes(name: &str, source: &str, lines: &[&str]) {
    for (calls, debug) in WAYS {
        let (passed, text) = run(name, source, calls, debug).unwrap();
        assert!(passed, "{name} ({calls:?}, {debug}): {text}");
        let printed: Vec<&str> = (text.lines())
            .filter(|line| {
                !line.is_empty() && !line.starts_with("running") && !line.starts_with("test ")
            })
            .collect();
        assert_eq!(printed, lines, "{name} ({calls:?}, {debug})");
    }
}

const ELEMENTS: &str = r#"module app;
use std::logic::*;
enum Tri { Lo, Hi, Bad }
fn shown(t: Tri) -> integer { match t { Tri::Lo => { return 0; } Tri::Hi => { return 1; } Tri::Bad => { return 2; } } }
impl And<Tri, Tri> for Tri { fn and(rhs: Tri) -> Tri { if self == Tri::Bad or rhs == Tri::Bad { error!("bad operand"); } if self == Tri::Lo { return Tri::Lo; } return rhs; } }
impl Or<Tri, Tri> for Tri { fn or(rhs: Tri) -> Tri { print!("or {} {}", shown(self), shown(rhs)); if self == Tri::Hi { return Tri::Hi; } return rhs; } }
impl Not<Tri> for Tri { fn not() -> Tri { let t: Tri = self; for i in 0..2 { if t == Tri::Lo { t = Tri::Hi; } else { t = Tri::Lo; } } return t; } }
struct P { pub a: integer, pub b: unsigned<4> }
impl And<P, P> for P { fn and(rhs: P) -> P { let t: integer = 0; for i in 1..rhs.a { t = t + self.a; } return P { .a = t, .b = self.b and rhs.b }; } }
fn make(k: integer) -> [Tri; 2] { print!("make {}", k); return [Tri::Hi, Tri::Lo]; }
"#;

fn elements(body: &str) -> String {
    format!("{ELEMENTS}#[test] entity T {{}} impl T {{ process {{ {body} }} }}")
}

#[test]
fn an_elements_operator_is_a_call_of_its_body() {
    passes(
        "and",
        &elements(
            "let x: [Tri; 2] = [Tri::Hi, Tri::Lo]; let y: [Tri; 2] = [Tri::Hi, Tri::Hi];
             let z: [Tri; 2] = x and y; print!(\"{} {}\", shown(z[0]), shown(z[1])); print!(\"{:?}\", x and y);",
        ),
        &["1 0", "[Hi, Lo]"],
    );
    passes(
        "or",
        &elements(
            "let x: [Tri; 2] = [Tri::Lo, Tri::Hi]; let y: [Tri; 2] = [Tri::Hi, Tri::Lo];
             let z: [Tri; 2] = x or y; print!(\"{} {}\", shown(z[0]), shown(z[1]));",
        ),
        &["or 0 1", "or 1 0", "1 1"],
    );
    passes(
        "not",
        &elements(
            "let x: [Tri; 2] = [Tri::Hi, Tri::Lo]; let z: [Tri; 2] = not x;
             print!(\"{} {}\", shown(z[0]), shown(z[1]));",
        ),
        &["0 1"],
    );
    passes(
        "structs",
        &elements(
            "let x: [P; 2] = [P { .a = 2, .b = 5 }, P { .a = 3, .b = 7 }]; let z: [P; 2] = x and x;
             print!(\"{} {} {} {}\", z[0].a, z[0].b, z[1].a, z[1].b);",
        ),
        &["4 5 9 7"],
    );
    passes(
        "nested",
        &elements(
            "let x: [[Tri; 2]; 2] = [[Tri::Lo, Tri::Hi], [Tri::Hi, Tri::Lo]];
             let z: [[Tri; 2]; 2] = x or x; let w: [[Tri; 2]; 2] = not x;
             print!(\"{} {} {} {}\", shown(z[0][0]), shown(z[0][1]), shown(z[1][0]), shown(w[1][1]));",
        ),
        &["or 0 0", "or 1 1", "or 1 1", "or 0 0", "0 1 1 1"],
    );
    passes(
        "operands",
        &elements(
            "let z: [Tri; 2] = make(1) or make(2); print!(\"{} {}\", shown(z[0]), shown(z[1]));",
        ),
        &["make 1", "make 2", "or 1 1", "or 0 0", "1 0"],
    );
}

#[test]
fn an_elements_check_stops_the_test() {
    let source =
        elements("let x: [Tri; 2] = [Tri::Hi, Tri::Bad]; print!(\"after {:?}\", x and x);");
    for (calls, debug) in WAYS {
        let (passed, text) = run("stops", &source, calls, debug).unwrap();
        assert!(
            !passed && text.contains("bad operand") && !text.contains("after"),
            "{text}"
        );
    }
}

#[test]
fn elements_in_hardware() {
    let source = format!(
        "{ELEMENTS}entity H {{ x: [Tri; 2] in, y: [Tri; 2] in, z: [Tri; 2] out, n: [Tri; 2] out,
    p: [P; 2] in, q: [P; 2] out }}
impl H {{ z = x and y; n = not x; q = p and p; }}
#[test] entity T {{}}
impl T {{
    let x: [Tri; 2] = [Tri::Hi, Tri::Lo]; let y: [Tri; 2] = [Tri::Hi, Tri::Hi];
    let z: [Tri; 2]; let n: [Tri; 2]; let q: [P; 2];
    let p: [P; 2] = [P {{ .a = 2, .b = 5 }}, P {{ .a = 3, .b = 7 }}];
    let h: H = H {{ .x = x, .y = y, .z = z, .n = n, .p = p, .q = q }};
    process {{
        await 1ns;
        print!(\"{{}} {{}} {{}} {{}} {{}} {{}}\", shown(z[0]), shown(z[1]), shown(n[0]), shown(n[1]), q[0].a, q[1].a);
        y[1] = Tri::Bad; await 1ns; print!(\"after\");
    }}
}}"
    );
    for (calls, debug) in WAYS {
        let (passed, text) = run("hardware", &source, calls, debug).unwrap();
        assert!(!passed && text.contains("1 0 0 1 4 9\n"), "{text}");
        assert!(
            text.contains("bad operand") && !text.contains("after"),
            "{text}"
        );
    }
}

const LITERALS: &str = r#"module app;
use std::logic::*;
struct Flip { pub on: Bool }
impl And<Flip, Logic> for Logic { fn and(rhs: Flip) -> Logic { if rhs.on { return not self; } return self; } }
struct V { pub x: integer, pub y: integer }
impl Add<V, V> for V { fn add(rhs: V) -> V { return V { .x = self.x + rhs.x, .y = self.y + rhs.y }; } }
impl Mul<V, V> for V { fn mul(rhs: V) -> V { print!("mul"); return V { .x = self.x * rhs.x, .y = self.y * rhs.y }; } }
impl Neg<V> for V { fn neg() -> V { return V { .x = -self.x, .y = -self.y }; } }
impl V { pub fn sum() -> integer { return self.x + self.y; } pub fn loopy() -> integer { let t: integer = 0; for i in 0..1 { t = t + self.x + self.y; } return t; } }
fn first(v: V) -> integer { return v.x; }
fn slow(v: V) -> integer { let t: integer = 0; for i in 0..1 { t = t + v.x; } return t; }
enum Shape { Dot, Box(integer), Pair(integer, integer) }
impl Add<Shape, integer> for integer { fn add(rhs: Shape) -> integer { match rhs { Shape::Dot => { return self; } Shape::Box(w) => { return self + w; } Shape::Pair(a, b) => { return self + a * b; } } } }
fn area(s: Shape) -> integer { match s { Shape::Dot => { return 0; } Shape::Box(w) => { return w; } Shape::Pair(a, b) => { return a * b; } } }
struct N { pub v: V, pub k: integer }
impl Add<N, N> for N { fn add(rhs: N) -> N { return N { .v = self.v + rhs.v, .k = self.k + rhs.k }; } }
"#;

#[test]
fn literals_are_operands_arguments_and_receivers() {
    let source = format!(
        "{LITERALS}#[test] entity T {{}}
impl T {{ process {{
    let b: Logic = '1'; let a: V = V {{ .x = 1, .y = 2 }};
    print!(\"{{}}\", b and Flip {{ .on = true }});
    print!(\"{{}} {{}}\", (a + V {{ .x = 10, .y = 20 }}).x, (V {{ .x = 10, .y = 20 }} + a).y);
    print!(\"{{}}\", (V {{ .x = 10, .y = 20 }} * V {{ .x = 1, .y = 2 }}).y);
    print!(\"{{}}\", (-V {{ .x = 10, .y = 20 }}).y);
    print!(\"{{}} {{}}\", first(V {{ .x = 10, .y = 20 }}), slow(V {{ .x = 10, .y = 20 }}));
    print!(\"{{}} {{}}\", V {{ .x = 10, .y = 20 }}.sum(), V {{ .x = 10, .y = 20 }}.loopy());
    print!(\"{{}} {{}} {{}}\", 5 + Shape::Box(3), 5 + Shape::Pair(3, 4), 5 + Shape::Dot);
    print!(\"{{}} {{}}\", area(Shape::Pair(3, 4)), area(Shape::Dot));
    let n: N = N {{ .v = V {{ .x = 1, .y = 2 }}, .k = 3 }};
    print!(\"{{}}\", (n + N {{ .v = V {{ .x = 10, .y = 20 }}, .k = 1 }}).v.y);
    a += V {{ .x = 1, .y = 2 }}; print!(\"{{}}\", a.x);
    print!(\"{{}}\", (1, 2) == (1, 2) and (1, 2) != (2, 1));
}} }}"
    );
    let lines = [
        "'0'", "11 22", "mul", "40", "-20", "10 20", "30 60", "8 17 5", "12 0", "22", "2", "true",
    ];
    passes("literals", &source, &lines);
    let source = format!("{LITERALS}{HARDWARE}");
    passes("literals_hardware", &source, &["'0' 13 15 -3 23 6"]);
}

const HARDWARE: &str = r#"entity H { a: Logic in, n: integer in, q: Logic out, x: integer out, y: integer out, z: integer out, w: integer out, m: integer out }
impl H { q = a and Flip { .on = true }; x = (V { .x = n, .y = 2 } + V { .x = 10, .y = 20 }).x; y = n + Shape::Pair(n, 4); z = (-V { .x = n, .y = 20 }).x; w = V { .x = n, .y = 20 }.sum(); m = first(V { .x = n, .y = 1 }) + area(Shape::Box(n)); }
#[test] entity G {} impl G { let a: Logic = '1'; let n: integer = 3; let q: Logic; let x: integer; let y: integer; let z: integer; let w: integer; let m: integer; let h: H = H { .a = a, .n = n, .q = q, .x = x, .y = y, .z = z, .w = w, .m = m };
 process { await 1ns; print!("{} {} {} {} {} {}", q, x, y, z, w, m); } }
"#;

#[test]
fn an_operators_impl_has_its_traits_method() {
    let refused = |name: &str, implementation: &str| {
        let source = format!(
            "module app; struct B {{ pub v: integer }}
{implementation}
#[test] entity T {{}} impl T {{ process {{ print!(\"ran\"); }} }}"
        );
        run(name, &source, Calls::Chosen, false).unwrap_err()
    };
    let missing = "missing `and`, which trait `And` requires";
    let implementation = "impl And<B, B> for B { fn apply(rhs: B) -> B { return self; } }";
    let text = refused("unnamed", implementation);
    assert!(text.contains(missing), "{text}");
    let text = refused("named", &format!("use core::ops::And; {implementation}"));
    assert!(text.contains(missing), "{text}");
}
