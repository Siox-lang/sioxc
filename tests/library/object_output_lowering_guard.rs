//! Plain object output (`sioxc file.siox`, no `--test`) runs the same guard
//! as a test build: process code the backend has no native lowering for is a
//! located compile error, not a runtime "lowering is incomplete" failure.
#![cfg(feature = "llvm")]

use siox::diag::{SourceMap, Span};
use siox::ir::{
    Design, ProcessActivation, ProcessBlock, ProcessBlockId, ProcessCfg, ProcessId, ProcessIr,
    ProcessNumber, ProcessRegion, ProcessTerminator, ProcessValue, ProcessValueId,
    ProcessValueKind,
};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("siox_gobj_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// No source form reaches an unlowerable block today, so the design is hand
/// built: block 0 returns a value from a process, which has no lowering.
#[test]
fn unlowerable_process_is_a_located_object_error() {
    let mut sources = SourceMap::new();
    let file = sources.add("design.siox", "module design;\nentity Top {}\n");
    let span = Span::new(file, 15..21);
    let design = |entry: u32| {
        let mut design = Design::default();
        design.process_ir = ProcessIr {
            processes: vec![ProcessCfg {
                id: ProcessId(0),
                root: siox::elab::InstanceId(0),
                owner: siox::elab::InstanceId(0),
                label: None,
                span,
                activation: ProcessActivation::TimeZero,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(entry),
                inline_calls: Vec::new(),
                locals: Vec::new(),
                blocks: vec![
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
                        terminator: ProcessTerminator::Stop { span },
                    },
                ],
            }],
            values: vec![ProcessValue {
                span,
                ty: Some(siox::types::Ty::Integer),
                bit_width: Some(64),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
            }],
            ..ProcessIr::default()
        };
        design
    };
    let object = scratch("located").join("design.o");
    let error = siox::llvm::emit_object_checked(&design(0), &sources, &object).unwrap_err();
    assert!(
        error.contains("no native lowering")
            && error.contains("process 0 block 0")
            && error.contains("design.siox:2:1"),
        "{error}"
    );
    assert!(!object.exists(), "rejected design emitted an object");
    // The block is unreachable from the other entry: the object emits.
    siox::llvm::emit_object_checked(&design(1), &sources, &object).unwrap();
    assert!(object.exists());
}

/// A normal design still compiles to a plain object through the CLI.
#[test]
fn normal_design_emits_a_plain_object() {
    let dir = scratch("normal");
    let file = dir.join("register.siox");
    std::fs::write(
        &file,
        r#"module register;
use std::bits::unsigned;
entity Register {
    clk: Bit in, reset: Bit in, d: unsigned<8> in, q: unsigned<8> out
}
impl Register {
    let state: unsigned<8> = 0;
    capture: process {
        if clk.rising() {
            if reset { state = 0; } else { state = d; }
        }
    }
    q = state;
}
"#,
    )
    .unwrap();
    let object = dir.join("register.o");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(["--std", concat!(env!("CARGO_MANIFEST_DIR"), "/std")])
        .arg(&file)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(std::fs::metadata(&object).unwrap().len() > 0);
}
