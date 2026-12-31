//! Expand remaining value calls inside the canonical Process CFG. Expression
//! values stay arena-owned; no AST substitution or backend call interpreter.

use super::*;
use std::collections::HashMap;

mod format_bounds;

pub(super) fn lower_value_calls(process: &mut ProcessCfg, context: &mut LoweringContext<'_>) {
    // Inlined bodies normalize their own new blocks while their recursion
    // guard is active; do not revisit them as separate call sites.
    let blocks = process.blocks.len();
    for block in 0..blocks {
        normalize_block(ProcessBlockId(block as u32), process, context);
    }
}

/// Loop iterable evaluation belongs in the preheader, not on its back-edge.
/// Expand calls before constructing the dedicated iteration header so the
/// runtime's once-per-entry iterable snapshot remains the only loop snapshot.
pub(super) fn lower_loop_iterable(
    value: ProcessValueId,
    block: ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> (ProcessBlockId, ProcessValueId) {
    if !has_call(value, context) {
        return (block, value);
    }
    let original = process.blocks[block.0 as usize].clone();
    let first_block = process.blocks.len();
    let first_local = process.locals.len();
    let first_value = context.process_ir.values.len();
    let first_inline = process.inline_calls.len();
    let mut tail = block;
    let caller = context.caller.take();
    let normalized = normalize_value(
        value,
        false,
        &mut tail,
        process,
        context,
        &mut HashMap::new(),
    );
    context.caller = caller;
    if let Some(value) = normalized {
        return (tail, value);
    }
    process.blocks.truncate(first_block);
    process.locals.truncate(first_local);
    process.inline_calls.truncate(first_inline);
    process.blocks[block.0 as usize] = original;
    truncate_process_values(context, first_value);
    (block, value)
}

fn has_call(value: ProcessValueId, context: &mut LoweringContext<'_>) -> bool {
    let first = context.first_value;
    while first + context.cfg_call_cache.len() < context.process_ir.values.len() {
        let id = ProcessValueId((first + context.cfg_call_cache.len()) as u32);
        let contains = is_call(id, context)
            || crate::ir::process::any_process_value_dependency(
                &context.process_ir.values[id.0 as usize].kind,
                |dependency| match (dependency.0 as usize).checked_sub(first) {
                    Some(own) => context.cfg_call_cache[own],
                    None => earlier_has_call(dependency, context),
                },
            );
        context.cfg_call_cache.push(contains);
    }
    match (value.0 as usize).checked_sub(first) {
        Some(own) => context.cfg_call_cache[own],
        None => earlier_has_call(value, context),
    }
}

/// [`has_call`] of a value that an earlier lowering made.
fn earlier_has_call(value: ProcessValueId, context: &LoweringContext<'_>) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        if is_call(value, context) {
            return true;
        }
        let kind = &context.process_ir.values[value.0 as usize].kind;
        crate::ir::process::for_each_process_value_dependency(kind, |operand| {
            pending.push(operand)
        });
    }
    false
}

fn is_call(value: ProcessValueId, context: &LoweringContext<'_>) -> bool {
    matches!(
        context.process_ir.values[value.0 as usize].kind,
        ProcessValueKind::Call { .. }
            | ProcessValueKind::HostCall { .. }
            | ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::Invalid
    )
    // A recursive call of a shared value function stays a call.
    && !context.self_calls.borrow().contains(&value)
}

/// Forget what was found of the values from `length` on, which are taken back.
pub(super) fn forget_calls(context: &mut LoweringContext<'_>, length: usize) {
    let own = length.saturating_sub(context.first_value);
    context.cfg_call_cache.truncate(own);
}

