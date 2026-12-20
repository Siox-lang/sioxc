//! Semantic lints and lowering diagnostics that require finished design facts.

use super::*;

/// What a deferred item writes: the signals it drives, those its clocked
/// part updates, and the bits it drives of those it drives only part of.
pub(super) type ProceduralWrites = (
    Vec<SignalId>,
    Vec<SignalId>,
    Vec<(SignalId, Vec<(u32, u32)>)>,
);

impl<'a> Lowering<'a> {
    /// Combinational-loop lint (W-P010): a combinational signal whose value
    /// depends on itself through only combinational drivers is a zero-delay
    /// cycle with no register to break it — it has no well-defined settled
    /// value (the engines stop it at an arbitrary point). Event-block
    /// (sequential) targets break a cycle, so only comb→comb edges count.
    pub(super) fn lint_combinational_loops(&mut self) {
        use std::collections::{BTreeSet, HashMap, HashSet};
        // Signals driven combinationally, and for each its comb dependencies
        // (reads that are themselves combinational targets).
        let comb_targets: HashSet<u32> = self
            .hardware
            .drivers
            .iter()
            .map(|write| write.target.0)
            .collect();
        let parts = self.partly_driven();
        let mut deps: HashMap<u32, Vec<u32>> = HashMap::new();
        for write in &self.hardware.drivers {
            let mut reads = Vec::new();
            for value in write.cond.iter().chain([&write.expr]) {
                self.continuous_reads(value, &parts, &mut reads);
            }
            reads.retain(|read| comb_targets.contains(read));
            deps.entry(write.target.0).or_default().extend(reads);
        }
        // A signal on a cycle can reach itself. Report each such signal once.
        let reaches_self = |start: u32| -> bool {
            let mut stack = deps.get(&start).cloned().unwrap_or_default();
            let mut seen: HashSet<u32> = HashSet::new();
            while let Some(n) = stack.pop() {
                if n == start {
                    return true;
                }
                if seen.insert(n) {
                    if let Some(next) = deps.get(&n) {
                        stack.extend(next.iter().copied());
                    }
                }
            }
            false
        };
        let mut looped: BTreeSet<u32> = BTreeSet::new();
        for &t in &comb_targets {
            if reaches_self(t) {
                looped.insert(self.element_of.get(&t).copied().unwrap_or(t));
            }
        }
        for t in looped {
            let signal = &self.out.signals[t as usize];
            let path = signal.path.clone();
            self.sink.emit(
                crate::diag::Diagnostic::warning(format!(
                    "`{path}` is in a combinational loop — its value depends on itself \
                     with no register in the path, so it has no settled value"
                ))
                .with_code(crate::diag::codes::COMBINATIONAL_LOOP)
                .at(signal.declaration_span)
                .help("break the loop with a clocked register, or an unconditional default"),
            );
        }
    }

