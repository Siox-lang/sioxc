//! Bodies of functions run in place: their blocks put where they are called.

use std::collections::HashMap;

use super::Sizes;
use crate::ir::process::{
    process_instruction_values, process_terminator_values, remap_process_value_bindings,
    remap_process_value_dependencies, remap_process_values, Caller,
};
use siox::ir::{
    Calls, Design, ProcessActivation, ProcessBlock, ProcessBlockId, ProcessCall, ProcessCfg,
    ProcessId, ProcessInstruction, ProcessIr, ProcessLocalId, ProcessTerminator, ProcessValueId,
    ProcessValueKind,
};

/// Run the bodies in place that are less code so, and drop those nothing
/// calls then.
pub(super) fn choose_bodies(design: &mut Design, calls: Calls) {
    let ir = &mut design.process_ir;
    if calls == Calls::Called || !ir.processes.iter().any(is_body) {
        return;
    }
    let sites = sites(ir);
    let in_place: Vec<bool> = {
        let mut sizes = Sizes::new(ir, &vec![false; ir.calls.len()]);
        (ir.processes.iter().zip(&sites))
            .map(|(process, sites)| {
                is_body(process)
                    && !ir.body_recurs(process.id)
                    && (calls == Calls::InPlace || !saves(&mut sizes, process, *sites))
            })
            .collect()
    };
    let mut processes = std::mem::take(&mut ir.processes);
    let mut changed = Vec::new();
    // A body comes after those it calls: they are whole when it is put in
    // place itself.
    let first = processes.iter().position(is_body).unwrap_or(0);
    for index in (first..processes.len()).chain(0..first) {
        let mut process = std::mem::replace(&mut processes[index], placeholder());
        if expand(&mut process, &processes, &in_place, ir) {
            changed.push(index);
        }
        processes[index] = process;
    }
    ir.processes = processes;
    // What a call was given may decide what its body does.
    crate::ir::reduce_changed_processes(ir, &changed);
    let gone = (0..in_place.len())
        .filter(|index| in_place[*index])
        .collect();
    crate::ir::remove_processes(ir, &gone);
    // A copy knows more of what it is given than a body all calls share.
    if !changed.is_empty() {
        crate::ir::mark_known_locals(design);
        crate::ir::overflow::mark_counter_ranges(design);
    }
}

fn is_body(process: &ProcessCfg) -> bool {
    matches!(process.activation, ProcessActivation::Called { .. })
}

/// What stands in the list for the process being changed.
fn placeholder() -> ProcessCfg {
    ProcessCfg {
        id: ProcessId(u32::MAX),
        root: siox::elab::InstanceId(0),
        owner: siox::elab::InstanceId(0),
        label: None,
        span: siox::diag::Span::new(siox::diag::FileId(0), 0..0),
        activation: ProcessActivation::Initialization,
        region: siox::ir::ProcessRegion::Procedural,
        entry: ProcessBlockId(0),
        locals: Vec::new(),
        inline_calls: Vec::new(),
        blocks: Vec::new(),
    }
}

/// How often the processes call each body.
fn sites(ir: &ProcessIr) -> Vec<usize> {
    let mut sites = vec![0; ir.processes.len()];
    for process in &ir.processes {
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            if let Some((body, _)) = ir.body_call(instruction) {
                sites[body.0 as usize] += 1;
            }
        }
    }
    sites
}

/// Whether `body` and `sites` calls of it are less code than its blocks at
/// each.
fn saves(sizes: &mut Sizes<'_>, body: &ProcessCfg, sites: usize) -> bool {
    let size: usize = (body.blocks.iter())
        .map(|block| {
            let values = (block.instructions.iter())
                .flat_map(process_instruction_values)
                .chain(process_terminator_values(&block.terminator))
                .map(|value| sizes.size(value, &[]))
                .sum::<usize>();
            1 + block.instructions.len() + values
        })
        .sum();
    let ProcessActivation::Called { parameters, .. } = &body.activation else {
        return false;
    };
    // A call passes each argument, takes the result and tests for a failure.
    let call = 3 + parameters.len();
    Sizes::FUNCTION + size + sites * call < sites * size
}

/// Put the bodies `in_place` in the blocks of `process` that call them.
fn expand(
    process: &mut ProcessCfg,
    processes: &[ProcessCfg],
    in_place: &[bool],
    ir: &mut ProcessIr,
) -> bool {
    let mut changed = false;
    // The blocks a body adds hold no call to expand, but what follows the
    // call moves to the last of them.
    let mut at = 0;
    while at < process.blocks.len() {
        let block = &process.blocks[at];
        let site = block.instructions.iter().position(|instruction| {
            ir.body_call(instruction)
                .is_some_and(|(body, _)| in_place[body.0 as usize])
        });
        let Some(site) = site else {
            at += 1;
            continue;
        };
        let (body, arguments) = ir
            .body_call(&block.instructions[site])
            .expect("found above");
        let caller = ir.caller(&block.instructions[site]);
        let (body, arguments) = (&processes[body.0 as usize], arguments.to_vec());
        place(process, (at, site), body, &arguments, caller, ir);
        changed = true;
    }
    changed
}

