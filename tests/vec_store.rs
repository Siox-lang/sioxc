//! `Vec` is std's type over the runtime array `[T]`: what changes its length,
//! `push`, `pop`, `truncate` and `clear`, is siox over two intrinsics of
//! `core::intrinsics`. Taking elements out is done where they are, which no
//! copy, loop or earlier read of the vector may see.
#![cfg(feature = "llvm")]

use std::process::Command;

/// Build and run `source`; what it printed, whether it passed.
fn run(name: &str, source: &str) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!("siox_vec_store_{name}_{}", std::process::id()));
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

/// Loops, copies and earlier reads keep the elements they had.
#[test]
fn shortening_is_seen_by_the_vector_alone() {
    prints(
        "shortening_is_seen_by_the_vector_alone",
        r#"module shrink;
struct Q { pub items: Vec<integer>, pub n: integer }
impl Q {
    pub fn drain() { self.items.clear(); self.n = 0; }
}
fn sum_to(v: Vec<integer>, n: integer) -> integer {
    let t: integer = n;
    for x in v { t = t + x; }
    return t;
}
#[test]
entity A {}
impl A {
    process {
        let v: Vec<integer> = [1, 2, 3, 4];
        for x in v { v.truncate(1); print!("{}", x); }
        print!("{} {}", v, v.len());
        let w: Vec<integer> = [1, 2, 3, 4];
        print!("{} {}", w, w.pop().unwrap());
        print!("{} {}", w.pop().unwrap(), w);
        print!("{}", sum_to(w, w.pop().unwrap()));
        let q: Q = Q { .items = [5, 6], .n = 2 };
        let r: Q = q;
        for x in q.items { q.drain(); print!("{}", x); }
        print!("{} {} {}", q.items, r.items, r.n);
        let rows: Vec<Vec<integer>> = [[1, 2], [3]];
        let copy: Vec<Vec<integer>> = rows;
        rows[0].clear(); rows[0].push(7);
        let last: Option<Vec<integer>> = rows.pop();
        print!("{} {} {} {}", rows.len(), rows[0], last.unwrap(), copy[0]);
        for row in rows { rows[0].clear(); print!("{}", row); }
        let e: Vec<integer>;
        print!("{} {}", e.pop().is_none(), e);
        e.truncate(3); e.clear();
        e.push(1);
        let f: Vec<integer> = e;
        e.clear(); e.push(9);
        print!("{} {}", e, f);
    }
}
#[test]
entity B {}
impl B {
    process {
        let w: Vec<integer> = [0, 1, 2, 3];
        let a: integer = w[w.pop().unwrap()];
        print!("{} {}", a, w);
    }
}
"#,
        &[
            "1",
            "2",
            "3",
            "4",
            "[1] 1",
            "[1, 2, 3] 4",
            "3 [1, 2]",
            "3",
            "5",
            "6",
            "[] [5, 6] 2",
            "1 [7] [3] [1, 2]",
            "[7]",
            "true []",
            "[9] [1]",
            "3 [0, 1, 2]",
        ],
    );
}

/// A loop over a collection goes over what it held at the start.
#[test]
fn loops_over_collections_that_shrink() {
    prints(
        "loops_over_collections_that_shrink",
        r#"module keys;
use std::collections::{BTreeMap, VecDeque};
#[test]
entity A {}
impl A {
    process {
        let m: BTreeMap<integer, integer>;
        m.insert(1, 10); m.insert(2, 20); m.insert(3, 30);
        for k in m.keys() { let g: Option<integer> = m.remove(k); print!("{} {}", k, g.unwrap()); }
        print!("{}", m.len());
        let q: VecDeque<integer>;
        q.push_back(1); q.push_back(2); q.push_back(3);
        for x in q { print!("{} {}", x, q.pop_front().unwrap()); }
        q.push_back(4); q.push_back(5);
        for x in q.to_vec() { print!("{} {}", x, q.pop_back().unwrap()); }
        for x in q { print!("{}", x); }
        m.insert(1, 10); m.insert(2, 20);
        for e in m { m.clear(); print!("{} {}", e.0, e.1); }
    }
}
"#,
        &[
            "1 10", "2 20", "3 30", "0", "1 1", "2 2", "3 3", "4 5", "5 4", "1 10", "2 20",
        ],
    );
}

