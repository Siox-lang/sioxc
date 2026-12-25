//! Queries, validation, and textual rendering of a design.

use std::collections::HashSet;

use super::*;

/// One source-level runtime indexing domain. Backends latch a one-based index
/// into [`Design::index_sites`] so the generated executable can report the
/// source location and the range without embedding compiler data in the LLVM
/// engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IndexSite {
    /// The access site, for the runtime failure report.
    pub span: crate::diag::Span,
    /// The declaration's written left bound.
    pub left: i64,
    /// The declaration's written right bound.
    pub right: i64,
    /// Whether a value of a ranged type is checked, not an index.
    pub value: bool,
}

impl Design {
    /// The arithmetic whose result can leave what its mathematical type
    /// holds: `integer` and `natural` `+ - * / %`, and conversions between
    /// `integer`, `natural` and `real`. (`real` arithmetic is IEEE-754, as
    /// VHDL's.) Unsigned operations are listed whatever their type, since a
    /// hardware `natural` is known only by its layout. Each source site
    /// appears once, in value order; a failure reports its index plus one.
    pub fn arithmetic_sites(&self) -> &[crate::diag::Span] {
        &self.arithmetic_site_table().0
    }

    /// The index plus one of the arithmetic site at `span`.
    pub fn arithmetic_site(&self, span: crate::diag::Span) -> Option<u32> {
        self.arithmetic_site_table().1.get(&span).copied()
    }

    fn arithmetic_site_table(&self) -> &(Vec<crate::diag::Span>, HashMap<crate::diag::Span, u32>) {
        self.arithmetic_sites.get_or_init(|| {
            use crate::ir::process::{
                ProcessBinaryOp as B, ProcessUnaryOp as U, ProcessValueKind as K,
            };
            let ir = &self.process_ir;
            let mut sites = Vec::new();
            let mut index = HashMap::new();
            for value in &ir.values {
                let checked = match &value.kind {
                    K::Binary { operation, .. } => matches!(
                        operation,
                        B::SignedDiv | B::SignedRem | B::Add | B::Sub | B::Mul | B::Div | B::Rem
                    ),
                    K::Unary {
                        operation:
                            U::RealToInteger
                            | U::IntegerToNatural
                            | U::NaturalToInteger
                            | U::Fits { .. }
                            | U::WordToNumber { .. }
                            | U::RealToNatural,
                        ..
                    } => true,
                    _ => false,
                } || crate::ir::overflow::integer_can_overflow(ir, value);
                if checked && !index.contains_key(&value.span) {
                    sites.push(value.span);
                    index.insert(value.span, sites.len() as u32);
                }
            }
            (sites, index)
        })
    }

