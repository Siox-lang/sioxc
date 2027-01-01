//! LLVM code generation for siox (compiled-backend plan, stage B2).
//!
//! Consumes the process-extracted [`siox::ir::Design`] and builds an LLVM
//! module: exact-width signal/process state planes, the
//! `sx_set`/`sx_read`/`sx_reset` accessors, direct Process IR entries, and an
//! `sx_settle` that runs those until nothing changes, for an object without
//! the runtime.
//!
//! LLVM is the permanent backend — building siox needs an LLVM toolchain (see
//! `Cargo.toml` for the pinned version). Values use their semantic LLVM width
//! internally and cross the native runtime ABI as low-word-first `u64` chunks.

mod aot;
mod calls;
mod direct;
mod emit;
mod foreign;
mod lanes;
mod process;
mod split;
mod wide;

pub use aot::{
    default_codegen_units, emit_assembly, emit_link_objects, emit_object, emit_object_checked,
    emit_object_with_debug, emit_object_with_sources,
};
pub(crate) use calls::choose_calls;
pub use emit::{emit_module_ir, emit_module_ir_with_debug, emit_test_module_ir};
pub use process::{unsupported_code, UNSUPPORTED_CODE};

/// Width of one word in the native runtime ABI.
pub const ABI_WORD_BITS: u32 = 64;

/// Number of ABI words required to exchange a value of `bits` bits.
pub const fn words_for(bits: u32) -> u32 {
    if bits == 0 {
        1
    } else {
        // Written without `div_ceil`: its `(bits + word - 1)` formulation
        // overflows at `u32::MAX`, even though the quotient is representable.
        1 + (bits - 1) / ABI_WORD_BITS
    }
}

/// The words of a part of a value of `bits` bits: the most words, a power
/// of two of them, that its words split into evenly. A companion of grouped
/// codes, three groups of 1,024 bits, has parts of 16 words, one a group.
pub(crate) const fn part_words(bits: u32) -> u32 {
    let words = words_for(bits);
    1 << words.trailing_zeros()
}

/// Whether a signal of `width` bits is stored as whole 64-bit words, so that
/// one of them is read or staged alone at a run-time index
/// (`sx.process.stage.word.N`). A narrower signal is two registers at most,
/// which LLVM changes as cheaply as a word.
pub(crate) const fn whole_words(width: u32) -> bool {
    width > 2 * ABI_WORD_BITS && width.is_multiple_of(ABI_WORD_BITS)
}

/// Whether bits of one word of a signal of `width` bits are staged alone
/// (`sx.process.stage.word.masked.N`): also where its last word is not whole,
/// if LLVM would take long over all of it.
pub(crate) fn masked_words(width: u32) -> bool {
    whole_words(width) || width > wide::WIDEST_IN_REGISTERS
}

/// The lane of word `index` (an `i32`) in a vector of a value's `count`
/// 64-bit words. A bitcast lays the words out as memory does, so the low
/// word is the first lane only on a little-endian target.
///
/// The index is frozen and kept below `count`, so LLVM can prove the lane is
/// one: only then does it read each of several lanes of one loaded value
/// alone from memory, where it otherwise copies the value to the stack. A
/// word past the value reads another of its words, where it was poison.
pub(crate) fn word_lane<'ctx>(
    builder: &inkwell::builder::Builder<'ctx>,
    index: inkwell::values::IntValue<'ctx>,
    count: u32,
) -> Option<inkwell::values::IntValue<'ctx>> {
    use inkwell::values::AsValueRef;
    let ty = index.get_type();
    // SAFETY: `index` and the builder belong to the same live context, and
    // the name is a NUL-terminated C string.
    let frozen = unsafe {
        inkwell::values::IntValue::new(inkwell::llvm_sys::core::LLVMBuildFreeze(
            builder.as_mut_ptr(),
            index.as_value_ref(),
            c"pv.lane.frozen".as_ptr(),
        ))
    };
    let last = ty.const_int(u64::from(count.checked_sub(1)?), false);
    let lane = if count.is_power_of_two() {
        builder.build_and(frozen, last, "pv.lane").ok()?
    } else {
        let inside = builder
            .build_int_compare(inkwell::IntPredicate::ULE, frozen, last, "pv.lane.inside")
            .ok()?;
        builder
            .build_select(inside, frozen, last, "pv.lane")
            .ok()?
            .into_int_value()
    };
    if cfg!(target_endian = "big") {
        return builder.build_int_sub(last, lane, "pv.lane").ok();
    }
    Some(lane)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// Word counts round up and keep rounding: the ABI has no width ceiling, so
    /// a 512-bit signal is eight words rather than a clamped one.
    fn abi_word_counts_round_up_without_a_global_limit() {
        assert_eq!(words_for(0), 1);
        assert_eq!(words_for(1), 1);
        assert_eq!(words_for(64), 1);
        assert_eq!(words_for(65), 2);
        assert_eq!(words_for(512), 8);
        assert_eq!(words_for(u32::MAX), 67_108_864);
    }
}
