//! Wide values moved as memory.
//!
//! An array register is one integer of all its bits, `i131072` for 4,096
//! elements of 32. LLVM splits a load, a store or a compare of one into its
//! words, and code generation then looks at every pair of the stores for ones
//! to join: the time grows with the square of the array. What such code means
//! is a copy, so it is written as one: a store of a loaded value is a
//! `memcpy`, a store of a constant copies it from a table, a value put
//! together from parts is put together in memory, and one given to a staging
//! helper is given by its address.
//!
//! Run on the finished module, whoever emitted the code.

use std::collections::HashMap;

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::llvm_sys::core::{
    LLVMGetConstOpcode, LLVMGetInstructionOpcode, LLVMGetOperand, LLVMGetValueName2,
    LLVMIsAAllocaInst, LLVMIsAConstantExpr, LLVMIsAGlobalVariable, LLVMIsAInstruction,
};
use inkwell::llvm_sys::prelude::LLVMValueRef;
use inkwell::llvm_sys::LLVMOpcode;
use inkwell::module::{Linkage, Module};
use inkwell::types::IntType;
use inkwell::values::{
    AnyValueEnum, AsValueRef, BasicValueEnum, FunctionValue, InstructionOpcode, InstructionValue,
    IntValue, Operand, PointerValue,
};
use inkwell::IntPredicate;

/// Values above this many bits are moved as memory. LLVM copies up to 128
/// bytes inline either way.
pub(super) const WIDEST_IN_REGISTERS: u32 = 1024;

/// How many blocks back, each the only way here, a load is looked for.
const BLOCKS_BACK: usize = 8;

/// Whether a value of `bits` bits is moved as memory.
pub(super) fn in_memory(bits: u32) -> bool {
    // A part of a byte has the bits above it to keep zero.
    bits > WIDEST_IN_REGISTERS && bits.is_multiple_of(8)
}

/// The staging helper of a value in memory: `(i32 signal, ptr value)`.
pub(super) fn stage_from(width: u32) -> String {
    format!("sx.process.stage.from.i{width}")
}

/// Move the wide values of `module` as memory.
pub(super) fn move_wide_values<'ctx>(context: &'ctx Context, module: &Module<'ctx>) {
    let mut mover = Mover {
        context,
        module,
        builder: context.create_builder(),
        tables: HashMap::new(),
        slots: HashMap::new(),
    };
    for function in module.get_functions() {
        let mut moved = false;
        for block in function.get_basic_blocks() {
            let mut at = block.get_first_instruction();
            while let Some(instruction) = at {
                at = instruction.get_next_instruction();
                let done = match instruction.get_opcode() {
                    InstructionOpcode::Store => mover.store(instruction),
                    InstructionOpcode::Call => mover.stage(instruction),
                    InstructionOpcode::ICmp => mover.compare(instruction),
                    InstructionOpcode::Trunc => mover.part(instruction),
                    _ => None,
                };
                moved |= done.is_some();
            }
        }
        if moved {
            drop_unused(function);
        }
        mover.slots.clear();
    }
}

/// Take out what only computed values that are now moved as memory.
fn drop_unused(function: FunctionValue<'_>) {
    for block in function.get_basic_blocks().into_iter().rev() {
        let mut at = block.get_last_instruction();
        while let Some(instruction) = at {
            at = instruction.get_previous_instruction();
            let computes = matches!(
                instruction.get_opcode(),
                InstructionOpcode::Load
                    | InstructionOpcode::And
                    | InstructionOpcode::Or
                    | InstructionOpcode::Shl
                    | InstructionOpcode::LShr
                    | InstructionOpcode::ZExt
                    | InstructionOpcode::Select
            );
            if computes
                && instruction.get_first_use().is_none()
                && wide(IntValue::try_from(instruction).ok()).is_some()
            {
                instruction.erase_from_basic_block();
            }
        }
    }
}

struct Mover<'a, 'ctx> {
    context: &'ctx Context,
    module: &'a Module<'ctx>,
    builder: Builder<'ctx>,
    /// Where each wide constant is.
    tables: HashMap<LLVMValueRef, PointerValue<'ctx>>,
    /// Where each value that was built in memory is.
    slots: HashMap<LLVMValueRef, PointerValue<'ctx>>,
}