    /// The combinational-loop lint (W-P010) for loops through what the
    /// procedural items lowered to, which the design does not run as
    /// drivers. They are judged element by element: a write depends on the
    /// writes of the bits it reads, so `x[i] = x[i - 1] xor a[i]` is a
    /// chain, not a loop, as the drivers' separated elements are.
    pub(super) fn lint_procedural_loops(&mut self) {
        use std::collections::{BTreeSet, HashSet};
        if self.deferred.drivers.is_empty() {
            return;
        }
        // The design's drivers, with combined elements apart and without
        // the stand-ins for procedural items, then the items' own.
        let standing = |driver: &&Driver| {
            !self.standin_contexts.contains(&driver.ctx)
                && !self.combined_contexts.contains(&driver.ctx)
        };
        let mut drivers: Vec<&Driver> = (self.hardware.drivers.iter())
            .chain(&self.combined.drivers)
            .filter(standing)
            .collect();
        let live = drivers.len();
        drivers.extend(&self.deferred.drivers);
        let width = |signal: u32| self.out.signals[signal as usize].width.max(1);
        let writes: Vec<(u32, Vec<(u32, u32)>)> = (drivers.iter())
            .map(|driver| {
                let bits = match driver.part.as_slice() {
                    [] => vec![(width(driver.target.0) - 1, 0)],
                    part => part.to_vec(),
                };
                (driver.target.0, bits)
            })
            .collect();
        let mut writers: HashMap<u32, Vec<usize>> = HashMap::new();
        for (index, (target, _)) in writes.iter().enumerate() {
            writers.entry(*target).or_default().push(index);
        }
        // What each write reads continuously, by bits: not what a signal
        // holds, and not an event's history.
        let arena = self.source_values.borrow();
        let reads = |driver: &Driver| {
            let mut parts = Vec::new();
            let mut pending: Vec<ProcessValueId> = (driver.cond.iter())
                .chain([&driver.expr])
                .map(element_order::canonical)
                .collect();
            let mut seen = HashSet::new();
            while let Some(id) = pending.pop() {
                if arena.holds.contains(&id) || !seen.insert(id) {
                    continue;
                }
                if let Some(part) = element_order::signal_part(&arena.ir, id) {
                    parts.push(part);
                    continue;
                }
                let kind = &arena.ir.values[id.0 as usize].kind;
                if let ProcessValueKind::Signal {
                    signals,
                    state: ProcessSignalState::Current,
                } = kind
                {
                    parts.extend(signals.iter().map(|s| (s.0, width(s.0) - 1, 0)));
                }
                for_each_process_value_dependency(kind, |child| pending.push(child));
            }
            parts
        };
        let edges: Vec<Vec<usize>> = (drivers.iter())
            .map(|driver| {
                let mut next = BTreeSet::new();
                for (signal, hi, lo) in reads(driver) {
                    for &writer in writers.get(&signal).into_iter().flatten() {
                        if (writes[writer].1.iter()).any(|&(h, l)| l <= hi && lo <= h) {
                            next.insert(writer);
                        }
                    }
                }
                next.into_iter().collect()
            })
            .collect();
        drop(arena);
        // A write on a cycle reaches itself; one through a procedural item's
        // writes is this lint's to report.
        let reaches_self = |start: usize| {
            let (mut stack, mut seen) = (edges[start].clone(), HashSet::new());
            while let Some(at) = stack.pop() {
                if at == start {
                    return true;
                }
                if seen.insert(at) {
                    stack.extend(&edges[at]);
                }
            }
            false
        };
        let mut looped = BTreeSet::new();
        for (index, (target, _)) in writes.iter().enumerate().skip(live) {
            if reaches_self(index) {
                looped.insert(self.element_of.get(target).copied().unwrap_or(*target));
            }
        }
        for signal in looped {
            let signal = &self.out.signals[signal as usize];
            let path = signal.path.clone();
            self.sink.emit(
                crate::diag::Diagnostic::warning(format!(
                    "`{path}` is in a combinational loop — its value depends on itself \
                     with no register in the path, so it has no settled value"
                ))
                .with_code(crate::diag::codes::COMBINATIONAL_LOOP)
                .at(signal.declaration_span)
                .help("break the loop with a clocked register, or an unconditional default"),
            );
        }
    }

    /// Undriven-output lint (W-P011): a plain `out` port (non-bus, non-`inout`,
    /// non-extern) with no combinational driver and no event-block update is
    /// never driven inside its entity — its value is stuck at the reset default.
    pub(super) fn lint_undriven_outputs(&mut self) {
        let mut driven: std::collections::HashSet<u32> = self.procedural_driven.clone();
        for d in &self.hardware.drivers {
            driven.insert(d.target.0);
        }
        for eb in &self.hardware.event_blocks {
            for u in &eb.updates {
                driven.insert(u.target.0);
            }
        }
        let ports = std::mem::take(&mut self.plain_out_ports);
        let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for sig in ports {
            if !seen.insert(sig.0) || driven.contains(&sig.0) {
                continue;
            }
            let path = self.out.signals[sig.0 as usize].path.clone();
            self.warn_undriven(sig, &path, true);
        }
        // Internal value-less `let` signals that are never driven — a forgotten
        // assignment (they read `0` forever).
        let lets = std::mem::take(&mut self.undriven_lets);
        for sig in lets {
            if !seen.insert(sig.0) || driven.contains(&sig.0) {
                continue;
            }
            // An entity method's default holder (`m#none#x`) is never driven
            // by design: it carries the type's default. `#` cannot be written
            // in source, so no user signal is exempted.
            if self.out.signals[sig.0 as usize].path.contains("#none#")
                || self.unbuilt.contains(&sig.0)
            {
                continue;
            }
            let path = self.out.signals[sig.0 as usize].path.clone();
            self.warn_undriven(sig, &path, false);
        }
    }

    /// Unused-signal lint (W-P003): an internal component local that no
    /// combinational or sequential process reads contributes no observable
    /// behavior. Root locals are excluded because an external harness
    /// reads them outside the hardware IR.
    pub(super) fn lint_unused_signals(&mut self) {
        let mut reads = Vec::new();
        for write in &self.hardware.drivers {
            if let Some(condition) = &write.cond {
                read_set(condition, &mut reads);
            }
            read_set(&write.expr, &mut reads);
        }
        for event in &self.hardware.event_blocks {
            read_set(&event.condition, &mut reads);
            for write in &event.updates {
                if let Some(condition) = &write.cond {
                    read_set(condition, &mut reads);
                }
                read_set(&write.expr, &mut reads);
            }
        }
        let read: std::collections::HashSet<u32> = reads.into_iter().map(|id| id.0).collect();
        let driven: std::collections::HashSet<u32> = self
            .hardware
            .drivers
            .iter()
            .map(|driver| driver.target.0)
            .chain(
                self.hardware
                    .event_blocks
                    .iter()
                    .flat_map(|block| block.updates.iter().map(|update| update.target.0)),
            )
            .collect();
        let mut seen = std::collections::HashSet::new();
        for signal in std::mem::take(&mut self.unused_lets) {
            if !seen.insert(signal.0) || read.contains(&signal.0) || !driven.contains(&signal.0) {
                continue;
            }
            let signal = &self.out.signals[signal.0 as usize];
            let path = signal.path.clone();
            self.sink.emit(
                crate::diag::Diagnostic::warning(format!("signal `{path}` is never read"))
                    .with_code(crate::diag::codes::UNUSED_SIGNAL)
                    .at(signal.declaration_span)
                    .help("remove it, or use its value in observable logic"),
            );
        }
    }

