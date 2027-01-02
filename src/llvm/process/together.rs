//! One entry for the processes that always run together.
//!
//! Processes that wake on the same signals are ready in the same delta
//! cycles: the registers of a clock. The scheduler woke, picked and called
//! each of them. Of such a group it now knows the first alone, whose entry,
//! `sx.process.together.N`, calls that of each member in turn.
//!
//! No delta cycle moves by it. A process reads what the last commit published
//! and stages what it writes, so those of one delta cycle do not see each
//! other and their order cannot be told, but by two things: which of them
//! fails first, and what a C function does. Only processes that can neither
//! fail nor call one are members ([`Quiet`]).
//!
//! Each member keeps the function it had, with its own lines and names: a
//! debugger stops in it and steps through it as before.
//!
//! What the entry is given is the list of what its members are given, so the
//! groups whose members share their entries share this one as well.

use std::collections::HashSet;

use inkwell::values::{AsValueRef, InstructionOpcode, Operand};

use super::*;

/// How many processes a group has at most: a word of the ready set.
const MOST: usize = 64;

/// The entry of each scheduled process and what it is called with.
pub(super) type Entries<'ctx> = Vec<(PointerValue<'ctx>, PointerValue<'ctx>)>;

/// Give the first process of each group the entry of the group, and return the
/// processes of each: the scheduler, or the commit, runs the first alone.
pub(super) fn run_together<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    scheduled: &[ProcessCfg],
    apart: &HashSet<ProcessId>,
    entries: &mut Entries<'ctx>,
    debug: Option<&DebugInfo<'ctx, '_>>,
) -> Vec<Vec<ProcessId>> {
    let mut quiet = Quiet::new(module);
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut open: HashMap<(u32, Vec<u64>), usize> = HashMap::new();
    for (at, process) in scheduled.iter().enumerate() {
        let ProcessActivation::Reactive { sensitivity } = &process.activation else {
            continue;
        };
        let function = module.get_function(&entries[at].0.get_name().to_string_lossy());
        if apart.contains(&process.id)
            || sensitivity.is_empty()
            || !runs_to_its_end(process)
            || !function.is_some_and(|function| quiet.is(function))
        {
            continue;
        }
        let mut wakes: Vec<_> = (sensitivity.iter())
            .map(|source| match source {
                ProcessSensitivity::Signal(signal) => u64::from(signal.0) << 1,
                ProcessSensitivity::Storage(storage) => u64::from(storage.0) << 1 | 1,
            })
            .collect();
        wakes.sort_unstable();
        wakes.dedup();
        let key = (process.root.0, wakes);
        match open.get(&key) {
            Some(&group) if groups[group].len() < MOST => groups[group].push(at),
            _ => {
                open.insert(key, groups.len());
                groups.push(vec![at]);
            }
        }
    }

    let mut written = HashMap::new();
    let mut members = Vec::new();
    for mut group in groups {
        if group.len() < 2 {
            continue;
        }
        let first = group[0];
        members.push(group.iter().map(|&at| scheduled[at].id).collect());
        // Those with the same entry beside each other, to be one loop.
        let mut order = HashMap::new();
        for &at in &group {
            let next = order.len();
            order.entry(entries[at].0).or_insert(next);
        }
        group.sort_by_key(|&at| order[&entries[at].0]);
        let runs: Vec<_> = (group.chunk_by(|&a, &b| entries[a].0 == entries[b].0))
            .map(|run| (entries[run[0]].0, run.len() as u32))
            .collect();
        // No process shares its entry where there is a debugger, so each is
        // a run of its own, with its place in the source.
        let places = debug.map(|debug| {
            let of = group.iter().map(|&at| &scheduled[at]).collect::<Vec<_>>();
            (debug, of)
        });
        let pointer = context.ptr_type(AddressSpace::default());
        let given: Vec<_> = group.iter().map(|&at| entries[at].1).collect();
        let list = module.add_global(
            pointer.array_type(given.len() as u32),
            None,
            &format!("sx.process.given.together.{}", scheduled[first].id.0),
        );
        list.set_initializer(&pointer.const_array(&given));
        list.set_constant(true);
        list.set_linkage(Linkage::Internal);
        let entry = *(written.entry(runs)).or_insert_with_key(|runs| {
            let name = format!("sx.process.together.{}", scheduled[first].id.0);
            emit(context, module, &name, runs, places)
        });
        entries[first] = (entry, list.as_pointer_value());
    }
    members
}

