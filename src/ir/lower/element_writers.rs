//! Several writers of one packed signal, each of elements of its own.
//!
//! Each element of a vector has its own driver (VHDL's longest static prefix):
//! `y[0] = a;` and `y[1] = b;`, two processes that clock an element each, or
//! an instance per element do not conflict. The elements share a signal, so
//! their writes are combined here into one driver or one event block.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Adds the bits `hi..=lo` to `ranges`, which stay disjoint and joined.
pub(super) fn add_bits(ranges: &mut Vec<(u32, u32)>, (mut hi, mut lo): (u32, u32)) {
    ranges.retain(|&(h, l)| {
        let touches = l <= hi.saturating_add(1) && lo <= h.saturating_add(1);
        if touches {
            (hi, lo) = (hi.max(h), lo.min(l));
        }
        !touches
    });
    ranges.push((hi, lo));
}

/// The bits a context writes, clocked or not.
type Writers = BTreeMap<(u32, bool), Vec<(u32, u32)>>;

/// Whether no two writers write the same bit.
fn separate(writers: &Writers) -> bool {
    let mut ranges: Vec<_> = writers.values().flatten().collect();
    ranges.sort_unstable_by_key(|range| range.1);
    ranges.windows(2).all(|pair| pair[0].0 < pair[1].1)
}

impl<'a> Lowering<'a> {
    /// Combine the writers of separate elements of each signal. Writers that
    /// overlap stay apart, to be resolved or reported.
    pub(super) fn combine_element_writers(&mut self) {
        let mut signals: BTreeMap<u32, Writers> = BTreeMap::new();
        let mut record = |target: SignalId, ctx: u32, clocked: bool, part: &[(u32, u32)]| {
            let bits = signals
                .entry(target.0)
                .or_default()
                .entry((ctx, clocked))
                .or_default();
            let part = if part.is_empty() {
                &[(u32::MAX, 0)]
            } else {
                part
            };
            for &range in part {
                add_bits(bits, range);
            }
        };
        for driver in &self.hardware.drivers {
            record(driver.target, driver.ctx, false, &driver.part);
        }
        for block in &self.hardware.event_blocks {
            for update in &block.updates {
                record(update.target, block.ctx, true, &update.part);
            }
        }
        for (signal, writers) in signals {
            if writers.len() > 1 && separate(&writers) {
                self.combine_writers(SignalId(signal), &writers);
            }
        }
    }

    /// The elements more than one context writes, by name, and those contexts.
    /// A signal written as a whole goes by its own name.
    pub(super) fn contested_elements(
        &self,
        signal: SignalId,
        writers: &BTreeMap<u32, Vec<(u32, u32)>>,
    ) -> Vec<(String, BTreeSet<u32>)> {
        let path = &self.out.signals[signal.0 as usize].path;
        let top = self.out.signals[signal.0 as usize].width.max(1) - 1;
        let parts = |ctx: &u32| match writers[ctx].as_slice() {
            [] => vec![(top, 0)],
            parts => (parts.iter()).map(|&(hi, lo)| (hi.min(top), lo)).collect(),
        };
        // Between two of these, the same contexts write every bit.
        let starts: BTreeSet<u32> = (writers.keys())
            .flat_map(|ctx| parts(ctx).into_iter().flat_map(|(hi, lo)| [lo, hi + 1]))
            .collect();
        let starts: Vec<u32> = starts.into_iter().collect();
        let mut contested: Vec<(u32, u32, BTreeSet<u32>)> = Vec::new();
        for bounds in starts.windows(2) {
            let (lo, hi) = (bounds[0], bounds[1] - 1);
            let here: BTreeSet<u32> = (writers.keys().copied())
                .filter(|ctx| parts(ctx).iter().any(|&(h, l)| l <= lo && hi <= h))
                .collect();
            match contested.last_mut() {
                _ if here.len() < 2 => {}
                Some(last) if last.0 + 1 == lo && last.2 == here => last.0 = hi,
                _ => contested.push((hi, lo, here)),
            }
        }
        let range = match self.out.source_layouts.get(path).map(|layout| &layout.kind) {
            Some(LayoutKind::Packed { range, .. }) => *range,
            _ => None,
        };
        let name = |hi: u32, lo: u32| match range {
            _ if (hi, lo) == (top, 0) => path.clone(),
            Some(range) if hi == lo => format!("{path}[{}]", range.label_at(lo)),
            Some(range) => format!("{path}[{}..{}]", range.label_at(hi), range.label_at(lo)),
            None => path.clone(),
        };
        (contested.into_iter())
            .map(|(hi, lo, contexts)| (name(hi, lo), contexts))
            .collect()
    }

