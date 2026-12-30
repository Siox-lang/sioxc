//! Regression tests for issue #843.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fix_843_{}", std::process::id()));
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
    assert!(
        output.status.success(),
        "test binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace('\n', "")
}

#[test]
fn collections_dispatch_custom_eq_and_ord() {
    let out = run(
        "collections_eq_ord_843",
        r#"module collections_eq_ord_843;

use std::collections::{BTreeSet, BTreeMap, BinaryHeap};

struct Key { pub v: integer, pub tag: integer }

impl Eq<Key> for Key {
    fn eq(rhs: Key) -> Bool {
        return self.v == rhs.v;
    }
}

impl Ord<Key> for Key {
    fn lt(rhs: Key) -> Bool {
        return self.v > rhs.v;
    }
    fn le(rhs: Key) -> Bool {
        return self.v >= rhs.v;
    }
}

#[test]
entity Tb {}
impl Tb {
    process {
        let k1a: Key = Key { .v = 1, .tag = 10 };
        let k1b: Key = Key { .v = 1, .tag = 20 };
        let k3: Key = Key { .v = 3, .tag = 30 };
        let k2: Key = Key { .v = 2, .tag = 40 };

        // BTreeSet<Key>
        let s: BTreeSet<Key>;
        let i1: Bool = s.insert(k1a);
        let i2: Bool = s.insert(k1b);
        let i3: Bool = s.insert(k3);
        let i4: Bool = s.insert(k2);
        assert!(i1 and not i2 and i3 and i4);
        assert!(s.len() == 3);
        assert!(s.contains(k1b));
        let sv: Vec<Key> = s.to_vec();
        assert!(sv[0].v == 3 and sv[1].v == 2 and sv[2].v == 1);

        // BTreeMap<Key, integer>
        let m: BTreeMap<Key, integer>;
        m.insert(k1a, 100);
        m.insert(k1b, 200);
        assert!(m.len() == 1);
        assert!(m.get(k1a).unwrap() == 200);

        // BinaryHeap<Key> (max-heap in reversed Ord -> pops v=1 first)
        let h: BinaryHeap<Key>;
        h.push(k1a);
        h.push(k3);
        h.push(k2);
        assert!(h.pop().unwrap().v == 1);
        assert!(h.pop().unwrap().v == 2);
        assert!(h.pop().unwrap().v == 3);
        print!("ok843a");
    }
}
"#,
    );
    assert!(out.contains("ok843a"), "{out}");
}

#[test]
fn btreemap_with_string_iterates_and_string_tuples_lower() {
    let out = run(
        "btreemap_str_iter_843",
        r#"module btreemap_str_iter_843;

use std::collections::BTreeMap;

fn swap_pair(p: (integer, String)) -> (String, integer) {
    return (p.1, p.0);
}

#[test]
entity Tb {}
impl Tb {
    process {
        let s: String = "hi";
        let q: (String, integer) = swap_pair((42, s));
        assert!(q.0 == "hi" and q.1 == 42);

        let sm: BTreeMap<String, integer>;
        sm.insert("b", 2);
        sm.insert("a", 1);
        sm.insert("c", 3);
        for e in sm {
            print!("({}={})", e.0, e.1);
        }

        let im: BTreeMap<integer, String>;
        im.insert(2, "two");
        im.insert(1, "one");
        for e in im {
            print!("[{}={}]", e.0, e.1);
        }
    }
}
"#,
    );
    assert!(out.contains("(a=1)(b=2)(c=3)"), "{out}");
    assert!(out.contains("[1=one][2=two]"), "{out}");
}
