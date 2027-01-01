//! The part of a commit that carries values on through the wiring: see
//! `siox::ir::wiring`.

use std::collections::{HashMap, HashSet};

use inkwell::module::Linkage;
use inkwell::values::{ArrayValue, FunctionValue, IntValue, PointerValue, ValueKind};
use inkwell::IntPredicate;
use siox::ir::{ProcessActivation, ProcessId, ProcessSensitivity};

use super::super::process;
use super::{Codegen, Publish, STAGED_COUNT};

/// Whether the wiring has yet to run since the last reset, and the root that
/// was reset.
const FRESH: &str = "sx.wiring.fresh";
const ROOT: &str = "sx.wiring.root";
/// The wires a change woke, and those a reset did.
const READY: &str = "sx.wiring.ready";
const START: &str = "sx.wiring.start";
/// Runs the wiring of a commit, and gives the storages their values.
const RUN: &str = "sx.process.wiring";
const RUN_READY: &str = "sx.wiring.run";

/// What a bit of the set of ready wires stands for.
#[derive(Clone, Copy)]
enum Place {
    /// Fills up a word.
    Gap,
    Wire(ProcessId),
    /// Those of a list of wires that run as one, by its place.
    Wires(usize),
    /// The commit of a signal that several wires write, after the last of
    /// them: an array each element of which is a connection of its own is
    /// committed once, not once for each.
    Commit(u32),
}

impl Place {
    /// The wires that run here.
    fn wires(self, together: &[Vec<ProcessId>]) -> Vec<ProcessId> {
        match self {
            Self::Wire(id) => vec![id],
            Self::Wires(at) => together[at].clone(),
            Self::Gap | Self::Commit(_) => Vec::new(),
        }
    }
}

