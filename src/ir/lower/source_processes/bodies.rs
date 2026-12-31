//! Functions with control flow of their own, called instead of expanded.
//!
//! A function the value graph cannot hold (it loops, or returns from within a
//! branch) is expanded into the blocks of the process that calls it. Its first
//! call of a signature expands it once into a body of its own instead, over
//! locals that stand for its parameters, by the same expansion; that call and
//! the later ones of the signature then run the body.
//!
//! A function called while its body is being built calls that body: recursion
//! is that of the native code.
//!
//! What a body writes of its parameters it returns with its result, and its
//! caller writes that to the places it passed: VHDL's copy back of an `inout`
//! parameter.
//!
//! Only a body that is all of the call is one: it reads and writes nothing but
//! its own locals and the runtime arrays they hold, never waits and drives
//! nothing. Any other is expanded where it is called, as is every one in
//! hardware, whose blocks the scheduler and an export read, and in a debug
//! build, where the debugger shows the expansion as the calls it is written
//! as. There only a recursion that no frame can keep runs by its body.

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
    pub(super) caller: Option<Caller>,
}

/// A body, and what a call of it does with what it returns.
pub(super) struct Built {
    pub(super) body: ProcessCfg,
    /// The read of the local it returns.
    returned: ProcessValueId,
    /// The function has a result, which is what the body returns or, when it
    /// writes parameters too, part of that.
    result: Option<ProcessValueId>,
    /// The parameters it writes.
    written: Vec<usize>,
    /// It writes to an array, which may be one a parameter holds.
    stores: bool,
}

/// A body being built, which a call of its function in it calls again.
pub(super) struct Building {
    key: InlineFunctionKey,
    /// What such a call must have in common with the one it is built for.
    signature: String,
    id: ProcessId,
    /// The local with its result and the read of it, once it has one.
    result: Option<(ProcessLocal, ProcessValueId)>,
}

