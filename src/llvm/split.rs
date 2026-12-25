//! Parallel LLVM optimization and code generation, as rustc's codegen units.
//!
//! The design module is divided into partitions, and each partition is
//! optimized and compiled to its own object on its own thread. How the
//! partitions are cut follows rustc's codegen units:
//!
//! - a small internal function that only code calls (a stage helper, the
//!   body of a siox function) is copied, internal, into every partition that
//!   calls it, as rustc copies `#[inline]` functions;
//! - every other function is owned by one partition, the largest first, each
//!   to the least loaded partition. If it is small and called from another
//!   partition, that one gets an internal copy too;
//! - a symbol only one partition refers to stays internal there: the
//!   optimizer still sees each process's private state (its locals and their
//!   metavalue planes) whole, and turns what is never written into constants;
//! - shared state is defined in one partition and declared in the others. A
//!   shared constant's value is visible everywhere, so a read of a signal
//!   table at a known signal still folds.
//!
//! The copies are internal, not `available_externally`: LLVM infers nothing
//! about an `available_externally` body, and without knowing that
//! `sx_read_word` only reads, it kept every call whose result nothing used.
//!
//! Cheap whole-module passes run before the split: which arguments are
//! constant and which state nothing reads takes the whole module to see
//! ([`WHOLE_MODULE_PASSES`]).
//!
//! Partitions are balanced by instruction counts before optimization, as
//! rustc balances by MIR size.
//!
//! ```mermaid
//! flowchart LR
//!     m["module"] --> w["whole-module passes"]
//!     w --> p["plan: places,<br/>bitcode"]
//!     p --> w0["worker 0"]
//!     p --> w1["worker 1"]
//!     p --> wn["worker n"]
//!     w0 --> o["one object each,<br/>linked together"]
//!     w1 --> o
//!     wn --> o
//! ```
//!
//! The module is written as bitcode once and shared read-only by every
//! worker. A worker loads it lazily into its own LLVM context, reading the
//! shared bytes in place, and decodes only the function bodies it compiles.
//! What it does not define it marks `available_externally`, and LLVM's own
//! `elim-avail-extern` pass turns those into declarations, as LTO does,
//! without decoding them. Exported local symbols take fresh hidden
//! `sx.split.*` names, which never meet a runtime or C symbol.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use inkwell::context::Context;
use inkwell::llvm_sys::bit_reader::LLVMGetBitcodeModuleInContext2;
use inkwell::llvm_sys::core::{
    LLVMCreateFunctionPassManagerForModule, LLVMDisposePassManager,
    LLVMFinalizeFunctionPassManager, LLVMGetBasicBlockParent, LLVMGetFirstUse,
    LLVMGetInstructionParent, LLVMGetNextUse, LLVMGetUser, LLVMInitializeFunctionPassManager,
    LLVMIsAConstant, LLVMIsAFunction, LLVMIsAGlobalValue, LLVMIsAInstruction, LLVMIsDeclaration,
    LLVMRunFunctionPassManager, LLVMSetValueName2,
};
use inkwell::llvm_sys::prelude::{LLVMPassManagerRef, LLVMValueRef};
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module};
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{FileType, TargetMachine};
use inkwell::values::{AsValueRef, FunctionValue, GlobalValue, UnnamedAddress};
use inkwell::GlobalVisibility;

/// Fewer instructions than this per partition do not pay for the thread,
/// the module's globals and declarations each worker loads, and the extra
/// object.
const MIN_PARTITION_INSTRUCTIONS: usize = 2_000;

/// A split must at least promise this speedup: a module whose largest
/// function is most of it gains too little from compiling the rest beside it.
const MIN_SPEEDUP: f64 = 1.25;

/// Most units by default: 400 distinct entities take 8.6 s on one, 4.5 s on
/// four and 4.1 s on eight, for a quarter more processor time.
const MAX_DEFAULT_UNITS: usize = 4;

/// Partitions are tracked in a `u64` mask.
const MAX_UNITS: usize = 64;

/// Functions up to this many instructions (before optimization) are copied
/// into every partition that calls them, so they stay inlinable there. The
/// helpers of each delta must be (`sx.process.commit.storage`, a few hundred).
const COPY_INSTRUCTIONS: usize = 1_000;

