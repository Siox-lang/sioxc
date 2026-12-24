//! Functions with control flow of their own, called instead of expanded.
//!
//! A function the value graph cannot hold (it loops, or returns from within a
//! branch) is expanded into the blocks of the process that calls it. Its first
//! call of a signature expands it once into a body of its own instead, over
//! locals that stand for its parameters, by the same expansion; that call and
//! the later ones of the signature then run the body.
//!
//! Only a body that is all of the call is one: it reads and writes nothing but
//! its own locals, never waits and drives nothing. Any other
//! is expanded where it is called, as is every one in hardware, whose blocks
//! the scheduler and an export read, and in a debug build, where the debugger
//! shows the expansion as the calls it is written as.

use super::*;
use std::collections::HashMap;

/// One call that a body may stand for, with what it was resolved to.
pub(super) struct BodyCall<'a> {
    pub(super) function: &'a ast::FnDecl,
    pub(super) key: InlineFunctionKey,
    pub(super) operator: Option<FunctionInstance<'a>>,
    pub(super) call: ProcessValueId,
    pub(super) callee: ProcessValueId,
    pub(super) receiver: Option<ProcessValueId>,
}

/// Whether calls in `process` may run bodies.
pub(super) fn calls_bodies(process: &ProcessCfg, context: &LoweringContext<'_>) -> bool {
    context.called_bodies.borrow().enabled
        && !context.keep_calls
        && process.region == ProcessRegion::Procedural
}

/// The local a parameter is in a body: what a call passes, at the whole width
/// of its type. `None` for what cannot be passed as a value.
fn parameter_local(
    index: usize,
    argument: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<ProcessLocal> {
    let node = &context.process_ir.values[argument.0 as usize];
    let ty = process_value_type(argument, context);
    let kernel = matches!(
        ty,
        Some(crate::types::Ty::Integer | crate::types::Ty::Natural | crate::types::Ty::Real)
    );
    let layout = match kernel {
        true => None,
        // A constant (`Side::Left`) has only its type's.
        false => Some(
            operand_source_layout(argument, process, context)
                .or_else(|| process_layout_for_type(ty.as_ref()?, node.span, context))?,
        ),
    };
    let width = match &layout {
        Some(layout) => layout.packed_width().filter(|width| *width > 0)?,
        None => 64,
    };
    (node.bit_width? <= width).then_some(())?;
    Some(ProcessLocal {
        id: ProcessLocalId(index as u32),
        name: format!("<parameter:{index}>"),
        source: None,
        span: node.span,
        scope: None,
        ty,
        layout,
        known: false,
    })
}

/// Run `called` over `arguments`, its receiver first, as a call of its body.
/// `None` when it is to be expanded.
pub(super) fn call_body<'a>(
    called: &BodyCall<'a>,
    arguments: &[ProcessValueId],
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &mut LoweringContext<'a>,
) -> Option<ProcessValueId> {
    let parameters = (arguments.iter().enumerate())
        .map(|(index, argument)| parameter_local(index, *argument, process, context))
        .collect::<Option<Vec<_>>>()?;
    let signature = signature(called, &parameters, context);
    let known = context
        .called_bodies
        .borrow()
        .known
        .get(&signature)
        .copied();
    let body = match known {
        Some(body) => body?,
        None => {
            let recursions = context.recursive_calls.borrow().len();
            let values = context.process_ir.values.len();
            let body = build_body(called, parameters, process, context);
            if body.is_none() {
                truncate_process_values(context, values);
            }
            // One found recursive here may be found otherwise elsewhere.
            if body.is_some() || context.recursive_calls.borrow().len() == recursions {
                (context.called_bodies.borrow_mut().known).insert(signature, body);
            }
            context.recursive_calls.borrow_mut().truncate(recursions);
            body?
        }
    };
    let (declared, node, layout) = {
        let bodies = context.called_bodies.borrow();
        let (body, result) = &bodies.bodies[body as usize];
        let node = context.process_ir.values[result.0 as usize].clone();
        let ProcessActivation::Called { result: local, .. } = body.activation else {
            unreachable!("built as one")
        };
        let layout = context.process_ir.value_layouts[result.0 as usize].clone();
        (body.locals[local.0 as usize].clone(), node, layout)
    };
    let span = context.process_ir.values[called.call.0 as usize].span;
    let push = |kind, context: &mut LoweringContext<'_>| {
        let value = push_value(span, node.ty.clone(), node.bit_width, kind, context);
        context.process_ir.value_layouts[value.0 as usize] = layout.clone();
        value
    };
    let run = push(
        ProcessValueKind::BodyCall {
            body: ProcessId(BODIES + body),
            arguments: arguments.to_vec(),
        },
        context,
    );
    let local = ProcessLocalId(process.locals.len() as u32);
    process.locals.push(ProcessLocal {
        id: local,
        name: format!("<return:{}>", local.0),
        span,
        ..declared
    });
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Declare {
            local,
            initializer: Some(run),
            span,
        });
    let kind = ProcessValueKind::Local {
        process: process.id,
        local,
    };
    Some(push(kind, context))
}

