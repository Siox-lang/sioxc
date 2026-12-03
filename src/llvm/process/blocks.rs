//! Block support checks and suspension points.

use super::*;

/// Whether a block is transactional for the currently implemented direct
/// subset. Unsupported blocks execute no foreign calls and publish no staged
/// writes before returning status 255.
pub(super) fn process_pattern_supported(pattern: &ProcessPattern) -> bool {
    match pattern {
        ProcessPattern::Wildcard
        | ProcessPattern::Number(_)
        | ProcessPattern::Range { .. }
        | ProcessPattern::Char(_) => true,
        ProcessPattern::BitMask { mask, value } => !mask.is_empty() && mask.len() == value.len(),
        ProcessPattern::Or(alternatives) => {
            !alternatives.is_empty() && alternatives.iter().all(process_pattern_supported)
        }
        ProcessPattern::Path { .. } | ProcessPattern::BitPattern(_) => false,
    }
}

pub(super) fn block_is_supported(
    design: &Design,
    process: &ProcessCfg,
    block: &siox::ir::ProcessBlock,
    values: &ProcessValueSupport,
) -> bool {
    let value = |id: ProcessValueId| values.get(id.0 as usize).copied().unwrap_or(false);
    let assignment_supported =
        |target, assigned| process_value_supported_for_target(design, target, assigned, values);
    let instructions = block.instructions.iter().all(|instruction| {
        let supported = match instruction {
            ProcessInstruction::Declare {
                local, initializer, ..
            } => {
                local_width(design, process.id, *local).is_some()
                    && initializer.is_none_or(|initializer| {
                        process
                            .locals
                            .get(local.0 as usize)
                            .and_then(|local| local.layout.as_ref())
                            .map_or_else(
                                || value(initializer),
                                |layout| {
                                    process_value_supported_in_layout(
                                        design,
                                        initializer,
                                        layout,
                                        values,
                                    ) && (!layout_has_packed_metadata(design, layout)
                                        || process_value_meta_supported(
                                            design,
                                            initializer,
                                            layout,
                                            values,
                                        ))
                                },
                            )
                    })
            }
            ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateLocal,
                target,
                value: assigned,
                ..
            } => {
                assignment_place_supported(
                    design,
                    *target,
                    process.id,
                    ProcessAssignment::ImmediateLocal,
                    values,
                ) && assignment_supported(*target, *assigned)
            }
            ProcessInstruction::Assign {
                semantics: ProcessAssignment::ImmediateStorage,
                target,
                value: assigned,
                ..
            } => {
                assignment_place_supported(
                    design,
                    *target,
                    process.id,
                    ProcessAssignment::ImmediateStorage,
                    values,
                ) && assignment_supported(*target, *assigned)
            }
            ProcessInstruction::Assign {
                semantics: ProcessAssignment::StagedSignal,
                target,
                value: assigned,
                ..
            } => {
                (staged_signal_group(design, *target).is_some()
                    || assignment_place_supported(
                        design,
                        *target,
                        process.id,
                        ProcessAssignment::StagedSignal,
                        values,
                    ))
                    && assignment_supported(*target, *assigned)
            }
            ProcessInstruction::Assign {
                semantics: ProcessAssignment::PerPlace,
                target,
                value: assigned,
                ..
            } => {
                supported_per_place_assignment(design, process.id, *target, *assigned)
                    && value(*assigned)
            }
            ProcessInstruction::Schedule {
                target,
                value: assigned,
                delay,
                ..
            } => {
                delayed_place(design, *target).is_some()
                    && dynamic_place(design, *target)
                        .is_none_or(|place| place.indices.iter().all(|index| value(index.value)))
                    && assignment_supported(*target, *assigned)
                    && value(*delay)
                    && design
                        .process_ir
                        .values
                        .get(delay.0 as usize)
                        .and_then(|value| value.bit_width)
                        .is_some_and(|width| width <= 64)
            }
            ProcessInstruction::Runtime {
                operation,
                arguments,
                format,
                ..
            } => runtime_instruction_supported(design, operation, arguments, format, values),
        };
        if !supported && std::env::var("SIOX_DBG").is_ok() {
            let k = format!("{:?}", instruction);
            eprintln!("DBG unsupported {}", &k[..k.len().min(200)]);
            let mut stack: Vec<ProcessValueId> = match instruction {
                ProcessInstruction::Runtime { arguments, .. } => arguments.clone(),
                ProcessInstruction::Assign { value, target, .. } => vec![*value, *target],
                ProcessInstruction::Declare {
                    initializer: Some(v),
                    ..
                } => vec![*v],
                _ => vec![],
            };
            let mut seen = std::collections::HashSet::new();
            while let Some(id) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let node = &design.process_ir.values[id.0 as usize];
                if value(id) {
                    continue;
                }
                let name = format!("{:?}", node.kind);
                let name: String = name.chars().take(110).collect();
                eprintln!(
                    "DBG v{} w={:?} layout={} ty={:?} {}",
                    id.0,
                    node.bit_width,
                    design.process_ir.value_layouts[id.0 as usize].is_some(),
                    node.ty,
                    name
                );
                stack.extend(siox::ir::process_value_dependencies(&node.kind));
            }
        }
        supported
    });
    let terminator = match &block.terminator {
        ProcessTerminator::Return { value: None, .. }
        | ProcessTerminator::Goto(_)
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => true,
        ProcessTerminator::Branch { condition, .. } => value(*condition),
        ProcessTerminator::Suspend {
            operation:
                siox::ir::ProcessSuspendOp::AwaitTime
                | siox::ir::ProcessSuspendOp::AwaitConditionFor { .. }
                | siox::ir::ProcessSuspendOp::SettleAwait,
            arguments,
            ..
        } => {
            let [delay] = arguments.as_slice() else {
                return false;
            };
            // Any 64-bit time: a literal, or one computed at run time
            // (`let t: time = 5ns; await t;`, #181).
            value(*delay)
                && design
                    .process_ir
                    .values
                    .get(delay.0 as usize)
                    .is_some_and(|delay| delay.bit_width.is_some_and(|width| width <= 64))
        }
        ProcessTerminator::Suspend {
            operation: siox::ir::ProcessSuspendOp::AwaitCondition,
            arguments,
            ..
        } => arguments.is_empty(),
        ProcessTerminator::Suspend {
            operation: siox::ir::ProcessSuspendOp::Settle,
            arguments,
            ..
        } => arguments.is_empty(),
        ProcessTerminator::For {
            local, iterable, ..
        } => {
            let range = range_loop_bounds(design, *iterable).is_some_and(|(left, right)| {
                local_width(design, process.id, *local) == Some(64)
                    && value(left)
                    && value(right)
                    && [left, right].into_iter().all(|bound| {
                        design
                            .process_ir
                            .values
                            .get(bound.0 as usize)
                            .and_then(|value| value.bit_width)
                            .is_some_and(|width| width <= 64)
                    })
            });
            let array = array_loop_shape(design, *iterable).is_some_and(|(layout, element, _)| {
                layout_width(element) == local_width(design, process.id, *local)
                    && layout_width(layout)
                        .is_some_and(|width| width <= super::super::emit::LLVM_MAX_INT_BITS)
                    && process_value_supported_in_layout(design, *iterable, layout, values)
                    && (!layout_has_packed_metadata(design, layout)
                        || process_value_meta_supported(design, *iterable, layout, values))
            });
            let dynamic_string = dynamic_string_value(design, *iterable)
                && local_width(design, process.id, *local)
                    == runtime_handle_element_width(process_value_layout(design, *iterable))
                && value(*iterable);
            range || array || dynamic_string
        }
        ProcessTerminator::Match {
            scrutinee, arms, ..
        } => {
            value(*scrutinee)
                && design
                    .process_ir
                    .values
                    .get(scrutinee.0 as usize)
                    .and_then(|value| value.bit_width)
                    .is_some_and(|width| {
                        width > 0 && width <= super::super::emit::LLVM_MAX_INT_BITS
                    })
                && !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| process_pattern_supported(&arm.pattern))
        }
        ProcessTerminator::Return { value: Some(_), .. } => false,
    };
    instructions && terminator
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_timed_suspend<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    resume: siox::ir::ProcessBlockId,
    delay: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    suspend_with_delay(
        context,
        module,
        builder,
        design,
        process,
        resume,
        None,
        delay,
        index_sites,
        cache,
    )
}

