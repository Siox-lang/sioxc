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
                        if is_body_call(design, initializer) {
                            return value(initializer);
                        }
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
                    || staged_element(design, *target).is_some_and(|(_, index, _)| value(index))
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
        supported
    });
    let terminator = match &block.terminator {
        ProcessTerminator::Return { value: None, .. }
        | ProcessTerminator::Goto(_)
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => true,
        ProcessTerminator::Branch { condition, .. } => value(*condition),
        ProcessTerminator::Suspend {
            operation: siox::ir::ProcessSuspendOp::AwaitMet,
            arguments,
            ..
        } if arguments.is_empty() => true,
        ProcessTerminator::Suspend {
            operation:
                siox::ir::ProcessSuspendOp::AwaitTime
                | siox::ir::ProcessSuspendOp::AwaitConditionFor { .. }
                | siox::ir::ProcessSuspendOp::AwaitMet,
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
            let array = array_loop_shape(design, *iterable).is_some_and(|array| {
                let layout = array.layout;
                // An element of an array of vectors or structs is taken out of
                // its field.
                let element_width = match composite_element(layout) {
                    Some((element, _)) => layout_width(element),
                    None => Some(array.element_width),
                };
                element_width == local_width(design, process.id, *local)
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
        ProcessTerminator::Return {
            value: Some(result),
            ..
        } => is_called(process) && value(*result),
    };
    instructions && terminator
}

/// A reachable block outside the direct subset returns
/// [`PROCESS_UNSUPPORTED`] and fails the test only when it runs. Report it
/// while compiling instead, at the first instruction that cannot lower.
pub(in crate::llvm) fn reject_unsupported_blocks(
    design: &Design,
    sources: Option<&siox::diag::SourceMap>,
    facts: &HardwareValueFacts,
) -> Result<(), String> {
    match first_unsupported(design, facts) {
        Some((process, block, span)) => Err(unlowered(process, block, span, sources)),
        None => Ok(()),
    }
}

/// How the failure begins that [`unsupported_code`] has the place of.
pub const UNSUPPORTED_CODE: &str = "no native lowering for this process code yet";

/// Where the first process code is that has no native lowering, for a design
/// whose emission failed.
pub fn unsupported_code(design: &Design) -> Option<siox::diag::Span> {
    first_unsupported(design, &HardwareValueFacts::new(design)).map(|(_, _, span)| span)
}

fn first_unsupported<'d>(
    design: &'d Design,
    facts: &HardwareValueFacts,
) -> Option<(&'d ProcessCfg, u32, siox::diag::Span)> {
    let values = &facts.supported;
    for process in &design.process_ir.processes {
        let mut reachable = vec![false; process.blocks.len()];
        let mut stack = vec![process.entry];
        while let Some(id) = stack.pop() {
            let Some(seen) = reachable.get_mut(id.0 as usize) else {
                continue;
            };
            if std::mem::replace(seen, true) {
                continue;
            }
            stack.extend(crate::ir::process::successors(
                &process.blocks[id.0 as usize].terminator,
            ));
        }
        for block in &process.blocks {
            if !reachable[block.id.0 as usize] || block_is_supported(design, process, block, values)
            {
                continue;
            }
            let alone = |instruction: &ProcessInstruction| siox::ir::ProcessBlock {
                id: block.id,
                instructions: vec![instruction.clone()],
                terminator: ProcessTerminator::Return {
                    value: None,
                    span: None,
                },
            };
            let span = block
                .instructions
                .iter()
                .find(|instruction| {
                    !block_is_supported(design, process, &alone(instruction), values)
                })
                .map_or(process.span, instruction_span);
            return Some((process, block.id.0, span));
        }
    }
    None
}

fn instruction_span(instruction: &ProcessInstruction) -> siox::diag::Span {
    match instruction {
        ProcessInstruction::Declare { span, .. }
        | ProcessInstruction::Assign { span, .. }
        | ProcessInstruction::Schedule { span, .. }
        | ProcessInstruction::Runtime { span, .. } => *span,
    }
}

fn unlowered(
    process: &ProcessCfg,
    block: u32,
    span: siox::diag::Span,
    sources: Option<&siox::diag::SourceMap>,
) -> String {
    let location = sources
        .and_then(|sources| sources.location(span))
        .unwrap_or_default();
    format!(
        "{UNSUPPORTED_CODE} (process {} block {block}): {location}",
        process.id.0
    )
}

/// The name of the block a bad resume id, or a `match` no arm covered, goes to.
pub(super) const INVALID_BLOCK: &std::ffi::CStr = c"invalid";

/// What [`reject_unsupported_blocks`] cannot see: a supported block whose
/// emission still failed returns [`PROCESS_UNSUPPORTED`] as well. Any such
/// return the dispatch can reach is a compile error too. The shared
/// `invalid` block (a bad resume id, or a `match` no arm covered) is not
/// lowering left undone.
pub(in crate::llvm) fn reject_unlowered_returns(
    module: &Module<'_>,
    design: &Design,
    bodies: &SharedBodies,
    sources: Option<&siox::diag::SourceMap>,
) -> Result<(), String> {
    use inkwell::values::{InstructionOpcode, Operand};
    for process in &design.process_ir.processes {
        let Some(dispatch) = bodies
            .body_name(process)
            .and_then(|name| module.get_function(&name))
            .and_then(|function| function.get_first_basic_block())
        else {
            continue;
        };
        // By name: a process of one entry has no dispatch that leads there.
        let mut seen: std::collections::HashSet<_> = (dispatch.get_parent().into_iter())
            .flat_map(|function| function.get_basic_blocks())
            .filter(|block| block.get_name() == INVALID_BLOCK)
            .collect();
        // Each LLVM block with the Process IR block whose code it emits:
        // `bbN` starts block N, and blocks emitted inside it inherit it.
        let mut stack = vec![(dispatch, None)];
        while let Some((block, owner)) = stack.pop() {
            if !seen.insert(block) {
                continue;
            }
            let owner = block
                .get_name()
                .to_str()
                .ok()
                .and_then(|name| name.strip_prefix("bb")?.parse::<u32>().ok())
                .or(owner);
            let Some(terminator) = block.get_terminator() else {
                continue;
            };
            let body = is_called(process);
            let returns_unsupported = !body
                && terminator.get_opcode() == InstructionOpcode::Return
                && matches!(terminator.get_operand(0), Some(Operand::Value(value))
                    if value.is_int_value()
                        && value.into_int_value().get_zero_extended_constant()
                            == Some(u64::from(PROCESS_UNSUPPORTED)));
            // A body has no status: it ends there in no way at all.
            let ends_nowhere = body && terminator.get_opcode() == InstructionOpcode::Unreachable;
            if returns_unsupported || ends_nowhere {
                let owner = owner.unwrap_or(process.entry.0);
                let span = process
                    .blocks
                    .get(owner as usize)
                    .and_then(|block| block.instructions.first())
                    .map_or(process.span, instruction_span);
                return Err(unlowered(process, owner, span, sources));
            }
            stack.extend(
                terminator
                    .get_operands()
                    .filter_map(|operand| match operand {
                        Some(Operand::Block(target)) => Some((target, owner)),
                        _ => None,
                    }),
            );
        }
    }
    Ok(())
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

/// Whether a delay is computed at run time. A literal one is an unsigned
/// femtosecond count up to the end of the timeline; a computed one is a
/// signed `time`, which the runtime rejects when negative.
pub(super) fn computed_time(design: &Design, delay: ProcessValueId) -> bool {
    !matches!(
        design
            .process_ir
            .values
            .get(delay.0 as usize)
            .map(|value| &value.kind),
        Some(ProcessValueKind::Number(_) | ProcessValueKind::Suffixed { .. })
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
    let computed = computed_time(design, delay);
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
    stop_on_failure(context, module, builder, design, cache)?;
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

/// The met condition of an `await … for`: `sx_runtime_await_met`, which
/// disarms the timer, with the timeout's sign checked when it was computed.
/// Gives whether the test failed there.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_await_met<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    delay: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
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
    stop_on_failure(context, module, builder, design, cache)?;
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let name = if computed {
        "sx_runtime_await_met_signed"
    } else {
        "sx_runtime_await_met"
    };
    let function = module.get_function(name).unwrap_or_else(|| {
        module.add_function(
            name,
            i32.fn_type(&[i32.into(), i64.into()], false),
            Some(Linkage::External),
        )
    });
    let failed = builder
        .build_call(
            function,
            &[
                i32.const_int(u64::from(process.0), false).into(),
                delay.into(),
            ],
            "await.failed",
        )
        .ok()?;
    let inkwell::values::ValueKind::Basic(failed) = failed.try_as_basic_value() else {
        return None;
    };
    builder
        .build_int_compare(
            inkwell::IntPredicate::NE,
            failed.into_int_value(),
            i32.const_zero(),
            "await.failed",
        )
        .ok()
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