    /// Possible-latch lint (W-P002): a *combinational* signal that is only ever
    /// assigned under a condition keeps its previous value when no condition
    /// holds — an inferred latch. We flag the clean case: a single driver
    /// context whose drivers are all conditional. Event-block (sequential)
    /// signals hold by design, and multi-context signals go through `Resolve`,
    /// so both are excluded to avoid false positives.
    pub(super) fn lint_possible_latches(&mut self) {
        use std::collections::{BTreeMap, BTreeSet};
        let elementwise = self.lint_elements();
        // Sequential state: any signal a clocked block updates.
        let mut sequential: BTreeSet<u32> = BTreeSet::new();
        for eb in &self.hardware.event_blocks {
            for u in &eb.updates {
                sequential.insert(u.target.0);
            }
        }
        // Per signal: its driver contexts, and whether any driver is a default.
        let mut ctxs: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let mut has_default: BTreeMap<u32, bool> = BTreeMap::new();
        for d in &self.hardware.drivers {
            ctxs.entry(d.target.0).or_default().insert(d.ctx);
            let e = has_default.entry(d.target.0).or_insert(false);
            *e |= d.cond.is_none();
        }
        for (t, default) in &has_default {
            if *default
                || sequential.contains(t)
                || ctxs[t].len() > 1
                || self.lint_defaulted.contains(t)
                || elementwise.contains(t)
            {
                continue;
            }
            let path = self.out.signals[*t as usize].path.clone();
            self.warn_latch(SignalId(*t), &path);
        }
    }

    /// Both lints above for arrays written in parts: each element that is
    /// never driven, or only under a condition, as if it were a signal of its
    /// own. Returns the arrays.
    fn lint_elements(&mut self) -> std::collections::BTreeSet<u32> {
        use std::collections::BTreeMap;
        #[derive(Clone, Default)]
        struct Writers {
            context: Option<u32>,
            several: bool,
            defaulted: bool,
            clocked: bool,
        }
        let drivers = self.hardware.drivers.iter();
        let blocks = self.hardware.event_blocks.iter();
        let writes: Vec<_> = drivers
            .map(|d| (d.target, d.ctx, d.cond.is_none(), false, &d.part))
            .chain(blocks.flat_map(|block| {
                let updates = block.updates.iter();
                updates.map(move |u| (u.target, block.ctx, false, true, &u.part))
            }))
            .collect();
        let mut arrays: BTreeMap<u32, Vec<Writers>> = BTreeMap::new();
        for (target, .., part) in &writes {
            let signal = &self.out.signals[target.0 as usize];
            let layout = self.out.source_layouts.get(&signal.path);
            if let Some(layout) = layout.filter(|l| !part.is_empty() && l.is_packed_array()) {
                let count = (signal.width / layout.field()) as usize;
                let elements = arrays.entry(target.0);
                elements.or_insert_with(|| vec![Writers::default(); count]);
            }
        }
        for (target, ctx, default, clocked, part) in writes {
            let Some(elements) = arrays.get_mut(&target.0) else {
                continue;
            };
            let field = self.signal_field(target);
            let whole = [(elements.len() as u32 * field - 1, 0)];
            let part = if part.is_empty() { &whole } else { &part[..] };
            for &(hi, lo) in part {
                for element in &mut elements[(lo / field) as usize..=(hi / field) as usize] {
                    element.several |= *element.context.get_or_insert(ctx) != ctx;
                    element.defaulted |= default;
                    element.clocked |= clocked;
                }
            }
        }
        for (&target, elements) in &arrays {
            let signal = SignalId(target);
            let field = self.signal_field(signal);
            // Neighbours with the same fault make one warning, from the first
            // element on.
            let runs = |faulty: &dyn Fn(&Writers) -> bool| {
                let mut runs: Vec<(u32, u32)> = Vec::new();
                let count = elements.len() as u32;
                for (at, _) in (0..count).zip(elements).rev().filter(|(_, e)| faulty(e)) {
                    match runs.last_mut() {
                        Some((_, lo)) if *lo == at + 1 => *lo = at,
                        _ => runs.push((at, at)),
                    }
                }
                let bits = |(hi, lo): (u32, u32)| (hi * field + field - 1, lo * field);
                runs.into_iter().map(bits).collect::<Vec<_>>()
            };
            let latches =
                runs(&|e| e.context.is_some() && !e.several && !e.defaulted && !e.clocked);
            let undriven = runs(&|e| e.context.is_none());
            if !self.lint_defaulted.contains(&target) {
                for (hi, lo) in latches {
                    let name = self.element_name(signal, hi, lo);
                    self.warn_latch(signal, &name);
                }
            }
            let port = self.plain_out_ports.contains(&signal);
            let expected = port || self.undriven_lets.contains(&signal);
            if expected
                && !self.procedural_driven.contains(&target)
                && !self.unbuilt.contains(&target)
            {
                for (hi, lo) in undriven {
                    let name = self.element_name(signal, hi, lo);
                    self.warn_undriven(signal, &name, port);
                }
            }
        }
        arrays.into_keys().collect()
    }