fn normalize_block(
    block: ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> bool {
    let needed = process.blocks[block.0 as usize]
        .instructions
        .iter()
        .any(|instruction| match instruction {
            ProcessInstruction::Declare { initializer, .. } => {
                initializer.is_some_and(|value| has_call(value, context))
            }
            ProcessInstruction::Assign { target, value, .. } => {
                has_call(*target, context) || has_call(*value, context)
            }
            ProcessInstruction::Schedule {
                target,
                value,
                delay,
                ..
            } => {
                has_call(*target, context) || has_call(*value, context) || has_call(*delay, context)
            }
            // A `Display` body writes values that are no arguments.
            ProcessInstruction::Runtime {
                arguments, format, ..
            } => {
                arguments.iter().any(|value| has_call(*value, context))
                    || format.iter().flatten().any(|part| {
                        matches!(part, ProcessFormatPart::Value { value, .. }
                            if has_call(*value, context))
                    })
            }
        })
        || match &process.blocks[block.0 as usize].terminator {
            ProcessTerminator::Return { value, .. } => {
                value.is_some_and(|value| has_call(value, context))
            }
            ProcessTerminator::Branch { condition, .. } => has_call(*condition, context),
            ProcessTerminator::Match { scrutinee, .. } => has_call(*scrutinee, context),
            ProcessTerminator::For { iterable, .. } => has_call(*iterable, context),
            ProcessTerminator::Suspend { arguments, .. } => {
                arguments.iter().any(|value| has_call(*value, context))
            }
            _ => false,
        };
    if !needed {
        return true;
    }
    let original = process.blocks[block.0 as usize].clone();
    let first_block = process.blocks.len();
    let first_local = process.locals.len();
    let first_value = context.process_ir.values.len();
    let first_inline = process.inline_calls.len();
    let previous_scope = context.inline_scope;
    let scope = process.block_inline_call(block).or(previous_scope);
    context.inline_scope = scope;
    process.blocks[block.0 as usize] = ProcessBlock::empty(block);
    // What is there was tracked as it was lowered.
    let caller = context.caller.take();
    let result = normalize_contents(&original, process, context);
    context.caller = caller;
    context.inline_scope = previous_scope;
    if result.is_none() {
        process.blocks.truncate(first_block);
        process.locals.truncate(first_local);
        process.inline_calls.truncate(first_inline);
        process.blocks[block.0 as usize] = original;
        truncate_process_values(context, first_value);
        return false;
    }
    if let Some(scope) = scope {
        if first_block < process.blocks.len() {
            process.inline_calls[scope as usize]
                .blocks
                .push(first_block as u32..process.blocks.len() as u32);
        }
    }
    true
}

fn normalize_contents(
    original: &ProcessBlock,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<()> {
    let mut block = original.id;
    for mut instruction in original.instructions.clone() {
        let mut memo = HashMap::new();
        let delayed_call = match &instruction {
            ProcessInstruction::Schedule { delay, .. } => has_call(*delay, context),
            _ => false,
        };
        match &mut instruction {
            ProcessInstruction::Declare {
                initializer, local, ..
            } => {
                if let Some(value) = initializer {
                    *value =
                        normalize_value(*value, false, &mut block, process, context, &mut memo)?;
                    // A local of an open type (`let dropped: T = self.items
                    // .remove(at)` in a generic body) is its call's result.
                    let declared = &process.locals[local.0 as usize];
                    if declared.ty.is_none() && declared.layout.is_none() {
                        let result = match &context.process_ir.values[value.0 as usize].kind {
                            ProcessValueKind::Local {
                                process: owner,
                                local: result,
                            } if *owner == process.id => {
                                let result = &process.locals[result.0 as usize];
                                Some((result.ty.clone(), result.layout.clone()))
                            }
                            _ => None,
                        };
                        if let Some((ty, layout)) = result {
                            // Reads lowered before the call was expanded
                            // (`return last;`) take the shape too.
                            let width = layout.as_ref().and_then(SourceLayout::packed_width);
                            for read in &mut context.process_ir.values {
                                if matches!(read.kind, ProcessValueKind::Local { process: owner, local: read_local }
                                    if owner == process.id && read_local == *local)
                                {
                                    read.ty = read.ty.take().or_else(|| ty.clone());
                                    read.bit_width = read.bit_width.or(width);
                                }
                            }
                            process.locals[local.0 as usize].ty = ty;
                            process.locals[local.0 as usize].layout = layout;
                        }
                    }
                }
            }
            ProcessInstruction::Assign { target, value, .. }
            | ProcessInstruction::Schedule { target, value, .. } => {
                *target = normalize_value(*target, true, &mut block, process, context, &mut memo)?;
                if has_call(*value, context) || delayed_call {
                    *target = capture_process_argument(*target, context, process, block);
                }
                *value = normalize_value(*value, false, &mut block, process, context, &mut memo)?;
                if let ProcessInstruction::Schedule { delay, value, .. } = &mut instruction {
                    if delayed_call {
                        *value = capture_process_operand(*value, context, process, block);
                    }
                    *delay =
                        normalize_value(*delay, false, &mut block, process, context, &mut memo)?;
                }
            }
            ProcessInstruction::Runtime {
                arguments, format, ..
            } => {
                let originals = arguments.clone();
                for index in 0..arguments.len() {
                    let old = arguments[index];
                    let mut value =
                        normalize_value(old, false, &mut block, process, context, &mut memo)?;
                    if arguments[index + 1..]
                        .iter()
                        .any(|value| has_call(*value, context))
                    {
                        value = capture_process_operand(value, context, process, block);
                    }
                    arguments[index] = value;
                }
                // A part is an argument, matched in order so a value read
                // twice keeps each read's snapshot, or a projection of one (a
                // struct field, an array element) when a composite prints as
                // its parts; those normalize through the same memo, so a call
                // they read is the one already inlined.
                let mut cursor = 0;
                for part in format.iter_mut().flatten() {
                    if let ProcessFormatPart::Value { value, .. } = part {
                        if let Some(offset) = originals[cursor..]
                            .iter()
                            .position(|argument| argument == value)
                        {
                            *value = arguments[cursor + offset];
                            cursor += offset + 1;
                        } else {
                            *value = normalize_value(
                                *value, false, &mut block, process, context, &mut memo,
                            )?;
                        }
                    }
                }
            }
        }
        process.blocks[block.0 as usize]
            .instructions
            .push(instruction);
    }
    let mut terminator = original.terminator.clone();
    let mut memo = HashMap::new();
    match &mut terminator {
        ProcessTerminator::Return {
            value: Some(value), ..
        }
        | ProcessTerminator::Branch {
            condition: value, ..
        }
        | ProcessTerminator::Match {
            scrutinee: value, ..
        }
        | ProcessTerminator::For {
            iterable: value, ..
        } => {
            *value = normalize_value(*value, false, &mut block, process, context, &mut memo)?;
        }
        ProcessTerminator::Suspend { arguments, .. } => {
            for value in arguments {
                *value = normalize_value(*value, false, &mut block, process, context, &mut memo)?;
            }
        }
        _ => {}
    }
    process.blocks[block.0 as usize].terminator = terminator;
    Some(())
}

/// Whether `value` reads a `let` that `memo` holds a copy of: the entries of
/// values that hold no call.
fn reads_captured(
    value: ProcessValueId,
    memo: &HashMap<ProcessValueId, ProcessValueId>,
    context: &mut LoweringContext<'_>,
) -> bool {
    let captured: Vec<ProcessValueId> = (memo.keys().copied())
        .filter(|value| !has_call(*value, context))
        .collect();
    // Operands come before what reads them.
    let Some(first) = captured.iter().map(|value| value.0).min() else {
        return false;
    };
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![value];
    while let Some(id) = pending.pop() {
        if captured.contains(&id) {
            return true;
        }
        if id.0 > first && seen.insert(id) {
            let kind = &context.process_ir.values[id.0 as usize].kind;
            pending.extend(crate::ir::process_value_dependencies(kind));
        }
    }
    false
}

fn normalize_value(
    value: ProcessValueId,
    place: bool,
    block: &mut ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    memo: &mut HashMap<ProcessValueId, ProcessValueId>,
) -> Option<ProcessValueId> {
    if let Some(value) = memo.get(&value) {
        return Some(*value);
    }
    if !has_call(value, context) && !reads_captured(value, memo, context) {
        return Some(value);
    }
    let node = context.process_ir.values[value.0 as usize].clone();
    let result = match &node.kind {
        ProcessValueKind::Call {
            callee,
            arguments,
            bang: false,
            type_arguments,
        } if type_arguments.is_empty() => {
            inline_call(value, *callee, arguments, block, process, context, memo)?
        }
        ProcessValueKind::Call { .. } | ProcessValueKind::Invalid => return None,
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            let condition = normalize_value(*condition, false, block, process, context, memo)?;
            if let Some(shared) = shared_leading_value(&[*then_value, *else_value], context) {
                normalize_value(shared, false, block, process, context, memo)?;
            }
            let result = result_local(&node, value, process, context);
            declare_result(result, process, *block, context);
            let then_block = process.push_block();
            let else_block = process.push_block();
            let join = process.push_block();
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Branch {
                condition,
                then_block,
                else_block,
            };
            for (mut tail, operand) in [(then_block, *then_value), (else_block, *else_value)] {
                let selected = normalize_value(
                    operand,
                    false,
                    &mut tail,
                    process,
                    context,
                    &mut memo.clone(),
                )?;
                assign_result(result, selected, process, tail, context);
                process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(join);
            }
            *block = join;
            result
        }
        ProcessValueKind::Match { scrutinee, arms } => {
            let scrutinee = normalize_value(*scrutinee, false, block, process, context, memo)?;
            let values = arms.iter().map(|arm| arm.value).collect::<Vec<_>>();
            if let Some(shared) = shared_leading_value(&values, context) {
                normalize_value(shared, false, block, process, context, memo)?;
            }
            let result = result_local(&node, value, process, context);
            declare_result(result, process, *block, context);
            let join = process.push_block();
            let mut branches = Vec::new();
            for arm in arms {
                let entry = process.push_block();
                let mut tail = entry;
                let selected = normalize_value(
                    arm.value,
                    false,
                    &mut tail,
                    process,
                    context,
                    &mut memo.clone(),
                )?;
                assign_result(result, selected, process, tail, context);
                process.blocks[tail.0 as usize].terminator = ProcessTerminator::Goto(join);
                branches.push(ProcessMatchArm {
                    pattern: arm.pattern.clone(),
                    block: entry,
                    span: arm.span,
                });
            }
            process.blocks[block.0 as usize].terminator = ProcessTerminator::Match {
                scrutinee,
                arms: branches,
                fallback: None,
                covered: false,
            };
            *block = join;
            result
        }
        _ => {
            let call = match &node.kind {
                ProcessValueKind::InlineCall {
                    source: Some(source),
                    ..
                } => Some((source.function, source.call)),
                _ => None,
            };
            let caller_block = *block;
            let first_instruction = process.blocks[block.0 as usize].instructions.len();
            let first_block = process.blocks.len();
            let dependencies = crate::ir::process_value_dependencies(&node.kind);
            // The operand a place is of: a call's arguments come before it.
            let (given, root) = match &node.kind {
                ProcessValueKind::InlineCall { given, written, .. } => {
                    (given.len(), given.len() + written.len())
                }
                _ => (0, 0),
            };
            let mut operands = Vec::with_capacity(dependencies.len());
            // The elements of runtime arrays that C writes through a pointer.
            let mut written = Vec::new();
            for (index, operand) in dependencies.iter().copied().enumerate() {
                let by_pointer = matches!(&node.kind, ProcessValueKind::ForeignCall {
                    pointer_arguments, ..
                } if pointer_arguments.get(index) == Some(&true));
                if by_pointer && runtime_element_place(operand, context).is_some() {
                    let target = normalize_value(operand, true, block, process, context, memo)?;
                    let (copy, stored) = element_for_c(target, process, context, *block)?;
                    written.push(stored);
                    operands.push(copy);
                    continue;
                }
                let preserve_place = place && index == root;
                let mut lowered =
                    normalize_value(operand, preserve_place, block, process, context, memo)?;
                // What is evaluated beside the result only is captured to fail
                // before the calls in it.
                let beside = index < root;
                if !preserve_place
                    && dependencies[index + 1..]
                        .iter()
                        .any(|value| has_call(*value, context))
                    && (!beside || argument_holds(lowered, context) & FAILS != 0)
                {
                    let later = &dependencies[index + 1..];
                    lowered = capture_before(lowered, later, context, process, *block);
                }
                operands.push(lowered);
                // Snapshots of mutable reads are evaluation boundaries, not
                // replacements for the underlying place. Shared parameter IDs
                // must remain aliases in a later call, and reads after that
                // call must observe its immediate writes.
                // A `let` is its own copy, which the rest reads.
                let copied = index >= given && beside && lowered != operand;
                if !beside && has_call(operand, context) || copied && !has_call(operand, context) {
                    memo.insert(operand, lowered);
                }
            }
            if let Some((function, call)) = call {
                // Extracted effects run in the caller CFG, not in the native
                // value frame. Preserve their evaluation order, but do not
                // label a caller instruction as the callee's return line.
                for (id, body) in process.blocks.iter_mut().enumerate() {
                    let start = if id == caller_block.0 as usize {
                        first_instruction
                    } else if id >= first_block {
                        0
                    } else {
                        continue;
                    };
                    for instruction in &mut body.instructions[start..] {
                        let span = match instruction {
                            ProcessInstruction::Declare { span, .. }
                            | ProcessInstruction::Assign { span, .. }
                            | ProcessInstruction::Schedule { span, .. }
                            | ProcessInstruction::Runtime { span, .. } => span,
                        };
                        if span.file == function.file
                            && span.start >= function.start
                            && span.end <= function.end
                        {
                            *span = call;
                        }
                    }
                }
            }
            let mut kind = node.kind;
            let mut operands = operands.into_iter();
            // The dependency visitor preserves written positions. Equal IDs
            // can read a mutable parameter both before and after a call; an
            // ID-keyed map would incorrectly collapse those distinct reads.
            crate::ir::remap_process_value_dependencies(&mut kind, |_| {
                operands.next().expect("matching canonical operand order")
            });
            crate::ir::process::remap_process_value_bindings(&mut kind, |child| {
                memo.get(&child)
                    .copied()
                    .or_else(|| (!has_call(child, context)).then_some(child))
            });
            // A deferred call can acquire its concrete width during CFG
            // expansion. Its enclosing value must not retain an unknown width.
            let projected = match &kind {
                ProcessValueKind::Field { base, field } => {
                    field_layout(*base, field, process, context.process_ir).cloned()
                }
                _ => None,
            };
            // An argument evaluated ahead is kept as the word an `integer` is,
            // and a call that returns it is as wide.
            let word = match &kind {
                ProcessValueKind::InlineCall { operand, .. }
                    if matches!(node.ty, Some(crate::types::Ty::Integer)) =>
                {
                    context.process_ir.values[operand.0 as usize].bit_width
                }
                _ => None,
            };
            let width = projected
                .as_ref()
                .and_then(SourceLayout::packed_width)
                .or(word)
                .or(node.bit_width)
                .or_else(|| source_value_width(&kind, node.ty.as_ref(), process, context));
            let layout =
                projected.or_else(|| context.process_ir.value_layouts[value.0 as usize].clone());
            let result = push_value(node.span, node.ty, width, kind, context);
            if layout.is_some() {
                context.process_ir.value_layouts[result.0 as usize] = layout;
            }
            // Host/foreign effects belong at this source evaluation boundary,
            // including inside a selected conditional arm. Capture them once
            // in a CFG instruction instead of leaving an eager LLVM select.
            if matches!(
                context.process_ir.values[result.0 as usize].kind,
                ProcessValueKind::HostCall { .. } | ProcessValueKind::ForeignCall { .. }
            ) && !(place && runtime_element_place(result, context).is_some())
            {
                let result = capture_process_operand(result, context, process, *block);
                for store in written {
                    let store = push_value(
                        node.span,
                        Some(crate::types::Ty::Integer),
                        Some(64),
                        store,
                        context,
                    );
                    frame_copy(store, process, context, *block);
                }
                result
            } else {
                result
            }
        }
    };
    memo.insert(value, result);
    Some(result)
}

/// The place `target`, in an element of a runtime array, as an argument C
/// writes through: its place in a copy of the element, and the store of that
/// copy into the array, to be made after the call.
fn element_for_c(
    target: ProcessValueId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) -> Option<(ProcessValueId, ProcessValueKind)> {
    let (element, _) = runtime_element_place(target, context)?;
    let ProcessValueKind::HostCall {
        operation,
        arguments,
    } = &context.process_ir.values[element.0 as usize].kind
    else {
        return None;
    };
    let (operation, handle, index) = (*operation, arguments[0], arguments[1]);
    // The element is the one selected before the call.
    let handle = frame_copy(handle, process, context, block);
    let index = frame_copy(index, process, context, block);
    let node = context.process_ir.values[element.0 as usize].clone();
    let layout = context.process_ir.value_layouts[element.0 as usize].clone();
    let kind = ProcessValueKind::HostCall {
        operation,
        arguments: vec![handle, index],
    };
    let selected = push_value(node.span, node.ty, node.bit_width, kind, context);
    context.process_ir.value_layouts[selected.0 as usize] = layout;
    let copy = frame_copy(selected, process, context, block);
    let store = ProcessValueKind::HostCall {
        operation: ProcessHostValueOp::ArrayStore,
        arguments: vec![handle, index, copy],
    };
    Some((rebase_place(target, element, copy, context), store))
}

/// A call-holding value that every arm evaluates before anything else of
/// its own, if they share one. Expanding it once ahead of the branch runs
/// nothing earlier than before, and the arms find it in the memo. Expanded
/// per arm instead, a chain of selections over the previous link (std's
/// `pow2`: `p1 = if c { p0 * 4.0 } else { p0 }`) doubled at every link.
fn shared_leading_value(
    arms: &[ProcessValueId],
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let (first, rest) = arms.split_first()?;
    let rest = rest
        .iter()
        .map(|arm| leading_values(*arm, context))
        .collect::<Vec<_>>();
    leading_values(*first, context)
        .into_iter()
        .find(|value| rest.iter().all(|chain| chain.contains(value)))
}

/// `value`, the call-holding operand it expands first, that operand's, and
/// so on: [`normalize_value`] expands operands in dependency order, so each
/// of these starts the expansion of the one before.
fn leading_values(
    mut value: ProcessValueId,
    context: &mut LoweringContext<'_>,
) -> Vec<ProcessValueId> {
    let mut chain = Vec::new();
    while has_call(value, context) {
        chain.push(value);
        let kind = &context.process_ir.values[value.0 as usize].kind;
        // These branch or call on their own; what they run first is theirs.
        if matches!(
            kind,
            ProcessValueKind::Call { .. }
                | ProcessValueKind::Select { .. }
                | ProcessValueKind::Match { .. }
                | ProcessValueKind::Invalid
        ) {
            break;
        }
        let dependencies = crate::ir::process_value_dependencies(kind);
        let Some(next) = dependencies
            .into_iter()
            .find(|dependency| has_call(*dependency, context))
        else {
            break;
        };
        value = next;
    }
    chain
}

/// Bit width of `layout` in process-local storage, including 64-bit runtime
/// handles (`String`, `Vec<T>`) and aggregates containing them (#848).
pub(super) fn layout_storage_width(layout: &SourceLayout) -> Option<u32> {
    if let Some(width) = layout.packed_width() {
        return Some(width);
    }
    match &layout.kind {
        LayoutKind::Array { range: None, .. } => Some(64),
        LayoutKind::Array {
            range: Some(range),
            element,
        } => u32::try_from(range.len()?)
            .ok()?
            .checked_mul(layout_storage_width(element)?),
        LayoutKind::Struct { fields, .. } => {
            if layout.is_overlay() {
                let tag = layout_storage_width(&fields.first()?.layout)?;
                let mut payload = 0u32;
                for field in fields.iter().skip(1) {
                    payload = payload.max(layout_storage_width(&field.layout)?);
                }
                tag.checked_add(payload)
            } else {
                let mut total = 0u32;
                for field in fields {
                    total = total.checked_add(layout_storage_width(&field.layout)?)?;
                }
                (total != 0).then_some(total)
            }
        }
        _ => None,
    }
}

fn result_local(
    node: &ProcessValue,
    source: ProcessValueId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let local = ProcessLocalId(process.locals.len() as u32);
    // A selection without a layout of its own has its arms' (an early
    // `return` inside a call that returns its receiver's format).
    let arms = match node.kind {
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => vec![then_value, else_value],
        ProcessValueKind::Match { ref arms, .. } => arms.iter().map(|arm| arm.value).collect(),
        _ => Vec::new(),
    };
    let layout = operand_source_layout(source, process, context)
        .or_else(|| {
            arms.iter().find_map(|arm| {
                process_value_source_layout(*arm, context.process_ir)
                    .filter(|layout| layout.packed_width().is_some())
                    .cloned()
            })
        })
        .or_else(|| {
            node.ty
                .as_ref()
                .and_then(|ty| process_layout_for_type(ty, node.span, context))
        })
        // An unsized family (`-> float` before its format is known) has no
        // width; the value's own word is what the local holds. Keep runtime
        // handle layouts (`String`, `Vec<T>`) and aggregates containing them
        // so formatters and array initializers retain their source layout (#848).
        .filter(|layout| layout_storage_width(layout).is_some() || node.bit_width.is_none())
        .or_else(|| {
            node.bit_width.map(|width| SourceLayout {
                span: node.span,
                kind: LayoutKind::Scalar {
                    width,
                    domain: crate::ir::ScalarDomain::Bits,
                    nominal: None,
                    owner: None,
                    value_range: None,
                },
            })
        });
    // A returned `String` or `Vec` is its runtime handle.
    let width = layout
        .as_ref()
        .and_then(SourceLayout::packed_width)
        .or(node.bit_width)
        .or_else(|| runtime_handle_width(layout.as_ref()));
    process.locals.push(ProcessLocal {
        id: local,
        name: format!("<return:{}>", local.0),
        source: None,
        span: node.span,
        scope: None,
        ty: node.ty.clone(),
        layout: layout.clone(),
        known: false,
        range: None,
    });
    let result = push_value(
        node.span,
        node.ty.clone(),
        width,
        ProcessValueKind::Local {
            process: process.id,
            local,
        },
        context,
    );
    context.process_ir.value_layouts[result.0 as usize] = layout;
    result
}

fn declare_result(
    value: ProcessValueId,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &LoweringContext<'_>,
) {
    let ProcessValueKind::Local { local, .. } = context.process_ir.values[value.0 as usize].kind
    else {
        unreachable!()
    };
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Declare {
            local,
            initializer: None,
            span: context.process_ir.values[value.0 as usize].span,
        });
}

