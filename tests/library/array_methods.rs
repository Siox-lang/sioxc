//! The eager methods of fixed arrays (`core::array`) and of `Vec`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_array_methods_{}", std::process::id()));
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
fn an_array_is_searched() {
    let out = run(
        "searched",
        r#"module searched;
#[test] entity Tb {}
impl Tb { process {
    let xs: [integer; 4] = [3, -1, 4, -1];
    print!("{} {} {} {}", xs.contains(4), xs.contains(9), xs.position(-1), xs.position(9));
    print!("{} {}", xs.count(-1), xs.count(0));
    let r: [integer; 3..0] = [4, 3, 2, 1];
    print!("{} {}", r.position(4), r[3]);
    let s: [signed<8>; 2] = [-128, 5];
    print!("{} {}", s.contains(-128), s.position(5));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "true false Some(1) None",
            "2 0",
            "Some(3) 4",
            "true Some(1)"
        ]
    );
}

#[test]
fn an_array_changes_in_place() {
    let out = run(
        "changed",
        r#"module changed;
#[test] entity Tb {}
impl Tb { process {
    let xs: [integer; 5] = [3, -1, 4, 1, 5];
    xs.reverse(); print!("{}", xs);
    xs.swap(0, 4); print!("{}", xs);
    xs.sort(); print!("{}", xs);
    xs.fill(7); print!("{}", xs);
    let one: [integer; 1] = [2];
    one.reverse(); one.sort(); print!("{}", one);
    let ts: [String; 3] = ["b", "a", "c"];
    ts.sort(); print!("{}", ts);
    let g: [[integer; 2]; 2] = [[1, 2], [3, 4]];
    g[0].reverse(); g.reverse(); print!("{}", g);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "[5, 1, 4, -1, 3]",
            "[3, 1, 4, -1, 5]",
            "[-1, 1, 3, 4, 5]",
            "[7, 7, 7, 7, 7]",
            "[2]",
            "[a, b, c]",
            "[[3, 4], [2, 1]]"
        ]
    );
}

/// A sum has the elements' type, so it wraps where `+` does.
#[test]
fn an_array_is_summed_and_ordered() {
    let out = run(
        "summed",
        r#"module summed;
#[test] entity Tb {}
impl Tb { process {
    let xs: [integer; 3] = [3, -7, 5];
    print!("{} {} {}", xs.sum(), xs.min(), xs.max());
    let one: [integer; 1] = [2]; print!("{} {} {}", one.sum(), one.min(), one.max());
    let u: [unsigned<8>; 2] = [200, 100]; print!("{} {} {}", u.sum(), u.min(), u.max());
    let s: [signed<8>; 3] = [-3, 100, 5]; print!("{} {} {}", s.sum(), s.min(), s.max());
    let r: [real; 3] = [1.5, -2.0, 0.25]; print!("{} {} {}", r.sum(), r.min(), r.max());
} }
"#,
    );
    assert_eq!(
        out,
        [
            "1 Some(-7) Some(5)",
            "2 Some(2) Some(2)",
            "44 Some(100) Some(200)",
            "102 Some(-3) Some(100)",
            "-0.25 Some(-2) Some(1.5)"
        ]
    );
}

#[test]
fn a_sorted_array_is_searched_by_halves() {
    let out = run(
        "halves",
        r#"module halves;
#[test] entity Tb {}
impl Tb { process {
    let xs: [integer; 4] = [-5, 1, 3, 5];
    print!("{} {} {}", xs.binary_search(-5), xs.binary_search(5), xs.binary_search(2));
    print!("{} {}", xs.binary_search(-9), xs.binary_search(9));
} }
"#,
    );
    assert_eq!(out, ["Ok(0) Ok(3) Err(2)", "Err(0) Err(4)"]);
}

/// A character literal is the variant of the element it is compared with or
/// stored as, not its `Char`; an enum compares without an `Eq` of its own.
#[test]
fn an_array_of_an_enum_takes_literals() {
    let out = run(
        "variants",
        r#"module variants;
enum Color { Red, Green, Blue }
fn same<T: Eq<T>>(a: T, b: T) -> Bool { return a == b; }
#[test] entity Tb {}
impl Tb { process {
    let b: [Bit; 3] = "101";
    print!("{} {} {}", b.count('1'), b.contains('0'), b.position('0'));
    let l: [Logic; 3] = "1Z0";
    l.reverse(); print!("{} {} {}", l, l.position('Z'), l.contains('X'));
    l.fill('1'); print!("{}", l);
    let g: [[Bit; 3]; 2] = ["101", "010"];
    print!("{} {}", g.contains("010"), g.contains("111"));
    let c: [Color; 2] = [Color::Red, Color::Blue];
    print!("{} {}", c.contains(Color::Green), c.position(Color::Blue));
    let v: Vec<Bit> = []; v.push('1'); v.push('0');
    print!("{} {}", v.contains('0'), v.count('1'));
    print!("{} {}", same(b[0], '1'), same('0', b[0]));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "2 true Some(1)",
            "0Z1 Some(1) false",
            "111",
            "true false",
            "false Some(1)",
            "true 1",
            "true false"
        ]
    );
}

#[test]
fn array_methods_in_hardware() {
    let out = run(
        "hw",
        r#"module hw;
entity Dut<N: integer> {
    xs: [signed<8>; N] in, v: signed<8> in, bits: [Logic; 4] in,
    found: Bool out, back: [signed<8>; N] out, full: [signed<8>; N] out,
    sum: signed<8> out, least: signed<8> out, most: signed<8> out,
    at: Option<integer> out, ones: integer out,
}
impl<N: integer> Dut<N> {
    found = xs.contains(v);
    sum = xs.sum();
    least = xs.min().unwrap_or(0);
    most = xs.max().unwrap_or(0);
    at = xs.position(v);
    ones = bits.count('1');
    process {
        let turned: [signed<8>; N] = xs;
        turned.reverse();
        back = turned;
        turned.fill(v);
        full = turned;
    }
}
#[test] entity Tb {}
impl Tb {
    let xs: [signed<8>; 4] = [1, -2, 3, 120]; let v: signed<8> = 3; let bits: [Logic; 4] = "1Z01";
    let found: Bool; let back: [signed<8>; 4]; let full: [signed<8>; 4];
    let sum: signed<8>; let least: signed<8>; let most: signed<8>;
    let at: Option<integer>; let ones: integer;
    let dut: Dut<4> = { .xs = xs, .v = v, .bits = bits, .found = found, .back = back, .full = full,
        .sum = sum, .least = least, .most = most, .at = at, .ones = ones };
    process {
        await 1ns;
        print!("{} {} {} {} {} {} {} {}", found, back, full, sum, least, most, at, ones);
        v = -9; xs[3] = -128; bits = "0000"; await 1ns;
        print!("{} {} {} {} {} {} {} {}", found, back, full, sum, least, most, at, ones);
    }
}
"#,
    );
    assert_eq!(
        out,
        [
            "true [120, 3, -2, 1] [3, 3, 3, 3] 122 -2 120 Some(2) 2",
            "false [-128, 3, -2, 1] [-9, -9, -9, -9] -126 -128 3 None 0"
        ]
    );
}

#[test]
fn a_vec_is_searched_and_summed() {
    let out = run(
        "vectors",
        r#"module vectors;
#[test] entity Tb {}
impl Tb { process {
    let v: Vec<integer> = [3, -2, 5, 3];
    print!("{} {} {} {}", v.position(3), v.position(9), v.count(3), v.sum());
    print!("{} {}", v.min(), v.max());
    v.swap(1, 2); print!("{}", v);
    v.sort(); print!("{} {} {}", v, v.binary_search(5), v.binary_search(4));
    v.fill(-7); print!("{}", v);
    let e: Vec<integer> = []; e.fill(1);
    print!("{} {} {} {} {}", e.len(), e.sum(), e.min(), e.max(), e.binary_search(1));
    let s: Vec<signed<8>> = [100, -128, 100];
    print!("{} {} {} {}", s.min(), s.max(), s.sum(), s.position(-128));
    let t: Vec<String> = ["b", "a"];
    print!("{} {} {}", t.min(), t.position("a"), t.binary_search("c"));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Some(0) None 2 9",
            "Some(-2) Some(5)",
            "[3, 5, -2, 3]",
            "[-2, 3, 3, 5] Ok(3) Err(3)",
            "[-7, -7, -7, -7]",
            "0 0 None None Err(0)",
            "Some(-128) Some(100) 72 Some(1)",
            "Some(a) Some(1) Err(2)"
        ]
    );
}

/// As in Rust, an array's own method comes before one every type has from a
/// program's trait; the others stay.
#[test]
fn an_arrays_own_method_comes_first() {
    let out = run(
        "first",
        r#"module first;
trait Tally { fn count() -> integer; fn tally() -> integer; }
impl<T> Tally for T { fn count() -> integer { return 99; } fn tally() -> integer { return 7; } }
#[test] entity Tb {}
impl Tb { process {
    let xs: [integer; 2] = [1, 1]; print!("{} {}", xs.count(1), xs.tally());
    let v: Vec<integer> = [1, 1]; print!("{} {}", v.count(1), v.tally());
    let n: integer = 3; print!("{}", n.count());
} }
"#,
    );
    assert_eq!(out, ["2 7", "2 7", "99"]);
}

/// A method is there only for elements its impl's bound takes, and a fixed
/// array still does not grow.
#[test]
fn a_method_needs_its_elements_operator() {
    for (name, body, message) in [
        (
            "sum_tuples",
            "let t: [(integer, integer); 1] = [(1, 2)]; print!(\"{}\", t.sum().0);",
            "`sum` needs `T: Add<T, T>`",
        ),
        (
            "sum_chars",
            "let v: Vec<Char> = ['a']; print!(\"{}\", v.sum());",
            "`sum` needs `T: Add<T, T>`",
        ),
        (
            "sort_arrays",
            "let g: [[integer; 1]; 1] = [[1]]; g.sort(); print!(\"{}\", g);",
            "`sort` needs `T: Ord<T>`",
        ),
        (
            "push",
            "let xs: [integer; 1] = [1]; xs.push(2); print!(\"{}\", xs);",
            "`[integer; 1]` has no method `push`",
        ),
    ] {
        let source =
            format!("module {name};\n#[test] entity Tb {{}}\nimpl Tb {{ process {{ {body} }} }}\n");
        let (ok, diagnostics, _) = build(name, &source);
        assert!(
            !ok && diagnostics.contains(message),
            "{name}: {diagnostics}"
        );
    }
}