impl<'ctx> Codegen<'ctx, '_> {
    pub(super) fn declare_wiring(&self) {
        if self.canonical.wiring.is_empty() {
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
        let ty = (self.ctx.void_type()).fn_type(&[word.into()], false);
        (self.module).add_function(process::STORAGE_WAKES, ty, Some(Linkage::Internal));
    }

    /// Have the next commit run all the wiring of `root`, which reset.
    pub(super) fn reset_wiring(&self, root: IntValue<'ctx>) {
        if self.canonical.wiring.is_empty() {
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
        let name = match self.canonical.wiring.is_empty() {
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
    /// list of changes and not from a test of each. A wire's bit is its place
    /// in the order, and it only wakes later ones: one pass from the lowest
    /// bit runs each once. All that differs from wire to wire is in tables.
    ///
    /// The wires of each of `together` are one place, at that of the first:
    /// they read the same, so nothing one of them waits for comes after it.
    pub(super) fn emit_wiring(
        &self,
        together: &[Vec<ProcessId>],
        entries: &[(PointerValue<'ctx>, PointerValue<'ctx>)],
    ) {
        let Some(function) = self.module.get_function(RUN) else {
            return;
        };
        let (word, i64) = (self.ctx.i32_type(), self.i64t());
        let (places, first_late) = self.wiring_places(together);
        let words = places.len().div_ceil(64);
        let run_ready = self.emit_run_ready(&places, words, together, entries);
        let wake_readers = (self.module.get_function(process::STORAGE_WAKES))
            .expect("declared wake of the wires of a storage");

        // After a reset every wire runs. What reads a storage is woken by its
        // change, which is known once the storages have their values. A force
        // needs each write, so there it always runs, and so does one whose storage
        // has no state to compare.
        let served = (self.design.outside.as_ref()).is_some_and(|block| block.served.is_some());
        let mut all = vec![0u64; words];
        let mut always = vec![0u64; words];
        let mut stored = vec![Vec::new(); self.design.process_ir.storages.len()];
        for (place, what) in places.iter().enumerate() {
            let Some(&id) = what.wires(together).first() else {
                continue;
            };
            let bit = 1 << (place % 64);
            all[place / 64] |= bit;
            for read in self.wire_reads(id) {
                let ProcessSensitivity::Storage(storage) = read else {
                    continue;
                };
                let known =
                    !served && process::storage_change_known(&self.module, self.design, *storage);
                match known {
                    true => stored[storage.0 as usize].push(place as u32),
                    false => always[place / 64] |= bit,
                }
            }
        }
        self.builder
            .position_at_end(self.ctx.append_basic_block(function, "entry"));
        self.builder.unset_current_debug_location();
        let byte = self.ctx.i8_type();
        let fresh_pointer = self.wiring_global(FRESH);
        let fresh = (self.builder.build_load(byte, fresh_pointer, "fresh"))
            .unwrap()
            .into_int_value();
        let fresh = (self.builder)
            .build_int_compare(IntPredicate::NE, fresh, byte.const_zero(), "fresh")
            .unwrap();
        let start = self.ctx.append_basic_block(function, "start");
        let wake = self.ctx.append_basic_block(function, "wake");
        let run = self.ctx.append_basic_block(function, "run");
        (self.builder.build_conditional_branch(fresh, start, wake)).unwrap();
        for (block, name, bits, set) in [
            (start, "sx.wiring.all", all, START),
            (wake, "sx.wiring.always", always, READY),
        ] {
            self.builder.position_at_end(block);
            if bits.iter().any(|bits| *bits != 0) {
                let bits: Vec<_> = bits
                    .iter()
                    .map(|bits| i64.const_int(*bits, false))
                    .collect();
                let bits = self.wiring_table(name, i64.const_array(&bits));
                let end = word.const_int(words as u64, false);
                self.each(function, word.const_zero(), end, |index| {
                    let bits = self.bits_at(bits, index).1;
                    self.add_bits(set, index, bits);
                });
            }
            self.builder.build_unconditional_branch(run).unwrap();
        }
        self.builder.position_at_end(run);
        self.builder
            .build_store(fresh_pointer, byte.const_zero())
            .unwrap();
        let pass = |from: usize, to: usize, seen: IntValue<'ctx>| {
            let bounds = [from, to].map(|bound| word.const_int(bound as u64, false).into());
            match (self.builder)
                .build_call(run_ready, &[bounds[0], bounds[1], seen.into()], "seen")
                .unwrap()
                .try_as_basic_value()
            {
                ValueKind::Basic(seen) => seen.into_int_value(),
                _ => unreachable!("it returns the changes seen"),
            }
        };
        let seen = pass(0, first_late, word.const_zero());
        let storages = (self.module.get_function("sx.process.commit.storage"))
            .expect("process storage commit declaration");
        let changes = self.wiring_global("sx_process_change_count");
        let before = self.word_at(changes, word.const_zero());
        self.builder.build_call(storages, &[], "").unwrap();
        if stored.iter().any(|places| !places.is_empty()) {
            // After a reset they run anyway, and no value is an event.
            let look = self.ctx.append_basic_block(function, "stored");
            let done = self.ctx.append_basic_block(function, "stored.done");
            (self.builder.build_conditional_branch(fresh, done, look)).unwrap();
            self.builder.position_at_end(look);
            let after = self.word_at(changes, word.const_zero());
            self.each(function, before, after, |index| {
                let source = self.word_at(self.wiring_global("sx_process_changes"), index);
                let signals = word.const_int(u64::from(self.n), false);
                let storage = (self.builder.build_int_sub(source, signals, "storage")).unwrap();
                (self.builder.build_call(wake_readers, &[storage.into()], "")).unwrap();
            });
            self.builder.build_unconditional_branch(done).unwrap();
            self.builder.position_at_end(done);
        }
        if words > first_late {
            pass(first_late, words, seen);
        }
        // What the wires staged is committed. Left on the list, a signal that
        // is then staged again would be there twice.
        self.builder
            .build_store(self.wiring_global(STAGED_COUNT), word.const_zero())
            .unwrap();
        self.builder.build_return(None).unwrap();

        // The wires that `stored` has for a storage are ready.
        self.builder
            .position_at_end(self.ctx.append_basic_block(wake_readers, "entry"));
        if stored.iter().any(|places| !places.is_empty()) {
            let [offsets, wakes] = self.wiring_lists("sx.wiring.stored", &stored);
            let storage = (wake_readers.get_first_param().expect("storage")).into_int_value();
            let next = word.const_int(1, false);
            let next = (self.builder.build_int_add(storage, next, "next")).unwrap();
            let ends = [storage, next].map(|at| self.word_at(offsets, at));
            self.each(wake_readers, ends[0], ends[1], |index| {
                self.ready_place(self.word_at(wakes, index));
            });
        }
        self.builder.build_return(None).unwrap();
    }

    /// What to do in order, and the first word of what waits for the storages.
    fn wiring_places(&self, together: &[Vec<ProcessId>]) -> (Vec<Place>, usize) {
        let firsts: HashMap<ProcessId, usize> = (together.iter().enumerate())
            .map(|(at, wires)| (wires[0], at))
            .collect();
        let rest: HashSet<ProcessId> = (together.iter())
            .flat_map(|wires| wires[1..].iter().copied())
            .collect();
        let wiring = &self.canonical.wiring;
        let mut writers: HashMap<u32, usize> = HashMap::new();
        for id in wiring.all() {
            for signal in self.wire_targets(id) {
                *writers.entry(signal).or_default() += 1;
            }
        }
        writers.retain(|_, count| *count > 1);
        let mut places = Vec::new();
        let mut add = |places: &mut Vec<Place>, ids: &[ProcessId]| {
            for id in ids.iter().filter(|id| !rest.contains(id)) {
                let place = match firsts.get(id) {
                    Some(&at) => Place::Wires(at),
                    None => Place::Wire(*id),
                };
                places.push(place);
                let wires = place.wires(together);
                for signal in wires.into_iter().flat_map(|id| self.wire_targets(id)) {
                    if let Some(left) = writers.get_mut(&signal) {
                        *left -= 1;
                        if *left == 0 {
                            places.push(Place::Commit(signal));
                        }
                    }
                }
            }
        };
        add(&mut places, &wiring.signals);
        // The wires that wait for the storages start a word of their own.
        let first_late = places.len().div_ceil(64);
        places.resize(first_late * 64, Place::Gap);
        add(&mut places, &wiring.storages);
        (places, first_late)
    }

    fn wire_targets(&self, id: ProcessId) -> std::collections::BTreeSet<u32> {
        (self.design).written_signals(&self.design.process_ir.processes[id.0 as usize])
    }

    fn wiring_global(&self, name: &str) -> PointerValue<'ctx> {
        (self.module.get_global(name))
            .expect("declared wiring state")
            .as_pointer_value()
    }

    fn wire_reads(&self, id: ProcessId) -> &[ProcessSensitivity] {
        match &self.design.process_ir.processes[id.0 as usize].activation {
            ProcessActivation::Reactive { sensitivity } => sensitivity,
            _ => unreachable!("wiring is reactive"),
        }
    }

    /// Declare the constant `name` of the wiring.
    fn wiring_table(&self, name: &str, values: ArrayValue<'ctx>) -> PointerValue<'ctx> {
        let global = self.module.add_global(values.get_type(), None, name);
        global.set_initializer(&values);
        global.set_constant(true);
        global.set_linkage(Linkage::Internal);
        global.as_pointer_value()
    }

    /// Declare the lists `name`: where each starts, and what is in them.
    fn wiring_lists(&self, name: &str, lists: &[Vec<u32>]) -> [PointerValue<'ctx>; 2] {
        let word = self.ctx.i32_type();
        let mut starts = vec![0];
        for list in lists {
            starts.push(starts[starts.len() - 1] + list.len() as u32);
        }
        [
            (format!("{name}.offsets"), starts),
            (name.to_string(), lists.concat()),
        ]
        .map(|(name, values)| {
            let values: Vec<_> = (values.iter())
                .map(|value| word.const_int(u64::from(*value), false))
                .collect();
            self.wiring_table(&name, word.const_array(&values))
        })
    }

    /// Word `index` of a set of wires, and where it is.
    fn bits_at(
        &self,
        set: PointerValue<'ctx>,
        index: IntValue<'ctx>,
    ) -> (PointerValue<'ctx>, IntValue<'ctx>) {
        let at = self.element(self.i64t().into(), set, index);
        let bits = self.builder.build_load(self.i64t(), at, "bits").unwrap();
        (at, bits.into_int_value())
    }

    fn add_bits(&self, set: &str, index: IntValue<'ctx>, bits: IntValue<'ctx>) {
        let (at, before) = self.bits_at(self.wiring_global(set), index);
        let bits = self.builder.build_or(before, bits, "bits").unwrap();
        self.builder.build_store(at, bits).unwrap();
    }

    /// Add `place` to what is ready.
    fn ready_place(&self, place: IntValue<'ctx>) {
        let (word, i64) = (self.ctx.i32_type(), self.i64t());
        let (six, low) = (word.const_int(6, false), word.const_int(63, false));
        let of = (self.builder.build_right_shift(place, six, false, "of")).unwrap();
        let bit = self.builder.build_and(place, low, "bit").unwrap();
        let bit = (self.builder)
            .build_left_shift(i64.const_int(1, false), self.fit(bit, i64), "bit")
            .unwrap();
        self.add_bits(READY, of, bit);
    }

    /// Emit `i32 (from, to, seen)`: run the ready wires of the words `from` up
    /// to `to`, and those they wake. `seen` counts the changes looked at, and
    /// is returned as it then is.
    fn emit_run_ready(
        &self,
        places: &[Place],
        words: usize,
        together: &[Vec<ProcessId>],
        entries: &[(PointerValue<'ctx>, PointerValue<'ctx>)],
    ) -> FunctionValue<'ctx> {
        let (word, i64) = (self.ctx.i32_type(), self.i64t());
        for name in [READY, START] {
            let ty = i64.array_type(words as u32);
            let set = self.module.add_global(ty, None, name);
            set.set_initializer(&ty.const_zero());
            set.set_linkage(Linkage::Internal);
        }
        let sources = self.n as usize + self.design.process_ir.storages.len();
        let mut wakes: Vec<Vec<u32>> = vec![Vec::new(); sources];
        let mut targets = Vec::with_capacity(places.len());
        let commits: HashMap<u32, u32> = (0u32..)
            .zip(places)
            .filter_map(|(place, what)| match what {
                Place::Commit(signal) => Some((*signal, place)),
                _ => None,
            })
            .collect();
        for (place, what) in (0u32..).zip(places) {
            match *what {
                Place::Gap => {
                    targets.push(Vec::new());
                    continue;
                }
                Place::Commit(signal) => {
                    targets.push(vec![signal]);
                    continue;
                }
                Place::Wire(_) | Place::Wires(_) => {}
            }
            let wires = what.wires(together);
            for read in self.wire_reads(wires[0]) {
                if let ProcessSensitivity::Signal(signal) = read {
                    let wakes = &mut wakes[self.design.stored(*signal).0 as usize];
                    if wakes.last() != Some(&place) {
                        wakes.push(place);
                    }
                }
            }
            targets.push((wires.into_iter().flat_map(|id| self.wire_targets(id))).collect());
        }
        // The place that commits each of the targets; none, this one does.
        let later: Vec<Vec<u32>> = (places.iter().zip(&targets))
            .map(|(what, targets)| {
                let place = |signal| match what {
                    Place::Wire(_) | Place::Wires(_) => {
                        commits.get(signal).copied().unwrap_or(u32::MAX)
                    }
                    _ => u32::MAX,
                };
                targets.iter().map(place).collect()
            })
            .collect();
        let [wakes_offsets, wakes] = self.wiring_lists("sx.wiring.wakes", &wakes);
        let [target_offsets, targets] = self.wiring_lists("sx.wiring.targets", &targets);
        let later = later.concat().into_iter();
        let later: Vec<_> = later
            .map(|place| word.const_int(u64::from(place), false))
            .collect();
        let later = (!commits.is_empty())
            .then(|| self.wiring_table("sx.wiring.later", word.const_array(&later)));
        let processes: Vec<_> = (places.iter())
            .map(|what| match what.wires(together).first() {
                Some(id) => word.const_int(u64::from(id.0), false),
                None => word.const_all_ones(),
            })
            .collect();
        let pointer = self.ctx.ptr_type(inkwell::AddressSpace::default());
        let of = |place: &Place| {
            (place.wires(together).first()).map_or([pointer.const_null(); 2], |id| {
                entries[id.0 as usize].into()
            })
        };
        let of: Vec<[_; 2]> = places.iter().map(of).collect();
        let [codes, givens] = [("sx.wiring.code", 0), ("sx.wiring.given", 1)].map(|(name, at)| {
            let of: Vec<_> = of.iter().map(|of| of[at]).collect();
            self.wiring_table(name, pointer.const_array(&of))
        });
        let processes = self.wiring_table("sx.wiring.processes", word.const_array(&processes));

        let ty = word.fn_type(&[word.into(); 3], false);
        let function = (self.module).add_function(RUN_READY, ty, Some(Linkage::Internal));
        let argument = |at| function.get_nth_param(at).unwrap().into_int_value();
        let block = |name| self.ctx.append_basic_block(function, name);
        let [entry, head, wake, change, pick, run] =
            ["entry", "word", "wake", "change", "pick", "run"].map(block);
        let [ours, next, done] = ["ours", "next", "done"].map(block);
        let commit = block("commit");
        let one = word.const_int(1, false);
        let add = |value, more| self.builder.build_int_add(value, more, "sum").unwrap();
        let list = |offsets, at| {
            let start = self.word_at(offsets, at);
            (start, self.word_at(offsets, add(at, one)))
        };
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
        let count = self.wiring_global("sx_process_change_count");
        let count = self.word_at(count, word.const_zero());
        let more = (self.builder)
            .build_int_compare(IntPredicate::ULT, seen_count, count, "more")
            .unwrap();
        (self.builder.build_conditional_branch(more, change, pick)).unwrap();
        self.builder.position_at_end(change);
        let source = self.word_at(self.wiring_global("sx_process_changes"), seen_count);
        let (start, end) = list(wakes_offsets, source);
        self.each(function, start, end, |index| {
            let place = self.word_at(wakes, index);
            self.ready_place(place);
        });
        let looked = add(seen_count, one);
        seen.add_incoming(&[(&looked, self.builder.get_insert_block().unwrap())]);
        self.builder.build_unconditional_branch(wake).unwrap();

        self.builder.position_at_end(pick);
        let (ready_at, ready) = self.bits_at(self.wiring_global(READY), at_word);
        let (start_at, start) = self.bits_at(self.wiring_global(START), at_word);
        let bits = self.builder.build_or(ready, start, "bits").unwrap();
        let none = (self.builder)
            .build_int_compare(IntPredicate::EQ, bits, i64.const_zero(), "none")
            .unwrap();
        (self.builder.build_conditional_branch(none, next, run)).unwrap();

        self.builder.position_at_end(run);
        let negated = self.builder.build_int_neg(bits, "negated").unwrap();
        let lowest = self.builder.build_and(bits, negated, "lowest").unwrap();
        // A wire a reset runs, and no change, gives its target the value it
        // starts with: that is no event.
        let woken = self.builder.build_and(ready, lowest, "woken").unwrap();
        let woken = (self.builder)
            .build_int_compare(IntPredicate::NE, woken, i64.const_zero(), "woken")
            .unwrap();
        let others = self.builder.build_not(lowest, "others").unwrap();
        for (at, bits) in [(ready_at, ready), (start_at, start)] {
            let rest = self.builder.build_and(bits, others, "rest").unwrap();
            self.builder.build_store(at, rest).unwrap();
        }
        let known = self.ctx.bool_type().const_all_ones();
        let bit = self.fit(self.intrinsic("llvm.cttz", bits, &[known]), word);
        let size = word.const_int(64, false);
        let base = self.builder.build_int_mul(at_word, size, "base").unwrap();
        let place = add(base, bit);
        let process = self.word_at(processes, place);
        let is = |predicate, left, right| {
            (self.builder.build_int_compare(predicate, left, right, "is")).unwrap()
        };
        // Whether a reset runs it, which takes each value a signal starts
        // with by itself.
        let started = self.builder.build_and(start, lowest, "started").unwrap();
        let started = is(IntPredicate::NE, started, i64.const_zero());
        if later.is_some() {
            let wire = block("wire");
            let runs = is(IntPredicate::NE, process, word.const_all_ones());
            (self.builder.build_conditional_branch(runs, wire, commit)).unwrap();
            self.builder.position_at_end(wire);
        }
        let run = self.builder.get_insert_block().unwrap();
        // The connections of the test that runs, its design's among them:
        // those of another test of the file are of another design.
        let root = self.word_at(self.wiring_global(ROOT), word.const_zero());
        let roots = self.word_at(self.wiring_global("sx_process_roots"), process);
        let mine = (self.builder)
            .build_or(
                is(IntPredicate::EQ, root, roots),
                is(IntPredicate::EQ, root, word.const_all_ones()),
                "mine",
            )
            .unwrap();
        seen.add_incoming(&[(&seen_count, run)]);
        (self.builder.build_conditional_branch(mine, ours, wake)).unwrap();

        self.builder.position_at_end(ours);
        let code = self.element(pointer.into(), codes, place);
        let code = (self.builder.build_load(pointer, code, "code"))
            .unwrap()
            .into_pointer_value();
        let first = self.word_at(self.wiring_global("sx_process_initial_blocks"), process);
        let given = self.element(pointer.into(), givens, place);
        let given = self.builder.build_load(pointer, given, "given").unwrap();
        let byte = self.ctx.i8_type();
        (self.builder)
            .build_indirect_call(
                byte.fn_type(&[word.into(), pointer.into()], false),
                code,
                &[first.into(), given.into()],
                "",
            )
            .unwrap();
        self.builder.build_unconditional_branch(commit).unwrap();

        self.builder.position_at_end(commit);
        let (start, end) = list(target_offsets, place);
        self.each(function, start, end, |index| {
            let signal = self.word_at(targets, index);
            let passed = later.map(|later| {
                let [now, wait, passed] = ["now", "later", "passed"]
                    .map(|name| self.ctx.append_basic_block(function, name));
                let later = self.word_at(later, index);
                let none = is(IntPredicate::EQ, later, word.const_all_ones());
                let here = self.builder.build_or(none, started, "here").unwrap();
                (self.builder.build_conditional_branch(here, now, wait)).unwrap();
                self.builder.position_at_end(wait);
                self.ready_place(later);
                self.builder.build_unconditional_branch(passed).unwrap();
                self.builder.position_at_end(now);
                passed
            });
            let valid_pointer = self.valid_ptr(signal);
            let valid = (self.builder.build_load(byte, valid_pointer, "valid"))
                .unwrap()
                .into_int_value();
            let staged = self.ctx.append_basic_block(function, "staged");
            let after = self.ctx.append_basic_block(function, "committed");
            let valid = is(IntPredicate::NE, valid, byte.const_zero());
            (self.builder.build_conditional_branch(valid, staged, after)).unwrap();
            self.builder.position_at_end(staged);
            (self.builder.build_store(valid_pointer, byte.const_zero())).unwrap();
            self.commit_signal(function, signal, Publish::Wired { woken });
            self.builder.build_unconditional_branch(after).unwrap();
            self.builder.position_at_end(after);
            if let Some(passed) = passed {
                self.builder.build_unconditional_branch(passed).unwrap();
                self.builder.position_at_end(passed);
            }
        });
        seen.add_incoming(&[(&seen_count, self.builder.get_insert_block().unwrap())]);
        self.builder.build_unconditional_branch(wake).unwrap();

        self.builder.position_at_end(next);
        at.add_incoming(&[(&add(at_word, one), next)]);
        before.add_incoming(&[(&seen_count, next)]);
        self.builder.build_unconditional_branch(head).unwrap();
        self.builder.position_at_end(done);
        self.builder
            .build_return(Some(&before.as_basic_value()))
            .unwrap();
        function
    }
}