/// Put `body`, called by `caller` with `arguments`, in place of instruction
/// `site` of block `at`.
fn place(
    process: &mut ProcessCfg,
    (at, site): (usize, usize),
    body: &ProcessCfg,
    arguments: &[ProcessValueId],
    caller: Option<Caller>,
    ir: &mut ProcessIr,
) {
    let copies = copy_values(body, process, caller, ir);
    let copied = |value: ProcessValueId| copies.get(&value).copied().unwrap_or(value);
    let first_local = process.locals.len() as u32;
    let first_block = process.blocks.len() as u32;
    let resume = ProcessBlockId(first_block + body.blocks.len() as u32);

    let block = &mut process.blocks[at];
    let after = block.instructions.split_off(site + 1);
    let Some(ProcessInstruction::Declare { local, span, .. }) = block.instructions.pop() else {
        unreachable!("a body is called by a declaration")
    };
    let terminator = std::mem::replace(
        &mut block.terminator,
        ProcessTerminator::Goto(ProcessBlockId(first_block + body.entry.0)),
    );
    let ProcessActivation::Called { parameters, .. } = &body.activation else {
        unreachable!("only a body is called")
    };
    for (parameter, argument) in parameters.iter().zip(arguments) {
        block.instructions.push(ProcessInstruction::Declare {
            local: ProcessLocalId(first_local + parameter.0),
            initializer: Some(*argument),
            span,
        });
    }

    process
        .locals
        .extend(body.locals.iter().cloned().map(|mut local| {
            local.id.0 += first_local;
            local
        }));
    let mut copy = body.clone();
    remap_process_values(&mut copy, copied);
    for mut block in copy.blocks {
        block.id.0 += first_block;
        for instruction in &mut block.instructions {
            let at = instruction.span_mut();
            *at = ir.tracked.placed(*at, caller);
            if let ProcessInstruction::Declare { local, .. } = instruction {
                local.0 += first_local;
            }
        }
        crate::ir::retarget(&mut block.terminator, |target| {
            ProcessBlockId(target.0 + first_block)
        });
        match &mut block.terminator {
            ProcessTerminator::For { local, .. } => local.0 += first_local,
            ProcessTerminator::Return { value, .. } => {
                block.instructions.push(ProcessInstruction::Declare {
                    local,
                    initializer: *value,
                    span,
                });
                block.terminator = ProcessTerminator::Goto(resume);
            }
            _ => {}
        }
        process.blocks.push(block);
    }
    process.blocks.push(ProcessBlock {
        id: resume,
        instructions: after,
        terminator,
    });
}

/// Copy the values `body` computes, its locals those `process` gets for it and
/// its caller, where it has one, `caller`.
fn copy_values(
    body: &ProcessCfg,
    process: &ProcessCfg,
    caller: Option<Caller>,
    ir: &mut ProcessIr,
) -> HashMap<ProcessValueId, ProcessValueId> {
    let mut reached = std::collections::BTreeSet::new();
    let mut pending: Vec<ProcessValueId> = (body.blocks.iter())
        .flat_map(|block| {
            (block.instructions.iter())
                .flat_map(process_instruction_values)
                .chain(process_terminator_values(&block.terminator))
        })
        .collect();
    while let Some(value) = pending.pop() {
        if reached.insert(value.0) {
            let kind = &ir.values[value.0 as usize].kind;
            crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                pending.push(operand)
            });
        }
    }
    // In their order, each comes after its operands.
    let mut copies = HashMap::new();
    let given = |own| match own {
        Some(Caller::Given) => caller,
        own => own,
    };
    let first_local = process.locals.len() as u32;
    for value in reached.into_iter().map(ProcessValueId) {
        let mut node = ir.values[value.0 as usize].clone();
        remap_process_value_dependencies(&mut node.kind, |operand| copies[&operand]);
        remap_process_value_bindings(&mut node.kind, |bound| copies.get(&bound).copied());
        if let ProcessValueKind::Local { process: of, local } = &mut node.kind {
            *of = process.id;
            local.0 += first_local;
        }
        node.span = ir.tracked.placed(node.span, caller);
        match &mut node.kind {
            ProcessValueKind::CheckedIndex { span, .. } => *span = ir.tracked.placed(*span, caller),
            ProcessValueKind::BodyCall { caller: own, .. } => *own = given(*own),
            _ => {}
        }
        copies.insert(value, ProcessValueId(ir.values.len() as u32));
        ir.values.push(node);
        let layout = ir.value_layouts[value.0 as usize].clone();
        ir.value_layouts.push(layout);
    }
    let calls: Vec<ProcessCall> = (ir.calls.iter())
        .filter_map(|call| {
            Some(ProcessCall {
                value: *copies.get(&call.value)?,
                function: call.function,
                arguments: (call.arguments.iter())
                    .map(|argument| copies.get(argument).copied())
                    .collect::<Option<_>>()?,
                caller: given(call.caller),
            })
        })
        .collect();
    ir.calls.extend(calls);
    copies
}