/// What the expansion of a call depends on besides its arguments' values.
fn signature(
    called: &BodyCall<'_>,
    parameters: &[ProcessLocal],
    context: &LoweringContext<'_>,
) -> String {
    let call = called.call.0 as usize;
    let shape = |layout: Option<&SourceLayout>| layout.map(|layout| format!("{:?}", layout.kind));
    let mut signature = format!(
        "{:?}->{:?}{:?}{:?}",
        called.key,
        context.process_ir.values[call].ty,
        shape(context.process_ir.value_layouts[call].as_ref()),
        context.generic_arguments,
    );
    for parameter in parameters {
        let shape = shape(parameter.layout.as_ref());
        signature.push_str(&format!("|{:?}/{shape:?}", parameter.ty));
    }
    signature
}

/// Expand `called` into a body of its own, over `parameters`.
fn build_body<'a>(
    called: &BodyCall<'a>,
    parameters: Vec<ProcessLocal>,
    caller: &ProcessCfg,
    context: &mut LoweringContext<'a>,
) -> Option<u32> {
    // A body it calls is complete, and numbered, before it.
    let first = context.process_ir.values.len();
    let building = ProcessId(BODIES + (1 << 28) + first as u32);
    let mut body = ProcessCfg {
        id: building,
        root: caller.root,
        owner: caller.owner,
        label: Some(called.function.name.text.clone()),
        span: called.function.span,
        activation: ProcessActivation::Called {
            parameters: parameters.iter().map(|local| local.id).collect(),
            // Known once it is expanded.
            result: ProcessLocalId(0),
        },
        region: ProcessRegion::Procedural,
        entry: ProcessBlockId(0),
        locals: parameters,
        inline_calls: Vec::new(),
        blocks: vec![ProcessBlock::empty(ProcessBlockId(0))],
    };
    let count = body.locals.len() as u32;
    let mut arguments = (0..count)
        .map(|index| {
            let value = cfg_calls::local_value(ProcessLocalId(index), &body, context);
            let node = &mut context.process_ir.values[value.0 as usize];
            node.bit_width = node.bit_width.or(Some(64));
            value
        })
        .collect::<Vec<_>>();
    let mut again = |value: ProcessValueId, change: &mut dyn FnMut(&mut ProcessValueKind)| {
        let ir = &mut *context.process_ir;
        let mut node = ir.values[value.0 as usize].clone();
        change(&mut node.kind);
        ir.values.push(node);
        let layout = ir.value_layouts[value.0 as usize].clone();
        ir.value_layouts.push(layout);
        ProcessValueId(ir.values.len() as u32 - 1)
    };
    let mut callee = called.callee;
    if called.receiver.is_some() {
        let receiver = arguments.remove(0);
        callee = again(callee, &mut |kind| {
            if let ProcessValueKind::Field { base, .. } = kind {
                *base = receiver;
            }
        });
    }
    let call = again(called.call, &mut |kind| {
        if let ProcessValueKind::Call {
            callee: of,
            arguments: given,
            ..
        } = kind
        {
            (*of, *given) = (callee, arguments.clone());
        }
    });
    if let Some(instance) = called.operator {
        context.selected_operator_calls.push((call, instance));
    }
    // The body returns to its caller alone, and no frame of a function being
    // expanded around this call is one of its own.
    let frames = std::mem::take(&mut context.frames);
    let returns = std::mem::take(&mut context.inline_return_blocks);
    let scope = context.inline_scope.take();
    let mut block = body.entry;
    context.building_body = true;
    let result = cfg_calls::inline_call_once(
        call,
        callee,
        &arguments,
        &mut block,
        &mut body,
        context,
        &mut HashMap::new(),
    );
    context.building_body = false;
    context.frames = frames;
    context.inline_return_blocks = returns;
    context.inline_scope = scope;
    let result = result?;
    body.blocks[block.0 as usize].terminator = ProcessTerminator::Return {
        value: Some(result),
        span: None,
    };
    let returned = match context.process_ir.values[result.0 as usize].kind {
        ProcessValueKind::Local { process, local } if process == building => local,
        _ => return None,
    };
    if let ProcessActivation::Called { result, .. } = &mut body.activation {
        *result = returned;
    }
    stands_alone(&body, context.process_ir).then_some(())?;
    let mut called = context.called_bodies.borrow_mut();
    let index = called.bodies.len() as u32;
    body.id = ProcessId(BODIES + index);
    for value in &mut context.process_ir.values[first..] {
        if let ProcessValueKind::Local { process, .. } = &mut value.kind {
            if *process == building {
                *process = body.id;
            }
        }
    }
    called.bodies.push((body, result));
    called.ends.push(context.process_ir.values.len());
    Some(index)
}