/// A vector in a struct in a vector grows in its place.
#[test]
fn vectors_inside_elements_change_in_place() {
    prints(
        "vectors_inside_elements_change_in_place",
        r#"module deep;
use std::numeric::Byte;
pub struct Q<T> { pub i: Vec<T>, pub n: integer }
impl<T> Q<T> { pub fn put(x: T) { self.i.push(x); self.n = self.n + 1; } pub fn take() -> Option<T> { self.n = self.n - 1; return self.i.pop(); } }
pub struct R { pub i: Vec<integer> }
#[test]
entity A {}
impl A {
    process {
        let r: Vec<R>;
        r.push(R { .i = [] });
        r.push(R { .i = [1] });
        r[0].i.push(2); r[0].i.push(3); r[1].i.push(4);
        print!("{} {} {}", r.len(), r[0].i, r[1].i);
        print!("{}", r[0].i.pop().unwrap());
        print!("{}", r[0].i);
        r[1].i.clear(); r[1].i.push(8);
        print!("{}", r[1].i);
        let q: Vec<Q<Byte>>;
        q.push(Q<Byte> { .i = [], .n = 0 });
        q[0].i.push(2);
        q[0].put(3);
        print!("{} {}", q[0].i, q[0].n);
        let t: Option<Byte> = q[0].take();
        print!("{} {} {}", t.unwrap(), q[0].i, q[0].n);
        let a: [Vec<integer>; 2] = [[], [1]];
        a[0].push(5); a[1].push(6);
        print!("{} {}", a[0], a[1]);
        let g: Vec<Vec<Vec<integer>>>;
        g.push([]); g[0].push([]); g[0][0].push(4);
        print!("{}", g[0][0]);
    }
}
"#,
        &[
            "2 [2, 3] [1, 4]",
            "3",
            "[2]",
            "[8]",
            "[2, 3] 1",
            "3 [2] 0",
            "[5] [1, 6]",
            "[4]",
        ],
    );
}

/// Popping copies nothing: 40000 pops of a vector that long took 6 GB.
#[test]
fn pop_does_not_copy() {
    prints(
        "pops",
        r#"module pops;
#[test]
entity Tb {}
impl Tb {
    process {
        let v: Vec<integer> = [];
        for i in 0 .. 39999 { v.push(i); }
        let t: integer = 0;
        for i in 0 .. 39999 { t = t + v.pop().unwrap(); }
        print!("{} {}", t, v.len());
    }
}
"#,
        &["799980000 0"],
    );
}

/// What fails in a call of `push` is reported at that call, once.
#[test]
fn failures_name_the_line_once() {
    let program = |line: &str| {
        format!(
            "module m;\nuse std::numeric::Byte;\n#[test]\nentity A {{}}\nimpl A {{ process {{\n\
             let v: Vec<Byte> = [1];\nlet x: integer = 300;\n{line}\nprint!(\"{{}} {{}}\", v, x);\n}} }}\n"
        )
    };
    let (text, passed) = run("range", &program("v.push(x);"));
    assert!(
        !passed && text.contains("value 300 is outside declared range 0..255"),
        "{text}"
    );
    assert!(text.contains("range.siox:8:8"), "{text}");
    let (text, passed) = run("remove", &program("print!(\"{}\", v.remove(4));"));
    assert!(
        !passed && text.contains("index 4 is outside declared range 0..0"),
        "{text}"
    );
    assert_eq!(text.matches("  --> ").count(), 1, "{text}");
}