    fn combine_writers(&mut self, signal: SignalId, writers: &Writers) {
        let span = self.out.signals[signal.0 as usize].declaration_span;
        self.cur_ctx += 1;
        let ctx = self.cur_ctx;
        let owner = (writers.keys())
            .find_map(|(ctx, _)| self.hardware.context_paths.get(ctx))
            .cloned();
        if let Some(owner) = owner {
            self.hardware.context_paths.insert(ctx, owner);
        }
        let mut labels: Vec<String> = (writers.keys())
            .filter_map(|(ctx, _)| self.out.process_labels.get(ctx).cloned())
            .collect();
        labels.sort();
        labels.dedup();
        if !labels.is_empty() {
            self.out.resolved_process_labels.insert(signal.0, labels);
        }

        // What each writer leaves behind, in source order: the guard, the next
        // value and its companion. A later one is complete over the earlier
        // ones of its context.
        type Write = (Option<Expr>, Expr, Option<Expr>);
        let mut writes: BTreeMap<(u32, bool), Vec<Write>> = BTreeMap::new();
        self.hardware.drivers.retain(|driver| {
            let keep = driver.target != signal;
            if !keep {
                writes.entry((driver.ctx, false)).or_default().push((
                    driver.cond.clone(),
                    driver.expr.clone(),
                    driver.meta.clone(),
                ));
            }
            keep
        });
        let mut blocks = std::mem::take(&mut self.hardware.event_blocks);
        let mut events: Vec<Expr> = Vec::new();
        for block in &blocks {
            if block.updates.iter().any(|update| update.target == signal)
                && !events
                    .iter()
                    .any(|event| same_value(event, &block.condition))
            {
                events.push(block.condition.clone());
            }
        }
        for block in &mut blocks {
            block.updates.retain(|update| {
                let keep = update.target != signal;
                if !keep {
                    // With one event for all of them it is the block's own.
                    let guard = match (&update.cond, events.len()) {
                        (guard, 1) => guard.clone(),
                        (Some(guard), _) => Some(self.source_binary(
                            BinOp::And,
                            &block.condition,
                            guard,
                            update.span.unwrap_or(span),
                        )),
                        (None, _) => Some(block.condition.clone()),
                    };
                    writes.entry((block.ctx, true)).or_default().push((
                        guard,
                        update.expr.clone(),
                        update.meta.clone(),
                    ));
                }
                keep
            });
        }
        blocks.retain(|block| !block.updates.is_empty());
        self.hardware.event_blocks = blocks;

        self.arm_meta_temps(ctx, span, None);
        let current = || {
            let companion = self.out.meta_of.get(&signal.0);
            (
                Expr::Current(signal),
                companion.map_or(Expr::Const(0), |&id| Expr::Current(SignalId(id))),
            )
        };
        let combine = |clocked: bool, base: (Expr, Expr)| {
            let mut whole = base;
            for (key, parts) in writers.iter().filter(|(key, _)| key.1 == clocked) {
                let seed = if clocked {
                    current()
                } else {
                    self.unwritten_planes(signal)
                };
                let written = writes[key].iter().fold(seed, |before, write| {
                    self.written_planes(signal, write, &before, span)
                });
                for &(hi, lo) in parts {
                    whole = self.merge_planes(signal, whole, &written, (hi, lo), span);
                }
            }
            whole
        };
        let has = |clocked: bool| writers.keys().any(|key| key.1 == clocked);
        // Beside a clocked writer, a continuous one holds the elements that
        // are the clock's.
        let parts = |clocked: bool| {
            (writers.iter())
                .filter(move |(key, _)| key.1 == clocked)
                .flat_map(|(_, parts)| parts.iter().copied())
        };
        let driver = has(false).then(|| {
            let base = parts(true).fold(self.unwritten_planes(signal), |base, bits| {
                self.merge_planes(signal, base, &self.held_planes(signal), bits, span)
            });
            combine(false, base)
        });
        let update = has(true).then(|| combine(true, current()));
        let planes = self.out.meta_of.contains_key(&signal.0);
        let condition = events
            .into_iter()
            .reduce(|any, event| self.source_binary(BinOp::Or, &any, &event, span));
        self.flush_meta_temps();
        let mut part = Vec::new();
        parts(false).for_each(|bits| add_bits(&mut part, bits));
        if let Some((expr, meta)) = driver {
            self.hardware.drivers.push(Driver {
                target: signal,
                cond: None,
                expr,
                meta: planes.then_some(meta),
                ctx,
                span: None,
                part,
            });
        }
        if let (Some((expr, meta)), Some(condition)) = (update, condition) {
            self.hardware.event_blocks.push(EventBlock {
                condition,
                updates: vec![NextUpdate {
                    target: signal,
                    cond: None,
                    expr,
                    meta: planes.then_some(meta),
                    span: None,
                    part: Vec::new(),
                }],
                ctx,
            });
        }
    }

