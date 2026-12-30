//! Vector locals that only ever hold known elements.
//!
//! A local vector of a logic enum (`let s: unsigned<64>`) keeps the codes of
//! its elements beside their values, and every write of it works them out:
//! for the arithmetic of std's bit counts that is most of what is emitted.
//! Where every value written to such a local is one the emitter already
//! knows to have no codes (a number, arithmetic on such values, a `'1'`
//! written to an element), the codes it would keep are always zero, so the
//! local keeps none: its reads are known in turn, which lets more locals be.
//!
//! A local is written by a declaration, an assignment to it or into it, a
//! `for` over the elements of something, and as a parameter by every call; one handed to C or the runtime
//! may be written there.
//!
//! The values counted as known are those the emitter builds with no codes
//! (`meta_free_process_values` in the LLVM backend), and no others, so a
//! local marked here holds what it held before.

use super::*;

/// Mark each vector local of `design`'s processes that only ever holds known
/// elements as [`ProcessLocal::known`].
pub(crate) fn mark_known_locals(design: &mut Design) {
    // Every local to begin with: one with no codes to keep loses nothing,
    // and one laid out by its type alone (a function's unsized result) is
    // a vector the emitter would keep codes for.
    let mut known: Vec<Vec<bool>> = (design.process_ir.processes.iter())
        .map(|process| vec![true; process.locals.len()])
        .collect();
    loop {
        let facts = known_values(design, &known);
        let mut changed = false;
        for (process, locals) in design.process_ir.processes.iter().zip(&mut known) {
            let mut unknown = |local: ProcessLocalId| {
                if let Some(slot) = locals.get_mut(local.0 as usize).filter(|slot| **slot) {
                    *slot = false;
                    changed = true;
                }
            };
            for block in &process.blocks {
                for instruction in &block.instructions {
                    match instruction {
                        ProcessInstruction::Declare {
                            local,
                            initializer: Some(value),
                            ..
                        } if !facts[value.0 as usize] => unknown(*local),
                        ProcessInstruction::Assign { target, value, .. } => {
                            if let Some(local) =
                                unknown_write(design, process, &facts, *target, *value)
                            {
                                unknown(local);
                            }
                        }
                        ProcessInstruction::Runtime { arguments, .. } => {
                            for argument in arguments {
                                if let Some(local) = local_root(design, process.id, *argument) {
                                    unknown(local);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // A loop's variable is each element of what it walks.
                if let ProcessTerminator::For {
                    local, iterable, ..
                } = &block.terminator
                {
                    if !matches!(
                        design
                            .process_ir
                            .values
                            .get(iterable.0 as usize)
                            .map(|node| &node.kind),
                        Some(ProcessValueKind::Range { .. })
                    ) {
                        unknown(*local);
                    }
                }
            }
        }
        // A body's parameter is what each call of it passes.
        for (body, arguments) in calls_of_bodies(design) {
            let ProcessActivation::Called { parameters, .. } =
                &design.process_ir.processes[body.0 as usize].activation
            else {
                continue;
            };
            for (parameter, argument) in parameters.iter().zip(arguments) {
                let known = &mut known[body.0 as usize][parameter.0 as usize];
                if *known && !facts[argument.0 as usize] {
                    *known = false;
                    changed = true;
                }
            }
        }
        // A local handed to C or the runtime may be written by it. A shared
        // value function (`Call`) takes its arguments as values.
        for value in &design.process_ir.values {
            let arguments = match &value.kind {
                ProcessValueKind::ForeignCall { arguments, .. }
                | ProcessValueKind::HostCall { arguments, .. } => arguments,
                _ => continue,
            };
            for argument in arguments {
                let Some(ProcessValueKind::Local { process, local }) = design
                    .process_ir
                    .values
                    .get(argument.0 as usize)
                    .map(|node| &node.kind)
                else {
                    continue;
                };
                if let Some(slot) = (known.get_mut(process.0 as usize))
                    .and_then(|locals| locals.get_mut(local.0 as usize))
                    .filter(|slot| **slot)
                {
                    *slot = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for (process, locals) in design.process_ir.processes.iter_mut().zip(known) {
        for (local, known) in process.locals.iter_mut().zip(locals) {
            local.known = known;
        }
    }
}

/// Every call of a body that is made, with what it passes.
fn calls_of_bodies(design: &Design) -> impl Iterator<Item = (ProcessId, &[ProcessValueId])> {
    let ir = &design.process_ir;
    (ir.processes.iter())
        .flat_map(|process| &process.blocks)
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| ir.body_call(instruction))
}

/// The encoding of the elements of a vector of a logic enum laid out as
/// `layout`, which would keep their codes beside it.
fn element_encoding<'a>(
    design: &'a Design,
    layout: Option<&SourceLayout>,
) -> Option<&'a LogicEncoding> {
    let LayoutKind::Packed {
        field: 1,
        family,
        element_enum: Some(element),
        ..
    } = &layout?.kind
    else {
        return None;
    };
    (!family.is_empty())
        .then(|| design.logic_encodings.get(element))
        .flatten()
}

/// Whether each value has no codes, the locals in `known` holding none.
fn known_values(design: &Design, known: &[Vec<bool>]) -> Vec<bool> {
    let ir = &design.process_ir;
    let holds_none = |process: ProcessId, local: ProcessLocalId| {
        let declared =
            (ir.processes.get(process.0 as usize)).and_then(|cfg| cfg.locals.get(local.0 as usize));
        (known.get(process.0 as usize))
            .and_then(|locals| locals.get(local.0 as usize))
            .copied()
            .unwrap_or(false)
            || declared.is_some_and(|declared| {
                matches!(
                    declared.layout.as_ref().map(|layout| &layout.kind),
                    Some(LayoutKind::Scalar { .. })
                )
            })
    };
    let mut facts: Vec<bool> = Vec::with_capacity(ir.values.len());
    for (id, value) in ir.values.iter().enumerate() {
        let free = |id: ProcessValueId| facts.get(id.0 as usize).copied().unwrap_or(false);
        let plain_vector = |id: ProcessValueId| {
            matches!(
                ir.value_layouts
                    .get(id.0 as usize)
                    .and_then(Option::as_ref)
                    .map(|layout| &layout.kind),
                Some(LayoutKind::Packed { field: 1, .. })
            )
        };
        let fact = match &value.kind {
            ProcessValueKind::Number(_)
            | ProcessValueKind::Suffixed { .. }
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Default
            | ProcessValueKind::MetaCompare { .. } => true,
            ProcessValueKind::Signal { signals, state } => {
                !matches!(state, ProcessSignalState::Event)
                    && (signals.iter()).all(|signal| !design.meta_of.contains_key(&signal.0))
            }
            ProcessValueKind::Local { process, local } => holds_none(*process, *local),
            ProcessValueKind::RawResize { .. }
                if matches!(value.ty, Some(crate::types::Ty::Integer)) =>
            {
                true
            }
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::WordToNumber { .. } | ProcessUnaryOp::Fits { .. },
                ..
            } => true,
            ProcessValueKind::Unary { operand, .. }
            | ProcessValueKind::RawResize { operand }
            | ProcessValueKind::InlineCall { operand, .. }
            | ProcessValueKind::BitSlice { base: operand, .. }
            | ProcessValueKind::PackedSlice { base: operand, .. } => free(*operand),
            ProcessValueKind::CheckedIndex { index, valid, .. } => free(*index) && free(*valid),
            ProcessValueKind::Binary { left, right, .. } => free(*left) && free(*right),
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => free(*condition) && free(*then_value) && free(*else_value),
            ProcessValueKind::Match { scrutinee, arms } => {
                free(*scrutinee) && arms.iter().all(|arm| free(arm.value))
            }
            ProcessValueKind::Concat(values) if plain_vector(ProcessValueId(id as u32)) => {
                values.iter().all(|value| {
                    part_encoding(design, *value)
                        .is_ok_and(|encoding| known_part(design, &facts, encoding, *value))
                })
            }
            ProcessValueKind::Array(values) | ProcessValueKind::Concat(values) => {
                values.iter().all(|value| free(*value))
            }
            // An element of a vector: of an array of vectors or structs, the
            // element holds its codes itself.
            ProcessValueKind::Index { base, index } => {
                free(*base) && free(*index) && plain_vector(*base)
            }
            // One no process makes any more may name a body that is gone.
            ProcessValueKind::BodyCall { body, .. } => matches!(
                ir.processes.get(body.0 as usize).map(|body| &body.activation),
                Some(ProcessActivation::Called { result, .. }) if holds_none(*body, *result)
            ),
            _ => false,
        };
        debug_assert_eq!(facts.len(), id);
        facts.push(fact);
    }
    facts
}

/// The local `target` writes, when what `value` writes there may have codes.
fn unknown_write(
    design: &Design,
    process: &ProcessCfg,
    facts: &[bool],
    target: ProcessValueId,
    value: ProcessValueId,
) -> Option<ProcessLocalId> {
    let local = local_root(design, process.id, target)?;
    let node = &design.process_ir.values.get(target.0 as usize)?.kind;
    let known = match node {
        ProcessValueKind::Local { .. }
        | ProcessValueKind::BitSlice { .. }
        | ProcessValueKind::PackedSlice { .. } => facts[value.0 as usize],
        // An element: a code of the encoding that has none, or an element
        // of a known vector.
        ProcessValueKind::Index { base, .. } => {
            let encoding = matches!(
                design
                    .process_ir
                    .values
                    .get(base.0 as usize)
                    .map(|node| &node.kind),
                Some(ProcessValueKind::Local { .. })
            )
            .then(|| {
                let declared = process.locals.get(local.0 as usize)?;
                element_encoding(design, declared.layout.as_ref())
            })
            .flatten();
            encoding.is_some_and(|encoding| known_element(design, facts, encoding, value))
        }
        _ => false,
    };
    (!known).then_some(local)
}

/// Whether `value`, a part of a concatenation into a vector, joins it with no
/// companion bits; `encoding` is that of a part that is one element. A single
/// `Logic` has no companion beside it, as it is its code: `{ l, l }` of an `l`
/// that is `'Z'` was `00`.
pub(crate) fn known_part(
    design: &Design,
    facts: &[bool],
    encoding: Option<&LogicEncoding>,
    value: ProcessValueId,
) -> bool {
    let coded = |encoding: &&LogicEncoding| {
        (encoding.value_bits.keys()).any(|code| !encoding.binary.contains(code))
    };
    match encoding.filter(coded) {
        Some(encoding) => known_element(design, facts, encoding, value),
        None => facts.get(value.0 as usize).copied().unwrap_or(false),
    }
}

/// The encoding of a value that is one element of a logic enum, or `Err` where
/// what it is laid out as is not recorded.
fn part_encoding(design: &Design, value: ProcessValueId) -> Result<Option<&LogicEncoding>, ()> {
    let ir = &design.process_ir;
    let node = ir.values.get(value.0 as usize).ok_or(())?;
    let own = ir
        .value_layouts
        .get(value.0 as usize)
        .and_then(Option::as_ref);
    let layout = own.or_else(|| match node.kind {
        ProcessValueKind::Local { process, local } => {
            let locals = &ir.processes.get(process.0 as usize)?.locals;
            locals.get(local.0 as usize)?.layout.as_ref()
        }
        _ => None,
    });
    match layout.map(|layout| &layout.kind) {
        Some(LayoutKind::Scalar {
            domain: ScalarDomain::Enum(element),
            ..
        }) => Ok(design.logic_encodings.get(element)),
        None if matches!(node.ty, Some(crate::types::Ty::Named(..))) => Err(()),
        _ => Ok(None),
    }
}

/// Whether the element `value` is a code with no companion bits.
fn known_element(
    design: &Design,
    facts: &[bool],
    encoding: &LogicEncoding,
    value: ProcessValueId,
) -> bool {
    let Some(node) = design.process_ir.values.get(value.0 as usize) else {
        return false;
    };
    match &node.kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => match words.as_slice() {
            [] => encoding.binary.contains(&0),
            [code] => encoding.binary.contains(code),
            _ => false,
        },
        ProcessValueKind::Index { base, .. } => {
            facts[base.0 as usize]
                && matches!(
                    (design.process_ir.value_layouts.get(base.0 as usize))
                        .and_then(Option::as_ref)
                        .map(|layout| &layout.kind),
                    Some(LayoutKind::Packed { field: 1, .. })
                )
        }
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => {
            known_element(design, facts, encoding, *then_value)
                && known_element(design, facts, encoding, *else_value)
        }
        ProcessValueKind::InlineCall { operand, .. } => {
            known_element(design, facts, encoding, *operand)
        }
        _ => false,
    }
}

/// The local of `process` that the place or read `value` is of.
fn local_root(
    design: &Design,
    process: ProcessId,
    value: ProcessValueId,
) -> Option<ProcessLocalId> {
    let mut at = value;
    loop {
        match &design.process_ir.values.get(at.0 as usize)?.kind {
            ProcessValueKind::Local {
                process: owner,
                local,
            } => return (*owner == process).then_some(*local),
            ProcessValueKind::Index { base, .. }
            | ProcessValueKind::Field { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => at = *base,
            _ => return None,
        }
    }
}
