//! #773: `std::vec::Vec`. `pop()` with two element types in one program,
//! generic methods returning `T` (`v.last()`, `b.get()`), hardware `Vec`s
//! behind an alias, a tuple or a struct field, and `Vec<Char>`.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn metadata(name: &str, source: &str) -> String {
    let path = std::env::temp_dir().join(format!("siox_issue_773_{name}.siox"));
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, source),
            Emit::Metadata,
        ))
        .render_diagnostics()
}

#[cfg(feature = "llvm")]
fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_issue_773_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(dir.join("t.bin"))
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(dir.join("t.bin")).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(run.status.success(), "{name}: {out}");
    out
}

#[cfg(feature = "llvm")]
#[test]
fn pop_lowers_beside_another_vec_type() {
    assert!(run("pop", POP).contains("v top=10"));
}

#[cfg(feature = "llvm")]
#[test]
fn a_vec_of_chars_takes_vec_methods() {
    let out = run("chars", CHARS);
    assert!(
        out.contains("n=3 last=c c=c left=2 first=a empty=false s=hi! sl=3"),
        "{out}"
    );
    assert!(out.contains("cleared=true"), "{out}");
}

#[test]
fn generic_returns_and_hardware_vecs_are_checked() {
    let text = metadata("checks", CHECKS);
    assert_eq!(
        text.matches("a `Vec` grows at run time, so it has no hardware form")
            .count(),
        3,
        "{text}"
    );
    // `v.last()`, `v.pop()` and `b.get()` are typed, so a wrong use of
    // each is reported rather than passing as an error type: the `Vec`'s
    // return an `Option` (owner, 2026-12-02).
    assert_eq!(
        text.matches("cannot initialize [Char; 3] with Option")
            .count(),
        2,
        "{text}"
    );
    assert_eq!(
        text.matches("cannot initialize [Char; 3] with integer")
            .count(),
        1,
        "{text}"
    );
    assert!(
        text.contains("has no method `non_existent_on_last`"),
        "{text}"
    );
    assert!(text.contains("has no method `also_non_existent`"), "{text}");
}

#[test]
fn vec_of_chars_writes_are_reported() {
    let text = metadata("writes", WRITES);
    for message in [
        "writing an element of a `Vec<Char>` is not supported yet",
        "`Vec<Char>::insert` is not supported yet",
        "`Vec<Char>::remove` is not supported yet",
    ] {
        assert_eq!(text.matches(message).count(), 1, "`{message}`:\n{text}");
    }
}

const POP: &str = r#"module test_vec_runtime;

use std::vec::Vec;
use std::bits::unsigned;

#[test]
entity Tb {}
impl Tb {
    process {
        let v: Vec<integer>;
        let vu: Vec<unsigned<8>>;
        v.push(10);
        let top_i: integer = v.pop().unwrap();
        print!("v top={}\n", top_i);
    }
}
"#;

const CHARS: &str = r#"module i773h;
use std::vec::Vec;
#[test] entity Tb {}
impl Tb {
    process {
        let vc: Vec<Char>;
        vc.push('a'); vc.push('b'); vc.push('c');
        let n: integer = vc.len();
        let last: Char = vc.last().unwrap();
        let c: Char = vc.pop().unwrap();
        let s: String = "hi";
        s.push('!');
        print!("n={} last={} c={} left={} first={} empty={} s={} sl={}\n", n, last, c, vc.len(), vc[0], vc.is_empty(), s, s.len());
        vc.clear();
        print!("cleared={}\n", vc.is_empty());
    }
}
"#;

const CHECKS: &str = r#"module test_vec_and_generic_bugs;

use std::vec::Vec;

struct Box<T> { pub val: T }
impl<T> Box<T> {
    pub fn get() -> T { return self.val; }
}

type MyVec = Vec<integer>;
struct VecHolder { pub v: Vec<integer> }

entity Hw { o: integer out }
impl Hw {
    let v_alias: MyVec;
    let v_tuple: (Vec<integer>, integer);
    let v_holder: VecHolder;
    o = 0;
}

#[test]
entity Tb {}
impl Tb {
    process {
        let v: Vec<integer>;
        v.push(10);
        let bad_last: [Char; 3] = v.last();
        let bad_pop: [Char; 3] = v.pop();
        v.last().non_existent_on_last();

        let b: Box<integer> = Box { .val = 42 };
        let bad_box: [Char; 3] = b.get();
        b.get().also_non_existent();
    }
}
"#;

const WRITES: &str = r#"module i773g;
use std::vec::Vec;
#[test] entity Tb {}
impl Tb {
    process {
        let vc: Vec<Char>;
        vc.push('a'); vc.push('b');
        vc[0] = 'x';
        vc.insert(0, 'z');
        let r: Char = vc.remove(0);
    }
}
"#;