#[allow(clippy::too_many_arguments)]
fn suspend_with_delay<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    resume: siox::ir::ProcessBlockId,
    timeout: Option<siox::ir::ProcessBlockId>,
    delay: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    // A literal delay is an unsigned femtosecond count up to the end of the
    // timeline; one computed at run time is a signed `time`, which the
    // runtime rejects when negative.
    let computed = !matches!(
        design
            .process_ir
            .values
            .get(delay.0 as usize)
            .map(|value| &value.kind),
        Some(ProcessValueKind::Number(_) | ProcessValueKind::Suffixed { .. })
    );
    let delay = process_value_at(
        context,
        module,
        builder,
        design,
        delay,
        64,
        false,
        None,
        index_sites,
        cache,
    )?;
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let (name, mut arguments) = match timeout {
        // The timeout block rides between the recheck block and the delay.
        Some(timeout) => (
            if computed {
                "sx_runtime_suspend_condition_for_signed"
            } else {
                "sx_runtime_suspend_condition_for"
            },
            vec![i32.const_int(u64::from(timeout.0), false).into()],
        ),
        None => (
            if computed {
                "sx_runtime_suspend_signed_time"
            } else {
                "sx_runtime_suspend_time"
            },
            Vec::new(),
        ),
    };
    let mut parameters: Vec<inkwell::types::BasicMetadataTypeEnum> =
        vec![i32.into(); 2 + arguments.len()];
    parameters.push(i64.into());
    let function = module.get_function(name).unwrap_or_else(|| {
        module.add_function(
            name,
            context.void_type().fn_type(&parameters, false),
            Some(Linkage::External),
        )
    });
    arguments.insert(0, i32.const_int(u64::from(resume.0), false).into());
    arguments.insert(0, i32.const_int(u64::from(process.0), false).into());
    arguments.push(delay.into());
    builder.build_call(function, &arguments, "").ok()?;
    Some(())
}

