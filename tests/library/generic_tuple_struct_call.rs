//! Tuple-struct call syntax on a generic newtype over an array,
//! `Pair([2, 3])` of `struct Pair<T>([T; 2])`, in a testbench. It built, and
//! the test then failed with "direct Process IR lowering is incomplete": the
//! array was raw-resized into the record, which has no lowering. It is now
//! the record built from its one field, as `Pair { [2, 3] }` is. A process
//! block the backend cannot lower is a compile error, never a runtime one.
#![cfg(feature = "llvm")]

use std::process::{Command, Output};

/// Build `source` as a test executable; run it when the build succeeds.
fn build(name: &str, source: &str) -> (Output, Option<Output>) {
    let dir = std::env::temp_dir().join(format!("siox_tsc_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.siox"));
    std::fs::write(&file, source).unwrap();
    let binary = dir.join(format!("{name}.bin"));
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args([
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--test",
        ])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    let run = build
        .status
        .success()
        .then(|| Command::new(&binary).output().unwrap());
    (build, run)
}

/// The test binary's stdout, after asserting the build and every test pass.
fn run(name: &str, source: &str) -> String {
    let (build, run) = build(name, source);
    let run = run.unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&build.stderr)));
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(
        run.status.success(),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    stdout
}

#[test]
fn entity_level_let_of_a_generic_tuple_struct_call() {
    let out = run(
        "entity_let",
        r#"module entity_let;
use std::bits::unsigned;
pub struct Pair<T>([T; 2]);
#[test]
entity Tb {}
impl Tb {
    let a: Pair<unsigned<8>> = Pair([2, 3]);
    let w: Pair<integer> = Pair([-4, 70000]);
    process {
        await 1ns;
        print!("a={} {} w={} {}", a.0[0], a.0[1], w.0[0], w.0[1]);
        assert!(a.0[0] == 2 and a.0[1] == 3);
        a = Pair([11, 12]);
        await 1ns;
        print!("a={} {}", a.0[0], a.0[1]);
    }
}
"#,
    );
    assert!(out.contains("a=2 3 w=-4 70000"), "{out}");
    assert!(out.contains("a=11 12"), "{out}");
}

#[test]
fn process_local_let_of_a_generic_tuple_struct_call() {
    let out = run(
        "local_let",
        r#"module local_let;
use std::bits::unsigned;
pub struct Pair<T>([T; 2]);
#[test]
entity Tb {}
impl Tb {
    process {
        let a: Pair<unsigned<8>> = Pair([2, 3]);
        let arr: [unsigned<8>; 2] = [7, 9];
        let b: Pair<unsigned<8>> = Pair(arr);
        let c: Pair<unsigned<8>> = Pair { [4, 5] };
        await 1ns;
        print!("a={} {} b={} {} c={} {}", a.0[0], a.0[1], b.0[0], b.0[1], c.0[0], c.0[1]);
    }
}
"#,
    );
    assert!(out.contains("a=2 3 b=7 9 c=4 5"), "{out}");
}

#[test]
fn hardware_tuple_struct_call_drives_ports_the_testbench_reads() {
    let out = run(
        "hardware",
        r#"module hardware;
use std::bits::unsigned;
pub struct Pair<T>([T; 2]);
entity Src { y: unsigned<8> out, z: unsigned<8> out }
impl Src {
    let a: Pair<unsigned<8>> = Pair([2, 3]);
    y = a.0[0];
    z = a.0[1];
}
#[test]
entity Tb {}
impl Tb {
    let dut: Src = {};
    await 1ns;
    print!("y={} z={}", dut.y, dut.z);
}
"#,
    );
    assert!(out.contains("y=2 z=3"), "{out}");
}

/// A `#[vector]` family over non-enum elements and the two-field form are
/// not in the language: a vector family is packed, its elements single-bit
/// enums, and named tuple structs beyond one field are not part of tuples
/// (language.md 3.7). Both stop at compile time. (Without `#[vector]` the
/// non-generic form is an ordinary struct: tests/library/vector_opt_in.rs.)
#[test]
fn non_generic_and_two_field_forms_are_compile_errors() {
    let (build_output, run) = build(
        "non_generic",
        r#"module non_generic;
use std::bits::unsigned;
#[vector] pub struct P([unsigned<8>; 2]);
#[test]
entity Tb {}
impl Tb { let a: P = P([2, 3]); }
"#,
    );
    let stderr = String::from_utf8_lossy(&build_output.stderr);
    assert!(
        run.is_none() && stderr.contains("packed vector"),
        "{stderr}"
    );

    let (build_output, run) = build(
        "two_field",
        r#"module two_field;
use std::bits::unsigned;
pub struct Two<T>(T, T);
#[test]
entity Tb {}
impl Tb { let a: Two<unsigned<8>> = Two(2, 3); }
"#,
    );
    let stderr = String::from_utf8_lossy(&build_output.stderr);
    assert!(run.is_none() && stderr.contains("newtype"), "{stderr}");
}

/// A reachable process block the backend has no lowering for stops a
/// compilation's build; an unreachable one does not.
#[test]
fn reachable_unlowered_process_block_is_a_compile_error() {
    use siox::diag::{FileId, Span};
    use siox::ir::{
        Design, ProcessActivation, ProcessBlock, ProcessBlockId, ProcessCfg, ProcessId, ProcessIr,
        ProcessNumber, ProcessRegion, ProcessTerminator, ProcessValue, ProcessValueId,
        ProcessValueKind,
    };
    let design = |entry: u32| {
        let mut design = Design::default();
        design.process_ir = ProcessIr {
            processes: vec![ProcessCfg {
                id: ProcessId(0),
                root: siox::elab::InstanceId(0),
                owner: siox::elab::InstanceId(0),
                label: None,
                span: Span::new(FileId(0), 0..0),
                activation: ProcessActivation::TimeZero,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(entry),
                inline_calls: Vec::new(),
                locals: Vec::new(),
                blocks: vec![
                    // A process returns no value: no lowering exists.
                    ProcessBlock {
                        id: ProcessBlockId(0),
                        instructions: Vec::new(),
                        terminator: ProcessTerminator::Return {
                            value: Some(ProcessValueId(0)),
                            span: None,
                        },
                    },
                    ProcessBlock {
                        id: ProcessBlockId(1),
                        instructions: Vec::new(),
                        terminator: ProcessTerminator::Stop {
                            span: Span::new(FileId(0), 0..0),
                        },
                    },
                ],
            }],
            values: vec![ProcessValue {
                span: Span::new(FileId(0), 0..0),
                ty: Some(siox::types::Ty::Integer),
                bit_width: Some(64),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
            }],
            ..ProcessIr::default()
        };
        design
    };
    let dir = std::env::temp_dir().join(format!("siox_tsc_guard_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let object = dir.join("design.o");
    let sources = siox::diag::SourceMap::new();
    let error = siox::llvm::emit_object_with_sources(&design(0), &sources, &object).unwrap_err();
    assert!(
        error.contains("no native lowering") && error.contains("process 0 block 0"),
        "{error}"
    );
    siox::llvm::emit_object_with_sources(&design(1), &sources, &object).unwrap();
    // A hand-built fixture without sources still reaches the runtime's own
    // transactional unsupported status.
    siox::llvm::emit_module_ir(&design(0)).unwrap();
}