/// Whether `body` is all of the call: what it does stays in its own locals,
/// other than its parameters, which a function writes in its caller's place.
fn stands_alone(body: &ProcessCfg, ir: &ProcessIr) -> bool {
    let ProcessActivation::Called { parameters, .. } = &body.activation else {
        return false;
    };
    let kind = |value: ProcessValueId| &ir.values[value.0 as usize].kind;
    let own_place = |mut target: ProcessValueId| loop {
        match kind(target) {
            ProcessValueKind::Local { process, local } => {
                break *process == body.id && !parameters.contains(local)
            }
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::Index { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => target = *base,
            _ => break false,
        }
    };
    // A runtime handle's object outlives the activation or is dropped by it,
    // which is its caller's to do.
    let plain = body.locals.iter().all(|local| match &local.layout {
        Some(layout) => layout.packed_width().is_some(),
        None => local.ty.as_ref().is_some_and(|ty| ty.bit_width().is_some()),
    });
    if !plain {
        return false;
    }
    let mut pending = Vec::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            let own = match instruction {
                ProcessInstruction::Declare { .. } => true,
                ProcessInstruction::Assign {
                    semantics: ProcessAssignment::ImmediateLocal,
                    target,
                    ..
                } => own_place(*target),
                ProcessInstruction::Runtime { operation, .. } => matches!(
                    operation,
                    ProcessRuntimeOp::Assert | ProcessRuntimeOp::Warn | ProcessRuntimeOp::Print
                ),
                _ => false,
            };
            if !own {
                return false;
            }
            pending.extend(crate::ir::process::process_instruction_values(instruction));
        }
        match &block.terminator {
            ProcessTerminator::Suspend { .. }
            | ProcessTerminator::Stop { .. }
            | ProcessTerminator::Finish { .. }
            // Its value has no arm: the process that runs it reports that.
            | ProcessTerminator::Match { fallback: None, .. } => return false,
            terminator => {
                pending.extend(crate::ir::process::process_terminator_values(terminator))
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        match kind(value) {
            ProcessValueKind::Local { process, .. } if *process != body.id => return false,
            ProcessValueKind::Signal { .. }
            | ProcessValueKind::Storage(_)
            | ProcessValueKind::StorageState { .. }
            | ProcessValueKind::HostCall { .. }
            | ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::Format { .. }
            | ProcessValueKind::Invalid => return false,
            ProcessValueKind::Attribute { attribute, .. } if attribute != "length" => return false,
            kind => crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                pending.push(operand)
            }),
        }
    }
    true
}
