//! The words of a value as a power of two of lanes.
//!
//! A write at a place known only as the test runs replaces a lane of a vector
//! of the value's words. LLVM 23.1's InstCombine takes a part of such a value
//! from the wrong word where the part divides the value but not a word: bits
//! 264 to 287 of six words came from the word put in as the last, which has
//! bits 320 to 383. The codes of an `unsigned<8>` are such a part of 24 bits.
//! What divides a power of two of words also divides a word, so the vector
//! gets lanes of zeros up to one before it is read as a number.
//!
//! LLVM does so once it finds the place, as of a signal that keeps its first
//! value; a write at a place the compiler knows has no lane.
//!
//! Both forms here end in such a cast: `from_lanes`, of the writes of a
//! process, and `set_wide_word`, of the words a tool sets.
//!
//! The fault is llvm/llvm-project#234330, with the fix #241554. This pass can go
//! once the LLVM we build against has that fix.
//!
//! Run on the finished module, whoever emitted the code.

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{InstructionOpcode, InstructionValue, IntValue, Operand};

/// Read every vector of words that one was put in as a power of two of them.
pub(super) fn fill_lanes<'ctx>(context: &'ctx Context, module: &Module<'ctx>) {
    for function in module.get_functions() {
        for block in function.get_basic_blocks() {
            let mut at = block.get_first_instruction();
            while let Some(instruction) = at {
                at = instruction.get_next_instruction();
                if instruction.get_opcode() == InstructionOpcode::BitCast {
                    fill(context, instruction);
                }
            }
        }
    }
}

fn fill<'ctx>(context: &'ctx Context, cast: InstructionValue<'ctx>) -> Option<()> {
    let number = IntValue::try_from(cast).ok()?;
    let Some(Operand::Value(vector)) = cast.get_operand(0) else {
        return None;
    };
    if !vector.is_vector_value() {
        return None;
    }
    let vector = vector.into_vector_value();
    let (ty, count) = (vector.get_type(), vector.get_type().get_size());
    let put_in = vector.as_instruction()?.get_opcode() == InstructionOpcode::InsertElement;
    if !put_in || count.is_power_of_two() {
        return None;
    }
    let lanes = count.next_power_of_two();
    let bits = number.get_type().get_bit_width() / count * lanes;
    let builder = context.create_builder();
    builder.position_before(&cast);
    // Lane `count` is the first of the zeros.
    let mask: Vec<_> = (0..lanes)
        .map(|lane| {
            let lane = u64::from(lane.min(count));
            context.i32_type().const_int(lane, false)
        })
        .collect();
    let mask = inkwell::types::VectorType::const_vector(&mask);
    let filled =
        (builder.build_shuffle_vector(vector, ty.const_zero(), mask, "lanes.filled")).ok()?;
    let whole = context
        .custom_width_int_type(std::num::NonZeroU32::new(bits)?)
        .ok()?;
    let whole = (builder.build_bit_cast(filled, whole, "lanes.whole")).ok()?;
    let part = builder
        .build_int_truncate(whole.into_int_value(), number.get_type(), "lanes.part")
        .ok()?;
    number.replace_all_uses_with(part);
    cast.erase_from_basic_block();
    Some(())
}
