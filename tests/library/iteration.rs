//! Iteration through traits, as Rust's (owner ruling 2026-12-02): `for x in
//! c` takes `c.into_iter()` (core `IntoIterator`) and binds `x` to what the
//! iterator's (core `Iterator`) `next()` returns, until that is `None`. std's
//! collections and `Range` implement it, and so can a user type. The traits
//! name their types as associated types (`type Item;`), new with them.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn build(name: &str, source: &str, emit: Emit) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_iteration_{}", std::process::id()));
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

fn run(name: &str, source: &str) -> String {
    let (ok, diagnostics, binary) = build(name, source, Emit::TestExecutable);
    assert!(ok, "{diagnostics}");
    // Each `print!` reaches the report as its own line.
    String::from_utf8_lossy(&Command::new(&binary).output().unwrap().stdout).replace('\n', "")
}

#[test]
fn collections_and_ranges_iterate() {
    let out = run(
        "std",
        r#"module m;
use std::collections::{VecDeque, BinaryHeap, LinkedList, BTreeSet, BTreeMap};
#[test] entity Tb {}
impl Tb { process {
    let q: VecDeque<integer>;
    for x in q { print!("never"); }
    q.push_back(2); q.push_back(3); q.push_front(1);
    let gone: integer = q.pop_front().unwrap();
    print!("<");
    for x in q { print!("q{} ", x); }
    let s: BTreeSet<integer>;
    let added: Bool = s.insert(5);
    added = s.insert(1);
    for x in s { print!("s{} ", x); }
    let h: BinaryHeap<integer>;
    h.push(3); h.push(9);
    for x in h { print!("h{} ", x); }
    let l: LinkedList<integer>;
    l.push_back(8); l.push_front(7);
    for x in l { print!("l{} ", x); }
    let down: Range = 3..1;
    for k in down { print!("d{} ", k); }
    let up: Range = 0..1;
    for k in up { print!("u{} ", k); }
    let m: BTreeMap<integer, integer>;
    m.insert(2, 20); m.insert(1, 10);
    for e in m { print!("m{}={} ", e.0, e.1); }
    print!(">\n");
} }
"#,
    );
    assert!(
        out.contains("<q2 q3 s1 s5 h9 h3 l7 l8 d3 d2 d1 u0 u1 m1=10 m2=20 >"),
        "{out}"
    );
    assert!(!out.contains("never"), "{out}");
}

#[test]
fn a_user_type_iterates() {
    let out = run(
        "user",
        r#"module m;
// An iterator of its own: `for` takes it as it is.
pub struct Countdown { pub left: integer }
impl Iterator for Countdown {
    type Item = integer;
    fn next() -> Option<integer> {
        if self.left == 0 { return None; }
        self.left = self.left - 1;
        return Some(self.left + 1);
    }
}
// A collection: `for` asks it for an iterator.
pub struct Trio { pub base: integer }
impl IntoIterator for Trio {
    type Item = integer;
    type IntoIter = Countdown;
    fn into_iter() -> Countdown { return Countdown { .left = self.base }; }
}
#[test] entity Tb {}
impl Tb { process {
    print!("<");
    let c: Countdown = Countdown { .left = 3 };
    for k in c { print!("c{} ", k); }
    let t: Trio = Trio { .base = 2 };
    for k in t { print!("t{} ", k); }
    print!(">\n");
} }
"#,
    );
    assert!(out.contains("<c3 c2 c1 t2 t1 >"), "{out}");
}

#[test]
fn an_impl_names_exactly_its_associated_types() {
    let (_, text, _) = build(
        "missing",
        r#"module m;
pub struct A { pub n: integer }
impl Iterator for A {
    type Extra = integer;
    fn next() -> Option<integer> { return None; }
}
"#,
        Emit::Metadata,
    );
    assert!(
        text.contains("this impl does not name the associated type `Item`"),
        "{text}"
    );
    assert!(
        text.contains("`Iterator` has no associated type `Extra`"),
        "{text}"
    );
}

/// `next()` is an ordinary method: it gives the items one by one, and `None`
/// after the last, again and again.
#[test]
fn next_returns_none_after_the_last_item() {
    let out = run(
        "next",
        r#"module m;
use core::ops::RangeIter;
use std::collections::{VecDeque, BTreeMap};
#[test] entity Tb {}
impl Tb { process {
    let r: Range = 2..1;
    let it: RangeIter = r.into_iter();
    print!("<{} {}", it.next().unwrap(), it.next().unwrap());
    print!(" {} {}", it.next().is_none(), it.next().is_none());
    let q: VecDeque<String>;
    print!(" {}", q.into_iter().next().is_none());
    q.push_back("a"); q.push_back("b");
    for x in q { for y in q { if x != y { print!(" {}{}", x, y); } } }
    let m: BTreeMap<integer, Vec<String>>;
    m.insert(2, ["c", "d"]); m.insert(1, []);
    for e in m { print!(" {}{}", e.0, e.1); }
    print!(">\n");
} }
"#,
    );
    assert!(
        out.contains("<2 1 true true true ab ba 1[] 2[c, d]>"),
        "{out}"
    );
}

/// Until 2026-12-24 an iterator had `done()`, and `next()` returned the item.
#[test]
fn an_iterator_of_the_old_form_is_an_error() {
    let source = |methods: &str| {
        format!(
            "module m;\npub struct A {{ pub n: integer }}\nimpl Iterator for A {{\n    \
             type Item = integer;\n{methods}\n}}\n"
        )
    };
    let rendered = |name, methods| build(name, &source(methods), Emit::Metadata).1;
    let text = rendered(
        "done",
        "fn done() -> Bool { return true; }\nfn next() -> integer { return 0; }",
    );
    assert!(
        text.contains("`done` is not a method of trait `Iterator`"),
        "{text}"
    );
    assert!(
        text.contains(
            "an iterator ends when `next()` returns `None`: write `fn next() -> Option<..>`"
        ),
        "{text}"
    );
    let text = rendered("item", "fn next() -> integer { return 0; }");
    assert!(
        text.contains("`next` returns `Option<integer>` in `Iterator`, not `integer`"),
        "{text}"
    );
    let text = rendered("other", "fn next() -> Option<Bool> { return None; }");
    assert!(
        text.contains("`next` returns `Option<integer>` in `Iterator`, not `Option<Bool>`"),
        "{text}"
    );
}

/// An associated type is a type argument as any type is, of `Self` in the
/// trait and of a bounded parameter.
#[test]
fn an_associated_type_is_a_type_argument() {
    let out = run(
        "argument",
        r#"module m;
pub trait Source { type Item; fn all() -> Vec<Self::Item>; }
pub struct Two { pub n: integer }
impl Source for Two {
    type Item = integer;
    fn all() -> Vec<Self::Item> {
        let v: Vec<Self::Item> = [self.n, self.n + 1];
        return v;
    }
}
pub fn first<S: Source>(s: S) -> Option<S::Item> { return s.all().first(); }
#[test] entity Tb {}
impl Tb { process {
    let t: Two = Two { .n = 4 };
    let f: Option<integer> = first(t);
    print!("<{} {}>\n", t.all(), f.unwrap());
} }
"#,
    );
    assert!(out.contains("<[4, 5] 4>"), "{out}");
}
