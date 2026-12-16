//! Parallel LLVM optimization and code generation, as rustc's codegen units.
//!
//! The design module is divided into partitions, and each partition is
//! optimized and compiled to its own object on its own thread. How the
//! partitions are cut follows rustc's codegen units:
//!
//! - every defined function is owned by exactly one partition, the largest
//!   first, each to the least loaded partition;
//! - a symbol only one partition refers to stays internal there, as rustc
//!   internalizes what no other unit uses: the optimizer still sees each
//!   process's private state (its locals and their metavalue planes) whole,
//!   and turns what is never written into constants;
//! - small functions are copied into every partition that calls them as
//!   `available_externally`, as rustc's `#[inline]` copies and ThinLTO's
//!   imports, so they can still be inlined there;
//! - shared state is defined in one partition and declared in the others,
//!   and unnamed constants are copied into every partition that reads them.
//!
//! A cheap whole-module pass runs before the split (`ipsccp`, `globaldce`):
//! which arguments and globals are constant takes the whole module to see.
//! Exporting every symbol instead, the first design tried, cost the
//! optimizer what it knew about process state: one stimulus process grew 11×.
//!
//! Partitions are balanced by instruction counts before optimization, as
//! rustc balances by MIR size. A function that optimizes to almost nothing
//! still counts as large, so a partition can end up nearly idle; folding it
//! away first would take `instcombine`, most of the optimizer, back onto one
//! thread.
//!
//! ```mermaid
//! flowchart LR
//!     m["module"] --> w["whole-module pass"]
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
//! shared bytes in place, and decodes only the function bodies it compiles
//! or imports. What it neither defines nor imports it marks
//! `available_externally`, and LLVM's own `elim-avail-extern` pass turns
//! those into declarations, as LTO does, without decoding them; it drops the
//! imported copies again after optimization. Decoding the whole module in
//! every worker instead took one compile from 4.5 GB to 9.8 GB. Exported local symbols take fresh hidden `sx.split.*`
//! names, which never meet a runtime or C symbol.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use inkwell::context::Context;
use inkwell::llvm_sys::bit_reader::LLVMGetBitcodeModuleInContext2;
use inkwell::llvm_sys::core::{
    LLVMCreateFunctionPassManagerForModule, LLVMDisposePassManager,
    LLVMFinalizeFunctionPassManager, LLVMGetBasicBlockParent, LLVMGetFirstUse,
    LLVMGetInstructionParent, LLVMGetNextUse, LLVMGetUser, LLVMInitializeFunctionPassManager,
    LLVMIsAConstant, LLVMIsAGlobalValue, LLVMIsAInstruction, LLVMIsDeclaration,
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

/// rustc's default `-C codegen-units` ceiling.
const MAX_DEFAULT_UNITS: usize = 16;

/// Partitions are tracked in a `u64` mask.
const MAX_UNITS: usize = 64;

/// Functions up to this many instructions (before optimization) are copied
/// into every partition that calls them, so they stay inlinable there. The
/// per-delta helpers (`sx.process.commit.storage`, a few hundred) must be:
/// at 200, a split simulator ran 5% slower than one optimized whole; at
/// 1000 it matches, for a few percent of compile time.
const IMPORT_INSTRUCTIONS: usize = 1_000;

/// The whole-module pass before an optimizing split: which arguments and
/// globals are constant takes the whole module to see. Without it the
/// partitions came out up to 3× larger; `globalopt` here gained nothing
/// more, since each partition runs it on the state it keeps internal.
const WHOLE_MODULE_PASSES: &str = "ipsccp,globaldce";

/// The optimization each partition runs, as `emit::optimize_module` does for
/// the whole module.
const PARTITION_PASSES: &str = "default<O1>";

/// The default number of codegen units: the host's threads, at most 16.
pub fn default_codegen_units() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(MAX_DEFAULT_UNITS)
}

/// Where one defined symbol lives.
struct Place {
    /// The partition that defines it.
    home: usize,
    /// Other partitions that get an `available_externally` copy.
    imports: u64,
}

