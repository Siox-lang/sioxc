//! Regression tests for the sixteenth bug-board batch.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board16_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// A fixed array of runtime strings is a row of 64-bit handles: built from
/// literals, indexed, compared, assigned, and compared field by field in a
/// derived `Eq` (#871).
#[test]
fn issue_871_fixed_arrays_of_strings() {
    let out = run(
        "string_array",
        r#"module sa;
#[derive(Eq)]
struct ArrHolder {
    pub arr: [String; 1],
}
#[test]
entity Tb {}
impl Tb {
    process {
        let sa: [String; 2] = ["hello", "world"];
        print!("lit={} {}\n", sa[0] == "hello", sa[1] == "world");
        let s1: String = "hello";
        let s2: String = format!("hel{}", "lo");
        let h1: ArrHolder = ArrHolder { .arr = [s1] };
        let h2: ArrHolder = ArrHolder { .arr = [s2] };
        print!("eq={}\n", h1 == h2);
    }
}
"#,
    );
    assert!(out.contains("lit=true true"), "{out}");
    assert!(out.contains("eq=true"), "{out}");
    let out = run(
        "string_array_reads",
        r#"module sb;
#[derive(Eq)]
struct ArrHolder {
    pub arr: [String; 1],
}
#[test]
entity Tb {}
impl Tb {
    process {
        let sa: [String; 2] = ["hello", "world"];
        let x: String = sa[1];
        print!("x={} len={} eqx={}\n", x, x.len(), x == "world");
        print!("direct={}\n", sa[0]);
        let h: String = "hello";
        print!("cmp={} {}\n", sa[0] == h, h == sa[0]);
        let s1: String = "hello";
        let s3: String = "nope";
        let h1: ArrHolder = ArrHolder { .arr = [s1] };
        let h3: ArrHolder = ArrHolder { .arr = [s3] };
        print!("ne={}\n", h1 == h3);
    }
}
"#,
    );
    assert!(out.contains("x=world len=5 eqx=true"), "{out}");
    assert!(out.contains("direct=hello"), "{out}");
    assert!(out.contains("cmp=true true"), "{out}");
    assert!(out.contains("ne=false"), "{out}");
}

/// Elements of a fixed array of handles can be written, and a `Vec`
/// element grows in place (#871).
#[test]
fn issue_871_fixed_arrays_of_handles_are_written() {
    let out = run(
        "handle_array_writes",
        r#"module sc;
#[test]
entity Tb {}
impl Tb {
    process {
        let sa: [String; 2] = ["hello", "world"];
        sa[1] = format!("w{}", 2);
        print!("set={} {}\n", sa[0], sa[1]);
        let vs: [Vec<integer>; 2] = [[1, 2], [3]];
        vs[1].push(4);
        print!("vec={} {} {}\n", vs[0].len(), vs[1].len(), vs[1][1]);
    }
}
"#,
    );
    assert!(out.contains("set=hello w2"), "{out}");
    assert!(out.contains("vec=2 2 4"), "{out}");
}
