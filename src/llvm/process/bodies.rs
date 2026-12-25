//! The bodies of functions with control flow of their own, each one internal
//! function that every call of it runs.
//!
//! A body is a process the scheduler never runs ([`ProcessActivation::Called`]):
//! its blocks and locals are emitted as a process's are, and its locals are
//! its activation's, as nothing is left in them by an earlier call. It takes
//! each parameter as its value, with the codes of its elements beside it where
//! it has any, and returns its result the same way.
//!
//! A check that fails in a body latches as it does in a process, by the place
//! in the source, and the body returns at once. Its caller then leaves by the
//! same latch, up to the process, which reports it.

use super::*;
use inkwell::types::BasicMetadataTypeEnum;

/// A value's width, and that of the codes beside it.
type Widths = (u32, Option<u32>);

/// The processes the scheduler runs, and the bodies only calls run, which come
/// after them.
pub(super) fn scheduled_processes(design: &Design) -> (&[ProcessCfg], &[ProcessCfg]) {
    let processes = &design.process_ir.processes;
    processes.split_at(processes.partition_point(|process| !is_called(process)))
}

/// How many processes the scheduler runs.
pub(in crate::llvm) fn scheduled_count(design: &Design) -> u32 {
    scheduled_processes(design).0.len() as u32
}

pub(super) fn is_called(process: &ProcessCfg) -> bool {
    matches!(process.activation, ProcessActivation::Called { .. })
}

pub(super) fn is_body_call(design: &Design, value: ProcessValueId) -> bool {
    matches!(
        design
            .process_ir
            .values
            .get(value.0 as usize)
            .map(|value| &value.kind),
        Some(ProcessValueKind::BodyCall { .. })
    )
}

/// Whether each argument can be built as the parameter it is given to.
pub(super) fn body_call_supported(
    design: &Design,
    body: ProcessId,
    arguments: &[ProcessValueId],
    supported: &ProcessValueSupport,
) -> bool {
    let Some(body) = design.process_ir.processes.get(body.0 as usize) else {
        return false;
    };
    (arguments.iter().zip(parameters(body))).all(|(argument, local)| {
        let local = &body.locals[local.0 as usize];
        match &local.layout {
            Some(layout) => {
                process_value_supported_in_layout(design, *argument, layout, supported)
                    && (!layout_has_packed_metadata(design, layout)
                        || process_value_meta_supported(design, *argument, layout, supported))
            }
            None => (supported.get(argument.0 as usize))
                .copied()
                .unwrap_or(false),
        }
    })
}

fn parameters(body: &ProcessCfg) -> &[ProcessLocalId] {
    match &body.activation {
        ProcessActivation::Called { parameters, .. } => parameters,
        _ => &[],
    }
}

/// Whether `body` reports its failures at the call it is given.
fn takes_caller(body: &ProcessCfg) -> bool {
    matches!(body.activation, ProcessActivation::Called { tracked, .. } if tracked)
}

fn widths(design: &Design, body: &ProcessCfg, local: ProcessLocalId) -> Option<Widths> {
    let width = local_width(design, body.id, local)?;
    Some((width, local_meta_width(design, body.id, local)))
}

fn parameter_widths(design: &Design, body: &ProcessCfg) -> Option<Vec<Widths>> {
    (parameters(body).iter())
        .map(|local| widths(design, body, *local))
        .collect()
}

fn result_widths(design: &Design, body: &ProcessCfg) -> Option<Widths> {
    match body.activation {
        ProcessActivation::Called { result, .. } => widths(design, body, result),
        _ => None,
    }
}

/// The function `body` is emitted as, declared by whichever comes first, a
/// call or the body.
pub(super) fn body_function<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    body: &ProcessCfg,
) -> Option<FunctionValue<'ctx>> {
    let name = shared::body_name(body.id);
    if let Some(function) = module.get_function(&name) {
        return Some(function);
    }
    let int = |width| {
        context
            .custom_width_int_type(std::num::NonZeroU32::new(width)?)
            .ok()
    };
    let mut takes: Vec<BasicMetadataTypeEnum> = Vec::new();
    for (width, codes) in parameter_widths(design, body)? {
        takes.push(int(width)?.into());
        if let Some(codes) = codes {
            takes.push(int(codes)?.into());
        }
    }
    if takes_caller(body) {
        takes.push(context.i32_type().into());
    }
    let (width, codes) = result_widths(design, body)?;
    let ty = match codes {
        Some(codes) => context
            .struct_type(&[int(width)?.into(), int(codes)?.into()], false)
            .fn_type(&takes, false),
        None => int(width)?.fn_type(&takes, false),
    };
    let function = module.add_function(&name, ty, Some(Linkage::Internal));
    if takes_caller(body) {
        name_caller(function);
    }
    Some(function)
}

