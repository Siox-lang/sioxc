//! The code of the groups: assignments that run as one process, across the
//! delta cycles they had, where no process can tell (`siox::ir::groups`).
//!
//! Groups are processes of the scheduler with a number after all others, so they
//! run last in their delta cycle, when all that look before them have. Those
//! that are ready together are one process. A group calls the entry of each
//! member in turn. What a member writes has its place at once, for the next
//! member to read: in a build for a debugger the group moves what it staged, in
//! others a copy of the member stores it there (`direct`). The signal has no
//! event and wakes nobody.
//!
//! The next commit hears of it only where a connection carries it on, or where
//! a waveform is written: it lists the signal as changed.

use inkwell::debug_info::DISubprogram;
use inkwell::module::Linkage;
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::{AddressSpace, IntPredicate};

use siox::ir::{ProcessCfg, SignalId};

use super::super::direct::STORE;
use super::super::process::grouped::{BundleEntry, GroupBody};
use super::super::process::DebugInfo;
use super::{Codegen, Slot, STAGED_COUNT};

/// What the groups changed since the last commit, and how many.
const CHANGES: &str = "sx.group.changes";
const COUNT: &str = "sx.group.change.count";
/// Set by the runtime while a waveform is written.
const WAVES: &str = "sx_wave_marks";

