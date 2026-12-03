//! Regression tests for issue #852.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fix_852_{}", std::process::id()));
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
fn tuple_and_fixed_array_equality_uses_custom_eq_and_string_contents() {
    let out = run(
        "eq_aggregates_852",
        r#"module eq_aggregates_852;

struct Key { pub v: integer, pub tag: integer }

impl Eq<Key> for Key {
    fn eq(rhs: Key) -> Bool {
        return self.v == rhs.v;
    }
}

#[test]
entity Tb {}
impl Tb {
    process {
        let k1a: Key = Key { .v = 1, .tag = 10 };
        let k1b: Key = Key { .v = 1, .tag = 20 };
        let k2: Key = Key { .v = 2, .tag = 10 };

        // Tuple with custom Eq struct
        let t1: (Key, integer) = (k1a, 5);
        let t2: (Key, integer) = (k1b, 5);
        let t3: (Key, integer) = (k2, 5);

        // Fixed array with custom Eq struct
        let a1: Key[2] = [k1a, k1a];
        let a2: Key[2] = [k1b, k1b];
        let a3: Key[2] = [k1a, k2];

        // Fixed array of String (distinct handles, equal contents)
        let s1: String = "hello";
        let s2: String = format!("hel{}", "lo");
        let s3: String = "world";
        let sa1: String[1] = [s1];
        let sa2: String[1] = [s2];
        let sa3: String[1] = [s3];

        // Tuple with String and nested tuple
        let st1: (String, integer) = (s1, 7);
        let st2: (String, integer) = (s2, 7);
        let st3: (String, integer) = (s3, 7);

        let nt1: ((Key, String), integer) = ((k1a, s1), 9);
        let nt2: ((Key, String), integer) = ((k1b, s2), 9);
        let nt3: ((Key, String), integer) = ((k2, s1), 9);

        // Fixed array of tuples with custom Eq, and tuple of fixed array + String
        let ta1: (Key, integer)[2] = [t1, t1];
        let ta2: (Key, integer)[2] = [t2, t2];
        let ta3: (Key, integer)[2] = [t1, t3];
        let at1: (Key[2], String) = (a1, s1);
        let at2: (Key[2], String) = (a2, s2);
        let at3: (Key[2], String) = (a3, s1);

        assert!(t1 == t2 and not (t1 != t2) and t1 != t3);
        assert!(a1 == a2 and not (a1 != a2) and a1 != a3);
        assert!(sa1 == sa2 and not (sa1 != sa2) and sa1 != sa3);
        assert!(st1 == st2 and not (st1 != st2) and st1 != st3);
        assert!(nt1 == nt2 and not (nt1 != nt2) and nt1 != nt3);
        assert!(ta1 == ta2 and not (ta1 != ta2) and ta1 != ta3);
        assert!(at1 == at2 and not (at1 != at2) and at1 != at3);
        print!("ok852");
    }
}
"#,
    );
    assert!(out.contains("ok852"), "{out}");
}
