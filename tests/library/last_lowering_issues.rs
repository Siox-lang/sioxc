//! Programs that checked and had no native lowering, from the retest of the
//! December 16-17 issues: #971 (a width that is no line in its parameter),
//! #953 (a function's `static let` of text or a `Vec`), #944
//! (`String::from`) and #973 (derived impls of generic newtypes).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_lowering_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("input.siox"), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test.bin")),
    );
    (dir, compilation)
}

/// Whether the tests pass, and what they print.
fn run(name: &str, source: &str) -> (bool, String) {
    let (dir, compilation) = compile(name, source);
    assert!(
        compilation.succeeded(),
        "{name}: {}{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(dir.join("test.bin"))
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text)
}

/// `print!` ends its line; the words are what is compared.
fn prints(name: &str, source: &str, expected: &str) {
    let (ok, text) = run(name, source);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(ok && text.contains(expected), "{name}: {text}");
}

fn rejected(name: &str, source: &str, expected: &[&str]) {
    let (dir, compilation) = compile(name, source);
    let _ = std::fs::remove_dir_all(&dir);
    let text = compilation.render_diagnostics();
    assert!(!compilation.succeeded(), "{name} compiled");
    for part in expected {
        assert!(text.contains(part), "{name}: no {part:?} in {text}");
    }
}

/// `K` of `unsigned<K * K>` and `unsigned<1 << K>` is the one value that gives
/// the argument's width.
#[test]
fn a_width_that_is_no_line_finds_its_parameter() {
    prints(
        "search",
        r#"module m;
use std::bits::unsigned;
fn root<K: integer>(v: unsigned<K * K>) -> integer { return K; }
fn log2<K: integer>(v: unsigned<(1 << K)>) -> integer { return K; }
fn mixed<K: integer>(v: unsigned<K * K + 2 * K + 1>) -> integer { return K; }
fn line<K: integer>(v: unsigned<2 * K + 1>) -> integer { return K; }
fn both<K: integer>(v: unsigned<K * K>, k: unsigned<K>) -> integer { return K; }
fn low<K: integer>(v: unsigned<K * K>) -> unsigned<8> { return resize(v[K - 1..0], 8); }
entity E { a: unsigned<9> in, b: unsigned<8> in, x: integer out, y: integer out }
impl E { x = root(a); y = log2(b); }
#[test] entity Tb {}
impl Tb {
    let a: unsigned<9> = 5; let b: unsigned<8> = 5;
    let e: E = { .a = a, .b = b };
    process {
        await 1ns;
        let one: unsigned<1> = 1; let c: unsigned<16> = 0xABCD; let k: unsigned<3> = 1;
        print!("{} {} {} {} {}", root(a), log2(b), log2(one), mixed(c), line(a));
        print!("{} {} hw {} {}", both(a, k), low(c), e.x, e.y);
    }
}
"#,
        "3 3 0 3 4 3 13 hw 3 3",
    );
    for (name, width) in [
        ("none", "K * K"),
        ("two", "K / 2"),
        ("apart", "(K - 8) * (K - 8) - 1"),
    ] {
        rejected(
            name,
            &format!(
                "module m;\nuse std::bits::unsigned;\nfn f<K: integer>(v: unsigned<{width}>) -> integer {{ return K; }}\n#[test] entity Tb {{}}\nimpl Tb {{ process {{ let v: unsigned<8> = 5; print!(\"{{}}\", f(v)); }} }}\n"
            ),
            &[],
        );
    }
}

/// A function's `static let` of text or a `Vec` is one runtime value every
/// call shares (#953).
#[test]
fn a_function_static_holds_text_and_vectors() {
    prints(
        "statics",
        r#"module m;
fn log(x: String) -> integer {
    static let items: Vec<String> = [];
    items.push(x);
    return items.len();
}
fn last(x: integer) -> integer {
    static let seen: Vec<integer> = [7, 8];
    let before: integer = seen[seen.len() - 1];
    seen.push(x);
    return before;
}
fn grow(x: String) -> String {
    static let text: String = "start";
    text.push_str(x);
    return text;
}
fn unset(x: String) -> integer {
    static let text: String;
    text.push_str(x);
    return text.len();
}
fn count() -> integer { static let n: integer = 5; n = n + 1; return n; }
#[test] entity Tb {}
impl Tb {
    process {
        let a: integer = log("a"); let b: integer = log("b");
        print!("{} {} {} {} {}", a, b, last(1), last(2), last(3));
        let g: String = grow("ab"); await 1ns; let h: String = grow("c");
        print!("{} {} {} {} {} {}", g, h, unset("xy"), unset("z"), count(), count());
    }
}
"#,
        "1 2 8 1 2 startab startabc 2 3 6 7",
    );
}

