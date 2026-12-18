//! LLVM code generation for siox (compiled-backend plan, stage B2).
//!
//! Consumes the process-extracted [`siox::ir::Design`] and builds an LLVM
//! module: exact-width signal/process state planes, the
//! `sx_set`/`sx_read`/`sx_reset` accessors, direct Process IR entries, and an
//! `sx_settle` compatibility path that evaluates combinational and event
//! processes in dependency order.
//!
//! LLVM is the permanent backend — building siox needs an LLVM toolchain (see
//! `Cargo.toml` for the pinned version). Values use their semantic LLVM width
//! internally and cross the native runtime ABI as low-word-first `u64` chunks.

mod aot;
mod emit;
mod foreign;
mod process;
mod split;

pub use aot::{
    default_codegen_units, emit_link_objects, emit_object, emit_object_with_debug,
    emit_object_with_sources,
};
pub use emit::{emit_module_ir, emit_module_ir_with_debug};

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