/// Whether a call of `key` in `process` may run a body. A function that is
/// being expanded can only by its own, being built.
pub(super) fn calls_bodies(
    key: InlineFunctionKey,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> bool {
    let bodies = context.called_bodies.borrow();
    bodies.enabled
        && (!context.keep_calls || context.body_functions.contains(&key.declaration))
        && (!context.active_function(key)
            || (bodies.building.iter()).any(|building| building.key == key))
        && process.region == ProcessRegion::Procedural
}

/// Whether a match in `process` warns of a metavalue: in a test's process, and
/// in what that calls, not in a connection.
pub(super) fn warns(process: &ProcessCfg, context: &LoweringContext<'_>) -> bool {
    match process.activation {
        ProcessActivation::TimeZero => true,
        ProcessActivation::Called { .. } => context.called_bodies.borrow().warns,
        _ => false,
    }
}

/// The body being built in `process` returns `result`.
pub(super) fn returns(
    result: ProcessValueId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) {
    let ProcessValueKind::Local { local, .. } = context.process_ir.values[result.0 as usize].kind
    else {
        unreachable!("a call's result is a local")
    };
    let declared = process.locals[local.0 as usize].clone();
    if let Some(building) = context.called_bodies.borrow_mut().building.last_mut() {
        building.result = Some((declared, result));
    }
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
        Some(layout) => cfg_calls::layout_storage_width(layout).filter(|width| *width > 0)?,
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
        range: None,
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
    let taken = taken(called, arguments, &parameters, process, context);
    let (body, declared, returned, result, written) = if context.active_function(called.key) {
        let bodies = context.called_bodies.borrow();
        let building = (bodies.building.iter().rev())
            .find(|building| building.key == called.key && building.signature == taken)?;
        let (declared, result) = building.result.clone()?;
        (building.id, declared, result, Some(result), Vec::new())
    } else {
        let body = known_body(called, parameters, taken, process, context)?;
        let bodies = context.called_bodies.borrow();
        let built = &bodies.bodies[body as usize];
        if share_a_place(arguments, built, context.process_ir) {
            return None;
        }
        let ProcessActivation::Called { result: local, .. } = built.body.activation else {
            unreachable!("built as one")
        };
        let declared = built.body.locals[local.0 as usize].clone();
        let id = ProcessId(BODIES + body);
        let written = built.written.clone();
        (id, declared, built.returned, built.result, written)
    };
    let mut arguments = arguments.to_vec();
    // Where each written parameter goes, unless what is passed is no place.
    let mut places = Vec::new();
    for index in written {
        let place = place_to_write(arguments[index], process, context)?;
        if place {
            arguments[index] = capture_process_argument(arguments[index], context, process, block);
        }
        places.push((index, place));
    }
    let span = context.process_ir.values[called.call.0 as usize].span;
    let like = |value: ProcessValueId, kind, context: &mut LoweringContext<'_>| {
        let node = context.process_ir.values[value.0 as usize].clone();
        let layout = context.process_ir.value_layouts[value.0 as usize].clone();
        let made = push_value(span, node.ty, node.bit_width, kind, context);
        context.process_ir.value_layouts[made.0 as usize] = layout;
        made
    };
    let run = ProcessValueKind::BodyCall {
        body,
        arguments: arguments.clone(),
        caller: called.caller,
    };
    let run = like(returned, run, context);
    let local = ProcessLocalId(process.locals.len() as u32);
    process.locals.push(ProcessLocal {
        id: local,
        name: format!("<return:{}>", local.0),
        source: None,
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
    let read = ProcessValueKind::Local {
        process: process.id,
        local,
    };
    let read = like(returned, read, context);
    let whole = places.len() + result.iter().len() == 1;
    let part = |of: ProcessValueId, name: String, context: &mut LoweringContext<'_>| match whole {
        true => read,
        false => {
            let field = ProcessValueKind::Field {
                base: read,
                field: name,
            };
            like(of, field, context)
        }
    };
    for (index, place) in places {
        if !place {
            continue;
        }
        let target = arguments[index];
        let value = part(target, written_name(index), context);
        let semantics = process_place_assignment(target, context.process_ir)?;
        process.blocks[block.0 as usize]
            .instructions
            .push(ProcessInstruction::Assign {
                semantics,
                driver_context: None,
                target,
                value,
                span,
            });
    }
    // A procedure's is not read.
    let Some(result) = result.filter(|_| !whole) else {
        return Some(read);
    };
    // Taken here: the caller may read it anywhere after.
    let value = part(result, RESULT.into(), context);
    Some(cfg_calls::frame_copy(value, process, context, block))
}

const RESULT: &str = "result";

fn written_name(parameter: usize) -> String {
    format!("written.{parameter}")
}

/// Whether `argument`, given to a parameter that is written, is a place to
/// write it to; one that is not is the call's own. `None` for a place whose
/// writes a copy at the end does not stand for: a signal, a test's as a
/// design's, whose value stays while it is written (the parameter reads the
/// signal, not what the call has assigned to it), elements of an array, and
/// one with a range, checked at each write. A list or a text of a test is a
/// variable, no signal.
fn place_to_write(
    argument: ProcessValueId,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> Option<bool> {
    let ranged =
        operand_source_layout(argument, process, context).is_some_and(|layout| has_range(&layout));
    let ir = &*context.process_ir;
    match process_place_assignment(argument, ir) {
        // A slice of an unpacked array is written back by elements.
        None => (runtime_element_place(argument, context).is_none()
            && unpacked_slice_argument(argument, context).is_none())
        .then_some(false),
        Some(ProcessAssignment::ImmediateLocal) => (!ranged).then_some(true),
        Some(ProcessAssignment::ImmediateStorage) => {
            (!ranged && is_stored_variable(argument, context)).then_some(true)
        }
        Some(_) => None,
    }
}

fn has_range(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Scalar { value_range, .. } => value_range.is_some(),
        LayoutKind::Array { element, .. } => has_range(element),
        LayoutKind::Struct { fields, .. } => fields.iter().any(|field| has_range(&field.layout)),
        _ => false,
    }
}

/// Whether a place that `built` changes for one of `arguments` is read by
/// another, which would see the write in the expansion only.
fn share_a_place(arguments: &[ProcessValueId], built: &Built, ir: &ProcessIr) -> bool {
    let places: Vec<_> = (arguments.iter())
        .map(|argument| places_read(*argument, ir))
        .collect();
    let changed = |index: usize| {
        let layout = &built.body.locals[index].layout;
        built.written.contains(&index)
            || built.stores && layout.as_ref().is_some_and(holds_an_array)
    };
    (0..places.len())
        .filter(|index| changed(*index))
        .any(|index| {
            (places.iter().enumerate())
                .any(|(other, read)| other != index && !read.is_disjoint(&places[index]))
        })
}

/// The locals and storages `value` reads.
pub(super) fn places_read(
    value: ProcessValueId,
    ir: &ProcessIr,
) -> std::collections::HashSet<(bool, u32)> {
    let mut places = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        match &ir.values[value.0 as usize].kind {
            ProcessValueKind::Local { local, .. } => {
                places.insert((true, local.0));
            }
            ProcessValueKind::Storage(storage) => {
                places.insert((false, storage.0));
            }
            kind => crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                pending.push(operand)
            }),
        }
    }
    places
}

