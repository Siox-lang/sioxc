//! Every collection has `to_vec()` (alloc proposal): its elements as a `Vec`,
//! in its order (`BTreeSet` ascending, `VecDeque`/`LinkedList` front to back,
//! `BinaryHeap` heap order with the greatest first). `BTreeMap` has `keys()`
//! and `values()`, as Rust's does. A `for` loop takes the copy.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

#[test]
fn collections_copy_out_to_a_vec() {
    let dir = std::env::temp_dir().join(format!("siox_to_vec_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join("to_vec");
    let source = r#"module m;
use std::collections::{VecDeque, BinaryHeap, LinkedList, BTreeSet};
#[test] entity Tb {}
impl Tb { process {
    let q: VecDeque<integer>;
    print!("<{}>\n", q.to_vec());
    q.push_back(2); q.push_back(3); q.push_front(1);
    let gone: integer = q.pop_front().unwrap();
    q.push_back(4);
    let total: integer = 0;
    for x in q.to_vec() { total = total + x; }
    print!("<{} {} {}>\n", q.to_vec(), total, q.front().unwrap());
    let h: BinaryHeap<integer>;
    h.push(3); h.push(9); h.push(5);
    print!("<{} {}>\n", h.to_vec()[0], h.to_vec()::length);
    let l: LinkedList<integer>;
    l.push_back(2); l.push_front(1);
    print!("<{}>\n", l.to_vec());
    let s: BTreeSet<integer>;
    let added: Bool = s.insert(5);
    added = s.insert(1);
    print!("<{}>\n", s.to_vec());
} }
"#;
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("to_vec.siox"), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let out = String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).into_owned();
    assert!(out.contains("<[]>"), "{out}");
    assert!(out.contains("<[2, 3, 4] 9 2>"), "{out}");
    assert!(out.contains("<9 3>"), "{out}");
    assert!(out.contains("<[1, 2]>"), "{out}");
    assert!(out.contains("<[1, 5]>"), "{out}");
}
