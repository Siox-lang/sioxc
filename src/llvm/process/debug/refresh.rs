//! What a debugger reads in a layout of its own, kept as the simulation has it.
//!
//! At each source boundary `sx.debug.refresh` copies what changed since the one
//! before, so that every buffer is then what its source is. A signal is marked
//! where it gets a value (`Codegen::show_signal`), a state of a process where
//! the module stores to it, which is looked up in the module once all of it is
//! there. What is copied from is the same for signals and states: a constant
//! address and a function for each layout.

use super::*;
use inkwell::llvm_sys::core::{
    LLVMGetCalledValue, LLVMGetFirstUse, LLVMGetInstructionOpcode, LLVMGetInstructionParent,
    LLVMGetNextInstruction, LLVMGetNextUse, LLVMGetNumOperands, LLVMGetOperand, LLVMGetUser,
    LLVMGetValueName2, LLVMIsAAllocaInst, LLVMIsAConstantExpr, LLVMIsAFunction, LLVMIsAInstruction,
    LLVMIsDeclaration,
};
use inkwell::llvm_sys::debuginfo::{LLVMInstructionGetDebugLoc, LLVMInstructionSetDebugLoc};
use inkwell::llvm_sys::prelude::LLVMValueRef;
use inkwell::llvm_sys::LLVMOpcode;

/// Takes the number of a source that has another value.
pub(in crate::llvm) const MARK: &str = "sx.debug.mark";
/// Takes all of them, after a reset.
pub(in crate::llvm) const MARK_ALL: &str = "sx.debug.mark.all";
const REFRESH: &str = "sx.debug.refresh";
/// The copies in the order they are made, and a bit for each that is due.
const COPIES: &str = "sx.debug.copies";
const DUE: &str = "sx.debug.due";
/// The first word of those with a bit set, and the one after the last.
const FROM: &str = "sx.debug.due.from";
const TO: &str = "sx.debug.due.to";
/// The copies of each source, and where those of each begin.
const SHOWN: &str = "sx.debug.shown";
const FIRST: &str = "sx.debug.shown.first";

/// A buffer and what it shows: a value, or beside its codes its symbols.
pub(super) struct Mirror<'ctx> {
    pub source: Source,
    pub metadata: Option<Source>,
    pub layout: SourceLayout,
    pub buffer: GlobalValue<'ctx>,
    pub logic: bool,
}

#[derive(Clone)]
pub(super) enum Source {
    Signal(SignalId),
    State(String),
}

/// The shape of what is copied: whether by symbols, the layout, and the first
/// bit in its byte of the value and of the codes.
pub(super) type CopyKey = (bool, SourceLayout, u32, Option<u32>);