fn assign_result(
    target: ProcessValueId,
    value: ProcessValueId,
    process: &mut ProcessCfg,
    block: ProcessBlockId,
    context: &LoweringContext<'_>,
) {
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Assign {
            semantics: ProcessAssignment::ImmediateLocal,
            driver_context: None,
            target,
            value,
            span: context.process_ir.values[target.0 as usize].span,
        });
}

/// One recursive function expanded once for all its activations. Its
/// locals are the current activation's; a recursive call saves them on the
/// process's runtime frame stack with the number of its call site, binds the
/// arguments and jumps to `entry`. A `return` jumps to the dispatch, which
/// pops the site number and continues there, where the caller's locals are
/// restored.
pub(super) struct FrameState {
    pub(super) function: crate::diag::Span,
    pub(super) entry: ProcessBlockId,
    pub(super) parameters: Vec<ProcessValueId>,
    pub(super) result: ProcessValueId,
    pub(super) first_local: usize,
    pub(super) sites: Vec<ProcessBlockId>,
    /// Which parameters the body writes: each call copies them back to its
    /// argument when that is a local, as a plain call writes through.
    pub(super) written: Vec<bool>,
    /// A method's receiver: every activation shares it, as the place it
    /// aliases, so only a recursive call on the same receiver takes the
    /// frame (`self.f(n - 1)`, #389).
    pub(super) receiver: Option<ProcessValueId>,
    /// Whose failures its own are.
    pub(super) caller: Option<Caller>,
}

/// Expand a call; a function found recursive is expanded again with a frame
/// stack. A failed attempt leaves nothing behind.
fn inline_call(
    call: ProcessValueId,
    callee: ProcessValueId,
    arguments: &[ProcessValueId],
    block: &mut ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    memo: &mut HashMap<ProcessValueId, ProcessValueId>,
) -> Option<ProcessValueId> {
    let start_block = *block;
    let original = process.blocks[block.0 as usize].clone();
    let (blocks, locals, inline_calls) = (
        process.blocks.len(),
        process.locals.len(),
        process.inline_calls.len(),
    );
    let values = context.process_ir.values.len();
    let recursions = context.recursive_calls.borrow().len();
    let saved_memo = memo.clone();
    if let Some(result) = inline_call_once(call, callee, arguments, block, process, context, memo) {
        return Some(result);
    }
    let recursive = context.recursive_calls.borrow()[recursions..]
        .iter()
        .map(|(_, _, function, _)| *function)
        .collect::<Vec<_>>();
    let &function = recursive.first()?;
    if context.frame_functions.contains(&function) {
        return None;
    }
    // Roll back and expand once more, now with a frame stack for it.
    let rollback = |process: &mut ProcessCfg, context: &mut LoweringContext<'_>| {
        process.blocks.truncate(blocks);
        process.locals.truncate(locals);
        process.inline_calls.truncate(inline_calls);
        process.blocks[start_block.0 as usize] = original.clone();
        truncate_process_values(context, values);
    };
    rollback(process, context);
    *block = start_block;
    *memo = saved_memo.clone();
    context.frame_functions.insert(function);
    let mut run = inline_call_once(call, callee, arguments, block, process, context, memo);
    context.frame_functions.remove(&function);
    if run.is_none() && context.keep_calls && context.body_functions.insert(function) {
        rollback(process, context);
        *block = start_block;
        *memo = saved_memo.clone();
        run = inline_call_once(call, callee, arguments, block, process, context, memo);
        context.body_functions.remove(&function);
    }
    match run {
        Some(result) => {
            // The plain attempt's recursion is solved; drop its reports.
            context.recursive_calls.borrow_mut().truncate(recursions);
            Some(result)
        }
        None => {
            rollback(process, context);
            *block = start_block;
            *memo = saved_memo;
            None
        }
    }
}

