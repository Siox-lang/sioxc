//! A `let` is in scope after it, as in Rust: `let x: T = x + 1;` reads an outer
//! `x`. It read itself, which was "no native lowering" in a function and the
//! default value, without a word, in a process.
#![cfg(feature = "llvm")]

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile(name: &str, source: &str, emit: Emit) -> siox::compiler::Compilation {
    let dir = std::env::temp_dir().join(format!("siox_let_scope_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join("m.siox"), source.to_string()),
            emit,
        )
        .with_output(dir.join(name)),
    )
}

#[track_caller]
fn prints(name: &str, source: &str, lines: &[&str]) {
    let compilation = compile(name, source, Emit::TestExecutable);
    let said = compilation.render_diagnostics();
    assert!(compilation.succeeded() && said.is_empty(), "{said}");
    let binary = std::env::temp_dir()
        .join(format!("siox_let_scope_{}", std::process::id()))
        .join(name);
    let output = Command::new(binary).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    for line in lines {
        assert!(text.contains(line), "{line}: {text}");
    }
}

#[test]
fn an_initializer_reads_the_outer_name() {
    prints(
        "functions",
        r#"module m;
const c: integer = 5;
struct Holder { pub value: integer }
impl Holder { pub fn next() -> integer { let value: integer = value + 1; return value; } }
fn parameter(x: integer) -> integer { let x: integer = x + 1; return x; }
fn local(a: integer) -> integer {
    let x: integer = a;
    if a > 0 { let x: integer = x + 1; if a > 1 { let x: integer = x * 10; return x; } return x; }
    return x;
}
fn above(a: integer) -> integer {
    let x: integer = a;
    if a > 0 { let y: integer = x; x = 50; let x: integer = 7; return x * 100 + y; }
    return x;
}
fn constant() -> integer { let c: integer = c + 1; return c; }
fn width(x: unsigned<8>) -> integer { let x: unsigned<x::length * 2> = 1; return x::length; }
fn payload(o: Option<integer>) -> integer {
    match o { Some(x) => { let x: integer = x + 1; return x; } None => { return 0; } }
}
fn largest(a: integer, b: integer) -> integer { let max: integer = std::math::max(a, b); return max; }
fn assigned(x: integer) -> integer { let x: integer = x; x = x + 1; return x; }
#[test] entity Tb {}
impl Tb {
    let n: integer = 4;
    process {
        let h: Holder = { .value = 1 };
        let n: integer = n + 1;
        print!("field {} process {}", h.next(), n);
        print!("parameter {} constant {} payload {}", parameter(3), constant(), payload(Some(1)));
        print!("local {} {} {}", local(0), local(1), local(2));
        print!("above {} width {} largest {}", above(3), width(0), largest(4, 9));
        let k: integer = 1;
        print!("assigned {} {}", assigned(k), k);
        for i in 0..1 { let i: integer = i * 3; print!("loop {}", i); }
    }
}
"#,
        &[
            "field 2 process 5",
            "parameter 4 constant 6 payload 2",
            "local 0 2 30",
            "above 703 width 16 largest 9",
            "assigned 2 1",
            "loop 0\nloop 3",
        ],
    );
}

#[test]
fn a_hardware_process_reads_the_port_and_the_outer_local() {
    prints(
        "hardware",
        r#"module m;
entity E { a: unsigned<8> in, y: unsigned<8> out, z: unsigned<8> out }
impl E {
    process { let a: unsigned<8> = a + 1; y = a; }
    process {
        let v: unsigned<8> = a;
        for i in 0..1 { let v: unsigned<8> = v + 2 + i; z = v; }
    }
}
#[test] entity Tb {}
impl Tb {
    let a: unsigned<8> = 4;
    let y: unsigned<8>;
    let z: unsigned<8>;
    let e: E = { .a = a, .y = y, .z = z };
    process {
        await 1ns;
        print!("hardware {} {}", y, z);
    }
}
"#,
        &["hardware 5 7"],
    );
}

#[test]
fn a_name_above_its_only_declaration_is_unknown() {
    let said = compile(
        "unknown",
        "module m;\nfn f() -> integer { let y: integer = x; let x: integer = 7; return x + y; }\n",
        Emit::Metadata,
    )
    .render_diagnostics();
    assert!(said.contains("unknown value `x`"), "{said}");
    // The later `x` has another name in the compiler, not in a message.
    let said = compile(
        "written",
        "module m;\nfn f(x: integer) -> integer { let x: Bool = x == 1; x = 3.5; return 1; }\n",
        Emit::Metadata,
    )
    .render_diagnostics();
    assert!(said.contains("error"), "{said}");
    assert!(!said.contains("x#"), "{said}");
}