impl<'ctx> DebugInfo<'ctx, '_> {
    /// Declare what the code before the end of the module calls.
    pub(super) fn declare_refresh(&self, module: &Module<'ctx>) {
        if module.get_function(REFRESH).is_some() {
            return;
        }
        let void = self.context.void_type();
        let word = self.context.i32_type();
        let ty = void.fn_type(&[], false);
        let refresh = module.add_function(REFRESH, ty, Some(Linkage::Internal));
        self.refresh.set(Some(refresh));
        module.add_function(MARK_ALL, ty, Some(Linkage::Internal));
        let ty = void.fn_type(&[word.into()], false);
        module.add_function(MARK, ty, Some(Linkage::Internal));
    }

    /// Where `source` is: its global, and its first bit there.
    fn place(
        &self,
        module: &Module<'ctx>,
        design: &Design,
        source: &Source,
    ) -> (GlobalValue<'ctx>, u64) {
        let (name, bit) = match source {
            Source::Signal(signal) => ("cur", self.signal_bits(design, *signal)),
            Source::State(name) => (name.as_str(), 0),
        };
        (module.get_global(name).expect("declared state"), bit)
    }

    /// Write `sx.debug.refresh` and what tells it of changes. The module has to
    /// be whole but for these.
    pub(super) fn emit_refresh(&self, module: &Module<'ctx>, design: &Design) {
        let Some(refresh) = self.refresh.get() else {
            return;
        };
        let mirrors = self.mirrors.borrow();
        let signals = design.signals.len() as u32;
        // The states follow the signals.
        let mut states: HashMap<&str, u32> = HashMap::new();
        for source in
            (mirrors.iter()).flat_map(|mirror| [Some(&mirror.source), mirror.metadata.as_ref()])
        {
            if let Some(Source::State(name)) = source {
                let next = signals + states.len() as u32;
                states.entry(name).or_insert(next);
            }
        }
        let sources = signals + states.len() as u32;
        // The first buffer can be of a process, declared after what writes the
        // signals: none of those has one then.
        let shows_signals =
            (mirrors.iter()).any(|mirror| matches!(mirror.source, Source::Signal(_)));
        debug_assert_eq!(
            shows_signals.then(|| unmarked_writer(module)).flatten(),
            None,
            "a debugger is not told of it"
        );
        // One whose writers are not all known is copied each time.
        let mark = module
            .get_function(MARK)
            .expect("declared with the refresh");
        let mut always = vec![false; sources as usize];
        for (name, &number) in &states {
            let state = module.get_global(name).expect("declared state");
            let mut writers = Vec::new();
            if find_writers(state.as_value_ref(), &mut writers) {
                for writer in writers {
                    self.mark_after(writer, mark, number);
                }
            } else {
                always[number as usize] = true;
            }
        }
        // One stopped at while they are made, by a watchpoint, shows those
        // before it: values first, then symbols.
        let order = (mirrors.iter().filter(|mirror| !mirror.logic))
            .chain(mirrors.iter().filter(|mirror| mirror.logic));
        let mut copies = Vec::with_capacity(mirrors.len());
        let mut shown = vec![Vec::new(); sources as usize];
        let mut each_time = Vec::new();
        for mirror in order {
            let copy = copies.len() as u32;
            copies.push(self.copy_row(module, design, mirror));
            for source in [Some(&mirror.source), mirror.metadata.as_ref()]
                .into_iter()
                .flatten()
            {
                let number = match source {
                    Source::Signal(signal) => design.stored(*signal).0,
                    Source::State(name) => states[name.as_str()],
                };
                shown[number as usize].push(copy);
                if always[number as usize] {
                    each_time.push(copy);
                }
            }
        }
        self.emit_marks(module, &shown, copies.len() as u32);
        self.emit_copies(module, refresh, &copies, &each_time);
    }

    /// Call `mark` for the source `number` after `writer`, on its line.
    fn mark_after(&self, writer: LLVMValueRef, mark: FunctionValue<'ctx>, number: u32) {
        let builder = self.context.create_builder();
        let number = self.context.i32_type().const_int(u64::from(number), false);
        // SAFETY: a store or a call of the live module, which ends no block.
        unsafe {
            let next = LLVMGetNextInstruction(writer);
            builder.position_before(&inkwell::values::InstructionValue::new(next));
            let call = builder.build_call(mark, &[number.into()], "").unwrap();
            let line = LLVMInstructionGetDebugLoc(writer);
            if !line.is_null() {
                LLVMInstructionSetDebugLoc(call.as_value_ref(), line);
            }
        }
    }

    /// What makes one copy: the function, the buffer, the value and the codes.
    fn copy_row(
        &self,
        module: &Module<'ctx>,
        design: &Design,
        mirror: &Mirror<'ctx>,
    ) -> inkwell::values::StructValue<'ctx> {
        let byte = self.context.i8_type();
        let at = |(global, bit): (GlobalValue<'ctx>, u64)| {
            let offset = self.context.i64_type().const_int(bit / 8, false);
            // SAFETY: a byte of the state.
            unsafe {
                global
                    .as_pointer_value()
                    .const_in_bounds_gep(byte, &[offset])
            }
        };
        let value = self.place(module, design, &mirror.source);
        let codes = (mirror.metadata.as_ref()).map(|source| self.place(module, design, source));
        let copy = self.copier(
            module,
            design,
            mirror,
            (value.1 % 8) as u32,
            codes.map(|(_, bit)| (bit % 8) as u32),
        );
        let none = self.context.ptr_type(AddressSpace::default()).const_null();
        self.context.const_struct(
            &[
                copy.as_global_value().as_pointer_value().into(),
                mirror.buffer.as_pointer_value().into(),
                at(value).into(),
                codes.map_or(none, at).into(),
            ],
            false,
        )
    }

    /// The function that copies the layout of `mirror` from an address, where a
    /// signal of a bitpacked design can start inside a byte.
    fn copier(
        &self,
        module: &Module<'ctx>,
        design: &Design,
        mirror: &Mirror<'ctx>,
        shift: u32,
        codes_shift: Option<u32>,
    ) -> FunctionValue<'ctx> {
        let shape = logic::layout_shape(&mirror.layout);
        let key = (mirror.logic, shape, shift, codes_shift);
        if let Some(copy) = self.copiers.borrow().get(&key) {
            return *copy;
        }
        let pointer = self.context.ptr_type(AddressSpace::default());
        let ty = (self.context.void_type()).fn_type(&[pointer.into(); 3], false);
        let name = format!("sx.debug.copy.{}", self.copiers.borrow().len());
        let copy = module.add_function(&name, ty, Some(Linkage::Internal));
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(copy, "entry"));
        let given = |at| copy.get_nth_param(at).unwrap().into_pointer_value();
        let load = |at, width: u32, shift: u32| {
            let bits = std::num::NonZeroU32::new((width + shift).div_ceil(8) * 8).unwrap();
            let ty = self.context.custom_width_int_type(bits).unwrap();
            let load = builder.build_load(ty, given(at), "debug.packed").unwrap();
            let load = load.into_int_value();
            load.as_instruction().unwrap().set_alignment(1).unwrap();
            extract_region(&builder, load, shift, width).unwrap()
        };
        let layout = &mirror.layout;
        let width = layout.packed_width().unwrap();
        let value = load(1, width, shift);
        if mirror.logic {
            let codes = codes_shift.map(|shift| load(2, companion_width(width).unwrap(), shift));
            self.copy_logic_fields(&builder, design, given(0), value, codes, layout);
        } else {
            self.copy_fields(&builder, given(0), value, layout, &mut 0, &mut 0);
        }
        builder.build_return(None).unwrap();
        self.copiers.borrow_mut().insert(key, copy);
        copy
    }

    fn table(
        &self,
        module: &Module<'ctx>,
        name: &str,
        value: &dyn inkwell::values::BasicValue<'ctx>,
        constant: bool,
    ) {
        let value = value.as_basic_value_enum();
        let global = module.add_global(value.get_type(), None, name);
        global.set_initializer(&value);
        global.set_linkage(Linkage::Internal);
        global.set_constant(constant);
    }

    /// Write the functions that make the copies of a source due, or all: as they
    /// are at the start.
    fn emit_marks(&self, module: &Module<'ctx>, shown: &[Vec<u32>], copies: u32) {
        let (word, long) = (self.context.i32_type(), self.context.i64_type());
        let number = |value: usize| word.const_int(value as u64, false);
        let mut first = vec![number(0)];
        let mut lists = Vec::new();
        for copies in shown {
            lists.extend(copies.iter().map(|&copy| number(copy as usize)));
            first.push(number(lists.len()));
        }
        self.table(module, FIRST, &word.const_array(&first), true);
        self.table(module, SHOWN, &word.const_array(&lists), true);
        let all = bits(copies, 0..copies);
        let (none, words) = (number(0), number(all.len()));
        let all: Vec<_> = (all.into_iter())
            .map(|bits| long.const_int(bits, false))
            .collect();
        let all = long.const_array(&all);
        self.table(module, DUE, &all, false);
        self.table(module, FROM, &none, false);
        self.table(module, TO, &words, false);
        let global = |name| module.get_global(name).unwrap().as_pointer_value();
        let builder = self.context.create_builder();

        let mark = module.get_function(MARK).unwrap();
        builder.position_at_end(self.context.append_basic_block(mark, "entry"));
        let source = mark.get_first_param().unwrap().into_int_value();
        let next = builder.build_int_add(source, number(1), "").unwrap();
        let [from, to] = [source, next].map(|at| self.word(&builder, global(FIRST), at));
        self.each(&builder, mark, from, to, |at| {
            let copy = self.word(&builder, global(SHOWN), at);
            let at = (builder.build_right_shift(copy, number(6), false, "")).unwrap();
            let bit = builder.build_and(copy, number(63), "").unwrap();
            let bit = builder.build_int_z_extend(bit, long, "").unwrap();
            let bit = (builder.build_left_shift(long.const_int(1, false), bit, "")).unwrap();
            let due = self.item(&builder, long.into(), global(DUE), at);
            let held = builder.build_load(long, due, "").unwrap().into_int_value();
            let held = builder.build_or(held, bit, "").unwrap();
            builder.build_store(due, held).unwrap();
            let after = builder.build_int_add(at, number(1), "").unwrap();
            for (name, value, order) in [
                (FROM, at, IntPredicate::ULT),
                (TO, after, IntPredicate::UGT),
            ] {
                let held = self.word(&builder, global(name), none);
                let wider = builder.build_int_compare(order, value, held, "").unwrap();
                let value = builder.build_select(wider, value, held, "").unwrap();
                builder.build_store(global(name), value).unwrap();
            }
        });
        builder.build_return(None).unwrap();

        let mark_all = module.get_function(MARK_ALL).unwrap();
        builder.position_at_end(self.context.append_basic_block(mark_all, "entry"));
        self.table(module, "sx.debug.due.all", &all, true);
        let size = all.get_type().size_of().unwrap();
        (builder.build_memcpy(global(DUE), 8, global("sx.debug.due.all"), 8, size)).unwrap();
        builder.build_store(global(FROM), none).unwrap();
        builder.build_store(global(TO), words).unwrap();
        builder.build_return(None).unwrap();
    }

    /// Write `refresh`: the copies that are due, in order. Those of `each_time`
    /// stay so.
    fn emit_copies(
        &self,
        module: &Module<'ctx>,
        refresh: FunctionValue<'ctx>,
        copies: &[inkwell::values::StructValue<'ctx>],
        each_time: &[u32],
    ) {
        let (word, long) = (self.context.i32_type(), self.context.i64_type());
        let pointer = self.context.ptr_type(AddressSpace::default());
        let row = self.context.struct_type(&[pointer.into(); 4], false);
        self.table(module, COPIES, &row.const_array(copies), true);
        let stay = bits(copies.len() as u32, each_time.iter().copied());
        let from = stay
            .iter()
            .position(|bits| *bits != 0)
            .unwrap_or(stay.len());
        let to = stay
            .iter()
            .rposition(|bits| *bits != 0)
            .map_or(0, |last| last + 1);
        let stay: Vec<_> = (stay.into_iter())
            .map(|bits| long.const_int(bits, false))
            .collect();
        self.table(module, "sx.debug.due.stay", &long.const_array(&stay), true);

        let global = |name| module.get_global(name).unwrap().as_pointer_value();
        let builder = self.context.create_builder();
        let [entry, bit, copy, after] = ["refresh", "bit", "copy", "after"]
            .map(|name| self.context.append_basic_block(refresh, name));
        builder.position_at_end(entry);
        let [first, last] =
            [FROM, TO].map(|name| self.word(&builder, global(name), word.const_zero()));
        for (name, value) in [(FROM, from), (TO, to)] {
            let value = word.const_int(value as u64, false);
            builder.build_store(global(name), value).unwrap();
        }
        self.each(&builder, refresh, first, last, |at| {
            let before = builder.get_insert_block().unwrap();
            let due = self.item(&builder, long.into(), global(DUE), at);
            let set = builder.build_load(long, due, "due").unwrap();
            let stay = self.item(&builder, long.into(), global("sx.debug.due.stay"), at);
            let stay = builder.build_load(long, stay, "").unwrap();
            builder.build_store(due, stay).unwrap();
            builder.build_unconditional_branch(bit).unwrap();
            builder.position_at_end(bit);
            let left = builder.build_phi(long, "left").unwrap();
            let held = left.as_basic_value().into_int_value();
            let more =
                (builder.build_int_compare(IntPredicate::NE, held, long.const_zero(), "")).unwrap();
            builder.build_conditional_branch(more, copy, after).unwrap();
            builder.position_at_end(copy);
            let count = inkwell::intrinsics::Intrinsic::find("llvm.cttz")
                .and_then(|found| found.get_declaration(module, &[long.into()]))
                .expect("an LLVM intrinsic");
            let some = self.context.bool_type().const_all_ones();
            let place = (builder.build_call(count, &[held.into(), some.into()], "")).unwrap();
            let inkwell::values::ValueKind::Basic(place) = place.try_as_basic_value() else {
                unreachable!("a count of zeros is a number");
            };
            let place = (builder.build_int_truncate(place.into_int_value(), word, "")).unwrap();
            let base = (builder.build_left_shift(at, word.const_int(6, false), "")).unwrap();
            let number = builder.build_or(base, place, "").unwrap();
            let made = self.item(&builder, row.into(), global(COPIES), number);
            let made = builder
                .build_load(row, made, "")
                .unwrap()
                .into_struct_value();
            let field = |at| builder.build_extract_value(made, at, "").unwrap();
            let ty = (self.context.void_type()).fn_type(&[pointer.into(); 3], false);
            let given = [field(1).into(), field(2).into(), field(3).into()];
            (builder.build_indirect_call(ty, field(0).into_pointer_value(), &given, "")).unwrap();
            let lower = (builder.build_int_sub(held, long.const_int(1, false), "")).unwrap();
            let next = builder.build_and(held, lower, "").unwrap();
            left.add_incoming(&[(&set, before), (&next, copy)]);
            builder.build_unconditional_branch(bit).unwrap();
            builder.position_at_end(after);
        });
        self.refresh_strings(module, &builder);
        builder.build_return(None).unwrap();
    }

    fn word(
        &self,
        builder: &Builder<'ctx>,
        base: PointerValue<'ctx>,
        at: IntValue<'ctx>,
    ) -> IntValue<'ctx> {
        let word = self.context.i32_type();
        let at = self.item(builder, word.into(), base, at);
        builder.build_load(word, at, "").unwrap().into_int_value()
    }

    fn item(
        &self,
        builder: &Builder<'ctx>,
        ty: inkwell::types::BasicTypeEnum<'ctx>,
        base: PointerValue<'ctx>,
        at: IntValue<'ctx>,
    ) -> PointerValue<'ctx> {
        // SAFETY: the tables are as long as what counts them.
        unsafe { builder.build_in_bounds_gep(ty, base, &[at], "") }.unwrap()
    }

    /// Emit `body` for each number from `from` to before `to`.
    fn each(
        &self,
        builder: &Builder<'ctx>,
        function: FunctionValue<'ctx>,
        from: IntValue<'ctx>,
        to: IntValue<'ctx>,
        body: impl FnOnce(IntValue<'ctx>),
    ) {
        let word = self.context.i32_type();
        let before = builder.get_insert_block().unwrap();
        let [test, run, done] = ["each", "each.run", "each.done"]
            .map(|name| self.context.append_basic_block(function, name));
        builder.build_unconditional_branch(test).unwrap();
        builder.position_at_end(test);
        let at = builder.build_phi(word, "at").unwrap();
        let number = at.as_basic_value().into_int_value();
        let more = (builder.build_int_compare(IntPredicate::ULT, number, to, "more")).unwrap();
        builder.build_conditional_branch(more, run, done).unwrap();
        builder.position_at_end(run);
        body(number);
        let next = (builder.build_int_add(number, word.const_int(1, false), "next")).unwrap();
        at.add_incoming(&[
            (&from, before),
            (&next, builder.get_insert_block().unwrap()),
        ]);
        builder.build_unconditional_branch(test).unwrap();
        builder.position_at_end(done);
    }
}

