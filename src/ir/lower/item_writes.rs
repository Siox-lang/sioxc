//! What the procedural items write, for the lints and the resolution.
//!
//! Every item is simulated as a process, so no driver of the design is one
//! of an item's writes. They are found from its process
//! ([`item_facts`](crate::ir::item_facts)) and read here beside the drivers
//! of the wiring.

use super::*;
use crate::ir::item_facts::ItemFacts;

/// One write of a signal as the lints read it: a driver's, a clocked
/// update's or a procedural item's.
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
        for (process, &item) in ir.processes.iter().zip(lowered) {
            all[item] = crate::ir::item_facts::item_facts(process, ir, &self.out);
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
    }

    /// What the procedural items write, in the order of the items.
    pub(super) fn item_written(&self) -> Vec<Written> {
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

    /// Every write of the design: its drivers, its clocked updates, and
    /// what the procedural items write.
    pub(super) fn written(&self) -> Vec<Written> {
        let drivers = self.hardware.drivers.iter().map(|driver| Written {
            target: driver.target,
            ctx: driver.ctx,
            always: driver.cond.is_none(),
            clocked: false,
            part: driver.part.clone(),
            span: driver.span,
        });
        let blocks = self.hardware.event_blocks.iter();
        let updates = blocks.flat_map(|block| {
            block.updates.iter().map(move |update| Written {
                target: update.target,
                ctx: block.ctx,
                always: false,
                clocked: true,
                part: update.part.clone(),
                span: update.span,
            })
        });
        let mut written: Vec<Written> = drivers.chain(updates).collect();
        written.extend(self.item_written());
        written
    }
}
