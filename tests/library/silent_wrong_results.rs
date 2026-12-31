//! Programs that compiled and gave a wrong answer, from the retest of the
//! December 16-17 issues: #949 (a specialized impl's static member), #956 (a
//! run-time index past a slice), #957 (`::ascending` of negative labels),
//! #955 (`}` in format strings) and #958 (a value no port takes, on an
//! instance assigned to an array element).

#![cfg(feature = "llvm")]

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, SourceInput};

fn compile(name: &str, source: &str) -> (std::path::PathBuf, Compilation) {
    let dir = std::env::temp_dir().join(format!("siox_silent_{name}_{}", std::process::id()));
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

/// The impls of one type share an owner and a member name, and the last one
/// declared answered every static call.
#[test]
fn a_static_call_selects_the_specialized_impl() {
    prints(
        "static",
        r#"module m;
pub struct Tag<T, N: integer> { pub x: T, pub arr: [Bit; N] }
impl<T> Tag<T, 3> {
    pub static fn id(v: T) -> integer { return 30; }
    pub static fn size() -> unsigned<3> { return 5; }
}
impl<T> Tag<T, 7> {
    pub static fn id(v: T) -> integer { return 70; }
    pub static fn size() -> unsigned<12> { return 2000; }
}
type Three = Tag<integer, 3>;
macro id_of($n: expr) { Tag<integer, $n>::id(1) }
entity E { a: integer out, b: integer out }
impl E { a = Tag<integer, 3>::id(1); b = Tag<integer, 7>::id(1); }
#[test] entity Tb {}
impl Tb {
    let e: E = {};
    process {
        await 1ns;
        print!("tb {} {} hw {} {} macro {} {}", Tag<integer, 3>::id(1), Tag<integer, 7>::id(1), e.a, e.b, id_of!(3), id_of!(7));
        print!(" alias {}", Three::id(1));
        print!(" size {} {}", Tag<integer, 3>::size(), Tag<integer, 7>::size());
    }
}
"#,
        "tb 30 70 hw 30 70 macro 30 70 alias 30 size 5 2000",
    );
}

/// Where no impl covers the application there is no function to call, as for
/// a method; another application's answered.
#[test]
fn a_static_call_needs_an_impl_for_its_application() {
    rejected(
        "uncovered",
        "module m;\npub struct Tag<N: integer> { pub arr: [Bit; N] }\n\
         impl Tag<3> { pub static fn id() -> integer { return 30; } }\n\
         impl Tag<7> { pub static fn id() -> integer { return 70; } }\n\
         #[test] entity Tb {}\nimpl Tb { process { print!(\"{}\", Tag<5>::id()); } }\n",
        &[
            "error[E-P001]",
            "has no function `id`",
            "only for other arguments",
        ],
    );
}

/// A specialized constructor's result is laid out as its own impl's type.
#[test]
fn a_specialized_constructor_builds_its_own_type() {
    prints(
        "make",
        r#"module m;
pub struct Tag<T, N: integer> { pub x: T, pub arr: [Bit; N], pub tag: integer }
impl<T> Tag<T, 3> { pub static fn make(v: T) -> Tag<T, 3> { return Tag<T, 3> { .x = v, .arr = "010", .tag = 30 }; } }
impl<T> Tag<T, 7> { pub static fn make(v: T) -> Tag<T, 7> { return Tag<T, 7> { .x = v, .arr = "0000001", .tag = 70 }; } }
#[test] entity Tb {}
impl Tb { process {
    let t: Tag<integer, 3> = Tag<integer, 3>::make(4);
    let s: Tag<integer, 7> = Tag<integer, 7>::make(5);
    print!("{} {} {} {:?} | {} {} {} {:?}", t.x, t.arr::length, t.tag, t.arr[1], s.x, s.arr::length, s.tag, s.arr[6]);
} }
"#,
        "4 3 30 '1' | 5 7 70 '1'",
    );
}

/// `arr[1..3][i]` was checked against `arr`, so an index past the slice read
/// and overwrote its neighbours.
#[test]
fn a_run_time_index_stays_inside_the_slice() {
    let case = |index: &str, body: &str| {
        format!(
            "module m;\n#[test] entity Tb {{}}\nimpl Tb {{ process {{\n\
             let arr: [integer; 6] = [10, 20, 30, 40, 50, 60]; let i: integer = {index};\n{body}\n}} }}\n"
        )
    };
    for (name, index) in [("low", "0"), ("high", "4")] {
        for (kind, body) in [
            (
                "read",
                "let l: integer = arr[1..3][i]; print!(\"past {}\", l);",
            ),
            ("write", "arr[1..3][i] = 999; print!(\"past {}\", arr[0]);"),
        ] {
            let (ok, text) = run(&format!("{name}_{kind}"), &case(index, body));
            // The failure quotes the source line, `past {}` included.
            let went_on = ["past 10", "past 50", "past 999"];
            assert!(
                !ok && !went_on.iter().any(|past| text.contains(past)),
                "{name} {kind}: {text}"
            );
            assert!(
                text.contains(&format!("index {index} is outside declared range 1..3")),
                "{name} {kind}: {text}"
            );
        }
    }
    prints(
        "inside",
        r#"module m;
entity H { i: integer in, clk: Logic in, y: integer out, d: integer out, b: Logic out, w: [integer; 6] out }
impl H {
    let a: [integer; 6] = [10, 20, 30, 40, 50, 60];
    let u: unsigned<8> = 0b10110010;
    y = a[1..3][i];
    d = a[4..2][i + 1];
    b = u[5..2][i + 1];
    process { if clk.rising() { w[2..4][i + 1] = 7; } }
}
#[test] entity Tb {}
impl Tb {
    let i: integer = 2; let clk: Logic = '0';
    let h: H = { .i = i, .clk = clk };
    process {
        let arr: [integer; 6] = [10, 20, 30, 40, 50, 60];
        let neg: [integer; -3..2] = [1, 2, 3, 4, 5, 6];
        let u: unsigned<8> = 0b10110010;
        await 1ns; clk = '1'; await 1ns;
        arr[1..3][i] = 99;
        print!("tb {} {} {} {} {:?}", arr[2], arr[1..3][i + 1], arr[4..2][i], neg[-2..0][i - 3], u[5..2][i]);
        print!(" hw {} {} {:?} {} {}", h.y, h.d, h.b, h.w[3], h.w[2]);
    }
}
"#,
        "tb 99 40 99 3 '0' hw 30 40 '0' 7 0",
    );
    let (ok, text) = run(
        "hardware_past",
        r#"module m;
entity H { i: integer in, y: integer out }
impl H { let a: [integer; 6] = [10, 20, 30, 40, 50, 60]; y = a[1..3][i]; }
#[test] entity Tb {}
impl Tb { let i: integer = 1; let h: H = { .i = i }; process { await 1ns; i = 4; await 1ns; print!("past"); } }
"#,
    );
    assert!(
        !ok && text.contains("index 4 is outside declared range 1..3"),
        "{text}"
    );
}

#[test]
fn a_slice_of_negative_labels_knows_its_direction() {
    prints(
        "ascending",
        r#"module m;
#[test] entity Tb {}
impl Tb { process {
    let neg: [integer; -3..-1] = [10, 20, 30]; let p: [integer; 0..5] = [1, 2, 3, 4, 5, 6]; let c: [integer; -2..2] = [1, 2, 3, 4, 5];
    print!("{} {} {} {} {} {} {}", neg[-1..-3]::ascending, neg[-3..-1]::ascending, neg[-2..-2]::ascending, p[3..1]::ascending, p[1..3]::ascending, c[1..-1]::ascending, c[-1..1]::ascending);
} }
"#,
        "false true true false true false true",
    );
}

#[test]
fn a_closing_brace_in_a_format_string_is_a_fill_or_an_error() {
    prints(
        "fill",
        r#"module m;
#[test] entity Tb {}
impl Tb { process {
    print!("[{:}<5}] [{:}>5}] [{:}^4}] [{:*<4}] [{{}}] [{}] [{:?}]", "hi", "hi", "hi", "hi", 7, 8);
} }
"#,
        "[hi}}}] [}}}hi] [}hi}] [hi**] [{}] [7] [8]",
    );
    rejected(
        "lone",
        "module m;\n#[test] entity Tb {}\nimpl Tb { process { let s: String = format!(\"unmatched } brace\"); print!(\"{}\", s); } }\n",
        &["unmatched `}`", "`}}`"],
    );
}

/// `subs[k] = Sub { .a = 999 };` connected nothing and the port read zero.
#[test]
fn an_instance_array_element_checks_its_connections() {
    let design = |value: &str| {
        format!(
            r#"module m;
use std::linalg::Vector;
entity Sub {{ a: Vector<integer, 3> in, y: integer out }}
impl Sub {{ y = a[0] + a[1] + a[2]; }}
entity Parent {{ y0: integer out, y1: integer out }}
impl Parent {{
    let ys: [integer; 2];
    let subs: [Sub; 2];
    for k in 0..1 {{ subs[k] = Sub {{ .a = {value}, .y = ys[k] }}; }}
    y0 = ys[0]; y1 = ys[1];
}}
#[test] entity Tb {{}}
impl Tb {{ let d: Parent = {{}}; process {{ await 1ns; print!("{{}} {{}}", d.y0, d.y1); }} }}
"#
        )
    };
    prints("instance_ok", &design("[10, 20, 30]"), "60 60");
    rejected(
        "instance_bad",
        &design("999"),
        &["type mismatch on port `a`"],
    );
}