/// Give the parameters of `body` what it was called with. One that calls
/// itself leaves by `failed` when the native stack has no room for it.
pub(super) fn enter_body<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    body: &ProcessCfg,
    function: FunctionValue<'ctx>,
    failed: BasicBlock<'ctx>,
) -> Option<()> {
    if design.process_ir.body_recurs(body.id) {
        let name = shared::body_name(body.id);
        let named = body.label.as_deref().unwrap_or_default();
        let room = frame_room(context, module, builder, &name, named)?;
        let refuse = context.append_basic_block(function, "frame.refuse");
        let enter = context.append_basic_block(function, "frame.enter");
        builder.build_conditional_branch(room, enter, refuse).ok()?;
        builder.position_at_end(refuse);
        stop_process(context, module, builder)?;
        builder.build_unconditional_branch(failed).ok()?;
        builder.position_at_end(enter);
    }
    let mut given = function
        .get_param_iter()
        .map(|given| given.into_int_value());
    for (local, (width, codes)) in parameters(body).iter().zip(parameter_widths(design, body)?) {
        let name = local_state_name(body.id, *local);
        store_state(module, builder, &name, width, given.next()?)?;
        if let Some(codes) = codes {
            let name = local_meta_name(body.id, *local);
            store_state(module, builder, &name, codes, given.next()?)?;
        }
    }
    Some(())
}

/// Return `result` from a body.
#[allow(clippy::too_many_arguments)]
pub(super) fn leave_body<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    body: &ProcessCfg,
    result: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let (width, codes) = result_widths(design, body)?;
    let layout = process_value_layout(design, result);
    let value = match layout {
        Some(layout) => process_value_in_layout(
            context,
            module,
            builder,
            design,
            result,
            layout,
            None,
            index_sites,
            cache,
        )?,
        None => process_value(
            context,
            module,
            builder,
            design,
            result,
            None,
            index_sites,
            cache,
        )?,
    };
    let value = fit(builder, value, width)?;
    let (Some(codes), Some(layout)) = (codes, layout) else {
        builder.build_return(Some(&value)).ok()?;
        return Some(());
    };
    let beside = process_value_meta_in_layout(
        context,
        module,
        builder,
        design,
        result,
        layout,
        None,
        index_sites,
        cache,
    )?;
    let beside = fit(builder, beside, codes)?;
    builder
        .build_aggregate_return(&[value.into(), beside.into()])
        .ok()?;
    Some(())
}

/// Leave a body whose check failed: its caller reads the latch, not this.
pub(super) fn abandon_body(builder: &Builder<'_>, function: FunctionValue<'_>) {
    let returned = function.get_type().get_return_type();
    let nothing = returned.expect("a body returns a value").const_zero();
    builder.build_return(Some(&nothing)).unwrap();
}

/// Run the body `call` calls: what it returns, and the codes beside it.
pub(super) fn body_call<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    call: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<(IntValue<'ctx>, Option<IntValue<'ctx>>)> {
    let ProcessValueKind::BodyCall {
        body,
        arguments,
        caller,
    } = &design.process_ir.values.get(call.0 as usize)?.kind
    else {
        return None;
    };
    let body = design.process_ir.processes.get(body.0 as usize)?;
    let function = body_function(context, module, design, body)?;
    let mut passed: Vec<inkwell::values::BasicMetadataValueEnum> = Vec::new();
    let widths = parameter_widths(design, body)?;
    for ((argument, local), (width, codes)) in arguments.iter().zip(parameters(body)).zip(widths) {
        let layout = body.locals.get(local.0 as usize)?.layout.as_ref();
        let value = match layout {
            Some(layout) => process_value_in_layout(
                context,
                module,
                builder,
                design,
                *argument,
                layout,
                None,
                index_sites,
                cache,
            )?,
            None => process_value_at(
                context,
                module,
                builder,
                design,
                *argument,
                width,
                process_value_is_signed(design, *argument),
                None,
                index_sites,
                cache,
            )?,
        };
        passed.push(fit(builder, value, width)?.into());
        if let (Some(codes), Some(layout)) = (codes, layout) {
            let beside = process_value_meta_in_layout(
                context,
                module,
                builder,
                design,
                *argument,
                layout,
                None,
                index_sites,
                cache,
            )?;
            passed.push(fit(builder, beside, codes)?.into());
        }
    }
    if takes_caller(body) {
        passed.push(passed_caller(context, builder, design, *caller)?.into());
    }
    // The body never runs on the stand-in of an argument that failed.
    stop_on_failure(context, module, builder, design, cache)?;
    let inkwell::values::ValueKind::Basic(returned) = builder
        .build_call(function, &passed, "pv.body")
        .ok()?
        .try_as_basic_value()
    else {
        return None;
    };
    // A body is emitted before what calls it, so whether it can fail shows; one
    // that calls itself is not finished, and its failing exit still there.
    let fails = function.get_basic_blocks().is_empty()
        || (function.get_basic_blocks().iter()).any(|block| block.get_name() == RUNTIME_FAILED);
    if fails {
        latch_emitted();
    }
    if !returned.is_struct_value() {
        return Some((returned.into_int_value(), None));
    }
    let returned = returned.into_struct_value();
    let part = |at, name| builder.build_extract_value(returned, at, name).ok();
    Some((
        part(0, "pv.body.value")?.into_int_value(),
        Some(part(1, "pv.body.codes")?.into_int_value()),
    ))
}
