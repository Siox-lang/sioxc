//! Locals no activation hands on, kept in the activation.
//!
//! A process local lives in a module global so that its value survives an
//! `await`: the process function returns there and is entered again at the
//! top. Most locals never carry a value across one (an inlined function's,
//! a loop's counter), and a global hides from LLVM that they are written
//! before they are read. Their loops stay loops over memory, every runtime
//! call reloads them, and a fixed-length loop in std (`ones_in`'s steps) is
//! never folded: one `count_ones` of an `unsigned<8>` in a testbench took
//! 558 instructions, where hardware takes 18.
//!
//! A local's global becomes an `alloca` of its process function when that
//! function never reads it before writing it within one entry: no path from
//! the entry reaches a load without a store of the whole value first. Then
//! no value crosses from one activation to the next, and the stores other
//! functions make (the design reset's zero) are never read. Only plain loads
//! and stores qualify; a global used any other way (a frame copy, a pointer
//! in a table) stays one.

use std::collections::HashMap;

use inkwell::basic_block::BasicBlock;
use inkwell::module::Module;
use inkwell::types::AnyTypeEnum;
use inkwell::values::{
    AnyValueEnum, AsValueRef, BasicValue, FunctionValue, GlobalValue, InstructionOpcode,
    InstructionValue, Operand,
};

use super::names::{
    local_meta_name, local_state_name, loop_active_name, loop_cursor_name, loop_end_name,
    loop_iterable_meta_name, loop_iterable_name,
};
use siox::ir::Design;

