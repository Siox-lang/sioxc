//! A struct-typed port keeps its struct when a view of the same leaf name is
//! loaded from another module: lowering type keys must name the declaration,
//! so struct `a::Foo` and view `v::Foo` never share the key `Foo`.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

const STRUCT_MODULE: &str = "module a;
use std::ops::Add;
pub struct Foo { pub value: integer }
impl Add<Foo, integer> for Foo {
    fn add(rhs: Foo) -> integer { return self.value + rhs.value + 100; }
}
impl Foo {
    pub fn get() -> integer { return self.value * 3; }
}
";

/// Build `root` with the given sibling modules and return the native output.
fn run(name: &str, modules: &[(&str, &str)], root: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_pview_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, source) in modules {
        std::fs::write(dir.join(format!("{file}.siox")), source).unwrap();
    }
    let binary = dir.join("test.bin");
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("input.siox"), root),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}\n{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    std::fs::remove_dir_all(&dir).unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn struct_port_ignores_a_namesake_view_in_another_module() {
    let out = run(
        "repro",
        &[
            ("a", STRUCT_MODULE),
            (
                "dut",
                "module dut;
                 use a::Foo;
                 pub entity Dut { x: Foo in, s: integer out, g: integer out }
                 impl Dut { s = x + x; g = x.get(); }",
            ),
            (
                "v",
                "module v;
                 pub struct Wire { pub data: integer }
                 pub view Foo for Wire { data out }",
            ),
        ],
        "module probe;
         use a::Foo;
         use dut::Dut;
         use V = v::Foo;
         use v::Wire;
         #[test] entity T {}
         impl T {
             let x: Foo = { .value = 5 };
             let d: Dut = { .x = x };
             process {
                 let w: Wire V;
                 await 1ns;
                 print!(\"|HW {} {}|\", d.s, d.g);
             }
         }",
    );
    assert!(out.contains("|HW 110 15|"), "{out}");
}

#[test]
fn namesake_struct_and_view_ports_coexist_under_own_and_renamed_imports() {
    let out = run(
        "forms",
        &[
            ("a", STRUCT_MODULE),
            (
                "dut",
                "module dut;
                 use F = a::Foo;
                 pub entity Dut { x: F in, s: integer out, g: integer out }
                 impl Dut { s = x + x; g = x.get(); }",
            ),
            (
                "v",
                "module v;
                 pub struct Wire { pub data: integer, pub back: integer }
                 pub view Foo for Wire { data in, back out }
                 impl Foo { pub fn twice() -> integer { return self.data * 2; } }",
            ),
            (
                "w",
                "module w;
                 use v::Foo;
                 use v::Wire;
                 pub entity Src { p: Wire Foo }
                 impl Src { p.back = p.twice() + 1; }",
            ),
        ],
        "module probe;
         use S = a::Foo;
         use v::Foo;
         use v::Wire;
         use dut::Dut;
         use w::Src;
         entity Local { q: Wire Foo, r: S in, t: integer out }
         impl Local { q.back = q.data + r.value; t = r + r; }
         #[test] entity T {}
         impl T {
             let x: S = { .value = 5 };
             let w1: Wire = { .data = 4, .back = 0 };
             let w2: Wire = { .data = 7, .back = 0 };
             let d: Dut = { .x = x };
             let src: Src = { .p = w1 };
             let loc: Local = { .q = w2, .r = x };
             process {
                 await 1ns;
                 print!(\"|HW {} {} {} {} {}|\", d.s, d.g, w1.back, w2.back, loc.t);
             }
         }",
    );
    assert!(out.contains("|HW 110 15 9 12 110|"), "{out}");
}
