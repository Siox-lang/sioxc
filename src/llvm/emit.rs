//! The inkwell emitter.

use std::cell::RefCell;
use std::collections::HashMap;

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::TargetMachine;
#[cfg(not(feature = "bitpack"))]
use inkwell::types::{AnyTypeEnum, BasicTypeEnum};
#[cfg(not(feature = "bitpack"))]
use inkwell::values::{AnyValueEnum, BasicValue};
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::IntPredicate;

use siox::ir::{Design, SignalId};

mod groups;
mod wiring;

/// LLVM's `IntegerType::MAX_INT_BITS` (from `llvm/IR/DerivedTypes.h`).
/// This is a backend capability, not a siox language/container limit.
pub(crate) const LLVM_MAX_INT_BITS: u32 = 1 << 23;

/// The signals with a pending write, and how many there are.
const STAGED: &str = "sx.process.staged";
const STAGED_COUNT: &str = "sx.process.staged.count";
/// Puts a signal among them.
const MARK: &str = "sx.process.mark";
/// Checks the number written to a ranged signal (`emit_range_check`).
pub(super) const RANGE_CHECK: &str = "sx.process.check.range";
const MARK_CHANGED: &str = "sx.process.mark.changed";

/// Whether `sx_settle` has not run since the last reset.
const SETTLE_FRESH: &str = "sx.settle.fresh";

/// Where in `GROUP_MEMBERS` the signals are that hold one value with a
/// signal, and how many.
const GROUP_FIRST: &str = "sx.signal.group.first";
const GROUP_COUNT: &str = "sx.signal.group.count";
const GROUP_MEMBERS: &str = "sx.signal.group.members";

/// Run LLVM's `-O1` pipeline before codegen. The emitter shares dominating
/// values directly; `-O1` handles the remaining folding,
/// simplification, and dead-code removal without a redundant final GVN pass.
/// The broader `-O2` pipeline added about 28% compile time to the large NVC
/// sweep without improving its measured settle throughput.
pub fn optimize_module(module: &Module, tm: &TargetMachine) -> Result<(), String> {
    // Give the optimizer the target's data layout and triple so it sizes
    // pointers, aligns, and vectorizes for the real machine.
    module.set_triple(&tm.get_triple());
    module.set_data_layout(&tm.get_target_data().get_data_layout());
    module
        .run_passes("default<O1>", tm, PassBuilderOptions::create())
        .map_err(|e| format!("LLVM optimization failed: {e}"))
}

#[cfg(all(test, feature = "bitpack"))]
mod bitpack_tests {
    use super::*;
    use siox::ir::Signal;

    #[test]
    /// The event plane uses one bit per signal, so its size tracks the signal
    /// count rather than a fixed word.
    fn events_use_one_bit_per_signal() {
        let signal = |index| Signal {
            path: format!("s{index}"),
            declaration_span: siox::diag::Span::new(siox::diag::FileId(0), 0..0),
            width: 32,
            real: false,
            integer: false,
            char: false,
            range: None,
            init: vec![0],
            enum_type: None,
        };
        let design = Design {
            signals: (0..65).map(signal).collect(),
            ..Default::default()
        };
        let llvm = emit_module_ir(&design).unwrap();
        assert!(
            llvm.contains("@event = internal global [2 x i64]"),
            "65 event flags need exactly two words:\n{llvm}"
        );
    }
}

/// Build the LLVM module for `design` and return its textual IR (`.ll`).
/// This is what `siox build --emit-llvm` prints and what golden tests diff.
pub fn emit_module_ir(design: &Design) -> Result<String, String> {
    let ctx = Context::create();
    let module = build_module(&ctx, design)?;
    Ok(module.print_to_string().to_string())
}

/// Textual LLVM of the module a test executable links, as it is handed to
/// LLVM's passes: what a testbench costs before optimization.
pub fn emit_test_module_ir(
    design: &Design,
    sources: &siox::diag::SourceMap,
    debug: bool,
) -> Result<String, String> {
    let ctx = Context::create();
    let module = build_module_guarded(&ctx, design, Some(sources), Some(sources), debug, true)?;
    Ok(module.print_to_string().to_string())
}

/// Textual LLVM with the same source DWARF as a native debug object.
pub fn emit_module_ir_with_debug(
    design: &Design,
    sources: &siox::diag::SourceMap,
) -> Result<String, String> {
    let ctx = Context::create();
    let module = build_module_with_debug(&ctx, design, Some(sources), true)?;
    Ok(module.print_to_string().to_string())
}

/// Build and verify the LLVM module for `design` in `ctx`.
pub(crate) fn build_module<'ctx>(
    ctx: &'ctx Context,
    design: &Design,
) -> Result<Module<'ctx>, String> {
    build_module_with_sources(ctx, design, None)
}

/// Build and verify a module, optionally embedding runtime diagnostic
/// locations from the compilation's retained source map.
pub(crate) fn build_module_with_sources<'ctx>(
    ctx: &'ctx Context,
    design: &Design,
    sources: Option<&siox::diag::SourceMap>,
) -> Result<Module<'ctx>, String> {
    build_module_with_debug(ctx, design, sources, false)
}

pub(crate) fn build_module_with_debug<'ctx>(
    ctx: &'ctx Context,
    design: &Design,
    sources: Option<&siox::diag::SourceMap>,
    debug: bool,
) -> Result<Module<'ctx>, String> {
    build_module_guarded(ctx, design, sources, sources, debug, false)
}

/// Build a module whose process code `guard` locates when it has no native
/// lowering. Only `sources` reaches the module itself: runtime diagnostic
/// locations, and source DWARF when `debug`.
///
/// The process runtime drives a `test_executable` through `sx_reset_test`,
/// `sx_process_*` and `sx_read_word` only, so the object ABI's `sx_settle`,
/// `sx_set`, `sx_read`, `sx_set_word` and `sx_reset` are left out.
pub(crate) fn build_module_guarded<'ctx>(
    ctx: &'ctx Context,
    design: &Design,
    guard: Option<&siox::diag::SourceMap>,
    sources: Option<&siox::diag::SourceMap>,
    debug: bool,
    test_executable: bool,
) -> Result<Module<'ctx>, String> {
    // Reject IR a backend can't compile (bad ids, Unknown, unknown widths)
    // with a clear message rather than emitting malformed LLVM (B0).
    let issues = design.validate();
    if !issues.is_empty() {
        return Err(format!(
            "cannot codegen invalid IR:\n  - {}",
            issues.join("\n  - ")
        ));
    }
    if let Some((id, signal, width)) = design.signals.iter().enumerate().find_map(|(id, signal)| {
        let width = design.signal_width(SignalId(id as u32))?;
        (width > LLVM_MAX_INT_BITS).then_some((id, signal, width))
    }) {
        return Err(format!(
            "signal `{}` (id {id}) is {width} bits wide, but this LLVM backend supports integer \
             values up to {LLVM_MAX_INT_BITS} bits",
            signal.path
        ));
    }
    if let Some((id, width)) = design
        .process_ir
        .values
        .iter()
        .enumerate()
        .filter_map(|(id, value)| value.bit_width.map(|width| (id, width)))
        .find(|(_, width)| *width > LLVM_MAX_INT_BITS)
    {
        return Err(format!(
            "process value {id} is {width} bits wide, but this LLVM backend supports integer \
             values up to {LLVM_MAX_INT_BITS} bits"
        ));
    }
    super::process::validate_metadata_widths(design)?;
    // A debugger shows a process with its own indices.
    let given = (!debug).then(|| super::process::give_indices(design));
    let design = given.as_ref().and_then(Option::as_ref).unwrap_or(design);
    if let Some((id, table)) = design
        .lookup_tables
        .iter()
        .enumerate()
        .find(|(_, table)| table.values.len() > u32::MAX as usize)
    {
        return Err(format!(
            "lookup table {id} has {} elements, but this LLVM backend supports at most {}",
            table.values.len(),
            u32::MAX
        ));
    }
    let mut cg = Codegen::new(ctx, design);
    cg.test_executable = test_executable;
    // A compiled source's process code that has no native lowering is a
    // compile error. Hand-built fixtures without sources still reach the
    // runtime's own `PROCESS_UNSUPPORTED` status, which stays transactional.
    if guard.is_some() {
        super::process::reject_unsupported_blocks(design, guard, &cg.canonical)?;
    }
    // A debugger shows a process under its own function and locals.
    let bodies = if debug {
        super::process::SharedBodies::default()
    } else {
        super::process::SharedBodies::new(design, &cg.canonical)
    };
    super::process::declare_state(ctx, &cg.module, design, &bodies);
    cg.declare();
    *cg.debug.borrow_mut() = if debug {
        Some(super::process::DebugInfo::new(
            ctx,
            &cg.module,
            sources.ok_or("DWARF requires source text")?,
            design,
        )?)
    } else {
        None
    };
    cg.build();
    let debug_info = cg.debug.borrow();
    let run = super::process::emit_metadata(
        ctx,
        &cg.module,
        design,
        sources,
        &cg.canonical,
        &bodies,
        debug_info.as_ref(),
    );
    cg.emit_wiring(&run.wires, &run.wire_entries);
    if design.outside.is_some() {
        cg.emit_deposit();
    }
    if (design.outside.as_ref()).is_some_and(|block| block.served.is_some()) {
        cg.emit_staged_reads();
    }
    cg.emit_groups(&run.bundles);
    if !test_executable {
        cg.settle();
    }
    if guard.is_some() {
        super::process::reject_unlowered_returns(&cg.module, design, &bodies, guard)?;
    }
    if let Some(debug) = debug_info.as_ref() {
        debug.finish(&cg.module, design);
    }
    if test_executable {
        for name in ["sx_set", "sx_read", "sx_set_word", "sx_reset"] {
            if let Some(function) = cg.module.get_function(name) {
                // SAFETY: nothing in the module calls the object ABI's
                // accessors; the runtime of a test executable does not either.
                unsafe { function.delete() };
            }
        }
    }
    // The debugger reads a local through its global; without it, a local
    // no activation hands on is kept in the activation.
    if !debug {
        super::process::promote_activation_locals(&cg.module, design);
    }
    super::wide::move_wide_values(ctx, &cg.module);
    super::lanes::fill_lanes(ctx, &cg.module);
    if !debug {
        let entries = run.bundles.iter().map(|entry| entry.function);
        super::direct::store_directly(ctx, &cg.module, entries);
    }
    remove_unused_internal_functions(&cg.module);
    // LLVM's own verifier — a well-formedness net beyond textual checks.
    if let Err(e) = cg.module.verify() {
        return Err(format!(
            "emitted invalid LLVM module:\n{}\n--- IR ---\n{}",
            e,
            cg.module.print_to_string()
        ));
    }
    drop(debug_info);
    Ok(cg.module)
}

/// Read a word of a signal known here where the signal lies, as
/// [`Codegen::read_word_accessor`]'s case for its shape does. LLVM does not
/// inline that reader: it finds the shape in a table, which its cost estimate
/// does not look into. In a whole module it still hoists the call out of a
/// loop, knowing that nothing there writes the internal `@cur`; in a codegen
/// unit, which shares `@cur`, each turn of the loop made the call.
#[cfg(not(feature = "bitpack"))]
pub(super) fn read_known_signals(context: &Context, module: &Module<'_>) {
    let builder = context.create_builder();
    for (reader, plane) in [
        ("sx_read_word", "cur"),
        ("sx.process.read.old", "old"),
        ("sx.process.read.event", "event"),
    ] {
        let (Some(reader), Some(plane)) = (module.get_function(reader), module.get_global(plane))
        else {
            continue;
        };
        let mut calls = Vec::new();
        let mut used = reader.as_global_value().as_pointer_value().get_first_use();
        while let Some(at) = used {
            if let AnyValueEnum::IntValue(call) = at.get_user() {
                calls.push(call);
            }
            used = at.get_next_use();
        }
        for call in calls {
            if let Some(value) = read_known_signal(&builder, plane, call) {
                call.replace_all_uses_with(value);
                call.as_instruction()
                    .expect("a call is an instruction")
                    .erase_from_basic_block();
            }
        }
    }
}

/// The `bitpack` layout's word reader is small enough for LLVM to inline.
#[cfg(feature = "bitpack")]
pub(super) fn read_known_signals(_: &Context, _: &Module<'_>) {}

/// The word that `call`, of a word reader of `plane`, gives, read in place
/// before it; `None` when the signal is known only at run time.
#[cfg(not(feature = "bitpack"))]
fn read_known_signal<'ctx>(
    builder: &Builder<'ctx>,
    plane: inkwell::values::GlobalValue<'ctx>,
    call: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let instruction = call.as_instruction()?;
    let argument = |index| Some(instruction.get_operand(index)?.value()?.into_int_value());
    let signal = argument(0)?.get_zero_extended_constant()?;
    let word = argument(1)?;
    let AnyTypeEnum::StructType(state) = plane.get_value_type() else {
        return None;
    };
    let signal = u32::try_from(signal).ok()?;
    let BasicTypeEnum::IntType(held) = state.get_field_type_at_index(signal)? else {
        return None;
    };
    builder.position_before(&instruction);
    let slot = builder
        .build_struct_gep(state, plane.as_pointer_value(), signal, "slot")
        .ok()?;
    let value = builder.build_load(held, slot, "v").ok()?.into_int_value();
    // Packed fields need not have their integer type's alignment.
    value.as_instruction()?.set_alignment(1).ok()?;
    let i64 = call.get_type();
    let words = super::words_for(held.get_bit_width());
    if words == 1 {
        let value = builder
            .build_int_z_extend_or_bit_cast(value, i64, "zx")
            .ok()?;
        let first = builder
            .build_int_compare(
                IntPredicate::EQ,
                word,
                word.get_type().const_zero(),
                "first",
            )
            .ok()?;
        let read = builder.build_select(first, value, i64.const_zero(), "word");
        return Some(read.ok()?.into_int_value());
    }
    let whole = std::num::NonZeroU32::new(words * super::ABI_WORD_BITS)?;
    let whole = value
        .get_type()
        .get_context()
        .custom_width_int_type(whole)
        .ok()?;
    let value = builder
        .build_int_z_extend_or_bit_cast(value, whole, "zx")
        .ok()?;
    let lanes = builder
        .build_bit_cast(value, i64.vec_type(words), "words")
        .ok()?;
    let lane = super::word_lane(builder, word, words)?;
    let read = builder.build_extract_element(lanes.into_vector_value(), lane, "word");
    Some(read.ok()?.into_int_value())
}

/// Delete internal functions nothing calls, until none is left: helpers
/// built ahead for every signal (masked staging, old/event word readers)
/// that no process used. Unoptimized `-g` builds compiled them all.
fn remove_unused_internal_functions(module: &Module<'_>) {
    loop {
        let unused = module
            .get_functions()
            .filter(|function| {
                function.get_linkage() == Linkage::Internal
                    && function.count_basic_blocks() > 0
                    && inkwell::values::BasicValue::get_first_use(
                        &function.as_global_value().as_pointer_value(),
                    )
                    .is_none()
            })
            .collect::<Vec<_>>();
        if unused.is_empty() {
            return;
        }
        for function in unused {
            // SAFETY: an internal function with no use is unreachable.
            unsafe { function.delete() };
        }
    }
}

/// The state of one signal: a signal known here, or whichever one of `like`'s
/// shape has the id `at` when the code runs. Code for the second is written
/// once for all signals of a shape, where code for each grew with the design.
#[derive(Clone, Copy)]
struct Slot<'ctx> {
    like: SignalId,
    at: Option<IntValue<'ctx>>,
}

impl From<SignalId> for Slot<'_> {
    fn from(like: SignalId) -> Self {
        Self { like, at: None }
    }
}

/// What wrote a signal that a commit publishes.
#[derive(Clone, Copy)]
enum Publish<'ctx> {
    /// A process.
    Staged,
    /// A wire. `woken` says whether a change is an event: the signal may have
    /// had one in this commit already.
    Wired { woken: IntValue<'ctx> },
}

