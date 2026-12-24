//! Parallel LLVM code generation, as rustc's codegen units.
//!
//! Instruction selection and register allocation work one function at a
//! time, so an optimized module can be compiled on several threads. The
//! module is optimized whole first: the design's state lives in internal
//! globals, and splitting before optimization would export them and cost
//! the optimizer what it knows about them (a stimulus process grew 11×).
//! After optimization no function is inlined again, so splitting it changes
//! which object a function lands in, not the code generated for it.
//!
//! ```mermaid
//! flowchart LR
//!     m["optimized module"] --> p["plan: owners,<br/>bitcode"]
//!     p --> w0["worker 0<br/>owns globals"]
//!     p --> w1["worker 1"]
//!     p --> wn["worker n"]
//!     w0 --> o["one object each,<br/>linked together"]
//!     w1 --> o
//!     wn --> o
//! ```
//!
//! Each defined function is owned by exactly one partition; every global is
//! defined in partition 0. Local symbols become hidden external ones under
//! fresh `sx.split.*` names, which never meet a runtime or C symbol, so a
//! partition can refer to a definition another one owns. A partition parses
//! the whole module into its own LLVM context, marks what it does not own
//! `available_externally`, and LLVM's own `elim-avail-extern` pass turns
//! those into declarations, as LTO does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use inkwell::context::Context;
use inkwell::llvm_sys::core::LLVMSetValueName2;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module};
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{FileType, TargetMachine};
use inkwell::values::{AsValueRef, FunctionValue, GlobalValue};
use inkwell::GlobalVisibility;

/// Fewer optimized instructions than this per partition do not pay for the
/// thread, the module copy each worker parses, and the extra object.
const MIN_PARTITION_INSTRUCTIONS: usize = 2_000;

/// A split must at least promise this speedup: a module whose largest
/// function is most of it gains too little from compiling the rest beside it.
const MIN_SPEEDUP: f64 = 1.25;

/// Most units by default. Code generation is what runs in parallel, and past
/// four its share of a compile is gone: 400 distinct entities took 25.0 s on
/// one, 20.7 s on four and 20.6 s on eight, each unit holding the module.
const MAX_DEFAULT_UNITS: usize = 4;

/// The default number of codegen units: the host's threads, at most 4.
pub fn default_codegen_units() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(MAX_DEFAULT_UNITS)
}

/// How an optimized module is divided, shared read-only by the workers.
pub(super) struct Plan {
    /// The prepared module, which every worker parses into its own context.
    bitcode: Vec<u8>,
    /// Each defined function, by name, to the partition that compiles it.
    owners: HashMap<String, usize>,
    /// Symbols the split made external; each partition keeps them hidden.
    exported: Vec<String>,
    /// Number of partitions, at least two.
    parts: usize,
}

fn is_local(linkage: Linkage) -> bool {
    matches!(linkage, Linkage::Internal | Linkage::Private)
}

fn instruction_count(function: FunctionValue<'_>) -> usize {
    function
        .get_basic_block_iter()
        .map(|block| block.get_instructions().count())
        .sum()
}

/// Give a local symbol a fresh hidden external name, so another partition
/// can refer to its single definition.
fn export(value: GlobalValue<'_>, serial: usize) -> String {
    let old = value.get_name().to_string_lossy().into_owned();
    let name = format!("sx.split.{serial}.{old}");
    // SAFETY: renames a live global; LLVM copies the name.
    unsafe { LLVMSetValueName2(value.as_value_ref(), name.as_ptr().cast(), name.len()) };
    value.set_linkage(Linkage::External);
    value.set_visibility(GlobalVisibility::Hidden);
    name
}