/// Run the statement `callee(arguments)`, a call of `procedure`, by its body:
/// where the process goes on after it. `None`, with nothing done, when it is to
/// be expanded.
pub(super) fn run_procedure_body(
    procedure: &ast::FnDecl,
    callee: &ast::Expr,
    arguments: &[ast::Expr],
    span: crate::diag::Span,
    block: ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessBlockId> {
    if context.keep_calls || !context.called_bodies.borrow().enabled {
        return None;
    }
    let original = process.blocks[block.0 as usize].clone();
    let (blocks, locals, inline_calls) = (
        process.blocks.len(),
        process.locals.len(),
        process.inline_calls.len(),
    );
    let values = context.process_ir.values.len();
    let call = ast::Expr::Call {
        callee: Box::new(callee.clone()),
        type_args: Vec::new(),
        qualifier: None,
        args: arguments.to_vec(),
        bang: false,
        span,
    };
    let value = value_ref(&call, process, context);
    let node = &mut context.process_ir.values[value.0 as usize];
    node.ty = Some(crate::types::Ty::Integer);
    node.bit_width = Some(64);
    let mut after = block;
    if let ProcessValueKind::Call {
        callee, arguments, ..
    } = node.kind.clone()
    {
        context.only_body = Some(procedure.span);
        let run = inline_call_once(
            value,
            callee,
            &arguments,
            &mut after,
            process,
            context,
            &mut HashMap::new(),
        );
        context.only_body = None;
        if run.is_some() {
            return Some(after);
        }
    }
    process.blocks.truncate(blocks);
    process.locals.truncate(locals);
    process.inline_calls.truncate(inline_calls);
    process.blocks[block.0 as usize] = original;
    truncate_process_values(context, values);
    None
}

/// Expand `call`, or run the body of what it calls. Neither says whose
/// failures those of the source that calls it are: `call` does.
pub(super) fn inline_call_once(
    call: ProcessValueId,
    callee: ProcessValueId,
    arguments: &[ProcessValueId],
    block: &mut ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    memo: &mut HashMap<ProcessValueId, ProcessValueId>,
) -> Option<ProcessValueId> {
    let caller = context.caller.take();
    let result = inline_selected_call(call, callee, arguments, block, process, context, memo);
    context.caller = caller;
    result
}

fn inline_selected_call(
    call: ProcessValueId,
    callee: ProcessValueId,
    arguments: &[ProcessValueId],
    block: &mut ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    memo: &mut HashMap<ProcessValueId, ProcessValueId>,
) -> Option<ProcessValueId> {
    let operator = context
        .selected_operator_calls
        .binary_search_by_key(&call.0, |(value, _)| value.0)
        .ok()
        .map(|index| context.selected_operator_calls[index].1);
    let selected_static = context
        .typed
        .specialized_calls()
        .get(&context.process_ir.values[callee.0 as usize].span)
        .and_then(|id| context.functions.impl_method(*id));
    let (function, receiver) = match (
        context.process_ir.values[callee.0 as usize].kind.clone(),
        operator,
    ) {
        (ProcessValueKind::Field { base, .. }, Some(instance)) => (instance.function, Some(base)),
        (ProcessValueKind::Definition(definition), None) => {
            // The specialized impl the checker selected first: the path alone
            // names the last one declared (#949).
            match selected_static
                .or_else(|| context.functions.get_definition(definition))
                .or_else(|| context.functions.impl_method(definition))
            {
                Some(function) => (function, None),
                // `Target(value)`: the `From` body converting the argument's type.
                None => {
                    let [argument] = arguments else { return None };
                    let target = context.process_ir.values[call.0 as usize].ty.as_ref()?;
                    let source = process_value_type(*argument, context)?;
                    (context.functions.get_conversion(target, &source)?, None)
                }
            }
        }
        (ProcessValueKind::Field { base, field }, None) => {
            let selected = context
                .typed
                .specialized_calls()
                .get(&context.process_ir.values[callee.0 as usize].span)
                .copied();
            // A receiver that is itself a call left for the CFG
            // (`self.buf.pop().unwrap()`) is typed once it is expanded.
            let pending = matches!(
                context.process_ir.values[base.0 as usize].kind,
                ProcessValueKind::Call { .. }
            ) && process_value_type(base, context).is_none();
            let base = if pending {
                let value = normalize_value(base, false, block, process, context, memo)?;
                match context.functions.shrinks_arrays_named(&field) {
                    true => elements::own_result(base, value, process, *block, context),
                    false => value,
                }
            } else {
                base
            };
            let owner = process_method_owner(base, process, context);
            (
                match selected {
                    Some(id) => context.functions.impl_method(id),
                    None => context.functions.get_associated_of(owner, &field),
                }?,
                Some(base),
            )
        }
        (
            ProcessValueKind::Associated {
                owner,
                trait_,
                name,
                ..
            },
            None,
        ) => (
            match (owner, trait_) {
                // The specialized impl the checker selected.
                _ if selected_static.is_some() => selected_static,
                (Some(owner), Some(trait_)) => {
                    context.functions.get_trait_associated(owner, trait_, &name)
                }
                (owner, _) => (arguments.first())
                    .and_then(|argument| process_value_type(*argument, context))
                    .zip(owner)
                    .and_then(|(ty, owner)| {
                        context.functions.get_static_overload(owner, &name, &ty)
                    })
                    .or_else(|| context.functions.get_associated_of(owner, &name)),
            }?,
            None,
        ),
        _ => return None,
    };
    let format = match context.process_ir.values[callee.0 as usize].kind {
        ProcessValueKind::Definition(definition)
            if context.functions.get_definition(definition).is_none() =>
        {
            returns_self_format(function, call, context).then_some(call)
        }
        _ => None,
    };
    // `unsigned<8>::f(x)`: `Self` in the body is that type.
    let self_format = match &context.process_ir.values[callee.0 as usize].kind {
        ProcessValueKind::Associated {
            self_type: Some(ty),
            ..
        } => {
            let ty = ty.clone();
            let layout = process_layout_for_type(&ty, function.span, context)?;
            let zero = ProcessValueKind::Number(ProcessNumber::Integer(vec![0]));
            let width = layout.packed_width();
            let value = push_value(function.span, Some(ty), width, zero, context);
            context.process_ir.value_layouts[value.0 as usize] = Some(layout);
            Some(value)
        }
        _ => None,
    };
    let format = format
        .or_else(|| self_format.filter(|value| returns_self_format(function, *value, context)));
    let self_format = self_format.or(format);
    let body = function.body.as_ref()?;
    let written = context.process_ir.values[call.0 as usize].span;
    let own_caller = context.process_ir.tracked.caller(written);
    let caller = match context.building_body {
        true => function.track_caller.then_some(Caller::Given),
        false => context.caller_for(function, called_at(call, callee, context)),
    };
    // A procedure (no result) comes here when it recurses, for the frame a
    // statement-level expansion has no means to keep (#392); its result is
    // an unread integer.
    let procedure = function.ret.is_none();
    let store = receiver.and_then(|receiver| process_value_type(receiver, context));
    let key = operator
        .map_or_else(|| InlineFunctionKey::plain(function), FunctionInstance::key)
        .of_store(store.as_ref());
    let parameters = function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .collect::<Vec<_>>();
    let complete = parameters.len() == arguments.len()
        && function.params.iter().any(|parameter| parameter.is_self) == receiver.is_some();
    let mut arguments = std::borrow::Cow::Borrowed(arguments);
    let mut receiver = receiver;
    let shrinks = context.functions.shrinks_arrays_named(&function.name.text);
    let expand = std::mem::take(&mut context.building_body);
    let only_body = context.only_body.take();
    if only_body.is_some_and(|procedure| procedure != function.span) {
        return None;
    }
    if complete
        && !expand
        && !context.frame_functions.contains(&function.span)
        // A called body is one for every `Self`.
        && self_format.is_none()
        && bodies::calls_bodies(key, process, context)
    {
        // Evaluated here either way, each before a call in a later one.
        let count = receiver.iter().len();
        let mut operands: Vec<_> = receiver.into_iter().chain(arguments.to_vec()).collect();
        for index in 0..operands.len() {
            let from = operands[index];
            let mut value = normalize_value(from, true, block, process, context, memo)?;
            if shrinks {
                value = elements::own_result(from, value, process, *block, context);
            }
            let parameter = index.checked_sub(count).and_then(|at| parameters.get(at));
            if let Some(parameter) = parameter {
                value = empty_array(function, parameter, value, receiver, process, context);
            }
            let later = (index + 1..operands.len()).any(|next| has_call(operands[next], context));
            operands[index] = match later {
                true => capture_call_argument(value, context, process, *block),
                false => value,
            };
        }
        let called = bodies::BodyCall {
            function,
            key,
            operator,
            call,
            callee,
            receiver,
            caller,
        };
        // What a call passes out of range is reported at that call.
        context.caller = own_caller;
        let mut passed = operands.clone();
        for (argument, parameter) in passed[count..].iter_mut().zip(&parameters) {
            *argument = fixed_text(*argument, parameter.ty.as_ref(), context);
            *argument = text_for_string_parameter(
                function, parameter, *argument, receiver, process, context,
            );
            if !function_writes_parameter(function, Some(parameter)) {
                *argument = ranges::declared(*argument, parameter.ty.as_ref(), process, context);
            }
        }
        context.caller = None;
        let at = (function, written);
        ranges::labelled(at, receiver, &mut passed[count..], process, context);
        if let Some(result) = bodies::call_body(&called, &passed, process, *block, context) {
            return Some(result);
        }
        arguments = operands.split_off(count).into();
        receiver = operands.pop();
    }
    if only_body.is_some() {
        return None;
    }
    let arguments = arguments.as_ref();
    if context.active_function(key) {
        if let Some(frame) = context
            .frames
            .iter()
            .rposition(|frame| frame.function == function.span && frame.receiver == receiver)
            // The activations of a frame have one caller. A debug build has a
            // body to run instead.
            // ponytail: elsewhere, a tracked function that writes a parameter
            // and recurses through an untracked one reports the first call;
            // keep the caller in the frame if that ever matters.
            .filter(|frame| !context.keep_calls || context.frames[*frame].caller == caller)
        {
            if let Some(result) =
                recursive_frame_call(frame, call, arguments, block, process, context, memo)
            {
                let span = call_span(call, context);
                (context.notes.borrow_mut().frame_calls).insert(span, function.name.text.clone());
                return Some(result);
            }
        }
        context.recursive_calls.borrow_mut().push((
            function.name.text.clone(),
            context.process_ir.values[call.0 as usize].span,
            function.span,
            false,
        ));
        return None;
    }
    if !complete {
        return None;
    }
    let receiver = match receiver {
        Some(receiver) => {
            let from = receiver;
            let mut receiver = normalize_value(from, true, block, process, context, memo)?;
            if shrinks {
                receiver = elements::own_result(from, receiver, process, *block, context);
            }
            let ty = process_value_type(receiver, context);
            let receiver = string_receiver(ty, receiver, process, context);
            Some(capture_call_argument(receiver, context, process, *block))
        }
        None => None,
    };
    // With a frame stack each activation has its own parameters: copies,
    // not aliases of the caller's places.
    let framed = context.frame_functions.contains(&function.span);
    let frame_first_local = process.locals.len();
    let mut frame_parameters = Vec::new();
    let mut frame_arguments = Vec::new();
    let mut bindings = HashMap::new();
    let mut lowered_arguments = std::borrow::Cow::Borrowed(arguments);
    let held = arguments_to_hold(function, &parameters, arguments, receiver, context);
    let layouts =
        ranges::parameter_layouts((function, written), receiver, arguments, process, context);
    for (position, (parameter, original)) in parameters.iter().zip(arguments).enumerate() {
        let definition = context.resolved.declared(parameter.name.as_ref()?.span)?;
        let mut argument = normalize_value(*original, true, block, process, context, memo)?;
        if shrinks {
            argument = elements::own_result(*original, argument, process, *block, context);
        }
        // `key: K` of a `BTreeMap<String, integer>`: the receiver binds `K`
        // to `String`, so fixed text (`m.insert("b", 2)`) is stored as one.
        let converted =
            text_for_string_parameter(function, parameter, argument, receiver, process, context);
        // A converted text is a fresh string the parameter owns: a local, as
        // a written parameter's argument is, not a value read again.
        let owned = converted != argument;
        let argument = converted;
        if argument != *original {
            lowered_arguments.to_mut()[position] = argument;
        }
        let written = function_writes_parameter(function, Some(parameter)) || owned;
        // A body's parameter was checked by its caller.
        let argument = if written || expand {
            argument
        } else {
            context.caller = own_caller;
            let argument = ranges::declared(argument, parameter.ty.as_ref(), process, context);
            context.caller = None;
            argument
        };
        let layout = layouts.get(position).and_then(Option::as_ref);
        let argument = ranges::relabelled(argument, layout, process, context);
        let argument = if framed {
            frame_arguments.push(argument);
            let copy = frame_copy(argument, process, context, *block);
            frame_parameters.push(copy);
            copy
        } else if held[position] && !written {
            capture_into_local(argument, context, process, *block)
        } else {
            capture_parameter_argument(argument, written, context, process, *block)
        };
        bindings.insert(definition, argument);
    }
    // A nested call's original arena node may lack the concrete application
    // and layout discovered by normalization. Use its result for the frame.
    let arguments = lowered_arguments.as_ref();
    let span = call_span(call, context);
    for (definition, value) in length_generics(
        function,
        &parameters,
        arguments,
        span,
        None,
        process,
        context,
    ) {
        bindings.entry(definition).or_insert(value);
    }
    let mut node = context.process_ir.values[call.0 as usize].clone();
    node.span = span;
    let generic_argument = generic_return_argument(function, arguments);
    if procedure {
        node.ty = Some(crate::types::Ty::Integer);
    }
    // A struct result (`-> Option<T>`) is its own type, whatever the caller
    // expects of a method it calls next (`return self.buf.pop().unwrap();`).
    let declared_struct = declared_generic_struct(function, context);
    // `-> Matrix<T, C, R>` with the receiver's and arguments' generics put in.
    let generics = call_generic_arguments(
        function,
        receiver,
        arguments,
        process,
        context,
        span,
        node.ty.as_ref(),
    );
    bind_generic_values(&generics, span, &mut bindings, context);
    context.generic_arguments.push(generics);
    let bound_return = context
        .generic_arguments
        .last()
        .filter(|arguments| !arguments.is_empty())
        .and_then(|_| process_declared_type(function.ret.as_ref()?, context))
        .filter(|ty| is_concrete_type(ty, context));
    let generics = context.generic_arguments.pop().unwrap_or_default();
    node.ty = node
        .ty
        .filter(|ty| is_concrete_type(ty, context))
        .filter(|ty| match declared_struct {
            Some(definition) => matches!(ty, crate::types::Ty::Named(own, _) if *own == definition),
            None => true,
        })
        .filter(|ty| !completes(bound_return.as_ref(), ty))
        .filter(|ty| {
            !matches!((ty, &bound_return),
            (crate::types::Ty::Named(a, None), Some(crate::types::Ty::Named(b, Some(_)))) if a == b)
        })
        .or(bound_return)
        .or_else(|| applied_return_type(function, receiver, arguments, process, context))
        .or_else(|| generic_argument.and_then(|value| process_value_type(value, context)))
        .or_else(|| {
            function
                .ret
                .as_ref()
                .and_then(|ty| process_declared_type(ty, context))
        })
        // `-> T` of a store's method (`self.keys.remove(at)` in a generic
        // body): the store's element.
        .or_else(|| store_element_type(receiver?, process, context));
    node.ty = with_applied_arguments(node.ty, function, receiver, arguments, process, context);
    // `-> Result<unsigned, E>` of `Self::f(x)`: `Self`'s width.
    if let Some(applied) = self_format.and_then(|format| process_value_type(format, context)) {
        node.ty = node.ty.map(|ty| crate::types::sized_as(ty, &applied));
    }
    let result = result_local(&node, call, process, context);
    // `Ty` retains element count, not the source labels/direction. A return
    // frame must keep the function's declared shape, including nested ranges.
    context.generic_arguments.push(generics);
    let declared_layout = node
        .ty
        .as_ref()
        .and_then(|ty| {
            let mut layout = process_layout_for_type(ty, node.span, context)?;
            apply_process_declared_ranges(
                &mut layout,
                function.ret.as_ref()?,
                context,
                &mut Default::default(),
            )?;
            Some(layout)
        })
        // `-> P<integer>`: a generic struct's checked type lost its arguments
        // (`P`), so it is laid out from the written return type.
        .or_else(|| generic_struct_layout(function.ret.as_ref()?, node.span, context))
        // `-> Option<T>` of a method on a generic receiver (`v.pop()`).
        .or_else(|| {
            applied_return_layout(function, receiver, arguments, node.span, process, context)
        });
    let generics = context.generic_arguments.pop().unwrap_or_default();
    let inherited_layout = receiver
        .filter(|receiver| returns_receiver_type(function, *receiver, context))
        .or(generic_argument)
        .or_else(|| same_type_argument(function, arguments, context))
        .and_then(|receiver| process_value_source_layout(receiver, context.process_ir).cloned());
    let format_layout =
        format.and_then(|format| process_value_source_layout(format, context.process_ir).cloned());
    if let Some(layout) = format_layout.or(inherited_layout).or(declared_layout) {
        let ProcessValueKind::Local { local, .. } =
            context.process_ir.values[result.0 as usize].kind
        else {
            unreachable!()
        };
        process.locals[local.0 as usize].layout = Some(layout.clone());
        context.process_ir.values[result.0 as usize].bit_width = layout
            .packed_width()
            .or_else(|| runtime_handle_width(Some(&layout)));
        context.process_ir.value_layouts[result.0 as usize] = Some(layout);
    }
    if expand {
        bodies::returns(result, process, context);
    }
    declare_result(result, process, *block, context);
    let resume = process.push_block();
    let dispatch = framed.then(|| process.push_block());
    let previous_scope = context.inline_scope;
    let scope = begin_inline_call(
        function, node.span, receiver, &bindings, caller, process, context,
    );
    process.inline_calls[scope as usize].result = Some(result);
    let first_local = process.locals.len();
    let entry = process.push_block();
    if framed {
        // The first activation's return continues here, at site 0.
        let site = frame_number(0, node.span, context);
        frame_push(site, process, context, *block);
    }
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(entry);
    context.enter_function(key);
    context.value_bindings.push(bindings);
    context.generic_arguments.push(generics);
    context.inline_self_values.push(receiver);
    context.inline_return_types.push(node.ty);
    context
        .inline_return_blocks
        .push((dispatch.unwrap_or(resume), Some(result)));
    if framed {
        context.frames.push(FrameState {
            function: function.span,
            entry,
            parameters: frame_parameters,
            result,
            first_local: frame_first_local,
            sites: vec![resume],
            written: Vec::new(),
            receiver,
            caller,
        });
    }
    let first_body_block = entry.0 as usize;
    let first_body_value = context.process_ir.values.len();
    // A method's `Self` is its receiver's type.
    let self_format = self_format.or(receiver);
    context.self_formats.extend(self_format);
    context.caller = caller;
    let tail = lower_statements(&body.stmts, context, process, entry);
    context.caller = None;
    if self_format.is_some() {
        context.self_formats.pop();
    }
    // Before normalization adds the recursive sites' own argument bindings.
    let mut writes_parameter = false;
    if framed {
        let parameters = context.frames.last()?.parameters.clone();
        // A parameter handed to a call (`add_into(acc, 10)`) may be written
        // by it, which shows only once that call inlines: copied back as if
        // written, which an unwritten one survives unchanged (#389).
        let local_of =
            |value: ProcessValueId| match context.process_ir.values[value.0 as usize].kind {
                ProcessValueKind::Local { local, .. } => Some(local),
                _ => None,
            };
        let passed = |parameter: ProcessValueId| {
            let Some(local) = local_of(parameter) else {
                return false;
            };
            // The function's own recursive calls pass parameters down
            // without being a helper that writes them.
            let recursive =
                |callee: ProcessValueId| match &context.process_ir.values[callee.0 as usize].kind {
                    ProcessValueKind::Definition(definition) => context
                        .functions
                        .get_definition(*definition)
                        .is_some_and(|callee| callee.span == function.span),
                    ProcessValueKind::Field { field, .. } => *field == function.name.text,
                    _ => false,
                };
            context.process_ir.values[first_body_value..]
                .iter()
                .any(|value| match &value.kind {
                    ProcessValueKind::Call {
                        callee, arguments, ..
                    } => {
                        !recursive(*callee)
                            && arguments
                                .iter()
                                .any(|argument| local_of(*argument) == Some(local))
                    }
                    _ => false,
                })
        };
        let written = parameters
            .iter()
            .map(|parameter| {
                writes_local(&[*parameter], first_body_block, process, context)
                    || passed(*parameter)
            })
            .collect::<Vec<_>>();
        // The first call writes back too, which only a local can take here;
        // an expression argument has no place, as in a plain call.
        writes_parameter = written
            .iter()
            .zip(&frame_arguments)
            .any(|(written, argument)| {
                *written
                    && local_place(*argument, context).is_none()
                    && process_place_assignment(*argument, context.process_ir).is_some()
            });
        context.frames.last_mut()?.written = written;
    }
    finish_inline_call(scope, entry, first_local, process);
    // A procedure may end without `return`: it returns there.
    let tail = match tail {
        Some(tail) if procedure => {
            process.blocks[tail.0 as usize].terminator =
                ProcessTerminator::Goto(dispatch.unwrap_or(resume));
            None
        }
        tail => tail,
    };
    let body_end = process.blocks.len();
    let mut supported = tail.is_none();
    for index in first_body_block..body_end {
        let ok = normalize_block(ProcessBlockId(index as u32), process, context);
        supported &= ok;
        supported &= !process.blocks[index]
            .instructions
            .iter()
            .any(|instruction| {
                matches!(
                    instruction,
                    ProcessInstruction::Runtime {
                        operation: ProcessRuntimeOp::Call(_),
                        ..
                    }
                )
            });
    }
    if let Some(dispatch) = dispatch {
        let frame = context.frames.pop()?;
        // Writing a parameter would need it to reach the caller's place, which
        // a copy cannot: such a function keeps no frame.
        supported &= !writes_parameter;
        frame_dispatch(dispatch, &frame.sites, node.span, process, context);
        // The first call's written parameters reach its arguments on return.
        for ((parameter, argument), written) in frame
            .parameters
            .iter()
            .zip(&frame_arguments)
            .zip(&frame.written)
        {
            if *written {
                if let Some(target) = local_place(*argument, context) {
                    assign_result(target, *parameter, process, resume, context);
                }
            }
        }
    }
    context.inline_return_blocks.pop();
    context.inline_return_types.pop();
    context.inline_self_values.pop();
    context.generic_arguments.pop();
    context.value_bindings.pop();
    context.leave_function(key);
    context.inline_scope = previous_scope;
    if !supported {
        return None;
    }
    *block = resume;
    Some(result)
}

/// The extent of `call` in the source.
fn call_span(call: ProcessValueId, context: &LoweringContext<'_>) -> crate::diag::Span {
    let span = context.process_ir.values[call.0 as usize].span;
    context.process_ir.tracked.written(span)
}

/// Where `call` of `callee` is reported: a method's at its name, which ends
/// what is called. An operator's callee has the extent of the call.
fn called_at(
    call: ProcessValueId,
    callee: ProcessValueId,
    context: &LoweringContext<'_>,
) -> crate::diag::Span {
    let mut span = context.process_ir.values[call.0 as usize].span;
    let callee = &context.process_ir.values[callee.0 as usize];
    match &callee.kind {
        ProcessValueKind::Field { field, .. } if callee.span.end < span.end => {
            span.start = callee.span.end.saturating_sub(field.len() as u32);
            span.end = callee.span.end;
        }
        _ => {}
    }
    span
}

/// A recursive call inside its own frame expansion: save the activation,
/// record where to continue, bind the arguments and start the body again.
fn recursive_frame_call(
    frame: usize,
    call: ProcessValueId,
    arguments: &[ProcessValueId],
    block: &mut ProcessBlockId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    memo: &mut HashMap<ProcessValueId, ProcessValueId>,
) -> Option<ProcessValueId> {
    let span = call_span(call, context);
    let parameters = context.frames[frame].parameters.clone();
    if parameters.len() != arguments.len() {
        return None;
    }
    let result = context.frames[frame].result;
    let local_of = |value: ProcessValueId, context: &LoweringContext<'_>| match context
        .process_ir
        .values[value.0 as usize]
        .kind
    {
        ProcessValueKind::Local { local, .. } => Some(local),
        _ => None,
    };
    let result_local = local_of(result, context)?;
    // The activation: every local of the frame so far but its return slot.
    let saved = (context.frames[frame].first_local..process.locals.len())
        .map(|index| ProcessLocalId(index as u32))
        .filter(|local| *local != result_local)
        .collect::<Vec<_>>();
    if !saved
        .iter()
        .all(|local| frame_saveable(&process.locals[local.0 as usize]))
    {
        return None;
    }
    // Arguments read the caller's activation, so they are taken first.
    let mut values = Vec::with_capacity(arguments.len());
    let mut places = Vec::with_capacity(arguments.len());
    for (argument, parameter) in arguments.iter().zip(&parameters) {
        let value = normalize_value(*argument, true, block, process, context, memo)?;
        // Polymorphic recursion (`blowup((x, x))` inside `blowup<T>`) calls
        // the frame with an argument of another shape: bound to the frame's
        // parameter it lowered to a block nothing could run (#175). Refuse,
        // so the call is reported as a recursion.
        let shape = |id: ProcessValueId| {
            let value = &context.process_ir.values[id.0 as usize];
            (value.bit_width, value.ty.clone())
        };
        if shape(value) != shape(*parameter) {
            return None;
        }
        places.push(local_place(value, context));
        values.push(capture_process_operand(value, context, process, *block));
    }
    for local in &saved {
        let value = local_value(*local, process, context);
        frame_push(value, process, context, *block);
    }
    let site = context.frames[frame].sites.len() as u64;
    let site = frame_number(site, span, context);
    frame_push(site, process, context, *block);
    for (parameter, value) in parameters.iter().zip(values) {
        assign_result(*parameter, value, process, *block, context);
    }
    let entry = context.frames[frame].entry;
    process.blocks[block.0 as usize].terminator = ProcessTerminator::Goto(entry);
    let continuation = process.push_block();
    context.frames[frame].sites.push(continuation);
    // The callee's written parameters, taken before the caller's activation
    // comes back, then written to the caller's argument locals.
    let written = context.frames[frame].written.clone();
    let mut write_back = Vec::new();
    for ((parameter, place), written) in parameters.iter().zip(&places).zip(&written) {
        if let (true, Some(place)) = (*written, place) {
            let taken = frame_copy(*parameter, process, context, continuation);
            write_back.push((*place, taken));
        }
    }
    for local in saved.iter().rev() {
        let target = local_value(*local, process, context);
        let node = context.process_ir.values[target.0 as usize].clone();
        // Value and X/Z plane go straight back into the local's state.
        let restored = push_value(
            span,
            node.ty.clone(),
            node.bit_width,
            ProcessValueKind::HostCall {
                operation: ProcessHostValueOp::FrameRestore,
                arguments: vec![target],
            },
            context,
        );
        frame_copy(restored, process, context, continuation);
    }
    for (place, taken) in write_back {
        assign_result(place, taken, process, continuation, context);
    }
    *block = continuation;
    Some(result)
}

/// `value` when it is a plain local: a place a written parameter can be
/// copied back to.
fn local_place(value: ProcessValueId, context: &LoweringContext<'_>) -> Option<ProcessValueId> {
    matches!(
        context.process_ir.values[value.0 as usize].kind,
        ProcessValueKind::Local { .. }
    )
    .then_some(value)
}

/// Whether a local can be saved: it has a packed width (its X/Z plane, if
/// any, is saved alongside), or is a kernel local known by its type.
fn frame_saveable(local: &ProcessLocal) -> bool {
    match local.layout.as_ref() {
        Some(layout) => layout.packed_width().is_some_and(|width| width > 0),
        // A loop cursor or other kernel local declared by its type alone.
        None => frame_kernel_width(local).is_some(),
    }
}

/// The width of a local known only by its kernel type.
fn frame_kernel_width(local: &ProcessLocal) -> Option<u32> {
    match local.ty.as_ref()? {
        crate::types::Ty::Integer | crate::types::Ty::Real => Some(64),
        crate::types::Ty::Char => Some(32),
        _ => None,
    }
}

/// A read of `local` as a value.
pub(super) fn local_value(
    local: ProcessLocalId,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let declared = &process.locals[local.0 as usize];
    let layout = declared.layout.clone();
    // A `String` or `Vec` local is its runtime handle.
    let width = layout
        .as_ref()
        .and_then(SourceLayout::packed_width)
        .or_else(|| frame_kernel_width(declared))
        .or_else(|| runtime_handle_width(layout.as_ref()));
    let value = push_value(
        declared.span,
        declared.ty.clone(),
        width,
        ProcessValueKind::Local {
            process: process.id,
            local,
        },
        context,
    );
    context.process_ir.value_layouts[value.0 as usize] = layout;
    value
}

/// A fresh local initialized with `value`: a parameter's own copy, or an
/// effect's place to be evaluated.
pub(super) fn frame_copy(
    value: ProcessValueId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) -> ProcessValueId {
    let node = context.process_ir.values[value.0 as usize].clone();
    let copy = result_local(&node, value, process, context);
    let ProcessValueKind::Local { local, .. } = context.process_ir.values[copy.0 as usize].kind
    else {
        unreachable!()
    };
    process.blocks[block.0 as usize]
        .instructions
        .push(ProcessInstruction::Declare {
            local,
            initializer: Some(value),
            span: node.span,
        });
    copy
}

fn frame_number(
    number: u64,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::Number(ProcessNumber::Integer(vec![number])),
        context,
    )
}