struct Codegen<'ctx, 'd> {
    /// Leave out the object ABI a test executable's runtime never calls.
    test_executable: bool,
    ctx: &'ctx Context,
    module: Module<'ctx>,
    builder: Builder<'ctx>,
    design: &'d Design,
    n: u32,
    canonical: super::process::HardwareValueFacts,
    debug: RefCell<Option<super::process::DebugInfo<'ctx, 'd>>>,
    /// The signal-state layout: one field per signal, each an integer sized to
    /// the signal's width (`i8`/`i16`/`i32`/`i64`), packed. A `Bit` or `Logic`
    /// takes one byte, not eight. The `cur`/`old`/`event` globals all use
    /// it; compute stays in `i64`, so `load` zero-extends and `store` truncates.
    #[cfg(not(feature = "bitpack"))]
    state_ty: inkwell::types::StructType<'ctx>,
    /// The bit-packed layout (feature `bitpack`): `(word, shift)` per signal —
    /// many small signals share a 64-bit word. State globals are `[words x i64]`.
    #[cfg(feature = "bitpack")]
    slots: Vec<(u32, u32)>,
    #[cfg(feature = "bitpack")]
    words: u32,
    /// Dedicated one-bit-per-signal event storage.
    #[cfg(feature = "bitpack")]
    event_words: u32,
}

/// The smallest machine integer that holds `width` bits. Sub-byte widths (a
/// 1-bit `Bit`, a 4-bit `Logic`) round up to a byte — the addressable floor.
#[cfg(not(feature = "bitpack"))]
fn storage_int(ctx: &Context, width: u32) -> inkwell::types::IntType<'_> {
    match width {
        0..=8 => ctx.i8_type(),
        9..=16 => ctx.i16_type(),
        17..=32 => ctx.i32_type(),
        33..=64 => ctx.i64_type(),
        // Past one machine word LLVM still has a native integer: it legalizes
        // `iN` into word-sized pieces with the right carries and shifts, so a
        // multi-word signal needs no hand-written word juggling here. Keep the
        // exact semantic width; rounding to a power of two both wasted storage
        // and overflowed for large valid `u32` widths.
        w => ctx
            .custom_width_int_type(std::num::NonZeroU32::new(w).expect("non-zero width"))
            .expect("LLVM supports the width"),
    }
}

/// The low-`w`-bits mask (`w >= 64` → all ones).
#[cfg(feature = "bitpack")]
fn width_mask(w: u32) -> u64 {
    if w >= 64 {
        u64::MAX
    } else {
        (1u64 << w) - 1
    }
}

/// Assign each signal a `(word, shift)`. Sub-word values share a word without
/// straddling it; wider values start at a word boundary and reserve as many
/// consecutive words as their own width requires.
#[cfg(feature = "bitpack")]
pub(super) fn pack_layout(design: &Design) -> (Vec<(u32, u32)>, u32) {
    let mut slots = Vec::with_capacity(design.signals.len());
    let (mut word, mut bit) = (0u32, 0u32);
    for (id, _) in design.signals.iter().enumerate() {
        // One connected to another signal is stored there.
        if design.connected.contains_key(&(id as u32)) {
            slots.push((0, 0));
            continue;
        }
        let w = design
            .signal_width(SignalId(id as u32))
            .expect("validated signal width")
            .max(1);
        if w > 64 {
            if bit != 0 {
                word += 1;
                bit = 0;
            }
            slots.push((word, 0));
            word += w.div_ceil(64);
            continue;
        }
        if bit + w > 64 {
            word += 1;
            bit = 0;
        }
        slots.push((word, bit));
        bit += w;
    }
    let words = (word + u32::from(bit != 0)).max(1);
    for (&signal, &stored) in &design.connected {
        slots[signal as usize] = slots[stored as usize];
    }
    (slots, words)
}

impl<'ctx, 'd> Codegen<'ctx, 'd> {
    /// An emitter for `design` in `ctx`, with empty caches.
    fn new(ctx: &'ctx Context, design: &'d Design) -> Self {
        let module = ctx.create_module("design");
        #[cfg(not(feature = "bitpack"))]
        let state_ty = {
            let fields: Vec<_> = design
                .signals
                .iter()
                .enumerate()
                .map(|(id, _)| {
                    // One connected to another signal is stored there.
                    if design.connected.contains_key(&(id as u32)) {
                        return ctx.i8_type().array_type(0).into();
                    }
                    storage_int(
                        ctx,
                        design
                            .signal_width(SignalId(id as u32))
                            .expect("validated signal width"),
                    )
                    .into()
                })
                .collect();
            // A literal struct is printed in full at every GEP. Large designs
            // consequently repeated the complete signal layout hundreds of
            // thousands of times in textual LLVM IR, making an 18 KiB source
            // produce more than 500 MiB of IR and temporarily consume over a
            // GiB while LLVM formatted it. A named type has identical layout
            // and code generation, but each use is only `%sx.state`.
            let state = ctx.opaque_struct_type("sx.state");
            assert!(state.set_body(&fields, true), "fresh state type is opaque");
            state
        };
        #[cfg(feature = "bitpack")]
        let (slots, words) = pack_layout(design);
        Codegen {
            test_executable: false,
            ctx,
            module,
            builder: ctx.create_builder(),
            design,
            n: design.signals.len() as u32,
            canonical: super::process::HardwareValueFacts::new(design),
            debug: RefCell::new(None),
            #[cfg(not(feature = "bitpack"))]
            state_ty,
            #[cfg(feature = "bitpack")]
            slots,
            #[cfg(feature = "bitpack")]
            words,
            #[cfg(feature = "bitpack")]
            event_words: (design.signals.len() as u32).div_ceil(64).max(1),
        }
    }

