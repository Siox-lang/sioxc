//! Regression tests for the fifteenth bug-board batch.

use siox::compiler::{Compilation, CompileRequest, Compiler, Emit, ModuleSource, SourceInput};
use std::path::PathBuf;
use std::process::Command;

fn compiler() -> Compiler {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("siox_issues_board15_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Build `entry` with `library` mounted as `--module serial=lib.siox`, run
/// the test executable: its output.
fn mounted(name: &str, library: &str, entry: &str) -> (Compilation, String) {
    let dir = scratch(name);
    let lib = dir.join("lib.siox");
    std::fs::write(&lib, library).unwrap();
    let app = dir.join("app.siox");
    std::fs::write(&app, entry).unwrap();
    let binary = dir.join("tests");
    let compilation = compiler().compile(
        CompileRequest::new(SourceInput::path(&app), Emit::TestExecutable)
            .with_output(&binary)
            .with_module_sources([ModuleSource::new("serial", SourceInput::path(&lib))]),
    );
    let out = if compilation.succeeded() {
        let output = Command::new(&binary).output().unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr)
    } else {
        compilation.render_diagnostics()
    };
    (compilation, out)
}

const APP: &str = "module app; use serial::baud; \
    #[test] entity Tb {} impl Tb { process { print!(\"baud={}\\n\", baud()); } }";

/// A library whose struct is named like its module keeps `uart::make()`
/// meaning the struct when mounted under another name (#911).
#[test]
fn issue_911_self_named_type_in_a_renamed_library() {
    let (_, out) = mounted(
        "self_named",
        "module uart;
pub struct uart { pub baud: integer }
impl uart {
    pub static fn make() -> uart { return uart { .baud = 115200 }; }
}
pub fn baud() -> integer {
    let u: uart = uart::make();
    return u.baud;
}",
        APP,
    );
    assert!(out.contains("baud=115200"), "{out}");
}

/// A binding named like the library keeps its attribute reads (#911).
#[test]
fn issue_911_binding_attribute_in_a_renamed_library() {
    let (_, out) = mounted(
        "binding",
        "module uart;
fn width(uart: unsigned<8>) -> integer { return uart::length; }
pub fn baud() -> integer { return width(0) * 1000; }",
        APP,
    );
    assert!(out.contains("baud=8000"), "{out}");
}

/// A library declaring a multi-segment module is mounted whole (#911).
#[test]
fn issue_911_multi_segment_module_renamed() {
    let (_, out) = mounted(
        "multi",
        "module vendor::uart;
pub fn baud() -> integer { return vendor::uart::fast(); }
pub fn fast() -> integer { return 9600; }",
        APP,
    );
    assert!(out.contains("baud=9600"), "{out}");
}

/// Diagnostics inside a renamed library point into the file as written, not
/// into a rewritten copy longer than it (#911).
#[test]
fn issue_911_renamed_library_spans_fit_the_file() {
    let library = "module a;\npub fn baud() -> integer { return a::nope; }\n";
    let (compilation, out) = mounted("spans", library, APP);
    assert!(!compilation.succeeded(), "{out}");
    let spans: Vec<_> = compilation
        .diagnostics
        .diagnostics()
        .iter()
        .filter_map(|diagnostic| diagnostic.primary)
        .collect();
    assert!(!spans.is_empty(), "{out}");
    for span in spans {
        assert!(span.end as usize <= library.len(), "{span:?} {out}");
    }
}

/// A struct holding a `Vec` of itself holds a runtime handle, not another
/// struct: it has a finite layout, recursion and payload enums included
/// (#904).
#[test]
fn issue_904_recursion_through_vec() {
    let dir = scratch("tree");
    let binary = dir.join("tests");
    let compilation = compiler().compile(
        CompileRequest::new(
            SourceInput::memory(
                dir.join("tree.siox"),
                r#"module tree2;
struct Tree {
    pub val: integer,
    pub children: Vec<Tree>,
}
enum Json {
    Num(integer),
    Arr(Vec<Json>),
}
fn sum(t: Tree) -> integer {
    let total: integer = t.val;
    let i: integer = 0;
    while i < t.children.len() {
        total = total + sum(t.children[i]);
        i = i + 1;
    }
    return total;
}
#[test]
entity Tb {}
impl Tb {
    process {
        let leaf: Tree = Tree { .val = 10, .children = [] };
        let mid: Tree = Tree { .val = 5, .children = [leaf, leaf] };
        let root: Tree = Tree { .val = 1, .children = [mid] };
        root.children.push(leaf);
        print!("deep={} n={}\n", root.children[0].children[1].val, root.children.len());
        print!("sum={}\n", sum(root));
        let j: Json = Json::Arr([Json::Num(3), Json::Num(4)]);
        match j {
            Json::Arr(items) => print!("items={}\n", items.len()),
            Json::Num(n) => print!("num={}\n", n),
        }
    }
}
"#
                .to_string(),
            ),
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
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(out.contains("deep=10 n=2"), "{out}");
    assert!(out.contains("sum=36"), "{out}");
    assert!(out.contains("items=2"), "{out}");
}