/// Save `value` on the frame stack, as an instruction in `block`.
fn frame_push(
    value: ProcessValueId,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
    block: ProcessBlockId,
) {
    let span = context.process_ir.values[value.0 as usize].span;
    let pushed = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::FramePush,
            arguments: vec![value],
        },
        context,
    );
    frame_copy(pushed, process, context, block);
}

/// Fill `dispatch`: pop the site number and continue at that site.
fn frame_dispatch(
    dispatch: ProcessBlockId,
    sites: &[ProcessBlockId],
    span: crate::diag::Span,
    process: &mut ProcessCfg,
    context: &mut LoweringContext<'_>,
) {
    let popped = push_value(
        span,
        Some(crate::types::Ty::Integer),
        Some(64),
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::FramePop,
            arguments: Vec::new(),
        },
        context,
    );
    let site = frame_copy(popped, process, context, dispatch);
    let mut current = dispatch;
    for (index, target) in sites.iter().enumerate() {
        if index + 1 == sites.len() {
            process.blocks[current.0 as usize].terminator = ProcessTerminator::Goto(*target);
            break;
        }
        let number = frame_number(index as u64, span, context);
        let condition = push_value(
            span,
            bool_type(context.resolved),
            Some(1),
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Eq,
                left: site,
                right: number,
            },
            context,
        );
        let next = process.push_block();
        process.blocks[current.0 as usize].terminator = ProcessTerminator::Branch {
            condition,
            then_block: *target,
            else_block: next,
        };
        current = next;
    }
}

