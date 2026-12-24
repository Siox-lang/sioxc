//! A value of a ranged integer type (`integer<0..255>`) lies in its range
//! wherever it is held or passed, not only in a whole local or signal (#975).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

const DECLARATIONS: &str = r#"module ranges;
use std::numeric::Byte;
struct Holder { pub b: Byte, pub c: integer }
struct Nested { pub h: Holder, pub l: [Byte; 2] }
fn bound(x: integer) -> Byte { let b: Byte = x; return b; }
fn returned(x: integer) -> Byte { return x; }
fn take(b: Byte) -> integer { return b + 1; }
fn looped(b: Byte) -> integer { let s: integer = 0; for i in 1..2 { s += b * i; } return s; }
fn show(b: Byte) { print!("reached {}", b); }
fn small(n: integer) -> integer { if n > 255 { return -1; } return take(n); }
fn low(n: integer<-4..-1>) -> integer { return n * 2; }
"#;

/// What the test process `body` prints and reports.
fn run(name: &str, body: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_ranges_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let source = format!(
        "{DECLARATIONS}#[test] entity T {{}}\nimpl T {{ process {{ let x: integer = 300; await 1ns; {body} }} }}\n"
    );
    let input = SourceInput::memory(dir.join(format!("{name}.siox")), source);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(input, Emit::TestExecutable)
            .with_tests(true)
            .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().expect("the test runs");
    let _ = std::fs::remove_file(&binary);
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

#[test]
fn a_value_outside_its_range_stops_the_run() {
    for (name, body) in [
        ("field", "let h: Holder = Holder { .b = x, .c = 1 };"),
        (
            "field_write",
            "let h: Holder = Holder { .b = 1, .c = 1 }; h.b = x;",
        ),
        ("element", "let a: [Byte; 2] = [x, 1];"),
        ("element_write", "let a: [Byte; 2] = [2, 1]; a[0] = x;"),
        (
            "indexed_write",
            "let a: [Byte; 2] = [2, 1]; let i: integer = x - 299; a[i] = x;",
        ),
        (
            "nested",
            "let n: Nested = Nested { .h = Holder { .b = 1, .c = 1 }, .l = [1, x] };",
        ),
        ("tuple", "let t: (Byte, integer) = (x, 1);"),
        ("bound", "let r: integer = bound(x);"),
        ("returned", "let r: integer = returned(x);"),
        ("argument", "let r: integer = take(x);"),
        ("loop_argument", "let r: integer = looped(x);"),
        ("procedure_argument", "show(x);"),
    ] {
        // The value is read, so that no part of it is dropped unused.
        let read = match name {
            "field" | "field_write" => "h.b",
            "element" | "element_write" => "a[0]",
            "indexed_write" => "a[1]",
            "nested" => "n.l[1]",
            "tuple" => "t.0",
            "procedure_argument" => "x",
            _ => "r",
        };
        let output = run(name, &format!("{body} print!(\"reached {{}}\", {read});"));
        assert!(
            output.contains("value 300 is outside declared range 0..255"),
            "{name}: {output}"
        );
        assert!(
            !output.lines().any(|line| line.starts_with("reached")),
            "{name}: {output}"
        );
    }
    let output = run("negative", "print!(\"reached {}\", low(x));");
    assert!(
        output.contains("value 300 is outside declared range -4..-1"),
        "{output}"
    );
}

#[test]
fn a_value_in_its_range_passes() {
    let output = run(
        "inside",
        "let y: integer = x - 45; let h: Holder = Holder { .b = y, .c = x }; h.b = y - 1; \
         let a: [Byte; 2] = [y, 0]; a[1] = h.b; let t: (Byte, integer) = (y, x); \
         print!(\"{} {} {} {} {} {}\", h.b, h.c, a[0], a[1], t.0, t.1); \
         print!(\"{} {} {} {} {}\", bound(y), returned(0), take(y), looped(y), low(y - 256)); \
         print!(\"{} {}\", small(y), small(x)); show(y);",
    );
    assert!(
        output.contains("254 300 255 254 255 300\n255 0 256 765 -2\n256 -1\nreached 255\n"),
        "{output}"
    );
}

/// A field narrower than an `integer` is read as its number (#975).
#[test]
fn a_ranged_field_is_read_into_an_integer() {
    let output = run(
        "field_read",
        "let h: Holder = Holder { .b = x - 45, .c = 0 }; h.c = h.b; let c: integer = 0; c = h.b; \
         let a: [integer; 2] = [h.b, 0]; a[1] = h.b; let t: (integer, Byte) = (h.b, h.b); \
         let s: (integer<-8..7>, integer) = (x - 305, 1); s.1 = s.0; \
         print!(\"{} {} {} {} {} {} {}\", h.c, c, a[0], a[1], t.0, t.1, s.1);",
    );
    assert!(
        output.contains("\n255 255 255 255 255 255 -5\n"),
        "{output}"
    );
}