/// A test's own `Vec` starts from a literal as a process's does, and two
/// functions may each have a `static let` of one name.
#[test]
fn a_tests_own_vector_starts_from_a_literal() {
    prints(
        "test_storage",
        r#"module m;
fn up() -> integer { static let n: integer = 5; n = n + 1; return n; }
fn down() -> integer { static let n: integer = 5; n = n - 1; return n; }
#[test] entity Tb {}
impl Tb {
    let v: Vec<integer> = [1, 2];
    let e: Vec<integer> = [];
    let t: Vec<String> = ["ab", "c"];
    let s: String = "start";
    process {
        v.push(3); e.push(9); t.push("de"); s.push_str("x");
        print!("{} {} {} {}", v.len(), v[0], v[2], e[0]);
        print!("{} {} {} {}", t.len(), t[0], t[2], s);
        print!("{} {} {}", up(), up(), down());
    }
}
"#,
        "3 1 3 9 3 ab de startx 6 7 4",
    );
}

/// `String::from` and `String(..)` of fixed text or a `String`, wherever the
/// result goes (#944).
#[test]
fn a_string_is_built_from_text() {
    prints(
        "string_from",
        r#"module m;
fn size(x: String) -> integer { return x.len(); }
fn same(x: String) -> String { return x; }
pub struct Named { pub s: String }
#[test] entity Tb {}
impl Tb {
    process {
        let s: String = String::from("abc");
        let t: String = "xy";
        let c: [Char; 3] = "pqr";
        let h: Named = Named { .s = String::from("in") };
        let e: String = String::from("");
        let f: String = same("");
        print!("{} {} {} {}", s, s.len(), String::from(t), String::from(c));
        print!("{} {} {}", String("def"), String(t).len(), String::from("four").len());
        print!("{} {} {}", size(String::from("four")), h.s, String::from("a") == String("a"));
        print!("[{}] {} [{}] {}", e, e.len(), f, Vec<integer>::from([10, 20, 30]).len());
        s.push_str("d");
        print!("{} {}", s, t);
    }
}
"#,
        "abc 3 xy pqr def 2 4 4 in true [] 0 [] 3 abcd xy",
    );
}

/// A generic newtype of a fixed-point format or of a sized array is built by
/// its written type, compares by its derived impls, and tells a generic
/// function its parameters (#973).
#[test]
fn a_generic_newtype_builds_and_compares() {
    prints(
        "newtypes",
        r#"module m;
use std::bits::unsigned;
use std::fixed::{sfixed, ufixed};
use std::float::float;
#[derive(Eq, Ord)] pub struct Fixed<W: integer, F: integer>(sfixed<W, F>);
#[derive(Eq, Ord)] pub struct Positive<W: integer, F: integer>(ufixed<W, F>);
#[derive(Eq)] pub struct Float<W: integer, M: integer>(float<W, M>);
#[derive(Eq, Ord)] pub struct Tag<W: integer>(unsigned<W>);
#[derive(Eq)] pub struct Bits<W: integer>([Bit; W]);
#[derive(Eq)] pub struct Row<T, N: integer>([T; N]);
fn format<W: integer, F: integer>(a: Fixed<W, F>) -> integer { return W * 100 + F; }
fn width<W: integer>(a: Tag<W>) -> integer { return W; }
fn inner<W: integer>(a: Tag<W>) -> unsigned<W> { return unsigned<W>(a); }
entity E { a: Fixed<8, 4> in, b: Fixed<8, 4> in, same: Bool out, less: Bool out }
impl E { same = a == b; less = a < b; }
#[test] entity Tb {}
impl Tb {
    let x: Fixed<8, 4> = Fixed<8, 4>(sfixed<8, 4>(1.5));
    let y: Fixed<8, 4> = Fixed<8, 4>(sfixed<8, 4>(-1.5));
    let e: E = { .a = y, .b = x };
    process {
        let a: Fixed<8, 4> = Fixed<8, 4>(sfixed<8, 4>(1.5));
        let p: Positive<8, 4> = Positive<8, 4>(ufixed<8, 4>(2.5));
        let q: Positive<8, 4> = Positive<8, 4>(ufixed<8, 4>(2.25));
        let f: Float<32, 23> = Float<32, 23>(float<32, 23>(0.5));
        let g: Float<32, 23> = Float<32, 23>(float<32, 23>(0.5));
        let t: Tag<8> = Tag<8>(unsigned<8>(5));
        let b: Bits<2> = Bits<2>(['1', '0']);
        let c: Bits<2> = Bits<2>(['1', '1']);
        let r: Row<integer, 3> = Row<integer, 3>([4, 5, 6]);
        await 1ns;
        print!("{} {} {} {}", x == a, x == y, y < x, x < y);
        print!("{} {} {} {}", p == q, q < p, f == g, t == Tag<8>(unsigned<8>(5)));
        print!("{} {} {} {}", b == Bits<2>(['1', '0']), b == c, r == Row<integer, 3>([4, 5, 6]), r.0[2]);
        print!("{} {} {} hw {} {}", format(a), width(t), inner(t), e.same, e.less);
    }
}
"#,
        "true false true false false true true true true false true 6 804 8 5 hw false true",
    );
}