/// Whether a block from `first` on assigns to one of `locals` (through a
/// field, index or slice of it).
fn writes_local(
    locals: &[ProcessValueId],
    first: usize,
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
) -> bool {
    let root = |mut target: ProcessValueId| loop {
        match &context.process_ir.values[target.0 as usize].kind {
            ProcessValueKind::Local { local, .. } => return Some(*local),
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::Index { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => target = *base,
            _ => return None,
        }
    };
    let written = locals
        .iter()
        .filter_map(|value| root(*value))
        .collect::<Vec<_>>();
    process.blocks[first..].iter().any(|block| {
        block
            .instructions
            .iter()
            .any(|instruction| match instruction {
                ProcessInstruction::Assign { target, .. } => {
                    root(*target).is_some_and(|local| written.contains(&local))
                }
                _ => false,
            })
    })
}

/// Recover lowered operand arguments for an already selected function.
/// Only the original function/impl parameters can acquire a binding.
pub(super) fn call_generic_arguments(
    function: &ast::FnDecl,
    receiver: Option<ProcessValueId>,
    arguments: &[ProcessValueId],
    process: &ProcessCfg,
    context: &LoweringContext<'_>,
    call: crate::diag::Span,
    expected: Option<&crate::types::Ty>,
) -> GenericArguments {
    use crate::types::TypeArgument;

    let implementation = context.functions.owner(function);
    let parameters = function
        .generics
        .params
        .iter()
        .chain(
            implementation
                .into_iter()
                .flat_map(|owner| &owner.params.params),
        )
        .filter_map(|param| Some((context.resolved.declared(param.name.span)?, param)))
        .collect::<HashMap<_, _>>();
    if parameters.is_empty() {
        return Vec::new();
    }

    let mut bindings = HashMap::new();
    if receiver.is_none() {
        if let Some((site, owner, arguments)) = context.qualified_arguments.last() {
            if call == *site && context.resolved.declared(function.name.span) == Some(*owner) {
                bindings.extend(arguments.iter().cloned());
            }
        }
    }
    let mut conflicts = std::collections::HashSet::new();
    let mut bind = |path: &ast::Path, value: TypeArgument| {
        let Some(id) = context.resolved.resolved(path.span) else {
            return;
        };
        let kind = match value {
            TypeArgument::Type(ref ty) if is_concrete_type(ty, context) => {
                crate::resolve::ParameterKind::Type
            }
            TypeArgument::Value(Some(_)) => crate::resolve::ParameterKind::Value,
            _ => return,
        };
        if parameters.contains_key(&id) && context.resolved.parameter_kind(id) == Some(kind) {
            match bindings.entry(id) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(value);
                }
                std::collections::hash_map::Entry::Occupied(entry) if entry.get() != &value => {
                    conflicts.insert(id);
                }
                _ => {}
            }
        }
    };

    let operand_type = |id| {
        process_value_type(id, context)
            .filter(|ty| is_concrete_type(ty, context))
            .or_else(|| {
                let layout = operand_source_layout(id, process, context)?;
                process_type_from_layout(&layout, context.functions)
            })
    };
    if let Some((implementation, ty)) = implementation.zip(receiver.and_then(operand_type)) {
        bind_call_pattern(&implementation.target, &ty, &parameters, &mut bind, context);
        if let Some(layout) = receiver.and_then(|id| operand_source_layout(id, process, context)) {
            bind_format_pattern(
                &implementation.target,
                &layout,
                &parameters,
                &mut bind,
                context,
            );
        }
    }
    for (parameter, actual) in function
        .params
        .iter()
        .filter(|parameter| !parameter.is_self)
        .zip(arguments)
    {
        if let (Some(pattern), Some(ty)) = (&parameter.ty, operand_type(*actual)) {
            bind_call_pattern(pattern, &ty, &parameters, &mut bind, context);
            if let Some(layout) = operand_source_layout(*actual, process, context)
                .or_else(|| process_layout_for_type(&ty, call, context))
            {
                bind_format_pattern(pattern, &layout, &parameters, &mut bind, context);
            }
        }
    }
    let mut bindings = bindings
        .into_iter()
        .filter(|(id, _)| !conflicts.contains(id))
        .collect::<Vec<_>>();
    // `fn parse<T>() -> Result<T, E>`: what no argument binds, the type the
    // caller takes the result as does.
    let own = result_parameters(function, context);
    if bindings.iter().filter(|(id, _)| own.contains(id)).count() < own.len() {
        for (id, argument) in
            result_argument_bindings(function, expected, context).unwrap_or_default()
        {
            if own.contains(&id)
                && !conflicts.contains(&id)
                && bindings.iter().all(|(known, _)| *known != id)
            {
                bindings.push((id, argument));
            }
        }
    }
    bindings.sort_unstable_by_key(|(id, _)| id.0);
    bindings
}