    /// The assignment sites a dynamic range failure (spec 3.26) can be blamed
    /// on: the distinct source spans of the writes of a ranged signal, in
    /// lowering order, then of the writes and initialized declarations of ranged process locals.
    ///
    /// The runtime latches an index into this table plus one, so `0` keeps its
    /// meaning of "no site" and the report falls back to the signal's
    /// declaration. This one table is the contract between the value hardware
    /// latches and the source location the fixed runtime prints; consumers must
    /// not independently renumber it or failures after the first difference
    /// would be misattributed.
    pub fn range_sites(&self) -> Vec<crate::diag::Span> {
        fn process_place_signals(
            ir: &crate::ir::process::ProcessIr,
            value: crate::ir::process::ProcessValueId,
            signals: &mut Vec<SignalId>,
        ) {
            let Some(value) = ir.values.get(value.0 as usize) else {
                return;
            };
            match &value.kind {
                crate::ir::process::ProcessValueKind::Signal { signals: ids, .. } => {
                    signals.extend(ids.iter().copied());
                }
                // A Process storage write is external stimulus. It does reach
                // its input/inout bindings, but it is not an assignment in
                // the design being simulated. Keep site zero for those writes
                // so a range failure falls back to the affected port's
                // declaration instead of blaming the testbench stimulus.
                crate::ir::process::ProcessValueKind::Storage(_) => {}
                crate::ir::process::ProcessValueKind::Field { base, .. }
                | crate::ir::process::ProcessValueKind::Index { base, .. } => {
                    process_place_signals(ir, *base, signals);
                }
                crate::ir::process::ProcessValueKind::Concat(parts) => {
                    for part in parts {
                        process_place_signals(ir, *part, signals);
                    }
                }
                _ => {}
            }
        }

        let mut sites = Vec::new();
        let mut seen = HashSet::new();
        let mut add = |target: SignalId, span: Option<crate::diag::Span>| {
            let ranged = self
                .signals
                .get(target.0 as usize)
                .is_some_and(|s| s.range.is_some());
            if let (true, Some(span)) = (ranged, span) {
                if seen.insert(span) {
                    sites.push(span);
                }
            }
        };
        // Direct signal writes have a source site; storage-backed external
        // stimulus deliberately keeps site zero and therefore the signal
        // declaration fallback.
        for process in &self.process_ir.processes {
            for block in &process.blocks {
                for instruction in &block.instructions {
                    let (target, span) = match instruction {
                        crate::ir::process::ProcessInstruction::Assign { target, span, .. }
                        | crate::ir::process::ProcessInstruction::Schedule {
                            target, span, ..
                        } => (*target, *span),
                        crate::ir::process::ProcessInstruction::Declare { .. }
                        | crate::ir::process::ProcessInstruction::Runtime { .. } => continue,
                    };
                    let mut signals = Vec::new();
                    process_place_signals(&self.process_ir, target, &mut signals);
                    for signal in signals {
                        add(signal, Some(span));
                    }
                }
            }
        }
        // A write to a ranged local stops its process where it is made, so
        // the report names that write rather than the declaration.
        for process in &self.process_ir.processes {
            let ranged = |local: crate::ir::process::ProcessLocalId| {
                process
                    .locals
                    .get(local.0 as usize)
                    .and_then(|local| local.layout.as_ref())
                    .is_some_and(|layout| {
                        matches!(
                            layout.kind,
                            crate::ir::LayoutKind::Scalar {
                                value_range: Some(_),
                                ..
                            }
                        )
                    })
            };
            for block in &process.blocks {
                for instruction in &block.instructions {
                    let span = match instruction {
                        crate::ir::process::ProcessInstruction::Declare {
                            local,
                            initializer: Some(_),
                            span,
                        } if ranged(*local) => *span,
                        crate::ir::process::ProcessInstruction::Assign { target, span, .. } => {
                            match self
                                .process_ir
                                .values
                                .get(target.0 as usize)
                                .map(|value| &value.kind)
                            {
                                Some(crate::ir::process::ProcessValueKind::Local {
                                    process: owner,
                                    local,
                                }) if *owner == process.id && ranged(*local) => *span,
                                _ => continue,
                            }
                        }
                        _ => continue,
                    };
                    if seen.insert(span) {
                        sites.push(span);
                    }
                }
            }
        }
        sites
    }

    /// Runtime index domains referenced by this design, in stable lowering
    /// order. A checked index is commonly cloned into every arm of a flattened
    /// array mux/write; deduplication makes all those copies one diagnostic
    /// site and one runtime id.
    pub fn index_sites(&self) -> Vec<IndexSite> {
        let mut sites = Vec::new();
        let mut seen = HashSet::new();
        for value in &self.process_ir.values {
            if let crate::ir::process::ProcessValueKind::CheckedIndex {
                left,
                right,
                span,
                value,
                ..
            } = value.kind
            {
                let site = IndexSite {
                    span,
                    left,
                    right,
                    value,
                };
                if seen.insert(site) {
                    sites.push(site);
                }
            }
        }
        sites
    }

