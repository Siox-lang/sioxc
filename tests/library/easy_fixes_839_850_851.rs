//! Regression tests for issues #839, #850, and #851.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile_and_check(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_fixes_839_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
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
    let (ok, diagnostics, binary) = compile_and_check(name, source);
    assert!(ok, "{diagnostics}");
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
fn payload_enum_shadowing_and_mutation() {
    let out = run(
        "sum_839_shadow",
        r#"module sum_839_shadow;

enum Msg {
    Empty,
    Val(integer),
}

fn test_let_shadow(m: Msg) -> integer {
    match m {
        Msg::Val(x) => {
            let x: integer = 99;
            return x;
        }
        Msg::Empty => { return 0; }
    }
}

#[test]
entity Tb {}
impl Tb {
    process {
        let m: Msg = Msg::Val(42);
        let r1: integer = test_let_shadow(m);
        assert!(r1 == 99);

        let for_res: integer = 0;
        match m {
            Msg::Val(k) => {
                let sum: integer = 0;
                for k in 1..3 {
                    sum = sum + k;
                }
                for_res = sum + k;
            }
            Msg::Empty => {}
        }
        assert!(for_res == 48);

        // Assigning to a pattern-bound variable must not mutate the scrutinee `m`.
        let mutated: integer = 0;
        match m {
            Msg::Val(x) => {
                x = x + 5;
                mutated = x;
            }
            Msg::Empty => {}
        }
        assert!(mutated == 47);
        let after: integer = match m {
            Msg::Val(x) => x,
            Msg::Empty => -1,
        };
        assert!(after == 42);
        print!("ok839a");
    }
}
"#,
    );
    assert!(out.contains("ok839a"), "{out}");
}

#[test]
fn payload_enum_hw_stmt_match() {
    let out = run(
        "sum_839_hw",
        r#"module sum_839_hw;

use std::bits::unsigned;

fn mk(a: unsigned<8>) -> Option<unsigned<8>> {
    if a == 0 { return None; }
    return Some(a + 1);
}

entity HwMatchDut {
    a: unsigned<8> in,
    y: unsigned<8> out,
}

impl HwMatchDut {
    y = match mk(a) {
        Some(v) => v,
        None => 0,
    };
}

#[test]
entity Tb {}
impl Tb {
    let a: unsigned<8> = 0;
    let y: unsigned<8> = 0;
    let dut: HwMatchDut = HwMatchDut { .a = a, .y = y };

    process {
        a = 10; await 1ns;
        assert!(y == 11);
        a = 0; await 1ns;
        assert!(y == 0);
        print!("ok839b");
    }
}
"#,
    );
    assert!(out.contains("ok839b"), "{out}");
}

#[test]
fn payload_enum_rejects_unknown_struct_variant_field() {
    let (ok, diagnostics, _) = compile_and_check(
        "sum_839_unknown_field",
        r#"module sum_839_unknown_field;

enum Msg {
    Write { addr: integer, data: integer },
}

#[test]
entity Tb {}
impl Tb {
    process {
        let m: Msg = Msg::Write { .addr = 1, .data = 2, .nonexistent = 999 };
        let _x: integer = match m {
            Msg::Write { addr, .. } => addr,
        };
    }
}
"#,
    );
    assert!(!ok, "expected error for unknown struct-variant field");
    assert!(
        diagnostics.contains("has no field `nonexistent`"),
        "{diagnostics}"
    );
}

#[test]
fn struct_defaults_generic_and_array_fields() {
    let out = run(
        "defaults_850",
        r#"module defaults_850;

use std::bits::unsigned;

struct Reg<W: integer> {
    pub data: unsigned<W>,
}

impl<W: integer> Default for Reg<W> {
    static fn default() -> Reg<W> {
        return Reg<W> { .data = 42 };
    }
}

struct Pt {
    pub x: integer,
}

impl Default for Pt {
    static fn default() -> Pt {
        return Pt { .x = 77 };
    }
}

struct WithPtArr {
    pub pts: [Pt; 2],
}

#[test]
entity Tb {}
impl Tb {
    process {
        let r: Reg<8>;
        let p: Pt;
        let parr: [Pt; 2];
        let w: WithPtArr;
        assert!(r.data == 42);
        assert!(p.x == 77);
        assert!(parr[0].x == 77 and parr[1].x == 77);
        assert!(w.pts[0].x == 77 and w.pts[1].x == 77);
        print!("ok850");
    }
}
"#,
    );
    assert!(out.contains("ok850"), "{out}");
}

#[test]
fn payload_enum_self_variant_in_impl() {
    let out = run(
        "self_variant_851",
        r#"module self_variant_851;

enum Msg {
    Empty,
    Val(integer),
}

impl Msg {
    pub static fn empty() -> Self {
        return Self::Empty;
    }

    pub static fn make(n: integer) -> Self {
        return Self::Val(n);
    }

    pub fn get() -> integer {
        match self {
            Self::Empty => { return 0; }
            Self::Val(v) => { return v; }
        }
    }

    pub fn get_expr() -> integer {
        return match self {
            Self::Empty => 0,
            Self::Val(v) => v,
        };
    }
}

#[test]
entity Tb {}
impl Tb {
    process {
        let e: Msg = Msg::empty();
        let m: Msg = Msg::make(123);
        assert!(e.get() == 0);
        assert!(m.get() == 123);
        assert!(e.get_expr() == 0);
        assert!(m.get_expr() == 123);
        print!("ok851");
    }
}
"#,
    );
    assert!(out.contains("ok851"), "{out}");
}