    /// `signal`'s value and companion after one write.
    fn written_planes(
        &self,
        signal: SignalId,
        (guard, expr, meta): &(Option<Expr>, Expr, Option<Expr>),
        before: &(Expr, Expr),
        span: crate::diag::Span,
    ) -> (Expr, Expr) {
        let meta = if self.out.meta_of.contains_key(&signal.0) {
            let derived = || {
                let width = self.out.signals[signal.0 as usize].width;
                self.lower_meta_ir(expr, width, &mut self.meta_temps.borrow_mut())
            };
            meta.clone().or_else(derived).unwrap_or(Expr::Const(0))
        } else {
            Expr::Const(0)
        };
        match guard {
            None => (expr.clone(), meta),
            Some(guard) => (
                self.source_select(guard, expr, &before.0, span),
                self.source_select(guard, &meta, &before.1, span),
            ),
        }
    }

    /// `base` with the elements `hi..=lo` of `written`.
    fn merge_planes(
        &self,
        signal: SignalId,
        base: (Expr, Expr),
        written: &(Expr, Expr),
        (hi, lo): (u32, u32),
        span: crate::diag::Span,
    ) -> (Expr, Expr) {
        let width = self.out.signals[signal.0 as usize].width;
        let part = self.written_part(&written.0, hi, lo, span);
        let value = self.merge_slice(base.0, hi, lo, part, width, span);
        if !self.out.meta_of.contains_key(&signal.0) {
            return (value, base.1);
        }
        let (hi, lo) = (hi * 4 + 3, lo * 4);
        let part = self.written_part(&written.1, hi, lo, span);
        let meta = self.merge_slice(base.1, hi, lo, part, width * 4, span);
        (value, meta)
    }

    /// The bits `hi..=lo` of `value`: what was written there, where that is
    /// known.
    fn written_part(&self, value: &Expr, hi: u32, lo: u32, span: crate::diag::Span) -> Expr {
        let mut value = value.clone();
        while let Expr::Canonical { value: id, .. } = &value {
            let Some(merge) = self.source_values.borrow().slice_merges.get(id).cloned() else {
                break;
            };
            if (merge.hi, merge.lo) == (hi, lo) {
                return merge.value;
            }
            if merge.lo <= hi && lo <= merge.hi {
                break;
            }
            value = merge.base;
        }
        (self.source_values.borrow_mut()).raw_slice(&value, hi, lo, span)
    }
}

fn same_value(left: &Expr, right: &Expr) -> bool {
    matches!(
        (left, right),
        (Expr::Canonical { value: left, .. }, Expr::Canonical { value: right, .. }) if left == right
    )
}