/// The whole-module passes before the split. Which arguments are constant,
/// and which state is written but never read, takes the whole module to see,
/// and `globalopt` sees the second once the dead reads are gone. Without them
/// every commit kept 118 dead reads of the 130 signals a simulator of 30
/// entities connects, and it ran 2.7x the instructions.
const WHOLE_MODULE_PASSES: &str = "function(sroa,early-cse),ipsccp,globalopt,\
                                   function(instsimplify,adce),globalopt,globaldce";

/// The optimization each partition runs, as `emit::optimize_module` does for
/// the whole module.
const PARTITION_PASSES: &str = "default<O1>";

/// The default number of codegen units: the host's threads, at most 4.
pub fn default_codegen_units() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(MAX_DEFAULT_UNITS)
}

/// Where one defined symbol lives.
struct Place {
    /// The partition that defines it.
    home: usize,
    /// Other partitions that see its body or value: a function as an internal
    /// copy, a constant as `available_externally`.
    imports: u64,
}

/// How a module is divided, shared read-only by the workers.
pub(super) struct Plan {
    /// The prepared module, which every worker parses into its own context.
    bitcode: Vec<u8>,
    /// Defined functions and globals, by name. A symbol not listed is an
    /// unnamed constant, kept in every partition; the optimizer drops it where
    /// it is not used.
    places: HashMap<String, Place>,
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

fn name_of(value: GlobalValue<'_>) -> String {
    value.get_name().to_string_lossy().into_owned()
}

/// Give a local symbol a fresh hidden external name, so another partition
/// can refer to its single definition.
fn export(value: GlobalValue<'_>, serial: usize) -> String {
    let name = format!("sx.split.{serial}.{}", name_of(value));
    // SAFETY: renames a live global; LLVM copies the name.
    unsafe { LLVMSetValueName2(value.as_value_ref(), name.as_ptr().cast(), name.len()) };
    value.set_linkage(Linkage::External);
    value.set_visibility(GlobalVisibility::Hidden);
    name
}

/// The functions and globals whose body or initializer refers to `value`,
/// directly or through constant expressions and aggregates.
fn referrers(value: LLVMValueRef, out: &mut Vec<LLVMValueRef>) {
    // SAFETY: walks the use lists of a live module, read-only.
    unsafe {
        let mut used = LLVMGetFirstUse(value);
        while !used.is_null() {
            let user = LLVMGetUser(used);
            if !LLVMIsAInstruction(user).is_null() {
                out.push(LLVMGetBasicBlockParent(LLVMGetInstructionParent(user)));
            } else if !LLVMIsAGlobalValue(user).is_null() {
                out.push(user);
            } else if !LLVMIsAConstant(user).is_null() {
                referrers(user, out);
            }
            used = LLVMGetNextUse(used);
        }
    }
}

/// One defined symbol of the module being planned.
struct Symbol<'ctx> {
    value: GlobalValue<'ctx>,
    function: bool,
    local: bool,
    /// Kept internal in every partition that needs it, and owned by none.
    copied: bool,
    /// A constant or small function whose body other partitions may see.
    importable: bool,
    /// The owning partition, for functions.
    owner: Option<usize>,
    /// Partitions whose code refers to it.
    needed: u64,
    /// The functions and globals that refer to it.
    referrers: Vec<LLVMValueRef>,
}

