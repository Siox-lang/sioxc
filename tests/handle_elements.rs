//! std's collections of elements that are runtime handles themselves: of
//! `String` and of `Vec<..>`. An element taken out, read or iterated is the
//! whole value, and one of its own.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Build and run `source`; what it printed, whether it passed.
fn run(name: &str, source: &str) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!(
        "siox_handle_elements_{name}_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg("--test")
        .arg(&file)
        .arg("-o")
        .arg(dir.join("bin"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&build.stderr).into_owned();
    assert!(build.status.success(), "{name}: {text}");
    let run = Command::new(dir.join("bin")).output().unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    (text, run.status.success())
}

/// `source` passes and prints `lines`, in order and nothing else.
fn prints(name: &str, source: &str, lines: &[&str]) {
    let (text, passed) = run(name, source);
    assert!(passed, "{name}: {text}");
    let printed: Vec<&str> = (text.lines())
        .filter(|line| {
            !line.is_empty() && !line.starts_with("running ") && !line.starts_with("test ")
        })
        .collect();
    assert_eq!(printed, lines, "{name}: {text}");
}

/// Every collection, by each way to read it.
#[test]
fn collections_of_vectors_and_strings() {
    prints(
        "collections_of_vectors_and_strings",
        r#"module vecels3;
use std::collections::{VecDeque, LinkedList, BTreeMap, BinaryHeap, BTreeSet};
#[test]
entity A {}
impl A {
    process {
        let q: VecDeque<Vec<integer>>;
        q.push_back([1, 2]); q.push_front([3]); q.push_back([]);
        print!("{} {} {}", q.len(), q.front().unwrap(), q.back().unwrap());
        for v in q { print!("q {}", v); }
        let f: Vec<integer> = q.pop_front().unwrap();
        f.push(9);
        print!("{} {}", f, q.front().unwrap());
        print!("{} {}", q.pop_back().unwrap(), q.len());
        let all: Vec<Vec<integer>> = q.to_vec();
        all[0].push(5);
        print!("{} {}", all[0], q.front().unwrap());
        let l: LinkedList<Vec<String>>;
        l.push_front(["b"]); l.push_front(["a", "aa"]);
        for v in l { print!("l {}", v); }
        print!("{}", l.pop_front().unwrap());
        print!("{} {}", l.pop_back().unwrap(), l.pop_back().is_none());
        let m: BTreeMap<integer, Vec<String>>;
        m.insert(2, ["b", "bb"]); m.insert(1, ["a"]);
        for e in m { print!("m {} {}", e.0, e.1); }
        for v in m.values() { print!("v {}", v); }
        print!("{} {}", m.get(1).unwrap(), m.get(3).is_none());
        let w: Vec<String> = m.get(2).unwrap();
        w.push("c");
        print!("{} {}", w, m.get(2).unwrap());
        print!("{}", m.remove(1).unwrap());
        print!("{}", m.len());
        let s: VecDeque<String>;
        s.push_front("x"); s.push_front(""); s.push_back("yy");
        for t in s { print!("[{}]", t); }
        print!("{}", s.to_vec());
        let k: BTreeMap<String, Vec<integer>>;
        k.insert("z", [1]); k.insert("a", [2, 3]);
        for e in k { print!("k {} {}", e.0, e.1); }
        print!("{}", k.get("a").unwrap());
        let vv: Vec<Vec<integer>> = [[1], [2]];
        vv.reverse();
        print!("{} {} {}", vv[0], vv.first().unwrap(), vv.last().unwrap());
        let h: BinaryHeap<String>;
        h.push("b"); h.push("c"); h.push("a");
        print!("{} {}", h.pop().unwrap(), h.peek().unwrap());
        let set: BTreeSet<String>;
        set.insert("n"); set.insert("m"); set.insert("n");
        for t in set { print!("s {}", t); }
    }
}
"#,
        &[
            "3 [3] []",
            "q [3]",
            "q [1, 2]",
            "q []",
            "[3, 9] [1, 2]",
            "[] 1",
            "[1, 2, 5] [1, 2]",
            "l [a, aa]",
            "l [b]",
            "[a, aa]",
            "[b] true",
            "m 1 [a]",
            "m 2 [b, bb]",
            "v [a]",
            "v [b, bb]",
            "[a] true",
            "[b, bb, c] [b, bb]",
            "[a]",
            "1",
            "[]",
            "[x]",
            "[yy]",
            "[, x, yy]",
            "k a [2, 3]",
            "k z [1]",
            "[2, 3]",
            "[2] [2] [1]",
            "c b",
            "s m",
            "s n",
        ],
    );
}

/// `pop_back` goes through two generic collections.
#[test]
fn a_linked_list_gives_its_last_element() {
    prints(
        "a_linked_list_gives_its_last_element",
        r#"module lists;
use std::collections::LinkedList;
#[test]
entity A {}
impl A {
    process {
        let l: LinkedList<String>;
        l.push_back("b");
        l.push_front("a");
        print!("{} {}", l.back().unwrap(), l.len());
        print!("{} {}", l.pop_back().unwrap(), l.pop_back().unwrap());
        print!("{}", l.pop_back().is_none());
        let n: LinkedList<Vec<integer>>;
        n.push_back([1, 2]);
        let last: Vec<integer> = n.back().unwrap();
        last.push(3);
        print!("{} {}", last, n.pop_back().unwrap());
    }
}
"#,
        &["b 2", "b a", "true", "[1, 2, 3] [1, 2]"],
    );
}

/// `[]` as an argument: the parameter has the type of its elements.
#[test]
fn an_empty_literal_takes_the_type_of_its_parameter() {
    prints(
        "an_empty_literal_takes_the_type_of_its_parameter",
        r#"module empties;
use std::collections::VecDeque;
pub struct G<T> { pub x: T }
impl<T> G<T> { pub fn set(v: T) { self.x = v; } }
pub fn show(v: Vec<integer>) { print!("{}", v); }
pub fn count(v: Vec<integer>) -> integer { return v.len(); }
pub fn sum(v: Vec<integer>) -> integer {
    let t: integer = 0;
    for x in v { t = t + x; }
    return t;
}
#[test]
entity A {}
impl A {
    process {
        show([]);
        show([1]);
        let n: integer = count([]) + 1;
        print!("{} {} {}", n, sum([]), sum([1, 2]));
        let g: G<Vec<integer>>;
        g.set([1]);
        g.set([]);
        print!("{}", g.x);
        let v: Vec<Vec<integer>> = [[1]];
        v.insert(0, []);
        print!("{} {} {}", v[0], v[1], v[0].len());
        let q: VecDeque<Vec<integer>>;
        q.push_back([]);
        q.push_back([2]);
        print!("{} {}", q.len(), q.front().unwrap());
    }
}
"#,
        &["[]", "[1]", "1 0 3", "[]", "[] [1] 0", "2 []"],
    );
}