    fn warn_latch(&mut self, signal: SignalId, name: &str) {
        self.sink.emit(
            crate::diag::Diagnostic::warning(format!(
                "`{name}` is only assigned under a condition, so it holds its \
                 previous value otherwise (inferred latch)"
            ))
            .with_code(crate::diag::codes::POSSIBLE_LATCH)
            .at(self.out.signals[signal.0 as usize].declaration_span)
            .help("give it an unconditional default assignment"),
        );
    }

    fn warn_undriven(&mut self, signal: SignalId, name: &str, port: bool) {
        let (what, help) = if port {
            (
                "output port",
                "drive it inside the entity, or make it an `in`/`inout` port",
            )
        } else {
            (
                "signal",
                "assign it, give it an initial value, or remove it",
            )
        };
        self.sink.emit(
            crate::diag::Diagnostic::warning(format!("{what} `{name}` is never driven"))
                .with_code(crate::diag::codes::UNDRIVEN_OUTPUT)
                .at(self.out.signals[signal.0 as usize].declaration_span)
                .help(help),
        );
    }

    /// Report value names that matched no signal, constant or parameter.
    /// Resolution leaves plain value identifiers alone by design, so this is
    /// the first stage with the whole picture — and it used to drop them into
    /// an `Unknown` that made `check` pass and a build fail with a driver
    /// index instead of the name.
    pub(super) fn report_unresolved_names(&mut self) {
        let mut names = std::mem::take(&mut *self.unresolved_names.borrow_mut());
        names.sort_by_key(|(name, span)| (span.start, name.clone()));
        names.dedup();
        names.retain(|(name, _)| !self.unfolded_constants.contains(name));
        for (name, span) in names {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!("no value named `{name}` is in scope"))
                    .with_code(crate::diag::codes::UNKNOWN_NAME)
                    .at(span)
                    .help(
                        "a value has to be a port, a `let` signal or local, a \
                         constant, or a parameter of the enclosing entity",
                    ),
            );
        }
    }

    /// Report a reference to an in-range instance-array slot that concrete
    /// generate elaboration omitted. This is distinct from an out-of-bounds
    /// index: the slot belongs to the declaration, but no child instance (and
    /// therefore no port signals) exists for this parameter set.
    pub(super) fn report_unelaborated_instance_uses(&mut self) {
        let mut uses = std::mem::take(&mut *self.unelaborated_instance_uses.borrow_mut());
        uses.sort_by_key(|use_| {
            (
                use_.use_span.file.0,
                use_.use_span.start,
                use_.slot.clone(),
                use_.parent_path.clone(),
            )
        });
        uses.dedup_by(|left, right| {
            left.use_span == right.use_span
                && left.slot == right.slot
                && left.parent_path == right.parent_path
        });
        for use_ in uses {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "instance `{}` was not elaborated in `{}`",
                    use_.slot, use_.parent_path
                ))
                .with_code(crate::diag::codes::INSTANCE_NOT_ELABORATED)
                .at(use_.use_span)
                .label(
                    use_.declaration_span,
                    format!("instance array `{}` declared here", use_.slot_root()),
                )
                .help(
                    "this slot was omitted by the active generate conditions; \
                     guard the reference with the same condition, or construct \
                     the slot for this parameter set",
                ),
            );
        }
    }

    /// Record `e` when its flattened path begins with a declared-but-unbuilt
    /// instance slot in the body currently being lowered.
    pub(super) fn record_unelaborated_instance_use(&self, e: &ast::Expr) -> bool {
        let Some(path) = self.folded_elem_path(e).or_else(|| expr_path(e)) else {
            return false;
        };
        let Some(facts) = self.instance_array_facts.get(&self.cur_instance_path) else {
            return false;
        };
        for fact in facts {
            for &index in &fact.declared {
                if fact.built.contains(&index) {
                    continue;
                }
                let slot = format!("{}[{index}]", fact.name);
                if path == slot
                    || path
                        .strip_prefix(&slot)
                        .is_some_and(|rest| rest.starts_with('.'))
                {
                    self.unelaborated_instance_uses
                        .borrow_mut()
                        .push(UnelaboratedInstanceUse {
                            slot,
                            parent_path: self.cur_instance_path.clone(),
                            use_span: ast::expr_span(e),
                            declaration_span: fact.span,
                        });
                    return true;
                }
            }
        }
        false
    }

    /// Whether the entity being lowered has a value parameter with no value:
    /// a generic root analysed by `check` on its own. Its widths, array
    /// lengths and loop bounds are unknown, not wrong.
    pub(super) fn has_unbound_parameters(&self) -> bool {
        self.lower_stack
            .last()
            .and_then(|entity| self.entities.get(entity))
            .is_some_and(|decl| {
                decl.params
                    .params
                    .iter()
                    .any(|param| param.is_value() && !self.cur_env.contains_key(&param.name.text))
            })
    }

    /// A generic entity analysed without a concrete parameter set may not yet
    /// know either its instance-array bounds or which generate branches build
    /// its slots. Do not turn that uncertainty into E-P017; concrete
    /// instantiations carry a hierarchy fact and are handled above.
    pub(super) fn is_unresolved_instance_array_reference(&self, e: &ast::Expr) -> bool {
        let Some(path) = self.folded_elem_path(e).or_else(|| expr_path(e)) else {
            return false;
        };
        let Some((root, _)) = path.split_once('[') else {
            return false;
        };
        self.instance_arrays.contains(root)
            && !self
                .instance_array_facts
                .get(&self.cur_instance_path)
                .is_some_and(|facts| facts.iter().any(|fact| fact.name == root))
    }

    /// An assignment whose left side lowering cannot place. Two different
    /// mistakes arrive here and used to share one message that carried no
    /// span, no code and no help: an index form with no lowering contract, and
    /// an expression that is not a place at all.
    pub(super) fn report_bad_assign_target(&mut self, target: &ast::Expr) {
        // An array sized by an unbound parameter has no elements to place.
        if self.has_unbound_parameters() {
            self.parametric_unknown.set(true);
            return;
        }
        let text = crate::syntax::pretty::expr_string(target);
        let span = ast::expr_span(target);
        let diag = if matches!(target, ast::Expr::Index { .. }) {
            crate::diag::Diagnostic::error(format!("cannot assign to `{text}`"))
                .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                .help(
                    "runtime indices may traverse declared arrays and packed vectors; \
                     packed-vector slice bounds must be constant, and a custom container needs \
                     an `IndexAssign` implementation",
                )
        } else if matches!(target, ast::Expr::Tuple { .. }) {
            crate::diag::Diagnostic::error(format!("`{text}` cannot be assigned to"))
                .with_code(crate::diag::codes::INVALID_ASSIGN_TARGET)
                .help(
                    "each position of a tuple target is a signal or a field of one, or `_`; \
                     a local declared inside a block is not yet supported here",
                )
        } else {
            crate::diag::Diagnostic::error(format!("`{text}` cannot be assigned to"))
                .with_code(crate::diag::codes::INVALID_ASSIGN_TARGET)
                .help(
                    "an assignment target is a signal, a field, an index, a slice, \
                     or a concatenation of those",
                )
        };
        self.sink.emit(diag.at(span));
    }

    /// Report field/index expressions that reached no hardware form. From the
    /// IR these are anonymous `Unknown`s, and validation could only say which
    /// signal's driver held one; here the source spelling is still available.
    pub(super) fn report_unsupported_exprs(&mut self) {
        let mut exprs = std::mem::take(&mut *self.unsupported_exprs.borrow_mut());
        exprs.sort_by_key(|(text, span)| (span.start, text.clone()));
        exprs.dedup();
        for (text, span) in exprs {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!("`{text}` has no hardware form"))
                    .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                    .at(span)
                    .help(
                        "runtime indices may traverse declared arrays and packed vectors; \
                         packed-vector slice bounds must be constant, and a custom container needs \
                         an `Index` implementation",
                    ),
            );
        }
    }

    /// Report a constant index that falls outside the array it indexes, at the
    /// point where every index has finally become constant.
    ///
    /// `types` reports this already (`E-P003`), but only for an index that is a
    /// *literal in the source*. An index that becomes constant later — a
    /// generate loop's unrolled variable, or an entity parameter substituted at
    /// elaboration — arrived here unchecked, and lowering had no complaint to
    /// make: a write to an element that does not exist found no signal and was
    /// dropped, and a read of one clamped to the last element. Both silent.
    /// `for i in 0..3 { v[i] = .. }` on a 4-element `v` is the same statement
    /// as `v[4] = ..` after unrolling, and only one of the two was an error.
    ///
    /// The shape that motivates it: ranges are directional (`2..1` counts
    /// down), so a parameterized `for i in 0..(N - 1)` with `N = 0` iterates
    /// `0, -1` and quietly drove element -1.
    #[allow(clippy::type_complexity)]
    pub(super) fn report_bad_indices(
        &mut self,
        found: Vec<(
            String,
            i64,
            i64,
            i64,
            usize,
            &'static str,
            crate::diag::Span,
        )>,
    ) {
        for (name, value, lo, hi, len, noun, span) in found {
            if !self.reported_oob.insert((name.clone(), value, span.start)) {
                continue;
            }
            // Worded exactly as the `types` check words it, so the two routes
            // to the same mistake read the same.
            let unit = if noun == "bit" { "vector" } else { "array" };
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "{noun} {value} is outside `{lo}..{hi}` of this {len}-{noun} {unit}"
                ))
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(span)
                .help(
                    "the index is constant after elaboration — check the generate \
                     range or the parameter it came from against the declared size",
                ),
            );
        }
    }

    /// Walk `e` for indexed reads/writes whose index const-folds in the current
    /// environment and lands outside the base array. Reported through the
    /// caller so the walk itself can stay behind `&self`.
    #[allow(clippy::type_complexity)]
    pub(super) fn collect_bad_indices(
        &self,
        e: &ast::Expr,
        out: &mut Vec<(
            String,
            i64,
            i64,
            i64,
            usize,
            &'static str,
            crate::diag::Span,
        )>,
    ) {
        use ast::Expr as E;
        match e {
            E::Index { base, index, span } => {
                self.collect_bad_indices(base, out);
                self.collect_bad_indices(index, out);
                // A runtime index (`mem[addr]`) does not fold and is not this
                // check's business. A *slice* is: both its bounds fold the same
                // way a scalar index does, and an unchecked one either reads
                // the missing bits as 0 (`x[i+8..i]` on an 8-bit `x`) or wraps
                // negative through a `u32` and surfaces as an internal
                // "slice bounds lo 4294967295 > hi 1" with no source location.
                let Some(path) = expr_path(base) else {
                    return;
                };
                let bounds: Vec<i64> = match index.as_ref() {
                    E::Range { lo, hi, .. } => [lo, hi]
                        .iter()
                        .filter_map(|b| self.eval_const(b, &self.cur_env))
                        .collect(),
                    // An omitted bound is supplied by the vector itself, so
                    // only the written one can be wrong.
                    E::PartialRange { lo, hi, .. } => [lo, hi]
                        .iter()
                        .filter_map(|b| b.as_deref())
                        .filter_map(|b| self.eval_const(b, &self.cur_env))
                        .collect(),
                    other => self.eval_const(other, &self.cur_env).into_iter().collect(),
                };
                for v in bounds {
                    self.check_one_index(&path, v, *span, out);
                }
            }

            E::Field { base, .. } | E::SysAttr { base, .. } | E::Unary { rhs: base, .. } => {
                self.collect_bad_indices(base, out)
            }
            E::Binary { lhs, rhs, .. }
            | E::Range {
                lo: lhs, hi: rhs, ..
            } => {
                self.collect_bad_indices(lhs, out);
                self.collect_bad_indices(rhs, out);
            }
            E::PartialRange { lo, hi, .. } => {
                if let Some(lo) = lo {
                    self.collect_bad_indices(lo, out);
                }
                if let Some(hi) = hi {
                    self.collect_bad_indices(hi, out);
                }
            }
            E::IfExpr {
                cond, then, els, ..
            } => {
                self.collect_bad_indices(cond, out);
                self.collect_bad_indices(then, out);
                self.collect_bad_indices(els, out);
            }
            E::Match {
                scrutinee, arms, ..
            } => {
                self.collect_bad_indices(scrutinee, out);
                for a in arms {
                    for s in &a.body.stmts {
                        self.collect_stmt_bad_indices(s, out);
                    }
                }
            }
            E::Call { callee, args, .. } => {
                self.collect_bad_indices(callee, out);
                for a in args {
                    self.collect_bad_indices(a, out);
                }
            }
            E::Construct { args, spread, .. } => {
                for a in args {
                    if let Some(v) = &a.value {
                        self.collect_bad_indices(v, out);
                    }
                }
                if let Some(s) = spread {
                    self.collect_bad_indices(s, out);
                }
            }
            E::Concat { parts: es, .. }
            | E::Array { elems: es, .. }
            | E::Tuple { elems: es, .. } => {
                for x in es {
                    self.collect_bad_indices(x, out);
                }
            }
            E::Int { .. }
            | E::SuffixLit { .. }
            | E::BitStrLit { .. }
            | E::CharLit { .. }
            | E::StrLit { .. }
            | E::Path(_) => {}
        }
    }

    /// Check one folded index or slice bound against `path`'s declared bounds.
    ///
    /// An element array carries its own index list, so a declared descending
    /// range (`[Bit; 7..0]` -> 7, 6, .., 0) needs no special case. Anything else
    /// falls back to the declared range, which covers packed vectors indexed
    /// by bit.
    #[allow(clippy::type_complexity)]
    pub(super) fn check_one_index(
        &self,
        path: &str,
        v: i64,
        span: crate::diag::Span,
        out: &mut Vec<(
            String,
            i64,
            i64,
            i64,
            usize,
            &'static str,
            crate::diag::Span,
        )>,
    ) {
        if let Some(indices) = self.local_array.get(path) {
            if !indices.contains(&v) {
                let (lo, hi) = (
                    indices.iter().copied().min().unwrap_or(0),
                    indices.iter().copied().max().unwrap_or(0),
                );
                let noun = if self.instance_arrays.contains(path) {
                    "instance"
                } else {
                    "element"
                };
                out.push((path.to_string(), v, lo, hi, indices.len(), noun, span));
            }
        } else if let Some((left, right)) = self.persisted_range(path) {
            let (lo, hi) = (left.min(right), left.max(right));
            if v < lo || v > hi {
                let len = (hi - lo + 1) as usize;
                // An array of vectors or structs in one signal has elements.
                let composite = (self.persisted_layout(path))
                    .is_some_and(|layout| layout.composite_element().is_some());
                let noun = if composite { "element" } else { "bit" };
                out.push((path.to_string(), v, lo, hi, len, noun, span));
            }
        }
    }

    /// The statement form of [`Self::collect_bad_indices`]. A nested block is
    /// walked too: a `for` body is re-dispatched here once per iteration with
    /// its index substituted, and until then the loop variable does not fold,
    /// so the untaken walk finds nothing and costs nothing.
    #[allow(clippy::type_complexity)]
    pub(super) fn collect_stmt_bad_indices(
        &self,
        s: &ast::Stmt,
        out: &mut Vec<(
            String,
            i64,
            i64,
            i64,
            usize,
            &'static str,
            crate::diag::Span,
        )>,
    ) {
        match s {
            ast::Stmt::Use(_) => {}
            ast::Stmt::Process(process) => {
                for statement in &process.body.stmts {
                    self.collect_stmt_bad_indices(statement, out);
                }
            }
            ast::Stmt::Assign {
                target,
                value,
                after,
                ..
            } => {
                self.collect_bad_indices(target, out);
                self.collect_bad_indices(value, out);
                if let Some(a) = after {
                    self.collect_bad_indices(a, out);
                }
            }
            ast::Stmt::Let(l) => {
                if let Some(v) = &l.value {
                    self.collect_bad_indices(v, out);
                }
            }
            ast::Stmt::Expr(e) => self.collect_bad_indices(e, out),
            ast::Stmt::Return { value: Some(v), .. } => self.collect_bad_indices(v, out),
            ast::Stmt::Return { .. } => {}
            ast::Stmt::If(iff) => self.collect_if_bad_indices(iff, out),
            ast::Stmt::Match(m) => {
                self.collect_bad_indices(&m.scrutinee, out);
                for a in &m.arms {
                    for s in &a.body.stmts {
                        self.collect_stmt_bad_indices(s, out);
                    }
                }
            }
            ast::Stmt::For {
                range: cond, body, ..
            }
            | ast::Stmt::While { cond, body, .. } => {
                self.collect_bad_indices(cond, out);
                for s in &body.stmts {
                    self.collect_stmt_bad_indices(s, out);
                }
            }
        }
    }

    #[allow(clippy::type_complexity)]
    /// Collect constant indices outside their declared bounds from an `if`
    /// chain, so each is reported once.
    pub(super) fn collect_if_bad_indices(
        &self,
        iff: &ast::IfStmt,
        out: &mut Vec<(
            String,
            i64,
            i64,
            i64,
            usize,
            &'static str,
            crate::diag::Span,
        )>,
    ) {
        self.collect_bad_indices(&iff.cond, out);
        // A condition that const-folds selects one branch at elaboration and
        // the other is never built, so its indices are not the design's. The
        // idiom this protects is the ordinary one for a generated chain —
        // `if i == 0 { s[0] = d; } else { s[i] = s[i - 1]; }` — whose `else`
        // reads `s[-1]` on the very iteration that does not take it.
        let taken = self.eval_const(&iff.cond, &self.cur_env).map(|v| v != 0);
        if taken != Some(false) {
            for s in &iff.then.stmts {
                self.collect_stmt_bad_indices(s, out);
            }
        }
        if taken == Some(true) {
            return;
        }
        match iff.else_.as_deref() {
            Some(ast::ElseBranch::Block(b)) => {
                for s in &b.stmts {
                    self.collect_stmt_bad_indices(s, out);
                }
            }
            Some(ast::ElseBranch::If(inner)) => self.collect_if_bad_indices(inner, out),
            None => {}
        }
    }

    /// Report a binary operator with no impl for its right operand's type.
    pub(super) fn report_bad_operators(&mut self) {
        let mut items = std::mem::take(&mut *self.bad_operators.borrow_mut());
        items.sort_by_key(|(o, l, r, sp)| (sp.start, o.clone(), l.clone(), r.clone()));
        items.dedup();
        for (op, lhs, rhs, span) in items {
            let with = match &rhs {
                Some(r) => format!("a right operand of type `{r}`"),
                None => "this right operand".to_string(),
            };
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "no `{op}` operator for `{lhs}` with {with}"
                ))
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(span)
                .help(
                    "an operator impl names its right operand type (`impl Add<Rhs, Out> \
                     for T`), and the \
                     right operand has to match `Rhs` — a bare integer literal only \
                     matches an `Rhs` of the same type as the left operand, so convert \
                     it explicitly (`x * unsigned<8>(3)`)",
                ),
            );
        }
    }

    /// Report a conversion with no route from its argument's type.
    ///
    /// `T(x)` on a named type dispatches to `impl From<S> for T` or to a total
    /// derivation (spec 3.17/3.28). With neither, lowering left an `Unknown`
    /// and the failure surfaced after every stage had reported success:
    /// "the driver for `T.e.y`: contains an Unknown (unlowered) expression",
    /// naming a signal rather than the expression, with no code and no span.
    /// `Bit(l)` on a `Logic` is the shape that finds this — narrowing away
    /// `'X'`/`'Z'` is exactly what std declines to provide a `From` for, and
    /// it is what anyone writes when shifting a bit out of a vector.
    pub(super) fn report_bad_conversions(&mut self) {
        let mut items = std::mem::take(&mut *self.bad_conversions.borrow_mut());
        items.sort_by_key(|(t, s, span)| (span.start, t.clone(), s.clone()));
        items.dedup();
        for (target, src, span) in items {
            let from = match &src {
                Some(s) => format!("`{s}`"),
                None => "this argument's type".to_string(),
            };
            self.sink.emit(
                crate::diag::Diagnostic::error(format!("no conversion from {from} to `{target}`"))
                    .with_code(crate::diag::codes::TYPE_MISMATCH)
                    .at(span)
                    .help(
                        "`T(x)` needs an `impl From<S> for T`, or a derivation \
                     chain between the two types; conversions are never implicit",
                    ),
            );
        }
    }

    /// Report any function whose inlining hit the depth guard. Recursion in
    /// hardware has to terminate at elaboration — either the arguments
    /// const-fold, or the recursion is unbounded and there is no finite circuit
    /// for it. Without this the bail-out silently leaves `Unknown` mid-driver.
    pub(super) fn report_depth_exceeded(&mut self) {
        let mut calls = std::mem::take(&mut *self.depth_exceeded.borrow_mut());
        calls.sort_by_key(|(name, span)| (span.file.0, span.start, name.clone()));
        calls.dedup();
        for (name, span) in calls {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "`{name}` recursed deeper than the inline limit, so it has no \
                     finite hardware form"
                ))
                .with_code(crate::diag::codes::UNBOUNDED_RECURSION)
                .at(span)
                .help(
                    "recursion must terminate at compile time — give it a \
                     constant-foldable argument, or rewrite it as a loop",
                ),
            );
        }
    }

    /// Hand an item with a loop that does not unroll to Process lowering,
    /// which simulates it as a CFG, and warn that it has no RTL form (W-P019).
    pub(super) fn defer_procedural_item(
        &mut self,
        item: &ast::ImplItem,
        bound: Option<crate::diag::Span>,
        (writes, registers, parts): ProceduralWrites,
        bindings: Vec<(String, i64)>,
    ) {
        let (span, label) = match item {
            ast::ImplItem::Process(process) => (process.span, process.label.as_ref()),
            ast::ImplItem::Stmt(statement) => (
                ast::stmt_span(statement),
                match statement {
                    ast::Stmt::Assign { label, .. } => label.as_ref(),
                    _ => None,
                },
            ),
            _ => return,
        };
        let label = label.map(|label| format!("{}::{}", self.cur_instance_path, label.text));
        let path = self.cur_instance_path.clone();
        if self
            .out
            .procedural_items
            .iter()
            .any(|item| item.path == path && item.span == span && item.bindings == bindings)
        {
            return;
        }
        let aliases = self.port_aliases.get(&path).cloned().unwrap_or_default();
        self.out.procedural_items.push(crate::ir::ProceduralItem {
            path,
            span,
            label,
            bindings,
            writes,
            parts,
            registers,
            contributions: Vec::new(),
            aliases,
            neutral: Vec::new(),
        });
        let Some(bound) = bound else {
            return;
        };
        if !self.procedural_bounds.insert(bound) {
            return;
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
}
