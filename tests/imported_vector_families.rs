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
impl From<integer> for word { static fn from(n: integer) -> word { return std::bits::unsigned<Self::length>(n); } }
impl From<word> for word { static fn from(n: word) -> word { return std::bits::unsigned<Self::length>(std::bits::unsigned<n::length>(n)); } }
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
