//! Regression tests for issue #854.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fix_854_{}", std::process::id()));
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
fn vec_element_places_write_back_on_mutating_calls_and_methods() {
    let out = run(
        "vec_elem_mut_854",
        r#"module vec_elem_mut_854;

use std::mem::{swap, replace};

struct Counter { pub n: integer }
impl Counter {
    pub fn bump() {
        self.n = self.n + 1;
    }
}

fn inc(x: integer) {
    x = x + 1;
}

#[test]
entity Tb {}
impl Tb {
    process {
        // 1. std::mem::swap and std::mem::replace on Vec elements
        let v: Vec<integer> = [7, 8];
        swap(v[0], v[1]);
        assert!(v[0] == 8 and v[1] == 7);
        let old: integer = replace(v[0], 99);
        assert!(old == 8 and v[0] == 99 and v[1] == 7);

        // 2. User function mutating parameter
        let v2: Vec<integer> = [10, 20];
        inc(v2[0]);
        assert!(v2[0] == 11 and v2[1] == 20);

        // 3. Mutating method on struct element of Vec, and swap on field of Vec element
        let vc: Vec<Counter> = [Counter { .n = 5 }, Counter { .n = 10 }];
        vc[0].bump();
        assert!(vc[0].n == 6);
        swap(vc[0].n, vc[1].n);
        assert!(vc[0].n == 10 and vc[1].n == 6);

        // 4. Mutating method on String element of Vec<String>
        let vs: Vec<String> = ["hi"];
        vs[0].push_str("!");
        assert!(vs[0] == "hi!");

        print!("ok854");
    }
}
"#,
    );
    assert!(out.contains("ok854"), "{out}");
}