/// Plan the code generation of an optimized `module` in at most `units`
/// partitions, or `None` when it is too small, or too dominated by one
/// function, to gain from a split.
pub(super) fn plan(module: &Module<'_>, units: usize) -> Option<Plan> {
    let mut functions: Vec<(usize, FunctionValue<'_>)> = module
        .get_functions()
        .filter(|function| function.count_basic_blocks() > 0)
        .map(|function| (instruction_count(function), function))
        .collect();
    let total: usize = functions.iter().map(|(cost, _)| cost).sum();
    let largest = functions.iter().map(|&(cost, _)| cost).max().unwrap_or(0);
    let parts = units
        .min(functions.len())
        .min(total / MIN_PARTITION_INSTRUCTIONS);
    // The critical path is the largest function, or an even share.
    let speedup = total as f64 / largest.max(total / parts.max(1)).max(1) as f64;
    if parts < 2 || speedup < MIN_SPEEDUP {
        return None;
    }

    let mut exported = Vec::new();
    for &(_, function) in &functions {
        if is_local(function.get_linkage()) {
            exported.push(export(function.as_global_value(), exported.len()));
        }
    }
    for global in module.get_globals() {
        if is_local(global.get_linkage()) {
            exported.push(export(global, exported.len()));
        }
    }

    // Longest processing time first: the largest remaining function goes to
    // the least loaded partition. Names break ties, so a plan is reproducible.
    functions.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.get_name().cmp(b.1.get_name()))
    });
    let mut load = vec![0usize; parts];
    let mut owners = HashMap::new();
    for (cost, function) in functions {
        let part = (0..parts)
            .min_by_key(|&part| (load[part], part))
            .unwrap_or(0);
        load[part] += cost;
        owners.insert(function.get_name().to_string_lossy().into_owned(), part);
    }

    let bitcode = module.write_bitcode_to_memory().as_slice().to_vec();
    Some(Plan {
        bitcode,
        owners,
        exported,
        parts,
    })
}

/// Reload, restrict and compile partition `part` to `object`.
fn run_part(
    plan: &Plan,
    part: usize,
    object: &Path,
    target_machine: &dyn Fn() -> Result<TargetMachine, String>,
) -> Result<(), String> {
    let ctx = Context::create();
    let buffer = MemoryBuffer::create_from_memory_range(&plan.bitcode, "sx.partition");
    let module = Module::parse_bitcode_from_buffer(&buffer, &ctx)
        .map_err(|error| format!("cannot reload a codegen partition: {error}"))?;
    let tm = target_machine()?;
    // `available_externally` takes default visibility; the exported names
    // become hidden again once they are declarations.
    for function in module.get_functions() {
        let name = function.get_name().to_string_lossy();
        if plan
            .owners
            .get(name.as_ref())
            .is_some_and(|&owner| owner != part)
        {
            function
                .as_global_value()
                .set_visibility(GlobalVisibility::Default);
            function.set_linkage(Linkage::AvailableExternally);
        }
    }
    if part != 0 {
        for global in module.get_globals() {
            if global.get_initializer().is_some() {
                global.set_visibility(GlobalVisibility::Default);
                global.set_linkage(Linkage::AvailableExternally);
            }
        }
    }
    module
        .run_passes("elim-avail-extern", &tm, PassBuilderOptions::create())
        .map_err(|error| format!("cannot restrict a codegen partition: {error}"))?;
    for name in &plan.exported {
        if let Some(function) = module.get_function(name) {
            function
                .as_global_value()
                .set_visibility(GlobalVisibility::Hidden);
        } else if let Some(global) = module.get_global(name) {
            global.set_visibility(GlobalVisibility::Hidden);
        }
    }
    tm.write_to_file(&module, FileType::Object, object)
        .map_err(|error| format!("object emission failed: {error}"))
}

/// Compile every partition on its own thread, partition `k` to
/// `directory/part{k}.o`, and return the objects in partition order.
pub(super) fn run(
    plan: &Plan,
    directory: &Path,
    target_machine: &(dyn Fn() -> Result<TargetMachine, String> + Sync),
) -> Result<Vec<PathBuf>, String> {
    let objects: Vec<PathBuf> = (0..plan.parts)
        .map(|part| directory.join(format!("part{part}.o")))
        .collect();
    std::thread::scope(|scope| {
        let workers: Vec<_> = objects
            .iter()
            .enumerate()
            .map(|(part, object)| {
                std::thread::Builder::new()
                    .name(format!("sioxc-codegen-{part}"))
                    // LLVM recurses over deep expression trees, as the
                    // compiler thread does (`main.rs`).
                    .stack_size(256 << 20)
                    .spawn_scoped(scope, move || run_part(plan, part, object, target_machine))
                    .map_err(|error| format!("cannot start a codegen thread: {error}"))
            })
            .collect();
        workers.into_iter().try_for_each(|worker| {
            worker?
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    })?;
    Ok(objects)
}
