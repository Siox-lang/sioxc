//! Functions that call each other, whatever they are: free functions,
//! methods, associated functions, operators and generic ones. A method and a
//! helper that did gave 1 for 5: the base case, `W(1)` of `struct
//! W(unsigned<8>)`, was as wide as the literal in it, and so was all that was
//! selected beside it.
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
        "siox_cycles_{name}_{calls:?}_{debug}_{}",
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

const FUNCTIONS: &str = r#"module app;
use std::logic::*;
struct W(unsigned<8>);
fn n(w: W) -> unsigned<8> { return unsigned<8>(w); }
fn fb(a: W, b: W) -> W;
fn fa(a: W, b: W) -> W { if n(b) == 0 { return W(1); } return fb(a, W(n(b) - 1)); }
fn fb(a: W, b: W) -> W { let r: W = fa(a, b); return W(n(r) + 1); }
fn hm(a: W, b: W) -> W;
fn c2(a: W, b: W) -> W;
fn e2(a: W, k: integer) -> integer;
impl W { pub fn m2(b: W) -> W;
  pub static fn s2(a: W, b: W) -> W;
  pub fn mh(b: W) -> W { let r: W = hm(self, b); return W(n(r) + 1); }
  pub fn m1(b: W) -> W { if n(b) == 0 { return W(1); } return self.m2(W(n(b) - 1)); }
  pub fn m2(b: W) -> W { let r: W = self.m1(b); return W(n(r) + 1); }
  pub static fn s1(a: W, b: W) -> W { if n(b) == 0 { return W(1); } return W::s2(a, W(n(b) - 1)); }
  pub static fn s2(a: W, b: W) -> W { let r: W = W::s1(a, b); return W(n(r) + 1); }
  pub fn c1(b: W) -> W { if n(b) == 0 { return W(1); } return c2(self, W(n(b) - 1)); }
  pub fn c3(b: W) -> W { let r: W = self.c1(b); return W(n(r) + 1); }
  pub fn e1(k: integer) -> integer { if k == 0 { return integer(n(self)); } return e2(self, k - 1) + 1; }
  pub fn alt(b: W) -> W { if n(self) == 0 { return b; } let k: W = W(n(self) - 1); return k.alt(W(n(b) + 2)); }
}
fn hm(a: W, b: W) -> W { if n(b) == 0 { return W(1); } return a.mh(W(n(b) - 1)); }
fn c2(a: W, b: W) -> W { return a.c3(b); }
fn e2(a: W, k: integer) -> integer { let t: integer = a.e1(k); return t; }
fn help(a: W, b: W) -> W;
impl Mul<W, W> for W { fn mul(rhs: W) -> W { let r: W = help(self, rhs); return W(n(r) + 1); } }
fn help(a: W, b: W) -> W { if n(b) == 0 { return W(1); } return a * W(n(b) - 1); }
impl Add<W, W> for W { fn add(rhs: W) -> W { if n(rhs) == 0 { return W(1); } return self - W(n(rhs) - 1); } }
impl Sub<W, W> for W { fn sub(rhs: W) -> W { let r: W = self + rhs; return W(n(r) + 1); } }
fn down(a: W) -> W;
impl Neg<W> for W { fn neg() -> W { if n(self) == 0 { return W(1); } let r: W = down(self); return W(n(r) + 1); } }
fn down(a: W) -> W { return -W(n(a) - 1); }
trait Copyish { fn val() -> integer; }
fn g2<T: Copyish>(x: T, k: integer) -> integer;
fn g1<T: Copyish>(x: T, k: integer) -> integer { if k == 0 { return x.val(); } return g2(x, k - 1) + 1; }
fn g2<T: Copyish>(x: T, k: integer) -> integer { let r: integer = g1(x, k); return r; }
fn v1(x: unsigned<8>, k: integer) -> integer { if k == 0 { return integer(x); } return v1(x, k - 1) + 1; }
fn v2(x: unsigned<8>, k: integer) -> unsigned<8> { if k == 0 { return x; } return v2(x, k - 1) + 1; }
fn v3(x: unsigned<8>, k: integer) -> unsigned<8> { if k == 0 { return x; } return v3(x, k - 1); }
fn v4(x: unsigned<8>) -> unsigned<8> { return v4(x); }
impl Copyish for W { fn val() -> integer { return integer(n(self)); } }
impl Copyish for integer { fn val() -> integer { return self; } }
struct Box2 { pub v: integer }
fn bx(b: Box2, k: integer) -> integer;
impl Box2 { pub fn a(k: integer) -> integer { if k == 0 { return self.v; } return bx(self, k - 1) + 1; } }
fn bx(b: Box2, k: integer) -> integer { let r: integer = b.a(k); return r; }
fn eb(k: integer) -> integer;
fn ea(k: integer) -> integer { if k == 0 { return 100; } return eb(k - 1) + 1; }
fn eb(k: integer) -> integer { let r: integer = ea(k); return r; }
"#;