/// Run the whole-module passes on an unoptimized `module` and plan its
/// optimization and code generation in at most `units` partitions.
pub(super) fn plan(
    module: &Module<'_>,
    tm: &TargetMachine,
    units: usize,
) -> Result<Option<Plan>, String> {
    let size: usize = module.get_functions().map(instruction_count).sum();
    if units < 2 || size < 2 * MIN_PARTITION_INSTRUCTIONS {
        return Ok(None);
    }
    module.set_triple(&tm.get_triple());
    module.set_data_layout(&tm.get_target_data().get_data_layout());
    module
        .run_passes(WHOLE_MODULE_PASSES, tm, PassBuilderOptions::create())
        .map_err(|error| format!("LLVM whole-module optimization failed: {error}"))?;

    let referrers = |value: GlobalValue<'_>| {
        let mut found = Vec::new();
        referrers(value.as_value_ref(), &mut found);
        found.sort_unstable();
        found.dedup();
        found
    };
    let mut symbols: Vec<Symbol<'_>> = Vec::new();
    let mut owned = Vec::new();
    let (mut total, mut largest) = (0, 0);
    for function in module.get_functions() {
        if function.count_basic_blocks() == 0 {
            continue;
        }
        let cost = instruction_count(function);
        let value = function.as_global_value();
        let local = is_local(function.get_linkage());
        let referrers = referrers(value);
        // What a table names is called through it, not inlined.
        // SAFETY: queries live values.
        let in_table = (referrers.iter()).any(|&at| unsafe { LLVMIsAFunction(at) }.is_null());
        let importable = cost <= COPY_INSTRUCTIONS && !in_table;
        let copied = local && importable;
        total += cost;
        if !copied {
            largest = largest.max(cost);
            owned.push((cost, symbols.len()));
        }
        symbols.push(Symbol {
            value,
            function: true,
            local,
            copied,
            importable,
            owner: None,
            needed: 0,
            referrers,
        });
    }
    let parts = units
        .min(MAX_UNITS)
        .min(owned.len())
        .min(total / MIN_PARTITION_INSTRUCTIONS);
    // The critical path is the largest function, or an even share.
    let speedup = total as f64 / largest.max(total / parts.max(1)).max(1) as f64;
    if parts < 2 || speedup < MIN_SPEEDUP {
        return Ok(None);
    }
    // Longest processing time first: the largest remaining function goes to
    // the least loaded partition. Module order breaks ties, so a plan is
    // reproducible.
    owned.sort_by_key(|&(cost, at)| (std::cmp::Reverse(cost), at));
    let mut load = vec![0usize; parts];
    for (cost, at) in owned {
        let part = (0..parts)
            .min_by_key(|&part| (load[part], part))
            .unwrap_or(0);
        load[part] += cost;
        symbols[at].owner = Some(part);
        symbols[at].needed = 1 << part;
    }
    for global in module.get_globals() {
        if global.get_initializer().is_none() {
            continue;
        }
        let local = is_local(global.get_linkage());
        let constant = global.is_constant();
        symbols.push(Symbol {
            value: global,
            function: false,
            local,
            copied: local && constant && global.get_unnamed_address() != UnnamedAddress::None,
            importable: constant,
            owner: None,
            // The runtime may read a non-local global, defined in partition
            // 0, without any code here referring to it.
            needed: u64::from(!local),
            referrers: referrers(global),
        });
    }
    let index: HashMap<LLVMValueRef, usize> = symbols
        .iter()
        .enumerate()
        .map(|(at, symbol)| (symbol.value.as_value_ref(), at))
        .collect();
    let referred: Vec<Vec<usize>> = symbols
        .iter()
        .map(|symbol| {
            let roots = symbol.referrers.iter();
            roots.filter_map(|root| index.get(root).copied()).collect()
        })
        .collect();

    // A partition needs a symbol when its code refers to it: a function's
    // owner, or wherever a copy of the referring global or small function
    // goes. Copies spread need, so iterate to a fixed point.
    loop {
        let mut changed = false;
        for at in 0..symbols.len() {
            let mut needed = symbols[at].needed;
            for &root in &referred[at] {
                let root = &symbols[root];
                needed |= match root.owner {
                    Some(owner) if !root.importable => 1 << owner,
                    _ => root.needed,
                };
            }
            if needed != symbols[at].needed {
                symbols[at].needed = needed;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut places = HashMap::new();
    let mut exported = Vec::new();
    for symbol in &symbols {
        if symbol.copied && !symbol.function {
            continue;
        }
        // Anything but an owned function lives in the first partition that
        // needs it (0 if none).
        let home = match symbol.owner {
            Some(owner) => owner,
            None if symbol.needed == 0 => 0,
            None => symbol.needed.trailing_zeros() as usize,
        };
        let elsewhere = symbol.needed & !(1 << home);
        let imports = if symbol.importable { elsewhere } else { 0 };
        let name = if symbol.local && !symbol.copied && elsewhere != 0 {
            let name = export(symbol.value, exported.len());
            exported.push(name.clone());
            name
        } else {
            name_of(symbol.value)
        };
        places.insert(name, Place { home, imports });
    }
    Ok(Some(Plan {
        bitcode: module.write_bitcode_to_memory().as_slice().to_vec(),
        places,
        exported,
        parts,
    }))
}

/// `available_externally` takes default visibility; exported names become
/// hidden again once the copies are gone.
fn make_available_externally(value: GlobalValue<'_>) {
    value.set_visibility(GlobalVisibility::Default);
    value.set_linkage(Linkage::AvailableExternally);
}

/// Load `bitcode` lazily into `ctx`: globals and declarations now, each
/// function body only when it is materialized. The module reads the shared
/// bitcode in place; nothing is copied, and what a partition neither
/// compiles nor imports is never decoded.
fn lazy_module<'ctx>(ctx: &'ctx Context, bitcode: &[u8]) -> Result<Module<'ctx>, String> {
    let buffer = MemoryBuffer::create_from_memory_range(bitcode, "sx.partition");
    let mut module = std::ptr::null_mut();
    // SAFETY: on success the module owns the buffer, a view of `bitcode`,
    // which outlives it (the plan outlives every worker).
    if unsafe { LLVMGetBitcodeModuleInContext2(ctx.raw(), buffer.as_mut_ptr(), &mut module) } != 0 {
        return Err("cannot load a codegen partition".into());
    }
    std::mem::forget(buffer);
    // SAFETY: a module just created in `ctx`, owned by nothing else.
    Ok(unsafe { Module::new(module) })
}