/// The entry `name`, which calls each entry of `runs` as often as it says,
/// with one item of the list after the other.
fn emit<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
    runs: &[(PointerValue<'ctx>, u32)],
    debug: Option<(&DebugInfo<'ctx, '_>, Vec<&ProcessCfg>)>,
) -> PointerValue<'ctx> {
    let (i8, i32) = (context.i8_type(), context.i32_type());
    let pointer = context.ptr_type(AddressSpace::default());
    let function = module.add_function(name, shared::entry_type(context), Some(Linkage::Internal));
    let builder = context.create_builder();
    let mut before = context.append_basic_block(function, "entry");
    builder.position_at_end(before);
    let block = function.get_nth_param(0).expect("a block to start at");
    let list = (function.get_nth_param(1).expect("a list")).into_pointer_value();
    let scope = (debug.as_ref()).map(|(debug, of)| debug.together(of[0], function));
    let mut start = 0u32;
    for &(entry, count) in runs {
        let end = start + count;
        if let (Some((debug, of)), Some(scope)) = (&debug, scope) {
            let location = debug.location(scope, of[start as usize].span, None);
            builder.set_current_debug_location(location);
        }
        let call = |at| {
            // SAFETY: the list has an item for each member of the group.
            let item = unsafe { builder.build_in_bounds_gep(pointer, list, &[at], "item") };
            let given = builder.build_load(pointer, item.unwrap(), "given").unwrap();
            let entry = (module.get_function(&entry.get_name().to_string_lossy()))
                .expect("the entry of a member is written");
            (builder.build_call(entry, &[block.into(), given.into()], "")).unwrap();
        };
        if count == 1 {
            call(i32.const_int(u64::from(start), false));
        } else {
            let body = context.append_basic_block(function, "members");
            let after = context.append_basic_block(function, "after");
            builder.build_unconditional_branch(body).unwrap();
            builder.position_at_end(body);
            let at = builder.build_phi(i32, "at").unwrap();
            at.add_incoming(&[(&i32.const_int(u64::from(start), false), before)]);
            let index = at.as_basic_value().into_int_value();
            call(index);
            let next = builder.build_int_nuw_add(index, i32.const_int(1, false), "next");
            let next = next.unwrap();
            at.add_incoming(&[(&next, body)]);
            let last = i32.const_int(u64::from(end), false);
            let more = builder.build_int_compare(IntPredicate::ULT, next, last, "more");
            (builder.build_conditional_branch(more.unwrap(), body, after)).unwrap();
            builder.position_at_end(after);
            before = after;
        }
        start = end;
    }
    let completed = i8.const_int(u64::from(PROCESS_COMPLETED), false);
    builder.build_return(Some(&completed)).unwrap();
    function.as_global_value().as_pointer_value()
}

/// Whether `process` starts at one place and always gets to its end.
fn runs_to_its_end(process: &ProcessCfg) -> bool {
    process.blocks.iter().all(|block| {
        !matches!(
            block.terminator,
            ProcessTerminator::Suspend { .. }
                | ProcessTerminator::Stop { .. }
                | ProcessTerminator::Finish { .. }
        )
    }) && process.entry == process.blocks[0].id
}

/// Which functions neither record a failure nor leave the module.
struct Quiet<'ctx> {
    /// What a failure is recorded in.
    failures: Vec<inkwell::llvm_sys::prelude::LLVMValueRef>,
    known: HashMap<FunctionValue<'ctx>, bool>,
}

impl<'ctx> Quiet<'ctx> {
    fn new(module: &Module<'ctx>) -> Self {
        let failures = ["range_error", "index_error", "arith_error", PROCESS_STOP];
        Self {
            failures: (failures.iter())
                .filter_map(|name| module.get_global(name))
                .map(|global| global.as_pointer_value().as_value_ref())
                .collect(),
            known: HashMap::new(),
        }
    }

    fn is(&mut self, function: FunctionValue<'ctx>) -> bool {
        if let Some(&known) = self.known.get(&function) {
            return known;
        }
        // One that calls itself is not, until it is known to be.
        self.known.insert(function, false);
        let quiet = self.look(function);
        self.known.insert(function, quiet);
        quiet
    }

    fn look(&mut self, function: FunctionValue<'ctx>) -> bool {
        if function.count_basic_blocks() == 0 {
            // What shows a debugger the present values is written last.
            let name = function.get_name().to_bytes();
            return name.starts_with(b"llvm.") || name == b"sx.debug.refresh";
        }
        for block in function.get_basic_blocks() {
            for instruction in block.get_instructions() {
                let called = instruction.get_opcode() == InstructionOpcode::Call;
                let last = instruction.get_num_operands().saturating_sub(1);
                for at in 0..instruction.get_num_operands() {
                    let Some(Operand::Value(value)) = instruction.get_operand(at) else {
                        continue;
                    };
                    if !value.is_pointer_value() {
                        continue;
                    }
                    if self.failures.contains(&value.as_value_ref()) {
                        return false;
                    }
                    if called && at == last {
                        // SAFETY: the last operand of a call is what it calls;
                        // `FunctionValue::new` is `None` when that is no function.
                        let callee = unsafe { FunctionValue::new(value.as_value_ref()) };
                        if !callee.is_some_and(|callee| self.is(callee)) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}
