//! Regression tests for #903, #907, #908, #909, #910 and #921.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use siox::diag::lints::Level;
use std::process::Command;

/// Build `source` as a test executable with `lints` and run it: its
/// diagnostics, and the binary's stdout and stderr.
fn run(name: &str, source: &str, lints: Vec<(Level, String)>) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("siox_issues_907_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_lint_levels(lints)
        .with_output(&binary),
    );
    let diagnostics = compilation.render_diagnostics();
    assert!(compilation.succeeded(), "{diagnostics}");
    let output = Command::new(&binary).output().unwrap();
    (
        diagnostics,
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr),
    )
}

/// `real(x)` of a vector 64 bits or wider: the top bit is no sign for an
/// `unsigned`, and nothing above bit 63 is lost (#921). A conversion whose
/// body is no single value also prints as a format argument.
#[test]
fn issue_921_wide_vectors_convert_to_real() {
    let (_, out) = run(
        "real_wide",
        r#"module real_wide;
use std::bits::{unsigned, signed};
#[test]
entity Tb {}
impl Tb {
    process {
        let a: unsigned<64> = unsigned<64>(1) << 63;
        let b: unsigned<128> = unsigned<128>(1) << 70;
        let c: signed<128> = signed<128>(-5);
        let d: signed<64> = signed<64>(-7);
        let e: signed<70> = signed<70>(0) - (signed<70>(1) << 68);
        let f: unsigned<8> = 200;
        let g: signed<8> = -100;
        print!("<{} {} {} {} {} {} {}>\n", real(a), real(b), real(c), real(d), real(e), real(f), real(g));
    }
}
"#,
        Vec::new(),
    );
    assert!(
        out.contains(
            "<9223372036854776000 1180591620717411300000 -5 -7 -295147905179352830000 200 -100>"
        ),
        "{out}"
    );
}

/// `{:08}` pads NaN and infinities with spaces, as Rust does (#909).
#[test]
fn issue_909_non_finite_values_pad_with_spaces() {
    let (_, out) = run(
        "nan_pad",
        r#"module nan_pad;
#[test]
entity Tb {}
impl Tb {
    process {
        print!("[{:08}] [{:08}] [{:08}] [{:08.2}]\n", 0.0 / 0.0, 1.0 / 0.0, -1.0 / 0.0, -1.5);
    }
}
"#,
        Vec::new(),
    );
    assert!(
        out.contains("[     NaN] [     inf] [    -inf] [-0001.50]"),
        "{out}"
    );
}

/// A negative index into a runtime `Vec` is reported as the signed value it
/// is (#910).
#[test]
fn issue_910_a_negative_runtime_index_reads_signed() {
    let (_, out) = run(
        "negative_index",
        r#"module negative_index;
#[test]
entity Tb {}
impl Tb {
    process {
        let v: Vec<integer> = [10, 20];
        let i: integer = -1;
        let x: integer = v[i];
        print!("{}\n", x);
    }
}
"#,
        Vec::new(),
    );
    assert!(
        out.contains("index -1 is outside declared range 0..1"),
        "{out}"
    );
}

/// `-F warnings` does not meet the compiler's own `#![allow]` in the sum
/// types it generates (#907).
#[test]
fn issue_907_forbid_warnings_builds_a_clean_program() {
    let (diagnostics, out) = run(
        "forbid_clean",
        r#"module forbid_clean;
#[test]
entity Tb {}
impl Tb {
    process {
        let o: Option<integer> = Some(3);
        assert!(o.is_some());
    }
}
"#,
        vec![(Level::Forbid, "warnings".to_string())],
    );
    assert!(!diagnostics.contains("E-P033"), "{diagnostics}");
    assert!(out.contains("1 passed"), "{out}");
}

/// A `\0` in a `String` is a character: from a literal, `push` and
/// `format!` (#908).
#[test]
fn issue_908_strings_keep_embedded_nul() {
    let (_, out) = run(
        "nul_string",
        r#"module nul_string;
#[test]
entity Tb {}
impl Tb {
    process {
        let s: String = "a\0b";
        let t: String = "a";
        t.push('\0');
        t.push('b');
        let u: String = format!("x{}y\0z", '\0');
        print!("<{} {} {} {}>\n", s.len(), t.len(), u.len(), s == t);
    }
}
"#,
        Vec::new(),
    );
    assert!(out.contains("<3 3 5 true>"), "{out}");
}

/// `print!` writes a NUL and what follows it, of a text and of a variable.
#[test]
fn a_nul_does_not_end_what_is_printed() {
    let (_, out) = run(
        "nul_print",
        r#"module nul_print;
#[test]
entity Tb {}
impl Tb {
    process {
        let s: String = "c\0d";
        print!("a\0b");
        print!("{} {}", s, s.len());
    }
}
"#,
        Vec::new(),
    );
    assert!(out.contains("a\0b\nc\0d 3\n"), "{out:?}");
}

/// A division by zero or a fixed array read out of range stops the process
/// there: nothing after it runs, a `while` over it does not spin, and the
/// next test does not inherit it (#903).
#[test]
fn issue_903_a_runtime_fault_stops_the_process_at_once() {
    let (_, out) = run(
        "fault_stops",
        r#"module fault_stops;
#[test]
entity A {}
impl A {
    process {
        let z: integer = 0;
        let q: integer = 10 / z;
        print!("AFTER_DIVISION {}\n", q);
    }
}
#[test]
entity B {}
impl B {
    process {
        let table: [integer; 2] = [1, 2];
        let bad: integer = 99;
        let x: integer = table[bad];
        print!("AFTER_INDEX {}\n", x);
    }
}
#[test]
entity C {}
impl C {
    process {
        let z: integer = 0;
        while (10 / z) == 0 {
        }
    }
}
#[test]
entity D {}
impl D {
    process {
        let z: integer = 2;
        print!("CLEAN {}\n", 10 / z);
    }
}
"#,
        Vec::new(),
    );
    assert!(!out.contains("AFTER_"), "{out}");
    assert_eq!(out.matches("division by zero").count(), 2, "{out}");
    assert!(
        out.contains("index 99 is outside declared range 0..1"),
        "{out}"
    );
    assert!(out.contains("CLEAN 5"), "{out}");
    assert!(out.contains("1 passed; 3 failed"), "{out}");
}
