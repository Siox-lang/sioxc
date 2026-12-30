//! An enum's constants are its source numbers while they are computed and its
//! codes once stored (`ir::storage`), in whatever way hardware or a process
//! comes to one: a name, a call, an argument, a generic parameter.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const SOURCE: &str = r#"module g;
enum K { A = 90, B = 4, C = -7 }
type L = K;
const TOP: L = K::A;
fn high() -> L { return TOP; }
fn low(k: K) -> K { return if k == high() { K::C } else { k }; }
fn number(k: K) -> integer { return integer(k); }
fn lowest(k: K) -> Bool { return k == K::C and integer(k) < 0; }
const LOW: K = low(TOP);
const FOUND: Bool = lowest(LOW) and LOW == K::C and not (LOW == TOP);
entity Gen<S: K> { y: K out, n: integer out, same: Bool out }
impl<R: K> Gen<R> { y = R; n = integer(R); same = R == high(); }
entity E { k: K in, a: K out, b: K out, c: Bool out, d: integer out, e: integer out, f: integer out }
impl E { a = high(); b = low(high()); c = k == high(); d = number(K::C); e = number(high()); f = integer(k); }
#[test] entity T {}
impl T {
    let k: K; let e: E = { .k = k };
    let g: Gen<K::C> = {}; let h: Gen<TOP> = {};
    process {
        await 1ns;
        print!("| {} {} {} {} {} {}", e.a, e.b, e.c, e.d, e.e, e.f);
        print!("| {} {} {} {} {} {}", g.y, g.n, g.same, h.y, h.n, h.same);
        k = K::C; await 1ns;
        print!("| {} {} {} {}", e.c, e.f, number(k), low(k) == K::C);
        k = high(); await 1ns;
        print!("| {} {} {} {}", e.c, e.f, low(k), high() == TOP);
        print!("| {} {} {}", LOW, FOUND, lowest(k));
    }
}
"#;

#[test]
fn a_constant_is_stored_as_its_code_however_it_is_named() {
    let directory =
        std::env::temp_dir().join(format!("siox_enum_constants_{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let binary = directory.join("test");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(directory.join("g.siox"), SOURCE),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary)
        .current_dir(&directory)
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = printed
        .lines()
        .filter_map(|line| line.strip_prefix("| "))
        .collect();
    assert_eq!(
        lines,
        [
            "A C true -7 90 90",
            "C -7 false A 90 true",
            "false -7 -7 true",
            "true 90 C true",
            "C true false"
        ]
    );
    std::fs::remove_dir_all(directory).unwrap();
}
