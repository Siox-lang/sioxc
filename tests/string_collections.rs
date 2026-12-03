//! `String` in the collections: it orders by its characters (std's `Ord for
//! String`, a prefix first), so the ordered collections and `sort` take
//! text, and a literal passed where the collection's `T` is `String`
//! (`m.insert("b", 2)`) is stored as one.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn strings_order_and_fill_every_collection() {
    let dir = std::env::temp_dir().join(format!("siox_string_collections_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("strings");
    let source = r#"module m;
use std::collections::{VecDeque, BinaryHeap, BTreeSet, BTreeMap};
use std::alloc::vec::Vec;
use std::alloc::string::String;
#[test] entity Tb {}
impl Tb { process {
    let e: String = ""; let a: String = "a"; let ab: String = "ab";
    print!("<{} {} {} {}>", e < a, a < ab, ab <= a, ab >= a);
    let s: BTreeSet<String>;
    let added: Bool = s.insert("b");
    added = s.insert("ab"); added = s.insert("a"); added = s.insert("");
    print!("<{} {} {}>", s.to_vec(), s.contains("ab"), s.contains("z"));
    let m: BTreeMap<String, integer>;
    m.insert("b", 2); m.insert(a, 1);
    print!("<{} {} {}>", m.keys(), m.get("a"), m.get("z"));
    let q: VecDeque<String>;
    q.push_back("x"); q.push_front("w");
    print!("<{} {}>", q.front(), q.back());
    let h: BinaryHeap<String>;
    h.push("a"); h.push("c"); h.push("b");
    print!("<{} {}>", h.pop(), h.peek());
    let v: Vec<String>;
    v.push("b"); v.push("a"); v.push("ba");
    v.sort();
    print!("<{}>", v);
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("strings.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let out =
        String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).replace('\n', "");
    assert!(
        out.contains(
            "<true true false true><[, a, ab, b] true false><[a, b] Some(1) None>\
             <Some(w) Some(x)><Some(c) Some(b)><[a, b, ba]>"
        ),
        "{out}"
    );
}