/// Decodes single function bodies of a lazily loaded module. The C API has
/// no call for that, but the legacy function pass manager materializes a
/// function before it runs passes on it, and this one has none.
struct Materializer(LLVMPassManagerRef);

impl Materializer {
    fn new(module: &Module<'_>) -> Self {
        // SAFETY: a pass manager over a live module, disposed on drop.
        unsafe {
            let manager = LLVMCreateFunctionPassManagerForModule(module.as_mut_ptr());
            LLVMInitializeFunctionPassManager(manager);
            Materializer(manager)
        }
    }

    fn materialize(&self, function: FunctionValue<'_>) -> Result<(), String> {
        // SAFETY: a function of the module this manager was made for.
        unsafe { LLVMRunFunctionPassManager(self.0, function.as_value_ref()) };
        if function.count_basic_blocks() == 0 {
            return Err(format!(
                "cannot load {} into a codegen partition",
                function.get_name().to_string_lossy()
            ));
        }
        Ok(())
    }
}

impl Drop for Materializer {
    fn drop(&mut self) {
        // SAFETY: created in `new`, disposed once.
        unsafe {
            LLVMFinalizeFunctionPassManager(self.0);
            LLVMDisposePassManager(self.0);
        }
    }
}

/// Reload, restrict, optimize, and compile partition `part`
/// to `object`.
fn run_part(
    plan: &Plan,
    part: usize,
    object: &Path,
    target_machine: &dyn Fn() -> Result<TargetMachine, String>,
) -> Result<(), String> {
    let ctx = Context::create();
    let module = lazy_module(&ctx, &plan.bitcode)?;
    let tm = target_machine()?;
    // `None`: kept as is; `Some(true)`: imported; `Some(false)`: dropped.
    let elsewhere = |value: GlobalValue<'_>| {
        let place = plan.places.get(name_of(value).as_str())?;
        (place.home != part).then_some(place.imports & (1 << part) != 0)
    };
    {
        let bodies = Materializer::new(&module);
        for function in module.get_functions() {
            // SAFETY: queries a live function.
            if unsafe { LLVMIsDeclaration(function.as_value_ref()) } != 0 {
                continue;
            }
            let value = function.as_global_value();
            match elsewhere(value) {
                // Never decoded: its body becomes a declaration below.
                Some(false) => make_available_externally(value),
                kept => {
                    bodies.materialize(function)?;
                    if kept.is_some() {
                        value.set_visibility(GlobalVisibility::Default);
                        value.set_linkage(Linkage::Internal);
                    }
                }
            }
        }
    }
    let mut imported = Vec::new();
    for global in module.get_globals() {
        if global.get_initializer().is_some() {
            match elsewhere(global) {
                Some(false) => make_available_externally(global),
                Some(true) => imported.push(name_of(global)),
                None => {}
            }
        }
    }
    let run = |passes: &str| {
        module
            .run_passes(passes, &tm, PassBuilderOptions::create())
            .map_err(|error| format!("LLVM optimization of a partition failed: {error}"))
    };
    // What this partition does not define becomes a declaration, and what
    // nothing here refers to any more goes, before any of it is optimized.
    run("elim-avail-extern,globaldce")?;
    // Every body left is decoded; a function still waiting to be would read
    // as empty to every pass after this.
    for function in module.get_functions() {
        // SAFETY: queries a live function.
        let declared = unsafe { LLVMIsDeclaration(function.as_value_ref()) } != 0;
        if !declared && function.count_basic_blocks() == 0 {
            return Err(format!(
                "{} was left undecoded in a codegen partition",
                function.get_name().to_string_lossy()
            ));
        }
    }
    for name in &imported {
        if let Some(global) = module.get_global(name) {
            make_available_externally(global);
        }
    }
    run(PARTITION_PASSES)?;
    run("elim-avail-extern")?;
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