/// `await <condition> for <time>`: wait for a state change, as
/// [`emit_condition_suspend`], and arm a timer that resumes at `timeout`.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_condition_for_suspend<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    recheck: siox::ir::ProcessBlockId,
    timeout: siox::ir::ProcessBlockId,
    delay: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    suspend_with_delay(
        context,
        module,
        builder,
        design,
        process,
        recheck,
        Some(timeout),
        delay,
        index_sites,
        cache,
    )
}

pub(super) fn emit_condition_suspend<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    process: ProcessId,
    resume: siox::ir::ProcessBlockId,
) -> Option<()> {
    let i32 = context.i32_type();
    let suspend = module
        .get_function("sx_runtime_suspend_condition")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_suspend_condition",
                context
                    .void_type()
                    .fn_type(&[i32.into(), i32.into()], false),
                Some(Linkage::External),
            )
        });
    builder
        .build_call(
            suspend,
            &[
                i32.const_int(u64::from(process.0), false).into(),
                i32.const_int(u64::from(resume.0), false).into(),
            ],
            "",
        )
        .ok()?;
    Some(())
}

/// The settle that ends an `await … for`: `sx_runtime_settle_await`, which
/// disarms the timer, with the timeout's sign checked when it was computed.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_settle_await<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    resume: siox::ir::ProcessBlockId,
    delay: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let computed = !matches!(
        design
            .process_ir
            .values
            .get(delay.0 as usize)
            .map(|value| &value.kind),
        Some(ProcessValueKind::Number(_) | ProcessValueKind::Suffixed { .. })
    );
    let delay = process_value_at(
        context,
        module,
        builder,
        design,
        delay,
        64,
        false,
        None,
        index_sites,
        cache,
    )?;
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let name = if computed {
        "sx_runtime_settle_await_signed"
    } else {
        "sx_runtime_settle_await"
    };
    let function = module.get_function(name).unwrap_or_else(|| {
        module.add_function(
            name,
            context
                .void_type()
                .fn_type(&[i32.into(), i32.into(), i64.into()], false),
            Some(Linkage::External),
        )
    });
    builder
        .build_call(
            function,
            &[
                i32.const_int(u64::from(process.0), false).into(),
                i32.const_int(u64::from(resume.0), false).into(),
                delay.into(),
            ],
            "",
        )
        .ok()?;
    Some(())
}

pub(super) fn emit_settle_suspend<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    process: ProcessId,
    resume: siox::ir::ProcessBlockId,
) -> Option<()> {
    let i32 = context.i32_type();
    let function = module.get_function("sx_runtime_settle").unwrap_or_else(|| {
        module.add_function(
            "sx_runtime_settle",
            context
                .void_type()
                .fn_type(&[i32.into(), i32.into()], false),
            Some(Linkage::External),
        )
    });
    builder
        .build_call(
            function,
            &[
                i32.const_int(u64::from(process.0), false).into(),
                i32.const_int(u64::from(resume.0), false).into(),
            ],
            "",
        )
        .ok()?;
    Some(())
}
