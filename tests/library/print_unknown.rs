//! What a vector with an unknown element prints as: its elements, not a number
//! that reads like a known one.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// The lines a testbench prints, without the quotes of its characters.
fn run(name: &str, source: &str) -> Vec<String> {
    let dir =
        std::env::temp_dir().join(format!("siox_print_unknown_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source),
            Emit::TestExecutable,
        )
        .with_output(dir.join("test")),
    );
    assert!(
        compilation.succeeded(),
        "{name}: {} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = Command::new(dir.join("test")).output().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {text}");
    let lines = text.lines().filter_map(|line| line.strip_prefix("| "));
    lines.map(|line| line.replace('\'', "")).collect()
}

/// `{}` prints a number where it is one, a weak level included, and the
/// elements where one is unknown.
#[test]
fn an_unknown_element_is_not_a_number() {
    let source = "module unknown; use std::bits::{unsigned, signed};
        struct Pair { pub a: unsigned<4>, pub b: integer }
        #[test] entity Tb {}
        impl Tb {
          let s: unsigned<4>;
          let wide: unsigned<130>;
          let list: [unsigned<4>; 2] = [\"1X0Z\", 5];
          run: process {
            let u: signed<4>; let weak: unsigned<4> = \"LHLH\"; let known: unsigned<4> = 5;
            let pair: Pair = { .a = \"10ZZ\", .b = 7 };
            print!(\"| {} {} {:?} {} {:b} {}\", s, u, u, weak, weak, known);
            print!(\"| {} {}\", pair, list);
            print!(\"| [{:6}] [{:<6}] [{:06}] [{:#b}] [{:#010x}]\", s, s, s, s, s);
            print!(\"| {} {}\", format!(\"<{}>\", s), s + 1);
            wide = 1; await 1ns; wide[129] = 'Z'; await 1ns;
            print!(\"| {:x}\", wide);
          }
        }";
    assert_eq!(
        run("unknown", source),
        [
            "UUUU UUUU UUUU 5 LHLH 5",
            "Pair { a: 10ZZ, b: 7 } [1X0Z, 5]",
            "[  UUUU] [UUUU  ] [  UUUU] [0bUUUU] [0x0000000X]",
            "<UUUU> XXXX",
            "X00000000000000000000000000000001",
        ]
    );
}
