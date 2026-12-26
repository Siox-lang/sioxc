//! What the items write, for the lints and the resolution, found from the
//! process each is simulated as ([`item_facts`](crate::ir::item_facts)).

use super::*;
use crate::ir::item_facts::ItemFacts;

/// One write of a signal as the lints read it.
pub(super) struct Written {
    pub target: SignalId,
    /// The driver context it is written in. An item is one.
    pub ctx: u32,
    /// Whether every activation writes it.
    pub always: bool,
    pub clocked: bool,
    /// The bits written, none for the whole signal.
    pub part: Vec<(u32, u32)>,
    pub span: Option<crate::diag::Span>,
}

impl<'a> Lowering<'a> {
    /// Find what each procedural item writes and reads from its process:
    /// `lowered[n]` is the item of the `n`th process of `ir`. A loop it
    /// cannot unroll has no RTL form (W-P019).
    pub(super) fn read_item_facts(
        &mut self,
        ir: &ProcessIr,
        lowered: &[usize],
        procedures: &source_processes::Procedures<'_>,
    ) {
        let mut all = vec![ItemFacts::default(); self.out.procedural_items.len()];
        let calls = crate::ir::item_facts::shared_calls(ir);
        for (process, &item) in ir.processes.iter().zip(lowered) {
            all[item] = crate::ir::item_facts::item_facts(process, ir, &self.out, &calls);
        }
        for (facts, item) in all.iter_mut().zip(&self.out.procedural_items) {
            if let ItemBody::Copy { to, from } = item.body {
                *facts = ItemFacts::copy(to, from, item.span, &self.out);
            }
        }
        for (index, facts) in all.iter().enumerate() {
            let parts = facts.parts(&self.out);
            let item = &mut self.out.procedural_items[index];
            item.registers = facts.registers();
            item.writes = facts.continuous();
            item.parts = parts;
            let written = item.writes.iter().chain(&item.registers);
            self.procedural_driven
                .extend(written.map(|signal| signal.0));
            if let Some((call, name)) = &facts.recursion {
                let name = name.clone().or_else(|| procedures.frame_call(*call));
                let name = name.unwrap_or_else(|| "a function".to_string());
                if self.endless_calls.insert(*call) {
                    self.sink.emit(
                        crate::diag::Diagnostic::error(format!(
                            "`{name}` recursed deeper than the inline limit, so it has no \
                             finite hardware form"
                        ))
                        .with_code(crate::diag::codes::UNBOUNDED_RECURSION)
                        .at(*call)
                        .help(
                            "recursion must terminate at compile time — give it a \
                             constant-foldable argument, or rewrite it as a loop",
                        ),
                    );
                }
            }
            // A `#[track_caller]` function may use one more than once, each of
            // which is reported at its call.
            let mut said = std::collections::HashSet::new();
            for outside in &facts.outside {
                let value = i128::from(outside.value);
                let diagnostic =
                    source_processes::index_outside(value, outside.labels, outside.bit);
                let diagnostic = procedures.at_caller(diagnostic, outside.span, &ir.tracked);
                if said.insert((diagnostic.message.clone(), diagnostic.primary)) {
                    self.sink.emit(diagnostic);
                }
            }
            let Some((span, first)) = facts.unbounded else {
                continue;
            };
            let bound = procedures.loop_bound(span, first);
            if !self.procedural_bounds.insert(bound) {
                continue;
            }
            self.sink.emit(
                crate::diag::Diagnostic::warning(
                    "this loop bound is not a constant: the loop simulates, but has no RTL form",
                )
                .with_code(crate::diag::codes::NON_CONSTANT_LOOP_BOUND)
                .at(bound)
                .help(
                    "an RTL loop unrolls at elaboration: bound it by a constant, a generic \
                     parameter or an argument's shape (`x::length`)",
                ),
            );
        }
        self.item_facts = all;
        self.check_item_widths(ir, lowered);
    }

