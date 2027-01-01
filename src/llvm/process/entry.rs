//! Process entry points and the entry table.

use super::*;

/// Emit a process entry that resumes at any CFG block by its stable block ID.
///
/// Blocks containing directly supported assignments execute and publish
/// staged writes into the object-owned pending state. Unsupported
/// executable nodes return [`PROCESS_UNSUPPORTED`] before a block performs any
/// calls or writes, so an unsupported form cannot produce partial effects.
#[allow(clippy::too_many_arguments)]
/// Whether a value that reads no local, storage or call result is the same
/// in every block of one activation: no suspension, storage or per-place
/// write, or runtime call can intervene.
fn values_hold_across_blocks(process: &ProcessCfg) -> bool {
    process.blocks.iter().all(|block| {
        !matches!(block.terminator, ProcessTerminator::Suspend { .. })
            && block.instructions.iter().all(|instruction| {
                !matches!(
                    instruction,
                    ProcessInstruction::Runtime { .. }
                        | ProcessInstruction::Assign {
                            semantics: ProcessAssignment::ImmediateStorage
                                | ProcessAssignment::PerPlace,
                            ..
                        }
                )
            })
    })
}

/// The storage a place is in, or is.
fn written_storage(design: &Design, target: ProcessValueId) -> Option<ProcessStorageId> {
    match &design.process_ir.values.get(target.0 as usize)?.kind {
        ProcessValueKind::Storage(storage) => Some(*storage),
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Index { base, .. }
        | ProcessValueKind::PackedSlice { base, .. } => written_storage(design, *base),
        _ => None,
    }
}

/// The pure values (reading no mutable place, no checked access) that two
/// or more instruction or branch operands of `process` reach, largest arena
/// id first, so each emission finds its operands already emitted. Emitted
/// lazily in each conditional write's own block, a chain of guarded writes
/// whose values build on one another re-emitted the chain in every block.
pub(super) fn shared_pure_values(
    design: &Design,
    process: &ProcessCfg,
    place_free: &[bool],
    activity_values: &[bool],
) -> Vec<ProcessValueId> {
    #[derive(Clone, Copy, PartialEq)]
    enum Reach {
        Root(usize),
        Shared,
    }
    let pure = |value: ProcessValueId| {
        let index = value.0 as usize;
        place_free.get(index).copied().unwrap_or(false)
            && !activity_values.get(index).copied().unwrap_or(true)
    };
    let mut roots = Vec::new();
    for block in &process.blocks {
        for instruction in &block.instructions {
            match instruction {
                ProcessInstruction::Declare {
                    initializer: Some(value),
                    ..
                }
                | ProcessInstruction::Assign { value, .. }
                | ProcessInstruction::Schedule { value, .. } => roots.push(*value),
                _ => {}
            }
        }
        if let ProcessTerminator::Branch { condition, .. } = block.terminator {
            roots.push(condition);
        }
    }
    // Of what this process reads: a design has thousands of processes.
    let mut reach = siox::diag::FastMap::<u32, Reach>::default();
    for (root_index, root) in roots.into_iter().enumerate() {
        let mut pending = vec![(root, false)];
        while let Some((value, shared)) = pending.pop() {
            if !pure(value) {
                continue;
            }
            let next = match (reach.get(&value.0), shared) {
                (Some(Reach::Shared), _) => continue,
                (_, true) => Reach::Shared,
                (None, false) => Reach::Root(root_index),
                (Some(Reach::Root(owner)), false) if *owner == root_index => continue,
                (Some(Reach::Root(_)), false) => Reach::Shared,
            };
            reach.insert(value.0, next);
            let shared = next == Reach::Shared;
            siox::ir::for_each_process_value_dependency(
                &design.process_ir.values[value.0 as usize].kind,
                |dependency| pending.push((dependency, shared)),
            );
        }
    }
    let mut shared: Vec<_> = (reach.into_iter())
        .filter(|(_, reach)| *reach == Reach::Shared)
        .map(|(value, _)| ProcessValueId(value))
        .collect();
    shared.sort_by_key(|value| std::cmp::Reverse(value.0));
    shared
}

/// Whether `header` dominates `block` in `idom` (unreachable blocks are
/// dominated by nothing).
fn dominates(idom: &[Option<usize>], header: usize, mut block: usize) -> bool {
    loop {
        if block == header {
            return true;
        }
        match idom[block] {
            Some(parent) if parent != block => block = parent,
            _ => return false,
        }
    }
}

/// Each block's immediate dominator by index (Cooper, Harvey and Kennedy's
/// iteration over reverse postorder); none for the entry and for blocks
/// the entry cannot reach.
pub(super) fn immediate_dominators(process: &ProcessCfg) -> Vec<Option<usize>> {
    let count = process.blocks.len();
    let successors = process
        .blocks
        .iter()
        .map(|block| match &block.terminator {
            ProcessTerminator::Goto(target) => vec![target.0 as usize],
            ProcessTerminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![then_block.0 as usize, else_block.0 as usize],
            ProcessTerminator::Match { arms, fallback, .. } => arms
                .iter()
                .map(|arm| arm.block.0 as usize)
                .chain(fallback.map(|block| block.0 as usize))
                .collect(),
            ProcessTerminator::For { body, exit, .. } => {
                vec![body.0 as usize, exit.0 as usize]
            }
            ProcessTerminator::Suspend {
                resume, operation, ..
            } => std::iter::once(*resume)
                .chain(operation.timeout())
                .map(|block| block.0 as usize)
                .collect(),
            _ => Vec::new(),
        })
        .collect::<Vec<_>>();
    let entry = process.entry.0 as usize;
    let mut postorder = Vec::with_capacity(count);
    let mut visited = vec![false; count];
    let mut stack = vec![(entry, 0usize)];
    visited[entry] = true;
    while let Some((block, next)) = stack.last_mut() {
        if let Some(&successor) = successors[*block].get(*next) {
            *next += 1;
            if !visited[successor] {
                visited[successor] = true;
                stack.push((successor, 0));
            }
        } else {
            postorder.push(*block);
            stack.pop();
        }
    }
    let mut number = vec![0usize; count];
    for (index, block) in postorder.iter().enumerate() {
        number[*block] = index;
    }
    let mut predecessors = vec![Vec::new(); count];
    for &block in &postorder {
        for &successor in &successors[block] {
            predecessors[successor].push(block);
        }
    }
    let mut idom = vec![None; count];
    idom[entry] = Some(entry);
    let intersect = |idom: &[Option<usize>], mut left: usize, mut right: usize| {
        while left != right {
            while number[left] < number[right] {
                left = idom[left].expect("processed dominator");
            }
            while number[right] < number[left] {
                right = idom[right].expect("processed dominator");
            }
        }
        left
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &block in postorder.iter().rev().filter(|block| **block != entry) {
            let mut dominator = None;
            for &predecessor in &predecessors[block] {
                if idom[predecessor].is_some() {
                    dominator = Some(match dominator {
                        None => predecessor,
                        Some(current) => intersect(&idom, predecessor, current),
                    });
                }
            }
            if dominator != idom[block] {
                idom[block] = dominator;
                changed = true;
            }
        }
    }
    idom[entry] = None;
    idom
}

