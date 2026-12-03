//! Regression tests for issues #840 and #845.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile_and_check(name: &str, source: &str) -> (bool, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("siox_fixes_840_{}", std::process::id()));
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
fn nested_arms_unit_variant_nested_sum_and_or_patterns() {
    let out = run(
        "nested_840",
        r#"module nested_840;

enum Msg {
    Empty,
    Val(integer),
    Pair(integer, integer),
}

fn classify_opt(o: Option<integer>) -> integer {
    return match o {
        Some(0) | Some(1) => 100,
        Some(x) => x,
        None => -1,
    };
}

fn unwrap_nested(oo: Option<Option<integer>>) -> integer {
    return match oo {
        Some(Some(x)) => x + 1,
        Some(None) => 0,
        None => -1,
    };
}

fn classify_msg(m: Msg) -> integer {
    return match m {
        Msg::Val(0) => 10,
        Msg::Val(x) => x,
        Msg::Empty | Msg::Pair(_, _) => 99,
    };
}

#[test]
entity Tb {}
impl Tb {
    process {
        let o0: Option<integer> = Some(0);
        let o1: Option<integer> = Some(1);
        let o5: Option<integer> = Some(5);
        let on: Option<integer> = None;
        assert!(classify_opt(o0) == 100);
        assert!(classify_opt(o1) == 100);
        assert!(classify_opt(o5) == 5);
        assert!(classify_opt(on) == -1);

        let oo1: Option<Option<integer>> = Some(o5);
        let oo2: Option<Option<integer>> = Some(on);
        let oo3: Option<Option<integer>> = None;
        assert!(unwrap_nested(oo1) == 6);
        assert!(unwrap_nested(oo2) == 0);
        assert!(unwrap_nested(oo3) == -1);

        assert!(classify_msg(Msg::Val(0)) == 10);
        assert!(classify_msg(Msg::Val(7)) == 7);
        assert!(classify_msg(Msg::Empty) == 99);
        assert!(classify_msg(Msg::Pair(1, 2)) == 99);
        print!("ok840");
    }
}
"#,
    );
    assert!(out.contains("ok840"), "{out}");
}

#[test]
fn nested_arms_checks_tuple_variant_arity() {
    let (ok, diagnostics, _) = compile_and_check(
        "nested_840_arity",
        r#"module nested_840_arity;

enum Msg {
    Empty,
    Val(integer),
}

#[test]
entity Tb {}
impl Tb {
    process {
        let m: Msg = Msg::Val(0);
        let _r: integer = match m {
            Msg::Val(0, 999) => 1,
            _ => 0,
        };
    }
}
"#,
    );
    assert!(!ok, "expected arity error for Msg::Val(0, 999)");
    assert!(
        diagnostics.contains("`Val` carries 1 value(s), not 2"),
        "{diagnostics}"
    );
}

#[test]
fn payload_enum_overlay_hardware_observation() {
    let out = run(
        "overlay_845",
        r#"module overlay_845;

use std::bits::unsigned;

enum Msg {
    A(unsigned<16>),
    B(unsigned<16>),
}

enum Inner {
    Empty,
    Small(unsigned<8>),
    Big(unsigned<16>),
}

entity Producer {
    sel: unsigned<2> in,
    a: unsigned<8> in,
    b: unsigned<16> in,
    out_msg: Msg out,
    out_inner: Inner out,
}

impl Producer {
    process {
        if sel == 0 {
            out_msg = Msg::A(b);
            out_inner = Inner::Empty;
        } else if sel == 1 {
            out_msg = Msg::B(b);
            out_inner = Inner::Small(a);
        } else {
            out_msg = Msg::A(b);
            out_inner = Inner::Big(b);
        }
    }
}

#[test]
entity Tb {}
impl Tb {
    let sel: unsigned<2> = 0;
    let a: unsigned<8> = 0;
    let b: unsigned<16> = 0;
    let bus_msg: Msg;
    let bus_inner: Inner;
    let prod: Producer = Producer {
        .sel = sel,
        .a = a,
        .b = b,
        .out_msg = bus_msg,
        .out_inner = bus_inner,
    };

    process {
        // Same-width variants: A(0xABCD) must not be overwritten by inactive B
        sel = 0; a = 0x12; b = 0xABCD;
        await 1ns;
        let va: unsigned<16> = match bus_msg {
            Msg::A(v) => v,
            Msg::B(_) => 0,
        };
        assert!(va == 0xABCD);

        // B(0x1234) and Small(0x34)
        sel = 1; a = 0x34; b = 0x1234;
        await 1ns;
        let vb: unsigned<16> = match bus_msg {
            Msg::A(_) => 0,
            Msg::B(v) => v,
        };
        let vs: unsigned<8> = match bus_inner {
            Inner::Small(v) => v,
            _ => 0,
        };
        assert!(vb == 0x1234);
        assert!(vs == 0x34);

        // Mixed-width variants: Big(0xABCD) must not have low 8 bits zeroed by inactive Small
        sel = 2; a = 0x12; b = 0xABCD;
        await 1ns;
        let vbig: unsigned<16> = match bus_inner {
            Inner::Big(v) => v,
            _ => 0,
        };
        assert!(vbig == 0xABCD);
        print!("ok845");
    }
}
"#,
    );
    assert!(out.contains("ok845"), "{out}");
}