/// Whether a value laid out so names an array that lives apart from it.
pub(super) fn holds_an_array(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Array { range: None, .. } => true,
        LayoutKind::Array { element, .. } => holds_an_array(element),
        LayoutKind::Struct { fields, .. } => {
            fields.iter().any(|field| holds_an_array(&field.layout))
        }
        _ => false,
    }
}

/// The body `called` runs, built if it is the first of its signature. `None`
/// when its function is to be expanded.
fn known_body<'a>(
    called: &BodyCall<'a>,
    parameters: Vec<ProcessLocal>,
    taken: String,
    process: &ProcessCfg,
    context: &mut LoweringContext<'a>,
) -> Option<u32> {
    let call = called.call.0 as usize;
    let warns = warns(process, context);
    // A function around this one that has no type arguments adds nothing.
    let generic: Vec<_> = (context.generic_arguments.iter())
        .filter(|arguments| !arguments.is_empty())
        .collect();
    let signature = format!(
        "{warns}{:?}{:?}->{:?}{:?}{taken}",
        called.key,
        generic,
        context.process_ir.values[call].ty,
        (context.process_ir.value_layouts[call].as_ref()).map(shape),
    );
    let known = (context.called_bodies.borrow().known)
        .get(&signature)
        .copied();
    if let Some(body) = known {
        return body;
    }
    let recursions = context.recursive_calls.borrow().len();
    let values = context.process_ir.values.len();
    let outer = std::mem::replace(&mut context.called_bodies.borrow_mut().warns, warns);
    let body = build_body(called, parameters, taken, process, context);
    context.called_bodies.borrow_mut().warns = outer;
    if body.is_none() {
        truncate_process_values(context, values);
    }
    // One found recursive here may be found otherwise elsewhere.
    if body.is_some() || context.recursive_calls.borrow().len() == recursions {
        (context.called_bodies.borrow_mut().known).insert(signature, body);
    }
    context.recursive_calls.borrow_mut().truncate(recursions);
    body
}