/// The block a process or body leaves by when a check has failed.
pub(super) const RUNTIME_FAILED: &std::ffi::CStr = c"runtime.failed";

#[allow(clippy::too_many_arguments)]
pub(super) fn process_entry<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    process: &ProcessCfg,
    function: FunctionValue<'ctx>,
    shared_body: bool,
    index_sites: &HashMap<IndexSite, u32>,
    range_sites: &HashMap<siox::diag::Span, u32>,
    (activity_values, effect_values, planes): (&[bool], &[bool], &StatePlanes),
    place_free: &[bool],
    supported_values: &ProcessValueSupport,
    schedule_sites: &HashMap<(ProcessId, siox::ir::ProcessBlockId, usize), ScheduleSite>,
    debug: Option<&DebugInfo<'ctx, '_>>,
) {
    let i8 = context.i8_type();
    let i32 = context.i32_type();
    let called = is_called(process);
    // A body has no status to return: `reject_unlowered_returns` knows this.
    let unsupported = |builder: &Builder<'ctx>| {
        if called {
            builder.build_unreachable().unwrap();
        } else {
            let status = i8.const_int(u64::from(PROCESS_UNSUPPORTED), false);
            builder.build_return(Some(&status)).unwrap();
        }
    };
    let builder = context.create_builder();
    let dispatch = context.append_basic_block(function, "dispatch");
    let invalid = context.append_basic_block(function, "invalid");
    let runtime_failed = context.append_basic_block(function, "runtime.failed");
    let blocks = process
        .blocks
        .iter()
        .map(|block| context.append_basic_block(function, &format!("bb{}", block.id.0)))
        .collect::<Vec<_>>();

    builder.position_at_end(dispatch);
    if shared_body {
        shared::declare_slots(context, &builder, design, process);
    }
    let scope = debug.map(|debug| debug.process(module, design, process, function, &builder));
    if called {
        enter_body(
            context,
            module,
            &builder,
            design,
            process,
            function,
            runtime_failed,
        )
        .expect("a body's parameters are its locals");
    }
    // The runtime enters at the initial block or where a suspension resumes,
    // nowhere else. Dispatching to every block made each one an entry, so
    // no block dominated another and none could reuse its dominator's values.
    let resumes = process
        .blocks
        .iter()
        .flat_map(|block| match block.terminator {
            ProcessTerminator::Suspend {
                resume, operation, ..
            } => std::iter::once(resume).chain(operation.timeout()).collect(),
            _ => Vec::new(),
        })
        .collect::<std::collections::HashSet<_>>();
    let cases = process
        .blocks
        .iter()
        .zip(&blocks)
        .filter(|(block, _)| block.id == process.entry || resumes.contains(&block.id))
        .map(|(block, llvm)| (i32.const_int(u64::from(block.id.0), false), *llvm))
        .collect::<Vec<_>>();
    // A process that cannot suspend is entered at its initial block alone:
    // the runtime passes nothing else, so there is nothing to dispatch on.
    // The one-case switch survived into machine code as three instructions
    // run on every activation.
    match cases.as_slice() {
        [(_, entry)] if resumes.is_empty() => {
            builder.build_unconditional_branch(*entry).unwrap();
        }
        _ => {
            let resume = function
                .get_first_param()
                .expect("process entry has a resume block")
                .into_int_value();
            builder.build_switch(resume, invalid, &cases).unwrap();
        }
    }

    builder.position_at_end(invalid);
    unsupported(&builder);

    builder.position_at_end(runtime_failed);
    if called {
        abandon_body(&builder, function);
    } else {
        builder
            .build_return(Some(&i8.const_int(u64::from(PROCESS_STOPPED), false)))
            .unwrap();
    }

    // A block starts from what its immediate dominator computed, when the
    // process cannot change a place-free value between them. A fresh cache
    // per block re-emitted a shared graph in every block that read it.
    let dominators = if debug.is_none() && values_hold_across_blocks(process) {
        immediate_dominators(process)
    } else {
        Vec::new()
    };
    let shared = if dominators.is_empty() {
        Vec::new()
    } else {
        shared_pure_values(design, process, place_free, activity_values)
    };
    let dominating = dominators
        .iter()
        .flatten()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    // Which `Goto`s into a loop header enter it rather than iterate.
    let loop_dominators = immediate_dominators(process);
    // Each loop's entries, and the `Goto`s into its header: an edge that
    // enters the loop goes to its start, one that iterates to its next
    // element. Through the header, both tested a flag the loop kept, and
    // LLVM could neither count the loop nor unroll it. A debugger stops at
    // the header, so a debug build keeps going through it.
    let mut loop_entries = HashMap::new();
    let mut loop_edges = Vec::new();
    let dominated = std::rc::Rc::new(std::cell::RefCell::new(DominatedValues::new(&dominators)));
    for (block, llvm) in process.blocks.iter().zip(&blocks) {
        let inline = debug.and_then(|_| process.block_inline_call(block.id));
        builder.position_at_end(*llvm);
        if !block_is_supported(design, process, block, supported_values) {
            unsupported(&builder);
            continue;
        }
        if let (Some(debug), Some(scope)) = (debug, scope) {
            debug.declare_parameters(&builder, scope, inline);
        }

        let mut cache = ProcessValueCache::new(activity_values, &supported_values.meta_free);
        // A debugger reads each value where its source selects it.
        if debug.is_none() {
            cache.deferred = Some(Deferred::new(effect_values));
        }
        cache.planes = Some(planes);
        cache.debug = debug;
        cache.debug_root = Some(process.root.0);
        if !dominators.is_empty() {
            cache.inherited = Some((dominated.clone(), block.id.0 as usize));
        }
        if block.id == process.entry {
            // Values several blocks read, emitted once where they all see them.
            for &value in &shared {
                process_value(
                    context,
                    module,
                    &builder,
                    design,
                    value,
                    None,
                    index_sites,
                    &mut cache,
                );
            }
        }
        let mut failed = false;
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let (Some(debug), Some(scope)) = (debug, scope) {
                debug.sync(&builder);
                debug.sync_parameters(
                    module,
                    &builder,
                    design,
                    scope,
                    inline,
                    index_sites,
                    activity_values,
                    &supported_values.meta_free,
                );
                let span = match instruction {
                    ProcessInstruction::Declare { span, .. }
                    | ProcessInstruction::Assign { span, .. }
                    | ProcessInstruction::Schedule { span, .. }
                    | ProcessInstruction::Runtime { span, .. } => *span,
                };
                let location = debug.location(scope, span, inline);
                cache.source_location = Some(location);
                builder.set_current_debug_location(location);
            }
            let emitted = match instruction {
                ProcessInstruction::Declare {
                    local,
                    initializer,
                    span,
                } => local_width(design, process.id, *local).and_then(|width| {
                    let called = match initializer {
                        Some(call) if is_body_call(design, *call) => Some(body_call(
                            context,
                            module,
                            &builder,
                            design,
                            *call,
                            index_sites,
                            &mut cache,
                        )?),
                        _ => None,
                    };
                    let metadata = design
                        .process_ir
                        .processes
                        .get(process.id.0 as usize)?
                        .locals
                        .get(local.0 as usize)?;
                    let value = match initializer {
                        _ if called.is_some() => called?.0,
                        Some(initializer) => {
                            if let Some(layout) = metadata.layout.as_ref() {
                                process_value_in_layout(
                                    context,
                                    module,
                                    &builder,
                                    design,
                                    *initializer,
                                    layout,
                                    None,
                                    index_sites,
                                    &mut cache,
                                )?
                            } else {
                                process_value_at(
                                    context,
                                    module,
                                    &builder,
                                    design,
                                    *initializer,
                                    width,
                                    false,
                                    None,
                                    index_sites,
                                    &mut cache,
                                )?
                            }
                        }
                        None => {
                            if let Some(layout) = metadata.layout.as_ref() {
                                layout_default_value(context, &builder, design, layout)?
                            } else {
                                context
                                    .custom_width_int_type(std::num::NonZeroU32::new(width)?)
                                    .ok()?
                                    .const_int(local_default(design, process.id, *local), false)
                            }
                        }
                    };
                    let metadata = metadata.layout.as_ref().and_then(|layout| {
                        let meta_width = local_meta_width(design, process.id, *local)?;
                        let value = match initializer {
                            Some(initializer) if called.is_none() => process_value_meta_in_layout(
                                context,
                                module,
                                &builder,
                                design,
                                *initializer,
                                layout,
                                None,
                                index_sites,
                                &mut cache,
                            )?,
                            _ => match called.and_then(|(_, codes)| codes) {
                                Some(codes) => codes,
                                None => context
                                    .custom_width_int_type(std::num::NonZeroU32::new(meta_width)?)
                                    .ok()?
                                    .const_zero(),
                            },
                        };
                        Some((meta_width, value))
                    });
                    store_state(
                        module,
                        &builder,
                        &local_state_name(process.id, *local),
                        width,
                        value,
                    )?;
                    if let Some((meta_width, metadata)) = metadata {
                        store_state(
                            module,
                            &builder,
                            &local_meta_name(process.id, *local),
                            meta_width,
                            metadata,
                        )?;
                    }
                    // A ranged local's initializer is checked as its later
                    // writes are, before it is narrowed to the local.
                    let root = StaticPlaceRoot::Local(process.id, *local);
                    let ranged = super::metadata::ranged_places(design)
                        .iter()
                        .any(|(id, _, _)| *id == root);
                    if let Some(initializer) = initializer.filter(|_| ranged && called.is_none()) {
                        let assigned_width = design
                            .process_ir
                            .values
                            .get(initializer.0 as usize)?
                            .bit_width?;
                        let checked = process_value_at(
                            context,
                            module,
                            &builder,
                            design,
                            initializer,
                            assigned_width.max(64),
                            true,
                            None,
                            index_sites,
                            &mut cache,
                        )?;
                        latch_place_range_failure(
                            context,
                            module,
                            &builder,
                            design,
                            root,
                            checked,
                            range_site(context, &builder, design, *span, range_sites),
                        )?;
                    }
                    Some(())
                }),
                ProcessInstruction::Assign {
                    semantics: ProcessAssignment::ImmediateLocal,
                    target,
                    value,
                    span,
                    ..
                } => emit_place_assignment(
                    context,
                    module,
                    &builder,
                    design,
                    process.id,
                    ProcessAssignment::ImmediateLocal,
                    *target,
                    *value,
                    *span,
                    index_sites,
                    range_sites,
                    &mut cache,
                ),
                ProcessInstruction::Assign {
                    semantics: ProcessAssignment::ImmediateStorage,
                    target,
                    value,
                    span,
                    ..
                } => match schedule_sites.get(&(process.id, block.id, instruction_index)) {
                    // A write of a signal its process also writes with a
                    // delay: a transaction of no delay on that waveform.
                    Some(site) => emit_schedule_call(
                        context,
                        module,
                        &builder,
                        design,
                        site,
                        *target,
                        *value,
                        None,
                        *span,
                        index_sites,
                        &mut cache,
                    ),
                    None => emit_place_assignment(
                        context,
                        module,
                        &builder,
                        design,
                        process.id,
                        ProcessAssignment::ImmediateStorage,
                        *target,
                        *value,
                        *span,
                        index_sites,
                        range_sites,
                        &mut cache,
                    ),
                },
                ProcessInstruction::Assign {
                    semantics: ProcessAssignment::StagedSignal,
                    target,
                    value,
                    span,
                    ..
                } => (|| {
                    if let Some(signal) = staged_signal_target(design, *target) {
                        let assigned = *value;
                        let width = design.signal_width(signal)?;
                        let source_width =
                            design.process_ir.values.get(value.0 as usize)?.bit_width?;
                        let ranged = design.signals.get(signal.0 as usize)?.range.is_some();
                        let checked_width = if ranged {
                            width.max(source_width).max(64)
                        } else {
                            width
                        };
                        // A write of a signal with a companion
                        // keeps the lowest bit of each code in the value, as
                        // a place's write does: an `X` there is not a `1`.
                        let coded = design.meta_of.contains_key(&signal.0);
                        // So is an aggregate: a struct is laid out by its
                        // declaration.
                        let aggregate =
                            process_value_layout(design, *target).is_some_and(|layout| {
                                matches!(
                                    layout.kind,
                                    LayoutKind::Struct { .. } | LayoutKind::Array { .. }
                                )
                            });
                        let value = if (coded || aggregate) && !ranged {
                            assignment_value(
                                context,
                                module,
                                &builder,
                                design,
                                *target,
                                *value,
                                width,
                                index_sites,
                                &mut cache,
                            )?
                        } else {
                            process_value_at(
                                context,
                                module,
                                &builder,
                                design,
                                *value,
                                checked_width,
                                // A negative number of a range of its own is
                                // held in fewer bits than the signal has.
                                ranged || design.signals[signal.0 as usize].integer,
                                None,
                                index_sites,
                                &mut cache,
                            )?
                        };
                        if ranged {
                            latch_range_failure(
                                context,
                                module,
                                &builder,
                                design,
                                signal,
                                value,
                                *span,
                                range_sites,
                            )?;
                        }
                        stage_signal_value(module, &builder, signal, fit(&builder, value, width)?)?;
                        stage_signal_codes(
                            context,
                            module,
                            &builder,
                            design,
                            signal,
                            *target,
                            assigned,
                            width,
                            index_sites,
                            &mut cache,
                        )
                    } else if let Some((signals, index, range)) = staged_element(design, *target) {
                        // The write of one signal, whichever the index says.
                        let like = design.signals.get(signals[0].0 as usize)?;
                        let width = design.signal_width(signals[0])?;
                        let ranged = like.range.is_some();
                        let source_width =
                            design.process_ir.values.get(value.0 as usize)?.bit_width?;
                        let checked_width = match ranged {
                            true => width.max(source_width).max(64),
                            false => width,
                        };
                        let value = process_value_at(
                            context,
                            module,
                            &builder,
                            design,
                            *value,
                            checked_width,
                            ranged || like.integer,
                            None,
                            index_sites,
                            &mut cache,
                        )?;
                        let position = dynamic_index_position(
                            context,
                            module,
                            &builder,
                            design,
                            index,
                            range,
                            true,
                            None,
                            index_sites,
                            &mut cache,
                        )?;
                        let signal = element_operand(module, &builder, signals, position)?;
                        if ranged {
                            let site = range_site(context, &builder, design, *span, range_sites);
                            latch_range_failure_at(module, &builder, signal, value, site)?;
                        }
                        stage_signal_at(module, &builder, signal, fit(&builder, value, width)?)
                    } else if let Some(signals) = staged_signal_group(design, *target) {
                        let assigned = *value;
                        let layout = process_value_layout(design, *target);
                        let width = signal_group_width(design, signals, layout)?;
                        let parts = layout
                            .and_then(|layout| written_elements(design, signals, *value, layout));
                        if let Some((parts, element)) = parts {
                            return stage_elements(
                                context,
                                module,
                                &builder,
                                design,
                                signals,
                                (parts, element),
                                *span,
                                index_sites,
                                range_sites,
                                &mut cache,
                            );
                        }
                        let value = assignment_value(
                            context,
                            module,
                            &builder,
                            design,
                            *target,
                            *value,
                            width,
                            index_sites,
                            &mut cache,
                        )?;
                        stage_signal_group(
                            context,
                            module,
                            &builder,
                            design,
                            signals,
                            &signal_group(design, signals, layout)?,
                            value,
                            *span,
                            range_sites,
                        )?;
                        match signals {
                            [signal] => stage_signal_codes(
                                context,
                                module,
                                &builder,
                                design,
                                *signal,
                                *target,
                                assigned,
                                width,
                                index_sites,
                                &mut cache,
                            ),
                            _ => stage_group_codes(
                                context,
                                module,
                                &builder,
                                design,
                                signals,
                                *target,
                                assigned,
                                index_sites,
                                &mut cache,
                            ),
                        }
                    } else {
                        emit_place_assignment(
                            context,
                            module,
                            &builder,
                            design,
                            process.id,
                            ProcessAssignment::StagedSignal,
                            *target,
                            *value,
                            *span,
                            index_sites,
                            range_sites,
                            &mut cache,
                        )
                    }
                })(),
                ProcessInstruction::Assign {
                    semantics: ProcessAssignment::PerPlace,
                    target,
                    value,
                    span,
                    ..
                } => per_place_targets(design, *target).and_then(|places| {
                    let width = places
                        .iter()
                        .try_fold(0u32, |width, place| width.checked_add(place.width))?;
                    let value = process_value_at(
                        context,
                        module,
                        &builder,
                        design,
                        *value,
                        width,
                        false,
                        None,
                        index_sites,
                        &mut cache,
                    )?;
                    let mut offset = width;
                    for place in places {
                        offset = offset.checked_sub(place.width)?;
                        let part = extract_region(&builder, value, offset, place.width)?;
                        write_static_place(
                            context,
                            module,
                            &builder,
                            design,
                            place,
                            part,
                            None,
                            *span,
                            range_sites,
                        )?;
                    }
                    (offset == 0).then_some(())
                }),
                ProcessInstruction::Schedule {
                    target,
                    value,
                    delay,
                    span,
                    ..
                } => schedule_sites
                    .get(&(process.id, block.id, instruction_index))
                    .and_then(|site| {
                        emit_schedule_call(
                            context,
                            module,
                            &builder,
                            design,
                            site,
                            *target,
                            *value,
                            Some(*delay),
                            *span,
                            index_sites,
                            &mut cache,
                        )
                    }),
                ProcessInstruction::Runtime {
                    operation,
                    arguments,
                    format,
                    span,
                } => emit_runtime_instruction(
                    context,
                    module,
                    &builder,
                    function,
                    runtime_failed,
                    design,
                    process.id,
                    block.id,
                    instruction_index,
                    operation,
                    arguments,
                    format,
                    *span,
                    index_sites,
                    &mut cache,
                ),
            };
            if emitted.is_none()
                || stop_on_failure(context, module, &builder, design, &mut cache).is_none()
            {
                failed = true;
                break;
            }
            // What a declaration writes is the value its storage starts
            // with, as a signal's initial value in VHDL: seen at once.
            if let ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateStorage,
                target,
                span,
                ..
            } = instruction
            {
                let declared = written_storage(design, *target).filter(|storage| {
                    matches!(process.activation, ProcessActivation::Initialization)
                        || (design.process_ir.storages.get(storage.0 as usize))
                            .is_some_and(|storage| storage.span == *span)
                });
                if let Some(storage) = declared {
                    if publish_storage(context, module, &builder, design, storage).is_none() {
                        failed = true;
                        break;
                    }
                }
            }
            if matches!(
                instruction,
                ProcessInstruction::Declare { .. }
                    | ProcessInstruction::Assign {
                        semantics: ProcessAssignment::ImmediateLocal
                            | ProcessAssignment::ImmediateStorage
                            | ProcessAssignment::PerPlace,
                        ..
                    }
            ) {
                // Immediate writes must invalidate an earlier arena load of
                // the same place. Staged signal writes deliberately do not.
                cache.clear();
            }
        }
        if let (Some(debug), Some(scope)) = (debug, scope) {
            debug.sync(&builder);
            debug.sync_parameters(
                module,
                &builder,
                design,
                scope,
                inline,
                index_sites,
                activity_values,
                &supported_values.meta_free,
            );
            let span = match &block.terminator {
                ProcessTerminator::Return { span, .. } => *span,
                ProcessTerminator::For { span, .. }
                | ProcessTerminator::Suspend { span, .. }
                | ProcessTerminator::Stop { span }
                | ProcessTerminator::Finish { span } => Some(*span),
                ProcessTerminator::Branch { condition, .. } => {
                    Some(design.process_ir.values[condition.0 as usize].span)
                }
                ProcessTerminator::Match { scrutinee, .. } => {
                    Some(design.process_ir.values[scrutinee.0 as usize].span)
                }
                ProcessTerminator::Goto(_) => None,
            };
            if let Some(span) = span {
                let location = debug.location(scope, span, inline);
                cache.source_location = Some(location);
                builder.set_current_debug_location(location);
            } else {
                cache.source_location = None;
                builder.unset_current_debug_location();
            }
        }
        let branch_condition = match &block.terminator {
            ProcessTerminator::Branch { condition, .. } => process_value(
                context,
                module,
                &builder,
                design,
                *condition,
                None,
                index_sites,
                &mut cache,
            )
            .and_then(|condition| as_condition(&builder, condition)),
            _ => None,
        };
        let match_scrutinee = match &block.terminator {
            ProcessTerminator::Match { scrutinee, .. } => process_value(
                context,
                module,
                &builder,
                design,
                *scrutinee,
                None,
                index_sites,
                &mut cache,
            ),
            _ => None,
        };
        let match_unknown = match &block.terminator {
            ProcessTerminator::Match {
                scrutinee, arms, ..
            } => match_scrutinee_unknown(
                context,
                module,
                &builder,
                design,
                *scrutinee,
                arms.iter().map(|arm| &arm.pattern),
                None,
                index_sites,
                &mut cache,
            ),
            _ => None,
        };
        // A loop test that faulted (`while 10 / z == 0`) leaves, not loops.
        let failed =
            failed || stop_on_failure(context, module, &builder, design, &mut cache).is_none();
        if failed
            || matches!(block.terminator, ProcessTerminator::Branch { .. })
                && branch_condition.is_none()
            || matches!(block.terminator, ProcessTerminator::Match { .. })
                && match_scrutinee.is_none()
        {
            unsupported(&builder);
            continue;
        }
        if dominating.contains(&(block.id.0 as usize)) {
            cache.bequeath(block.id.0 as usize, place_free, &mut dominated.borrow_mut());
        }

        match &block.terminator {
            ProcessTerminator::Return { value: None, .. } => {
                builder
                    .build_return(Some(&i8.const_int(u64::from(PROCESS_COMPLETED), false)))
                    .unwrap();
            }
            ProcessTerminator::Goto(target) => {
                // An edge its header does not dominate enters the loop, which
                // starts over. Left through a `return` (an inlined call's),
                // the loop stayed active, and the next call's loop carried on
                // from where the last one stopped.
                // A loop with no state has no lowering either: its header
                // reports the process unsupported.
                let active = loop_active_name(process.id, *target);
                if matches!(
                    process.blocks[target.0 as usize].terminator,
                    ProcessTerminator::For { .. }
                ) && !dominates(&loop_dominators, target.0 as usize, block.id.0 as usize)
                    && state_slot(module, &builder, &active).is_some()
                {
                    store_state(
                        module,
                        &builder,
                        &active,
                        1,
                        context.bool_type().const_zero(),
                    )
                    .expect("a declared loop flag stores");
                }
                let branch = builder
                    .build_unconditional_branch(blocks[target.0 as usize])
                    .unwrap();
                // An edge from the loop's body iterates: the loop is active
                // there. One from after its exit that comes back keeps the
                // header's test, which finds the loop done and starts over.
                let header = &process.blocks[target.0 as usize];
                if let ProcessTerminator::For { body, .. } = header.terminator {
                    let from = block.id.0 as usize;
                    let enters = !dominates(&loop_dominators, target.0 as usize, from);
                    let iterates = dominates(&loop_dominators, body.0 as usize, from);
                    if debug.is_none() && header.instructions.is_empty() && (enters || iterates) {
                        loop_edges.push((branch, *target, iterates));
                    }
                }
            }
            ProcessTerminator::Stop { .. } => {
                builder
                    .build_return(Some(&i8.const_int(u64::from(PROCESS_STOPPED), false)))
                    .unwrap();
            }
            ProcessTerminator::Finish { .. } => {
                builder
                    .build_return(Some(&i8.const_int(u64::from(PROCESS_FINISHED), false)))
                    .unwrap();
            }
            ProcessTerminator::Branch {
                then_block,
                else_block,
                ..
            } => {
                builder
                    .build_conditional_branch(
                        branch_condition.expect("supported branch condition was emitted"),
                        blocks[then_block.0 as usize],
                        blocks[else_block.0 as usize],
                    )
                    .unwrap();
            }
            ProcessTerminator::Suspend {
                operation: siox::ir::ProcessSuspendOp::AwaitTime,
                arguments,
                resume,
                ..
            } => {
                let emitted = arguments.first().copied().and_then(|delay| {
                    emit_timed_suspend(
                        context,
                        module,
                        &builder,
                        design,
                        process.id,
                        *resume,
                        delay,
                        index_sites,
                        &mut cache,
                    )
                });
                builder
                    .build_return(Some(&i8.const_int(
                        u64::from(if emitted.is_some() {
                            PROCESS_SUSPENDED
                        } else {
                            PROCESS_UNSUPPORTED
                        }),
                        false,
                    )))
                    .unwrap();
            }
            ProcessTerminator::Suspend {
                operation: siox::ir::ProcessSuspendOp::AwaitCondition,
                arguments,
                resume,
                ..
            } => {
                let emitted = arguments
                    .is_empty()
                    .then(|| emit_condition_suspend(context, module, &builder, process.id, *resume))
                    .flatten();
                builder
                    .build_return(Some(&i8.const_int(
                        u64::from(if emitted.is_some() {
                            PROCESS_SUSPENDED
                        } else {
                            PROCESS_UNSUPPORTED
                        }),
                        false,
                    )))
                    .unwrap();
            }
            ProcessTerminator::Suspend {
                operation: siox::ir::ProcessSuspendOp::AwaitConditionFor { timeout },
                arguments,
                resume,
                ..
            } => {
                let emitted = arguments.first().copied().and_then(|delay| {
                    emit_condition_for_suspend(
                        context,
                        module,
                        &builder,
                        design,
                        process.id,
                        *resume,
                        *timeout,
                        delay,
                        index_sites,
                        &mut cache,
                    )
                });
                builder
                    .build_return(Some(&i8.const_int(
                        u64::from(if emitted.is_some() {
                            PROCESS_SUSPENDED
                        } else {
                            PROCESS_UNSUPPORTED
                        }),
                        false,
                    )))
                    .unwrap();
            }
            ProcessTerminator::Suspend {
                operation: siox::ir::ProcessSuspendOp::AwaitMet,
                arguments,
                resume,
                ..
            } if arguments.is_empty() => {
                // Nothing to disarm: the process goes on.
                builder
                    .build_unconditional_branch(blocks[resume.0 as usize])
                    .unwrap();
            }
            ProcessTerminator::Suspend {
                operation: siox::ir::ProcessSuspendOp::AwaitMet,
                arguments,
                resume,
                ..
            } => {
                let failed = arguments.first().copied().and_then(|delay| {
                    emit_await_met(
                        context,
                        module,
                        &builder,
                        design,
                        process.id,
                        delay,
                        index_sites,
                        &mut cache,
                    )
                });
                match failed {
                    // The process goes on where it would have resumed. A
                    // timeout below zero failed the test: it stops, and the
                    // scheduler finds the failure.
                    Some(failed) => {
                        let stop = context.append_basic_block(function, "await.stop");
                        builder
                            .build_conditional_branch(failed, stop, blocks[resume.0 as usize])
                            .unwrap();
                        builder.position_at_end(stop);
                        builder
                            .build_return(Some(&i8.const_int(u64::from(PROCESS_COMPLETED), false)))
                            .unwrap();
                    }
                    None => unsupported(&builder),
                }
            }
            ProcessTerminator::Suspend {
                operation: siox::ir::ProcessSuspendOp::Settle,
                arguments,
                resume,
                ..
            } => {
                let emitted = arguments
                    .is_empty()
                    .then(|| emit_settle_suspend(context, module, &builder, process.id, *resume))
                    .flatten();
                builder
                    .build_return(Some(&i8.const_int(
                        u64::from(if emitted.is_some() {
                            PROCESS_SETTLING
                        } else {
                            PROCESS_UNSUPPORTED
                        }),
                        false,
                    )))
                    .unwrap();
            }
            ProcessTerminator::For {
                local,
                iterable,
                body,
                exit,
                ..
            } => {
                let emitted = if range_loop_bounds(design, *iterable).is_some() {
                    emit_range_loop(
                        context,
                        module,
                        &builder,
                        function,
                        design,
                        process.id,
                        block.id,
                        *local,
                        *iterable,
                        blocks[body.0 as usize],
                        blocks[exit.0 as usize],
                        index_sites,
                        &mut cache,
                    )
                } else if dynamic_string_value(design, *iterable) {
                    emit_dynamic_string_loop(
                        context,
                        module,
                        &builder,
                        function,
                        design,
                        process.id,
                        block.id,
                        *local,
                        *iterable,
                        blocks[body.0 as usize],
                        blocks[exit.0 as usize],
                        index_sites,
                        &mut cache,
                    )
                } else {
                    emit_array_loop(
                        context,
                        module,
                        &builder,
                        function,
                        design,
                        process.id,
                        block.id,
                        *local,
                        *iterable,
                        blocks[body.0 as usize],
                        blocks[exit.0 as usize],
                        index_sites,
                        &mut cache,
                    )
                };
                match emitted {
                    Some(entries) => {
                        loop_entries.insert(block.id, entries);
                    }
                    None => {
                        unsupported(&builder);
                    }
                }
            }
            ProcessTerminator::Match {
                scrutinee,
                arms,
                fallback,
                covered,
            } => {
                if emit_process_match(
                    context,
                    &builder,
                    function,
                    design,
                    *scrutinee,
                    match_scrutinee.expect("supported match scrutinee was emitted"),
                    match_unknown,
                    arms,
                    (*fallback, *covered),
                    &blocks,
                    invalid,
                )
                .is_none()
                {
                    unsupported(&builder);
                }
            }
            ProcessTerminator::Return {
                value: Some(result),
                ..
            } => {
                let left = called.then(|| {
                    leave_body(
                        context,
                        module,
                        &builder,
                        design,
                        process,
                        *result,
                        index_sites,
                        &mut cache,
                    )
                });
                if left.flatten().is_none() {
                    unsupported(&builder);
                }
            }
        }
    }
    for (branch, header, iterates) in loop_edges {
        let Some(entries) = loop_entries.get(&header) else {
            continue;
        };
        let Some(from) = branch.get_parent() else {
            continue;
        };
        branch.erase_from_basic_block();
        builder.position_at_end(from);
        let to = if iterates {
            entries.advance
        } else {
            entries.initialize
        };
        builder.build_unconditional_branch(to).unwrap();
    }
    // A header every edge now passes by holds its flag's test alone.
    for header in loop_entries.keys() {
        let llvm = blocks[header.0 as usize];
        let test = llvm.get_first_instruction();
        let alone = llvm.get_first_use().is_none()
            && test.and_then(|test| test.get_next_instruction()) == llvm.get_terminator()
            && test.is_some_and(|test| {
                test.get_opcode() == inkwell::values::InstructionOpcode::Load
                    && test
                        .get_first_use()
                        .is_some_and(|only| only.get_next_use().is_none())
            });
        if alone {
            // SAFETY: nothing branches to the block, and its load is read by
            // its own branch alone.
            unsafe { llvm.delete() }.expect("an unreached header is deleted");
        }
    }
    // The shared exits exist before the blocks that may branch to them.
    // Nothing reaching them leaves them out of the function.
    for exit in [invalid, runtime_failed] {
        if exit.get_first_use().is_none() {
            // SAFETY: the block has no uses, and nothing refers to it after.
            unsafe { exit.delete() }.expect("an unused block is deleted");
        }
    }
    // A process entered at one block that nothing else branches to starts
    // there: the dispatch block was a jump and nothing more.
    let jump = dispatch.get_first_instruction().filter(|jump| {
        dispatch.get_last_instruction() == Some(*jump)
            && jump.get_opcode() == inkwell::values::InstructionOpcode::UncondBr
            && jump.get_num_operands() == 1
    });
    if let Some(jump) = jump {
        if let Some(inkwell::values::Operand::Block(first)) = jump.get_operand(0) {
            let alone = first
                .get_first_use()
                .is_some_and(|reached| reached.get_next_use().is_none());
            let joins = first
                .get_first_instruction()
                .is_some_and(|at| at.get_opcode() == inkwell::values::InstructionOpcode::Phi);
            if alone && !joins {
                jump.erase_from_basic_block();
                first
                    .move_before(dispatch)
                    .expect("a block of the process moves");
                // SAFETY: the block is empty, and its only branch is gone.
                unsafe { dispatch.delete() }.expect("an empty block is deleted");
            }
        }
    }
}