/// Make every process local, and every loop's state, that no activation
/// reads before writing an `alloca` of its process function.
pub(in crate::llvm) fn promote_activation_locals(module: &Module<'_>, design: &Design) {
    for process in &design.process_ir.processes {
        for local in &process.locals {
            for name in [
                local_state_name(process.id, local.id),
                local_meta_name(process.id, local.id),
            ] {
                if let Some(global) = module.get_global(&name) {
                    promote(module, global);
                }
            }
        }
        // A `for` loop's state is the process's own the same way: a loop
        // no `await` interrupts starts over in each activation.
        for block in &process.blocks {
            for name in [
                loop_active_name(process.id, block.id),
                loop_cursor_name(process.id, block.id),
                loop_end_name(process.id, block.id),
                loop_iterable_name(process.id, block.id),
                loop_iterable_meta_name(process.id, block.id),
            ] {
                if let Some(global) = module.get_global(&name) {
                    promote(module, global);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    Read,
    /// A store of the whole value.
    Write,
}

/// The instruction a use of a global belongs to.
fn user_instruction(user: AnyValueEnum<'_>) -> Option<InstructionValue<'_>> {
    match user {
        AnyValueEnum::InstructionValue(instruction) => Some(instruction),
        AnyValueEnum::IntValue(value) => value.as_instruction(),
        _ => None,
    }
}

/// Make `global` an `alloca` of the one function that reads it, when no
/// activation reads a value an earlier one left.
fn promote<'ctx>(module: &Module<'ctx>, global: GlobalValue<'ctx>) {
    let AnyTypeEnum::IntType(ty) = global.get_value_type() else {
        return;
    };
    let pointer = global.as_pointer_value();
    let address = pointer.as_value_ref();
    let is_global = |operand: Option<Operand<'_>>| matches!(operand, Some(Operand::Value(value)) if value.as_value_ref() == address);
    // Every use, as its instruction and what it does.
    let mut uses = Vec::new();
    let mut next = pointer.get_first_use();
    while let Some(edge) = next {
        next = edge.get_next_use();
        let Some(instruction) = user_instruction(edge.get_user()) else {
            return;
        };
        let access = match instruction.get_opcode() {
            InstructionOpcode::Load if is_global(instruction.get_operand(0)) => Access::Read,
            InstructionOpcode::Store
                if is_global(instruction.get_operand(1))
                    && !is_global(instruction.get_operand(0)) =>
            {
                let whole = match instruction.get_operand(0) {
                    Some(Operand::Value(value)) if value.is_int_value() => {
                        value.into_int_value().get_type().get_bit_width() == ty.get_bit_width()
                    }
                    _ => false,
                };
                // A part written is the rest of the value read.
                if whole {
                    Access::Write
                } else {
                    Access::Read
                }
            }
            _ => return,
        };
        uses.push((instruction, access));
    }
    // The one function that reads it.
    let mut readers = uses
        .iter()
        .filter(|(_, access)| *access == Access::Read)
        .filter_map(|(instruction, _)| function_of(*instruction));
    let Some(function) = readers.next() else {
        // Nothing reads it: its stores go, and it with them.
        for (instruction, _) in &uses {
            instruction.erase_from_basic_block();
        }
        // SAFETY: its only uses were the stores just erased.
        unsafe { global.delete() };
        return;
    };
    if readers.any(|other| other != function) {
        return;
    }
    if read_on_entry(function, &uses) {
        return;
    }
    let Some(entry) = function.get_first_basic_block() else {
        return;
    };
    let builder = module.get_context().create_builder();
    match entry.get_first_instruction() {
        Some(first) => builder.position_before(&first),
        None => builder.position_at_end(entry),
    }
    let name = global.get_name().to_string_lossy().into_owned();
    let Ok(slot) = builder.build_alloca(ty, &name) else {
        return;
    };
    // The other functions only store to it, and nothing reads those stores.
    for (instruction, _) in &uses {
        if function_of(*instruction) != Some(function) {
            instruction.erase_from_basic_block();
        }
    }
    pointer.replace_all_uses_with(slot);
    // SAFETY: every use now refers to the slot; nothing refers to the global.
    unsafe { global.delete() };
}

/// The function an instruction is in.
fn function_of(instruction: InstructionValue<'_>) -> Option<FunctionValue<'_>> {
    instruction
        .get_parent()
        .and_then(|block| block.get_parent())
}

/// Whether some path from `function`'s entry loads the global before a store
/// of all of it: a value one activation left behind would be read.
fn read_on_entry(function: FunctionValue<'_>, uses: &[(InstructionValue<'_>, Access)]) -> bool {
    let accesses: HashMap<_, _> = uses
        .iter()
        .map(|(instruction, access)| (instruction.as_value_ref(), *access))
        .collect();
    let blocks = function.get_basic_blocks();
    let index: HashMap<_, _> = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.as_mut_ptr(), index))
        .collect();
    // Per block, its first access to the global, if any.
    let first: Vec<Option<Access>> = blocks
        .iter()
        .map(|block| {
            let mut at = block.get_first_instruction();
            while let Some(instruction) = at {
                if let Some(access) = accesses.get(&instruction.as_value_ref()) {
                    return Some(*access);
                }
                at = instruction.get_next_instruction();
            }
            None
        })
        .collect();
    let successors: Vec<Vec<usize>> = blocks
        .iter()
        .map(|block: &BasicBlock<'_>| {
            let Some(terminator) = block.get_terminator() else {
                return Vec::new();
            };
            (0..terminator.get_num_operands())
                .filter_map(|operand| match terminator.get_operand(operand) {
                    Some(Operand::Block(target)) => index.get(&target.as_mut_ptr()).copied(),
                    _ => None,
                })
                .collect()
        })
        .collect();
    // Whether the value on entry to a block can be read: by its own first
    // access, or, with none, by a block after it.
    let mut live = vec![false; blocks.len()];
    loop {
        let mut changed = false;
        for block in (0..blocks.len()).rev() {
            let now = match first[block] {
                Some(Access::Read) => true,
                Some(Access::Write) => false,
                None => successors[block].iter().any(|&next| live[next]),
            };
            if now != live[block] {
                live[block] = now;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    live.first().copied().unwrap_or(false)
}
