//! Ahead-of-time object emission (stage B5).
//!
//! Emits the design module as a native object file via `TargetMachine`. The
//! object exports the fixed `sx_*` runtime ABI, so the design-independent
//! scheduler, command-line entry point, and waveform runtime can link it into
//! a standalone native simulator.

use std::path::{Path, PathBuf};

use inkwell::context::Context;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine,
};
use inkwell::OptimizationLevel;

use siox::diag::SourceMap;
use siox::ir::Design;

use super::split;
pub use super::split::default_codegen_units;

/// The `(cpu, features)` the target machine is built for. With the `simd`
/// feature it is the host's own CPU and native feature set — so the backend may
/// use the widest vector registers the machine has (AVX / AVX-512 → 256 / 512-
/// bit). Without it, a portable baseline (`generic` x86-64, SSE2 128-bit), so
/// objects run anywhere.
fn target_cpu_features() -> (String, String) {
    if cfg!(feature = "simd") {
        (
            TargetMachine::get_host_cpu_name()
                .to_str()
                .unwrap_or("generic")
                .to_string(),
            TargetMachine::get_host_cpu_features()
                .to_str()
                .unwrap_or("")
                .to_string(),
        )
    } else if TargetMachine::get_default_triple()
        .as_str()
        .to_str()
        .is_ok_and(|triple| triple.starts_with("x86_64"))
    {
        // The x86-64-v2 level (SSE4.2, POPCNT: every x86-64 CPU since about
        // 2009) rather than baseline SSE2. Selecting the wide-integer IR of
        // a large design for baseline x86-64 took 3.7x as long
        // (`hardware_aggregate_writes_test`: 13.6 s against 3.7 s).
        ("x86-64-v2".to_string(), String::new())
    } else {
        ("generic".to_string(), String::new())
    }
}

/// A `TargetMachine` for codegen, tuned per the `simd` feature (see
/// [`target_cpu_features`]).
pub fn host_target_machine() -> Result<TargetMachine, String> {
    target_machine(OptimizationLevel::Default)
}

fn target_machine(level: OptimizationLevel) -> Result<TargetMachine, String> {
    // Codegen worker threads each build their own machine; target
    // registration runs once, before any of them.
    static INIT: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    INIT.get_or_init(|| {
        Target::initialize_native(&InitializationConfig::default())
            .map_err(|e| format!("target init failed: {e}"))
    })
    .clone()?;
    let triple = TargetMachine::get_default_triple();
    let target = Target::from_triple(&triple).map_err(|e| e.to_string())?;
    let (cpu, features) = target_cpu_features();
    target
        .create_target_machine(
            &triple,
            &cpu,
            &features,
            level,
            RelocMode::PIC,
            CodeModel::Default,
        )
        .ok_or_else(|| "failed to create target machine".to_string())
}

/// Emit `design` as a native object file at `path` (`.o`). The object exports
/// `sx_reset`/`sx_set`/`sx_read`/`sx_settle`.
pub fn emit_object(design: &Design, path: &Path) -> Result<(), String> {
    emit_object_module(design, None, None, path, false, false)
}

/// [`emit_object`] for a compiled source: process code with no native
/// lowering is an error at its location in `sources`. The object is the one
/// [`emit_object`] writes; no source text reaches it.
pub fn emit_object_checked(
    design: &Design,
    sources: &SourceMap,
    path: &Path,
) -> Result<(), String> {
    emit_object_module(design, Some(sources), None, path, false, false)
}

/// Emit an object with the source locations needed by its fixed runtime.
pub fn emit_object_with_sources(
    design: &Design,
    sources: &SourceMap,
    path: &Path,
) -> Result<(), String> {
    emit_object_module(design, Some(sources), Some(sources), path, false, false)
}

/// Emit source DWARF directly from Process IR, without LLVM optimization.
pub fn emit_object_with_debug(
    design: &Design,
    sources: &SourceMap,
    path: &Path,
) -> Result<(), String> {
    emit_object_module(design, Some(sources), Some(sources), path, true, false)
}

/// The optimized machine code an object of `design` would hold, as
/// assembly text: what a process costs once LLVM is done with it.
pub fn emit_assembly(design: &Design) -> Result<String, String> {
    let tm = target_machine(OptimizationLevel::Default)?;
    let ctx = Context::create();
    let module = super::emit::build_module(&ctx, design)?;
    super::emit::optimize_module(&module, &tm)?;
    let buffer = tm
        .write_to_memory_buffer(&module, FileType::Assembly)
        .map_err(|e| format!("assembly emission failed: {e}"))?;
    Ok(String::from_utf8_lossy(buffer.as_slice()).into_owned())
}

/// Emit a `--test` executable's design as one or more objects in `directory`,
/// for a native link that takes them all: the module without the object ABI
/// that only C harnesses call (see `build_module_guarded`). Without `debug`,
/// the module is optimized and compiled as up to `units` partitions in
/// parallel, one object each (rustc's `-C codegen-units`; see `split`); a
/// module not worth dividing stays whole. With `debug`, one unoptimized
/// object carries the source DWARF.
pub fn emit_link_objects(
    design: &Design,
    sources: &SourceMap,
    directory: &Path,
    debug: bool,
    units: usize,
) -> Result<Vec<PathBuf>, String> {
    let single = directory.join("design.o");
    if debug {
        emit_object_module(design, Some(sources), Some(sources), &single, true, true)?;
        return Ok(vec![single]);
    }
    let tm = target_machine(OptimizationLevel::Default)?;
    // The plan carries the module as bitcode; its context, with every
    // constant in it, goes before the partitions start.
    let plan = {
        let ctx = Context::create();
        let module = super::emit::build_module_guarded(
            &ctx,
            design,
            Some(sources),
            Some(sources),
            false,
            true,
        )?;
        super::emit::read_known_signals(&ctx, &module);
        match split::plan(&module, &tm, units)? {
            Some(plan) => plan,
            None => {
                super::emit::optimize_module(&module, &tm)?;
                return tm
                    .write_to_file(&module, FileType::Object, &single)
                    .map(|()| vec![single])
                    .map_err(|e| format!("object emission failed: {e}"));
            }
        }
    };
    split::run(&plan, directory, &|| {
        target_machine(OptimizationLevel::Default)
    })
}