pub(super) fn scheduled_value_from_words<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    words: PointerValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(width)?)
        .ok()?;
    let mut value = ty.const_zero();
    for word in 0..super::super::words_for(width) {
        let source = unsafe {
            builder
                .build_in_bounds_gep(
                    i64,
                    words,
                    &[i32.const_int(u64::from(word), false)],
                    "process.scheduled.word.pointer",
                )
                .ok()?
        };
        let part = builder
            .build_load(i64, source, "process.scheduled.word")
            .ok()?
            .into_int_value();
        let part = fit(builder, part, width)?;
        let offset = word.checked_mul(super::super::ABI_WORD_BITS)?;
        let part = if offset == 0 {
            part
        } else {
            builder
                .build_left_shift(
                    part,
                    ty.const_int(u64::from(offset), false),
                    "process.scheduled.word.place",
                )
                .ok()?
        };
        value = builder
            .build_or(value, part, "process.scheduled.value")
            .ok()?;
    }
    Some(value)
}

/// Apply one expired delayed-write site. The fixed runtime owns time and
/// copies ABI words; this emitted dispatcher owns the target's concrete LLVM
/// layout and stages the write into the ordinary commit boundary.
pub(super) fn emit_scheduled_apply<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    sites: &[ScheduleSite],
    range_sites: &HashMap<siox::diag::Span, u32>,
) {
    let i8 = context.i8_type();
    let i32 = context.i32_type();
    let pointer = context.ptr_type(AddressSpace::default());
    let function = module.add_function(
        "sx_process_apply_scheduled",
        i8.fn_type(
            &[
                i32.into(),
                i32.into(),
                pointer.into(),
                pointer.into(),
                i32.into(),
            ],
            false,
        ),
        None,
    );
    let builder = context.create_builder();
    let dispatch = context.append_basic_block(function, "dispatch");
    let invalid = context.append_basic_block(function, "invalid");
    let blocks = sites
        .iter()
        .map(|site| context.append_basic_block(function, &format!("site{}", site.id)))
        .collect::<Vec<_>>();
    let applies = sites
        .iter()
        .map(|site| context.append_basic_block(function, &format!("site{}.apply", site.id)))
        .collect::<Vec<_>>();

    builder.position_at_end(dispatch);
    let site_id = function
        .get_nth_param(0)
        .expect("scheduled callback has a site id")
        .into_int_value();
    let words = function
        .get_nth_param(2)
        .expect("scheduled callback has value words")
        .into_pointer_value();
    let masks = function
        .get_nth_param(3)
        .expect("scheduled callback has mask words")
        .into_pointer_value();
    let count = function
        .get_nth_param(4)
        .expect("scheduled callback has a word count")
        .into_int_value();
    let offset = function
        .get_nth_param(1)
        .expect("scheduled callback offset")
        .into_int_value();
    let cases = sites
        .iter()
        .zip(&blocks)
        .map(|(site, block)| (i32.const_int(u64::from(site.id), false), *block))
        .collect::<Vec<_>>();
    builder.build_switch(site_id, invalid, &cases).unwrap();

    builder.position_at_end(invalid);
    builder
        .build_return(Some(&i8.const_int(u64::from(PROCESS_UNSUPPORTED), false)))
        .unwrap();

    for ((site, block), apply) in sites.iter().zip(&blocks).zip(&applies) {
        builder.position_at_end(*block);
        let value_words = super::super::words_for(site.width);
        let total_words = value_words + site.metadata_width.map_or(0, super::super::words_for);
        let expected = i32.const_int(u64::from(total_words), false);
        let valid_count = builder
            .build_int_compare(
                IntPredicate::EQ,
                count,
                expected,
                "process.scheduled.word_count",
            )
            .unwrap();
        let valid_offset = builder
            .build_int_compare(
                IntPredicate::ULE,
                offset,
                i32.const_int(u64::from(site.place.root_width - site.width), false),
                "process.scheduled.offset",
            )
            .unwrap();
        let valid = builder
            .build_and(valid_count, valid_offset, "process.scheduled.valid")
            .unwrap();
        builder
            .build_conditional_branch(valid, *apply, invalid)
            .unwrap();

        builder.position_at_end(*apply);
        let emitted = scheduled_value_from_words(context, &builder, words, site.width)
            .zip(scheduled_value_from_words(
                context, &builder, masks, site.width,
            ))
            .and_then(|(value, mask)| {
                let metadata = if let Some(width) = site.metadata_width {
                    let offset = i32.const_int(u64::from(value_words), false);
                    let meta_words = unsafe {
                        builder
                            .build_in_bounds_gep(
                                context.i64_type(),
                                words,
                                &[offset],
                                "process.scheduled.meta.words",
                            )
                            .ok()?
                    };
                    let meta_masks = unsafe {
                        builder
                            .build_in_bounds_gep(
                                context.i64_type(),
                                masks,
                                &[offset],
                                "process.scheduled.meta.masks",
                            )
                            .ok()?
                    };
                    Some((
                        scheduled_value_from_words(context, &builder, meta_words, width)?,
                        scheduled_value_from_words(context, &builder, meta_masks, width)?,
                    ))
                } else {
                    None
                };
                match composite_write(design, site.target) {
                    Some(_) => write_scheduled_composite(
                        context,
                        module,
                        &builder,
                        design,
                        site.place,
                        site.target,
                        (value, mask),
                        metadata,
                        offset,
                        (site.span, range_sites),
                    ),
                    None => write_scheduled_place_masked(
                        context,
                        module,
                        &builder,
                        design,
                        site.place,
                        value,
                        mask,
                        metadata,
                        offset,
                        site.span,
                        range_sites,
                    ),
                }
            });
        builder
            .build_return(Some(&i8.const_int(
                u64::from(if emitted.is_some() {
                    PROCESS_COMPLETED
                } else {
                    PROCESS_UNSUPPORTED
                }),
                false,
            )))
            .unwrap();
    }
}