impl<'ctx> Codegen<'ctx, '_> {
    pub(super) fn declare_groups(&self) {
        if self.design.run_as_one.is_empty() {
            return;
        }
        let word = self.ctx.i32_type();
        // An entry is written before it counts.
        let list = word.array_type(self.n + 1);
        let global = self.module.add_global(list, None, CHANGES);
        global.set_initializer(&list.const_zero());
        global.set_linkage(Linkage::Internal);
        let global = self.module.add_global(word, None, COUNT);
        global.set_initializer(&word.const_zero());
        global.set_linkage(Linkage::Internal);
        let pointer = self.ctx.ptr_type(AddressSpace::default());
        self.module.add_global(pointer, None, WAVES);
    }

    /// In a commit, before the storages and the wiring: list what the groups
    /// gave a value.
    pub(super) fn commit_groups(&self, commit: FunctionValue<'ctx>) {
        if self.design.run_as_one.is_empty() {
            return;
        }
        let word = self.ctx.i32_type();
        let none = word.const_zero();
        let (list, count) = (self.array_ptr(CHANGES), self.array_ptr(COUNT));
        self.each(commit, none, self.word_at(count, none), |entry| {
            let signal = self.word_at(list, entry);
            let changed = self.ctx.bool_type().const_all_ones();
            super::super::process::record_change(
                self.ctx,
                &self.module,
                &self.builder,
                signal,
                changed,
            );
        });
        self.builder.build_store(count, none).unwrap();
    }

    /// Write the entries of the groups, once those of the processes are there.
    pub(super) fn emit_groups(&self, entries: &[BundleEntry<'ctx>]) {
        if !entries.is_empty() && self.debug.borrow().is_none() {
            self.emit_stores();
        }
        let (byte, word) = (self.ctx.i8_type(), self.ctx.i32_type());
        let one = word.const_int(1, false);
        for entry in entries {
            let function = entry.function;
            let mut before = self.ctx.append_basic_block(function, "entry");
            self.builder.position_at_end(before);
            self.builder.unset_current_debug_location();
            // With a debugger each process has an entry of its own, and so has
            // each bundle: the lines are those of its members.
            let debug = self.debug.borrow();
            let scope = (debug.as_ref()).map(|debug| {
                let first = self.member(&entry.runs[0].0, 0);
                (debug, debug.together(first, function))
            });
            let given = function.get_nth_param(1).expect("a list");
            let given = given.into_pointer_value();
            let staged = self.word_at(self.array_ptr(STAGED_COUNT), word.const_zero());
            // One that is woken alone has a source that changed.
            let alone = matches!(entry.runs[..], [(_, 1)]);
            let mut start = 0;
            for (body, count) in &entry.runs {
                if let Some((debug, scope)) = &scope {
                    let location = debug.location(*scope, self.member(body, 0).span, None);
                    self.builder.set_current_debug_location(location);
                }
                let group = self.ctx.append_basic_block(function, "group");
                self.builder.build_unconditional_branch(group).unwrap();
                self.builder.position_at_end(group);
                let at = self.builder.build_phi(word, "at").unwrap();
                at.add_incoming(&[(&word.const_int(start, false), before)]);
                let index = at.as_basic_value().into_int_value();
                let given = self.pointer_at(given, index);
                let [run, next_group, after] = ["run", "next", "after"]
                    .map(|name| self.ctx.append_basic_block(function, name));
                if alone {
                    self.builder.build_unconditional_branch(run).unwrap();
                } else {
                    let changed = self.changed(body, given);
                    (self.builder)
                        .build_conditional_branch(changed, run, next_group)
                        .unwrap();
                }
                self.builder.position_at_end(run);
                self.run_group(function, body, given, staged, scope.as_ref());
                (self.builder.build_unconditional_branch(next_group)).unwrap();
                self.builder.position_at_end(next_group);
                let next = self.builder.build_int_add(index, one, "next").unwrap();
                at.add_incoming(&[(&next, next_group)]);
                start += u64::from(*count);
                let more = (self.builder)
                    .build_int_compare(
                        IntPredicate::ULT,
                        next,
                        word.const_int(start, false),
                        "more",
                    )
                    .unwrap();
                (self.builder.build_conditional_branch(more, group, after)).unwrap();
                self.builder.position_at_end(after);
                before = after;
            }
            self.builder.build_return(Some(&byte.const_zero())).unwrap();
        }
    }

    /// Member `at` of the group that `body` is of.
    fn member(&self, body: &GroupBody<'ctx>, at: usize) -> &ProcessCfg {
        let member = self.design.run_as_one[body.group].members[at];
        &self.design.process_ir.processes[member.0 as usize]
    }

    /// Item `at` of a list of pointers.
    fn pointer_at(&self, list: PointerValue<'ctx>, at: IntValue<'ctx>) -> PointerValue<'ctx> {
        let pointer = self.ctx.ptr_type(AddressSpace::default());
        let at = self.element(pointer.into(), list, at);
        let item = self.builder.build_load(pointer, at, "item").unwrap();
        item.into_pointer_value()
    }

    /// Whether a source of a group changed in the last commit.
    fn changed(&self, body: &GroupBody<'ctx>, given: PointerValue<'ctx>) -> IntValue<'ctx> {
        let word = self.ctx.i32_type();
        let list = word.const_int(body.members.len() as u64 + 1, false);
        let list = self.pointer_at(given, list);
        let mut changed = self.i64t().const_zero();
        for source in 0..body.sources {
            let id = self.word_at(list, word.const_int(source.into(), false));
            let slot = Slot {
                // An event is as wide for every signal.
                like: SignalId(0),
                at: Some(id),
            };
            let event = self.fit(self.load("event", slot), self.i64t());
            changed = self.builder.build_or(changed, event, "changed").unwrap();
        }
        let none = self.i64t().const_zero();
        (self.builder)
            .build_int_compare(IntPredicate::NE, changed, none, "changed")
            .unwrap()
    }

    /// Run the members of a group, each with what the one before it wrote.
    fn run_group(
        &self,
        function: FunctionValue<'ctx>,
        body: &GroupBody<'ctx>,
        given: PointerValue<'ctx>,
        staged: IntValue<'ctx>,
        scope: Option<&(&DebugInfo<'ctx, '_>, DISubprogram<'ctx>)>,
    ) {
        let (byte, word) = (self.ctx.i8_type(), self.ctx.i32_type());
        let pointer = self.ctx.ptr_type(AddressSpace::default());
        let item = |at: usize| self.pointer_at(given, word.const_int(at as u64, false));
        let signals = item(body.members.len());
        let mut next = 0;
        for (at, member) in body.members.iter().enumerate() {
            let process = self.member(body, at);
            if let Some((debug, scope)) = scope {
                let location = debug.location(*scope, process.span, None);
                self.builder.set_current_debug_location(location);
            }
            let block = word.const_int(u64::from(process.entry.0), false);
            (self.builder)
                .build_indirect_call(
                    byte.fn_type(&[word.into(), pointer.into()], false),
                    member.entry,
                    &[block.into(), item(at).into()],
                    "",
                )
                .unwrap();
            for &(like, carried) in &member.writes {
                let signal = self.word_at(signals, word.const_int(next, false));
                next += 1;
                match scope {
                    Some(_) => self.give(like, signal, carried),
                    None => self.list(function, signal, carried),
                }
            }
            if scope.is_some() {
                // What it staged has its place.
                self.builder
                    .build_store(self.array_ptr(STAGED_COUNT), staged)
                    .unwrap();
            }
        }
    }

    /// Give the signal `id` the value staged for it, if that is another, and
    /// list it where the commit has to hear of it: with a debugger, where a
    /// member is the process as written (`direct`). A function of its own, so
    /// that the lines of the group stay one after the other.
    fn give(&self, like: SignalId, id: IntValue<'ctx>, carried: bool) {
        let kind = if carried { "carried." } else { "" };
        let name = format!("sx.group.give.{kind}i{}", self.signal_width(like));
        let helper = (self.module.get_function(&name))
            .unwrap_or_else(|| self.give_helper(&name, like, carried));
        (self.builder.build_call(helper, &[id.into()], "")).unwrap();
    }

    fn give_helper(&self, name: &str, like: SignalId, carried: bool) -> FunctionValue<'ctx> {
        let from = self.builder.get_insert_block().expect("a block");
        let line = self.builder.get_current_debug_location();
        self.builder.unset_current_debug_location();
        let (function, slot, _) = self.stage_helper(name, None, &[], like);
        let id = slot.at.expect("a run-time signal");
        let byte = self.ctx.i8_type();
        let flag = self.valid_ptr(id);
        let valid = (self.builder.build_load(byte, flag, "valid").unwrap()).into_int_value();
        let valid = (self.builder)
            .build_int_compare(IntPredicate::NE, valid, byte.const_zero(), "valid")
            .unwrap();
        let [given, after] =
            ["given", "after"].map(|name| self.ctx.append_basic_block(function, name));
        (self.builder.build_conditional_branch(valid, given, after)).unwrap();
        self.builder.position_at_end(given);
        self.builder.build_store(flag, byte.const_zero()).unwrap();
        self.move_staged(slot);
        self.show_signal(slot);
        self.list(function, id, carried);
        self.builder.build_unconditional_branch(after).unwrap();
        self.builder.position_at_end(after);
        self.builder.build_return(None).unwrap();
        self.builder.position_at_end(from);
        if let Some(line) = line {
            self.builder.set_current_debug_location(line);
        }
        function
    }

    /// Tell the next commit that a group wrote the signal `id`, if a connection
    /// carries it on or a waveform is written.
    fn list(&self, function: FunctionValue<'ctx>, id: IntValue<'ctx>, carried: bool) {
        let word = self.ctx.i32_type();
        let [listed, after] =
            ["listed", "after"].map(|name| self.ctx.append_basic_block(function, name));
        if carried {
            self.builder.build_unconditional_branch(listed).unwrap();
        } else {
            let pointer = self.ctx.ptr_type(AddressSpace::default());
            let waves = (self.builder)
                .build_load(pointer, self.array_ptr(WAVES), "waves")
                .unwrap()
                .into_pointer_value();
            let none = self.builder.build_is_null(waves, "none").unwrap();
            (self.builder.build_conditional_branch(none, after, listed)).unwrap();
        }
        self.builder.position_at_end(listed);
        let count_at = self.array_ptr(COUNT);
        let count = self.word_at(count_at, word.const_zero());
        let entry = self.element(word.into(), self.array_ptr(CHANGES), count);
        self.builder.build_store(entry, id).unwrap();
        let next = (self.builder)
            .build_int_add(count, word.const_int(1, false), "next")
            .unwrap();
        self.builder.build_store(count_at, next).unwrap();
        self.builder.build_unconditional_branch(after).unwrap();
        self.builder.position_at_end(after);
    }

    /// For each helper that stages a write one that stores it (`direct`).
    fn emit_stores(&self) {
        let (word, i64) = (self.ctx.i32_type(), self.i64t());
        let mut widths = std::collections::HashSet::new();
        for like in self.stored_signals().map(SignalId) {
            let width = self.signal_width(like);
            if !widths.insert(width) {
                continue;
            }
            let ty = self.value_ty(width);
            let name = |kind: &str| format!("{STORE}{kind}i{width}");
            let done = || self.builder.build_return(None).unwrap();

            let (_, slot, values) = self.stage_helper(&name(""), None, &[ty], like);
            self.store("cur", slot, values[0]);
            done();

            let (_, slot, values) = self.stage_helper(&name("masked."), Some(ty), &[ty, ty], like);
            let merged = self.merged(self.load("cur", slot), values[0], values[1]);
            self.store("cur", slot, merged);
            self.builder.build_return(Some(&merged)).unwrap();

            if super::super::wide::in_memory(width) {
                let pointer = self.ctx.ptr_type(AddressSpace::default());
                let ty = (self.ctx.void_type()).fn_type(&[word.into(), pointer.into()], false);
                let function =
                    (self.module).add_function(&name("from."), ty, Some(Linkage::Internal));
                let entry = self.ctx.append_basic_block(function, "entry");
                self.builder.position_at_end(entry);
                let parameter = |at| function.get_nth_param(at).expect("a parameter");
                let slot = Slot {
                    like,
                    at: Some(parameter(0).into_int_value()),
                };
                let from = parameter(1).into_pointer_value();
                self.copy(self.wide_ptr("cur", slot), from, width);
                done();
            }
            if super::super::whole_words(width) {
                let (_, slot, values) = self.stage_helper(&name("word."), None, &[word, i64], like);
                let place = self.word_slot_ptr("cur", slot, values[0]);
                let stored = self.builder.build_store(place, values[1]).unwrap();
                stored.set_alignment(1).unwrap();
                done();
            }
            if super::super::masked_words(width) {
                let (_, slot, values) =
                    self.stage_helper(&name("word.masked."), None, &[word, i64, i64], like);
                let bits = [values[1], values[2]];
                let (place, [value, mask]) = self.masked_word("cur", slot, values[0], bits);
                let held = self.builder.build_load(i64, place, "held").unwrap();
                let held = held.into_int_value();
                (held.as_instruction().expect("a load"))
                    .set_alignment(1)
                    .unwrap();
                let merged = self.merged(held, value, mask);
                let stored = self.builder.build_store(place, merged).unwrap();
                stored.set_alignment(1).unwrap();
                done();
            }
        }
    }

    /// `value` where `mask` has a one, and `held` where it has none.
    fn merged(
        &self,
        held: IntValue<'ctx>,
        value: IntValue<'ctx>,
        mask: IntValue<'ctx>,
    ) -> IntValue<'ctx> {
        let keep = self.builder.build_not(mask, "keep").unwrap();
        let kept = self.builder.build_and(held, keep, "kept").unwrap();
        let value = self.builder.build_and(value, mask, "replaced").unwrap();
        self.builder.build_or(kept, value, "merged").unwrap()
    }

    fn move_staged(&self, slot: Slot<'ctx>) {
        let width = self.signal_width(slot.like);
        if super::super::wide::in_memory(width) {
            let [to, from] = ["cur", "pending"].map(|arr| self.wide_ptr(arr, slot));
            return self.copy(to, from, width);
        }
        self.store("cur", slot, self.load("pending", slot));
    }
}