/// A struct, tuple, sum or collection that holds a vector has one of its own.
#[test]
fn what_holds_a_vector_is_a_value() {
    prints(
        "what_holds_a_vector_is_a_value",
        r#"module ownt;
use std::collections::{VecDeque, BTreeMap};
pub struct R { pub i: Vec<integer>, pub n: integer }
fn pass(r: R) -> R { return r; }
fn made(v: Vec<integer>) -> R { return R { .i = v, .n = 1 }; }
#[test]
entity A {}
impl A {
    process {
        let v: Vec<integer> = [1, 2];
        let r: R = R { .i = v, .n = 1 };
        v[0] = 8;
        print!("a {}", r.i);
        let s: R = r;
        s.i.push(3);
        print!("b {} {}", r.i, s.i);
        let t: (Vec<integer>, integer) = (v, 1);
        v[0] = 9;
        print!("c {}", t.0);
        let rs: Vec<R>;
        rs.push(r);
        r.i[0] = 7;
        print!("d {} {}", rs[0].i, r.i);
        rs[0] = r;
        r.i[0] = 6;
        print!("e {}", rs[0].i);
        let q: Vec<R> = rs;
        rs[0].i[0] = 5;
        rs[0].i.push(1);
        print!("f {} {}", q[0].i, rs[0].i);
        let u: R = pass(r);
        r.i[0] = 4;
        print!("g {} {}", u.i, r.i);
        let w: R = made(v);
        v[0] = 3;
        print!("h {} {}", w.i, v);
        let a: [Vec<integer>; 2] = [v, v];
        v[0] = 2; a[0][0] = 1;
        print!("i {} {} {}", a[0], a[1], v);
        let g: R = rs[0];
        rs[0].i.clear();
        print!("j {} {}", g.i, rs[0].i);
        let vv: Vec<Vec<integer>> = [v, v];
        v[0] = 0;
        vv[1].push(9);
        print!("k {} {}", vv[0], vv[1]);
        let d: VecDeque<R>;
        d.push_back(g); g.i.push(4); d.push_front(g); g.i.clear();
        let e: VecDeque<R> = d;
        let x: R = d.pop_front().unwrap();
        x.i.clear();
        print!("l {} {} {}", e.front().unwrap().i, d.front().unwrap().i, x.i);
        let m: BTreeMap<integer, Vec<integer>>;
        m.insert(1, v); v[0] = 5; m.insert(0, v);
        let y: Vec<integer> = m.get(1).unwrap();
        y.push(1);
        print!("m {} {} {}", m.get(1).unwrap(), m.get(0).unwrap(), y);
        let o: Option<R> = Some(r);
        r.i[0] = 1;
        print!("o {} {}", o.unwrap().i, r.i);
    }
}
"#,
        &[
            "a [1, 2]",
            "b [1, 2] [1, 2, 3]",
            "c [8, 2]",
            "d [1, 2] [7, 2]",
            "e [7, 2]",
            "f [7, 2] [5, 2, 1]",
            "g [6, 2] [4, 2]",
            "h [9, 2] [3, 2]",
            "i [1, 2] [3, 2] [2, 2]",
            "j [5, 2, 1] []",
            "k [2, 2] [2, 2, 9]",
            "l [5, 2, 1, 4] [5, 2, 1] []",
            "m [0, 2] [5, 2] [0, 2, 1]",
            "o [4, 2] [1, 2]",
        ],
    );
}

/// However deep the vector is.
#[test]
fn vectors_within_vectors_of_structs_are_values() {
    prints(
        "vectors_within_vectors_of_structs_are_values",
        r#"module deepc;
pub struct R { pub i: Vec<integer>, pub n: integer }
pub struct S { pub rs: Vec<R>, pub n: integer }
#[test]
entity A {}
impl A {
    process {
        let s: S = S { .rs = [R { .i = [1, 2], .n = 1 }], .n = 1 };
        let t: S = s;
        t.rs[0].i.push(3);
        t.rs[0].i[0] = 9;
        print!("a {} {}", s.rs[0].i, t.rs[0].i);
        s.rs[0].i.clear();
        print!("b {} {}", s.rs[0].i, t.rs[0].i);
        let o: Option<Vec<R>> = Some(t.rs);
        t.rs[0].i.pop();
        print!("c {} {}", o.unwrap()[0].i, t.rs[0].i);
        let names: Vec<String> = ["a", "b"];
    }
}
"#,
        &["a [1, 2] [9, 2, 3]", "b [] [9, 2, 3]", "c [9, 2, 3] [9, 2]"],
    );
}

