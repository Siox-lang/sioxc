//! The rest of `String`'s and `Vec`'s API in std (alloc proposal):
//! `String`'s `contains`, `starts_with`, `ends_with`, `trim`,
//! `to_uppercase`/`to_lowercase` (ASCII), `replace`, `split`, `repeat`;
//! `Vec`'s `sort` (for `T: Ord<T>`), `dedup` (`T: Eq<T>`), `reverse` and
//! `join`. A method from an impl whose bound the elements do not meet is
//! reported at the call, as Rust's.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str, emit: Emit) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_alloc_api_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            emit,
        )
        .with_output(&binary),
    );
    (
        compilation.succeeded(),
        compilation.render_diagnostics(),
        binary,
    )
}

#[test]
fn string_and_vec_methods() {
    let (ok, diagnostics, binary) = build(
        "api",
        r#"module m;
#[test] entity Tb {}
impl Tb { process {
    let s: String = "  Hello, World  ";
    let t: String = s.trim();
    print!("<{}|{}|{}>\n", t, t.to_uppercase(), t.to_lowercase());
    print!("<{} {} {} {} {}>\n", t.contains("lo, W"), t.contains("xyz"),
        t.starts_with("Hell"), t.ends_with("rld"), t.ends_with("Hel"));
    print!("<{}>\n", t.replace("l", "L"));
    let csv: String = "a,b,,c";
    let parts: Vec<String> = csv.split(",");
    print!("<{} {} {}>\n", parts, parts::length, parts.join("+"));
    let ab: String = "ab";
    let blank: String = "   ";
    print!("<{}|{}>\n", ab.repeat(3), blank.trim());
    let v: Vec<integer> = [5, 1, 4, 1, 3];
    v.sort();
    print!("<{}>\n", v);
    v.dedup();
    v.reverse();
    print!("<{} {}>\n", v, v.join("-"));
    let names: Vec<String>;
    names.push("a"); names.push("a"); names.push("b");
    names.dedup();
    print!("<{}>\n", names.join(", "));
} }
"#,
        Emit::TestExecutable,
    );
    assert!(ok, "{diagnostics}");
    let out = String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).into_owned();
    for expected in [
        "<Hello, World|HELLO, WORLD|hello, world>",
        "<true false true true false>",
        "<HeLLo, WorLd>",
        "<[a, b, , c] 4 a+b++c>",
        "<ababab|>",
        "<[1, 1, 3, 4, 5]>",
        "<[5, 4, 3, 1] 5-4-3-1>",
        "<a, b>",
    ] {
        assert!(out.contains(expected), "{expected} in {out}");
    }
}

#[test]
fn a_method_needs_its_impls_bound() {
    let (_, text, _) = build(
        "bounds",
        r#"module m;
pub struct P { pub x: integer }
#[test] entity Tb {}
impl Tb { process {
    let ps: Vec<P>;
    ps.sort();
    let c: Bool = ps.contains(P { .x = 1 });
} }
"#,
        Emit::Metadata,
    );
    assert!(
        // `String` orders (std's `Ord for String`); a plain struct does not.
        text.contains("`sort` needs `T: Ord<T>`, and `P` is not"),
        "{text}"
    );
    assert!(
        text.contains("`contains` needs `T: Eq<T>`, and `P` is not"),
        "{text}"
    );
}
