//! Several writers of one packed signal, each of elements of its own.
//!
//! Each element of a vector has its own driver (VHDL's longest static prefix):
//! `y[0] = a;` and `y[1] = b;`, two processes that clock an element each, or
//! an instance per element do not conflict: only what writes the same bits does.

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

impl<'a> Lowering<'a> {
    /// The elements more than one context writes, by name, and those contexts.
    /// A signal written as a whole goes by its own name.
    pub(super) fn contested_elements(
        &self,
        signal: SignalId,
        writers: &BTreeMap<u32, Vec<(u32, u32)>>,
    ) -> Vec<(String, BTreeSet<u32>)> {
        let top = self.out.signals[signal.0 as usize].width.max(1) - 1;
        let parts = |ctx: &u32| match writers[ctx].as_slice() {
            [] => vec![(top, 0)],
            parts => (parts.iter()).map(|&(hi, lo)| (hi.min(top), lo)).collect(),
        };
        // The contexts with a part that starts at a bit, and with one that ends
        // before it. Between two of these bits, the same ones write every bit.
        let mut bounds: BTreeMap<u32, [Vec<u32>; 2]> = BTreeMap::new();
        for &ctx in writers.keys() {
            for (hi, lo) in parts(&ctx) {
                bounds.entry(lo).or_default()[0].push(ctx);
                bounds.entry(hi + 1).or_default()[1].push(ctx);
            }
        }
        let mut contested: Vec<(u32, u32, BTreeSet<u32>)> = Vec::new();
        // How many parts of each context have the bits from here on.
        let mut here: BTreeMap<u32, u32> = BTreeMap::new();
        let ends: Vec<u32> = bounds.keys().skip(1).map(|next| next - 1).collect();
        for ((lo, [starting, ended]), hi) in bounds.into_iter().zip(ends) {
            for ctx in starting {
                *here.entry(ctx).or_default() += 1;
            }
            for ctx in ended {
                let parts = here.entry(ctx).or_default();
                *parts -= 1;
                if *parts == 0 {
                    here.remove(&ctx);
                }
            }
            if here.len() < 2 {
                continue;
            }
            let writing = || here.keys().copied();
            match contested.last_mut() {
                Some(last) if last.0 + 1 == lo && writing().eq(last.2.iter().copied()) => {
                    last.0 = hi;
                }
                _ => contested.push((hi, lo, writing().collect())),
            }
        }
        // A vector in an element has its codes apart from its value: once.
        let mut named: Vec<(String, BTreeSet<u32>)> = Vec::new();
        for (hi, lo, contexts) in contested {
            let element = (self.element_name(signal, hi, lo), contexts);
            if !named.contains(&element) {
                named.push(element);
            }
        }
        named
    }

    /// What the source calls the elements of `signal` in the bits `hi..=lo`.
    pub(super) fn element_name(&self, signal: SignalId, hi: u32, lo: u32) -> String {
        let signal = &self.out.signals[signal.0 as usize];
        let path = &signal.path;
        let (range, field) = match self.out.source_layouts.get(path).map(|layout| &layout.kind) {
            Some(LayoutKind::Packed { range, field, .. }) => (*range, *field),
            _ => (None, 1),
        };
        match (range, hi / field, lo / field) {
            _ if (hi, lo) == (signal.width.max(1) - 1, 0) => path.clone(),
            (Some(range), hi, lo) if hi == lo => format!("{path}[{}]", range.label_of_bit(lo)),
            (Some(range), hi, lo) => {
                format!(
                    "{path}[{}..{}]",
                    range.label_of_bit(hi),
                    range.label_of_bit(lo)
                )
            }
            (None, ..) => path.clone(),
        }
    }
}
