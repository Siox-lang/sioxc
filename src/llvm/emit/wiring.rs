//! The part of a commit that carries values on through the wiring: see
//! `siox::ir::wiring`.

use inkwell::module::Linkage;
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::IntPredicate;
use siox::ir::{ProcessActivation, ProcessId, ProcessSensitivity, SignalId};

use super::Codegen;

/// Whether the wiring has yet to run since the last reset, and the root that
/// was reset.
const FRESH: &str = "sx.wiring.fresh";
const ROOT: &str = "sx.wiring.root";
const READY: &str = "sx.wiring.ready";
/// Runs the wiring of a commit, and gives the storages their values.
const RUN: &str = "sx.process.wiring";
const RUN_READY: &str = "sx.wiring.run";

impl<'ctx> Codegen<'ctx, '_> {
    /// The signals that only the wiring writes, which it commits itself.
    pub(super) fn wired_signals(&self) -> std::collections::BTreeSet<u32> {
        let ir = &self.design.process_ir;
        let runs: std::collections::BTreeSet<u32> = self.wiring.all().map(|id| id.0).collect();
        let runs = &runs;
        let written = |wired: bool| {
            (ir.processes.iter())
                .filter(move |process| runs.contains(&process.id.0) == wired)
                .flat_map(|process| self.design.written_signals(process))
        };
        let mut signals: std::collections::BTreeSet<u32> = written(true).collect();
        for signal in written(false) {
            signals.remove(&signal);
        }
        for binding in (ir.storages.iter()).flat_map(|storage| &storage.bindings) {
            let signal = self.design.stored(binding.signal).0;
            signals.remove(&signal);
            if let Some(&companion) = self.design.meta_of.get(&binding.signal.0) {
                signals.remove(&self.design.stored(SignalId(companion)).0);
            }
        }
        signals
    }

    pub(super) fn declare_wiring(&self) {
        if self.wiring.is_empty() {
            return;
        }
        let (byte, word) = (self.ctx.i8_type(), self.ctx.i32_type());
        for (name, ty) in [(FRESH, byte), (ROOT, word)] {
            let global = self.module.add_global(ty, None, name);
            global.set_initializer(&ty.const_zero());
            global.set_linkage(Linkage::Internal);
        }
        let ty = self.ctx.void_type().fn_type(&[], false);
        (self.module).add_function(RUN, ty, Some(Linkage::Internal));
    }

    /// Have the next commit run all the wiring of `root`, which reset.
    pub(super) fn reset_wiring(&self, root: IntValue<'ctx>) {
        if self.wiring.is_empty() {
            return;
        }
        for (name, value) in [
            (FRESH, self.ctx.i8_type().const_int(1, false)),
            (ROOT, root),
        ] {
            let global = self.module.get_global(name).expect("declared wiring state");
            (self.builder.build_store(global.as_pointer_value(), value)).unwrap();
        }
    }

    /// Give the storages of tests, and the wiring, the values just committed.
    pub(super) fn commit_storages_and_wiring(&self) {
        let name = match self.wiring.is_empty() {
            true => "sx.process.commit.storage",
            false => RUN,
        };
        let function = self
            .module
            .get_function(name)
            .expect("declared commit part");
        self.builder.build_call(function, &[], "").unwrap();
    }

    /// Emit what [`Self::declare_wiring`] declares, once the processes are.
    ///
    /// Few signals change in one commit, so the wires to run come from the
    /// list of changes and not from a test of each. A wire's bit in the ready
    /// set is its place in the order, and it only wakes later ones: one pass
    /// from the lowest bit runs each once.
    pub(super) fn emit_wiring(&self) {
        let Some(function) = self.module.get_function(RUN) else {
            return;
        };
        let i64 = self.i64t();
        // The wires that wait for the storages start a word of their own.
        let first_late = self.wiring.signals.len().div_ceil(64);
        let mut places: Vec<Option<ProcessId>> =
            self.wiring.signals.iter().copied().map(Some).collect();
        places.resize(first_late * 64, None);
        places.extend(self.wiring.storages.iter().copied().map(Some));
        let words = places.len().div_ceil(64);
        self.emit_run_ready(&places, words);

        self.builder
            .position_at_end(self.ctx.append_basic_block(function, "entry"));
        self.builder.unset_current_debug_location();
        // After a reset every wire runs. One that reads a storage always does:
        // the storages say what changed only after the signals have.
        let mut all = vec![0u64; words];
        let mut always = vec![0u64; words];
        for (place, id) in places.iter().enumerate() {
            let Some(id) = id else { continue };
            let bit = 1 << (place % 64);
            all[place / 64] |= bit;
            if (self.wire_reads(*id).iter())
                .any(|read| matches!(read, ProcessSensitivity::Storage(_)))
            {
                always[place / 64] |= bit;
            }
        }
        let start = self.ctx.append_basic_block(function, "start");
        let run = self.ctx.append_basic_block(function, "run");
        let fresh = self.fresh_wiring();
        (self.builder.build_conditional_branch(fresh, start, run)).unwrap();
        self.builder.position_at_end(start);
        let ready = self.wiring_global(READY);
        for (word, bits) in all.iter().enumerate() {
            let index = self.ctx.i32_type().const_int(word as u64, false);
            let at = self.element(i64.into(), ready, index);
            self.builder
                .build_store(at, i64.const_int(*bits, false))
                .unwrap();
        }
        self.builder.build_unconditional_branch(run).unwrap();
        self.builder.position_at_end(run);
        for (word, bits) in always.iter().enumerate().filter(|(_, bits)| **bits != 0) {
            let index = self.ctx.i32_type().const_int(word as u64, false);
            self.set_ready(index, i64.const_int(*bits, false));
        }
        let run_ready = (self.module.get_function(RUN_READY)).expect("the ready wires");
        let word = self.ctx.i32_type();
        let pass = |from: usize, to: usize, seen: IntValue<'ctx>| {
            let bounds = [from, to].map(|bound| word.const_int(bound as u64, false).into());
            self.builder
                .build_call(run_ready, &[bounds[0], bounds[1], seen.into()], "seen")
                .unwrap()
                .try_as_basic_value()
                .expect_basic("the changes seen")
                .into_int_value()
        };
        let seen = pass(0, first_late, word.const_zero());
        let storages = (self.module.get_function("sx.process.commit.storage"))
            .expect("process storage commit declaration");
        self.builder.build_call(storages, &[], "").unwrap();
        if words > first_late {
            pass(first_late, words, seen);
        }
        self.builder
            .build_store(self.wiring_global(FRESH), self.ctx.i8_type().const_zero())
            .unwrap();
        self.builder.build_return(None).unwrap();
    }

    fn wiring_global(&self, name: &str) -> PointerValue<'ctx> {
        (self.module.get_global(name))
            .expect("declared wiring state")
            .as_pointer_value()
    }

    fn fresh_wiring(&self) -> IntValue<'ctx> {
        let byte = self.ctx.i8_type();
        let fresh = (self.builder)
            .build_load(byte, self.wiring_global(FRESH), "fresh")
            .unwrap()
            .into_int_value();
        self.builder
            .build_int_compare(IntPredicate::NE, fresh, byte.const_zero(), "fresh")
            .unwrap()
    }

    fn wire_reads(&self, id: ProcessId) -> &[ProcessSensitivity] {
        match &self.design.process_ir.processes[id.0 as usize].activation {
            ProcessActivation::Reactive { sensitivity } => sensitivity,
            _ => unreachable!("wiring is reactive"),
        }
    }

    fn set_ready(&self, word: IntValue<'ctx>, bits: IntValue<'ctx>) {
        let at = self.element(self.i64t().into(), self.wiring_global(READY), word);
        let ready = (self.builder.build_load(self.i64t(), at, "ready"))
            .unwrap()
            .into_int_value();
        let ready = self.builder.build_or(ready, bits, "ready").unwrap();
        self.builder.build_store(at, ready).unwrap();
    }

    /// Emit `i32 (from, to, seen)`: run the ready wires of the words `from` up
    /// to `to`, and those they wake. `seen` counts the changes looked at, and
    /// is returned as it then is.
    fn emit_run_ready(&self, places: &[Option<ProcessId>], words: usize) {
        let (word, i64) = (self.ctx.i32_type(), self.i64t());
        let pointer = self.ctx.ptr_type(inkwell::AddressSpace::default());
        let ready = (self.module).add_global(i64.array_type(words as u32), None, READY);
        ready.set_initializer(&i64.array_type(words as u32).const_zero());
        ready.set_linkage(Linkage::Internal);

        let sources = self.n as usize + self.design.process_ir.storages.len();
        let mut woken: Vec<Vec<u32>> = vec![Vec::new(); sources];
        let mut runs = Vec::with_capacity(places.len());
        for (place, id) in places.iter().enumerate() {
            let Some(id) = *id else {
                runs.push(pointer.const_null());
                continue;
            };
            for read in self.wire_reads(id) {
                if let ProcessSensitivity::Signal(signal) = read {
                    let wakes = &mut woken[self.design.stored(*signal).0 as usize];
                    if wakes.last() != Some(&(place as u32)) {
                        wakes.push(place as u32);
                    }
                }
            }
            runs.push(self.emit_wire(id).as_global_value().as_pointer_value());
        }
        let mut offsets = vec![0];
        for wakes in &woken {
            offsets.push(offsets[offsets.len() - 1] + wakes.len() as u32);
        }
        let mut wakes = woken.concat();
        // LLVM has no use for an empty table, only for its address.
        wakes.resize(wakes.len().max(1), 0);
        let table = |name: &str, values: &[u32]| {
            let values: Vec<_> = (values.iter())
                .map(|value| word.const_int(u64::from(*value), false))
                .collect();
            let values = word.const_array(&values);
            let global = self.module.add_global(values.get_type(), None, name);
            global.set_initializer(&values);
            global.set_constant(true);
            global.set_linkage(Linkage::Internal);
            global.as_pointer_value()
        };
        let offsets = table("sx.wiring.offsets", &offsets);
        let wakes = table("sx.wiring.wakes", &wakes);
        let runs = pointer.const_array(&runs);
        let entries = (self.module).add_global(runs.get_type(), None, "sx.wiring.entries");
        entries.set_initializer(&runs);
        entries.set_constant(true);
        entries.set_linkage(Linkage::Internal);

        let ty = word.fn_type(&[word.into(); 3], false);
        let function = (self.module).add_function(RUN_READY, ty, Some(Linkage::Internal));
        let argument = |at| function.get_nth_param(at).unwrap().into_int_value();
        let entry = self.ctx.append_basic_block(function, "entry");
        let head = self.ctx.append_basic_block(function, "word");
        let wake = self.ctx.append_basic_block(function, "wake");
        let change = self.ctx.append_basic_block(function, "change");
        let pick = self.ctx.append_basic_block(function, "pick");
        let run = self.ctx.append_basic_block(function, "run");
        let next = self.ctx.append_basic_block(function, "next");
        let done = self.ctx.append_basic_block(function, "done");
        self.builder.position_at_end(entry);
        self.builder.unset_current_debug_location();
        self.builder.build_unconditional_branch(head).unwrap();

        self.builder.position_at_end(head);
        let at = self.builder.build_phi(word, "at").unwrap();
        let before = self.builder.build_phi(word, "seen").unwrap();
        at.add_incoming(&[(&argument(0), entry)]);
        before.add_incoming(&[(&argument(2), entry)]);
        let at_word = at.as_basic_value().into_int_value();
        let more = (self.builder)
            .build_int_compare(IntPredicate::ULT, at_word, argument(1), "more")
            .unwrap();
        (self.builder.build_conditional_branch(more, wake, done)).unwrap();

        // Take in what changed since the last look.
        self.builder.position_at_end(wake);
        let seen = self.builder.build_phi(word, "seen").unwrap();
        seen.add_incoming(&[(&before.as_basic_value(), head)]);
        let seen_count = seen.as_basic_value().into_int_value();
        let zero = word.const_zero();
        let count = self.word_at(self.wiring_global("sx_process_change_count"), zero);
        let more = (self.builder)
            .build_int_compare(IntPredicate::ULT, seen_count, count, "more")
            .unwrap();
        (self.builder.build_conditional_branch(more, change, pick)).unwrap();
        self.builder.position_at_end(change);
        let one = word.const_int(1, false);
        let source = self.word_at(self.wiring_global("sx_process_changes"), seen_count);
        let after = self.builder.build_int_add(source, one, "after").unwrap();
        let (start, end) = (self.word_at(offsets, source), self.word_at(offsets, after));
        self.each(function, start, end, |index| {
            let place = self.word_at(wakes, index);
            let six = word.const_int(6, false);
            let of = (self.builder.build_right_shift(place, six, false, "of")).unwrap();
            let bit = (self.builder)
                .build_and(place, word.const_int(63, false), "bit")
                .unwrap();
            let bit = self.builder.build_int_z_extend(bit, i64, "bit").unwrap();
            let bit = (self.builder)
                .build_left_shift(i64.const_int(1, false), bit, "bit")
                .unwrap();
            self.set_ready(of, bit);
        });
        let looked = (self.builder.build_int_add(seen_count, one, "looked")).unwrap();
        seen.add_incoming(&[(&looked, self.builder.get_insert_block().unwrap())]);
        self.builder.build_unconditional_branch(wake).unwrap();

        self.builder.position_at_end(pick);
        let ready = self.element(i64.into(), self.wiring_global(READY), at_word);
        let bits = (self.builder.build_load(i64, ready, "bits"))
            .unwrap()
            .into_int_value();
        let none = (self.builder)
            .build_int_compare(IntPredicate::EQ, bits, i64.const_zero(), "none")
            .unwrap();
        (self.builder.build_conditional_branch(none, next, run)).unwrap();

        self.builder.position_at_end(run);
        let lower = (self.builder)
            .build_int_sub(bits, i64.const_int(1, false), "lower")
            .unwrap();
        let rest = self.builder.build_and(bits, lower, "rest").unwrap();
        self.builder.build_store(ready, rest).unwrap();
        let count_zeros = inkwell::intrinsics::Intrinsic::find("llvm.cttz")
            .and_then(|cttz| cttz.get_declaration(&self.module, &[i64.into()]))
            .expect("the cttz intrinsic");
        let poison = self.ctx.bool_type().const_all_ones();
        let bit = self
            .builder
            .build_call(count_zeros, &[bits.into(), poison.into()], "bit")
            .unwrap()
            .try_as_basic_value()
            .expect_basic("a bit")
            .into_int_value();
        let bit = self.builder.build_int_truncate(bit, word, "bit").unwrap();
        let base = (self.builder)
            .build_int_mul(at_word, word.const_int(64, false), "base")
            .unwrap();
        let place = self.builder.build_int_add(base, bit, "place").unwrap();
        let wire = self.element(pointer.into(), entries.as_pointer_value(), place);
        let wire = (self.builder.build_load(pointer, wire, "wire"))
            .unwrap()
            .into_pointer_value();
        self.builder
            .build_indirect_call(self.ctx.void_type().fn_type(&[], false), wire, &[], "")
            .unwrap();
        seen.add_incoming(&[(&seen_count, run)]);
        self.builder.build_unconditional_branch(wake).unwrap();

        self.builder.position_at_end(next);
        let following = self
            .builder
            .build_int_add(at_word, one, "following")
            .unwrap();
        at.add_incoming(&[(&following, next)]);
        before.add_incoming(&[(&seen_count, next)]);
        self.builder.build_unconditional_branch(head).unwrap();
        self.builder.position_at_end(done);
        self.builder
            .build_return(Some(&before.as_basic_value()))
            .unwrap();
    }

    /// Emit the function that runs the wire `id` and commits what it writes.
    /// After a reset that is without an event: nothing changed, its targets
    /// only had yet to get the values they start with.
    fn emit_wire(&self, id: ProcessId) -> FunctionValue<'ctx> {
        let process = &self.design.process_ir.processes[id.0 as usize];
        let ty = self.ctx.void_type().fn_type(&[], false);
        let name = format!("sx.wiring.{}", id.0);
        let function = (self.module).add_function(&name, ty, Some(Linkage::Internal));
        self.builder
            .position_at_end(self.ctx.append_basic_block(function, "entry"));
        self.builder.unset_current_debug_location();
        let fresh = self.fresh_wiring();
        let or = |left, right| self.builder.build_or(left, right, "or").unwrap();
        let mut woken = self.ctx.bool_type().const_zero();
        let mut stored = false;
        for read in self.wire_reads(id) {
            match read {
                ProcessSensitivity::Signal(signal) => {
                    let event = self.load("event", *signal);
                    let zero = event.get_type().const_zero();
                    let event = self
                        .builder
                        .build_int_compare(IntPredicate::NE, event, zero, "woken")
                        .unwrap();
                    woken = or(woken, event);
                }
                ProcessSensitivity::Storage(_) => stored = true,
            }
        }
        // A storage has no event: a value it had already changes nothing.
        if stored {
            woken = or(woken, self.builder.build_not(fresh, "started").unwrap());
        }
        // A test's own connections are of the test that runs.
        if process.owner == process.root {
            let word = self.ctx.i32_type();
            let root = (self.builder)
                .build_load(word, self.wiring_global(ROOT), "root")
                .unwrap()
                .into_int_value();
            let is = |id| {
                self.builder
                    .build_int_compare(IntPredicate::EQ, root, id, "root")
                    .unwrap()
            };
            let ours = or(
                is(word.const_int(u64::from(process.root.0), false)),
                is(word.const_all_ones()),
            );
            let run = self.ctx.append_basic_block(function, "ours");
            let other = self.ctx.append_basic_block(function, "other");
            (self.builder.build_conditional_branch(ours, run, other)).unwrap();
            self.builder.position_at_end(other);
            self.builder.build_return(None).unwrap();
            self.builder.position_at_end(run);
        }
        let entry = (self.module.get_function(&format!("sx.process.{}", id.0)))
            .expect("the entry of a process");
        let block = (self.ctx.i32_type()).const_int(u64::from(process.entry.0), false);
        self.builder.build_call(entry, &[block.into()], "").unwrap();
        for signal in self.design.written_signals(process) {
            self.commit_signal(function, signal, Some(woken));
        }
        self.builder.build_return(None).unwrap();
        function
    }
}