    /// `y = b;` with `b` of another width than `y`, which the checker could
    /// not see where a width is a parameter: an assignment resizes nothing
    /// (spec 3.17). Only where the value names storage — a signal, a field,
    /// an element, a slice, or a concatenation of those: an operator's or a
    /// conversion's result has the width it was given.
    fn check_item_widths(&mut self, ir: &ProcessIr, lowered: &[usize]) {
        /// The signal a value names storage of, if it names any.
        fn named(value: ProcessValueId, ir: &ProcessIr) -> Option<SignalId> {
            match &ir.values.get(value.0 as usize)?.kind {
                ProcessValueKind::Signal {
                    signals,
                    state: ProcessSignalState::Current,
                } => signals.first().copied(),
                ProcessValueKind::Field { base, .. }
                | ProcessValueKind::Index { base, .. }
                | ProcessValueKind::PackedSlice { base, .. } => named(*base, ir),
                ProcessValueKind::Concat(parts) => {
                    let mut signals = parts.iter().map(|part| named(*part, ir));
                    let first = signals.next()??;
                    signals.all(|signal| signal.is_some()).then_some(first)
                }
                _ => None,
            }
        }
        let mut said = HashSet::new();
        for (process, &item) in ir.processes.iter().zip(lowered) {
            let assignments = process.blocks.iter().flat_map(|block| &block.instructions);
            for instruction in assignments {
                let ProcessInstruction::Assign {
                    semantics,
                    target,
                    value,
                    span,
                    ..
                } = instruction
                else {
                    continue;
                };
                // A whole signal, or whole signals side by side. An array of
                // vectors or structs is as wide as its fields, not its type;
                // the checker matched those.
                let whole = |value: &ProcessValueId| match &ir.values[value.0 as usize].kind {
                    ProcessValueKind::Signal { signals, .. } => match signals.as_slice() {
                        &[signal] => Some(signal).filter(|signal| {
                            !self.code_elements.contains_key(&signal.0)
                                && !self.composite_elements.contains_key(&signal.0)
                        }),
                        _ => None,
                    },
                    _ => None,
                };
                let placed = &ir.values[target.0 as usize];
                let (want, signal) = match (semantics, &placed.kind) {
                    (ProcessAssignment::StagedSignal, _) => match whole(target) {
                        Some(signal) => (self.out.signals[signal.0 as usize].width, Some(signal)),
                        None => continue,
                    },
                    (ProcessAssignment::PerPlace, ProcessValueKind::Concat(parts))
                        if parts.iter().all(|part| whole(part).is_some()) =>
                    {
                        (placed.bit_width.unwrap_or(0), None)
                    }
                    _ => continue,
                };
                let Some(source) = named(*value, ir) else {
                    continue;
                };
                let have = ir.values[value.0 as usize].bit_width;
                let Some(have) = have.filter(|have| *have > 0 && want > 0 && *have != want) else {
                    continue;
                };
                // Ranged numbers are subtypes of one type: their storage may
                // differ, and the value's range is what is checked.
                let is_number = |signal: &crate::ir::Signal| {
                    let layout = self.out.source_layouts.get(&signal.path);
                    signal.integer
                        || matches!(
                            layout.map(|layout| &layout.kind),
                            Some(LayoutKind::Scalar {
                                domain: ScalarDomain::Natural,
                                ..
                            })
                        )
                };
                let number = matches!(
                    ir.values[value.0 as usize].ty,
                    Some(crate::types::Ty::Integer | crate::types::Ty::Natural)
                ) || is_number(&self.out.signals[source.0 as usize]);
                let written = signal.map(|signal| &self.out.signals[signal.0 as usize]);
                if written.is_some_and(is_number) && number || !said.insert((*span, want, have)) {
                    continue;
                }
                let (what, at) = match written {
                    Some(written) => {
                        let owner = format!("{}.", self.out.procedural_items[item].path);
                        let name = written.path.strip_prefix(&owner).unwrap_or(&written.path);
                        (format!("`{name}` is"), *span)
                    }
                    None => ("this concatenation target is".to_string(), placed.span),
                };
                self.sink.emit(
                    crate::diag::Diagnostic::error(format!(
                        "width mismatch: {what} {want} bits but the assigned value is {have} bits"
                    ))
                    .with_code(crate::diag::codes::TYPE_MISMATCH)
                    .at(at)
                    .help(
                        "widths must match; use a conversion (`unsigned<N>(x)` / \
                         `resize(x, N)`) to change width",
                    ),
                );
            }
        }
    }

    /// What the items write, in their order.
    pub(super) fn written(&self) -> Vec<Written> {
        let mut written = Vec::new();
        for (&ctx, facts) in self.item_contexts.iter().zip(&self.item_facts) {
            for write in &facts.writes {
                let signal = &self.out.signals[write.signal.0 as usize];
                let (high, low) = write.bits;
                // Every activation writes it where it writes each of its
                // bits, or an element of them whichever the index names.
                let every = match write.exact {
                    true => &facts.always,
                    false => &facts.reached,
                };
                let certain = (every.get(&write.signal.0).into_iter().flatten())
                    .any(|&(h, l)| l <= low && high <= h);
                written.push(Written {
                    target: write.signal,
                    ctx,
                    always: !write.clocked && certain,
                    clocked: write.clocked,
                    part: match write.bits == (signal.width.max(1) - 1, 0) {
                        true => Vec::new(),
                        false => vec![write.bits],
                    },
                    span: Some(write.span),
                });
            }
        }
        written
    }
}