/// What the expansion of a call depends on of what it is given: its type
/// arguments, and the types and layouts of the others.
fn taken(
    called: &BodyCall<'_>,
    arguments: &[ProcessValueId],
    parameters: &[ProcessLocal],
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> String {
    let span = context.process_ir.values[called.call.0 as usize].span;
    let (receiver, arguments) = arguments.split_at(called.receiver.iter().len());
    let mut types = cfg_calls::call_generic_arguments(
        called.function,
        receiver.first().copied(),
        arguments,
        process,
        context,
        span,
        context.process_ir.values[called.call.0 as usize]
            .ty
            .as_ref(),
    );
    types.sort_by_key(|(parameter, _)| parameter.0);
    let mut taken = format!("{types:?}");
    for parameter in parameters {
        let shape = parameter.layout.as_ref().map(shape);
        taken.push_str(&format!("|{:?}/{shape:?}", parameter.ty));
    }
    taken
}

/// `layout` without the places its types are written at: each call may write
/// the same one.
fn shape(layout: &SourceLayout) -> LayoutKind {
    fn clear(layout: &mut SourceLayout) {
        layout.span = crate::diag::Span::new(crate::diag::FileId(0), 0..0);
        match &mut layout.kind {
            LayoutKind::Array { element, .. } => clear(element),
            LayoutKind::Packed {
                element: Some(element),
                ..
            } => clear(element),
            LayoutKind::Struct { fields, .. } => {
                fields.iter_mut().for_each(|field| clear(&mut field.layout));
            }
            _ => {}
        }
    }
    let mut layout = layout.clone();
    clear(&mut layout);
    layout.kind
}

/// Expand `called` into a body of its own, over `parameters`.
fn build_body<'a>(
    called: &BodyCall<'a>,
    parameters: Vec<ProcessLocal>,
    signature: String,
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
            tracked: called.function.track_caller,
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
    let own = Building {
        key: called.key,
        signature,
        id: building,
        result: None,
    };
    context.called_bodies.borrow_mut().building.push(own);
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
    context.called_bodies.borrow_mut().building.pop();
    context.frames = frames;
    context.inline_return_blocks = returns;
    context.inline_scope = scope;
    let result = result?;
    let written = written_parameters(&body, context.process_ir)?;
    let stores = stores(first, context.process_ir);
    // Its own calls were made before what it writes was known.
    let recurs = (context.process_ir.values[first..].iter()).any(
        |value| matches!(value.kind, ProcessValueKind::BodyCall { body, .. } if body == building),
    );
    if recurs && (stores || !written.is_empty()) {
        return None;
    }
    let result = (called.function.ret.is_some() || written.is_empty()).then_some(result);
    let returned = returned(result, &written, block, &mut body, context)?;
    body.blocks[block.0 as usize].terminator = ProcessTerminator::Return {
        value: Some(returned),
        span: None,
    };
    let local = match context.process_ir.values[returned.0 as usize].kind {
        ProcessValueKind::Local { process, local } if process == building => local,
        _ => return None,
    };
    if let ProcessActivation::Called { result, .. } = &mut body.activation {
        *result = local;
    }
    stands_alone(&body, context.process_ir).then_some(())?;
    let mut called = context.called_bodies.borrow_mut();
    let index = called.bodies.len() as u32;
    body.id = ProcessId(BODIES + index);
    for value in &mut context.process_ir.values[first..] {
        if let ProcessValueKind::Local { process, .. }
        | ProcessValueKind::BodyCall { body: process, .. } = &mut value.kind
        {
            if *process == building {
                *process = body.id;
            }
        }
    }
    called.bodies.push(Built {
        body,
        returned,
        result,
        written,
        stores,
    });
    called.ends.push(context.process_ir.values.len());
    Some(index)
}

/// What a body returns: its `result`, or with the parameters it has `written`
/// a struct of them all, made at the end of `block`.
fn returned(
    result: Option<ProcessValueId>,
    written: &[usize],
    block: ProcessBlockId,
    body: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let mut parts: Vec<_> = (result.iter())
        .map(|result| (RESULT.to_string(), *result))
        .collect();
    for &parameter in written {
        let read = cfg_calls::local_value(ProcessLocalId(parameter as u32), body, context);
        let node = &mut context.process_ir.values[read.0 as usize];
        node.bit_width = node.bit_width.or(Some(64));
        parts.push((written_name(parameter), read));
    }
    if let [(_, only)] = parts.as_slice() {
        return Some(*only);
    }
    let span = body.span;
    let mut fields = Vec::new();
    for (name, value) in &parts {
        let ty = process_value_type(*value, context);
        let layout = operand_source_layout(*value, body, context)
            .or_else(|| process_layout_for_type(ty.as_ref()?, span, context))?;
        if has_range(&layout) {
            return None;
        }
        fields.push(crate::ir::LayoutField {
            name: name.clone(),
            direction: None,
            layout,
        });
    }
    let layout = SourceLayout {
        span,
        kind: LayoutKind::Struct {
            name: "<returned>".into(),
            view: None,
            owner: None,
            fields,
            overlay: false,
        },
    };
    let width = cfg_calls::layout_storage_width(&layout)?;
    let fields = (parts.into_iter())
        .map(|(name, value)| ProcessAggregateField {
            name: Some(name),
            value: Some(value),
            span,
        })
        .collect();
    let mut push = |kind| {
        let value = push_value(span, None, Some(width), kind, context);
        context.process_ir.value_layouts[value.0 as usize] = Some(layout.clone());
        value
    };
    let whole = push(ProcessValueKind::Construct {
        ty: None,
        fields,
        spread: None,
    });
    let local = ProcessLocalId(body.locals.len() as u32);
    let read = push(ProcessValueKind::Local {
        process: body.id,
        local,
    });
    body.locals.push(ProcessLocal {
        id: local,
        name: "<returned>".into(),
        source: None,
        span,
        scope: None,
        ty: None,
        layout: Some(layout),
        known: false,
        range: None,
    });
    body.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Declare {
            local,
            initializer: Some(whole),
            span,
        });
    Some(read)
}

