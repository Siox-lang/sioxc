//! A body over a width it takes from a parameter (`signed<x::length>`)
//! computes what the same lines compute at a written width.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_inlined_widths_{}", std::process::id()));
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
fn a_sum_wraps_before_it_is_compared_or_shifted() {
    let out = run(
        "wraps",
        r#"module wraps;
fn sum(x: signed, y: signed) -> Bool { let s: signed<x::length> = x + y; return s < 0; }
fn direct(x: signed, y: signed) -> Bool { return x + y < 0; }
fn shifted(x: signed, y: signed) -> signed { return (x + y) >> 1; }
#[test] entity Tb {}
impl Tb { process {
    let x: signed<4> = -8; let y: signed<4> = -7;
    print!("{} {} {}", sum(x, y), direct(x, y), shifted(x, y));
    y = 3;
    print!("{} {} {}", sum(x, y), direct(x, y), shifted(x, y));
} }
"#,
    );
    assert_eq!(out, ["false false 0", "true true -3"]);
}

#[test]
fn a_sum_wraps_in_hardware_too() {
    let out = run(
        "wraps_hw",
        r#"module wraps_hw;
fn sum(x: signed, y: signed) -> Bool { let s: signed<x::length> = x + y; return s < 0; }
fn direct(x: signed, y: signed) -> Bool { return x + y < 0; }
fn shifted(x: signed, y: signed) -> signed { return (x + y) >> 1; }
entity Dut { x: signed<4> in, y: signed<4> in, a: Bool out, b: Bool out, c: signed<4> out }
impl Dut { a = sum(x, y); b = direct(x, y); c = shifted(x, y); }
#[test] entity Tb {}
impl Tb {
    let x: signed<4> = -8; let y: signed<4> = -7;
    let a: Bool; let b: Bool; let c: signed<4>;
    let dut: Dut = { .x = x, .y = y, .a = a, .b = b, .c = c };
    process {
        await 1ns; print!("{} {} {}", a, b, c);
        y = 3; await 1ns; print!("{} {} {}", a, b, c);
    }
}
"#,
    );
    assert_eq!(out, ["false false 0", "true true -3"]);
}

#[test]
fn a_conversion_to_a_length_from_a_parameter_extends_the_sign() {
    let out = run(
        "extends",
        r#"module extends;
fn twice(x: signed) -> integer {
    let wide: signed<2 * x::length> = signed<2 * x::length>(x);
    if wide == -7 { return 1; }
    return 0;
}
fn square(x: signed) -> Bool {
    let wide: signed<2 * x::length> = signed<2 * x::length>(x);
    wide = wide * signed<2 * x::length>(x);
    return wide == 49;
}
#[test] entity Tb {}
impl Tb { process {
    let x: signed<4> = -7; print!("{} {}", twice(x), square(x));
    x = 7; print!("{} {}", twice(x), square(x));
} }
"#,
    );
    assert_eq!(out, ["1 true", "0 true"]);
}

#[test]
fn a_literal_beside_an_open_signed_word_is_positive() {
    let out = run(
        "literals",
        r#"module literals;
fn down(x: signed) -> signed { let m: signed<x::length> = x; m = m - 1; return m; }
fn below(x: signed) -> Bool { let m: signed<x::length> = x; m = m + 0; return m < 2; }
fn above(x: signed) -> Bool { let m: signed<x::length> = x; m = m + 0; return 2 < m; }
fn ones(x: unsigned) -> unsigned { let m: unsigned<x::length> = 0; return not m; }
#[test] entity Tb {}
impl Tb { process {
    for i in -2..3 {
        let x: signed<8> = i; let d: signed<8> = down(x);
        print!("{} {} {}", d, below(x), above(x));
    }
    let u: unsigned<8> = 5; print!("{}", ones(u));
} }
"#,
    );
    assert_eq!(
        out,
        [
            "-3 true false",
            "-2 true false",
            "-1 true false",
            "0 true false",
            "1 false false",
            "2 false true",
            "255"
        ]
    );
}

#[test]
fn a_type_holding_such_a_word_has_its_width() {
    let out = run(
        "held",
        r#"module held;
trait Pair { fn pair() -> Option<Self>; }
impl Pair for unsigned {
    fn pair() -> Option<unsigned> {
        let r: unsigned<self::length> = 1;
        let p: (unsigned<self::length>, Bool) = (self, true);
        r = p.0;
        if not p.1 { return None; }
        return Some(r);
    }
}
#[test] entity Tb {}
impl Tb { process {
    let u: unsigned<8> = 200; let r: Option<unsigned<8>> = u.pair(); print!("{}", r);
    let v: unsigned<3> = 6; let q: Option<unsigned<3>> = v.pair(); print!("{}", q);
} }
"#,
    );
    assert_eq!(out, ["Some(200)", "Some(6)"]);
}

#[test]
fn text_becomes_a_string_where_one_is_wanted() {
    let out = run(
        "texts",
        r#"module texts;
fn count(s: String, n: integer) -> integer {
    let at: integer = 0;
    while at < s::length and at < n { at = at + 1; }
    return at;
}
fn pick(n: integer) -> String { if n > 3 { return "abc"; } return "defgh"; }
#[test] entity Tb {}
impl Tb { process {
    print!("{} {}", count("four", 9), count("four", 2));
    print!("{} {}", pick(4).len(), pick(1).contains("fg"));
} }
"#,
    );
    assert_eq!(out, ["4 2", "3 true"]);
}