/// The module as LLVM wrote it, kept in LLVM's own buffer rather than copied
/// out. Nothing writes to it once written, so the workers share it.
struct Bitcode(MemoryBuffer<'static>);

// SAFETY: an immutable byte buffer; LLVM frees it once, when the plan drops.
unsafe impl Send for Bitcode {}
// SAFETY: as above; every worker only reads it.
unsafe impl Sync for Bitcode {}

/// How a module is divided, shared read-only by the workers.
pub(super) struct Plan {
    /// The prepared module, which every worker parses into its own context.
    bitcode: Bitcode,
    /// Defined functions and globals, by name. A symbol not listed is kept
    /// in every partition (an unnamed constant), and the optimizer drops it
    /// where it is not used.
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

/// Defined functions with their sizes, and how many partitions they are
/// worth, or `None` when the module is too small, or too dominated by one
/// function, to gain from a split.
fn size_up<'ctx>(
    module: &Module<'ctx>,
    units: usize,
) -> Option<(Vec<(usize, FunctionValue<'ctx>)>, usize)> {
    let functions: Vec<(usize, FunctionValue<'ctx>)> = module
        .get_functions()
        .filter(|function| function.count_basic_blocks() > 0)
        .map(|function| (instruction_count(function), function))
        .collect();
    let total: usize = functions.iter().map(|(cost, _)| cost).sum();
    let largest = functions.iter().map(|&(cost, _)| cost).max().unwrap_or(0);
    let parts = units
        .min(MAX_UNITS)
        .min(functions.len())
        .min(total / MIN_PARTITION_INSTRUCTIONS);
    // The critical path is the largest function, or an even share.
    let speedup = total as f64 / largest.max(total / parts.max(1)).max(1) as f64;
    (parts >= 2 && speedup >= MIN_SPEEDUP).then_some((functions, parts))
}

/// Longest processing time first: the largest remaining function goes to
/// the least loaded partition. Names break ties, so a plan is reproducible.
fn assign(
    mut functions: Vec<(usize, FunctionValue<'_>)>,
    parts: usize,
) -> Vec<(FunctionValue<'_>, usize, usize)> {
    functions.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.get_name().cmp(b.1.get_name()))
    });
    let mut load = vec![0usize; parts];
    functions
        .into_iter()
        .map(|(cost, function)| {
            let part = (0..parts)
                .min_by_key(|&part| (load[part], part))
                .unwrap_or(0);
            load[part] += cost;
            (function, cost, part)
        })
        .collect()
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
    local: bool,
    /// A constant with no address of its own, copied where it is read.
    copied: bool,
    /// A read-only global or small function another partition may import.
    importable: bool,
    /// The owning partition, for functions.
    owner: Option<usize>,
    /// Partitions whose code refers to it.
    needed: u64,
}

/// Run the whole-module pass on an unoptimized `module` and plan its
/// optimization and code generation in at most `units` partitions.
pub(super) fn plan(
    module: &Module<'_>,
    tm: &TargetMachine,
    units: usize,
) -> Result<Option<Plan>, String> {
    if units < 2 {
        return Ok(None);
    }
    module.set_triple(&tm.get_triple());
    module.set_data_layout(&tm.get_target_data().get_data_layout());
    module
        .run_passes(WHOLE_MODULE_PASSES, tm, PassBuilderOptions::create())
        .map_err(|error| format!("LLVM whole-module optimization failed: {error}"))?;
    let Some((functions, parts)) = size_up(module, units) else {
        return Ok(None);
    };

    let mut symbols: Vec<Symbol<'_>> = Vec::new();
    for (function, cost, part) in assign(functions, parts) {
        symbols.push(Symbol {
            value: function.as_global_value(),
            local: is_local(function.get_linkage()),
            copied: false,
            importable: cost <= IMPORT_INSTRUCTIONS,
            owner: Some(part),
            needed: 1 << part,
        });
    }
    for global in module.get_globals() {
        if global.get_initializer().is_none() {
            continue;
        }
        let local = is_local(global.get_linkage());
        let constant = global.is_constant();
        symbols.push(Symbol {
            value: global,
            local,
            copied: local && constant && global.get_unnamed_address() != UnnamedAddress::None,
            importable: constant,
            owner: None,
            // The runtime may read a non-local global, defined in partition
            // 0, without any code here referring to it.
            needed: u64::from(!local),
        });
    }
    let index: HashMap<LLVMValueRef, usize> = symbols
        .iter()
        .enumerate()
        .map(|(at, symbol)| (symbol.value.as_value_ref(), at))
        .collect();
    // For each symbol, the symbols whose code or initializer refers to it.
    let referred: Vec<Vec<usize>> = symbols
        .iter()
        .map(|symbol| {
            let mut roots = Vec::new();
            referrers(symbol.value.as_value_ref(), &mut roots);
            let mut roots: Vec<usize> = roots
                .iter()
                .filter_map(|root| index.get(root).copied())
                .collect();
            roots.sort_unstable();
            roots.dedup();
            roots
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
        if symbol.copied {
            continue;
        }
        // A global lives in the first partition that needs it (0 if none).
        let home = match symbol.owner {
            Some(owner) => owner,
            None if symbol.needed == 0 => 0,
            None => symbol.needed.trailing_zeros() as usize,
        };
        let elsewhere = symbol.needed & !(1 << home);
        let imports = if symbol.importable { elsewhere } else { 0 };
        let name = if symbol.local && elsewhere != 0 {
            let name = export(symbol.value, exported.len());
            exported.push(name.clone());
            name
        } else {
            name_of(symbol.value)
        };
        places.insert(name, Place { home, imports });
    }
    Ok(Some(Plan {
        bitcode: Bitcode(module.write_bitcode_to_memory()),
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
    let module = lazy_module(&ctx, plan.bitcode.0.as_slice())?;
    let tm = target_machine()?;
    // `None`: kept as is; `Some(true)`: imported; `Some(false)`: dropped.
    let elsewhere = |value: GlobalValue<'_>| {
        let place = plan.places.get(name_of(value).as_str())?;
        (place.home != part).then_some(place.imports & (1 << part) != 0)
    };
    let mut imported = Vec::new();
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
                        imported.push(name_of(value));
                    }
                }
            }
        }
    }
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
        if let Some(function) = module.get_function(name) {
            make_available_externally(function.as_global_value());
        } else if let Some(global) = module.get_global(name) {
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

/// How many partition workers may run at once in this process, however many
/// compilations run beside each other (a test harness compiles many at once):
/// each worker holds its own copy of a module, so unbounded nesting runs out
/// of memory. A worker waits for a slot, as rustc's do for jobserver tokens.
struct Slots {
    free: std::sync::Mutex<usize>,
    released: std::sync::Condvar,
}

/// A held worker slot, given back when dropped.
struct Slot(&'static Slots);

impl Slots {
    fn new(count: usize) -> Slots {
        Slots {
            free: std::sync::Mutex::new(count),
            released: std::sync::Condvar::new(),
        }
    }

    /// Slots for running workers.
    fn global() -> &'static Slots {
        static SLOTS: std::sync::OnceLock<Slots> = std::sync::OnceLock::new();
        SLOTS.get_or_init(|| Slots::new(default_codegen_units()))
    }

    fn acquire(&'static self) -> Slot {
        let mut free = self
            .free
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while *free == 0 {
            free = self
                .released
                .wait(free)
                .unwrap_or_else(|poison| poison.into_inner());
        }
        *free -= 1;
        Slot(self)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *self
            .0
            .free
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) += 1;
        self.0.released.notify_one();
    }
}

