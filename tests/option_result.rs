//! `Option` and `Result` beyond the basics: Rust's methods
//! that take no closure, and equality, in testbenches and hardware; and the
//! forms they rest on: `T::f()` on a type parameter, a parameter only the
//! result binds, and a literal for a `[Char]` parameter of a called function.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_option_result_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

/// What the test prints, line by line, without the runner's own lines.
fn run(name: &str, source: &str) -> Vec<String> {
    let (ok, diagnostics, binary) = build(name, source);
    assert!(ok, "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{text}");
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn option_methods() {
    let out = run(
        "option",
        r#"module option;
#[test] entity Tb {}
impl Tb { process {
    let a: Option<integer> = Some(3);
    let b: Option<integer> = None;
    let c: Option<integer> = Some(4);
    print!("{} {} {}", a.expect("no a"), a.unwrap_or_default(), b.unwrap_or_default());
    print!("{} {} {}", a.or(c), b.or(c), b.or(b));
    print!("{} {} {} {}", a.xor(b), b.xor(c), a.xor(c), b.xor(b));
    print!("{} {} {}", a.and(c), a.and(b), b.and(c));
    print!("{} {}", a.ok_or("none"), b.ok_or("none"));
    print!("{} {}", a.zip(c), a.zip(b));
    let deep: Option<Option<integer>> = Some(a);
    let hollow: Option<Option<integer>> = Some(b);
    print!("{} {}", deep.flatten(), hollow.flatten());
    let taken: Option<integer> = a.take();
    print!("{} {} {}", taken, a, a.take());
    let before: Option<integer> = a.replace(7);
    let then: Option<integer> = a.replace(8);
    print!("{} {} {}", before, then, a);
    let s: Option<String> = Some("abc");
    let n: Option<String> = None;
    print!("{} {} <{}>", s.or(n), n.ok_or("no text"), n.unwrap_or_default());
    let held: Option<String> = s.take();
    print!("{} {}", held, s);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "3 3 0",
            "Some(3) Some(4) None",
            "Some(3) Some(4) None None",
            "Some(4) None None",
            "Ok(3) Err(none)",
            "Some((3, 4)) None",
            "Some(3) None",
            "Some(3) None None",
            "None Some(7) Some(8)",
            "Some(abc) Err(no text) <>",
            "Some(abc) None",
        ]
    );
}

#[test]
fn result_methods() {
    let out = run(
        "result",
        r#"module result;
#[test] entity Tb {}
impl Tb { process {
    let a: Result<integer, integer> = Ok(3);
    let b: Result<integer, integer> = Err(4);
    print!("{} {}", a.expect("x"), b.expect_err("a longer message"));
    print!("{} {} {} {}", a.ok(), b.ok(), a.err(), b.err());
    print!("{} {} {}", a.and(b), b.and(a), a.and(a));
    print!("{} {} {}", a.or(b), b.or(a), b.or(b));
    print!("{} {}", a.unwrap_or_default(), b.unwrap_or_default());
    let deep: Result<Result<integer, integer>, integer> = Ok(b);
    let outer: Result<Result<integer, integer>, integer> = Err(9);
    print!("{} {}", deep.flatten(), outer.flatten());
    let t: Result<integer, String> = Err("bad");
    print!("{} {}", t.err(), t.expect_err("y"));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "3 4",
            "Some(3) None None Some(4)",
            "Err(4) Err(4) Ok(3)",
            "Ok(3) Ok(3) Err(4)",
            "3 0",
            "Err(4) Err(9)",
            "Some(bad) bad",
        ]
    );
}

#[test]
fn equality_compares_what_they_hold() {
    let out = run(
        "equality",
        r#"module equality;
struct P { pub x: integer, pub y: integer }
impl Eq<P> for P { fn eq(rhs: P) -> Bool { return self.x == rhs.x; } }
#[test] entity Tb {}
impl Tb { process {
    let a: Option<integer> = Some(3);
    let b: Option<integer> = None;
    let c: Option<integer> = Some(3);
    print!("{} {} {} {} {}", a == b, a == c, b == b, a != c, b != a);
    print!("{} {} {} {}", a == Some(3), a == Some(4), b == None, Some(3) == a);
    let r: Result<integer, String> = Err("bad");
    let o: Result<integer, String> = Ok(3);
    print!("{} {} {} {}", r == Err("bad"), r == Err("worse"), r == o, o == Ok(3));
    let s: Option<String> = Some("abc");
    print!("{} {}", s == Some("abc"), s == Some("abd"));
    let u: Option<unsigned<8>> = Some(200);
    print!("{} {}", u == Some(200), u == Some(201));
    let p: Option<P> = Some(P { .x = 1, .y = 2 });
    let q: Option<P> = Some(P { .x = 1, .y = 3 });
    print!("{}", p == q);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "false true true false true",
            "true false true true",
            "true false false true",
            "true false",
            "true false",
            "true",
        ]
    );
}

#[test]
fn hardware_uses_them() {
    let out = run(
        "hardware",
        r#"module hardware;
fn half(n: integer) -> Option<integer> {
    if n % 2 == 0 { return Some(n / 2); }
    return None;
}
entity Dut { a: integer<0..100> in, y: integer<0..100> out, e: Bool out, d: integer<0..100> out }
impl Dut {
    y = half(a).or(Some(99)).unwrap_or_default();
    e = half(a) == Some(5);
    d = half(a).ok_or(a).err().unwrap_or(0);
}
#[test] entity Tb {}
impl Tb {
    let a: integer<0..100> = 0;
    let y: integer<0..100>;
    let e: Bool;
    let d: integer<0..100>;
    let dut: Dut = { .a = a, .y = y, .e = e, .d = d };
    process {
        a = 10; await 1ns; print!("{} {} {}", y, e, d);
        a = 7; await 1ns; print!("{} {} {}", y, e, d);
    }
}
"#,
    );
    assert_eq!(out, ["5 true 0", "99 false 7"]);
}

#[test]
fn expect_fails_with_its_message() {
    for (name, body, wanted) in [
        (
            "expect_none",
            r#"let n: Option<integer> = None; print!("{}", n.expect("no value here"));"#,
            "no value here",
        ),
        (
            "expect_err",
            r#"let r: Result<integer, integer> = Err(4); print!("{}", r.expect("m"));"#,
            "m: 4",
        ),
        (
            "expect_ok",
            r#"let r: Result<integer, String> = Ok(4); print!("{}", r.expect_err("m"));"#,
            "m: 4",
        ),
    ] {
        let source =
            format!("module {name};\n#[test] entity Tb {{}}\nimpl Tb {{ process {{ {body} }} }}\n");
        let (ok, diagnostics, binary) = build(name, &source);
        assert!(ok, "{diagnostics}");
        let output = Command::new(&binary).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{text}");
        assert!(
            text.lines().any(|line| line.trim() == wanted),
            "{wanted} in {text}"
        );
    }
}

/// `T::f()` calls the function of the type `T` stands for, which the
/// arguments bind or, with none that can, the type the result is taken as.
#[test]
fn a_type_parameters_static_functions() {
    let out = run(
        "statics",
        r#"module statics;
trait Make { static fn make(n: integer) -> Self; }
struct S { pub x: integer }
impl Make for S { static fn make(n: integer) -> S { return S { .x = n }; } }
impl Make for integer { static fn make(n: integer) -> integer { return n + 1; } }
impl Make for unsigned {
    static fn make(n: integer) -> unsigned {
        let r: unsigned<Self::length> = unsigned<Self::length>(n + 1);
        return r;
    }
}
impl Default for S { static fn default() -> S { return S { .x = 5 }; } }
fn like<T: Make>(x: T, n: integer) -> T { return T::make(n); }
fn made<T: Make>(n: integer) -> T { return T::make(n); }
fn tried<T: Make>(n: integer) -> Result<T, integer> {
    if n > 9 { return Err(n); }
    return Ok(T::make(n));
}
fn blank<T>(x: T) -> T { return T::default(); }
struct W { pub n: integer }
impl W { pub fn conv<T: Make>() -> T { return T::make(self.n); } }
#[test] entity Tb {}
impl Tb { process {
    let s: S = S { .x = 1 };
    print!("{} {}", like(s, 8), like(2, 8));
    let i: integer = made(4);
    let u: unsigned<8> = made(255);
    print!("{} {}", i, u);
    let r: Result<unsigned<8>, integer> = tried(4);
    let e: Result<integer, integer> = tried(14);
    print!("{} {}", r, e);
    let w: W = W { .n = 6 };
    let c: integer = w.conv();
    print!("{}", c);
    let t: String = "abc";
    let b: Bool = true;
    let v: [integer; 2] = [1, 2];
    print!("{} {} <{}> {} {}", blank(s), blank(4), blank(t), blank(b), blank(v));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "S { x: 8 } 9",
            "5 0",
            "Ok(5) Err(14)",
            "7",
            "S { x: 5 } 0 <> false [0, 0]",
        ]
    );
}

/// The parameter of a called function is text of the literal's own length.
#[test]
fn a_literal_for_a_text_parameter() {
    let out = run(
        "text",
        r#"module text;
fn show(n: integer, m: [Char]) { print!("{} {} {}", n, m, m::length); }
#[test] entity Tb {}
impl Tb { process { show(1, "a"); show(2, "bcd"); } }
"#,
    );
    assert_eq!(out, ["1 a 1", "2 bcd 3"]);
}

/// A sum type's variants share their bits: printing or copying one reads
/// only the variant it holds. The 1 of an `Err(1)` was taken for the first
/// runtime array, copied, and came back as another number.
#[test]
fn only_the_held_variant_is_read() {
    let out = run(
        "held",
        r#"module held;
#[test] entity Tb {}
impl Tb { process {
    let e: Result<String, integer> = Err(99999);
    let t: Result<String, integer> = Ok("text");
    print!("{} {}", e, t);
    let v: Vec<integer> = [7, 8];
    let r: Result<Vec<integer>, integer> = Err(1);
    let q: Result<Vec<integer>, integer> = r;
    print!("{} {}", r, q);
    r = Ok(v);
    q = r;
    v.push(9);
    print!("{} {} {}", r, q, v);
    let o: Option<Result<Vec<integer>, integer>> = Some(Err(1));
    let p: Option<Result<Vec<integer>, integer>> = Some(Ok([4]));
    let n: Option<Result<Vec<integer>, integer>> = None;
    print!("{} {} {}", o, p, n);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Err(99999) Ok(text)",
            "Err(1) Err(1)",
            "Ok([7, 8]) Ok([7, 8]) [7, 8, 9]",
            "Some(Err(1)) Some(Ok([4])) None",
        ]
    );
}