/// The bits `set` of `count`, in words of 64.
fn bits(count: u32, set: impl IntoIterator<Item = u32>) -> Vec<u64> {
    let mut words = vec![0; count.div_ceil(64) as usize];
    for bit in set {
        words[(bit / 64) as usize] |= 1 << (bit % 64);
    }
    words
}

fn users(value: LLVMValueRef) -> impl Iterator<Item = LLVMValueRef> {
    // SAFETY: a value of a live module, whose uses stay while they are read.
    unsafe {
        let mut at = LLVMGetFirstUse(value);
        std::iter::from_fn(move || {
            (!at.is_null()).then(|| {
                let user = LLVMGetUser(at);
                at = LLVMGetNextUse(at);
                user
            })
        })
    }
}

/// Add to `writers` what can store where `pointer` points or, from it, further
/// on. False if it goes where that cannot be told.
fn find_writers(pointer: LLVMValueRef, writers: &mut Vec<LLVMValueRef>) -> bool {
    // SAFETY: values of a live module.
    users(pointer).all(|user| unsafe {
        if !LLVMIsAConstantExpr(user).is_null() {
            return find_writers(user, writers);
        }
        if LLVMIsAInstruction(user).is_null() {
            return false;
        }
        match LLVMGetInstructionOpcode(user) {
            LLVMOpcode::LLVMLoad | LLVMOpcode::LLVMICmp => true,
            LLVMOpcode::LLVMGetElementPtr => find_writers(user, writers),
            LLVMOpcode::LLVMStore if LLVMGetOperand(user, 0) == pointer => {
                // An argument shown by its address, which only a debugger reads.
                let slot = LLVMGetOperand(user, 1);
                !LLVMIsAAllocaInst(slot).is_null()
                    && users(slot).all(|user| {
                        !LLVMIsAInstruction(user).is_null()
                            && LLVMGetInstructionOpcode(user) == LLVMOpcode::LLVMStore
                            && LLVMGetOperand(user, 1) == slot
                    })
            }
            LLVMOpcode::LLVMStore => {
                writers.push(user);
                true
            }
            LLVMOpcode::LLVMCall => {
                // One of the module can stop in a debugger before it returns.
                let called = LLVMIsAFunction(LLVMGetCalledValue(user));
                if !called.is_null() && matches!(value_name(called), b"bcmp" | b"memcmp") {
                    return true;
                }
                writers.push(user);
                !called.is_null() && LLVMIsDeclaration(called) != 0
            }
            _ => false,
        }
    })
}