    /// Semantic width presented to backends for one flattened signal. When a
    /// persisted source layout exists it is the authority; hand-built IR used
    /// by backend tests remains valid without layout metadata.
    pub fn signal_width(&self, id: SignalId) -> Option<u32> {
        let signal = self.signals.get(id.0 as usize)?;
        match self.source_layouts.get(&signal.path) {
            Some(layout) => layout
                .bit_width()
                .and_then(|width| u32::try_from(width).ok())
                .or_else(|| (signal.width == 0).then_some(0)),
            None => Some(signal.width),
        }
    }

    /// Check the IR is well-formed enough for a backend to compile: signal
    /// ids in range, no `Unknown` (unlowered) expressions, concrete widths,
    /// and valid slice bounds. Returns a list of problems — empty means the
    /// design is safe to hand to codegen. Pure; callers decide how to react.
    pub fn validate(&self) -> Vec<String> {
        let n = self.signals.len() as u32;
        let mut issues = Vec::new();

        for (id, table) in self.lookup_tables.iter().enumerate() {
            if table.values.is_empty() {
                issues.push(format!("lookup table {id} is empty"));
            }
            if !(1..=64).contains(&table.element_width) {
                issues.push(format!(
                    "lookup table {id} has invalid element width {}",
                    table.element_width
                ));
            } else {
                let mask = if table.element_width == 64 {
                    u64::MAX
                } else {
                    (1u64 << table.element_width) - 1
                };
                if table.values.iter().any(|value| value & !mask != 0) {
                    issues.push(format!(
                        "lookup table {id} contains a value wider than {} bits",
                        table.element_width
                    ));
                }
            }
        }

        // Only a signal a process names needs a width: a `let` that binds an
        // instance has none.
        let mut referenced = HashSet::new();
        for value in &self.process_ir.values {
            if let ProcessValueKind::Signal { signals, .. } = &value.kind {
                referenced.extend(signals.iter().copied());
            }
        }
        for (i, s) in self.signals.iter().enumerate() {
            if s.width == 0 && referenced.contains(&SignalId(i as u32)) {
                issues.push(format!("signal `{}` has unknown width (0)", s.path));
            }
            let Some(layout) = self.source_layouts.get(&s.path) else {
                continue;
            };
            if matches!(
                &layout.kind,
                LayoutKind::Struct { .. } | LayoutKind::Array { .. }
            ) {
                issues.push(format!(
                    "signal `{}` still has an aggregate source layout instead of a flattened leaf",
                    s.path
                ));
                continue;
            }
            match layout
                .bit_width()
                .and_then(|width| u32::try_from(width).ok())
            {
                Some(width) if width != s.width => issues.push(format!(
                    "signal `{}` width {} disagrees with its source layout width {width}",
                    s.path, s.width
                )),
                None if s.width != 0 => issues.push(format!(
                    "signal `{}` has no concrete width in its source layout",
                    s.path
                )),
                _ => {}
            }
        }
        issues.extend(self.process_ir.validate(n));
        for (index, value) in self.process_ir.values.iter().enumerate() {
            if let ProcessValueKind::TableLookup { table, .. } = value.kind {
                if table.0 >= self.lookup_tables.len() {
                    issues.push(format!(
                        "process value {:?} references invalid lookup table {}",
                        ProcessValueId(index as u32),
                        table.0
                    ));
                }
            }
        }
        issues
    }

    /// Render normalized IR (backs `siox ir`).
    pub fn to_ir_string(&self) -> String {
        let mut out = String::new();
        for (id, table) in self.lookup_tables.iter().enumerate() {
            let values = table
                .values
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "lookup#{id} : {} = [{values}]\n",
                table.element_width
            ));
        }
        for s in &self.signals {
            let w = if s.width == 0 {
                "?".to_string()
            } else {
                s.width.to_string()
            };
            out.push_str(&format!("signal {} : {w}\n", s.path));
        }
        out.push_str(&self.process_ir.to_ir_string());
        out
    }
}
