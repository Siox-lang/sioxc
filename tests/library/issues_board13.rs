//! Regression tests for collections of composite elements (#889).

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

/// Build `source` as a test executable and run it: its stdout and stderr.
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issues_board13_{}", std::process::id()));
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

/// A tuple element of `VecDeque` and of `BTreeMap`, a `Vec` value of
/// `BTreeMap`, and a derived-`Ord` struct in a `BTreeSet` whose `insert`
/// is called for its effect (#889).
#[test]
fn issue_889_composite_elements_in_collections() {
    let out = run(
        "collections_composite",
        r#"module c889;
use std::collections::{BTreeSet, BTreeMap, VecDeque};
#[derive(Eq, Ord)]
struct Item { pub a: integer, pub b: integer }
#[test]
entity T2 {}
impl T2 {
    process {
        let s: BTreeSet<Item> = BTreeSet::default();
        s.insert(Item { .a = 1, .b = 10 });
        print!("t2={}\n", s.contains(Item { .a = 1, .b = 10 }));
    }
}
#[test]
entity T3a {}
impl T3a {
    process {
        let dq: VecDeque<(integer, integer)> = VecDeque::default();
        dq.push_back((1, 10));
        let (x, y): (integer, integer) = dq.pop_front().unwrap();
        print!("t3a={} {}\n", x, y);
    }
}
#[test]
entity T3b {}
impl T3b {
    process {
        let m: BTreeMap<integer, (integer, integer)> = BTreeMap::default();
        m.insert(1, (2, 3));
        let (p, q): (integer, integer) = m.get(1).unwrap();
        print!("t3b={} {}\n", p, q);
    }
}
#[test]
entity T3c {}
impl T3c {
    process {
        let m: BTreeMap<integer, Vec<integer>> = BTreeMap::default();
        m.insert(1, Vec<integer>([10, 20]));
        print!("t3c={}\n", m.get(1).unwrap().len());
    }
}
"#,
    );
    for expected in ["t2=true", "t3a=1 10", "t3b=2 3", "t3c=2"] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}