/// Run every partition on its own thread, partition `k` to
/// `directory/part{k}.o`, and return the objects in partition order. At most
/// [`default_codegen_units`] partitions run at once in the whole process.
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
                    .spawn_scoped(scope, move || {
                        let _slot = Slots::global().acquire();
                        run_part(plan, part, object, target_machine)
                    })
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

    /// Two large functions, each with private state, sharing a global and a
    /// small helper, and reachable only through a table the runtime reads,
    /// with an argument only the runtime knows.
    fn module_ir() -> String {
        let mut ir = String::from(
            "@pa = internal global i64 0\n@pb = internal global i64 0\n\
             @shared = internal global i64 0\n\
             @table = constant [2 x ptr] [ptr @a, ptr @b]\n\
             define internal i64 @h() {\n  %v = load i64, ptr @shared\n  ret i64 %v\n}\n",
        );
        for (function, private) in [("a", "pa"), ("b", "pb")] {
            ir += &format!(
                "define internal void @{function}(i64 %in) {{\n  %x0 = load i64, ptr @{private}\n  \
                 %h = call i64 @h()\n  %s = add i64 %h, %in\n"
            );
            for step in 1..=3_000 {
                ir += &format!("  %x{step} = xor i64 %x{}, %s\n", step - 1);
            }
            ir += &format!(
                "  store i64 %x3000, ptr @{private}\n  store i64 %x3000, ptr @shared\n  ret void\n}}\n"
            );
        }
        ir
    }

    #[test]
    /// Private state stays internal beside the one function that uses it;
    /// shared state and the helper are exported, the helper copied where it
    /// is called; functions only the runtime's table names are exported.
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
        let helper = place("h");
        assert!(exported("h").is_some());
        assert_eq!(
            helper.imports,
            1 << (1 - helper.home),
            "copied to the other caller"
        );
        // The table lives in partition 0; whichever function partition 1
        // owns must be reachable from there.
        let in_one = if a == 1 { "a" } else { "b" };
        assert!(exported(in_one).is_some());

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
