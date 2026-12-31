//! The members of a group store what they write directly.
//!
//! A process stages its writes: they are compared with the present value and
//! listed, for the next commit to publish. What a member of a group writes has
//! its place at once, and nobody waits for it. So the entry of a group calls a
//! copy of each member in which every `sx.process.stage.*` is the
//! `sx.group.store.*` of the same parameters. The member as written stays, for
//! the first moment.
//!
//! Run on the finished module, whoever emitted the code. A build for a debugger
//! does without: there a process has one place to stop at.

use std::collections::HashMap;

use inkwell::attributes::AttributeLoc;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::llvm_sys::core::{
    LLVMAddIncoming, LLVMBasicBlockAsValue, LLVMBuildPhi, LLVMCountIncoming, LLVMGetIncomingBlock,
    LLVMGetIncomingValue, LLVMGetNumOperands, LLVMGetOperand, LLVMInsertIntoBuilder,
    LLVMInstructionClone, LLVMIsAFunction, LLVMSetOperand, LLVMTypeOf, LLVMValueAsBasicBlock,
};
use inkwell::llvm_sys::prelude::LLVMValueRef;
use inkwell::module::{Linkage, Module};
use inkwell::values::{AsValueRef, FunctionValue, InstructionOpcode, InstructionValue};

/// What stages a write, and what stores it instead.
pub(super) const STAGE: &str = "sx.process.stage.";
pub(super) const STORE: &str = "sx.group.store.";

/// Have the entries of the groups call members that store directly.
pub(super) fn store_directly<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    groups: impl Iterator<Item = FunctionValue<'ctx>>,
) {
    let mut copies = Copies {
        context,
        module,
        builder: context.create_builder(),
        known: HashMap::new(),
    };
    for group in groups {
        copies.redirect(group);
    }
}

struct Copies<'ctx, 'm> {
    context: &'ctx Context,
    module: &'m Module<'ctx>,
    builder: Builder<'ctx>,
    /// The copy of each function, or none where it stages nothing.
    known: HashMap<FunctionValue<'ctx>, Option<FunctionValue<'ctx>>>,
}

impl<'ctx> Copies<'ctx, '_> {
    /// Let `function` call the copy of each function that has one.
    fn redirect(&mut self, function: FunctionValue<'ctx>) {
        for call in calls(function) {
            let Some(callee) = callee(call) else {
                continue;
            };
            if let Some(direct) = self.direct(callee) {
                let last = call.get_num_operands() - 1;
                // SAFETY: the last operand of a call is what it calls, and the
                // copy has the type of the function it is of.
                unsafe { LLVMSetOperand(call.as_value_ref(), last, direct.as_value_ref()) };
            }
        }
    }

    /// What to call instead of `function`, if it stages a write.
    fn direct(&mut self, function: FunctionValue<'ctx>) -> Option<FunctionValue<'ctx>> {
        let name = function.get_name().to_string_lossy().into_owned();
        if let Some(helper) = name.strip_prefix(STAGE) {
            let store = self.module.get_function(&format!("{STORE}{helper}"));
            return Some(store.expect("a store for each way to stage"));
        }
        if let Some(&known) = self.known.get(&function) {
            return known;
        }
        self.known.insert(function, None);
        let stages = (calls(function).into_iter())
            .filter_map(callee)
            .any(|callee| self.direct(callee).is_some());
        if !stages {
            return None;
        }
        let copy = self.copy(function, &format!("{name}.direct"));
        self.known.insert(function, Some(copy));
        self.redirect(copy);
        Some(copy)
    }

    /// `function` once more, as `name`.
    fn copy(&self, function: FunctionValue<'ctx>, name: &str) -> FunctionValue<'ctx> {
        let copy = (self.module).add_function(name, function.get_type(), Some(Linkage::Internal));
        let parameters = (0..function.count_params()).map(AttributeLoc::Param);
        for place in parameters.chain([AttributeLoc::Return, AttributeLoc::Function]) {
            for attribute in function.attributes(place) {
                copy.add_attribute(place, attribute);
            }
        }
        // What each value and block of the one is in the other.
        let mut same: HashMap<LLVMValueRef, LLVMValueRef> = (function.get_param_iter())
            .zip(copy.get_param_iter())
            .map(|(from, to)| (from.as_value_ref(), to.as_value_ref()))
            .collect();
        let blocks = function.get_basic_blocks();
        let mut copied = Vec::new();
        for block in &blocks {
            let new = self.context.append_basic_block(copy, "");
            // SAFETY: both are blocks of this module.
            let [from, to] =
                [*block, new].map(|block| unsafe { LLVMBasicBlockAsValue(block.as_mut_ptr()) });
            same.insert(from, to);
            copied.push(new);
        }
        let mut written: Vec<LLVMValueRef> = Vec::new();
        let mut merges: Vec<(LLVMValueRef, LLVMValueRef)> = Vec::new();
        for (block, new) in blocks.iter().zip(&copied) {
            self.builder.position_at_end(*new);
            for instruction in block.get_instructions() {
                let from = instruction.as_value_ref();
                let to = if instruction.get_opcode() == InstructionOpcode::Phi {
                    // SAFETY: a phi of the same type, where the phis of a block
                    // are: it is given what comes in below.
                    let phi = unsafe {
                        LLVMBuildPhi(self.builder.as_mut_ptr(), LLVMTypeOf(from), c"".as_ptr())
                    };
                    merges.push((from, phi));
                    phi
                } else {
                    // SAFETY: a clone of an instruction has no block yet; it is
                    // put at the end of the one that stands for its own.
                    let new = unsafe {
                        let new = LLVMInstructionClone(from);
                        LLVMInsertIntoBuilder(self.builder.as_mut_ptr(), new);
                        new
                    };
                    written.push(new);
                    new
                };
                same.insert(from, to);
            }
        }
        let mapped = |value: LLVMValueRef| same.get(&value).copied().unwrap_or(value);
        for instruction in written {
            // SAFETY: each operand is replaced by what stands for it in the
            // copy, which has the same type.
            unsafe {
                for at in 0..LLVMGetNumOperands(instruction) as u32 {
                    let operand = LLVMGetOperand(instruction, at);
                    LLVMSetOperand(instruction, at, mapped(operand));
                }
            }
        }
        for (from, to) in merges {
            // SAFETY: the values and the blocks they come from are those of the
            // copy, as many as the phi has.
            unsafe {
                for at in 0..LLVMCountIncoming(from) {
                    let mut value = mapped(LLVMGetIncomingValue(from, at));
                    let block = LLVMBasicBlockAsValue(LLVMGetIncomingBlock(from, at));
                    let mut block = LLVMValueAsBasicBlock(mapped(block));
                    LLVMAddIncoming(to, &mut value, &mut block, 1);
                }
            }
        }
        copy
    }
}

/// The calls in `function`.
fn calls<'ctx>(function: FunctionValue<'ctx>) -> Vec<InstructionValue<'ctx>> {
    (function.get_basic_blocks().into_iter())
        .flat_map(|block| block.get_instructions())
        .filter(|instruction| instruction.get_opcode() == InstructionOpcode::Call)
        .collect()
}

/// The function that `call` names.
fn callee<'ctx>(call: InstructionValue<'ctx>) -> Option<FunctionValue<'ctx>> {
    // SAFETY: the last operand of a call is what it calls, and only a function
    // is taken for one.
    unsafe {
        let value = LLVMGetOperand(call.as_value_ref(), call.get_num_operands() - 1);
        (!LLVMIsAFunction(value).is_null())
            .then(|| FunctionValue::new(value))
            .flatten()
    }
}