/// The parameters of `function` its receiver does not bind: its own, and
/// those only the trait's arguments name (`U` of `impl<T, U> Make<U> for T`).
pub(super) fn result_parameters(
    function: &ast::FnDecl,
    context: &LoweringContext<'_>,
) -> Vec<DefId> {
    let implementation = context.functions.owner(function);
    let of_trait = implementation.into_iter().flat_map(|implementation| {
        let target = match &implementation.target {
            ast::Type::Path(path) => context.resolved.resolved(path.span),
            _ => None,
        };
        (implementation.trait_args.iter())
            .filter_map(|argument| match argument.as_type()? {
                ast::Type::Path(path) => context.resolved.resolved(path.span),
                _ => None,
            })
            .filter(move |id| Some(*id) != target)
            .filter(|id| {
                (implementation.params.params.iter())
                    .any(|own| context.resolved.declared(own.name.span) == Some(*id))
            })
    });
    (function.generics.params.iter())
        .filter_map(|own| context.resolved.declared(own.name.span))
        .chain(of_trait)
        .collect()
}

/// Bind the impl's original parameters to an explicit qualifier, not a
/// receiver value. The same source pattern handles both call forms.
pub(super) fn qualified_impl_arguments(
    function: &ast::FnDecl,
    applied: &crate::types::Ty,
    context: &LoweringContext<'_>,
) -> GenericArguments {
    let Some(implementation) = context.functions.owner(function) else {
        return Vec::new();
    };
    let parameters = implementation
        .params
        .params
        .iter()
        .filter_map(|param| Some((context.resolved.declared(param.name.span)?, param)))
        .collect::<HashMap<_, _>>();
    let mut bindings = Vec::new();
    bind_call_pattern(
        &implementation.target,
        applied,
        &parameters,
        &mut |path, value| {
            if let Some(id) = context.resolved.resolved(path.span) {
                if parameters.contains_key(&id) {
                    bindings.push((id, value));
                }
            }
        },
        context,
    );
    bindings
}

/// Bind the scalar portions of a checked generic frame to executable values.
pub(super) fn bind_generic_values(
    generics: &GenericArguments,
    span: crate::diag::Span,
    bindings: &mut HashMap<crate::resolve::DefId, ProcessValueId>,
    context: &mut LoweringContext<'_>,
) {
    for (definition, argument) in generics {
        use crate::types::{consteval::Value, Ty, TypeArgument};
        let TypeArgument::Value(Some(value)) = argument else {
            continue;
        };
        let (ty, word, negative) = match value.value() {
            Value::Integer(value) => {
                let Ok(value) = i64::try_from(*value) else {
                    continue;
                };
                (Ty::Integer, value.unsigned_abs(), value.is_negative())
            }
            Value::Natural(value) => (Ty::Natural, *value, false),
            _ => continue,
        };
        let literal = push_value(
            span,
            Some(ty.clone()),
            Some(64),
            ProcessValueKind::Number(ProcessNumber::Integer(vec![word])),
            context,
        );
        let value = if negative {
            push_value(
                span,
                Some(ty),
                Some(64),
                ProcessValueKind::Unary {
                    operation: ProcessUnaryOp::Neg,
                    operand: literal,
                },
                context,
            )
        } else {
            literal
        };
        bindings.insert(*definition, value);
    }
}

fn bind_format_pattern(
    pattern: &ast::Type,
    actual: &SourceLayout,
    parameters: &HashMap<crate::resolve::DefId, &ast::Param>,
    bind: &mut impl FnMut(&ast::Path, crate::types::TypeArgument),
    context: &LoweringContext<'_>,
) {
    use crate::types::{consteval::Value, ConstantArgument, Ty, TypeArgument};
    let declarations = context.functions.declarations();
    let Some(written) = declarations.normalize_type(pattern) else {
        return;
    };
    let Some(range) = actual.index_range() else {
        return;
    };
    let sized = matches!(written.as_ref(), ast::Type::Indexed { .. });
    let representation = match (written.as_ref(), &actual.kind) {
        (ast::Type::Indexed { .. }, LayoutKind::Array { .. } | LayoutKind::Packed { .. }) => {
            written
        }
        (ast::Type::Generic { base, .. }, LayoutKind::Packed { owner: family, .. }) => {
            let Some(representation) = declarations.array_representation(&written) else {
                return;
            };
            // A value of `struct Tag<W: integer>(unsigned<W>)` is laid out as
            // the `unsigned` it holds, under that family's name (#973).
            let held = match representation.as_ref() {
                ast::Type::Indexed { base, .. } => declarations.scalar_type_id(base),
                _ => None,
            };
            if family.is_none() || ![declarations.scalar_type_id(base), held].contains(family) {
                return;
            }
            std::borrow::Cow::Owned(representation.into_owned())
        }
        _ => return,
    };
    let ast::Type::Indexed {
        index: Some(index), ..
    } = representation.as_ref()
    else {
        return;
    };
    if sized && matches!(index.as_ref(), ast::Expr::Path(_)) {
        // The ordinary width binder already reads a single parameter, but
        // not one behind a newtype (`Tag<W>` of `unsigned<W>`).
        return;
    }
    let Some(inferred) = format_bounds::infer(index, range, parameters, context) else {
        return;
    };
    for (id, path, value) in inferred {
        let value = match parameters[&id]
            .bound
            .as_ref()
            .and_then(|ty| process_declared_type(ty, context))
        {
            Some(Ty::Integer) => Value::Integer(value),
            Some(Ty::Natural) => match u64::try_from(value) {
                Ok(value) => Value::Natural(value),
                Err(_) => continue,
            },
            _ => continue,
        };
        bind(
            path,
            TypeArgument::Value(Some(ConstantArgument::from_value(value))),
        );
    }
}

