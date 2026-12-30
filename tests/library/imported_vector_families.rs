#![cfg(feature = "llvm")]

//! A `#[vector]` family of another module is sized as `unsigned` is: by a
//! width, a range, or a length read from a value, in a type, a conversion and
//! an attribute read. The parser does not know such a family; resolution does.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::path::PathBuf;

/// Compile `source` beside the sibling module `files`, run it, and return
/// what it prints (without the runner's own lines).
fn printed(name: &str, files: &[(&str, &str)], source: &str) -> Vec<String> {
    let directory = std::env::temp_dir().join(format!(
        "siox_imported_families_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }
    let binary = directory.join("test.bin");
    let compilation = Compiler::new(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/std")))
        .compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), source),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
    assert!(
        compilation.succeeded(),
        "{name}: {}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{name}: {text}");
    std::fs::remove_dir_all(directory).unwrap();
    text.lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn a_family_of_another_module_is_sized_as_unsigned_is() {
    let other = r##"module other;
use std::logic::Logic;
pub const K: integer = 4;
#[vector]
pub struct word([Logic]);
impl From<integer> for word { static fn from(n: integer) -> word { return word(std::bits::unsigned<Self::length>(n)); } }
impl From<word> for word { static fn from(n: word) -> word { return word(std::bits::unsigned<Self::length>(std::bits::unsigned<n::length>(n))); } }
"##;
    assert_eq!(
        printed(
            "sizes",
            &[("other.siox", other)],
            r##"module input;
use other::{word, K};
entity Cell { a: word<K> in, o: integer out }
impl Cell { o = word<a::length>(a)::length + word<6..0>::left; }
#[derive(Eq)]
pub struct Tagged<W: integer>(word<W>);
#[test]
entity T {}
impl T {
  let a: word<K> = 5; let o: integer; let cell: Cell = { .a = a, .o = o };
  process { await 1ns;
    let b: word<8> = word<8>(a); let c: word<(K * 2)> = word<(K * 2)>(3);
    let g: word<(a::length + 1)> = word<(a::length + 1)>(a); let h: word<9> = word<(a::length * 2)..0>(a);
    print!("{} {} {} {} {}", a::length, b::length, c::length, g::length, h::length);
    print!("{} {} {}", o, word<8>::high, word<a::length>::length);
    let x: Tagged<4> = Tagged<4>(a); let y: Tagged<4> = Tagged<4>(a); print!("{}", x == y);
  }
}
"##,
        ),
        ["4 8 8 5 9", "10 7 4", "true"]
    );
}

/// A width is any constant expression: an element, a field, a call, or a
/// shift in parentheses, in a type, a conversion and an attribute read. A
/// program's own `unsigned<T>` still takes a type there.
#[test]
fn every_spelling_of_a_width_is_read() {
    let mut body = String::new();
    let mut expected = Vec::new();
    for (width, value) in [
        ("W[0]", 8),
        ("W[0] + 1", 9),
        ("W[0] - 1..0", 8),
        ("M[1][0]", 5),
        ("(W[0])", 8),
        ("dbl(W[0])", 16),
        ("C.w - 1", 8),
        ("(N << 1)", 8),
        ("(N >> 1)", 2),
        ("(W[0] >> 1) + 1", 5),
        ("input::N", 4),
    ] {
        let n = expected.len();
        body += &format!(
            "let a{n}: unsigned<{width}> = 1; let b{n}: H<unsigned<{width}>> = {{ .t = 1 }};\n\
             let c{n}: unsigned<{width}> = unsigned<{width}>(v);\n\
             print!(\"{{}} {{}} {{}} {{}}\", a{n}::length, b{n}.t::length, c{n}::length, unsigned<{width}>::length);\n"
        );
        expected.push(format!("{value} {value} {value} {value}"));
    }
    let source = format!(
        "module input;
const W: [integer; 2] = [8, 16];
const M: [[integer; 2]; 2] = [[3, 4], [5, 6]];
struct Cfg {{ pub w: integer }}
const C: Cfg = {{ .w = 9 }};
const N: integer = 4;
fn dbl(x: integer) -> integer {{ return 2 * x; }}
struct H<T> {{ pub t: T }}
#[test]
entity T {{}}
impl T {{ process {{ await 1ns; let v: unsigned<2> = 1;
{body}}} }}
"
    );
    assert_eq!(printed("width_spellings", &[], &source), expected);

    let own = r#"module input;
struct Box<T> { pub v: T }
struct unsigned<T> { pub t: T }
#[test]
entity T {}
impl T { process { await 1ns;
  let a: unsigned<Box<integer>> = { .t = { .v = 7 } };
  let b: unsigned<[integer; 2]> = { .t = [1, 2] };
  print!("{} {}", a.t.v, b.t[1]);
} }
"#;
    assert_eq!(printed("own_unsigned", &[], own), ["7 2"]);
}
