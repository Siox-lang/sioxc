//! Regression tests for issue #841.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn compile_metadata(name: &str, source: &str) -> siox::compiler::Compilation {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(CompileRequest::new(
        SourceInput::memory(format!("/virtual/{name}.siox"), source.to_string()),
        Emit::Metadata,
    ))
}

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fix_841_{}", std::process::id()));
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
fn factory_result_arguments_follow_named_slots_not_written_order() {
    let stdout = run(
        "named_factory_841",
        r#"module named_factory_841;
struct Entry<First, Second> { pub first: First, pub second: Second }

fn entry<U, V>(second: V, first: U) -> Entry<Second = V, First = U> {
    return { .first = first, .second = second };
}

#[test] entity Tb {}
impl Tb {
    process {
        let pair: Entry<integer, String> = entry("tag", 9);
        assert!(pair.first == 9);
        print!("named={}", pair.second);
    }
}
"#,
    );
    assert!(stdout.contains("named=tag"), "{stdout}");
}

#[test]
fn generic_sum_constructors_reject_mismatched_payload_types() {
    let bad_opt = compile_metadata(
        "bad_opt_841",
        r#"module bad_opt_841;
#[test]
entity Tb {}
impl Tb {
    process {
        let o: Option<String> = Some(42);
    }
}
"#,
    );
    assert!(
        !bad_opt.succeeded(),
        "Option<String> = Some(42) must be rejected"
    );

    let bad_res = compile_metadata(
        "bad_res_841",
        r#"module bad_res_841;
struct ErrA { pub code: integer }
struct ErrB { pub code: integer, pub extra: integer }

fn fail_a() -> Result<integer, ErrA> {
    return Err(ErrA { .code = 7 });
}

fn no_into() -> Result<integer, ErrB> {
    let x: integer = fail_a()?;
    return Ok(x + 1);
}

#[test]
entity Tb {}
impl Tb {
    process {
        let r: Result<integer, ErrB> = Err(ErrA { .code = 7 });
        let r2: Result<integer, ErrB> = no_into();
    }
}
"#,
    );
    assert!(
        !bad_res.succeeded(),
        "Result<integer, ErrB> = Err(ErrA) and `?` without Into<ErrB> must be rejected"
    );
}

#[test]
fn result_try_invokes_into_and_call_args_and_type_aliases_work() {
    let out1 = run(
        "try_into_841",
        r#"module try_into_841;

struct ErrA { pub code: integer }
struct ErrB { pub code: integer, pub extra: integer }

impl Assign<ErrA> for ErrB {
    static fn assign(value: ErrA) -> ErrB {
        return ErrB { .code = value.code + 100, .extra = 999 };
    }
}

type ResB<T> = Result<T, ErrB>;

fn fail_a() -> Result<integer, ErrA> {
    return Err(ErrA { .code = 7 });
}

fn convert_err() -> ResB<integer> {
    let x: integer = fail_a()?;
    return Ok(x + 1);
}

#[test]
entity Tb {}
impl Tb {
    process {
        let r: Result<integer, ErrB> = convert_err();
        match r {
            Err(e) => {
                assert!(e.code == 107 and e.extra == 999);
            }
            Ok(_) => {
                assert!(false);
            }
        }
        print!("ok1");
    }
}
"#,
    );
    assert!(out1.contains("ok1"), "{out1}");

    let out3 = run(
        "sum_arg_u8_841",
        r#"module sum_arg_u8_841;

use std::bits::unsigned;

fn diff_t_opt(o: Option<unsigned<8>>) -> Option<integer> {
    let v: unsigned<8> = o?;
    return Some(integer(v) + 1);
}

#[test]
entity Tb {}
impl Tb {
    process {
        let d: Option<integer> = diff_t_opt(Some(10));
        assert!(d.unwrap() == 11);
        print!("ok3");
    }
}
"#,
    );
    assert!(out3.contains("ok3"), "{out3}");

    let out4 = run(
        "sum_arg_str_841",
        r#"module sum_arg_str_841;

fn opt_str(o: Option<String>) -> Option<integer> {
    let s: String = o?;
    return Some(s::length);
}

#[test]
entity Tb {}
impl Tb {
    process {
        let s: Option<integer> = opt_str(Some("hello"));
        assert!(s.unwrap() == 5);
        print!("ok4");
    }
}
"#,
    );
    assert!(out4.contains("ok4"), "{out4}");

    let out2 = run(
        "try_alias_841",
        r#"module try_alias_841;

type IntOpt = Option<integer>;

fn alias_try(o: IntOpt) -> IntOpt {
    let v: integer = o?;
    return Some(v + 1);
}

#[test]
entity Tb {}
impl Tb {
    process {
        let a1: IntOpt = alias_try(Some(41));
        assert!(a1.unwrap() == 42);
        let a2: IntOpt = alias_try(None);
        assert!(a2.is_none());
        print!("ok2");
    }
}
"#,
    );
    assert!(out2.contains("ok2"), "{out2}");
}