/// What a call returned may be read from a variable, which keeps its elements.
#[test]
fn what_a_call_returned_is_shortened_alone() {
    prints(
        "what_a_call_returned_is_shortened_alone",
        r#"module temp;
use std::collections::{BTreeMap, VecDeque};
pub struct H { pub v: Vec<integer> }
impl H { pub fn all() -> Vec<integer> { return self.v; } pub fn inner() -> Vec<integer> { let t: Vec<integer> = self.v; return t; } }
fn same(v: Vec<integer>) -> Vec<integer> { return v; }
#[test]
entity A {}
impl A {
    process {
        let m: BTreeMap<integer, integer>;
        m.insert(1, 10); m.insert(2, 20);
        print!("{} {}", m.keys().pop().unwrap(), m.keys());
        let h: H = H { .v = [1, 2, 3] };
        print!("{} {}", h.all().pop().unwrap(), h.v);
        print!("{} {}", h.inner().pop().unwrap(), h.v);
        let v: Vec<integer> = [1, 2, 3];
        print!("{}", same(v).pop().unwrap());
        print!("{}", v);
        let q: VecDeque<integer>;
        q.push_back(1); q.push_back(2);
        print!("{} {}", q.to_vec().pop().unwrap(), q.len());
        h.all().clear();
        print!("{}", h.v);
        let w: Vec<integer> = [1, 2, 3];
        print!("-");
        print!("{}", w);
        let o: Option<Vec<integer>> = Some(v);
        print!("{}", o.unwrap().pop().unwrap());
        print!("{} {}", v, o.unwrap());
        let two: Vec<Vec<integer>> = [[1, 2], [3]];
        let f: Option<Vec<integer>> = two.first();
        let g: Vec<integer> = two[0];
        let p: integer = two[0].pop().unwrap();
        print!("{} {} {}", f.unwrap(), g, two[0]);
    }
}
"#,
        &[
            "2 [1, 2]",
            "3 [1, 2, 3]",
            "3 [1, 2, 3]",
            "3",
            "[1, 2, 3]",
            "2 2",
            "[1, 2, 3]",
            "-",
            "[1, 2, 3]",
            "3",
            "[1, 2, 3] [1, 2, 3]",
            "[1, 2] [1, 2] [1]",
        ],
    );
}

/// A loop variable is a copy of the element it is bound to.
#[test]
fn a_loop_variable_is_shortened_alone() {
    prints(
        "a_loop_variable_is_shortened_alone",
        r#"module bpop;
pub struct R { pub i: Vec<integer>, pub n: integer }
fn takes(v: Vec<integer>) -> integer { return v.pop().unwrap(); }
#[test]
entity A {}
impl A {
    process {
        let vv: Vec<Vec<integer>> = [[1, 2, 3]];
        for z in vv { print!("{}", z.pop().unwrap()); }
        print!("a {}", vv[0]);
        for z in vv { z.clear(); }
        print!("b {}", vv[0]);
        let rs: Vec<R> = [R { .i = [1, 2], .n = 1 }];
        for z in rs { z.i.truncate(1); }
        print!("c {}", rs[0].i);
        let ar: [Vec<integer>; 1] = [[1, 2]];
        for z in ar { z.clear(); }
        print!("d {}", ar[0]);
        let w: Option<Vec<integer>> = Some([1, 2]);
        match w { Some(z) => { z.clear(); } None => {} }
        print!("e {}", w.unwrap());
        let k: Vec<integer> = [4, 5];
        print!("{}", takes(k));
        print!("f {}", k);
        for z in vv { print!("{}", takes(z)); }
        print!("g {}", vv[0]);
    }
}
"#,
        &[
            "3",
            "a [1, 2, 3]",
            "b [1, 2, 3]",
            "c [1, 2]",
            "d [1, 2]",
            "e []",
            "5",
            "f [4]",
            "3",
            "g [1, 2, 3]",
        ],
    );
}