fn emit_object_module(
    design: &Design,
    guard: Option<&SourceMap>,
    sources: Option<&SourceMap>,
    path: &Path,
    debug: bool,
    test_executable: bool,
) -> Result<(), String> {
    let tm = target_machine(if debug {
        OptimizationLevel::None
    } else {
        OptimizationLevel::Default
    })?;
    let ctx = Context::create();
    let module =
        super::emit::build_module_guarded(&ctx, design, guard, sources, debug, test_executable)?;
    if debug {
        module.set_triple(&tm.get_triple());
        module.set_data_layout(&tm.get_target_data().get_data_layout());
    } else {
        super::emit::optimize_module(&module, &tm)?;
    }
    tm.write_to_file(&module, FileType::Object, path)
        .map_err(|e| format!("object emission failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use siox::diag::{FileId, Span};
    use siox::elab::InstanceId;
    use siox::ir::{
        LayoutDirection, LayoutField, LayoutKind, LookupTable, LookupTableId, ProcessActivation,
        ProcessAggregateField, ProcessAssignment, ProcessBinaryOp, ProcessBlock, ProcessBlockId,
        ProcessCfg, ProcessId, ProcessInstruction, ProcessIr, ProcessLocal, ProcessLocalId,
        ProcessNumber, ProcessRegion, ProcessSensitivity, ProcessSignalState, ProcessStorage,
        ProcessStorageBinding, ProcessStorageId, ProcessSuspendOp, ProcessTerminator, ProcessTest,
        ProcessValue, ProcessValueId, ProcessValueKind, ScalarDomain, Signal, SignalId,
        SourceLayout,
    };
    use siox::resolve::DefId;
    use std::process::Command;

    /// A minimal test signal: a plain bit vector of `width` at `path`, with no
    /// range, enum, or initializer.
    fn sig(path: &str, width: u32) -> Signal {
        Signal {
            path: path.into(),
            declaration_span: siox::diag::Span::new(siox::diag::FileId(0), 0..0),
            width,
            real: false,
            integer: false,
            char: false,
            range: None,
            init: vec![0],
            enum_type: None,
        }
    }

    /// `ir` with a process that keeps signal 2 the sum of signals 0 and 1.
    fn with_adder(mut ir: ProcessIr, width: u32) -> ProcessIr {
        let span = siox::diag::Span::new(siox::diag::FileId(0), 0..0);
        let mut value = |kind| {
            ir.values.push(ProcessValue {
                span,
                ty: None,
                bit_width: Some(width),
                kind,
            });
            ProcessValueId(ir.values.len() as u32 - 1)
        };
        let [left, right, target] = [0, 1, 2].map(|signal| {
            value(ProcessValueKind::Signal {
                signals: vec![SignalId(signal)],
                state: ProcessSignalState::Current,
            })
        });
        let sum = value(ProcessValueKind::Binary {
            operation: ProcessBinaryOp::Add,
            left,
            right,
        });
        ir.processes.push(ProcessCfg {
            id: ProcessId(ir.processes.len() as u32),
            root: InstanceId(0),
            owner: InstanceId(0),
            label: Some("adder".into()),
            span,
            activation: ProcessActivation::Reactive {
                sensitivity: [0, 1]
                    .map(|signal| ProcessSensitivity::Signal(SignalId(signal)))
                    .to_vec(),
            },
            region: ProcessRegion::Procedural,
            entry: ProcessBlockId(0),
            inline_calls: Vec::new(),
            locals: vec![],
            blocks: vec![ProcessBlock {
                id: ProcessBlockId(0),
                instructions: vec![ProcessInstruction::Assign {
                    semantics: ProcessAssignment::StagedSignal,
                    driver_context: None,
                    target,
                    value: sum,
                    span,
                }],
                terminator: ProcessTerminator::Return {
                    value: None,
                    span: None,
                },
            }],
        });
        ir
    }

    /// Emit an adder to a native object, link a C `main` that drives it, and
    /// run — proving AOT object emission + linking + native execution.
    #[test]
    fn object_links_and_runs() {
        // clang is required to link/run; skip cleanly if it is absent.
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!("skipping object_links_and_runs: clang not found");
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let process_ir = ProcessIr {
            processes: vec![ProcessCfg {
                id: ProcessId(0),
                root: InstanceId(0),
                owner: InstanceId(0),
                label: Some("a-gt-127".into()),
                span,
                activation: ProcessActivation::TimeZero,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(0),
                inline_calls: Vec::new(),
                locals: vec![],
                blocks: vec![
                    ProcessBlock {
                        id: ProcessBlockId(0),
                        instructions: vec![],
                        terminator: ProcessTerminator::Branch {
                            condition: ProcessValueId(14),
                            then_block: ProcessBlockId(1),
                            else_block: ProcessBlockId(2),
                        },
                    },
                    ProcessBlock {
                        id: ProcessBlockId(1),
                        instructions: vec![],
                        terminator: ProcessTerminator::Stop { span },
                    },
                    ProcessBlock {
                        id: ProcessBlockId(2),
                        instructions: vec![],
                        terminator: ProcessTerminator::Finish { span },
                    },
                ],
            }],
            values: vec![
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(8),
                    kind: ProcessValueKind::Signal {
                        signals: vec![SignalId(0)],
                        state: ProcessSignalState::Current,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(8),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![127])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(8),
                    kind: ProcessValueKind::ForeignCall {
                        name: "sx_test_threshold".into(),
                        arguments: vec![ProcessValueId(1)],
                        float_arguments: vec![false],
                        integer_arguments: vec![false],
                        float_result: false,
                        integer_result: false,
                        void_result: false,
                        c_arguments: Vec::new(),
                        c_result: None,
                        pointer_arguments: Vec::new(),
                        aggregate_result: false,
                        runtime: false,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::Gt,
                        left: ProcessValueId(0),
                        right: ProcessValueId(2),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(4),
                    kind: ProcessValueKind::TableLookup {
                        table: LookupTableId(0),
                        index: ProcessValueId(4),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(4),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![9])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::Eq,
                        left: ProcessValueId(5),
                        right: ProcessValueId(6),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Select {
                        condition: ProcessValueId(7),
                        then_value: ProcessValueId(3),
                        else_value: ProcessValueId(8),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(2),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![3])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::SignedGt,
                        left: ProcessValueId(10),
                        right: ProcessValueId(8),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(3),
                    kind: ProcessValueKind::Concat(vec![
                        ProcessValueId(9),
                        ProcessValueId(7),
                        ProcessValueId(11),
                    ]),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(3),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![7])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::Eq,
                        left: ProcessValueId(12),
                        right: ProcessValueId(13),
                    },
                },
            ],
            ..ProcessIr::default()
        };
        let design = Design {
            signals: vec![sig("E.a", 8), sig("E.b", 8), sig("E.y", 8)],
            process_ir: with_adder(process_ir, 8),
            lookup_tables: vec![LookupTable {
                element_width: 4,
                values: vec![7, 9],
            }],
            ..Design::default()
        };

        let dir = std::env::temp_dir().join(format!("siox_aot_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("design.o");
        let main_c = dir.join("main.c");
        let bin = dir.join("sim");

        emit_object(&design, &obj).unwrap();
        assert!(
            obj.exists() && std::fs::metadata(&obj).unwrap().len() > 0,
            "empty object"
        );

        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern void sx_set(unsigned, unsigned long long);
extern unsigned long long sx_read(unsigned);
extern void sx_settle(void);
typedef unsigned char (*sx_process_entry)(unsigned resume_block, const unsigned *signals);
extern sx_process_entry const sx_process_entries[];
extern const unsigned *const sx_process_contexts[];
extern const unsigned sx_process_initial_blocks[];
unsigned long long sx_test_threshold(unsigned long long value) { return value; }
signed main(void) {
    sx_reset();
    sx_set(0, 30); sx_set(1, 12); sx_settle();
    if (sx_read(2) != 42) return 1;
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 3) return 3;
    sx_set(0, 200); sx_set(1, 100); sx_settle();   /* wraps at 8 bits */
    if (sx_read(2) != (300 % 256)) return 2;
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 2) return 4;
    return 0;
}
"#,
        )
        .unwrap();

        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                obj.to_str().unwrap(),
                "-o",
                bin.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );

        let run = Command::new(&bin).status().unwrap();
        assert!(run.success(), "native sim returned {:?}", run.code());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// Direct process assignments remain invisible until the scheduler's
    /// commit boundary, override in source order, and update old/event state
    /// over every ABI word. An unsupported block must publish no partial write.
    fn process_staged_writes_link_and_commit_atomically() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!("skipping process_staged_writes_link_and_commit_atomically: clang not found");
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let return_none = || ProcessTerminator::Return {
            value: None,
            span: None,
        };
        let assignment = |value| ProcessInstruction::Assign {
            semantics: ProcessAssignment::StagedSignal,
            driver_context: Some(7),
            target: ProcessValueId(0),
            value: ProcessValueId(value),
            span,
        };
        let process_ir = ProcessIr {
            processes: vec![
                ProcessCfg {
                    id: ProcessId(0),
                    root: InstanceId(0),
                    owner: InstanceId(0),
                    label: Some("wide-writer".into()),
                    span,
                    activation: ProcessActivation::TimeZero,
                    region: ProcessRegion::Procedural,
                    entry: ProcessBlockId(0),
                    inline_calls: Vec::new(),
                    locals: vec![],
                    blocks: vec![ProcessBlock {
                        id: ProcessBlockId(0),
                        instructions: vec![assignment(1), assignment(2)],
                        terminator: return_none(),
                    }],
                },
                ProcessCfg {
                    id: ProcessId(1),
                    root: InstanceId(0),
                    owner: InstanceId(0),
                    label: Some("edge-observer".into()),
                    span,
                    activation: ProcessActivation::TimeZero,
                    region: ProcessRegion::Procedural,
                    entry: ProcessBlockId(0),
                    inline_calls: Vec::new(),
                    locals: vec![],
                    blocks: vec![
                        ProcessBlock {
                            id: ProcessBlockId(0),
                            instructions: vec![],
                            terminator: ProcessTerminator::Branch {
                                condition: ProcessValueId(10),
                                then_block: ProcessBlockId(1),
                                else_block: ProcessBlockId(2),
                            },
                        },
                        ProcessBlock {
                            id: ProcessBlockId(1),
                            instructions: vec![],
                            terminator: ProcessTerminator::Stop { span },
                        },
                        ProcessBlock {
                            id: ProcessBlockId(2),
                            instructions: vec![],
                            terminator: ProcessTerminator::Finish { span },
                        },
                    ],
                },
                ProcessCfg {
                    id: ProcessId(2),
                    root: InstanceId(0),
                    owner: InstanceId(0),
                    label: Some("unsupported-is-transactional".into()),
                    span,
                    activation: ProcessActivation::TimeZero,
                    region: ProcessRegion::Procedural,
                    entry: ProcessBlockId(0),
                    inline_calls: Vec::new(),
                    locals: vec![],
                    blocks: vec![
                        ProcessBlock {
                            id: ProcessBlockId(0),
                            instructions: vec![assignment(2)],
                            terminator: ProcessTerminator::Suspend {
                                operation: ProcessSuspendOp::AwaitTime,
                                arguments: vec![],
                                resume: ProcessBlockId(1),
                                span,
                            },
                        },
                        ProcessBlock {
                            id: ProcessBlockId(1),
                            instructions: vec![],
                            terminator: return_none(),
                        },
                    ],
                },
            ],
            values: vec![
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(65),
                    kind: ProcessValueKind::Signal {
                        signals: vec![SignalId(0)],
                        state: ProcessSignalState::Current,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(65),
                    kind: ProcessValueKind::BitString {
                        width: 65,
                        words: vec![5, 0],
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(65),
                    kind: ProcessValueKind::BitString {
                        width: 65,
                        words: vec![0x0123_4567_89ab_cdef, 1],
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(65),
                    kind: ProcessValueKind::Signal {
                        signals: vec![SignalId(0)],
                        state: ProcessSignalState::Old,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(65),
                    kind: ProcessValueKind::Signal {
                        signals: vec![SignalId(0)],
                        state: ProcessSignalState::Current,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Signal {
                        signals: vec![SignalId(0)],
                        state: ProcessSignalState::Event,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(65),
                    kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::Eq,
                        left: ProcessValueId(3),
                        right: ProcessValueId(6),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::BitSlice {
                        base: ProcessValueId(4),
                        high: 64,
                        low: 64,
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::And,
                        left: ProcessValueId(5),
                        right: ProcessValueId(7),
                    },
                },
                ProcessValue {
                    span,
                    ty: None,
                    bit_width: Some(1),
                    kind: ProcessValueKind::Binary {
                        operation: ProcessBinaryOp::And,
                        left: ProcessValueId(8),
                        right: ProcessValueId(9),
                    },
                },
            ],
            ..ProcessIr::default()
        };
        let design = Design {
            signals: vec![sig("Wide.value", 65)],
            process_ir,
            ..Design::default()
        };

        let dir = std::env::temp_dir().join(format!("siox_process_stage_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let object = dir.join("design.o");
        let main_c = dir.join("main.c");
        let binary = dir.join("sim");
        emit_object(&design, &object).unwrap();
        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern unsigned long long sx_read_word(unsigned, unsigned);
extern unsigned char sx_process_commit(void);
extern unsigned sx_process_change_count;
extern unsigned sx_process_changes[];
static int changed(unsigned source) {
    for (unsigned i = 0; i < sx_process_change_count; i++)
        if (sx_process_changes[i] == source) return 1;
    return 0;
}
typedef unsigned char (*sx_process_entry)(unsigned resume_block, const unsigned *signals);
extern sx_process_entry const sx_process_entries[];
extern const unsigned *const sx_process_contexts[];
extern const unsigned sx_process_initial_blocks[];
signed main(void) {
    sx_reset();
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 0) return 1;
    if (sx_read_word(0, 0) != 0 || sx_read_word(0, 1) != 0) return 2;
    if (sx_process_commit() != 1 || !changed(0) || changed(99)) return 3;
    if (sx_read_word(0, 0) != 0x0123456789abcdefULL || sx_read_word(0, 1) != 1) return 4;
    if (sx_process_entries[1](sx_process_initial_blocks[1], sx_process_contexts[1]) != 2) return 5;
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 0) return 6;
    if (sx_process_commit() != 0 || changed(0)) return 7;
    if (sx_process_entries[1](sx_process_initial_blocks[1], sx_process_contexts[1]) != 3) return 8;
    if (sx_process_entries[2](sx_process_initial_blocks[2], sx_process_contexts[2]) != 255) return 9;
    if (sx_process_commit() != 0) return 10;
    return 0;
}
"#,
        )
        .unwrap();
        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                object.to_str().unwrap(),
                "-o",
                binary.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&binary).status().unwrap();
        assert!(
            run.success(),
            "native staged process returned {:?}",
            run.code()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// Scalar process locals update immediately and persistent storage
    /// survives entry calls. A storage bound to the DUT is a signal, as in
    /// VHDL: what a process writes to it reaches the DUT, and the process's
    /// own reads, only at commit.
    fn process_locals_are_immediate_and_bound_storage_is_seen_at_commit() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!(
                "skipping process_locals_are_immediate_and_bound_storage_is_seen_at_commit: clang not found"
            );
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let packed = || SourceLayout {
            span,
            kind: LayoutKind::Packed {
                width: 8,
                field: 1,
                family: "unsigned".into(),
                owner: None,
                signed: false,
                range: None,
                element_enum: None,
                element: None,
                element_owner: None,
            },
        };
        let values = vec![
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![3])),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Local {
                    process: ProcessId(0),
                    local: ProcessLocalId(0),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Storage(ProcessStorageId(0)),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![5])),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::Add,
                    left: ProcessValueId(1),
                    right: ProcessValueId(4),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(3),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![6])),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::Eq,
                    left: ProcessValueId(2),
                    right: ProcessValueId(6),
                },
            },
            // An `input::event` reader: only a storage something observes
            // keeps the snapshot its changed flag is computed from.
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::StorageState {
                    storage: ProcessStorageId(0),
                    state: ProcessSignalState::Event,
                },
            },
        ];
        let process_ir = ProcessIr {
            tracked: Default::default(),
            functions: Vec::new(),
            calls: Vec::new(),
            storages: vec![ProcessStorage {
                id: ProcessStorageId(0),
                owner: InstanceId(0),
                name: "input".into(),
                source: None,
                span,
                ty: None,
                layout: Some(packed()),
                initializer: Some(ProcessValueId(0)),
                bindings: vec![ProcessStorageBinding {
                    projection: String::new(),
                    signal: SignalId(0),
                    direction: LayoutDirection::In,
                }],
            }],
            processes: vec![ProcessCfg {
                id: ProcessId(0),
                root: InstanceId(0),
                owner: InstanceId(0),
                label: Some("immediate-state".into()),
                span,
                activation: ProcessActivation::TimeZero,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(0),
                inline_calls: Vec::new(),
                locals: vec![ProcessLocal {
                    id: ProcessLocalId(0),
                    name: "temporary".into(),
                    source: None,
                    span,
                    scope: None,
                    ty: None,
                    layout: Some(packed()),
                    known: false,
                    range: None,
                }],
                blocks: vec![
                    ProcessBlock {
                        id: ProcessBlockId(0),
                        instructions: vec![
                            ProcessInstruction::Declare {
                                local: ProcessLocalId(0),
                                initializer: Some(ProcessValueId(3)),
                                span,
                            },
                            ProcessInstruction::Assign {
                                semantics: ProcessAssignment::ImmediateLocal,
                                driver_context: None,
                                target: ProcessValueId(1),
                                value: ProcessValueId(5),
                                span,
                            },
                            // A statement of its own: a write at the span
                            // of the storage is its declaration, whose
                            // value is seen at once.
                            ProcessInstruction::Assign {
                                semantics: ProcessAssignment::ImmediateStorage,
                                driver_context: None,
                                target: ProcessValueId(2),
                                value: ProcessValueId(1),
                                span: Span::new(FileId(0), 1..2),
                            },
                        ],
                        terminator: ProcessTerminator::Branch {
                            condition: ProcessValueId(7),
                            then_block: ProcessBlockId(1),
                            else_block: ProcessBlockId(2),
                        },
                    },
                    ProcessBlock {
                        id: ProcessBlockId(1),
                        instructions: vec![],
                        terminator: ProcessTerminator::Stop { span },
                    },
                    ProcessBlock {
                        id: ProcessBlockId(2),
                        instructions: vec![],
                        terminator: ProcessTerminator::Finish { span },
                    },
                ],
            }],
            values,
            value_layouts: vec![],
            tests: vec![],
        };
        let design = Design {
            signals: vec![sig("D.input", 8)],
            process_ir,
            ..Design::default()
        };

        let dir = std::env::temp_dir().join(format!("siox_process_state_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let object = dir.join("design.o");
        let main_c = dir.join("main.c");
        let binary = dir.join("sim");
        emit_object(&design, &object).unwrap();
        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern unsigned long long sx_read(unsigned);
extern unsigned char sx_process_commit(void);
extern unsigned sx_process_change_count;
extern unsigned sx_process_changes[];
static int changed(unsigned source) {
    for (unsigned i = 0; i < sx_process_change_count; i++)
        if (sx_process_changes[i] == source) return 1;
    return 0;
}
typedef unsigned char (*sx_process_entry)(unsigned resume_block, const unsigned *signals);
extern sx_process_entry const sx_process_entries[];
extern const unsigned *const sx_process_contexts[];
extern const unsigned sx_process_initial_blocks[];
signed main(void) {
    sx_reset();
    if (sx_read(0) != 0) return 1;
    if (sx_process_commit() != 1 || sx_read(0) != 3) return 2;
    if (!changed(0) || changed(1)) return 3;

    /* The process writes 6, the local's value, and still reads 3: it finishes. */
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 3) return 4;
    if (sx_read(0) != 3) return 5;
    if (sx_process_commit() != 1 || sx_read(0) != 6) return 6;
    if (!changed(0) || !changed(1)) return 7;
    /* After the commit it reads the 6 it wrote, and stops. */
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 2) return 11;
    if (sx_process_commit() != 0) return 8;
    if (changed(0) || changed(1)) return 9;

    sx_reset();
    if (sx_process_commit() != 1 || sx_read(0) != 3) return 10;
    return 0;
}
"#,
        )
        .unwrap();
        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                object.to_str().unwrap(),
                "-o",
                binary.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&binary).status().unwrap();
        assert!(
            run.success(),
            "native process state returned {:?}",
            run.code()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// Recursive testbench storage is packed only inside the design object:
    /// constructors initialize and replace it field-by-field, input bindings
    /// stage the corresponding flattened leaves, and a following field read
    /// observes an immediate whole-aggregate assignment.
    fn process_aggregate_storage_executes_through_flattened_bindings() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!(
                "skipping process_aggregate_storage_executes_through_flattened_bindings: clang not found"
            );
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let byte = || SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 8,
                domain: ScalarDomain::Bits,
                nominal: None,
                owner: None,
                value_range: None,
            },
        };
        let pair = SourceLayout {
            span,
            kind: LayoutKind::Struct {
                name: "Pair".into(),
                view: None,
                owner: None,
                overlay: false,
                fields: vec![
                    LayoutField {
                        name: "a".into(),
                        direction: None,
                        layout: byte(),
                    },
                    LayoutField {
                        name: "b".into(),
                        direction: None,
                        layout: byte(),
                    },
                ],
            },
        };
        let output = SourceLayout {
            span,
            kind: LayoutKind::Struct {
                name: "Envelope".into(),
                view: None,
                owner: None,
                overlay: false,
                fields: vec![
                    LayoutField {
                        name: "pad".into(),
                        direction: None,
                        layout: byte(),
                    },
                    LayoutField {
                        name: "payload".into(),
                        direction: None,
                        layout: pair.clone(),
                    },
                ],
            },
        };
        let pair_ty = siox::types::Ty::named(siox::resolve::DefId(41));
        let number = |value| ProcessValue {
            span,
            ty: None,
            bit_width: Some(8),
            kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![value])),
        };
        let construct = |left, right| ProcessValue {
            span,
            ty: Some(pair_ty.clone()),
            bit_width: Some(16),
            kind: ProcessValueKind::Construct {
                ty: Some(pair_ty.clone()),
                fields: vec![
                    ProcessAggregateField {
                        name: Some("a".into()),
                        value: Some(ProcessValueId(left)),
                        span,
                    },
                    ProcessAggregateField {
                        name: Some("b".into()),
                        value: Some(ProcessValueId(right)),
                        span,
                    },
                ],
                spread: None,
            },
        };
        let values = vec![
            number(1),
            number(2),
            construct(0, 1),
            ProcessValue {
                span,
                ty: Some(pair_ty.clone()),
                bit_width: Some(16),
                kind: ProcessValueKind::Storage(ProcessStorageId(0)),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Field {
                    base: ProcessValueId(3),
                    field: "b".into(),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(2)],
                    state: ProcessSignalState::Current,
                },
            },
            number(3),
            number(4),
            construct(6, 7),
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Field {
                    base: ProcessValueId(3),
                    field: "a".into(),
                },
            },
            number(5),
            ProcessValue {
                span,
                ty: Some(pair_ty.clone()),
                bit_width: Some(16),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(3), SignalId(4)],
                    state: ProcessSignalState::Current,
                },
            },
            ProcessValue {
                span,
                ty: Some(pair_ty.clone()),
                bit_width: Some(16),
                kind: ProcessValueKind::Local {
                    process: ProcessId(0),
                    local: ProcessLocalId(0),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Field {
                    base: ProcessValueId(12),
                    field: "a".into(),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Field {
                    base: ProcessValueId(12),
                    field: "b".into(),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(5)],
                    state: ProcessSignalState::Current,
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(6)],
                    state: ProcessSignalState::Current,
                },
            },
        ];
        let process_ir = ProcessIr {
            storages: vec![ProcessStorage {
                id: ProcessStorageId(0),
                owner: InstanceId(0),
                name: "pair".into(),
                source: None,
                span,
                ty: Some(pair_ty.clone()),
                layout: Some(pair.clone()),
                initializer: Some(ProcessValueId(2)),
                bindings: vec![
                    ProcessStorageBinding {
                        projection: ".a".into(),
                        signal: SignalId(0),
                        direction: LayoutDirection::In,
                    },
                    ProcessStorageBinding {
                        projection: ".b".into(),
                        signal: SignalId(1),
                        direction: LayoutDirection::In,
                    },
                ],
            }],
            values,
            processes: vec![ProcessCfg {
                id: ProcessId(0),
                root: InstanceId(0),
                owner: InstanceId(0),
                label: Some("aggregate".into()),
                span,
                activation: ProcessActivation::TimeZero,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(0),
                inline_calls: Vec::new(),
                locals: vec![ProcessLocal {
                    id: ProcessLocalId(0),
                    name: "local_pair".into(),
                    source: None,
                    span,
                    scope: None,
                    ty: Some(pair_ty),
                    layout: Some(pair.clone()),
                    known: false,
                    range: None,
                }],
                blocks: vec![ProcessBlock {
                    id: ProcessBlockId(0),
                    instructions: vec![
                        ProcessInstruction::Declare {
                            local: ProcessLocalId(0),
                            initializer: Some(ProcessValueId(2)),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::ImmediateLocal,
                            driver_context: None,
                            target: ProcessValueId(13),
                            value: ProcessValueId(10),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::ImmediateStorage,
                            driver_context: None,
                            target: ProcessValueId(3),
                            value: ProcessValueId(8),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::ImmediateStorage,
                            driver_context: None,
                            target: ProcessValueId(9),
                            value: ProcessValueId(10),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::StagedSignal,
                            driver_context: None,
                            target: ProcessValueId(5),
                            value: ProcessValueId(4),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::StagedSignal,
                            driver_context: None,
                            target: ProcessValueId(11),
                            value: ProcessValueId(8),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::StagedSignal,
                            driver_context: None,
                            target: ProcessValueId(15),
                            value: ProcessValueId(13),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::StagedSignal,
                            driver_context: None,
                            target: ProcessValueId(16),
                            value: ProcessValueId(14),
                            span,
                        },
                    ],
                    terminator: ProcessTerminator::Return {
                        value: None,
                        span: Some(span),
                    },
                }],
            }],
            ..ProcessIr::default()
        };
        let design = Design {
            signals: vec![
                sig("D.a", 8),
                sig("D.b", 8),
                sig("D.observed", 8),
                sig("D.out.payload.a", 8),
                sig("D.out.payload.b", 8),
                sig("D.local.a", 8),
                sig("D.local.b", 8),
                sig("D.out.pad", 8),
            ],
            source_layouts: std::collections::HashMap::from([("D.out".into(), output)]),
            process_ir,
            ..Design::default()
        };

        let dir =
            std::env::temp_dir().join(format!("siox_process_aggregate_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let object = dir.join("design.o");
        let main_c = dir.join("main.c");
        let binary = dir.join("sim");
        emit_object(&design, &object).unwrap();
        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern unsigned long long sx_read(unsigned);
extern unsigned char sx_process_commit(void);
typedef unsigned char (*sx_process_entry)(unsigned resume_block, const unsigned *signals);
extern sx_process_entry const sx_process_entries[];
extern const unsigned *const sx_process_contexts[];
extern const unsigned sx_process_initial_blocks[];
signed main(void) {
    sx_reset();
    if (sx_process_commit() != 1 || sx_read(0) != 1 || sx_read(1) != 2) return 1;
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 0) return 2;
    if (sx_read(0) != 1 || sx_read(1) != 2 || sx_read(2) != 0 ||
        sx_read(3) != 0 || sx_read(4) != 0 || sx_read(5) != 0 || sx_read(6) != 0) return 3;
    if (sx_process_commit() != 1) return 4;
    if (sx_read(0) != 5 || sx_read(1) != 4 || sx_read(2) != 4 ||
        sx_read(3) != 3 || sx_read(4) != 4) return 5;
    if (sx_read(5) != 5 || sx_read(6) != 2) return 6;
    if (sx_read(7) != 0) return 7;
    return 0;
}
"#,
        )
        .unwrap();
        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                object.to_str().unwrap(),
                "-o",
                binary.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&binary).status().unwrap();
        assert!(
            run.success(),
            "native aggregate probe returned {:?}",
            run.code()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// A mixed concatenation evaluates once, then updates locals and storage
    /// immediately while keeping signal writes staged until commit.
    fn process_per_place_assignment_preserves_each_destination_class() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!(
                "skipping process_per_place_assignment_preserves_each_destination_class: clang not found"
            );
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let byte = || SourceLayout {
            span,
            kind: LayoutKind::Packed {
                width: 8,
                field: 1,
                family: "unsigned".into(),
                owner: None,
                signed: false,
                range: None,
                element_enum: None,
                element: None,
                element_owner: None,
            },
        };
        let number = |width, value| ProcessValue {
            span,
            ty: None,
            bit_width: Some(width),
            kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![value])),
        };
        let values = vec![
            number(8, 0),
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Local {
                    process: ProcessId(0),
                    local: ProcessLocalId(0),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Storage(ProcessStorageId(0)),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(0)],
                    state: ProcessSignalState::Current,
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(24),
                kind: ProcessValueKind::Concat(vec![
                    ProcessValueId(1),
                    ProcessValueId(2),
                    ProcessValueId(3),
                ]),
            },
            number(24, 0x11_22_33),
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(1)],
                    state: ProcessSignalState::Current,
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(8),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(2)],
                    state: ProcessSignalState::Current,
                },
            },
        ];
        let process_ir = ProcessIr {
            storages: vec![ProcessStorage {
                id: ProcessStorageId(0),
                owner: InstanceId(0),
                name: "<static:persistent>".into(),
                source: None,
                span,
                ty: None,
                layout: Some(byte()),
                initializer: Some(ProcessValueId(0)),
                bindings: vec![],
            }],
            values,
            processes: vec![ProcessCfg {
                id: ProcessId(0),
                root: InstanceId(0),
                owner: InstanceId(0),
                label: Some("per-place".into()),
                span,
                activation: ProcessActivation::TimeZero,
                region: ProcessRegion::Procedural,
                entry: ProcessBlockId(0),
                inline_calls: Vec::new(),
                locals: vec![ProcessLocal {
                    id: ProcessLocalId(0),
                    name: "temporary".into(),
                    source: None,
                    span,
                    scope: None,
                    ty: None,
                    layout: Some(byte()),
                    known: false,
                    range: None,
                }],
                blocks: vec![ProcessBlock {
                    id: ProcessBlockId(0),
                    instructions: vec![
                        ProcessInstruction::Declare {
                            local: ProcessLocalId(0),
                            initializer: Some(ProcessValueId(0)),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::PerPlace,
                            driver_context: Some(0),
                            target: ProcessValueId(4),
                            value: ProcessValueId(5),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::StagedSignal,
                            driver_context: Some(0),
                            target: ProcessValueId(6),
                            value: ProcessValueId(1),
                            span,
                        },
                        ProcessInstruction::Assign {
                            semantics: ProcessAssignment::StagedSignal,
                            driver_context: Some(0),
                            target: ProcessValueId(7),
                            value: ProcessValueId(2),
                            span,
                        },
                    ],
                    terminator: ProcessTerminator::Return {
                        value: None,
                        span: Some(span),
                    },
                }],
            }],
            ..ProcessIr::default()
        };
        let design = Design {
            signals: vec![sig("D.staged", 8), sig("D.local", 8), sig("D.storage", 8)],
            process_ir,
            ..Design::default()
        };

        let dir =
            std::env::temp_dir().join(format!("siox_process_per_place_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let object = dir.join("design.o");
        let main_c = dir.join("main.c");
        let binary = dir.join("sim");
        emit_object(&design, &object).unwrap();
        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern unsigned long long sx_read(unsigned);
extern unsigned char sx_process_commit(void);
typedef unsigned char (*sx_process_entry)(unsigned resume_block, const unsigned *signals);
extern sx_process_entry const sx_process_entries[];
extern const unsigned *const sx_process_contexts[];
extern const unsigned sx_process_initial_blocks[];
signed main(void) {
    sx_reset();
    if (sx_process_commit() != 0) return 1;
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 0) return 2;
    if (sx_read(0) != 0 || sx_read(1) != 0 || sx_read(2) != 0) return 3;
    if (sx_process_commit() != 1) return 4;
    if (sx_read(0) != 0x33 || sx_read(1) != 0x11 || sx_read(2) != 0x22) return 5;
    return 0;
}
"#,
        )
        .unwrap();
        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                object.to_str().unwrap(),
                "-o",
                binary.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&binary).status().unwrap();
        assert!(
            run.success(),
            "native per-place probe returned {:?}",
            run.code()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// Process-only diagnostic sites reach the established failure ABI. An
    /// invalid checked access in an untaken select arm must remain inactive,
    /// while an evaluated access records both its index and the ranged write's
    /// pre-truncation value/source site.
    fn process_checked_index_and_range_failures_follow_control_flow() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!(
                "skipping process_checked_index_and_range_failures_follow_control_flow: clang not found"
            );
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let quiet_write = Span::new(FileId(0), 10..11);
        let checked_site = Span::new(FileId(0), 20..21);
        let failing_write = Span::new(FileId(0), 30..31);
        let values = vec![
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(64),
                kind: ProcessValueKind::Signal {
                    signals: vec![SignalId(0)],
                    state: ProcessSignalState::Current,
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(64),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![7])),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
            },
            ProcessValue {
                span: checked_site,
                ty: None,
                bit_width: Some(64),
                kind: ProcessValueKind::CheckedIndex {
                    index: ProcessValueId(1),
                    valid: ProcessValueId(2),
                    left: 0,
                    right: 3,
                    span: checked_site,
                    value: false,
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(64),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(64),
                kind: ProcessValueKind::Select {
                    condition: ProcessValueId(2),
                    then_value: ProcessValueId(3),
                    else_value: ProcessValueId(4),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::Eq,
                    left: ProcessValueId(3),
                    right: ProcessValueId(1),
                },
            },
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(1),
                kind: ProcessValueKind::Binary {
                    operation: ProcessBinaryOp::And,
                    left: ProcessValueId(2),
                    right: ProcessValueId(6),
                },
            },
        ];
        let assignment = |value, span| ProcessInstruction::Assign {
            semantics: ProcessAssignment::StagedSignal,
            driver_context: None,
            target: ProcessValueId(0),
            value: ProcessValueId(value),
            span,
        };
        let process = |id, value, write_span| ProcessCfg {
            id: ProcessId(id),
            root: InstanceId(0),
            owner: InstanceId(0),
            label: Some(format!("failure-{id}")),
            span,
            activation: ProcessActivation::TimeZero,
            region: ProcessRegion::Procedural,
            entry: ProcessBlockId(0),
            inline_calls: Vec::new(),
            locals: vec![],
            blocks: vec![ProcessBlock {
                id: ProcessBlockId(0),
                instructions: vec![assignment(value, write_span)],
                terminator: ProcessTerminator::Return {
                    value: None,
                    span: Some(span),
                },
            }],
        };
        let guarded = ProcessCfg {
            id: ProcessId(2),
            root: InstanceId(0),
            owner: InstanceId(0),
            label: Some("guarded-failure".into()),
            span,
            activation: ProcessActivation::TimeZero,
            region: ProcessRegion::Procedural,
            entry: ProcessBlockId(0),
            inline_calls: Vec::new(),
            locals: vec![],
            blocks: vec![
                ProcessBlock {
                    id: ProcessBlockId(0),
                    instructions: vec![],
                    terminator: ProcessTerminator::Branch {
                        condition: ProcessValueId(7),
                        then_block: ProcessBlockId(1),
                        else_block: ProcessBlockId(2),
                    },
                },
                ProcessBlock {
                    id: ProcessBlockId(1),
                    instructions: vec![],
                    terminator: ProcessTerminator::Return {
                        value: None,
                        span: Some(span),
                    },
                },
                ProcessBlock {
                    id: ProcessBlockId(2),
                    instructions: vec![],
                    terminator: ProcessTerminator::Return {
                        value: None,
                        span: Some(span),
                    },
                },
            ],
        };
        let process_ir = ProcessIr {
            processes: vec![
                process(0, 5, quiet_write),
                process(1, 3, failing_write),
                guarded,
            ],
            values,
            ..ProcessIr::default()
        };
        let mut ranged = sig("D.ranged", 64);
        ranged.integer = true;
        ranged.range = Some((-2, 2));
        let design = Design {
            signals: vec![ranged],
            process_ir,
            ..Design::default()
        };
        assert_eq!(design.index_sites().len(), 1);
        assert_eq!(design.range_sites(), vec![quiet_write, failing_write]);

        let dir = std::env::temp_dir().join(format!("siox_process_fail_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let object = dir.join("design.o");
        let main_c = dir.join("main.c");
        let binary = dir.join("sim");
        emit_object(&design, &object).unwrap();
        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern unsigned long long sx_read(unsigned);
extern unsigned sx_index_error(void);
extern long long sx_index_value(void);
extern unsigned sx_range_error(void);
extern long long sx_range_value(void);
extern unsigned sx_range_site(void);
extern unsigned char sx_process_commit(void);
typedef unsigned char (*sx_process_entry)(unsigned resume_block, const unsigned *signals);
extern sx_process_entry const sx_process_entries[];
extern const unsigned *const sx_process_contexts[];
extern const unsigned sx_process_initial_blocks[];
signed main(void) {
    sx_reset();
    if (sx_process_entries[0](sx_process_initial_blocks[0], sx_process_contexts[0]) != 0) return 1;
    if (sx_index_error() != 0 || sx_range_error() != 0) return 2;
    if (sx_process_commit() != 1 || sx_read(0) != 1) return 3;

    sx_reset();
    if (sx_process_entries[2](sx_process_initial_blocks[2], sx_process_contexts[2]) != 0) return 4;
    if (sx_index_error() != 0 || sx_range_error() != 0) return 5;

    sx_reset();
    /* The failed index stops the process (#903); the runtime reports it
       rather than committing what the faulting write staged. */
    if (sx_process_entries[1](sx_process_initial_blocks[1], sx_process_contexts[1]) != 2) return 6;
    if (sx_index_error() != 1 || sx_index_value() != 7) return 7;
    return 0;
}
"#,
        )
        .unwrap();
        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                object.to_str().unwrap(),
                "-o",
                binary.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&binary).status().unwrap();
        assert!(
            run.success(),
            "native process failure probe returned {:?}",
            run.code()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(not(feature = "bitpack"))]
    /// An object whose signals span eight ABI words must still link and carry
    /// between words correctly. Skipped when `clang` is unavailable.
    fn eight_word_object_links_and_carries() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!("skipping eight_word_object_links_and_carries: clang not found");
            return;
        }

        let design = Design {
            signals: vec![sig("E.a", 512), sig("E.b", 512), sig("E.y", 512)],
            process_ir: with_adder(ProcessIr::default(), 512),
            ..Design::default()
        };

        let dir = std::env::temp_dir().join(format!("siox_aot_wide_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj = dir.join("design.o");
        let main_c = dir.join("main.c");
        let bin = dir.join("sim");
        emit_object(&design, &obj).unwrap();
        std::fs::write(
            &main_c,
            r#"
extern void sx_reset(void);
extern void sx_set_word(unsigned, unsigned, unsigned long long);
extern unsigned long long sx_read_word(unsigned, unsigned);
extern void sx_settle(void);
signed main(void) {
    sx_reset();
    sx_set_word(0, 6, ~0ULL);
    sx_set_word(0, 7, 0x0123456789abcdefULL);
    sx_set_word(1, 6, 1);
    sx_settle();
    if (sx_read_word(2, 6) != 0) return 1;
    if (sx_read_word(2, 7) != 0x0123456789abcdf0ULL) return 2;
    return 0;
}
"#,
        )
        .unwrap();
        let link = Command::new("clang")
            .args([
                main_c.to_str().unwrap(),
                obj.to_str().unwrap(),
                "-o",
                bin.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&bin).status().unwrap();
        assert!(run.success(), "native wide sim returned {:?}", run.code());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// The reusable runtime, rather than generated per-design C, owns delta
    /// scheduling. A reactive process sees the time-zero writer only after
    /// commit, is requeued from its sensitivity table, and publishes its own
    /// staged result at the following commit.
    fn fixed_process_runtime_schedules_reactive_delta() {
        if Command::new("clang").arg("--version").output().is_err() {
            eprintln!("skipping fixed_process_runtime_schedules_reactive_delta: clang not found");
            return;
        }

        let span = Span::new(FileId(0), 0..0);
        let assignment = |target, value| ProcessInstruction::Assign {
            semantics: ProcessAssignment::StagedSignal,
            driver_context: None,
            target: ProcessValueId(target),
            value: ProcessValueId(value),
            span,
        };
        let process = |id, activation, instruction| ProcessCfg {
            id: ProcessId(id),
            root: InstanceId(0),
            owner: InstanceId(0),
            label: Some(format!("delta-{id}")),
            span,
            activation,
            region: ProcessRegion::Procedural,
            entry: ProcessBlockId(0),
            inline_calls: Vec::new(),
            locals: vec![],
            blocks: vec![ProcessBlock {
                id: ProcessBlockId(0),
                instructions: vec![instruction],
                terminator: ProcessTerminator::Return {
                    value: None,
                    span: Some(span),
                },
            }],
        };
        let mut ranged = sig("T.ranged", 64);
        ranged.integer = true;
        ranged.range = Some((-2, 2));
        let mut range_failure = process(2, ProcessActivation::TimeZero, assignment(3, 4));
        range_failure.root = InstanceId(1);
        range_failure.owner = InstanceId(1);
        let mut delayed = process(
            3,
            ProcessActivation::TimeZero,
            ProcessInstruction::Schedule {
                driver_context: None,
                target: ProcessValueId(5),
                value: ProcessValueId(6),
                delay: ProcessValueId(7),
                span,
            },
        );
        delayed.root = InstanceId(2);
        delayed.owner = InstanceId(2);
        let mut zero_delay = process(
            4,
            ProcessActivation::TimeZero,
            ProcessInstruction::Schedule {
                driver_context: None,
                target: ProcessValueId(8),
                value: ProcessValueId(9),
                delay: ProcessValueId(10),
                span,
            },
        );
        zero_delay.root = InstanceId(3);
        zero_delay.owner = InstanceId(3);
        let mut zero_reactive = process(
            5,
            ProcessActivation::Reactive {
                sensitivity: vec![ProcessSensitivity::Signal(SignalId(4))],
            },
            assignment(11, 8),
        );
        zero_reactive.root = InstanceId(3);
        zero_reactive.owner = InstanceId(3);
        let timed_suspend = ProcessCfg {
            id: ProcessId(6),
            root: InstanceId(4),
            owner: InstanceId(4),
            label: Some("timed-suspend".into()),
            span,
            activation: ProcessActivation::TimeZero,
            region: ProcessRegion::Procedural,
            entry: ProcessBlockId(0),
            inline_calls: Vec::new(),
            locals: vec![],
            blocks: vec![
                ProcessBlock {
                    id: ProcessBlockId(0),
                    instructions: vec![],
                    terminator: ProcessTerminator::Suspend {
                        operation: siox::ir::ProcessSuspendOp::AwaitTime,
                        arguments: vec![ProcessValueId(12)],
                        resume: ProcessBlockId(1),
                        span,
                    },
                },
                ProcessBlock {
                    id: ProcessBlockId(1),
                    instructions: vec![assignment(13, 14)],
                    terminator: ProcessTerminator::Return {
                        value: None,
                        span: Some(span),
                    },
                },
            ],
        };
        let design = Design {
            signals: vec![
                sig("T.trigger", 1),
                sig("T.observed", 1),
                ranged,
                sig("T.delayed", 130),
                sig("T.zero_delay", 1),
                sig("T.zero_observed", 1),
                sig("T.resumed", 1),
            ],
            process_ir: ProcessIr {
                processes: vec![
                    process(0, ProcessActivation::TimeZero, assignment(0, 1)),
                    process(
                        1,
                        ProcessActivation::Reactive {
                            sensitivity: vec![ProcessSensitivity::Signal(SignalId(0))],
                        },
                        assignment(2, 0),
                    ),
                    range_failure,
                    delayed,
                    zero_delay,
                    zero_reactive,
                    timed_suspend,
                ],
                tests: vec![
                    ProcessTest {
                        entity: DefId(0),
                        root: InstanceId(0),
                        qualified_name: "runtime::delta".into(),
                        span,
                        directives: Default::default(),
                        processes: vec![ProcessId(0), ProcessId(1)],
                    },
                    ProcessTest {
                        entity: DefId(1),
                        root: InstanceId(1),
                        qualified_name: "runtime::range_failure".into(),
                        span,
                        directives: Default::default(),
                        processes: vec![ProcessId(2)],
                    },
                    ProcessTest {
                        entity: DefId(2),
                        root: InstanceId(2),
                        qualified_name: "runtime::delayed".into(),
                        span,
                        directives: Default::default(),
                        processes: vec![ProcessId(3)],
                    },
                    ProcessTest {
                        entity: DefId(3),
                        root: InstanceId(3),
                        qualified_name: "runtime::zero_delay".into(),
                        span,
                        directives: Default::default(),
                        processes: vec![ProcessId(4), ProcessId(5)],
                    },
                    ProcessTest {
                        entity: DefId(4),
                        root: InstanceId(4),
                        qualified_name: "runtime::timed_suspend".into(),
                        span,
                        directives: Default::default(),
                        processes: vec![ProcessId(6)],
                    },
                ],
                values: vec![
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(0)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(1)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(64),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(2)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(64),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![7])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(130),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(3)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(130),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![
                            0x0123_4567_89ab_cdef,
                            0xfedc_ba98_7654_3210,
                            3,
                        ])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(64),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![42])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(4)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(64),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![0])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(5)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(64),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![5])),
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Signal {
                            signals: vec![SignalId(6)],
                            state: ProcessSignalState::Current,
                        },
                    },
                    ProcessValue {
                        span,
                        ty: None,
                        bit_width: Some(1),
                        kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
                    },
                ],
                ..ProcessIr::default()
            },
            ..Design::default()
        };
        let issues = design.validate();
        assert!(issues.is_empty(), "invalid runtime fixture: {issues:?}");

        let dir = std::env::temp_dir().join(format!("siox_fixed_runtime_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let object = dir.join("design.o");
        let probe = dir.join("probe.c");
        let binary = dir.join("sim");
        emit_object(&design, &object).unwrap();
        std::fs::write(
            &probe,
            r#"
#include "process.h"
#include <string.h>
extern unsigned long long sx_read(unsigned);
extern unsigned long long sx_read_word(unsigned, unsigned);
signed main(void) {
    if (sx_runtime_run_test(0)) return 1;
    if (sx_runtime_error()) return 2;
    if (sx_read(1) != 1) return 3;
    if (!sx_runtime_run_test(1)) return 4;
    if (!sx_runtime_error() || !strstr(sx_runtime_error(), "left its range")) return 5;
    if (sx_runtime_run_test(2)) return 6;
    if (sx_runtime_now() != 42) return 7;
    if (sx_read_word(3, 0) != 0x0123456789abcdefULL) return 8;
    if (sx_read_word(3, 1) != 0xfedcba9876543210ULL) return 9;
    if (sx_read_word(3, 2) != 3) return 10;
    if (sx_runtime_run_test(3)) return 11;
    if (sx_runtime_now() != 0) return 12;
    if (sx_read(5) != 1) return 13;
    if (sx_runtime_run_test(4)) return 14;
    if (sx_runtime_now() != 5) return 15;
    if (sx_read(6) != 1) return 16;

    /* Test 2 again, by an outside scheduler that also stops in between. */
    uint64_t due = 0;
    if (sx_sim_start(2)) return 17;
    if (!sx_sim_settle() || !sx_sim_next_due(&due) || due != 42) return 18;
    if (!sx_sim_advance(20) || !sx_sim_settle()) return 19;
    if (sx_runtime_now() != 20 || sx_read_word(3, 0) == 0x0123456789abcdefULL) return 20;
    if (!sx_sim_next_due(&due) || due != 42) return 21;
    if (!sx_sim_advance(due)) return 22;
    if (sx_sim_settle()) return 23;
    if (sx_sim_finish() || sx_runtime_now() != 42) return 24;
    if (sx_read_word(3, 0) != 0x0123456789abcdefULL) return 25;
    /* A run that is left early, one that cannot start, and one that fails. */
    if (sx_sim_start(2) || sx_sim_finish()) return 26;
    if (sx_sim_start(99) != 2 || sx_sim_finish() != 2) return 27;
    if (sx_sim_start(1) == 0) {
        while (sx_sim_settle() && sx_sim_next_due(&due) && sx_sim_advance(due)) {}
    }
    if (sx_sim_finish() != 1) return 28;
    return 0;
}
"#,
        )
        .unwrap();
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
        let libfst = Path::new(env!("CARGO_MANIFEST_DIR")).join("third_party/libfst/src");
        let link = Command::new("clang")
            .args([
                "-std=c11",
                "-D_POSIX_C_SOURCE=200809L",
                "-Wall",
                "-Wextra",
                "-Werror",
            ])
            .arg(&probe)
            .arg(runtime.join("process.c"))
            .arg(runtime.join("wave.c"))
            .arg(libfst.join("fstapi.c"))
            .arg(libfst.join("fastlz.c"))
            .arg(libfst.join("lz4.c"))
            .arg("-I")
            .arg(&runtime)
            .arg("-I")
            .arg(&libfst)
            .arg(&object)
            .arg("-lz")
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "link failed: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let run = Command::new(&binary).status().unwrap();
        assert!(run.success(), "fixed runtime returned {:?}", run.code());
        let _ = std::fs::remove_dir_all(dir);
    }
}