const CALLS: [(&str, &str); 17] = [
    ("v1(30, 5)", "35"),
    ("v2(30, 5)", "35"),
    ("v3(x, 5)[4]", "'X'"),
    ("n(fa(a, a))", "4"),
    ("n(a.mh(a))", "5"),
    ("n(a.m1(a))", "4"),
    ("n(W::s1(a, a))", "4"),
    ("n(a.c1(a))", "4"),
    ("a.e1(4)", "7"),
    ("n(a.alt(W(1)))", "7"),
    ("n(a * a)", "5"),
    ("n(a + a)", "4"),
    ("n(-a)", "4"),
    ("g1(a, 5)", "8"),
    ("g1(20, 5)", "25"),
    ("b.a(6)", "46"),
    ("ea(9)", "109"),
];

#[test]
fn every_cycle_of_calls_returns_through_all_of_them() {
    let prints: String = CALLS
        .iter()
        .map(|(call, _)| format!("print!(\"{call} = {{}}\", {call});\n"))
        .collect();
    let source = format!(
        "{FUNCTIONS}#[test] entity T {{}}
impl T {{ process {{ let a: W = W(3); let x: unsigned<8> = \"000X0000\"; let b: Box2 = Box2 {{ .v = 40 }};\n{prints} }} }}"
    );
    for (calls, debug) in WAYS {
        let (passed, text) = run("every", &source, calls, debug).unwrap();
        assert!(passed, "{text}");
        for (call, value) in CALLS {
            let line = format!("{call} = {value}");
            assert!(
                text.lines().any(|l| l == line),
                "{line} ({calls:?}, {debug}): {text}"
            );
        }
    }
}

/// Hardware has no recursion: an error, never a value.
#[test]
fn hardware_that_calls_a_cycle_is_an_error() {
    for (name, call) in [
        ("functions", "fa(W(a), W(a))"),
        ("methods", "W(a).mh(W(a))"),
        ("operators", "W(a) * W(a)"),
        ("itself", "W(v2(a, integer(a)))"),
        ("endless", "W(v4(a))"),
    ] {
        let source = format!(
            "{FUNCTIONS}entity D {{ a: unsigned<8> in, q: unsigned<8> out }}
impl D {{ q = n({call}); }}
#[test] entity T {{}}
impl T {{ let a: unsigned<8> = 3; let q: unsigned<8>; let d: D = D {{ .a = a, .q = q }};
    process {{ await 1ns; print!(\"{{}}\", q); }} }}"
        );
        let error = run(name, &source, Calls::Chosen, false).unwrap_err();
        assert!(error.contains("recurs"), "{name}: {error}");
    }
}

/// One that ends for constants is expanded that far.
#[test]
fn hardware_expands_a_recursion_that_ends_for_constants() {
    let source = format!(
        "{FUNCTIONS}entity D {{ a: unsigned<8> in, q: unsigned<8> out }}
impl D {{ q = v2(a, 5); }}
#[test] entity T {{}}
impl T {{ let a: unsigned<8> = 3; let q: unsigned<8>; let d: D = D {{ .a = a, .q = q }};
    process {{ await 1ns; assert_eq!(q, 8); }} }}"
    );
    for (calls, debug) in WAYS {
        let (passed, text) = run("ends", &source, calls, debug).unwrap();
        assert!(passed, "{text}");
    }
}

/// A newtype over a sized vector is as wide as that, whatever it is made of.
#[test]
fn a_constructor_has_the_width_of_its_newtype() {
    let source = "module app;
use std::logic::*;
struct W(unsigned<8>);
fn total(b: W) -> W {
    let t: unsigned<8> = 0;
    for i in 0..3 { t = t + unsigned<8>(b); if t > 250 { return W(9); } }
    return W(t);
}
fn picked(b: W) -> W { if unsigned<8>(b) == 0 { return W(1); } return total(b); }
fn chosen(b: unsigned<8>) -> W { return if b == 0 { W(1) } else { total(W(b)) }; }
entity D { a: unsigned<8> in, q: unsigned<8> out }
impl D { q = unsigned<8>(picked(W(a))); }
#[test] entity T {}
impl T {
    let p: unsigned<8> = 30; let q: unsigned<8>; let d: D = D { .a = p, .q = q };
    process {
        let a: W = W(30); let y: unsigned<4> = 9; let r: integer = 7;
        let e: W = if unsigned<8>(a) == 0 { W(1) } else { total(a) };
        await 1ns;
        print!(\"{} {} {} {}\", unsigned<8>(picked(a)), unsigned<8>(chosen(30)), unsigned<8>(e), q);
        print!(\"{} {} {}\", W(1)::length, W(y)::length, W(r)::length);
        print!(\"{:b} {:b} {:b}\", W(300), W(y), W(\"10101010\"));
    }
}
";
    for (calls, debug) in WAYS {
        let (passed, text) = run("widths", source, calls, debug).unwrap();
        assert!(passed, "{text}");
        for line in ["120 120 120 120", "8 8 8", "101100 1001 10101010"] {
            assert!(
                text.lines().any(|l| l == line),
                "{line} ({calls:?}, {debug}): {text}"
            );
        }
    }
}