fn bind_call_pattern(
    pattern: &ast::Type,
    actual: &crate::types::Ty,
    parameters: &HashMap<crate::resolve::DefId, &ast::Param>,
    bind: &mut impl FnMut(&ast::Path, crate::types::TypeArgument),
    context: &LoweringContext<'_>,
) {
    use crate::types::{consteval::Value, ConstantArgument, Ty, TypeArgument};

    let declarations = context.functions.declarations();
    let Some(pattern) = declarations.normalize_type(pattern) else {
        return;
    };
    match (pattern.as_ref(), actual) {
        (ast::Type::Path(path), actual) => bind(path, TypeArgument::Type(actual.clone())),
        (ast::Type::Generic { base, args, .. }, Ty::Named(owner, Some(actual)))
            if declarations.scalar_type_id(base) == Some(*owner) =>
        {
            let Some(params) = declarations.layout_params(*owner) else {
                return;
            };
            let Ok(applied) = declarations.arguments(params, args) else {
                return;
            };
            for (id, value) in actual.iter() {
                match value {
                    TypeArgument::Type(ty) => {
                        if let Some(pattern) = applied.type_argument(*id) {
                            bind_call_pattern(pattern, ty, parameters, bind, context);
                        }
                    }
                    TypeArgument::Value(_) => {
                        if let Some(ast::Expr::Path(path)) = applied.value(*id) {
                            bind(path, value.clone());
                        }
                    }
                }
            }
        }
        // `[T; N]` and `[T]` take the methods of the `array` and `vec` items.
        (
            ast::Type::Generic { base, args, .. },
            Ty::Array {
                elem,
                len,
                family: None,
                ..
            },
        ) if declarations.scalar_type_id(base).is_some_and(|owner| {
            context
                .resolved
                .lang(if *len == 0 { "vec" } else { "array" })
                == Some(owner)
        }) =>
        {
            if let Some(pattern) = args.first().and_then(|arg| arg.as_type()) {
                bind_call_pattern(&pattern, elem, parameters, bind, context);
            }
        }
        (ast::Type::Generic { base, args, .. }, Ty::Tuple(actual))
            if tuple_type_base(base) == Some(actual.len()) =>
        {
            for (arg, ty) in args.iter().zip(actual) {
                if let Some(pattern) = arg.as_type() {
                    bind_call_pattern(&pattern, ty, parameters, bind, context);
                }
            }
        }
        (
            ast::Type::Indexed { base, index, .. },
            Ty::Array {
                elem, len, family, ..
            },
        ) => {
            if family.is_none() {
                bind_call_pattern(base, elem, parameters, bind, context);
            }
            if let Some(ast::Expr::Path(path)) = index.as_deref().filter(|_| *len != 0) {
                let bound = context
                    .resolved
                    .resolved(path.span)
                    .and_then(|id| parameters.get(&id))
                    .and_then(|parameter| parameter.bound.as_ref())
                    .and_then(|ty| process_declared_type(ty, context));
                let value = match bound {
                    Some(Ty::Integer) => Value::Integer(i128::from(*len)),
                    Some(Ty::Natural) => Value::Natural(u64::from(*len)),
                    _ => return,
                };
                bind(
                    path,
                    TypeArgument::Value(Some(ConstantArgument::from_value(value))),
                );
            }
        }
        _ => {}
    }
}

/// `fn sum<N: integer>(arr: [integer; N])` called with an `[integer; 3]`: `N`
/// is 3. Unbound, `0..N - 1` read the parameter's definition and the call
/// did not lower (#225, #392).
pub(super) fn length_generics(
    function: &ast::FnDecl,
    parameters: &[&ast::FnParam],
    arguments: &[ProcessValueId],
    span: crate::diag::Span,
    result: Option<&crate::types::Ty>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> Vec<(crate::resolve::DefId, ProcessValueId)> {
    let result = result
        .or_else(|| context.hierarchy.expr_types.get(&span))
        .cloned();
    let mut bound = Vec::new();
    for generic in &function.generics.params {
        let Some(definition) = context.resolved.declared(generic.name.span) else {
            continue;
        };
        let length = parameters
            .iter()
            .zip(arguments)
            .find_map(|(parameter, argument)| {
                let ast::Type::Indexed {
                    index: Some(index), ..
                } = parameter.ty.as_ref()?
                else {
                    return None;
                };
                let ast::Expr::Path(path) = index.as_ref() else {
                    return None;
                };
                if context.resolved.resolved(path.span) != Some(definition) {
                    return None;
                }
                operand_source_layout(*argument, process, context)?
                    .index_range()?
                    .len()
            })
            .or_else(|| {
                let ast::Type::Indexed {
                    index: Some(index), ..
                } = function.ret.as_ref()?
                else {
                    return None;
                };
                let ast::Expr::Path(path) = index.as_ref() else {
                    return None;
                };
                if context.resolved.resolved(path.span) != Some(definition) {
                    return None;
                }
                match result.as_ref()? {
                    crate::types::Ty::Array { len, .. } if *len > 0 => Some(u64::from(*len)),
                    _ => None,
                }
            });
        if let Some(length) = length {
            let value = push_value(
                span,
                Some(crate::types::Ty::Integer),
                Some(64),
                ProcessValueKind::Number(ProcessNumber::Integer(vec![length])),
                context,
            );
            bound.push((definition, value));
        }
    }
    bound
}

/// `argument` as a runtime array when it is `[]`, which has no element type of
/// its own: the one `parameter` has, itself or as the type parameter that the
/// receiver binds to an array.
fn empty_array(
    function: &ast::FnDecl,
    parameter: &ast::FnParam,
    argument: ProcessValueId,
    receiver: Option<ProcessValueId>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let kind = &context.process_ir.values[argument.0 as usize].kind;
    if !matches!(kind, ProcessValueKind::Array(elements) if elements.is_empty()) {
        return argument;
    }
    let written = parameter.ty.as_ref();
    let bound = match written {
        Some(ast::Type::Path(path)) => receiver.and_then(|receiver| {
            receiver_type_argument(receiver, path, function, process, context)
        }),
        _ => None,
    };
    let ty = bound
        .or_else(|| process_declared_type(written?, context))
        .map(|ty| match runtime_vec_element(&ty, context.resolved) {
            Some(element) => runtime_array_of(element),
            None => ty,
        });
    runtime_array_copy(argument, ty.as_ref(), context)
}

/// A literal given to a `[Char]` parameter, as text of its own length: the
/// checked type leaves the length out, which a `String`'s does too.
fn fixed_text(
    argument: ProcessValueId,
    declared: Option<&ast::Type>,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let node = &context.process_ir.values[argument.0 as usize];
    let (
        ProcessValueKind::String(text),
        Some(ast::Type::Indexed {
            base, index: None, ..
        }),
    ) = (&node.kind, declared)
    else {
        return argument;
    };
    let len = text.chars().count() as u32;
    if len == 0 || !is_kernel_char(base, context) {
        return argument;
    }
    let ty = crate::types::Ty::Array {
        elem: Box::new(crate::types::Ty::Char),
        len,
        family: None,
        low: 0,
    };
    let (span, kind) = (node.span, node.kind.clone());
    push_value(span, Some(ty), Some(32 * len), kind, context)
}

/// `argument` as a runtime string when it is fixed text and `parameter` is a
/// `String`, or written as a type parameter the receiver binds to one.
pub(super) fn text_for_string_parameter(
    function: &ast::FnDecl,
    parameter: &ast::FnParam,
    argument: ProcessValueId,
    receiver: Option<ProcessValueId>,
    process: &ProcessCfg,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    let runtime = crate::types::Ty::Array {
        elem: Box::new(crate::types::Ty::Char),
        len: 0,
        family: None,
        low: 0,
    };
    let argument = empty_array(function, parameter, argument, receiver, process, context);
    let Some(ast::Type::Path(path)) = parameter.ty.as_ref() else {
        return argument;
    };
    let string = context.resolved.lang("String");
    let written = context.resolved.resolved(path.span);
    // Any other written type is its own.
    if written.is_none_or(|id| {
        Some(id) != string
            && context.resolved.parameter_kind(id) != Some(crate::resolve::ParameterKind::Type)
    }) {
        return argument;
    }
    // A written one gets a string of its own where it is captured, and the
    // empty literal is a string already.
    if written == string
        && (function_writes_parameter(function, Some(parameter))
            || !needs_string(argument, process, context))
    {
        return argument;
    }
    let fixed = process_value_is_string_literal(argument, context)
        || matches!(process_value_type(argument, context),
            Some(crate::types::Ty::Array { elem, len, family: None, .. })
                if len > 0 && matches!(elem.as_ref(), crate::types::Ty::Char));
    let bound = receiver
        .and_then(|receiver| receiver_type_argument(receiver, path, function, process, context));
    let is_string = match &bound {
        _ if written == string => true,
        Some(crate::types::Ty::Named(definition, _)) => Some(*definition) == string,
        Some(ty) => *ty == runtime,
        None => false,
    };
    if fixed && is_string {
        runtime_array_copy(argument, Some(&runtime), context)
    } else {
        argument
    }
}
