//! `Char`'s methods and the `String` ones that read or cut text.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_text_methods_{}", std::process::id()));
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

/// Over the characters `Char` knows the letters of, and the spaces past them,
/// each method answers as Rust's.
#[test]
fn char_methods_answer_as_rust() {
    let out = run(
        "chars",
        r#"module chars;
fn show(n: integer) {
    let c: Char = Char(n);
    print!("{} {} {} {} {} {} {} {} {} {}", n, c.is_digit(10), c.is_digit(16), c.is_alphabetic(),
        c.is_alphanumeric(), c.is_whitespace(), c.is_uppercase(), c.is_lowercase(),
        integer(c.to_uppercase()), integer(c.to_lowercase()));
}
#[test] entity Tb {}
impl Tb { process {
    for n in 0..255 { show(n); }
    show(5760); show(8192); show(8202); show(8203); show(8232); show(8239); show(8287); show(12288);
} }
"#,
    );
    let codes = (0..=255).chain([5760, 8192, 8202, 8203, 8232, 8239, 8287, 12288]);
    let wanted: Vec<String> = codes
        .map(|n: u32| {
            let c = char::from_u32(n).unwrap();
            // One `Char`: `'ß'` has two upper-case ones and stays.
            let upper = match c {
                'ß' => c,
                _ => c.to_uppercase().next().unwrap(),
            };
            let lower = c.to_lowercase().next().unwrap();
            format!(
                "{n} {} {} {} {} {} {} {} {} {}",
                c.is_ascii_digit(),
                c.is_ascii_hexdigit(),
                c.is_alphabetic(),
                c.is_alphanumeric(),
                c.is_whitespace(),
                c.is_uppercase(),
                c.is_lowercase(),
                upper as u32,
                lower as u32
            )
        })
        .collect();
    assert_eq!(out, wanted);
}

#[test]
fn digits_and_codes() {
    let out = run(
        "digits",
        r#"module digits;
use std::char::CharTryFromError;
#[test] entity Tb {}
impl Tb { process {
    print!("{} {} {} {}", '7'.to_digit(10), 'f'.to_digit(16), 'Z'.to_digit(36), '8'.to_digit(8));
    print!("{} {} {}", Char::from_digit(7, 10), Char::from_digit(15, 16), Char::from_digit(10, 10));
    let n: integer = 65; let r: Result<Char, CharTryFromError> = Char::try_from(n); print!("{}", r);
    n = 55296; r = Char::try_from(n); print!("{}", r);
    n = 1114112; r = Char::try_from(n); print!("{}", r.is_err());
    n = -1; r = n.try_into(); print!("{}", r.is_err());
} }
"#,
    );
    assert_eq!(
        out,
        [
            "Some(7) Some(15) Some(35) None",
            "Some(7) Some(f) None",
            "Ok(A)",
            "Err(converted integer out of range for `char`)",
            "true",
            "true"
        ]
    );
}

#[test]
fn char_methods_in_hardware() {
    let out = run(
        "hw",
        r#"module hw;
entity Dut { c: Char in, d: Bool out, u: Char out }
impl Dut { d = c.is_digit(16); u = c.to_uppercase(); }
#[test] entity Tb {}
impl Tb {
    let c: Char = 'g'; let d: Bool; let u: Char;
    let dut: Dut = { .c = c, .d = d, .u = u };
    process {
        await 1ns; print!("{} {}", d, u);
        c = 'b'; await 1ns; print!("{} {}", d, u);
    }
}
"#,
    );
    assert_eq!(out, ["false G", "true B"]);
}

#[test]
fn a_string_finds_text() {
    let out = run(
        "finds",
        r#"module finds;
#[test] entity Tb {}
impl Tb { process {
    let s: String = "abcabc";
    print!("{} {} {} {}", s.find("ca"), s.find("x"), s.find(""), s.find("abcabcd"));
    let e: String = ""; print!("{} {}", e.find("a"), e.find(""));
} }
"#,
    );
    assert_eq!(out, ["Some(2) None Some(0) None", "None Some(0)"]);
}

#[test]
fn a_string_is_trimmed_at_one_end() {
    let out = run(
        "trims",
        r#"module trims;
#[test] entity Tb {}
impl Tb { process {
    let s: String = " \t ab c  ";
    print!("[{}] [{}] [{}]", s.trim_start(), s.trim_end(), s);
    s = "  "; print!("[{}] [{}]", s.trim_start(), s.trim_end());
    s = ""; print!("[{}] [{}]", s.trim_start(), s.trim_end());
} }
"#,
    );
    assert_eq!(out, ["[ab c  ] [ \t ab c] [ \t ab c  ]", "[] []", "[] []"]);
}

#[test]
fn a_string_loses_a_prefix_or_suffix() {
    let out = run(
        "strips",
        r#"module strips;
#[test] entity Tb {}
impl Tb { process {
    let s: String = "0x1f";
    print!("{} {} {}", s.strip_prefix("0x"), s.strip_prefix("1"), s.strip_prefix(""));
    print!("{} {}", s.strip_suffix("1f"), s.strip_suffix("x"));
    print!("[{}] [{}]", s.strip_prefix("0x1f").unwrap(), s.strip_suffix("0x1f").unwrap());
} }
"#,
    );
    assert_eq!(out, ["Some(1f) None Some(0x1f)", "Some(0x) None", "[] []"]);
}

#[test]
fn a_string_falls_into_lines_and_words() {
    let out = run(
        "pieces",
        r#"module pieces;
fn show(pieces: Vec<String>) {
    let text: String = "";
    for p in pieces { text.push_str("["); text.push_str(p); text.push_str("]"); }
    print!("{} {}", pieces.len(), text);
}
#[test] entity Tb {}
impl Tb { process {
    let s: String = "a\r\nb\n\nc"; let p: Vec<String> = s.lines(); show(p);
    s = "x\n"; p = s.lines(); show(p);
    s = "\n"; p = s.lines(); show(p);
    s = ""; p = s.lines(); show(p); p = s.split_whitespace(); show(p);
    s = "a\r"; print!("{}", s.lines()[0].len());
    s = "  one two\tthree \n"; p = s.split_whitespace(); show(p);
    s = " "; p = s.split_whitespace(); show(p);
} }
"#,
    );
    assert_eq!(
        out,
        [
            "4 [a][b][][c]",
            "1 [x]",
            "1 []",
            "0 ",
            "0 ",
            "2",
            "3 [one][two][three]",
            "0 "
        ]
    );
}