/// The local of `body` that `target` is a place in.
fn own_local(
    body: &ProcessCfg,
    mut target: ProcessValueId,
    ir: &ProcessIr,
) -> Option<ProcessLocalId> {
    loop {
        match &ir.values[target.0 as usize].kind {
            ProcessValueKind::Local { process, local } => {
                return (*process == body.id).then_some(*local);
            }
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::Index { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => target = *base,
            _ => return None,
        }
    }
}

/// The parameters `body` writes. `None` when it writes more than locals.
fn written_parameters(body: &ProcessCfg, ir: &ProcessIr) -> Option<Vec<usize>> {
    let ProcessActivation::Called { parameters, .. } = &body.activation else {
        return None;
    };
    let mut written = std::collections::BTreeSet::new();
    for instruction in (body.blocks.iter()).flat_map(|block| &block.instructions) {
        if let ProcessInstruction::Assign { target, .. } = instruction {
            let local = own_local(body, *target, ir)?.0 as usize;
            if local < parameters.len() {
                written.insert(local);
            }
        }
    }
    Some(written.into_iter().collect())
}

/// Whether a value from `first` on stores into a runtime array.
fn stores(first: usize, ir: &ProcessIr) -> bool {
    ir.values[first..].iter().any(|value| {
        matches!(
            value.kind,
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::ArrayStore
                    | ProcessHostValueOp::ArrayPush
                    | ProcessHostValueOp::ArrayResize,
                ..
            }
        )
    })
}

/// Whether `body` is all of the call: what it does stays in its own locals and
/// the arrays they hold.
fn stands_alone(body: &ProcessCfg, ir: &ProcessIr) -> bool {
    let kind = |value: ProcessValueId| &ir.values[value.0 as usize].kind;
    // A handle is one of them: what it names lives as long as the test.
    let plain = body.locals.iter().all(|local| match &local.layout {
        Some(layout) => cfg_calls::layout_storage_width(layout).is_some(),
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
                } => own_local(body, *target, ir).is_some(),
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
            | ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::Format { .. }
            | ProcessValueKind::Invalid => return false,
            // What the runtime does for a value or to an array it holds.
            ProcessValueKind::HostCall { operation, .. }
                if !matches!(
                    operation,
                    ProcessHostValueOp::StringLength
                        | ProcessHostValueOp::StringIndex
                        | ProcessHostValueOp::StringEquals
                        | ProcessHostValueOp::StringEqualsUtf8
                        | ProcessHostValueOp::StringFrom
                        | ProcessHostValueOp::ArrayFrom
                        | ProcessHostValueOp::ArrayCopy
                        | ProcessHostValueOp::ArrayPush
                        | ProcessHostValueOp::ArrayResize
                        | ProcessHostValueOp::ArraySlice
                        | ProcessHostValueOp::ArrayRelabel
                        | ProcessHostValueOp::ArrayBound
                        | ProcessHostValueOp::ArrayWalk
                        | ProcessHostValueOp::ArrayStore
                        | ProcessHostValueOp::ArrayText
                ) =>
            {
                return false
            }
            ProcessValueKind::Attribute { attribute, .. } if attribute != "length" => return false,
            kind => crate::ir::process::for_each_process_value_dependency(kind, |operand| {
                pending.push(operand)
            }),
        }
    }
    true
}