/// Whether `writer` is a copy to elsewhere than the global `name`.
fn copies_from(writer: LLVMValueRef, name: &str) -> bool {
    // SAFETY: a store or a call of a live module.
    unsafe {
        if LLVMGetInstructionOpcode(writer) != LLVMOpcode::LLVMCall {
            return false;
        }
        let mut to = LLVMGetOperand(writer, 0);
        while (!LLVMIsAInstruction(to).is_null() || !LLVMIsAConstantExpr(to).is_null())
            && LLVMGetNumOperands(to) > 0
        {
            to = LLVMGetOperand(to, 0);
        }
        value_name(to) != name.as_bytes()
    }
}

fn value_name<'a>(value: LLVMValueRef) -> &'a [u8] {
    let mut length = 0;
    // SAFETY: LLVM gives the name and its length, kept as long as the value is.
    unsafe {
        let name = LLVMGetValueName2(value, &mut length);
        std::slice::from_raw_parts(name.cast::<u8>(), length)
    }
}

/// A function that writes the present value of signals and marks none.
fn unmarked_writer(module: &Module<'_>) -> Option<String> {
    let mut writers = Vec::new();
    if !find_writers(module.get_global("cur")?.as_value_ref(), &mut writers) {
        return Some("an address of `cur` that is kept".into());
    }
    let marks = [MARK, MARK_ALL].map(|name| module.get_function(name).unwrap());
    let function = |instruction| {
        // SAFETY: an instruction of a live module, within a function.
        unsafe {
            inkwell::llvm_sys::core::LLVMGetBasicBlockParent(LLVMGetInstructionParent(instruction))
        }
    };
    let told: std::collections::HashSet<_> = (marks.iter())
        .flat_map(|mark| users(mark.as_value_ref()))
        .map(function)
        .collect();
    let writer = writers
        .into_iter()
        .find(|writer| !copies_from(*writer, "cur") && !told.contains(&function(*writer)))?;
    // SAFETY: a function of a live module has a name.
    let name = unsafe { FunctionValue::new(function(writer)) }?;
    Some(name.get_name().to_string_lossy().into_owned())
}