/// A value with some of its bytes replaced: `into`, or zeros, with each part
/// at its byte, the first written first.
struct Assembled<'ctx> {
    into: IntValue<'ctx>,
    parts: Vec<(u64, IntValue<'ctx>)>,
}

impl<'ctx> Mover<'_, 'ctx> {
    /// Write a store of a wide value as a copy.
    fn store(&mut self, at: InstructionValue<'ctx>) -> Option<()> {
        let value = wide(int(operand(at, 0)))?;
        let to = pointer(operand(at, 1))?;
        if value.is_null() {
            self.builder.position_before(&at);
            let zero = self.context.i8_type().const_zero();
            (self.builder.build_memset(to, 1, zero, self.size(value))).unwrap();
        } else {
            let from = self.address(value, at)?;
            // Storing what is there already is nothing to do. A signal may
            // be copied to itself through two addresses.
            if from != to {
                self.builder.position_before(&at);
                (self.builder.build_memmove(to, 1, from, 1, self.size(value))).unwrap();
            }
        }
        at.erase_from_basic_block();
        Some(())
    }

    /// Give a staging helper a wide value by its address.
    fn stage(&mut self, at: InstructionValue<'ctx>) -> Option<()> {
        let value = wide(int(operand(at, 1)))?;
        let width = value.get_type().get_bit_width();
        if callee(at)? != format!("sx.process.stage.i{width}") {
            return None;
        }
        let helper = self.module.get_function(&stage_from(width))?;
        let signal = operand(at, 0).expect("a signal");
        let from = self.address(value, at).unwrap_or_else(|| {
            let slot = self.slot(at, value);
            self.builder.position_before(&at);
            self.builder.build_store(slot, value).unwrap();
            slot
        });
        self.builder.position_before(&at);
        (self.builder)
            .build_call(helper, &[signal.into(), from.into()], "")
            .unwrap();
        at.erase_from_basic_block();
        Some(())
    }

    /// Compare two wide values where they are.
    fn compare(&mut self, at: InstructionValue<'ctx>) -> Option<()> {
        let one = wide(int(operand(at, 0)))?;
        let other = wide(int(operand(at, 1)))?;
        let predicate = (at.get_icmp_predicate())
            .filter(|is| matches!(is, IntPredicate::EQ | IntPredicate::NE))?;
        let result = IntValue::try_from(at).ok()?;
        let (one_at, other_at) = (self.address(one, at)?, self.address(other, at)?);
        self.builder.position_before(&at);
        let same = compare_memory(
            self.context,
            self.module,
            &self.builder,
            [one_at, other_at],
            self.size(one),
            predicate,
        );
        result.replace_all_uses_with(same);
        at.erase_from_basic_block();
        Some(())
    }

    /// Read a part of a wide value, at a place known here, as that part
    /// alone: LLVM shifts all of the value for each.
    fn part(&mut self, at: InstructionValue<'ctx>) -> Option<()> {
        if !cfg!(target_endian = "little") {
            return None;
        }
        let value = wide(int(operand(at, 0)))?;
        let part = IntValue::try_from(at).ok()?;
        let bits = u64::from(part.get_type().get_bit_width());
        let shifted = (value.as_instruction())
            .filter(|shift| shift.get_opcode() == InstructionOpcode::LShr)
            .and_then(|shift| {
                let whole = wide(int(operand(shift, 0)))?;
                Some((whole, small_constant(int(operand(shift, 1))?)?))
            });
        let (value, offset) = shifted.unwrap_or((value, 0));
        let (byte, within) = (offset / 8, offset % 8);
        // The bytes that hold it, as one integer of the machine.
        let held = (within + bits).next_power_of_two().max(8);
        if held > 64 || byte * 8 + held > u64::from(value.get_type().get_bit_width()) {
            return None;
        }
        let source = value.as_instruction()?;
        let from = match source.get_opcode() {
            // Read where the whole was: nothing has written there in between.
            InstructionOpcode::Load => {
                self.builder
                    .position_before(&source.get_next_instruction()?);
                pointer(operand(source, 0))?
            }
            _ => {
                let from = self.assembled(value)?;
                self.builder.position_before(&at);
                from
            }
        };
        let read = self.read(from, byte, held);
        let read = match within {
            0 => read,
            _ => (self.builder)
                .build_right_shift(
                    read,
                    read.get_type().const_int(within, false),
                    false,
                    "wide",
                )
                .unwrap(),
        };
        let read = match held == bits {
            true => read,
            false => (self.builder)
                .build_int_truncate(read, part.get_type(), "wide.fit")
                .unwrap(),
        };
        part.replace_all_uses_with(read);
        at.erase_from_basic_block();
        Some(())
    }

    /// Load the `bits` bits from `byte` on of what lies at `from`.
    fn read(&self, from: PointerValue<'ctx>, byte: u64, bits: u64) -> IntValue<'ctx> {
        let ty = (self.context)
            .custom_width_int_type(std::num::NonZeroU32::new(bits as u32).expect("some bits"))
            .expect("a machine integer");
        let read = self
            .builder
            .build_load(ty, self.byte_of(from, byte), "wide.read");
        let read = read.unwrap().into_int_value();
        let load = read.as_instruction().expect("a load");
        load.set_alignment(1).unwrap();
        read
    }

    fn byte_of(&self, value: PointerValue<'ctx>, byte: u64) -> PointerValue<'ctx> {
        let byte = self.context.i64_type().const_int(byte, false);
        // SAFETY: the byte is one of the value's.
        unsafe {
            (self.builder).build_in_bounds_gep(self.context.i8_type(), value, &[byte], "wide.part")
        }
        .unwrap()
    }

    /// The bytes of `value`.
    fn size(&self, value: IntValue<'ctx>) -> IntValue<'ctx> {
        let bytes = u64::from(value.get_type().get_bit_width() / 8);
        self.context.i64_type().const_int(bytes, false)
    }

    /// Where `value` is in memory when `at` runs.
    fn address(
        &mut self,
        value: IntValue<'ctx>,
        at: InstructionValue<'ctx>,
    ) -> Option<PointerValue<'ctx>> {
        if value.is_const() {
            return Some(self.table(value));
        }
        let source = value.as_instruction()?;
        match source.get_opcode() {
            InstructionOpcode::Load => {
                let from = pointer(operand(source, 0))?;
                if unwritten_since(source, object(from), at) {
                    return Some(from);
                }
                // Kept from when it was read.
                Some(self.built(value, |mover, slot| {
                    let next = source.get_next_instruction().expect("a terminator");
                    mover.builder.position_before(&next);
                    let size = mover.size(value);
                    (mover.builder.build_memcpy(slot, 1, from, 1, size)).unwrap();
                }))
            }
            InstructionOpcode::Select => {
                let condition = int(operand(source, 0))?;
                let one = self.address(int(operand(source, 1))?, at)?;
                let other = self.address(int(operand(source, 2))?, at)?;
                self.builder.position_before(&at);
                let chosen = (self.builder).build_select(condition, one, other, "wide.chosen");
                Some(chosen.unwrap().into_pointer_value())
            }
            _ => self.assembled(value),
        }
    }

    /// Where `value`, put together from parts of whole bytes, is in memory
    /// from where it is computed on.
    fn assembled(&mut self, value: IntValue<'ctx>) -> Option<PointerValue<'ctx>> {
        if let Some(slot) = self.slots.get(&value.as_value_ref()) {
            return Some(*slot);
        }
        let after = value.as_instruction()?.get_next_instruction()?;
        self.builder.position_before(&after);
        let Assembled { into, parts } = assembly(&self.builder, value)?;
        let from = match into.is_null() {
            true => None,
            false => Some(self.address(into, after)?),
        };
        Some(self.built(value, |mover, slot| {
            mover.builder.position_before(&after);
            let size = mover.size(value);
            let zero = mover.context.i8_type().const_zero();
            match from {
                Some(from) => mover.builder.build_memcpy(slot, 1, from, 1, size),
                None => mover.builder.build_memset(slot, 1, zero, size),
            }
            .unwrap();
            for (byte, part) in mover.joined(parts) {
                let store = mover.builder.build_store(mover.byte_of(slot, byte), part);
                store.unwrap().set_alignment(1).unwrap();
            }
        }))
    }

    /// `parts` with those that lie side by side joined to words: code generation
    /// looks at every pair of the stores for ones to join itself.
    fn joined(&self, mut parts: Vec<(u64, IntValue<'ctx>)>) -> Vec<(u64, IntValue<'ctx>)> {
        let bits = |part: IntValue<'_>| u64::from(part.get_type().get_bit_width());
        let mut order: Vec<_> = (parts.iter().map(|(byte, part)| (*byte, bits(*part)))).collect();
        order.sort_unstable();
        if order
            .windows(2)
            .any(|pair| pair[1].0 < pair[0].0 + pair[0].1 / 8)
        {
            return parts;
        }
        parts.sort_by_key(|(byte, _)| *byte);
        let mut joined: Vec<(u64, IntValue<'ctx>)> = Vec::new();
        for (byte, part) in parts {
            if let Some((start, before)) = joined.last_mut() {
                let (low, all) = (bits(*before), bits(*before) + bits(part));
                if *start + low / 8 == byte && all <= 64 {
                    let ty = (self.context)
                        .custom_width_int_type(std::num::NonZeroU32::new(all as u32).unwrap())
                        .unwrap();
                    let extend = |part| self.builder.build_int_z_extend(part, ty, "").unwrap();
                    let high = (self.builder)
                        .build_left_shift(extend(part), ty.const_int(low, false), "")
                        .unwrap();
                    *before = (self.builder.build_or(extend(*before), high, "wide.word")).unwrap();
                    continue;
                }
            }
            joined.push((byte, part));
        }
        joined
    }

    /// The memory of `value`, which `build` fills the first time.
    fn built(
        &mut self,
        value: IntValue<'ctx>,
        build: impl FnOnce(&Self, PointerValue<'ctx>),
    ) -> PointerValue<'ctx> {
        if let Some(slot) = self.slots.get(&value.as_value_ref()) {
            return *slot;
        }
        let slot = self.slot(value.as_instruction().expect("computed"), value);
        build(self, slot);
        self.slots.insert(value.as_value_ref(), slot);
        slot
    }

    /// Memory for `value` in the function `at` is in.
    fn slot(&self, at: InstructionValue<'ctx>, value: IntValue<'ctx>) -> PointerValue<'ctx> {
        let first = (at.get_parent())
            .and_then(|block| block.get_parent()?.get_first_basic_block())
            .and_then(|entry| entry.get_first_instruction())
            .expect("within a body");
        self.builder.position_before(&first);
        (self.builder.build_alloca(value.get_type(), "wide.value")).unwrap()
    }

    /// The constant `value` in memory.
    fn table(&mut self, value: IntValue<'ctx>) -> PointerValue<'ctx> {
        let number = self.tables.len();
        *self.tables.entry(value.as_value_ref()).or_insert_with(|| {
            let name = format!("sx.wide.{number}");
            let global = self.module.add_global(value.get_type(), None, &name);
            global.set_initializer(&value);
            global.set_constant(true);
            global.set_linkage(Linkage::Private);
            global.set_unnamed_addr(true);
            global.as_pointer_value()
        })
    }
}

/// Emit whether the `size` bytes at the two places are the same, or
/// (`NE`) not.
pub(super) fn compare_memory<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    places: [PointerValue<'ctx>; 2],
    size: IntValue<'ctx>,
    predicate: IntPredicate,
) -> IntValue<'ctx> {
    let word = context.i32_type();
    let compare = module.get_function("memcmp").unwrap_or_else(|| {
        let pointer = context.ptr_type(Default::default()).into();
        let ty = word.fn_type(&[pointer, pointer, context.i64_type().into()], false);
        module.add_function("memcmp", ty, None)
    });
    let arguments = [places[0].into(), places[1].into(), size.into()];
    let compared = builder.build_call(compare, &arguments, "compared").unwrap();
    let inkwell::values::ValueKind::Basic(compared) = compared.try_as_basic_value() else {
        unreachable!("memcmp gives a number");
    };
    builder
        .build_int_compare(
            predicate,
            compared.into_int_value(),
            word.const_zero(),
            "differs",
        )
        .unwrap()
}

/// What `value` is put together from: `(rest & !mask) | (part << offset)`, and
/// `rest` the same way. `None` where a part is not of whole bytes.
fn assembly<'ctx>(builder: &Builder<'ctx>, value: IntValue<'ctx>) -> Option<Assembled<'ctx>> {
    let mut parts: Vec<(u64, IntValue<'_>)> = Vec::new();
    // The parts that nothing cleared the place of.
    let mut bare = Vec::new();
    let mut at = value;
    while let Some(or) = (at.as_instruction()).filter(|at| at.get_opcode() == InstructionOpcode::Or)
    {
        let (one, other) = (int(operand(or, 0))?, int(operand(or, 1))?);
        let (rest, (offset, part)) = match (placed(other), placed(one)) {
            (Some(part), _) => (one, part),
            (None, Some(part)) => (other, part),
            (None, None) => return None,
        };
        let bits = u64::from(part.get_type().get_bit_width());
        if offset % 8 != 0 || bits % 8 != 0 {
            return None;
        }
        let cleared = (rest.as_instruction())
            .filter(|and| and.get_opcode() == InstructionOpcode::And)
            .and_then(|and| {
                let mask = int(operand(and, 1)).filter(|mask| mask.is_const())?;
                (mask == all_but(mask.get_type(), offset, bits)).then(|| int(operand(and, 0)))?
            });
        if cleared.is_none() {
            bare.push(parts.len());
        }
        parts.push((offset / 8, part));
        at = cleared.unwrap_or(rest);
    }
    // What the last was put into may itself be a part and zeros.
    if let Some((offset, part)) = placed(at) {
        if offset % 8 == 0 && part.get_type().get_bit_width().is_multiple_of(8) {
            bare.push(parts.len());
            parts.push((offset / 8, part));
            at = at.get_type().const_zero();
        }
    }
    if parts.is_empty() {
        return None;
    }
    // Zeros were there before a part that nothing cleared the place of.
    let bytes = |(byte, part): &(u64, IntValue<'_>)| {
        *byte..*byte + u64::from(part.get_type().get_bit_width() / 8)
    };
    if !bare.is_empty() {
        // A constant may have them: clearing them again leaves it as it is.
        let zeros = |index: &usize| {
            let (byte, part) = parts[*index];
            let bits = u64::from(part.get_type().get_bit_width());
            let cleared = builder.build_and(at, all_but(at.get_type(), byte * 8, bits), "");
            cleared == Ok(at)
        };
        if !at.is_const() || !(at.is_null() || bare.iter().all(zeros)) {
            return None;
        }
        // Each byte is written once, or all that is under a part is unknown.
        let mut ranges: Vec<_> = parts.iter().map(bytes).collect();
        ranges.sort_by_key(|range| range.start);
        if ranges.windows(2).any(|pair| pair[1].start < pair[0].end) {
            return None;
        }
    }
    // The innermost was written first.
    parts.reverse();
    Some(Assembled { into: at, parts })
}

/// `part << offset` of a narrower part.
fn placed(value: IntValue<'_>) -> Option<(u64, IntValue<'_>)> {
    let source = value.as_instruction()?;
    let (widened, offset) = match source.get_opcode() {
        InstructionOpcode::Shl => {
            let offset = small_constant(int(operand(source, 1))?)?;
            (int(operand(source, 0))?.as_instruction()?, offset)
        }
        _ => (source, 0),
    };
    if widened.get_opcode() != InstructionOpcode::ZExt {
        return None;
    }
    let part = int(operand(widened, 0))?;
    let end = offset + u64::from(part.get_type().get_bit_width());
    (end <= u64::from(value.get_type().get_bit_width())).then_some((offset, part))
}

/// The constant with zeros in the `bits` bits from `offset` on, and ones.
fn all_but(ty: IntType<'_>, offset: u64, bits: u64) -> IntValue<'_> {
    let mut words = vec![u64::MAX; ty.get_bit_width().div_ceil(64) as usize];
    for bit in offset..offset + bits {
        words[bit as usize / 64] &= !(1 << (bit % 64));
    }
    ty.const_int_arbitrary_precision(&words)
}

fn int(value: Option<BasicValueEnum<'_>>) -> Option<IntValue<'_>> {
    match value? {
        BasicValueEnum::IntValue(value) => Some(value),
        _ => None,
    }
}

fn wide(value: Option<IntValue<'_>>) -> Option<IntValue<'_>> {
    value.filter(|value| in_memory(value.get_type().get_bit_width()))
}

fn operand(instruction: InstructionValue<'_>, index: u32) -> Option<BasicValueEnum<'_>> {
    match instruction.get_operand(index)? {
        Operand::Value(value) => Some(value),
        Operand::Block(_) => None,
    }
}

fn pointer(value: Option<BasicValueEnum<'_>>) -> Option<PointerValue<'_>> {
    match value? {
        BasicValueEnum::PointerValue(pointer) => Some(pointer),
        _ => None,
    }
}

/// The number a constant is, if it fits 64 bits. (A longer one has no
/// `get_zero_extended_constant`.)
fn small_constant(value: IntValue<'_>) -> Option<u64> {
    if !value.is_const() {
        return None;
    }
    let ty = value.get_type().get_context().i64_type();
    let small = value.const_truncate(ty);
    let number = small.get_zero_extended_constant()?;
    (value.get_type().const_int(number, false) == value).then_some(number)
}

/// The name of the function a call calls.
fn callee(call: InstructionValue<'_>) -> Option<String> {
    let callee = pointer(operand(call, call.get_num_operands().checked_sub(1)?))?;
    Some(callee.get_name().to_string_lossy().into_owned())
}

/// The global or `alloca` that `at` points into, or an address that could be
/// in any.
fn object(at: PointerValue<'_>) -> LLVMValueRef {
    let mut at = at.as_value_ref();
    // SAFETY: `at` is a value of a live module, and only an address
    // computation is asked for its operands, which has its base first.
    unsafe {
        while (!LLVMIsAInstruction(at).is_null()
            && LLVMGetInstructionOpcode(at) == LLVMOpcode::LLVMGetElementPtr)
            || (!LLVMIsAConstantExpr(at).is_null()
                && LLVMGetConstOpcode(at) == LLVMOpcode::LLVMGetElementPtr)
        {
            at = LLVMGetOperand(at, 0);
        }
    }
    at
}

/// Whether `object` is memory of its own, apart from every other such object.
fn is_known(object: LLVMValueRef) -> bool {
    // SAFETY: `object` is a value of a live module.
    unsafe { !LLVMIsAGlobalVariable(object).is_null() || !LLVMIsAAllocaInst(object).is_null() }
}

/// Whether nothing between `load` and `at` may have written to `held`, as far
/// back as the one way to `at` goes.
fn unwritten_since(
    load: InstructionValue<'_>,
    held: LLVMValueRef,
    at: InstructionValue<'_>,
) -> bool {
    let mut block = at.get_parent();
    let mut before = at.get_previous_instruction();
    let mut blocks = BLOCKS_BACK;
    loop {
        let Some(instruction) = before else {
            blocks -= 1;
            block = block.filter(|_| blocks > 0).and_then(only_predecessor);
            before = match block {
                Some(block) => block.get_last_instruction(),
                None => return false,
            };
            continue;
        };
        if instruction == load {
            return true;
        }
        if may_write(instruction, held) {
            return false;
        }
        before = instruction.get_previous_instruction();
    }
}

/// Whether `instruction` may write to `held`.
fn may_write(instruction: InstructionValue<'_>, held: LLVMValueRef) -> bool {
    let reaches = |to: Option<PointerValue<'_>>| {
        let Some(to) = to.map(object) else {
            return true;
        };
        to == held || !is_known(to) || !is_known(held)
    };
    match instruction.get_opcode() {
        InstructionOpcode::Store => reaches(pointer(operand(instruction, 1))),
        InstructionOpcode::Call => {
            let Some(callee) = callee(instruction) else {
                return true;
            };
            if ["llvm.memcpy.", "llvm.memmove.", "llvm.memset."]
                .iter()
                .any(|name| callee.starts_with(name))
            {
                return reaches(pointer(operand(instruction, 0)));
            }
            // A reader of a signal writes nothing, and staging one only what
            // is pending, which no process loads whole.
            !(callee.starts_with("sx.process.read.") || callee == "sx_read_word" || {
                // SAFETY: a value of a live module.
                let mut length = 0;
                let name = unsafe {
                    let name = LLVMGetValueName2(held, &mut length);
                    std::slice::from_raw_parts(name.cast::<u8>(), length)
                };
                callee.starts_with("sx.process.stage.") && matches!(name, b"cur" | b"old")
            })
        }
        InstructionOpcode::AtomicRMW
        | InstructionOpcode::AtomicCmpXchg
        | InstructionOpcode::Invoke
        | InstructionOpcode::CallBr => true,
        _ => false,
    }
}

/// The block that alone leads to `block`.
fn only_predecessor(block: BasicBlock<'_>) -> Option<BasicBlock<'_>> {
    let edge = block.get_first_use()?;
    if edge.get_next_use().is_some() {
        return None;
    }
    match edge.get_user() {
        AnyValueEnum::InstructionValue(branch) => branch.get_parent(),
        _ => None,
    }
}
