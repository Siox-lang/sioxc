//! A value of a ranged integer type (`integer<0..255>`) lies in its range
//! wherever it is held or passed, not only in a whole local or signal (#975).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

const DECLARATIONS: &str = r#"module ranges;
use std::numeric::Byte;
struct Holder { pub b: Byte, pub c: integer }
struct Nested { pub h: Holder, pub l: [Byte; 2] }
struct Pair<T> { pub a: T, pub n: integer }
struct Parts { pub v: Vec<Byte>, pub o: Option<Byte> }
fn some(x: integer) -> Option<Byte> { return Some(x); }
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
    let source = format!(
        "{DECLARATIONS}#[test] entity T {{}}\nimpl T {{ process {{ let x: integer = 300; await 1ns; {body} }} }}\n"
    );
    run_source(name, source)
}

fn run_source(name: &str, source: String) -> String {
    let dir = std::env::temp_dir().join(format!("siox_ranges_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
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

/// The range of a type argument holds for every value of that type (#975).
#[test]
fn a_type_argument_keeps_its_range() {
    for (name, body) in [
        ("generic", "let p: Pair<Byte> = Pair<Byte> { .a = 1, .n = x }; p.a = x; print!(\"reached {}\", p.a);"),
        ("option", "let o: Option<Byte> = Some(x); print!(\"reached {}\", o.unwrap());"),
        ("option_result", "let o: Option<Byte> = some(x); print!(\"reached {}\", o.unwrap());"),
        ("literal", "let v: Vec<Byte> = [1, x]; print!(\"reached {}\", v[1]);"),
        ("from", "let v: Vec<Byte> = Vec<Byte>::from([1, x]); print!(\"reached {}\", v[1]);"),
        ("push", "let v: Vec<Byte> = [1]; v.push(x); print!(\"reached {}\", v[1]);"),
        ("store", "let v: Vec<Byte> = [1]; v[0] = x; print!(\"reached {}\", v[0]);"),
        ("insert", "let v: Vec<Byte> = [1]; v.insert(0, x); print!(\"reached {}\", v[0]);"),
        ("nested_push", "let v: Vec<Vec<Byte>> = [Vec<Byte>([1])]; v[0].push(x); print!(\"reached {}\", v[0][1]);"),
        ("nested_store", "let v: Vec<Vec<Byte>> = [Vec<Byte>([1])]; v[0][0] = x; print!(\"reached {}\", v[0][0]);"),
        ("part", "let v: Vec<Pair<Byte>> = [Pair<Byte> { .a = 1, .n = x }]; v[0].a = x; print!(\"reached {}\", v[0].a);"),
        ("in_field", "let p: Parts = Parts { .v = [1], .o = None }; p.v.push(x); print!(\"reached {}\", p.v[1]);"),
        ("option_field", "let p: Parts = Parts { .v = [1], .o = None }; p.o = Some(x); print!(\"reached {}\", p.o.unwrap());"),
        ("whole_array", "let i: [integer; 2] = [x, 1]; let b: [Byte; 2] = [1, 2]; b = i; print!(\"reached {}\", b[0]);"),
    ] {
        let output = run(name, body);
        assert!(
            output.contains("value 300 is outside declared range 0..255")
                && !output.lines().any(|line| line.starts_with("reached")),
            "{name}: {output}"
        );
    }
    let output = run(
        "type_arguments_inside",
        "let y: integer = x - 45; let v: Vec<Byte> = [1, y]; v.push(y - 1); v[0] = 2; \
         let w: Vec<Pair<Byte>> = [Pair<Byte> { .a = y, .n = x }]; w[0].n = x + 1; \
         let p: Parts = Parts { .v = v, .o = Some(y) }; p.v.push(3); let i: Vec<integer> = [x]; \
         print!(\"{} {} {} {} {} {} {} {}\", v[0], v[1], v[2], w[0].a, w[0].n, p.o.unwrap(), p.v::length, i[0]);",
    );
    assert!(
        output.contains("\n2 255 254 255 301 255 4 300\n"),
        "{output}"
    );
}

/// A sum type written in a struct literal takes the field's type: `None`
/// alone has no type argument, and the literal did not lower.
#[test]
fn a_sum_type_is_written_in_a_struct_literal() {
    let output = run(
        "sum_field",
        "let p: Pair<Option<integer>> = Pair<Option<integer>> { .a = None, .n = 1 }; let e: Bool = p.a.is_none(); \
         p.a = Some(x); let q: Parts = Parts { .v = [], .o = Some(7) }; \
         print!(\"{} {} {} {}\", e, p.a.unwrap(), q.o.unwrap(), q.v::length);",
    );
    assert!(output.contains("\ntrue 300 7 0\n"), "{output}");
}

/// A test's own signal keeps an array of ranged integers in the bits of their
/// range. Copied into an array of another range, each element is checked, and
/// copied into one of a wider range none is.
#[test]
fn an_array_signal_is_copied_into_another_range() {
    let source = |body: &str| {
        format!(
            "module narrowed;\n#[test] entity T {{}}\nimpl T {{ let u: [integer<0..3>; 2] = [1, 3]; \
             process {{ await 1ns; {body} }} }}\n"
        )
    };
    let inside = run_source(
        "narrowed_inside",
        source("u[1] = 2; await 1ns; let b: [integer<0..2>; 2] = u; let c: [integer<-9..9>; 2] = u; print!(\"{} {} {} {}\", b[0], b[1], c[0], c[1]);"),
    );
    assert!(inside.contains("\n1 2 1 2\n"), "{inside}");
    let outside = run_source(
        "narrowed_outside",
        source("let b: [integer<0..2>; 2] = u; print!(\"reached {}\", b[1]);"),
    );
    assert!(
        outside.contains("value 3 is outside declared range 0..2"),
        "{outside}"
    );
}

/// A whole value of a type without the range is checked where it is assigned
/// or passed: a runtime array, one in another, and a struct (#975).
#[test]
fn a_whole_value_is_checked_against_the_ranges_of_its_place() {
    let declarations = "fn first(v: Vec<Byte>) -> integer { return v[0]; }\n\
                        fn field(p: Pair<Byte>) -> integer { return p.a; }\n\
                        fn element(a: [Byte; 2]) -> integer { return a[0]; }\n\
                        fn result(a: Vec<integer>) -> Vec<Byte> { return a; }\n";
    let run = |name: &str, body: &str| {
        run_source(
            name,
            format!(
                "{DECLARATIONS}{declarations}#[test] entity T {{}}\nimpl T {{ process {{ \
                 let x: integer = 300; let y: integer = 7; let i: Vec<integer> = [y, x]; \
                 let q: Pair<integer> = Pair<integer> {{ .a = x, .n = x }}; {body} }} }}\n"
            ),
        )
    };
    for (name, body) in [
        (
            "whole_vec",
            "let b: Vec<Byte> = [2]; b = i; let r: integer = b[0];",
        ),
        (
            "whole_vec_let",
            "let b: Vec<Byte> = i; let r: integer = b[0];",
        ),
        (
            "whole_nested",
            "let o: Vec<Vec<integer>> = [i]; let b: Vec<Vec<Byte>> = o; let r: integer = b[0][0];",
        ),
        (
            "whole_struct",
            "let b: Pair<Byte> = q; let r: integer = b.a;",
        ),
        ("vec_argument", "let r: integer = first(i);"),
        ("struct_argument", "let r: integer = field(q);"),
        (
            "array_argument",
            "let a: [integer; 2] = [x, 1]; let r: integer = element(a);",
        ),
        ("vec_result", "let r: integer = result(i)[0];"),
        (
            "vec_field",
            "let p: Parts = Parts { .v = i, .o = None }; let r: integer = p.v[0];",
        ),
    ] {
        let output = run(name, &format!("{body} print!(\"reached {{}}\", r);"));
        assert!(
            output.contains("value 300 is outside declared range 0..255")
                && !output.lines().any(|line| line.starts_with("reached")),
            "{name}: {output}"
        );
    }
    let output = run(
        "whole_inside",
        "i[1] = y + 1; q.a = y; let b: Vec<Byte> = i; i[0] = x; let p: Pair<Byte> = q; \
         let e: Vec<Byte> = []; e = b; b[0] = 1; \
         print!(\"{} {} {} {} {} {}\", first(e), field(q), element([y, 2]), p.n, e[1], i[0]);",
    );
    assert!(output.contains("\n7 7 7 300 8 300\n"), "{output}");
}

/// What a function passes itself, a sum type by the payload it has, and the
/// integers in the structs of a runtime array (#975).
#[test]
fn recursion_payloads_and_arrays_of_structs_are_checked() {
    let declarations = "\
fn down(b: Byte, k: integer) -> integer { if k == 0 { return b; } return down(b + 100, k - 1); }
fn loops(b: Byte, k: integer) -> integer { let s: integer = 0; if k == 0 { return b; } for i in 1..2 { s = s + loops(b + 100, k - 1); } return s; }
fn wraps(o: Option<Byte>, k: integer) -> integer { if k == 0 { return o.unwrap(); } return wraps(Some(o.unwrap() + 100), k - 1); }
";
    let run = |name: &str, body: &str| {
        run_source(
            name,
            format!(
                "{DECLARATIONS}{declarations}#[test] entity T {{}}\nimpl T {{ process {{ \
                 let y: integer = 3; let x: integer = 300; let o: Option<integer> = Some(y); let b: Option<Byte> = None; \
                 let v: Vec<Pair<integer>> = [Pair<integer> {{ .a = y, .n = x }}, Pair<integer> {{ .a = y, .n = x }}]; \
                 {body} }} }}\n"
            ),
        )
    };
    for (name, body, value) in [
        ("recursive", "let r: integer = down(y, 3);", 303),
        ("recursive_loop", "let r: integer = loops(y, 3);", 303),
        ("recursive_payload", "let r: integer = wraps(o, 3);", 303),
        (
            "payload",
            "o = Some(x); b = o; let r: integer = b.unwrap();",
            300,
        ),
        (
            "struct_in_array",
            "v[1].a = x; let w: Vec<Pair<Byte>> = v; let r: integer = w[0].a;",
            300,
        ),
    ] {
        let output = run(name, &format!("{body} print!(\"reached {{}}\", r);"));
        assert!(
            output.contains(&format!("value {value} is outside declared range 0..255"))
                && !output.lines().any(|line| line.starts_with("reached")),
            "{name}: {output}"
        );
    }
    let output = run(
        "all_inside",
        "b = o; let c: Option<Byte> = b; o = None; b = o; let w: Vec<Pair<Byte>> = v; \
         print!(\"{} {} {} {} {} {} {}\", down(y, 2), loops(y, 2), wraps(c, 2), c, b, w[1].a, w[1].n);",
    );
    assert!(
        output.contains("\n203 812 203 Some(3) None 3 300\n"),
        "{output}"
    );
}

/// Whatever its elements are: a sum, or a struct, tuple or array that holds
/// arrays itself, at any depth.
#[test]
fn what_a_runtime_array_holds_is_checked() {
    const TYPES: &str = r#"
struct Many<T> { pub v: Vec<T> }
struct Deep<T> { pub n: integer, pub o: Option<Many<T>>, pub a: [Vec<T>; 2] }
enum Cases<T> { None, One(T), Rest(integer, Vec<T>) }
fn count(v: Vec<Option<Byte>>) -> integer { return v.len(); }
fn changed(x: integer) -> Vec<Many<Byte>> { let v: Vec<Many<integer>> = [Many { .v = [x] }]; v.push(Many { .v = [1] }); return v; }
fn same(v: Vec<Option<integer>>) -> Vec<Option<Byte>> { return v; }
fn negative(v: Vec<Option<integer<-4..-1>>>) -> integer { return v[0].unwrap(); }
"#;
    let run = |name: &str, body: &str| {
        let source = format!(
            "{}{TYPES}#[test] entity T {{}}\nimpl T {{ process {{ let x: integer = 300; await 1ns; {body} }} }}\n",
            DECLARATIONS.replace("use std::numeric::Byte;", "use std::numeric::Byte;\nuse std::collections::VecDeque;")
        );
        run_source(name, source)
    };
    for (name, body) in [
        ("sum", "let a: Vec<Option<integer>> = [None, Some(x)]; let b: Vec<Option<Byte>> = a;"),
        ("sum_assigned", "let a: Vec<Option<integer>> = [Some(x)]; let b: Vec<Option<Byte>>; b = a;"),
        ("sum_passed", "let a: Vec<Option<integer>> = [Some(x)]; print!(\"{}\", count(a));"),
        ("sum_returned", "let a: Vec<Option<integer>> = [Some(x)]; let b: Vec<Option<Byte>> = same(a);"),
        ("sum_nested", "let a: Vec<Vec<Option<integer>>> = [[None], [Some(x)]]; let b: Vec<Vec<Option<Byte>>> = a;"),
        ("sum_of_array", "let a: Vec<Option<Vec<integer>>> = [None, Some([1, x])]; let b: Vec<Option<Vec<Byte>>> = a;"),
        ("cases", "let a: Vec<Cases<integer>> = [Cases::None, Cases::Rest(900, [1, x])]; let b: Vec<Cases<Byte>> = a;"),
        ("holder", "let a: Vec<Many<integer>> = [Many { .v = [1, x] }]; let b: Vec<Many<Byte>> = a;"),
        ("holder_returned", "let b: Vec<Many<Byte>> = changed(x);"),
        ("holder_extended", "let a: Vec<Many<integer>> = [Many { .v = [x] }]; let b: Vec<Many<Byte>>; b.extend(a);"),
        ("deep_sum", "let a: Deep<integer>; a.o = Some(Many { .v = [x] }); let v: Vec<Deep<integer>> = [a]; let b: Vec<Deep<Byte>> = v;"),
        ("deep_array", "let a: Deep<integer>; a.a[1].push(x); let v: Vec<Deep<integer>> = [a]; let b: Vec<Deep<Byte>> = v;"),
        ("tuple", "let a: Vec<(integer, integer)> = [(x, 1), (1, x)]; let b: Vec<(integer, Byte)> = a;"),
        ("deque", "let a: VecDeque<Option<integer>>; a.push_back(Some(x)); let b: VecDeque<Option<Byte>> = a;"),
    ] {
        let out = run(name, body);
        assert!(out.contains("value 300 is outside declared range 0..255"), "{name}: {out}");
    }
    let out = run(
        "signs",
        "let a: Vec<Option<integer>> = [Some(0)]; print!(\"{}\", negative(a));",
    );
    assert!(
        out.contains("value 0 is outside declared range -4..-1"),
        "{out}"
    );
    // What lies in its range, or in a part without one, passes.
    let out = run(
        "in_range",
        "let a: Vec<Cases<integer>> = [Cases::None, Cases::Rest(x, [0, 255]), Cases::One(7)]; let b: Vec<Cases<Byte>> = a; \
         let c: Deep<integer>; c.n = x; c.o = Some(Many { .v = [3] }); c.a[1].push(4); \
         let v: Vec<Deep<integer>> = [c]; let d: Vec<Deep<Byte>> = v; \
         let n: Vec<Option<integer>> = [Some(-4)]; \
         print!(\"passed {} {} {} {} {}\", b.len(), d[0].n, d[0].a[1], d[0].o.unwrap().v, negative(n));",
    );
    assert!(out.contains("passed 3 300 [4] [3] -4"), "{out}");
}