/// Run every partition on its own thread, partition `k` to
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Two large functions, each with private state, that share a global, a
    /// small helper, and a global only written, and are reachable only
    /// through a table the runtime reads.
    fn module_ir() -> String {
        let mut ir = String::from(
            "@pa = internal global i64 0\n@pb = internal global i64 0\n\
             @shared = internal global i64 0\n@unread = internal global i64 0\n\
             @table = constant [2 x ptr] [ptr @a, ptr @b]\n\
             define internal i64 @h() {\n  %v = load i64, ptr @shared\n  ret i64 %v\n}\n",
        );
        for (function, private) in [("a", "pa"), ("b", "pb")] {
            ir += &format!(
                "define internal void @{function}(i64 %in) {{\n  %x0 = load i64, ptr @{private}\n  \
                 %h = call i64 @h()\n  %s = add i64 %h, %in\n"
            );
            for step in 1..=1_500 {
                ir += &format!(
                    "  %y{step} = xor i64 %x{}, %s\n  %x{step} = mul i64 %y{step}, {}\n",
                    step - 1,
                    2 * step + 1
                );
            }
            ir += &format!(
                "  store i64 %x1500, ptr @{private}\n  store i64 %x1500, ptr @shared\n  \
                 %u = load i64, ptr @unread\n  store i64 %u, ptr @unread\n  ret void\n}}\n"
            );
        }
        ir
    }

    #[test]
    /// Private state stays internal beside the one function that uses it and
    /// shared state is exported; state nothing reads is gone; the helper is
    /// copied to both its callers, and the functions a table names are owned
    /// apart.
    fn places_follow_references() {
        let context = Context::create();
        let buffer =
            MemoryBuffer::create_from_memory_range_copy(module_ir().as_bytes(), "split.ll");
        let module = context.create_module_from_ir(buffer).unwrap();
        let tm = super::super::aot::host_target_machine().unwrap();
        let plan = plan(&module, &tm, 2).unwrap().unwrap();
        assert_eq!(plan.parts, 2);

        let exported = |name: &str| {
            plan.exported
                .iter()
                .find(|exported| exported.ends_with(&format!(".{name}")))
                .cloned()
        };
        let place = |name: &str| &plan.places[&exported(name).unwrap_or(name.into())];
        let (a, b) = (place("a").home, place("b").home);
        assert_ne!(a, b, "the two large functions are compiled apart");
        for (private, owner) in [("pa", a), ("pb", b)] {
            assert_eq!(exported(private), None, "{private} stays internal");
            assert_eq!(place(private).home, owner);
        }
        assert!(exported("shared").is_some());
        assert!(module.get_global("unread").is_none());
        let helper = place("h");
        assert_eq!(exported("h"), None, "each caller has its own copy");
        assert_eq!(helper.imports | 1 << helper.home, 0b11);
        // The table lives in partition 0; whichever function partition 1
        // owns must be reachable from there.
        assert!(exported(if a == 1 { "a" } else { "b" }).is_some());

        let directory = std::env::temp_dir().join(format!("sioxc_split_{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let objects = run(&plan, &directory, &super::super::aot::host_target_machine).unwrap();
        assert_eq!(objects.len(), 2);
        assert!(objects
            .iter()
            .all(|object| object.metadata().unwrap().len() > 0));
        let _ = std::fs::remove_dir_all(&directory);
    }
}