/// What the scheduler and the commit run.
pub(in crate::llvm) struct Scheduled<'ctx> {
    /// The processes that run as part of another.
    pub members: std::collections::HashSet<ProcessId>,
    pub bundles: Vec<BundleEntry<'ctx>>,
    /// The wires that run as one, with the first of them.
    pub wires: Vec<Vec<ProcessId>>,
    /// The entry of each process for the commit: the first of `wires` has that
    /// of them all.
    pub wire_entries: Vec<(PointerValue<'ctx>, PointerValue<'ctx>)>,
}

/// Emit the opaque function-pointer table consumed by the native scheduler.
pub(super) fn process_entry_table<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    bodies: &SharedBodies,
    facts: &HardwareValueFacts,
    bundles: &[grouped::Bundle],
    debug: Option<&DebugInfo<'ctx, '_>>,
) -> Scheduled<'ctx> {
    let (supported_values, activity_values) = (&facts.supported, &facts.activity_sensitive);
    let pointer = context.ptr_type(AddressSpace::default());
    let index_sites = design.index_site_numbers();
    let range_sites = design
        .range_sites()
        .into_iter()
        .enumerate()
        .map(|(index, span)| (span, index as u32 + 1))
        .collect::<HashMap<_, _>>();
    let schedule_sites = schedule_sites(design);
    let schedule_by_location = schedule_sites
        .iter()
        .map(|site| ((site.process, site.block, site.instruction), site.clone()))
        .collect::<HashMap<_, _>>();
    emit_scheduled_apply(context, module, design, &schedule_sites, &range_sites);
    let place_free = place_free_process_values(design);
    let effect_values = effect_sensitive_process_values(design);
    let planes = StatePlanes::new(design);
    let write = |process: &ProcessCfg, function, debug| {
        process_entry(
            context,
            module,
            design,
            process,
            function,
            bodies.keeps_state(process),
            &index_sites,
            &range_sites,
            (activity_values, &effect_values, &planes),
            &place_free,
            supported_values,
            &schedule_by_location,
            debug,
        );
    };
    // A call shows whether its body can fail, so the bodies come first, each
    // after those it calls.
    let (scheduled, called) = scheduled_processes(design);
    for body in called {
        let function = body_function(context, module, design, body);
        let function = function.expect("a body has a signature");
        // A debugger steps over it: a source call it shows is an expansion.
        write(body, function, None);
        shared::clear_slots(context, function);
    }
    // A process that shares its body shares its entry: it has none of its
    // own.
    let own = (scheduled.iter())
        .map(|process| {
            let entry = (!bodies.shares(process.id)).then(|| {
                module.add_function(
                    &shared::entry_name(process.id),
                    shared::entry_type(context),
                    Some(Linkage::Internal),
                )
            });
            if let Some(function) = bodies.body(context, module, process) {
                write(process, function, debug);
            }
            entry.map(|entry| entry.as_global_value().as_pointer_value())
        })
        .collect::<Vec<_>>();
    let shared = bodies.emit_entries(context, module);
    let mut entries = together::Entries::new();
    for (process, own) in scheduled.iter().zip(own) {
        entries.push(match (own, shared.get(&process.id)) {
            (Some(entry), _) => (entry, pointer.const_null()),
            (None, Some(shared)) => *shared,
            (None, None) => unreachable!("a process has an entry of its own or a shared one"),
        });
    }
    // One that is in a group runs by itself in the first moment alone.
    let grouped = (design.run_as_one.iter()).flat_map(|group| group.members.iter().copied());
    let apart = facts.wiring.all().chain(grouped).collect();
    // The wires that one change wakes, as all the elements of an array it is
    // in: a call each, by way of the set of ready ones, is most of their time.
    let mut wire_entries = entries.clone();
    let wires = match debug {
        Some(_) => Vec::new(),
        None => {
            let wires: std::collections::HashSet<_> = facts.wiring.all().collect();
            let others = (scheduled.iter().map(|process| process.id))
                .filter(|id| !wires.contains(id))
                .collect();
            together::run_together(context, module, scheduled, &others, &mut wire_entries, None)
        }
    };
    let members = together::run_together(context, module, scheduled, &apart, &mut entries, debug)
        .into_iter()
        .flat_map(|group| group.into_iter().skip(1))
        .collect();
    let groups = grouped::bundle_entries(context, module, design, facts, bundles, &mut entries);
    let (values, contexts): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
    // What each entry is called with: the list of the signals of a process
    // that shares its entry, nothing for one that has its own.
    for (name, values) in [
        ("sx_process_entries", values),
        ("sx_process_contexts", contexts),
    ] {
        let fallback = [pointer.const_null()];
        let initializer = pointer.const_array(if values.is_empty() {
            &fallback
        } else {
            &values
        });
        let global = module.add_global(initializer.get_type(), None, name);
        global.set_initializer(&initializer);
        global.set_constant(true);
    }
    Scheduled {
        members,
        bundles: groups,
        wires,
        wire_entries,
    }
}