    /// The backend ABI word. This is only for counters, packed storage, and
    /// external word accessors; logical expressions use [`Self::value_ty`].
    fn i64t(&self) -> inkwell::types::IntType<'ctx> {
        self.ctx.i64_type()
    }

    /// LLVM integer for one logical value. Width is a property of that value's
    /// type, never of the widest signal elsewhere in the design.
    fn value_ty(&self, width: u32) -> inkwell::types::IntType<'ctx> {
        self.ctx
            .custom_width_int_type(
                std::num::NonZeroU32::new(width.max(1)).expect("logical widths are non-zero"),
            )
            .expect("LLVM supports the logical width")
    }

    /// The signals with storage of their own: not those connected to another.
    fn stored_signals(&self) -> impl Iterator<Item = u32> + 'd {
        let design = self.design;
        (0..self.n).filter(move |signal| !design.connected.contains_key(signal))
    }

    /// The declared width of a signal.
    fn signal_width(&self, id: SignalId) -> u32 {
        self.design
            .signal_width(id)
            .expect("Design::validate accepted this signal layout")
    }

    /// The storage integer type of signal `id` (a field of [`Codegen::state_ty`]).
    #[cfg(not(feature = "bitpack"))]
    fn slot_ty(&self, id: SignalId) -> inkwell::types::IntType<'ctx> {
        storage_int(self.ctx, self.signal_width(id))
    }

    /// What of signal `id` is read and written in `@<arr>`: of an event the
    /// lowest byte, the first on a little-endian target. Those above it are
    /// never anything but zero.
    #[cfg(not(feature = "bitpack"))]
    fn held_ty(&self, arr: &str, id: SignalId) -> inkwell::types::IntType<'ctx> {
        if arr == "event" && cfg!(target_endian = "little") {
            return self.ctx.i8_type();
        }
        self.slot_ty(id)
    }

    /// Declare the state the rest of the module works on.
    fn declare(&self) {
        let range_error = self
            .module
            .add_global(self.ctx.i32_type(), None, "range_error");
        range_error.set_initializer(&self.ctx.i32_type().const_zero());
        range_error.set_linkage(Linkage::Internal);
        // The offending value, recorded with the id. Rebuilding the message
        // from the stored signal reports the value *after* truncation to the
        // destination width, which can land back inside the declared domain:
        // `t + step` of 10 into `integer<-8..7>` stores -6 and read
        // "`t` left its range -8..7 (it was -6)".
        let range_value = self
            .module
            .add_global(self.ctx.i64_type(), None, "range_value");
        range_value.set_initializer(&self.ctx.i64_type().const_zero());
        range_value.set_linkage(Linkage::Internal);
        // Which assignment stored it, as an index into `Design::range_sites`
        // plus one. Latched with the id under the same predicate, so the three
        // always describe one event: the signal, the value, and the line.
        let range_site = self
            .module
            .add_global(self.ctx.i32_type(), None, "range_site");
        range_site.set_initializer(&self.ctx.i32_type().const_zero());
        range_site.set_linkage(Linkage::Internal);
        let index_error = self
            .module
            .add_global(self.ctx.i32_type(), None, "index_error");
        index_error.set_initializer(&self.ctx.i32_type().const_zero());
        index_error.set_linkage(Linkage::Internal);
        let index_value = self
            .module
            .add_global(self.ctx.i64_type(), None, "index_value");
        index_value.set_initializer(&self.ctx.i64_type().const_zero());
        index_value.set_linkage(Linkage::Internal);
        // A mathematical value (`integer`, `real`) whose result left what
        // its type holds: the site (an index into `Design::arithmetic_sites`
        // plus one) and what went wrong (overflow, division by zero, or a
        // `real` that is not finite).
        for name in ["arith_error", "arith_kind"] {
            let global = self.module.add_global(self.ctx.i32_type(), None, name);
            global.set_initializer(&self.ctx.i32_type().const_zero());
            global.set_linkage(Linkage::Internal);
        }
        self.lookup_globals();
        self.state_globals();
        self.signal_tables();
        self.process_staging_globals();
    }

    fn build(&self) {
        self.accessors();
        self.process_staging();
    }

    /// Pointer to the flag recording whether a ranged-numeric check failed.
    fn range_error_ptr(&self) -> PointerValue<'ctx> {
        self.module
            .get_global("range_error")
            .expect("range error global")
            .as_pointer_value()
    }

    /// Pointer to the offending value latched by a ranged-numeric failure.
    fn range_value_ptr(&self) -> PointerValue<'ctx> {
        self.module
            .get_global("range_value")
            .expect("range value global")
            .as_pointer_value()
    }

    /// Pointer to the site identifier of a ranged-numeric failure, so the report
    /// can name the declaration.
    fn range_site_ptr(&self) -> PointerValue<'ctx> {
        self.module
            .get_global("range_site")
            .expect("range site global")
            .as_pointer_value()
    }

    /// Pointer to the flag recording whether a bounds check failed.
    fn index_error_ptr(&self) -> PointerValue<'ctx> {
        self.module
            .get_global("index_error")
            .expect("index error global")
            .as_pointer_value()
    }

    /// Pointer to the offending index latched by a bounds failure.
    fn index_value_ptr(&self) -> PointerValue<'ctx> {
        self.module
            .get_global("index_value")
            .expect("index value global")
            .as_pointer_value()
    }

    /// The storage width for a lookup table's elements: the smallest convenient
    /// integer type that holds `element_width`.
    fn lookup_storage_width(element_width: u32) -> u32 {
        element_width.next_power_of_two().max(8)
    }

    /// Materialize each design-owned constant table once. Logic tables use
    /// byte storage; the same IR node remains valid for wider future tables by
    /// selecting the next native integer width up to the IR's 64-bit value.
    fn lookup_globals(&self) {
        for (id, table) in self.design.lookup_tables.iter().enumerate() {
            let element = self.value_ty(Self::lookup_storage_width(table.element_width));
            let values = table
                .values
                .iter()
                .map(|value| element.const_int(*value, false))
                .collect::<Vec<_>>();
            let array = element.const_array(&values);
            let global = self
                .module
                .add_global(array.get_type(), None, &format!("sx.lookup.{id}"));
            global.set_initializer(&array);
            global.set_constant(true);
            global.set_linkage(Linkage::Internal);
        }
    }

    // --- state ------------------------------------------------------------

    #[cfg(not(feature = "bitpack"))]
    /// Declare the globals backing the design's signal state.
    fn state_globals(&self) {
        // Each of `cur`/`old`/`event` is one width-packed struct (see
        // `state_ty`). `snap` holds each delta's entry values, so `old` can
        // advance to them and internally-generated edges fire in the next delta
        // (cascaded event domains / derived clocks).
        for name in ["cur", "old", "event", "pending"] {
            let g = self.module.add_global(self.state_ty, None, name);
            g.set_initializer(&self.state_ty.const_zero());
            g.set_linkage(Linkage::Internal);
        }
    }

    /// Pointer to one named state array.
    fn array_ptr(&self, name: &str) -> PointerValue<'ctx> {
        self.module.get_global(name).unwrap().as_pointer_value()
    }

    /// Pointer to the field of `slot` in `@<arr>`.
    #[cfg(not(feature = "bitpack"))]
    fn slot_ptr(&self, arr: &str, slot: impl Into<Slot<'ctx>>) -> PointerValue<'ctx> {
        let slot = slot.into();
        let Some(id) = slot.at else {
            let id = self.design.stored(slot.like);
            return self
                .builder
                .build_struct_gep(self.state_ty, self.array_ptr(arr), id.0, "slot")
                .unwrap();
        };
        let offset = self.signal_word("sx.signal.offset", id);
        // SAFETY: the table holds each signal's offset in the state struct.
        unsafe {
            self.builder
                .build_in_bounds_gep(self.ctx.i8_type(), self.array_ptr(arr), &[offset], "slot")
                .unwrap()
        }
    }

    /// Pointer to word `word` (an `i32`, kept below the signal's words) of
    /// `slot` in `@<arr>`, a signal of [`super::whole_words`].
    #[cfg(not(feature = "bitpack"))]
    fn word_slot_ptr(
        &self,
        arr: &str,
        slot: Slot<'ctx>,
        word: IntValue<'ctx>,
    ) -> PointerValue<'ctx> {
        let words = super::words_for(self.signal_width(slot.like));
        // The lane is the word's place in memory, as for a bitcast.
        let lane = super::word_lane(&self.builder, word, words).expect("a signal has words");
        // SAFETY: the lane lies within the signal's own field of `@<arr>`.
        unsafe {
            self.builder
                .build_in_bounds_gep(self.i64t(), self.slot_ptr(arr, slot), &[lane], "word.ptr")
                .unwrap()
        }
    }

    /// Load `slot` from `@<arr>` as the value of its signal's width.
    #[cfg(not(feature = "bitpack"))]
    fn load(&self, arr: &str, slot: impl Into<Slot<'ctx>>) -> IntValue<'ctx> {
        let slot = slot.into();
        let held = self.load_held(arr, slot);
        self.fit(held, self.value_ty(self.signal_width(slot.like)))
    }

    /// Load all that holds `slot` in `@<arr>`: zeros are above the signal.
    #[cfg(not(feature = "bitpack"))]
    fn load_held(&self, arr: &str, slot: Slot<'ctx>) -> IntValue<'ctx> {
        // Packed fields need not have their integer type's ABI alignment.
        // Otherwise LLVM may emit an aligned SIMD access to an odd offset.
        let held = self
            .builder
            .build_load(self.held_ty(arr, slot.like), self.slot_ptr(arr, slot), "v")
            .unwrap()
            .into_int_value();
        held.as_instruction().unwrap().set_alignment(1).unwrap();
        held
    }

    /// Zero-extend or truncate `v` to `ty`. Storage, compute and ABI widths all
    /// differ once a design holds a multi-word signal, so every crossing goes
    /// through here rather than comparing against a hardcoded 64.
    fn fit(&self, v: IntValue<'ctx>, ty: inkwell::types::IntType<'ctx>) -> IntValue<'ctx> {
        let (from, to) = (v.get_type().get_bit_width(), ty.get_bit_width());
        match from.cmp(&to) {
            std::cmp::Ordering::Less => self.builder.build_int_z_extend(v, ty, "zx").unwrap(),
            std::cmp::Ordering::Greater => self.builder.build_int_truncate(v, ty, "tr").unwrap(),
            std::cmp::Ordering::Equal => v,
        }
    }

    /// Store an `i64` compute value into the width-sized `slot` in
    /// `@<arr>` (truncating; writers already mask to the signal width).
    #[cfg(not(feature = "bitpack"))]
    fn store(&self, arr: &str, slot: impl Into<Slot<'ctx>>, v: IntValue<'ctx>) {
        let slot = slot.into();
        let ty = self.held_ty(arr, slot.like);
        let v = self.fit(v, ty);
        self.builder
            .build_store(self.slot_ptr(arr, slot), v)
            .unwrap()
            .set_alignment(1)
            .unwrap();
    }

    // --- bit-packed state layout (feature `bitpack`) ----------------------

    #[cfg(feature = "bitpack")]
    /// Declare the state globals for the test-harness emitter.
    fn state_globals(&self) {
        // `cur`/`old`/`event` are each `[words x i64]`; signals share
        // words (see `pack_layout`). `snap` holds each delta's entry values so
        // `old` can advance and internally-generated edges fire next delta.
        let arr = self.i64t().array_type(self.words);
        for name in ["cur", "old", "pending"] {
            let g = self.module.add_global(arr, None, name);
            g.set_initializer(&arr.const_zero());
            g.set_linkage(Linkage::Internal);
        }
        let events = self.i64t().array_type(self.event_words);
        let g = self.module.add_global(events, None, "event");
        g.set_initializer(&events.const_zero());
        g.set_linkage(Linkage::Internal);
    }

    /// Pointer to `@<arr>`'s `word`-th `i64`.
    #[cfg(feature = "bitpack")]
    fn word_ptr(&self, arr: &str, word: IntValue<'ctx>) -> PointerValue<'ctx> {
        let i64 = self.i64t();
        let words = if arr == "event" {
            self.event_words
        } else {
            self.words
        };
        // SAFETY: every word asked for is one of the layout's.
        unsafe {
            self.builder
                .build_in_bounds_gep(
                    i64.array_type(words),
                    self.array_ptr(arr),
                    &[i64.const_zero(), word],
                    "wp",
                )
                .unwrap()
        }
    }

    /// The first word of `slot` in `@<arr>` and the bit of it the signal
    /// starts at, both `i64`.
    #[cfg(feature = "bitpack")]
    fn place(&self, arr: &str, slot: Slot<'ctx>) -> (IntValue<'ctx>, IntValue<'ctx>) {
        let i64 = self.i64t();
        let constant = |value: u32| i64.const_int(u64::from(value), false);
        let Some(id) = slot.at else {
            let id = self.design.stored(slot.like);
            let (word, shift) = if arr == "event" {
                (id.0 / 64, id.0 % 64)
            } else {
                self.slots[id.0 as usize]
            };
            return (constant(word), constant(shift));
        };
        // The table packs both as an event's place is packed in its id.
        let place = if arr == "event" {
            id
        } else {
            self.signal_word("sx.signal.place", id)
        };
        let place = self.fit(place, i64);
        let word = self
            .builder
            .build_right_shift(place, constant(6), false, "place.word")
            .unwrap();
        let shift = self
            .builder
            .build_and(place, constant(63), "place.shift")
            .unwrap();
        (word, shift)
    }

    /// The word `chunk` after `word`.
    #[cfg(feature = "bitpack")]
    fn later_word(&self, word: IntValue<'ctx>, chunk: u32) -> IntValue<'ctx> {
        if chunk == 0 {
            return word;
        }
        let chunk = self.i64t().const_int(u64::from(chunk), false);
        self.builder.build_int_add(word, chunk, "chunk").unwrap()
    }

    /// Pointer to word `word` (an `i32`, kept below the signal's words) of
    /// `slot` in `@<arr>`: a wide signal starts at a word of its own.
    #[cfg(feature = "bitpack")]
    fn word_slot_ptr(
        &self,
        arr: &str,
        slot: Slot<'ctx>,
        word: IntValue<'ctx>,
    ) -> PointerValue<'ctx> {
        let words = super::words_for(self.signal_width(slot.like));
        let last = self.ctx.i32_type().const_int(u64::from(words - 1), false);
        let inside = self
            .builder
            .build_int_compare(IntPredicate::ULE, word, last, "inside")
            .unwrap();
        let at = self
            .builder
            .build_select(inside, word, last, "at")
            .unwrap()
            .into_int_value();
        let (first, _) = self.place(arr, slot);
        let index = self
            .builder
            .build_int_add(self.fit(at, self.i64t()), first, "index")
            .unwrap();
        self.word_ptr(arr, index)
    }

    /// Load `slot`: read its word, shift its field down, mask to width.
    #[cfg(feature = "bitpack")]
    fn load(&self, arr: &str, slot: impl Into<Slot<'ctx>>) -> IntValue<'ctx> {
        let slot = slot.into();
        let (word, shift) = self.place(arr, slot);
        let w = if arr == "event" {
            1
        } else {
            self.signal_width(slot.like)
        };
        let i64 = self.i64t();
        // Its words lie side by side, as one integer of them does.
        if super::wide::in_memory(w) && cfg!(target_endian = "little") {
            let held = self
                .builder
                .build_load(self.value_ty(w), self.word_ptr(arr, word), "w")
                .unwrap()
                .into_int_value();
            held.as_instruction().unwrap().set_alignment(8).unwrap();
            return held;
        }
        if w > 64 {
            let ty = self.value_ty(w);
            let mut value = ty.const_zero();
            for chunk in 0..w.div_ceil(64) {
                let part = self
                    .builder
                    .build_load(i64, self.word_ptr(arr, self.later_word(word, chunk)), "w")
                    .unwrap()
                    .into_int_value();
                let part = self.fit(part, ty);
                let part = if chunk == 0 {
                    part
                } else {
                    self.builder
                        .build_left_shift(part, ty.const_int(u64::from(chunk) * 64, false), "sh")
                        .unwrap()
                };
                value = self.builder.build_or(value, part, "join").unwrap();
            }
            return value;
        }
        let word_val = self
            .builder
            .build_load(i64, self.word_ptr(arr, word), "w")
            .unwrap()
            .into_int_value();
        let shifted = if shift.is_null() {
            word_val
        } else {
            self.builder
                .build_right_shift(word_val, shift, false, "sh")
                .unwrap()
        };
        let field = self
            .builder
            .build_and(shifted, i64.const_int(width_mask(w), false), "fld")
            .unwrap();
        self.fit(field, self.value_ty(w))
    }

    /// Store `slot`: read-modify-write its word — clear the field bits, OR in
    /// the masked, shifted value.
    #[cfg(feature = "bitpack")]
    fn store(&self, arr: &str, slot: impl Into<Slot<'ctx>>, v: IntValue<'ctx>) {
        let slot = slot.into();
        let (word, shift) = self.place(arr, slot);
        let w = if arr == "event" {
            1
        } else {
            self.signal_width(slot.like)
        };
        let i64 = self.i64t();
        if super::wide::in_memory(w) && cfg!(target_endian = "little") {
            self.builder
                .build_store(self.word_ptr(arr, word), self.fit(v, self.value_ty(w)))
                .unwrap()
                .set_alignment(8)
                .unwrap();
            return;
        }
        if w > 64 {
            let ty = self.value_ty(w);
            let value = self.fit(v, ty);
            for chunk in 0..w.div_ceil(64) {
                let part = if chunk == 0 {
                    value
                } else {
                    self.builder
                        .build_right_shift(
                            value,
                            ty.const_int(u64::from(chunk) * 64, false),
                            false,
                            "sh",
                        )
                        .unwrap()
                };
                self.builder
                    .build_store(
                        self.word_ptr(arr, self.later_word(word, chunk)),
                        self.fit(part, i64),
                    )
                    .unwrap();
            }
            return;
        }
        let mask = i64.const_int(width_mask(w), false);
        let field = self.builder.build_and(self.fit(v, i64), mask, "m").unwrap();
        // Constants fold: a place known here builds no instruction for them.
        let (field, mask) = if shift.is_null() {
            (field, mask)
        } else {
            let up = |value, name| self.builder.build_left_shift(value, shift, name).unwrap();
            (up(field, "fsh"), up(mask, "msh"))
        };
        let keep = self.builder.build_not(mask, "keep").unwrap();
        let ptr = self.word_ptr(arr, word);
        let cur = self
            .builder
            .build_load(i64, ptr, "w")
            .unwrap()
            .into_int_value();
        let cleared = self.builder.build_and(cur, keep, "clr").unwrap();
        let next = self.builder.build_or(cleared, field, "ins").unwrap();
        self.builder.build_store(ptr, next).unwrap();
    }

    // --- tables of the signals ---------------------------------------------

    /// A table with a word for each signal, connected ones as the signal they
    /// are stored in.
    fn signal_table(
        &self,
        name: &str,
        ty: inkwell::types::IntType<'ctx>,
        entry: impl Fn(SignalId) -> IntValue<'ctx>,
    ) {
        let mut entries: Vec<_> = (0..self.n)
            .map(|signal| entry(self.design.stored(SignalId(signal))))
            .collect();
        if entries.is_empty() {
            entries.push(ty.const_zero());
        }
        let table = ty.const_array(&entries);
        let global = self.module.add_global(table.get_type(), None, name);
        global.set_initializer(&table);
        global.set_constant(true);
        global.set_linkage(Linkage::Internal);
    }

    /// The entry of signal `id` in the table `name` of `i32`s.
    fn signal_word(&self, name: &str, id: IntValue<'ctx>) -> IntValue<'ctx> {
        let table = self.module.get_global(name).expect("a signal table");
        self.word_at(table.as_pointer_value(), id)
    }

    /// What code shared by the signals of a shape looks up of the one it has:
    /// where its state lies, its width, its shape and its range.
    fn signal_tables(&self) {
        let (word, i64) = (self.ctx.i32_type(), self.i64t());
        #[cfg(feature = "bitpack")]
        self.signal_table("sx.signal.place", word, |id| {
            let (at, shift) = self.slots[id.0 as usize];
            // A state of 2^26 words is past what an object can hold.
            word.const_int(u64::from(at) << 6 | u64::from(shift), false)
        });
        #[cfg(not(feature = "bitpack"))]
        self.signal_table("sx.signal.offset", word, |id| {
            let null = self
                .ctx
                .ptr_type(inkwell::AddressSpace::default())
                .const_null();
            // SAFETY: a constant address of a field, taken from null: its offset.
            let field = unsafe {
                null.const_in_bounds_gep(
                    self.state_ty,
                    &[word.const_zero(), word.const_int(u64::from(id.0), false)],
                )
            };
            field.const_to_int(word)
        });
        self.signal_table("sx.signal.width", word, |id| {
            word.const_int(u64::from(self.signal_width(id)), false)
        });
        let shapes: HashMap<_, _> = (self.shapes().into_iter().enumerate())
            .map(|(index, like)| (self.shape(like), index as u64))
            .collect();
        self.signal_table("sx.signal.shape", word, |id| {
            word.const_int(shapes[&self.shape(id)], false)
        });
        self.group_tables();
        if self
            .design
            .signals
            .iter()
            .any(|signal| signal.range.is_some())
        {
            for (name, high) in [("sx.signal.low", false), ("sx.signal.high", true)] {
                self.signal_table(name, i64, |id| {
                    let (left, right) = self.design.signals[id.0 as usize].range.unwrap_or((0, 0));
                    let end = if high {
                        left.max(right)
                    } else {
                        left.min(right)
                    };
                    i64.const_int(end as u64, true)
                });
            }
        }
    }

    /// What decides the code that commits or reads a signal: how its state is
    /// held.
    fn shape(&self, id: SignalId) -> u32 {
        #[cfg(not(feature = "bitpack"))]
        let held = self.slot_ty(id).get_bit_width();
        // Every signal inside one word is a field of it, whatever its width.
        #[cfg(feature = "bitpack")]
        let held = match self.signal_width(id) {
            0..=super::ABI_WORD_BITS => 0,
            wide => wide,
        };
        held
    }

    /// One signal of each shape in the design, in the order of `sx.signal.shape`.
    fn shapes(&self) -> Vec<SignalId> {
        let mut seen = std::collections::HashSet::new();
        self.stored_signals()
            .map(SignalId)
            .filter(|id| seen.insert(self.shape(*id)))
            .collect()
    }

    /// Emit `body` for the shape of signal `id`, a block for each of `shapes`,
    /// and go on after.
    fn for_shape(
        &self,
        function: FunctionValue<'ctx>,
        id: IntValue<'ctx>,
        shapes: &[SignalId],
        body: impl FnMut(Slot<'ctx>),
    ) {
        let shapes: Vec<_> = shapes.iter().copied().enumerate().collect();
        self.for_shape_of(function, id, &shapes, body);
    }

    /// As `for_shape`, for an `id` that has one of these shapes, each with
    /// its place in `sx.signal.shape`.
    fn for_shape_of(
        &self,
        function: FunctionValue<'ctx>,
        id: IntValue<'ctx>,
        shapes: &[(usize, SignalId)],
        mut body: impl FnMut(Slot<'ctx>),
    ) {
        let slot = |like| Slot { like, at: Some(id) };
        if let [(_, only)] = shapes {
            return body(slot(*only));
        }
        let from = self.builder.get_insert_block().unwrap();
        let after = self.ctx.append_basic_block(function, "shape.done");
        let mut cases = Vec::new();
        for (index, like) in shapes {
            let block = self.ctx.append_basic_block(function, "shape");
            self.builder.position_at_end(block);
            body(slot(*like));
            self.builder.build_unconditional_branch(after).unwrap();
            cases.push((self.ctx.i32_type().const_int(*index as u64, false), block));
        }
        self.builder.position_at_end(from);
        let shape = self.signal_word("sx.signal.shape", id);
        self.builder.build_switch(shape, after, &cases).unwrap();
        self.builder.position_at_end(after);
    }

    // --- direct Process IR staging ---------------------------------------

    /// Allocate one byte per signal for pending-write flags, and the list of
    /// what a commit changed. A sentinel byte keeps empty designs legal
    /// without inventing an observable signal.
    fn process_staging_globals(&self) {
        let bytes = self.ctx.i8_type().array_type(self.n.max(1));
        let global = self.module.add_global(bytes, None, "sx.process.valid");
        global.set_initializer(&bytes.const_zero());
        global.set_linkage(Linkage::Internal);
        // A signal that wiring writes beside others may change twice.
        let wired = (self.canonical.wiring.all())
            .map(|id| &self.design.process_ir.processes[id.0 as usize])
            .map(|process| self.design.written_signals(process).len() as u32);
        let sources = self.n + self.design.process_ir.storages.len() as u32 + wired.sum::<u32>();
        super::process::declare_changes(self.ctx, &self.module, sources);
        // One more than can be staged: an entry is written before it counts.
        let word = self.ctx.i32_type();
        let staged = word.array_type(sources + 1);
        let global = self.module.add_global(staged, None, STAGED);
        global.set_initializer(&staged.const_zero());
        global.set_linkage(Linkage::Internal);
        let global = self.module.add_global(word, None, STAGED_COUNT);
        global.set_initializer(&word.const_zero());
        global.set_linkage(Linkage::Internal);
        self.declare_wiring();
        self.declare_groups();
    }

    /// The entry of `signal` in one of the arrays of what is staged.
    fn staged_ptr(
        &self,
        name: &str,
        element: inkwell::types::IntType<'ctx>,
        signal: IntValue<'ctx>,
    ) -> PointerValue<'ctx> {
        let array = self.module.get_global(name).expect("a staging array");
        self.element(element.into(), array.as_pointer_value(), signal)
    }

    /// The flag of a pending write to `signal`.
    fn valid_ptr(&self, signal: IntValue<'ctx>) -> PointerValue<'ctx> {
        self.staged_ptr("sx.process.valid", self.ctx.i8_type(), signal)
    }

    /// Note that `signal` has a pending write, and list it if it had none.
    fn mark_staged(&self, signal: IntValue<'ctx>) {
        let mark = self.module.get_function(MARK).expect("declared helper");
        self.builder.build_call(mark, &[signal.into()], "").unwrap();
    }

    /// Emit what [`Self::mark_staged`] calls: once, for the helpers of every
    /// width. LLVM inlines it.
    fn emit_mark(&self) {
        self.emit_mark_as(MARK, false);
        self.emit_mark_as(MARK_CHANGED, true);
    }

    /// Emit a helper that notes a pending write: always, or (`changed`) if
    /// its second parameter says the value differs or one is noted already.
    fn emit_mark_as(&self, name: &str, changed: bool) {
        let (byte, word) = (self.ctx.i8_type(), self.ctx.i32_type());
        let bit = self.ctx.bool_type();
        let ty = match changed {
            false => self.ctx.void_type().fn_type(&[word.into()], false),
            true => (self.ctx.void_type()).fn_type(&[word.into(), bit.into()], false),
        };
        let function = (self.module).add_function(name, ty, Some(Linkage::Internal));
        self.builder
            .position_at_end(self.ctx.append_basic_block(function, "entry"));
        let signal = function
            .get_nth_param(0)
            .expect("a signal")
            .into_int_value();
        let flag = self.valid_ptr(signal);
        let noted = (self.builder.build_load(byte, flag, "staged.noted"))
            .unwrap()
            .into_int_value();
        // Whether it is put on the list, and what is noted of it from now on.
        let (first, now) = match function.get_nth_param(1) {
            None => (
                self.builder
                    .build_int_compare(IntPredicate::EQ, noted, byte.const_zero(), "staged.first")
                    .unwrap(),
                byte.const_int(1, false),
            ),
            // Listed if it differs and was not: what is noted changes.
            Some(differs) => {
                let differs = (self.builder)
                    .build_int_z_extend(differs.into_int_value(), byte, "staged.differs")
                    .unwrap();
                let now = self.builder.build_or(noted, differs, "staged.now").unwrap();
                (
                    self.builder.build_xor(now, noted, "staged.new").unwrap(),
                    now,
                )
            }
        };
        self.builder.build_store(flag, now).unwrap();
        let count_pointer = self.array_ptr(STAGED_COUNT);
        let count = self.word_at(count_pointer, word.const_zero());
        let entry = self.element(word.into(), self.array_ptr(STAGED), count);
        self.builder.build_store(entry, signal).unwrap();
        let one = (self.builder.build_int_z_extend(first, word, "staged.one")).unwrap();
        let count = (self.builder.build_int_add(count, one, "staged.count")).unwrap();
        self.builder.build_store(count_pointer, count).unwrap();
        self.builder.build_return(None).unwrap();
    }

    /// Start the internal helper `name`, whose first parameter is a signal,
    /// and return the others.
    fn stage_helper(
        &self,
        name: &str,
        result: Option<inkwell::types::IntType<'ctx>>,
        parameters: &[inkwell::types::IntType<'ctx>],
        like: SignalId,
    ) -> (FunctionValue<'ctx>, Slot<'ctx>, Vec<IntValue<'ctx>>) {
        let types: Vec<_> = std::iter::once(self.ctx.i32_type())
            .chain(parameters.iter().copied())
            .map(Into::into)
            .collect();
        let ty = match result {
            Some(result) => result.fn_type(&types, false),
            None => self.ctx.void_type().fn_type(&types, false),
        };
        let function = self.module.add_function(name, ty, Some(Linkage::Internal));
        self.builder
            .position_at_end(self.ctx.append_basic_block(function, "entry"));
        let mut values = function
            .get_param_iter()
            .map(|value| value.into_int_value());
        let at = values.next();
        (function, Slot { like, at }, values.collect())
    }

    /// Emit the exact-width staging helpers called by Process IR entries and
    /// the small scheduler-facing commit/change ABI.
    ///
    /// Each process writes only `@pending`, so every process in one ready batch
    /// observes the same committed state. `sx_process_commit` then updates
    /// current, old, and event state together. The runtime owns *when* to call
    /// it; LLVM owns the representation-dependent operation itself.
    fn process_staging(&self) {
        let byte = self.ctx.i8_type();
        self.emit_mark();
        // A force has to know of each write, also of the value there is.
        let served = (self.design.outside.as_ref()).is_some_and(|block| block.served.is_some());
        let listed = |differs: IntValue<'ctx>| match served {
            true => differs.get_type().const_int(1, false),
            false => differs,
        };

        // One of each width: the signal is an argument, and where it lies is
        // looked up in the tables of the signals. A process names it as a
        // constant, and LLVM folds the tables away where it inlines the helper.
        let mut widths = std::collections::HashSet::new();
        for like in self.stored_signals().map(SignalId) {
            let width = self.signal_width(like);
            if !widths.insert(width) {
                continue;
            }
            let (word, i64) = (self.ctx.i32_type(), self.i64t());
            let value_type = self.value_ty(width);

            let name = format!("sx.process.stage.i{width}");
            let (_, slot, values) = self.stage_helper(&name, None, &[value_type], like);
            let signal = slot.at.expect("a run-time signal");
            self.store("pending", slot, values[0]);
            // The value a signal has is no transaction to publish: a commit
            // would find it unchanged. It is listed if it differs, or if a
            // write before it in this delta cycle is to be taken back.
            // Compared as it is held: above the signal are zeros, and a
            // cut to its width would be a mask LLVM cannot drop.
            #[cfg(not(feature = "bitpack"))]
            let (staged, held) = {
                let held = self.load_held("cur", slot);
                (self.fit(values[0], held.get_type()), held)
            };
            #[cfg(feature = "bitpack")]
            let (staged, held) = (values[0], self.load("cur", slot));
            let differs = self
                .builder
                .build_int_compare(IntPredicate::NE, staged, held, "staged.differs")
                .unwrap();
            let mark = self
                .module
                .get_function(MARK_CHANGED)
                .expect("declared helper");
            (self.builder)
                .build_call(mark, &[signal.into(), listed(differs).into()], "")
                .unwrap();
            self.builder.build_return(None).unwrap();

            // The same from where the value is in memory, for one that is
            // moved as such (`wide`).
            if super::wide::in_memory(width) {
                let name = super::wide::stage_from(width);
                let function = self.module.add_function(
                    &name,
                    (self.ctx.void_type()).fn_type(
                        &[word.into(), self.ctx.ptr_type(Default::default()).into()],
                        false,
                    ),
                    Some(Linkage::Internal),
                );
                self.builder
                    .position_at_end(self.ctx.append_basic_block(function, "entry"));
                let parameter = |at| function.get_nth_param(at).expect("a parameter");
                let signal = parameter(0).into_int_value();
                let from = parameter(1).into_pointer_value();
                let slot = Slot {
                    like,
                    at: Some(signal),
                };
                let differs = self.differ(self.wide_ptr("cur", slot), from, width);
                self.copy(self.wide_ptr("pending", slot), from, width);
                (self.builder)
                    .build_call(mark, &[signal.into(), listed(differs).into()], "")
                    .unwrap();
                self.builder.build_return(None).unwrap();
            }

            // One word of a wide signal at a run-time index: a write of an
            // element after the whole value is staged changes that word in
            // `pending` alone, where staging the changed value copied all of
            // it through the stack.
            if super::whole_words(width) {
                let name = format!("sx.process.stage.word.i{width}");
                let (_, slot, values) = self.stage_helper(&name, None, &[word, i64], like);
                let signal = slot.at.expect("a run-time signal");
                let pointer = self.word_slot_ptr("pending", slot, values[0]);
                self.builder
                    .build_store(pointer, values[1])
                    .unwrap()
                    .set_alignment(1)
                    .unwrap();
                self.mark_staged(signal);
                self.builder.build_return(None).unwrap();
            }
            if super::masked_words(width) {
                // Bits of one word, merged as `sx.process.stage.masked.iN`
                // merges bits of the whole: the first write of a delta
                // stages the committed value to merge into, and each write
                // then changes its word alone.
                let name = format!("sx.process.stage.word.masked.i{width}");
                let (function, slot, values) =
                    self.stage_helper(&name, None, &[word, i64, i64], like);
                let signal = slot.at.expect("a run-time signal");
                let [at, value, mask] = values[..] else {
                    unreachable!("the helper has three values");
                };
                let fill = self.ctx.append_basic_block(function, "fill");
                let patch = self.ctx.append_basic_block(function, "patch");
                let valid_pointer = self.valid_ptr(signal);
                let valid = self
                    .builder
                    .build_load(byte, valid_pointer, "process.word.valid")
                    .unwrap()
                    .into_int_value();
                let staged = self
                    .builder
                    .build_int_compare(
                        IntPredicate::NE,
                        valid,
                        byte.const_zero(),
                        "process.word.has.pending",
                    )
                    .unwrap();
                self.builder
                    .build_conditional_branch(staged, patch, fill)
                    .unwrap();
                self.builder.position_at_end(fill);
                self.store("pending", slot, self.load("cur", slot));
                self.mark_staged(signal);
                self.builder.build_unconditional_branch(patch).unwrap();
                self.builder.position_at_end(patch);
                let (pointer, [value, mask]) = self.masked_word("pending", slot, at, [value, mask]);
                let held = self
                    .builder
                    .build_load(i64, pointer, "process.word.held")
                    .unwrap();
                inkwell::values::BasicValue::as_instruction_value(&held)
                    .expect("a load")
                    .set_alignment(1)
                    .unwrap();
                let kept = self
                    .builder
                    .build_and(
                        held.into_int_value(),
                        self.builder.build_not(mask, "process.word.keep").unwrap(),
                        "process.word.kept",
                    )
                    .unwrap();
                let replaced = self
                    .builder
                    .build_and(value, mask, "process.word.replaced")
                    .unwrap();
                let merged = self
                    .builder
                    .build_or(kept, replaced, "process.word.merged")
                    .unwrap();
                self.builder
                    .build_store(pointer, merged)
                    .unwrap()
                    .set_alignment(1)
                    .unwrap();
                self.builder.build_return(None).unwrap();
            }

            // Masked staging composes scalar-subelement transactions that
            // expire at the same simulation time. Once one lane has staged a
            // write, later lanes merge into `pending`; the first lane merges
            // into the committed value. This keeps VHDL composite waveform
            // editing independent without making the C runtime understand the
            // target's concrete LLVM storage layout.
            let name = format!("sx.process.stage.masked.i{width}");
            let (_, slot, values) =
                self.stage_helper(&name, Some(value_type), &[value_type, value_type], like);
            let (value, mask) = (values[0], values[1]);
            let signal = slot.at.expect("a run-time signal");
            let valid_pointer = self.valid_ptr(signal);
            let valid = self
                .builder
                .build_load(byte, valid_pointer, "process.masked.valid")
                .unwrap()
                .into_int_value();
            let valid = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    valid,
                    byte.const_zero(),
                    "process.masked.has.pending",
                )
                .unwrap();
            let base = self
                .builder
                .build_select(
                    valid,
                    self.load("pending", slot),
                    self.load("cur", slot),
                    "process.masked.base",
                )
                .unwrap()
                .into_int_value();
            let kept = self
                .builder
                .build_and(
                    base,
                    self.builder.build_not(mask, "process.masked.keep").unwrap(),
                    "process.masked.kept",
                )
                .unwrap();
            let replaced = self
                .builder
                .build_and(value, mask, "process.masked.replaced")
                .unwrap();
            let merged = self
                .builder
                .build_or(kept, replaced, "process.masked.merged")
                .unwrap();
            self.store("pending", slot, merged);
            self.mark_staged(signal);
            self.builder.build_return(Some(&merged)).unwrap();
        }
        self.emit_range_check();

        // uint8_t sx_process_commit(void)
        let commit = self
            .module
            .add_function("sx_process_commit", byte.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(commit, "entry"));
        let word = self.ctx.i32_type();
        let none = word.const_zero();
        let change_count = self.array_ptr("sx_process_change_count");
        // Nothing changed until a staged write says so. Only what the last
        // commit changed has an event to take back: a design pays for what
        // changes in it, not for its size. `old` stays: it is the value
        // before the last change, as VHDL's `'last_value`.
        let changes = self.array_ptr("sx_process_changes");
        self.each(commit, none, self.word_at(change_count, none), |change| {
            let source = self.word_at(changes, change);
            let signals = word.const_int(u64::from(self.n), false);
            let signal = (self.builder)
                .build_int_compare(IntPredicate::ULT, source, signals, "is.signal")
                .unwrap();
            let settle = self.ctx.append_basic_block(commit, "settle");
            let settled = self.ctx.append_basic_block(commit, "settled");
            (self
                .builder
                .build_conditional_branch(signal, settle, settled))
            .unwrap();
            self.builder.position_at_end(settle);
            self.for_shape(commit, source, &self.shapes(), |slot| {
                self.store("event", slot, self.i64t().const_zero());
            });
            self.builder.build_unconditional_branch(settled).unwrap();
            self.builder.position_at_end(settled);
        });
        self.builder.build_store(change_count, none).unwrap();
        let staged_count = self.array_ptr(STAGED_COUNT);
        let staged = self.array_ptr(STAGED);
        self.each(commit, none, self.word_at(staged_count, none), |entry| {
            let signal = self.word_at(staged, entry);
            (self
                .builder
                .build_store(self.valid_ptr(signal), byte.const_zero()))
            .unwrap();
            self.commit_signal(commit, signal, Publish::Staged);
        });
        self.builder.build_store(staged_count, none).unwrap();
        self.commit_groups(commit);
        self.commit_storages_and_wiring();
        self.keep_values_whole(commit);
        let count = self
            .builder
            .build_load(word, change_count, "process.change.total")
            .unwrap()
            .into_int_value();
        let any_changed = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                count,
                word.const_zero(),
                "process.any_state_changed",
            )
            .unwrap();
        let result = self
            .builder
            .build_int_z_extend(any_changed, byte, "process.commit.result")
            .unwrap();
        self.builder.build_return(Some(&result)).unwrap();
    }

    /// Emit `sx.process.check.range(signal, value, site)`, which the write
    /// of a ranged signal calls with the number written, before it is
    /// narrowed to the signal: outside the range, it records the first such
    /// failure and stops the process, as VHDL fails at the assignment
    /// whatever is assigned after it. A process names the signal as a
    /// constant, and LLVM folds the tables away where it inlines this.
    fn emit_range_check(&self) {
        let ranged = |signal: &siox::ir::Signal| signal.range.is_some();
        if !self.design.signals.iter().any(ranged) {
            return;
        }
        let (i32, i64) = (self.ctx.i32_type(), self.i64t());
        let ty = (self.ctx.void_type()).fn_type(&[i32.into(), i64.into(), i32.into()], false);
        let function = (self.module).add_function(RANGE_CHECK, ty, Some(Linkage::Internal));
        let block = |name| self.ctx.append_basic_block(function, name);
        let (entry, outside, first, stop, done) = (
            block("entry"),
            block("outside"),
            block("first"),
            block("stop"),
            block("done"),
        );
        let parameter = |at| function.get_nth_param(at).unwrap().into_int_value();
        let (signal, value, site) = (parameter(0), parameter(1), parameter(2));
        self.builder.position_at_end(entry);
        let end = |name| {
            let table = self.module.get_global(name).expect("a signal table");
            let pointer = self.element(i64.into(), table.as_pointer_value(), signal);
            (self.builder.build_load(i64, pointer, "end"))
                .unwrap()
                .into_int_value()
        };
        let compare = |predicate, end| {
            (self
                .builder
                .build_int_compare(predicate, value, end, "past"))
            .unwrap()
        };
        let below = compare(IntPredicate::SLT, end("sx.signal.low"));
        let above = compare(IntPredicate::SGT, end("sx.signal.high"));
        let past = self.builder.build_or(below, above, "outside").unwrap();
        (self.builder.build_conditional_branch(past, outside, done)).unwrap();

        self.builder.position_at_end(outside);
        let error = (self.builder)
            .build_load(i32, self.range_error_ptr(), "error")
            .unwrap()
            .into_int_value();
        let none = (self.builder)
            .build_int_compare(IntPredicate::EQ, error, i32.const_zero(), "none")
            .unwrap();
        (self.builder.build_conditional_branch(none, first, stop)).unwrap();

        self.builder.position_at_end(first);
        let one = i32.const_int(1, false);
        let id = self.builder.build_int_add(signal, one, "id").unwrap();
        for (pointer, recorded) in [
            (self.range_error_ptr(), id),
            (self.range_value_ptr(), value),
            (self.range_site_ptr(), site),
        ] {
            self.builder.build_store(pointer, recorded).unwrap();
        }
        self.builder.build_unconditional_branch(stop).unwrap();

        self.builder.position_at_end(stop);
        let stopped = super::process::process_stop(&self.module);
        self.builder.build_store(stopped, one).unwrap();
        self.builder.build_unconditional_branch(done).unwrap();

        self.builder.position_at_end(done);
        self.builder.build_return(None).unwrap();
    }

    /// `void sx_deposit(i32 signal, ptr words)`: stage a value from outside for
    /// the next commit, as a process does. The words are those that
    /// `sx_read_word` gives, the lowest first.
    fn emit_deposit(&self) {
        let word = self.ctx.i32_type();
        let pointer = self.ctx.ptr_type(Default::default());
        let ty = (self.ctx.void_type()).fn_type(&[word.into(), pointer.into()], false);
        let function = self.module.add_function("sx_deposit", ty, None);
        let entry = self.ctx.append_basic_block(function, "entry");
        self.builder.position_at_end(entry);
        self.builder.unset_current_debug_location();
        let parameter = |at| function.get_nth_param(at).expect("a parameter");
        let signal = parameter(0).into_int_value();
        let words = parameter(1).into_pointer_value();
        // Signals of other widths may be held alike, so by width and not by
        // shape: a block for each, and which one from the signal.
        let done = self.ctx.append_basic_block(function, "done");
        let mut blocks = std::collections::BTreeMap::new();
        let mut cases = Vec::new();
        for id in self.stored_signals() {
            let width = self.signal_width(SignalId(id));
            let block = *(blocks.entry(width))
                .or_insert_with(|| self.ctx.append_basic_block(function, "width"));
            cases.push((word.const_int(u64::from(id), false), block));
        }
        self.builder.build_switch(signal, done, &cases).unwrap();
        for (width, block) in blocks {
            self.builder.position_at_end(block);
            let bits = std::num::NonZeroU32::new(width.max(1).div_ceil(64) * 64);
            let held = (self.ctx)
                .custom_width_int_type(bits.expect("some bits"))
                .expect("a width LLVM has");
            let value = self.builder.build_load(held, words, "value").unwrap();
            let value = value.into_int_value();
            (value.as_instruction().expect("a load"))
                .set_alignment(8)
                .unwrap();
            let value = self.fit(value, self.value_ty(width));
            let value = self.mask_to_width(value, width, self.value_ty(width));
            let stage = (self.module)
                .get_function(&format!("sx.process.stage.i{width}"))
                .expect("a staging helper for each width");
            (self.builder)
                .build_call(stage, &[signal.into(), value.into()], "")
                .unwrap();
            self.builder.build_unconditional_branch(done).unwrap();
        }
        self.builder.position_at_end(done);
        self.builder.build_return(None).unwrap();
    }

    /// What a force looks at: `sx_staged(signal)`, whether something is staged
    /// for the next commit, and `sx_staged_word(signal, word)`, that value.
    fn emit_staged_reads(&self) {
        let byte = self.ctx.i8_type();
        let ty = byte.fn_type(&[self.ctx.i32_type().into()], false);
        let function = self.module.add_function("sx_staged", ty, None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(function, "entry"));
        self.builder.unset_current_debug_location();
        let signal = function.get_first_param().expect("a signal");
        let staged = self.valid_ptr(signal.into_int_value());
        let staged = self.builder.build_load(byte, staged, "staged").unwrap();
        self.builder.build_return(Some(&staged)).unwrap();
        self.read_word_accessor("sx_staged_word", "pending", None);
    }

    /// Publish what was staged for `signal`, and record whether it changed.
    fn commit_signal(
        &self,
        commit: FunctionValue<'ctx>,
        signal: IntValue<'ctx>,
        by: Publish<'ctx>,
    ) {
        self.for_shape(commit, signal, &self.shapes(), |slot| {
            let changed = self.advance("cur", slot, "pending");
            if self.debug.borrow().is_some() {
                self.when(changed, || self.show_signal(slot));
            }
            // Event is one bit regardless of the signal's packed width.
            let event = match by {
                Publish::Staged => self.zext(changed),
                Publish::Wired { woken } => {
                    // The value a signal starts with is also its value
                    // before, until it changes.
                    let start = self.builder.build_not(woken, "start").unwrap();
                    self.settle_old(slot, start);
                    let event = self.builder.build_and(changed, woken, "event").unwrap();
                    let before = self.fit(self.load("event", slot), self.i64t());
                    (self.builder.build_or(before, self.zext(event), "event")).unwrap()
                }
            };
            self.store("event", slot, event);
            super::process::record_change(self.ctx, &self.module, &self.builder, signal, changed);
        });
    }

    /// Have a debugger shown the value that `slot` was given.
    fn show_signal(&self, slot: Slot<'ctx>) {
        if let Some(mark) = self.module.get_function(super::process::MARK) {
            let like = self.design.stored(slot.like).0;
            let id = slot
                .at
                .unwrap_or_else(|| self.ctx.i32_type().const_int(u64::from(like), false));
            self.builder.build_call(mark, &[id.into()], "").unwrap();
        }
    }

    /// The signals that hold one value with each signal: the companion of a
    /// vector's codes with its value plane, and all a payload enum is held
    /// in. Such a value has one value before, so what did not change with
    /// the rest has its present value there.
    fn value_groups(&self) -> Vec<Vec<u32>> {
        let design = self.design;
        let stored = |signal: u32| design.stored(SignalId(signal)).0;
        let mut root: Vec<u32> = (0..self.n).collect();
        fn find(root: &mut [u32], mut at: u32) -> u32 {
            while root[at as usize] != at {
                root[at as usize] = root[root[at as usize] as usize];
                at = root[at as usize];
            }
            at
        }
        let mut join = |a: u32, b: u32| {
            let (a, b) = (find(&mut root, stored(a)), find(&mut root, stored(b)));
            root[a.max(b) as usize] = a.min(b);
        };
        for (&signal, &companion) in &design.meta_of {
            if signal < self.n && companion < self.n {
                join(signal, companion);
            }
        }
        // The outermost payload enum a signal is in, by its name.
        let mut enums: HashMap<&str, u32> = HashMap::new();
        for signal in 0..self.n {
            let path = design.signals[signal as usize].path.as_str();
            let ends = (path.match_indices(['.', '[', '$']).map(|(at, _)| at)).chain([path.len()]);
            let held = (ends.map(|end| &path[..end])).find(|name| {
                design
                    .source_layouts
                    .get(*name)
                    .is_some_and(|l| l.is_overlay())
            });
            if let Some(name) = held {
                let first = *enums.entry(name).or_insert(signal);
                join(first, signal);
            }
        }
        let mut members: HashMap<u32, Vec<u32>> = HashMap::new();
        for signal in self.stored_signals() {
            members
                .entry(find(&mut root, signal))
                .or_default()
                .push(signal);
        }
        let mut groups = vec![Vec::new(); self.n as usize];
        for group in members.into_values().filter(|group| group.len() > 1) {
            for &signal in &group {
                groups[signal as usize] = (group.iter().copied())
                    .filter(|other| *other != signal)
                    .collect();
            }
        }
        groups
    }

    /// The tables of `value_groups`, if the design has such a value.
    fn group_tables(&self) {
        let groups = self.value_groups();
        if groups.iter().all(Vec::is_empty) {
            return;
        }
        let word = self.ctx.i32_type();
        let constant = |value: usize| word.const_int(value as u64, false);
        let mut first = vec![0; groups.len()];
        let mut members = Vec::new();
        for (signal, group) in groups.iter().enumerate() {
            first[signal] = members.len();
            members.extend(group.iter().map(|member| constant(*member as usize)));
        }
        self.signal_table(GROUP_FIRST, word, |id| constant(first[id.0 as usize]));
        self.signal_table(GROUP_COUNT, word, |id| {
            constant(groups[id.0 as usize].len())
        });
        let table = word.const_array(&members);
        let global = self
            .module
            .add_global(table.get_type(), None, GROUP_MEMBERS);
        global.set_initializer(&table);
        global.set_constant(true);
        global.set_linkage(Linkage::Internal);
    }

    /// For each signal the commit changed that holds a value with others:
    /// give those that did not change with it their present value as the
    /// value before, so that the value before is one the whole had.
    fn keep_values_whole(&self, function: FunctionValue<'ctx>) {
        let Some(members) = self.module.get_global(GROUP_MEMBERS) else {
            return;
        };
        // Only the shapes such a signal has.
        let held: std::collections::HashSet<_> = (self.value_groups().iter().enumerate())
            .filter(|(_, group)| !group.is_empty())
            .map(|(signal, _)| self.shape(SignalId(signal as u32)))
            .collect();
        let shapes: Vec<_> = (self.shapes().into_iter().enumerate())
            .filter(|(_, like)| held.contains(&self.shape(*like)))
            .collect();
        let word = self.ctx.i32_type();
        let none = word.const_zero();
        let count = self.word_at(self.array_ptr("sx_process_change_count"), none);
        let changes = self.array_ptr("sx_process_changes");
        self.each(function, none, count, |change| {
            let source = self.word_at(changes, change);
            // A storage of a test is listed as well, past the signals.
            let signals = word.const_int(u64::from(self.n), false);
            let signal = (self.builder)
                .build_int_compare(IntPredicate::ULT, source, signals, "is.signal")
                .unwrap();
            let held = self.ctx.append_basic_block(function, "held");
            let after = self.ctx.append_basic_block(function, "held.done");
            (self.builder.build_conditional_branch(signal, held, after)).unwrap();
            self.builder.position_at_end(held);
            let first = self.signal_word(GROUP_FIRST, source);
            let end = (self.builder)
                .build_int_add(first, self.signal_word(GROUP_COUNT, source), "end")
                .unwrap();
            self.each(function, first, end, |at| {
                let member = self.word_at(members.as_pointer_value(), at);
                self.for_shape_of(function, member, &shapes, |slot| {
                    let event = self.load("event", slot);
                    let quiet = (self.builder)
                        .build_int_compare(
                            IntPredicate::EQ,
                            event,
                            event.get_type().const_zero(),
                            "quiet",
                        )
                        .unwrap();
                    self.settle_old(slot, quiet);
                });
            });
            self.builder.build_unconditional_branch(after).unwrap();
            self.builder.position_at_end(after);
        });
    }

    /// Give `slot` its present value as the value before, if `quiet`.
    fn settle_old(&self, slot: Slot<'ctx>, quiet: IntValue<'ctx>) {
        #[cfg(feature = "bitpack")]
        if let (0, Some(id)) = (self.shape(slot.like), slot.at) {
            let i64 = self.i64t();
            let (word, _) = self.place("old", slot);
            let mask = self.field_mask(slot, id);
            let read = |arr| {
                (self.builder)
                    .build_load(i64, self.word_ptr(arr, word), "w")
                    .unwrap()
                    .into_int_value()
            };
            let (before, present) = (read("old"), read("cur"));
            let taken = (self.builder)
                .build_select(quiet, mask, i64.const_zero(), "taken")
                .unwrap()
                .into_int_value();
            let moved = self.builder.build_xor(before, present, "moved").unwrap();
            let moved = self.builder.build_and(moved, taken, "moved").unwrap();
            let before = self.builder.build_xor(before, moved, "old").unwrap();
            (self.builder)
                .build_store(self.word_ptr("old", word), before)
                .unwrap();
            return;
        }
        let width = self.signal_width(slot.like);
        if super::wide::in_memory(width) {
            let [old, cur] = ["old", "cur"].map(|arr| self.wide_ptr(arr, slot));
            return self.when(quiet, || self.copy(old, cur, width));
        }
        #[cfg(not(feature = "bitpack"))]
        let read = |arr| self.load_held(arr, slot);
        #[cfg(feature = "bitpack")]
        let read = |arr| self.load(arr, slot);
        let before = (self.builder)
            .build_select(quiet, read("cur"), read("old"), "old")
            .unwrap()
            .into_int_value();
        self.store("old", slot, before);
    }

    /// The bits of its word that the run-time signal `id` of `slot` has.
    #[cfg(feature = "bitpack")]
    fn field_mask(&self, slot: Slot<'ctx>, id: IntValue<'ctx>) -> IntValue<'ctx> {
        let i64 = self.i64t();
        let (_, shift) = self.place("cur", slot);
        let width = self.fit(self.signal_word("sx.signal.width", id), i64);
        let past = i64.const_int(u64::from(super::ABI_WORD_BITS), false);
        let unused = self.builder.build_int_sub(past, width, "unused").unwrap();
        let field = (self.builder)
            .build_right_shift(i64.const_all_ones(), unused, false, "field")
            .unwrap();
        self.builder.build_left_shift(field, shift, "mask").unwrap()
    }

    /// Give `slot` in the plane `to` its value in `from`, and if that is
    /// another, in `old` what `to` held: the value before the last change.
    /// Whether it is another. The slot may be narrower or wider than the
    /// signal that stands for its shape.
    fn advance(&self, to: &str, slot: Slot<'ctx>, from: &str) -> IntValue<'ctx> {
        // A field of a word is told apart by its mask alone, so that signals
        // of every width in one word share this.
        #[cfg(feature = "bitpack")]
        if let (0, Some(id)) = (self.shape(slot.like), slot.at) {
            let i64 = self.i64t();
            let (word, _) = self.place(to, slot);
            let mask = self.field_mask(slot, id);
            let pointer = self.word_ptr(to, word);
            let read = |pointer| {
                self.builder
                    .build_load(i64, pointer, "w")
                    .unwrap()
                    .into_int_value()
            };
            let previous = read(pointer);
            let next = read(self.word_ptr(from, word));
            let differs = self.builder.build_xor(previous, next, "differs").unwrap();
            let differs = self.builder.build_and(differs, mask, "differs").unwrap();
            let next = self.builder.build_xor(previous, differs, "next").unwrap();
            self.builder.build_store(pointer, next).unwrap();
            let changed = self
                .builder
                .build_int_compare(
                    IntPredicate::NE,
                    differs,
                    i64.const_zero(),
                    "process.changed",
                )
                .unwrap();
            // The whole field of `old`, not only the bits that differ.
            let pointer = self.word_ptr("old", word);
            let before = read(pointer);
            let taken = (self.builder)
                .build_select(changed, mask, i64.const_zero(), "taken")
                .unwrap()
                .into_int_value();
            let moved = self.builder.build_xor(before, previous, "moved").unwrap();
            let moved = self.builder.build_and(moved, taken, "moved").unwrap();
            let before = self.builder.build_xor(before, moved, "old").unwrap();
            self.builder.build_store(pointer, before).unwrap();
            return changed;
        }
        let width = self.signal_width(slot.like);
        if super::wide::in_memory(width) {
            let [to, from, old] = [to, from, "old"].map(|arr| self.wide_ptr(arr, slot));
            let changed = self.differ(to, from, width);
            self.when(changed, || {
                self.copy(old, to, width);
                self.copy(to, from, width);
            });
            return changed;
        }
        // All that holds the signal, as signals of several widths are held so.
        #[cfg(not(feature = "bitpack"))]
        let read = |arr| self.load_held(arr, slot);
        #[cfg(feature = "bitpack")]
        let read = |arr| self.load(arr, slot);
        let (previous, next) = (read(to), read(from));
        let changed = self
            .builder
            .build_int_compare(IntPredicate::NE, previous, next, "process.changed")
            .unwrap();
        self.store(to, slot, next);
        let before = (self.builder)
            .build_select(changed, previous, read("old"), "old")
            .unwrap()
            .into_int_value();
        self.store("old", slot, before);
        changed
    }

    /// Where word `word` of `slot` in `@<arr>` is, a signal of
    /// [`super::masked_words`], and `bits` of it there. A last word that is
    /// not whole is the last eight bytes, which hold its bits further up.
    fn masked_word(
        &self,
        arr: &str,
        slot: Slot<'ctx>,
        word: IntValue<'ctx>,
        bits: [IntValue<'ctx>; 2],
    ) -> (PointerValue<'ctx>, [IntValue<'ctx>; 2]) {
        let width = self.signal_width(slot.like);
        if super::whole_words(width) {
            return (self.word_slot_ptr(arr, slot, word), bits);
        }
        let i64 = self.i64t();
        let eight = i64.const_int(8, false);
        let end = self.wide_bytes(width).const_sub(eight);
        let byte = self.fit(word, i64);
        let byte = self.builder.build_int_mul(byte, eight, "byte").unwrap();
        let inside = self
            .builder
            .build_int_compare(IntPredicate::ULE, byte, end, "inside")
            .unwrap();
        let at = self
            .builder
            .build_select(inside, byte, end, "at")
            .unwrap()
            .into_int_value();
        let before = self.builder.build_int_sub(byte, at, "before").unwrap();
        let up = self.builder.build_int_mul(before, eight, "up").unwrap();
        // SAFETY: the eight bytes from there on lie within the signal's own.
        let pointer = unsafe {
            self.builder
                .build_in_bounds_gep(
                    self.ctx.i8_type(),
                    self.wide_ptr(arr, slot),
                    &[at],
                    "word.ptr",
                )
                .unwrap()
        };
        let bits = bits.map(|bits| self.builder.build_left_shift(bits, up, "bits").unwrap());
        (pointer, bits)
    }

    /// Where all of a wide `slot` is in `@<arr>`.
    fn wide_ptr(&self, arr: &str, slot: Slot<'ctx>) -> PointerValue<'ctx> {
        #[cfg(not(feature = "bitpack"))]
        return self.slot_ptr(arr, slot);
        // It starts at a word of its own.
        #[cfg(feature = "bitpack")]
        self.word_ptr(arr, self.place(arr, slot).0)
    }

    /// The bytes of a wide signal of `width` bits.
    fn wide_bytes(&self, width: u32) -> IntValue<'ctx> {
        self.i64t().const_int(u64::from(width.div_ceil(8)), false)
    }

    /// Copy a wide signal of `width` bits.
    fn copy(&self, to: PointerValue<'ctx>, from: PointerValue<'ctx>, width: u32) {
        self.builder
            .build_memcpy(to, 1, from, 1, self.wide_bytes(width))
            .unwrap();
    }

    /// Whether two places hold different values of `width` bits.
    fn differ(
        &self,
        one: PointerValue<'ctx>,
        other: PointerValue<'ctx>,
        width: u32,
    ) -> IntValue<'ctx> {
        super::wide::compare_memory(
            self.ctx,
            &self.module,
            &self.builder,
            [one, other],
            self.wide_bytes(width),
            IntPredicate::NE,
        )
    }

    /// Emit `body` for where `condition` holds, and go on after.
    fn when(&self, condition: IntValue<'ctx>, body: impl FnOnce()) {
        let function = (self.builder.get_insert_block())
            .and_then(|block| block.get_parent())
            .expect("within a function");
        let [then, after] =
            ["when", "when.done"].map(|name| self.ctx.append_basic_block(function, name));
        self.builder
            .build_conditional_branch(condition, then, after)
            .unwrap();
        self.builder.position_at_end(then);
        body();
        self.builder.build_unconditional_branch(after).unwrap();
        self.builder.position_at_end(after);
    }

    /// Call the integer intrinsic `name` on `value`.
    fn intrinsic(
        &self,
        name: &str,
        value: IntValue<'ctx>,
        others: &[IntValue<'ctx>],
    ) -> IntValue<'ctx> {
        let function = inkwell::intrinsics::Intrinsic::find(name)
            .and_then(|found| found.get_declaration(&self.module, &[value.get_type().into()]))
            .expect("an LLVM intrinsic");
        let arguments: Vec<_> = std::iter::once(&value)
            .chain(others)
            .map(|value| (*value).into())
            .collect();
        match self
            .builder
            .build_call(function, &arguments, "bits")
            .unwrap()
            .try_as_basic_value()
        {
            inkwell::values::ValueKind::Basic(value) => value.into_int_value(),
            _ => unreachable!("the intrinsic has a value"),
        }
    }

    // --- accessors: sx_set / sx_read / sx_reset ---------------------------

    /// Latch a ranged-numeric failure: record the offending value and its site,
    /// but only on the control-flow path that actually evaluated the write.
    fn record_range_value(
        &self,
        target: SignalId,
        value: IntValue<'ctx>,
        active: Option<IntValue<'ctx>>,
        site: u32,
    ) {
        let Some((lo, hi)) = self.design.signals[target.0 as usize].range else {
            return;
        };
        let ty = value.get_type();
        let lo = ty.const_int(lo as u64, true);
        let hi = ty.const_int(hi as u64, true);
        let below = self
            .builder
            .build_int_compare(IntPredicate::SLT, value, lo, "rlo")
            .unwrap();
        let above = self
            .builder
            .build_int_compare(IntPredicate::SGT, value, hi, "rhi")
            .unwrap();
        let mut violation = self.builder.build_or(below, above, "rbad").unwrap();
        if let Some(active) = active {
            violation = self
                .builder
                .build_and(active, violation, "ractive")
                .unwrap();
        }
        let i32 = self.ctx.i32_type();
        let previous = self
            .builder
            .build_load(i32, self.range_error_ptr(), "rprev")
            .unwrap()
            .into_int_value();
        let empty = self
            .builder
            .build_int_compare(IntPredicate::EQ, previous, i32.const_zero(), "rempty")
            .unwrap();
        let record = self.builder.build_and(empty, violation, "rrecord").unwrap();
        let id = i32.const_int(u64::from(target.0) + 1, false);
        let next = self
            .builder
            .build_select(record, id, previous, "rnext")
            .unwrap()
            .into_int_value();
        self.builder
            .build_store(self.range_error_ptr(), next)
            .unwrap();
        // The site rides the same `record` predicate as the id above, so a
        // later violation cannot repoint an already-reported failure at its
        // own line.
        let site = i32.const_int(u64::from(site), false);
        let previous_site = self
            .builder
            .build_load(i32, self.range_site_ptr(), "rsprev")
            .unwrap()
            .into_int_value();
        let next_site = self
            .builder
            .build_select(record, site, previous_site, "rsnext")
            .unwrap()
            .into_int_value();
        self.builder
            .build_store(self.range_site_ptr(), next_site)
            .unwrap();
        // Keep the value that actually broke the domain, before `fit` narrows
        // it to the destination width.
        let i64_ty = self.ctx.i64_type();
        let offending = self
            .builder
            .build_int_s_extend_or_bit_cast(value, i64_ty, "roff")
            .unwrap();
        let kept = self
            .builder
            .build_load(i64_ty, self.range_value_ptr(), "rvprev")
            .unwrap()
            .into_int_value();
        let stored = self
            .builder
            .build_select(record, offending, kept, "rvnext")
            .unwrap()
            .into_int_value();
        self.builder
            .build_store(self.range_value_ptr(), stored)
            .unwrap();
    }

    /// A constant with the initial value of every signal, held as `cur` is.
    fn initial_state(&self) -> PointerValue<'ctx> {
        #[cfg(not(feature = "bitpack"))]
        let image = {
            let initial = |id: u32| {
                self.value_ty(self.signal_width(SignalId(id)))
                    .const_int_arbitrary_precision(&self.design.signals[id as usize].init)
            };
            let fields: Vec<inkwell::values::BasicValueEnum> = (0..self.n)
                .map(|id| match self.design.connected.contains_key(&id) {
                    true => self.ctx.i8_type().const_array(&[]).into(),
                    // Constants fold: no instruction is built.
                    false => self.fit(initial(id), self.slot_ty(SignalId(id))).into(),
                })
                .collect();
            self.state_ty.const_named_struct(&fields)
        };
        #[cfg(feature = "bitpack")]
        let image = {
            let mut words = vec![0u64; self.words as usize];
            for id in self.stored_signals() {
                let width = self.signal_width(SignalId(id));
                let (word, shift) = self.slots[id as usize];
                let held = &self.design.signals[id as usize].init;
                for chunk in 0..super::words_for(width) {
                    let bits = held.get(chunk as usize).copied().unwrap_or(0);
                    let own = width_mask(width - chunk * super::ABI_WORD_BITS);
                    words[(word + chunk) as usize] |= (bits & own) << shift;
                }
            }
            let words: Vec<_> = (words.into_iter())
                .map(|word| self.i64t().const_int(word, false))
                .collect();
            self.i64t().const_array(&words)
        };
        let global = self
            .module
            .add_global(image.get_type(), None, "sx.signal.initial");
        global.set_initializer(&image);
        global.set_constant(true);
        global.set_linkage(Linkage::Internal);
        global.as_pointer_value()
    }

    /// Emit the `sx_*` accessor functions that make up the design ABI.
    fn accessors(&self) {
        // The compute type follows the design's widest signal, but the ABI
        // must not: `sx_set`/`sx_read` are declared `u64` on the Rust side.
        // Multi-word values cross the boundary a word at a time through
        // `sx_set_word`/`sx_read_word` instead.
        let i64 = self.ctx.i64_type();
        let i8 = self.ctx.i8_type();
        let i32 = self.ctx.i32_type();
        let void = self.ctx.void_type();

        // void sx_reset_test(i32 root): signals take their declared initial
        // values (VHDL-style), events clear, and only the selected test root's
        // persistent inputs are published. The no-argument public reset below
        // keeps the general design ABI by selecting every root.
        let f = self
            .module
            .add_function("sx_reset_test", void.fn_type(&[i32.into()], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        self.builder
            .build_store(self.range_error_ptr(), i32.const_zero())
            .unwrap();
        self.builder
            .build_store(self.range_value_ptr(), self.ctx.i64_type().const_zero())
            .unwrap();
        self.builder
            .build_store(self.range_site_ptr(), i32.const_zero())
            .unwrap();
        self.builder
            .build_store(self.index_error_ptr(), i32.const_zero())
            .unwrap();
        self.builder
            .build_store(self.index_value_ptr(), i64.const_zero())
            .unwrap();
        // A test's arithmetic failure is its own: it leaked into the next.
        for name in ["arith_error", "arith_kind"] {
            if let Some(global) = self.module.get_global(name) {
                self.builder
                    .build_store(global.as_pointer_value(), i32.const_zero())
                    .unwrap();
            }
        }
        // Every plane at once, from an image of the initial values: a store
        // for each signal made this the longest function of a large design.
        let image = self.initial_state();
        for (name, initial) in [
            ("cur", true),
            ("old", true),
            ("event", false),
            // What `sx_settle` last saw, for a signal nothing has staged.
            ("pending", true),
            ("sx.process.valid", false),
            (STAGED_COUNT, false),
        ] {
            let plane = self.module.get_global(name).expect("declared state");
            let size = plane.get_value_type().size_of().expect("sized state");
            let pointer = plane.as_pointer_value();
            if initial {
                self.builder
                    .build_memcpy(pointer, 1, image, 1, size)
                    .unwrap();
            } else {
                self.builder
                    .build_memset(pointer, 1, i8.const_zero(), size)
                    .unwrap();
            }
        }
        if let Some(mark) = self.module.get_function(super::process::MARK_ALL) {
            self.builder.build_call(mark, &[], "").unwrap();
        }
        self.builder
            .build_call(
                self.module
                    .get_function("sx.process.reset")
                    .expect("process reset declaration"),
                &[f.get_first_param().expect("reset root").into()],
                "",
            )
            .unwrap();
        self.reset_wiring(f.get_first_param().expect("reset root").into_int_value());
        self.builder.build_return(None).unwrap();

        // void sx_process_start(void): what the signals hold once the
        // declarations of a test have run is what they start with, which is
        // also their value before until they change (`'last_value`). A
        // commit took a declared value of a test on to the design as a
        // change of the signal it is connected to.
        let start = self
            .module
            .add_function("sx_process_start", void.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(start, "e"));
        let old = self.module.get_global("old").expect("declared state");
        let cur = self.module.get_global("cur").expect("declared state");
        let size = old.get_value_type().size_of().expect("sized state");
        self.builder
            .build_memcpy(old.as_pointer_value(), 1, cur.as_pointer_value(), 1, size)
            .unwrap();
        self.builder.build_return(None).unwrap();

        // void sx_reset(void): reset every process-storage root for external
        // ABI consumers that are not running one test descriptor.
        let reset = self
            .module
            .add_function("sx_reset", void.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(reset, "e"));
        if !self.test_executable {
            let fresh = self.module.add_global(i8, None, SETTLE_FRESH);
            fresh.set_initializer(&i8.const_int(1, false));
            fresh.set_linkage(Linkage::Internal);
            self.builder
                .build_store(fresh.as_pointer_value(), i8.const_int(1, false))
                .unwrap();
        }
        self.builder
            .build_call(f, &[i32.const_all_ones().into()], "")
            .unwrap();
        self.builder.build_return(None).unwrap();

        // i32 sx_range_error(void): zero, or one plus the first ranged signal
        // whose pre-truncation value left its declared domain.
        let f = self
            .module
            .add_function("sx_range_error", i32.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let error = self
            .builder
            .build_load(i32, self.range_error_ptr(), "range")
            .unwrap()
            .into_int_value();
        self.builder.build_return(Some(&error)).unwrap();

        // i64 sx_range_value(void): the value that broke the domain, as it was
        // before truncation to the destination width.
        let f = self
            .module
            .add_function("sx_range_value", i64.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let kept = self
            .builder
            .build_load(i64, self.range_value_ptr(), "rvalue")
            .unwrap()
            .into_int_value();
        self.builder.build_return(Some(&kept)).unwrap();

        // i32 sx_range_site(void): zero, or one plus the index in
        // `Design::range_sites` of the assignment that stored the bad value.
        let f = self
            .module
            .add_function("sx_range_site", i32.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let site = self
            .builder
            .build_load(i32, self.range_site_ptr(), "rsite")
            .unwrap()
            .into_int_value();
        self.builder.build_return(Some(&site)).unwrap();

        // i32 sx_index_error(void): zero, or one plus the index in
        // `Design::index_sites` for the first active invalid access.
        let f = self
            .module
            .add_function("sx_index_error", i32.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let error = self
            .builder
            .build_load(i32, self.index_error_ptr(), "index")
            .unwrap()
            .into_int_value();
        self.builder.build_return(Some(&error)).unwrap();

        // i64 sx_index_value(void): the offending runtime index.
        let f = self
            .module
            .add_function("sx_index_value", i64.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let value = self
            .builder
            .build_load(i64, self.index_value_ptr(), "ivalue")
            .unwrap()
            .into_int_value();
        self.builder.build_return(Some(&value)).unwrap();

        // i32 sx_arith_error(void) / sx_arith_kind(void): the first failed
        // arithmetic site plus one, and its `ArithmeticFailure`.
        for name in ["arith_error", "arith_kind"] {
            let f = self
                .module
                .add_function(&format!("sx_{name}"), i32.fn_type(&[], false), None);
            self.builder
                .position_at_end(self.ctx.append_basic_block(f, "e"));
            let global = self
                .module
                .get_global(name)
                .expect("arithmetic failure global")
                .as_pointer_value();
            let value = self
                .builder
                .build_load(i32, global, name)
                .unwrap()
                .into_int_value();
            self.builder.build_return(Some(&value)).unwrap();
        }

        // i32 sx_design_fault(void): not zero once a range, an index or an
        // arithmetic check has failed. The scheduler asks after every process.
        let f = self
            .module
            .add_function("sx_design_fault", i32.fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let arith = self
            .module
            .get_global("arith_error")
            .expect("arithmetic failure global")
            .as_pointer_value();
        let mut fault = i32.const_zero();
        for pointer in [self.range_error_ptr(), self.index_error_ptr(), arith] {
            let one = self
                .builder
                .build_load(i32, pointer, "fault")
                .unwrap()
                .into_int_value();
            fault = self.builder.build_or(fault, one, "faults").unwrap();
        }
        self.builder.build_return(Some(&fault)).unwrap();

        // Only a harness around an object calls the next two, with a case for
        // each signal: the runtime of a test executable reads by the word.
        if self.test_executable {
            return self.word_accessors();
        }

        // void sx_set(i32 sig, i64 val): cur[sig] = val  (bounded switch).
        let f = self.module.add_function(
            "sx_set",
            void.fn_type(&[i32.into(), i64.into()], false),
            None,
        );
        let entry = self.ctx.append_basic_block(f, "e");
        self.builder.position_at_end(entry);
        let sig = f.get_nth_param(0).unwrap().into_int_value();
        let val = f.get_nth_param(1).unwrap().into_int_value();
        let done = self.ctx.append_basic_block(f, "done");
        let cases: Vec<_> = (0..self.n)
            .map(|id| {
                let bb = self.ctx.append_basic_block(f, "s");
                (i32.const_int(id as u64, false), bb)
            })
            .collect();
        self.builder.position_at_end(entry);
        self.builder.build_switch(sig, done, &cases).unwrap();
        for (id, (_, bb)) in cases.iter().enumerate() {
            self.builder.position_at_end(*bb);
            let val = match self.enum_numbers_of(SignalId(id as u32)) {
                Some((name, numbers)) => {
                    let codes = numbers.iter().map(|(&code, &number)| (number, code));
                    // A number without a variant stores a code without one.
                    let none = self.design.enum_code(name, u64::MAX).unwrap_or(0);
                    self.translate(val, codes, i64.const_int(none, false))
                }
                None => val,
            };
            self.record_range_value(SignalId(id as u32), val, None, 0);
            // Mask to the signal's width, exactly like the interpreter's
            // `set` — outside writers (runtime or FFI) may hand
            // in a value wider than the signal.
            let w = self.signal_width(SignalId(id as u32));
            let stored = if w > 0 && w < 64 {
                let m = i64.const_int((1u64 << w) - 1, false);
                self.builder.build_and(val, m, "m").unwrap()
            } else {
                val
            };
            self.store("cur", SignalId(id as u32), stored);
            self.show_signal(SignalId(id as u32).into());
            self.builder.build_unconditional_branch(done).unwrap();
        }
        self.builder.position_at_end(done);
        self.builder.build_return(None).unwrap();

        // i64 sx_read(i32 sig).
        let f = self
            .module
            .add_function("sx_read", i64.fn_type(&[i32.into()], false), None);
        let entry = self.ctx.append_basic_block(f, "e");
        self.builder.position_at_end(entry);
        let sig = f.get_nth_param(0).unwrap().into_int_value();
        let ret = self.ctx.append_basic_block(f, "ret");
        let cases: Vec<_> = (0..self.n)
            .map(|id| {
                (
                    i32.const_int(id as u64, false),
                    self.ctx.append_basic_block(f, "r"),
                )
            })
            .collect();
        self.builder.position_at_end(entry);
        self.builder.build_switch(sig, ret, &cases).unwrap();
        // Each case loads and jumps to ret; a phi selects the value.
        let mut incoming: Vec<(IntValue<'ctx>, inkwell::basic_block::BasicBlock<'ctx>)> =
            Vec::new();
        for (id, (_, bb)) in cases.iter().enumerate() {
            self.builder.position_at_end(*bb);
            let mut v = self.fit(self.load("cur", SignalId(id as u32)), i64);
            if let Some((_, numbers)) = self.enum_numbers_of(SignalId(id as u32)) {
                let numbers = numbers.iter().map(|(&code, &number)| (code, number));
                v = self.translate(v, numbers, v);
            }
            incoming.push((v, self.builder.get_insert_block().unwrap()));
            self.builder.build_unconditional_branch(ret).unwrap();
        }
        self.builder.position_at_end(ret);
        let phi = self.builder.build_phi(i64, "v").unwrap();
        let zero = i64.const_zero();
        // default (unmatched sig) yields 0.
        phi.add_incoming(&[(&zero, entry)]);
        for (v, bb) in &incoming {
            phi.add_incoming(&[(v as &dyn inkwell::values::BasicValue, *bb)]);
        }
        self.builder
            .build_return(Some(&phi.as_basic_value().into_int_value()))
            .unwrap();

        self.word_accessors();
    }

    /// The enum of `signal` and its source numbers by code, if it is stored as
    /// other codes than those.
    fn enum_numbers_of(&self, signal: SignalId) -> Option<(&str, &HashMap<u64, u64>)> {
        let name = self.design.signals[signal.0 as usize]
            .enum_type
            .as_deref()?;
        Some((name, self.design.enum_numbers.get(name)?))
    }

    /// `value` replaced by its pair in `pairs`, or by `other` if it has none.
    /// `sx_set` and `sx_read` exchange an enum as the number its source gives
    /// the variant, whatever code it is stored as.
    fn translate(
        &self,
        value: IntValue<'ctx>,
        pairs: impl Iterator<Item = (u64, u64)>,
        other: IntValue<'ctx>,
    ) -> IntValue<'ctx> {
        let i64 = self.ctx.i64_type();
        let from = self.builder.get_insert_block().unwrap();
        let function = from.get_parent().unwrap();
        let join = self.ctx.append_basic_block(function, "translated");
        let mut pairs: Vec<_> = pairs.collect();
        pairs.sort_unstable();
        let cases: Vec<_> = pairs
            .iter()
            .map(|&(key, _)| {
                let block = self.ctx.append_basic_block(function, "variant");
                (i64.const_int(key, false), block)
            })
            .collect();
        self.builder.build_switch(value, join, &cases).unwrap();
        for (_, block) in &cases {
            self.builder.position_at_end(*block);
            self.builder.build_unconditional_branch(join).unwrap();
        }
        self.builder.position_at_end(join);
        let phi = self.builder.build_phi(i64, "v").unwrap();
        phi.add_incoming(&[(&other, from)]);
        for (&(_, result), (_, block)) in pairs.iter().zip(&cases) {
            phi.add_incoming(&[(&i64.const_int(result, false), *block)]);
        }
        phi.as_basic_value().into_int_value()
    }

    /// `sx_set_word` / `sx_read_word`: move one machine word of a signal across
    /// the ABI, so a value too wide for `u64` crosses a word at a time. They
    /// carry the state as it is stored: an enum is its code.
    ///
    /// Word `k` of a signal is bits `[k*64, (k+1)*64)`. Reading
    /// shifts that field down and truncates; writing clears the field and ORs
    /// the new word in, leaving the other words untouched. Widths within one
    /// word behave exactly like `sx_set`/`sx_read` at word 0.
    fn word_accessors(&self) {
        // Nothing in a test executable sets a word: it would be left out.
        if !self.test_executable {
            self.set_word_accessor();
        }
        self.read_word_accessor("sx_read_word", "cur", None);
        self.read_word_accessor("sx.process.read.old", "old", Some(Linkage::Internal));
        self.read_word_accessor("sx.process.read.event", "event", Some(Linkage::Internal));
        // The `bitpack` layout's word reader loads one word already.
        #[cfg(not(feature = "bitpack"))]
        {
            self.part_accessor("sx.process.read.part", "cur");
            self.part_accessor("sx.process.read.part.old", "old");
            self.word_at_accessor("sx.process.read.at", "cur");
            self.word_at_accessor("sx.process.read.at.old", "old");
        }
    }

    /// The `sx_set_word` of [`Self::word_accessors`].
    fn set_word_accessor(&self) {
        let i64 = self.ctx.i64_type();
        let i32 = self.ctx.i32_type();
        let void = self.ctx.void_type();
        let bits = super::ABI_WORD_BITS;

        // void sx_set_word(i32 sig, i32 word, i64 val)
        let f = self.module.add_function(
            "sx_set_word",
            void.fn_type(&[i32.into(), i32.into(), i64.into()], false),
            None,
        );
        let entry = self.ctx.append_basic_block(f, "e");
        self.builder.position_at_end(entry);
        let sig = f.get_nth_param(0).unwrap().into_int_value();
        let word = f.get_nth_param(1).unwrap().into_int_value();
        let val = f.get_nth_param(2).unwrap().into_int_value();
        let done = self.ctx.append_basic_block(f, "done");
        let cases: Vec<_> = (0..self.n)
            .map(|id| {
                (
                    i32.const_int(id as u64, false),
                    self.ctx.append_basic_block(f, "s"),
                )
            })
            .collect();
        self.builder.position_at_end(entry);
        self.builder.build_switch(sig, done, &cases).unwrap();
        for (id, (_, bb)) in cases.iter().enumerate() {
            self.builder.position_at_end(*bb);
            let w = self.signal_width(SignalId(id as u32));
            // Only a ranged signal checks its first word; building the
            // comparison for every signal left a dead instruction in each case.
            if self.design.signals[id].range.is_some() {
                let first_word = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, word, i32.const_zero(), "word0")
                    .unwrap();
                self.record_range_value(SignalId(id as u32), val, Some(first_word), 0);
            }
            if self.set_wide_word(SignalId(id as u32), word, val) {
                self.show_signal(SignalId(id as u32).into());
                self.builder.build_unconditional_branch(done).unwrap();
                continue;
            }
            let cty = self.value_ty(w);
            // shift = word * ABI_WORD_BITS, in the compute type.
            let shift = self
                .builder
                .build_int_mul(self.fit(word, cty), cty.const_int(bits as u64, false), "sh")
                .unwrap();
            let word_mask = self.fit(i64.const_all_ones(), cty);
            let field = self
                .builder
                .build_left_shift(word_mask, shift, "fm")
                .unwrap();
            let keep = self.builder.build_not(field, "nfm").unwrap();
            let old = self.load("cur", SignalId(id as u32));
            let cleared = self.builder.build_and(old, keep, "cl").unwrap();
            let placed = self
                .builder
                .build_left_shift(self.fit(val, cty), shift, "pl")
                .unwrap();
            let merged = self.builder.build_or(cleared, placed, "mg").unwrap();
            // Keep the signal's own width authoritative, as `sx_set` does.
            let stored = self.mask_to_width(merged, w, cty);
            self.store("cur", SignalId(id as u32), stored);
            self.show_signal(SignalId(id as u32).into());
            self.builder.build_unconditional_branch(done).unwrap();
        }
        self.builder.position_at_end(done);
        self.builder.build_return(None).unwrap();
    }

    /// `sx.process.read.at[.old]`: word `word`, a run-time index, of a
    /// signal of [`super::whole_words`], read at the word's own address. A
    /// process that also reads all of the signal loads it whole, and a lane
    /// of that load at a run-time index copied all of it to the stack.
    /// Constant words keep [`Self::read_word_accessor`], whose lanes of one
    /// load become one wide load.
    #[cfg(not(feature = "bitpack"))]
    fn word_at_accessor(&self, name: &str, state: &str) {
        let i64 = self.i64t();
        let i32 = self.ctx.i32_type();
        let f = self.module.add_function(
            name,
            i64.fn_type(&[i32.into(), i32.into()], false),
            Some(Linkage::Internal),
        );
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let word = f.get_nth_param(1).unwrap().into_int_value();
        self.return_by_width(f, super::whole_words, |slot| {
            let read = self
                .builder
                .build_load(i64, self.word_slot_ptr(state, slot, word), "word")
                .unwrap()
                .into_int_value();
            read.as_instruction().unwrap().set_alignment(1).unwrap();
            read
        });
    }

    /// Return from `f`, at whose end the builder is, what `read` finds for the
    /// signal that is its first parameter: a case for each way a signal whose
    /// width `has` one is held, and zero for the others and for no signal.
    #[cfg(not(feature = "bitpack"))]
    fn return_by_width(
        &self,
        f: FunctionValue<'ctx>,
        has: impl Fn(u32) -> bool,
        read: impl Fn(Slot<'ctx>) -> IntValue<'ctx>,
    ) {
        let i32 = self.ctx.i32_type();
        let id = f.get_first_param().expect("a signal").into_int_value();
        let from = self.builder.get_insert_block().unwrap();
        let known = self.ctx.append_basic_block(f, "known");
        let none = self.ctx.append_basic_block(f, "none");
        let inside = self
            .builder
            .build_int_compare(
                IntPredicate::ULT,
                id,
                i32.const_int(u64::from(self.n), false),
                "inside",
            )
            .unwrap();
        self.builder.position_at_end(none);
        let zero = self.i64t().const_zero();
        self.builder.build_return(Some(&zero)).unwrap();
        // Whether a signal is ranged decides only how it commits.
        let mut blocks: HashMap<u32, inkwell::basic_block::BasicBlock<'ctx>> = HashMap::new();
        let mut cases = Vec::new();
        for (index, like) in self.shapes().into_iter().enumerate() {
            if !has(self.signal_width(like)) {
                continue;
            }
            let block = *blocks.entry(self.shape(like)).or_insert_with(|| {
                let block = self.ctx.append_basic_block(f, "r");
                self.builder.position_at_end(block);
                let value = read(Slot { like, at: Some(id) });
                self.builder.build_return(Some(&value)).unwrap();
                block
            });
            cases.push((i32.const_int(index as u64, false), block));
        }
        self.builder.position_at_end(from);
        self.builder
            .build_conditional_branch(inside, known, none)
            .unwrap();
        self.builder.position_at_end(known);
        let shape = self.signal_word("sx.signal.shape", id);
        self.builder.build_switch(shape, none, &cases).unwrap();
    }

    /// Emit one word-at-a-time state reader. The public current-value reader
    /// is the design ABI; old/event readers are internal implementation
    /// details used only by direct Process IR entries.
    fn read_word_accessor(&self, name: &str, state: &str, linkage: Option<Linkage>) {
        let i64 = self.ctx.i64_type();
        let i32 = self.ctx.i32_type();
        let f =
            self.module
                .add_function(name, i64.fn_type(&[i32.into(), i32.into()], false), linkage);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let word = f.get_nth_param(1).unwrap().into_int_value();
        #[cfg(feature = "bitpack")]
        self.return_word(f, state, word);
        #[cfg(not(feature = "bitpack"))]
        self.return_by_width(
            f,
            |_| true,
            |slot| {
                if let Some(read) = self.wide_word(state, slot, word) {
                    return read;
                }
                let v = self.load_held(state, slot);
                let first = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, word, i32.const_zero(), "first")
                    .unwrap();
                let v = self.fit(v, i64);
                self.builder
                    .build_select(first, v, i64.const_zero(), "word")
                    .unwrap()
                    .into_int_value()
            },
        );
    }

    /// Return word `word` of the signal that is `f`'s first parameter. Every
    /// signal is a run of the state's words, or a field of one, so one read
    /// does for all; a word past the signal, or no signal, reads zero.
    #[cfg(feature = "bitpack")]
    fn return_word(&self, f: FunctionValue<'ctx>, state: &str, word: IntValue<'ctx>) {
        let (i32, i64) = (self.ctx.i32_type(), self.i64t());
        let id = f.get_first_param().expect("a signal").into_int_value();
        let known = self.ctx.append_basic_block(f, "known");
        let read = self.ctx.append_basic_block(f, "read");
        let none = self.ctx.append_basic_block(f, "none");
        let below = |value, end, name| {
            self.builder
                .build_int_compare(IntPredicate::ULT, value, end, name)
                .unwrap()
        };
        let inside = below(id, i32.const_int(u64::from(self.n), false), "inside");
        self.builder
            .build_conditional_branch(inside, known, none)
            .unwrap();
        self.builder.position_at_end(none);
        self.builder.build_return(Some(&i64.const_zero())).unwrap();
        self.builder.position_at_end(known);
        let width = if state == "event" {
            i64.const_int(1, false)
        } else {
            self.fit(self.signal_word("sx.signal.width", id), i64)
        };
        // The bits of the signal from this word on: none past its end.
        let start = self
            .builder
            .build_left_shift(self.fit(word, i64), i64.const_int(6, false), "start")
            .unwrap();
        self.builder
            .build_conditional_branch(below(start, width, "within"), read, none)
            .unwrap();
        self.builder.position_at_end(read);
        let bits = self.builder.build_int_sub(width, start, "bits").unwrap();
        let slot = Slot {
            like: SignalId(0),
            at: Some(id),
        };
        let (first, shift) = self.place(state, slot);
        let at = self
            .builder
            .build_int_add(first, self.fit(word, i64), "index")
            .unwrap();
        let value = self
            .builder
            .build_load(i64, self.word_ptr(state, at), "w")
            .unwrap()
            .into_int_value();
        let value = self
            .builder
            .build_right_shift(value, shift, false, "sh")
            .unwrap();
        // The last word keeps only the signal's own bits.
        let whole = i64.const_int(u64::from(super::ABI_WORD_BITS), false);
        let partial = below(bits, whole, "last");
        let own = self
            .builder
            .build_select(partial, bits, whole, "own")
            .unwrap()
            .into_int_value();
        let unused = self.builder.build_int_sub(whole, own, "unused").unwrap();
        let mask = self
            .builder
            .build_right_shift(i64.const_all_ones(), unused, false, "mask")
            .unwrap();
        let value = self.builder.build_and(value, mask, "fld").unwrap();
        self.builder.build_return(Some(&value)).unwrap();
    }

    /// Set word `word` of a signal wider than one word as one lane of its
    /// words, which LLVM stores alone. A word past the signal sets another
    /// of its words, where the shift made the signal poison.
    #[cfg(not(feature = "bitpack"))]
    fn set_wide_word(&self, id: SignalId, word: IntValue<'ctx>, val: IntValue<'ctx>) -> bool {
        let v = self.load("cur", id);
        let width = v.get_type().get_bit_width();
        if width <= super::ABI_WORD_BITS || width != self.signal_width(id) {
            return false;
        }
        let words = width.div_ceil(super::ABI_WORD_BITS);
        let padded_ty = self.value_ty(words * super::ABI_WORD_BITS);
        let vector = self
            .builder
            .build_bit_cast(self.fit(v, padded_ty), self.i64t().vec_type(words), "words")
            .unwrap()
            .into_vector_value();
        let Some(lane) = super::word_lane(&self.builder, word, words) else {
            return false;
        };
        let vector = self
            .builder
            .build_insert_element(vector, val, lane, "set")
            .unwrap();
        let padded = self
            .builder
            .build_bit_cast(vector, padded_ty, "padded")
            .unwrap()
            .into_int_value();
        // Bits past the signal's width are dropped, as `sx_set` drops them.
        self.store("cur", id, self.fit(padded, self.value_ty(width)));
        true
    }

    /// The packed layout stores whole words already; its signals keep the
    /// shift.
    #[cfg(feature = "bitpack")]
    fn set_wide_word(&self, _: SignalId, _: IntValue<'ctx>, _: IntValue<'ctx>) -> bool {
        false
    }

    /// Word `word` of a signal wider than one word, as one lane of its words:
    /// LLVM then reads that word alone from memory, where shifting the whole
    /// integer down copied all of it to the stack first. A word past the
    /// signal reads another of its words, where the shift read poison.
    #[cfg(not(feature = "bitpack"))]
    fn wide_word(
        &self,
        state: &str,
        slot: Slot<'ctx>,
        word: IntValue<'ctx>,
    ) -> Option<IntValue<'ctx>> {
        // Asked before loading: a signal of one word is read by the caller,
        // and a load here was left dead beside its own.
        let width = self.value_ty(self.signal_width(slot.like)).get_bit_width();
        if width <= super::ABI_WORD_BITS {
            return None;
        }
        let v = self.load(state, slot);
        let words = width.div_ceil(super::ABI_WORD_BITS);
        let padded = self.fit(v, self.value_ty(words * super::ABI_WORD_BITS));
        let vector = self
            .builder
            .build_bit_cast(padded, self.i64t().vec_type(words), "words")
            .unwrap()
            .into_vector_value();
        let lane = super::word_lane(&self.builder, word, words)?;
        let read = self.builder.build_extract_element(vector, lane, "word");
        Some(read.unwrap().into_int_value())
    }

    /// `sx.process.read.part[.old]`: word `word` of part `part` of a signal,
    /// a part being [`super::part_words`] of its words. A process reads
    /// words of one part, such as one group of a companion, with the part
    /// a constant: LLVM then loads that part alone, and a word of it. The
    /// same words through [`Self::read_word_accessor`] are lanes of one
    /// load, which LLVM copies whole to the stack once two are read.
    /// Only a signal of more than one part has a case.
    #[cfg(not(feature = "bitpack"))]
    fn part_accessor(&self, name: &str, state: &str) {
        let i64 = self.i64t();
        let i32 = self.ctx.i32_type();
        let f = self.module.add_function(
            name,
            i64.fn_type(&[i32.into(), i32.into(), i32.into()], false),
            Some(Linkage::Internal),
        );
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "e"));
        let part = f.get_nth_param(1).unwrap().into_int_value();
        let word = f.get_nth_param(2).unwrap().into_int_value();
        let split = |width| {
            width > super::ABI_WORD_BITS && super::part_words(width) != super::words_for(width)
        };
        self.return_by_width(f, split, |slot| {
            let width = self.signal_width(slot.like);
            let (words, part_words) = (super::words_for(width), super::part_words(width));
            let padded = self.fit(
                self.load(state, slot),
                self.value_ty(words * super::ABI_WORD_BITS),
            );
            let parts = words / part_words;
            let part_ty = self.value_ty(part_words * super::ABI_WORD_BITS);
            let view = self
                .builder
                .build_bit_cast(padded, part_ty.vec_type(parts), "parts")
                .unwrap()
                .into_vector_value();
            let at = super::word_lane(&self.builder, part, parts).expect("a signal has parts");
            let chunk = self
                .builder
                .build_extract_element(view, at, "part")
                .unwrap();
            let lanes = self
                .builder
                .build_bit_cast(chunk, i64.vec_type(part_words), "words")
                .unwrap()
                .into_vector_value();
            let lane = super::word_lane(&self.builder, word, part_words).expect("a part has words");
            self.builder
                .build_extract_element(lanes, lane, "word")
                .unwrap()
                .into_int_value()
        });
    }

    /// Mask `v` to a signal's declared width, in type `ty`. A width equal to
    /// (or wider than) the type needs no mask.
    fn mask_to_width(
        &self,
        v: IntValue<'ctx>,
        width: u32,
        ty: inkwell::types::IntType<'ctx>,
    ) -> IntValue<'ctx> {
        if width == 0 || width >= ty.get_bit_width() {
            return v;
        }
        let ones = ty.const_all_ones();
        let shift = ty.const_int((ty.get_bit_width() - width) as u64, false);
        // (all-ones >> (tybits - width)) is the low-`width` mask at any width.
        let m = self
            .builder
            .build_right_shift(ones, shift, false, "wm")
            .unwrap();
        self.builder.build_and(v, m, "mw").unwrap()
    }

    // --- sx_settle: the design's own processes, to a fixed point ----------

    /// Emit `sx_settle`, which runs the design after its inputs were set until
    /// nothing changes: the delta cycles of a test, for an object without the
    /// runtime. The first after a reset runs every process, as at time zero;
    /// from then on, one runs when something it is sensitive to changed. The
    /// number of delta cycles is bounded, against a zero-delay oscillation.
    fn settle(&self) {
        let (byte, word, i64) = (self.ctx.i8_type(), self.ctx.i32_type(), self.i64t());
        let table = |name: &str| {
            self.module
                .get_global(name)
                .expect("a global of the process ABI")
                .as_pointer_value()
        };
        let processes = super::process::scheduled_count(self.design);
        let flags = byte.array_type(processes.max(1));
        let ready = self.module.add_global(flags, None, "sx.settle.ready");
        ready.set_linkage(Linkage::Internal);
        ready.set_initializer(&flags.const_zero());
        let ready = ready.as_pointer_value();
        let fresh = table(SETTLE_FRESH);

        let f =
            self.module
                .add_function("sx_settle", self.ctx.void_type().fn_type(&[], false), None);
        self.builder
            .position_at_end(self.ctx.append_basic_block(f, "entry"));
        self.builder.unset_current_debug_location();
        if let Some((debug, process)) = self
            .debug
            .borrow()
            .as_ref()
            .zip(self.design.process_ir.processes.first())
        {
            if let Some(location) = debug.generated_location(&self.builder, process.span) {
                self.builder.set_current_debug_location(location);
            }
        }

        // `sx_set` writes the present state: what it changed since the last
        // settle is an event. `pending` holds what that settle left, as
        // nothing is staged between two of them.
        self.builder
            .build_store(table("sx_process_change_count"), word.const_zero())
            .unwrap();
        for signal in self.stored_signals() {
            let id = SignalId(signal);
            let changed = self.advance("pending", id.into(), "cur");
            self.store("event", id, self.zext(changed));
            let signal = word.const_int(u64::from(signal), false);
            super::process::record_change(self.ctx, &self.module, &self.builder, signal, changed);
        }
        self.keep_values_whole(f);
        if let Some(wiring) = self.module.get_function("sx.process.wiring") {
            self.builder.build_call(wiring, &[], "").unwrap();
        }
        let first = self
            .builder
            .build_load(byte, fresh, "fresh")
            .unwrap()
            .into_int_value();
        self.builder
            .build_memset(ready, 1, first, word.const_int(u64::from(processes), false))
            .unwrap();
        self.builder.build_store(fresh, byte.const_zero()).unwrap();
        let entry = self.builder.get_insert_block().unwrap();
        let delta = self.ctx.append_basic_block(f, "delta");
        let done = self.ctx.append_basic_block(f, "done");
        self.builder.build_unconditional_branch(delta).unwrap();

        self.builder.position_at_end(delta);
        let deltas = self.builder.build_phi(i64, "deltas").unwrap();
        deltas.add_incoming(&[(&i64.const_zero(), entry)]);
        let zero = word.const_zero();
        let one = word.const_int(1, false);
        let count = self.word_at(table("sx_process_change_count"), zero);
        self.each(f, zero, count, |change| {
            let source = self.word_at(table("sx_process_changes"), change);
            let next = self.builder.build_int_add(source, one, "next").unwrap();
            let offsets = table("sx_process_waiter_offsets");
            let (start, end) = (self.word_at(offsets, source), self.word_at(offsets, next));
            self.each(f, start, end, |item| {
                let process = self.word_at(table("sx_process_waiters"), item);
                self.builder
                    .build_store(
                        self.element(byte.into(), ready, process),
                        byte.const_int(1, false),
                    )
                    .unwrap();
            });
        });
        self.each(
            f,
            zero,
            word.const_int(u64::from(processes), false),
            |process| {
                let ready = self.element(byte.into(), ready, process);
                let load = |pointer| {
                    self.builder
                        .build_load(byte, pointer, "flag")
                        .unwrap()
                        .into_int_value()
                };
                let woken = load(ready);
                self.builder.build_store(ready, byte.const_zero()).unwrap();
                let kind =
                    load(self.element(byte.into(), table("sx_process_activations"), process));
                // Only a reactive process is hardware; the others are a test's.
                let runs = self
                    .builder
                    .build_int_compare(
                        IntPredicate::EQ,
                        self.builder.build_and(woken, kind, "runs").unwrap(),
                        byte.const_int(1, false),
                        "runs",
                    )
                    .unwrap();
                let run = self.ctx.append_basic_block(f, "run");
                let next = self.ctx.append_basic_block(f, "ran");
                self.builder
                    .build_conditional_branch(runs, run, next)
                    .unwrap();
                self.builder.position_at_end(run);
                let pointer = self.ctx.ptr_type(inkwell::AddressSpace::default());
                let entry = self
                    .builder
                    .build_load(
                        pointer,
                        self.element(pointer.into(), table("sx_process_entries"), process),
                        "entry",
                    )
                    .unwrap()
                    .into_pointer_value();
                let block = self.word_at(table("sx_process_initial_blocks"), process);
                let list = self
                    .builder
                    .build_load(
                        pointer,
                        self.element(pointer.into(), table("sx_process_contexts"), process),
                        "list",
                    )
                    .unwrap();
                self.builder
                    .build_indirect_call(
                        byte.fn_type(&[word.into(), pointer.into()], false),
                        entry,
                        &[block.into(), list.into()],
                        "",
                    )
                    .unwrap();
                self.builder.build_unconditional_branch(next).unwrap();
                self.builder.position_at_end(next);
            },
        );
        let commit = self
            .module
            .get_function("sx_process_commit")
            .expect("process commit");
        self.builder.build_call(commit, &[], "").unwrap();
        let count = self.word_at(table("sx_process_change_count"), zero);
        let changed = self
            .builder
            .build_int_compare(IntPredicate::NE, count, zero, "changed")
            .unwrap();
        let next = self
            .builder
            .build_int_add(
                deltas.as_basic_value().into_int_value(),
                i64.const_int(1, false),
                "deltas.next",
            )
            .unwrap();
        // Comfortably past the depth of any real cascade.
        let under = self
            .builder
            .build_int_compare(
                IntPredicate::ULT,
                next,
                i64.const_int(u64::from(self.n) + 64, false),
                "under",
            )
            .unwrap();
        let again = self.builder.build_and(changed, under, "again").unwrap();
        deltas.add_incoming(&[(&next, self.builder.get_insert_block().unwrap())]);
        self.builder
            .build_conditional_branch(again, delta, done)
            .unwrap();
        self.builder.position_at_end(done);
        self.builder.build_return(None).unwrap();
    }

    /// The element at `index` of the array of `element`s at `array`.
    fn element(
        &self,
        element: inkwell::types::BasicTypeEnum<'ctx>,
        array: PointerValue<'ctx>,
        index: IntValue<'ctx>,
    ) -> PointerValue<'ctx> {
        // SAFETY: every index comes from the tables of the same module.
        unsafe {
            self.builder
                .build_in_bounds_gep(element, array, &[index], "element")
                .unwrap()
        }
    }

    /// The 32-bit element at `index` of a table.
    fn word_at(&self, table: PointerValue<'ctx>, index: IntValue<'ctx>) -> IntValue<'ctx> {
        let word = self.ctx.i32_type();
        self.builder
            .build_load(word, self.element(word.into(), table, index), "word")
            .unwrap()
            .into_int_value()
    }

    /// Emit `body` for each index from `start` up to `end`, and go on after.
    fn each(
        &self,
        function: FunctionValue<'ctx>,
        start: IntValue<'ctx>,
        end: IntValue<'ctx>,
        body: impl FnOnce(IntValue<'ctx>),
    ) {
        let word = self.ctx.i32_type();
        let before = self.builder.get_insert_block().unwrap();
        let test = self.ctx.append_basic_block(function, "each");
        let item = self.ctx.append_basic_block(function, "each.item");
        let after = self.ctx.append_basic_block(function, "each.done");
        self.builder.build_unconditional_branch(test).unwrap();
        self.builder.position_at_end(test);
        let phi = self.builder.build_phi(word, "index").unwrap();
        let index = phi.as_basic_value().into_int_value();
        let more = self
            .builder
            .build_int_compare(IntPredicate::ULT, index, end, "more")
            .unwrap();
        self.builder
            .build_conditional_branch(more, item, after)
            .unwrap();
        self.builder.position_at_end(item);
        body(index);
        let next = self
            .builder
            .build_int_add(index, word.const_int(1, false), "index.next")
            .unwrap();
        phi.add_incoming(&[
            (&start, before),
            (&next, self.builder.get_insert_block().unwrap()),
        ]);
        self.builder.build_unconditional_branch(test).unwrap();
        self.builder.position_at_end(after);
    }

    // --- expressions ------------------------------------------------------

    /// zext an `i1` back to the i64 word domain.
    fn zext(&self, b: IntValue<'ctx>) -> IntValue<'ctx> {
        self.builder
            .build_int_z_extend(b, self.i64t(), "z")
            .unwrap()
    }
}

#[cfg(all(test, not(feature = "bitpack")))]
mod tests {
    use super::*;
    use siox::ir::{Design, Signal};

    /// A minimal test signal: a plain bit vector of `width` at `path`.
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

    #[test]
    #[cfg(not(feature = "bitpack"))]
    fn packed_wide_state_accesses_declare_byte_alignment() {
        // i129 follows an i8: neither its address nor a later packed field
        // is guaranteed to satisfy an integer/SIMD ABI alignment.
        let design = Design {
            signals: vec![sig("E.padding", 1), sig("E.wide", 129)],
            ..Design::default()
        };
        let llvm = emit_module_ir(&design).unwrap();
        let commit = llvm
            .split("define i8 @sx_process_commit()")
            .nth(1)
            .unwrap()
            .split("\n}")
            .next()
            .unwrap();
        let accesses = commit
            .lines()
            .filter(|line| line.contains("load i129") || line.contains("store i129"))
            .collect::<Vec<_>>();
        assert!(accesses.len() >= 4, "missing wide state accesses: {commit}");
        assert!(
            accesses.iter().all(|line| line.contains(", align 1")),
            "packed wide accesses assume ABI alignment: {accesses:?}"
        );
    }

    #[test]
    /// The ABI accepts arbitrarily many words; there is no width ceiling.
    fn accepts_arbitrarily_many_abi_words() {
        let design = Design {
            signals: vec![sig("E.a", 512)],
            ..Design::default()
        };
        let ll = emit_module_ir(&design).unwrap();
        assert!(ll.contains("i512"), "{ll}");
        assert_eq!(crate::llvm::words_for(512), 8);
    }

    #[test]
    /// Storage keeps a wide signal's exact width rather than rounding it.
    fn storage_keeps_exact_wide_signal_width() {
        let design = Design {
            signals: vec![sig("E.value", 65)],
            ..Design::default()
        };
        let ll = emit_module_ir(&design).unwrap();
        assert!(
            ll.contains("%sx.state = type <{ i65 }>"),
            "65-bit storage was rounded to an unrelated width:\n{ll}"
        );
    }

    #[test]
    /// A width LLVM cannot represent is an error, not a panic.
    fn unsupported_llvm_width_is_an_error_not_a_panic() {
        let design = Design {
            signals: vec![sig("E.enormous", LLVM_MAX_INT_BITS + 1)],
            ..Design::default()
        };
        let error = emit_module_ir(&design).unwrap_err();
        assert!(error.contains("E.enormous"), "{error}");
        assert!(error.contains(&LLVM_MAX_INT_BITS.to_string()), "{error}");
    }
}
