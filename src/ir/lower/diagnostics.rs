//! Semantic lints and lowering diagnostics that require finished design facts.

use super::*;

/// An assignment outside a process, with the instances of the generates
/// around it.
type BareAssignment = (ast::Stmt, Vec<(String, String)>);

/// A step from a name to a part of it.
#[derive(Clone)]
pub(super) enum PlaceStep {
    Field(String),
    /// The elements between two indices, or any where they may change.
    At(Option<(i64, i64)>),
}

impl PlaceStep {
    /// How many elements it leads to.
    pub(super) fn labels(&self) -> u64 {
        match self {
            PlaceStep::At(Some((low, high))) => low.abs_diff(*high),
            _ => 0,
        }
    }

    /// Whether this step and `other` from one place may lead to one part.
    pub(super) fn shares(&self, other: &Self) -> bool {
        match (self, other) {
            (PlaceStep::Field(one), PlaceStep::Field(other)) => one == other,
            (PlaceStep::At(Some(one)), PlaceStep::At(Some(other))) => {
                one.0 <= other.1 && other.0 <= one.1
            }
            _ => true,
        }
    }
}

impl<'a> Lowering<'a> {
    /// Combinational-loop lint (W-P010): what a write gives a signal depends
    /// on itself through continuous writes only, a zero-delay cycle with no
    /// register to break it, so it has no settled value. A clocked write
    /// holds: no loop runs through it.
    ///
    /// Judged element by element: a write depends on the writes of the bits it
    /// reads, so `x[i] = x[i - 1] xor a[i]` is a chain, not a loop. Of a loop
    /// through logic the connections on it are not named beside that logic; one
    /// of connections alone is theirs.
    pub(super) fn lint_combinational_loops(&mut self) {
        use std::collections::BTreeSet;
        struct Node<'f> {
            write: &'f crate::ir::item_facts::ItemWrite,
            copy: bool,
        }
        let writes: Vec<Node<'_>> = (self.item_facts.iter())
            .zip(&self.out.procedural_items)
            .flat_map(|(facts, item)| {
                let copy = matches!(item.body, ItemBody::Copy { .. });
                (facts.writes.iter()).map(move |write| Node { write, copy })
            })
            .filter(|node| !node.write.clocked)
            .collect();
        let mut writers: HashMap<u32, Vec<usize>> = HashMap::new();
        for (index, node) in writes.iter().enumerate() {
            writers.entry(node.write.signal.0).or_default().push(index);
        }
        let edges: Vec<BTreeSet<usize>> = (writes.iter())
            .map(|node| {
                let mut next = BTreeSet::new();
                for &(signal, hi, lo) in node.write.reads.iter() {
                    next.extend(
                        (writers.get(&signal).into_iter().flatten()).filter(|&&writer| {
                            let (h, l) = writes[writer].write.bits;
                            l <= hi && lo <= h
                        }),
                    );
                }
                next
            })
            .collect();
        let reaches_self = |start: usize| {
            let (mut stack, mut seen) = (vec![start], HashSet::new());
            while let Some(at) = stack.pop() {
                for &next in &edges[at] {
                    if next == start {
                        return true;
                    }
                    if (writes[next].copy || !writes[start].copy) && seen.insert(next) {
                        stack.push(next);
                    }
                }
            }
            false
        };
        let looped: BTreeSet<u32> = (writes.iter().enumerate())
            .filter(|(index, _)| reaches_self(*index))
            .map(|(_, node)| node.write.signal.0)
            .collect();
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
    /// non-extern) that no item writes, continuously or clocked, is never driven inside its entity — its value is stuck at the reset default.
    pub(super) fn lint_undriven_outputs(&mut self) {
        let driven = std::mem::take(&mut self.procedural_driven);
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
        let read: std::collections::HashSet<u32> = (self.item_facts.iter())
            .flat_map(|facts| facts.reads.iter().copied())
            .collect();
        let driven: std::collections::HashSet<u32> = (self.written().iter())
            .map(|write| write.target.0)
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
        let written = self.written();
        let elementwise = self.lint_elements(&written);
        // Sequential state: any signal a clocked block updates.
        let sequential: BTreeSet<u32> = (written.iter())
            .filter(|write| write.clocked)
            .map(|write| write.target.0)
            .collect();
        // Per signal: its driver contexts, and whether any driver is a default.
        let mut ctxs: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let mut has_default: BTreeMap<u32, bool> = BTreeMap::new();
        for write in written.iter().filter(|write| !write.clocked) {
            ctxs.entry(write.target.0).or_default().insert(write.ctx);
            *has_default.entry(write.target.0).or_insert(false) |= write.always;
        }
        for (t, default) in &has_default {
            if *default || sequential.contains(t) || ctxs[t].len() > 1 || elementwise.contains(t) {
                continue;
            }
            let path = self.out.signals[*t as usize].path.clone();
            self.warn_latch(SignalId(*t), &path);
        }
    }

    /// Both lints above for arrays written in parts: each element that is
    /// never driven, or only under a condition, as if it were a signal of its
    /// own. Returns the arrays.
    fn lint_elements(
        &mut self,
        written: &[item_writes::Written],
    ) -> std::collections::BTreeSet<u32> {
        use std::collections::BTreeMap;
        #[derive(Clone, Default)]
        struct Writers {
            context: Option<u32>,
            several: bool,
            defaulted: bool,
            clocked: bool,
        }
        let writes: Vec<_> = (written.iter())
            .map(|w| (w.target, w.ctx, w.always, w.clocked, &w.part))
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
            for (hi, lo) in latches {
                let name = self.element_name(signal, hi, lo);
                self.warn_latch(signal, &name);
            }
            let port = self.plain_out_ports.contains(&signal);
            let expected = port || self.undriven_lets.contains(&signal);
            if expected && !self.unbuilt.contains(&target) {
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
        names.retain(|(_, span)| {
            !self
                .resolved
                .resolved(*span)
                .and_then(|id| self.resolved.def(id)?.span)
                .is_some_and(|declaration| self.unfolded_constants.contains(&declaration))
        });
        for (name, span) in names {
            // A constant the checker accepted but hardware holds no value
            // for is no unknown name: say so at the constant, once.
            if let Some(constant) = self
                .resolved
                .resolved(span)
                .and_then(|id| self.free_fns.declarations().constant(id))
            {
                if self.unfolded_constants.insert(constant.name.span) {
                    self.sink.emit(
                        crate::diag::Diagnostic::error(format!(
                            "the value of `{name}` has no hardware form",
                        ))
                        .with_code(crate::diag::codes::NON_CONSTANT_INITIALIZER)
                        .at(ast::expr_span(&constant.value))
                        .label(span, "hardware reads it here")
                        .help(
                            "hardware reads a constant's value folded when the design \
                             is built, and this initializer does not fold to one",
                        ),
                    );
                }
                continue;
            }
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

    /// Whether the entity being lowered has a value parameter with no value:
    /// a generic root analysed by `check` on its own. Its widths, array
    /// lengths and loop bounds are unknown, not wrong.
    pub(super) fn has_unbound_parameters(&self) -> bool {
        self.lower_stack
            .last()
            .and_then(|entity| self.free_fns.entity(*entity))
            .is_some_and(|decl| {
                decl.params
                    .params
                    .iter()
                    .any(|param| param.is_value() && !self.cur_env.contains_key(&param.name.text))
            })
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
            // to the same mistake read the same: an array's element is named
            // by its index.
            let unit = if noun == "bit" { "vector" } else { "array" };
            let named = if noun == "element" { "index" } else { noun };
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "{named} {value} is outside `{lo}..{hi}` of this {len}-{noun} {unit}"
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
            E::Repeat { value, count, .. } => {
                self.collect_bad_indices(value, out);
                self.collect_bad_indices(count, out);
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
        let taken = self.eval_condition(&iff.cond, &self.cur_env);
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

    /// Hand an item to Process lowering, which simulates it as a CFG, in the
    /// driver context it was lowered in.
    pub(super) fn defer_procedural_item(
        &mut self,
        item: &ast::ImplItem,
        bindings: Vec<(String, i64)>,
        instances: Vec<(String, String)>,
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
        let place = (self.cur_instance_path.clone(), span, bindings.clone());
        if self.item_places.contains(&place) {
            return;
        }
        self.push_item(span, ItemBody::Source, label, bindings, instances);
    }

    /// Hand the assignment of `value` to `target` that a port connection is
    /// to Process lowering, in a driver context of its own.
    pub(super) fn connect(&mut self, target: ast::Expr, value: ast::Expr, span: crate::diag::Span) {
        if self.has_unbound_parameters() {
            return;
        }
        let saved = self.cur_ctx;
        self.next_ctx_at(span);
        let wiring = self.is_net(&target) && self.is_net(&value);
        let body = ItemBody::Connection {
            assignment: Box::new(ast::Stmt::Assign {
                label: None,
                target,
                value,
                after: None,
                span,
            }),
            wiring,
        };
        match self.test_wiring {
            true => {
                let item = self.item(span, body, None, Vec::new(), Vec::new());
                self.out.test_connections.push(item);
            }
            false => self.push_item(span, body, None, Vec::new(), Vec::new()),
        }
        self.cur_ctx = saved;
    }

    /// `statement` as the connection of an instance's port that it is where
    /// it stands outside a process: one that takes no delta cycle, as a
    /// port association of VHDL takes none.
    ///
    /// `inst.port = x;` connects the port, to another instance's port too.
    /// `x = inst.port;` connects an output that has no connection yet: `x`
    /// is then what the port is associated with. A port has one actual, so
    /// a further read of it, and a read of an input, is an assignment from
    /// the signal the port is, which takes its delta cycle as any other.
    pub(super) fn port_connection(
        &mut self,
        statement: &ast::Stmt,
        instances: &[(String, String)],
    ) -> Option<ItemBody> {
        let mut statement = statement.clone();
        source_processes::name_built_instances(&mut statement, instances);
        let ast::Stmt::Assign {
            target,
            value,
            after: None,
            ..
        } = &statement
        else {
            return None;
        };
        // That drives the port one way: the instance's own drivers never reached
        // the net (#191). An inout shares its net only through the construction.
        let port = self.instance_port(target);
        if let Some((port, Some(ast::Direction::Inout), _)) = &port {
            let port = port.trim_start_matches(&format!("{}.", self.cur_instance_path));
            let name = port.rsplit('.').next().unwrap_or(port);
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "inout port `{port}` is connected by assignment"
                ))
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(ast::stmt_span(&statement))
                .help(format!(
                    "an inout port shares its net only where the instance is built: \
                     `{{ .{name} = net }}`"
                )),
            );
        }
        if !(self.is_net(target) && self.is_net(value)) {
            return None;
        }
        let connects = match (port, self.instance_port(value)) {
            (Some(_), _) => true,
            (None, Some((_, Some(ast::Direction::In), _))) | (None, None) => false,
            (None, Some((port, _, part))) => {
                let to = crate::syntax::pretty::expr_string(target);
                self.connect_output(port, part, to)
            }
        };
        connects.then(|| ItemBody::Connection {
            assignment: Box::new(statement),
            wiring: true,
        })
    }

    /// The port of an instance below that `place` is or is a part of: the
    /// port's path, its direction, and the steps from the port to the part.
    fn instance_port(
        &self,
        place: &ast::Expr,
    ) -> Option<(String, Option<ast::Direction>, Vec<PlaceStep>)> {
        let mut at = place;
        loop {
            match at {
                ast::Expr::Field { base, field, .. } => {
                    let instance = (self.folded_elem_path(base))
                        .map(|name| format!("{}.{name}", self.cur_instance_path));
                    let ports = instance
                        .as_ref()
                        .and_then(|path| self.instance_ports.get(path));
                    if let (Some(instance), Some(ports)) = (instance, ports) {
                        let direction = *ports.get(&field.text)?;
                        let depth = self.place_steps(at)?.1.len();
                        let part = self.place_steps(place)?.1.split_off(depth);
                        return Some((format!("{instance}.{}", field.text), direction, part));
                    }
                    at = base;
                }
                ast::Expr::Index { base, .. } => at = base,
                _ => return None,
            }
        }
    }

    /// Note that the port `port` of the instance at `instance` is connected
    /// where the instance is built, if it is no input.
    pub(super) fn connect_where_built(&mut self, instance: &str, port: &str) {
        let direction = (self.instance_ports.get(instance)).and_then(|ports| ports.get(port));
        if matches!(direction, None | Some(Some(ast::Direction::In))) {
            return;
        }
        let connected = (self.connected_outputs)
            .entry(format!("{instance}.{port}"))
            .or_default();
        if !connected.iter().any(|(_, to)| to.is_empty()) {
            connected.insert(0, (Vec::new(), String::new()));
        }
    }

    /// Whether the assignment of the `part` of the output `port` to `to` is
    /// the connection of that part: the first that names any of it.
    fn connect_output(&mut self, port: String, part: Vec<PlaceStep>, to: String) -> bool {
        if self.has_unbound_parameters() {
            return true;
        }
        let connected = self.connected_outputs.entry(port).or_default();
        let shares = |other: &&(Vec<PlaceStep>, String)| {
            (other.0.iter().zip(&part)).all(|steps| steps.0.shares(steps.1))
        };
        match connected.iter().find(shares) {
            Some((_, first)) => *first == to,
            None => {
                connected.push((part, to));
                true
            }
        }
    }

    /// Add the item of `statement`, which is the connection `body`.
    pub(super) fn push_connection(
        &mut self,
        statement: &ast::Stmt,
        body: ItemBody,
        bindings: Vec<(String, i64)>,
        instances: Vec<(String, String)>,
    ) {
        let label = match statement {
            ast::Stmt::Assign { label, .. } => label.as_ref(),
            _ => None,
        };
        let label = label.map(|label| format!("{}::{}", self.cur_instance_path, label.text));
        self.push_item(ast::stmt_span(statement), body, label, bindings, instances);
    }

    /// The assignments a test has outside its processes, as its connections:
    /// they follow what they read, as an entity's do. Where it has other
    /// statements there, all of them are one process, in order, but for the
    /// generates that only place instances, which elaboration connected.
    pub(super) fn connect_bare_assignments(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        env: &HashMap<String, i64>,
    ) {
        let path = std::mem::replace(&mut self.cur_instance_path, test.into());
        let outer = std::mem::replace(&mut self.cur_env, env.clone());
        let assignments = self.bare_assignments(impls);
        let statements = (impls
            .iter()
            .flat_map(|implementation| &implementation.items))
        .filter_map(|item| match item {
            ast::ImplItem::Stmt(statement) => Some(statement),
            _ => None,
        });
        for statement in statements {
            let places = || {
                let leaves = self.generate_leaves(statement);
                leaves.is_some_and(|leaves| {
                    leaves.built.is_empty() && leaves.placed.iter().all(|slot| self.is_placed(slot))
                })
            };
            if assignments.is_some() || places() {
                self.out.test_connected.insert(ast::stmt_span(statement));
            } else if let Some(built) = self.instance_statements(statement) {
                (self.out.test_generates).insert(ast::stmt_span(statement), built);
            }
        }
        for (statement, instances) in assignments.unwrap_or_default() {
            let body = self.port_connection(&statement, &instances);
            let body = body.unwrap_or_else(|| {
                let mut statement = statement.clone();
                source_processes::name_built_instances(&mut statement, &instances);
                ItemBody::Connection {
                    assignment: Box::new(statement),
                    wiring: false,
                }
            });
            let span = ast::stmt_span(&statement);
            let item = self.item(span, body, None, Vec::new(), Vec::new());
            self.out.test_connections.push(item);
        }
        (self.cur_instance_path, self.cur_env) = (path, outer);
    }

    /// The statements that `statement` builds, a generate that names instances
    /// it declares, if elaboration built those under other names.
    fn instance_statements(&self, statement: &ast::Stmt) -> Option<Vec<ast::Stmt>> {
        let leaves = self.generate_leaves(statement)?;
        let mut renamed = false;
        let named = |leaf: super::body::GenerateLeaf| {
            let mut statement = leaf.statement;
            renamed |= source_processes::name_built_instances(&mut statement, &leaf.instances);
            statement
        };
        let built = leaves.built.into_iter().map(named).collect();
        renamed.then_some(built)
    }

    /// The assignments of `impls` outside a process, those of a generate each
    /// with the instances around it, or `None` where there is another
    /// statement.
    pub(super) fn bare_assignments(&self, impls: &[&ast::ImplDecl]) -> Option<Vec<BareAssignment>> {
        let items = || {
            impls
                .iter()
                .flat_map(|implementation| &implementation.items)
        };
        let arrays = source_processes::instance_arrays(items(), self.resolved);
        let mut found = Vec::new();
        let mut add = |statement: &ast::Stmt, instances: Vec<(String, String)>| {
            if self.places_instance(statement) {
                return self.is_placed(statement).then_some(());
            }
            let parts = source_processes::instance_array_statements(statement, &arrays);
            let assigns = (parts.iter()).all(|part| matches!(part, ast::Stmt::Assign { .. }));
            found.extend(parts.into_iter().map(|part| (part, instances.clone())));
            assigns.then_some(())
        };
        for item in items() {
            let ast::ImplItem::Stmt(statement) = item else {
                continue;
            };
            match statement {
                // A clock has a process of its own.
                _ if crate::testbench::is_clock_statement(statement) => {}
                ast::Stmt::Assign { .. } => add(statement, Vec::new())?,
                _ => {
                    let leaves = self.generate_leaves(statement)?;
                    for slot in &leaves.placed {
                        add(slot, Vec::new())?;
                    }
                    for leaf in leaves.built {
                        add(&leaf.statement, leaf.instances)?;
                    }
                }
            }
        }
        Some(found)
    }

    /// Whether elaboration connected the instance that `statement` places in
    /// an array: it did where it knows the slot.
    fn is_placed(&self, statement: &ast::Stmt) -> bool {
        matches!(statement, ast::Stmt::Assign { target, .. } if self.is_net(target))
    }

    /// Report the assignments of the test `test` outside a process that
    /// drive what another one drives, but for the names in `nets`: each of
    /// those is a net, whose drivers resolve or are reported as any net's.
    pub(super) fn reject_second_drivers(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        env: &HashMap<String, i64>,
        nets: &HashSet<String>,
    ) {
        let path = std::mem::replace(&mut self.cur_instance_path, test.into());
        let outer = std::mem::replace(&mut self.cur_env, env.clone());
        let assignments = self.bare_assignments(impls).unwrap_or_default();
        let mut driven = self.connected_inputs(impls, env);
        let connections = driven.len();
        for (statement, instances) in &assignments {
            let mut statement = statement.clone();
            source_processes::name_built_instances(&mut statement, instances);
            let ast::Stmt::Assign { target, span, .. } = &statement else {
                continue;
            };
            let Some((name, steps)) = self.place_steps(target) else {
                continue;
            };
            if nets.contains(&name) {
                continue;
            }
            let shares = |other: &&(String, Vec<PlaceStep>, crate::diag::Span)| {
                other.0 == name && (other.1.iter().zip(&steps)).all(|steps| steps.0.shares(steps.1))
            };
            if let Some(at) = driven.iter().position(|other| shares(&other)) {
                let first = &driven[at].2;
                let help = match at < connections {
                    true => "connect the port once, where the instance is declared or after it",
                    false => {
                        "assignments outside a process are concurrent; to make them \
                         one after the other, write them in a `process`"
                    }
                };
                let place = crate::syntax::pretty::expr_string(target);
                let path = format!("{}.{place}", self.cur_instance_path);
                self.sink.emit(
                    crate::diag::Diagnostic::error(format!(
                        "`{path}` is driven by 2 conflicting sources"
                    ))
                    .with_code(crate::diag::codes::CONFLICTING_DRIVERS)
                    .at(*first)
                    .label(*span, "conflicting source 2")
                    .help(help),
                );
            }
            driven.push((name, steps, *span));
        }
        (self.cur_instance_path, self.cur_env) = (path, outer);
    }

    /// The input ports that the instances of `impls` are built with.
    fn connected_inputs(
        &self,
        impls: &[&ast::ImplDecl],
        env: &HashMap<String, i64>,
    ) -> Vec<(String, Vec<PlaceStep>, crate::diag::Span)> {
        let mut built = Vec::new();
        for item in impls
            .iter()
            .flat_map(|implementation| &implementation.items)
        {
            match item {
                ast::ImplItem::Let(declaration) => {
                    let parts = instance_let_parts(declaration, &self.free_fns);
                    built.extend(parts.map(|(ty, args)| (declaration.name.text.clone(), ty, args)));
                }
                ast::ImplItem::Stmt(statement) => {
                    let at = crate::elab::GenPath::default();
                    gather_generate(statement, env, &at, &self.free_fns, &mut built);
                }
                _ => {}
            }
        }
        let mut inputs = Vec::new();
        for (name, ty, arguments) in &built {
            let entity = self.free_fns.entity_type_id(ty);
            let Some((id, entity)) = entity.and_then(|id| Some((id, self.free_fns.entity(id)?)))
            else {
                continue;
            };
            // Of an element of an array (`cells[1]`), the array and the index.
            let (mut name, mut slot) = (name.as_str(), Vec::new());
            while let Some((array, index)) = name.strip_suffix(']').and_then(|n| n.rsplit_once('['))
            {
                let index = index.parse().ok();
                slot.insert(0, PlaceStep::At(index.map(|index| (index, index))));
                name = array;
            }
            for (port, value) in self.norm_conns(arguments, id) {
                let input =
                    |p: &ast::Port| p.name.text == port && p.dir == Some(ast::Direction::In);
                if entity.ports.iter().any(input) {
                    let mut steps = slot.clone();
                    steps.push(PlaceStep::Field(port));
                    inputs.push((name.to_string(), steps, ast::expr_span(&value)));
                }
            }
        }
        inputs
    }

    /// The name that `place` starts from and the steps from there to it.
    pub(super) fn place_steps(&self, place: &ast::Expr) -> Option<(String, Vec<PlaceStep>)> {
        let (base, step) = match place {
            ast::Expr::Field { base, field, .. } => (base, PlaceStep::Field(field.text.clone())),
            ast::Expr::Index { base, index, .. } => {
                let (lo, hi) = match index.as_ref() {
                    ast::Expr::Range { lo, hi, .. } => (lo.as_ref(), hi.as_ref()),
                    index => (index, index),
                };
                let ends = self.eval_const(lo, &self.cur_env);
                let ends = ends.zip(self.eval_const(hi, &self.cur_env));
                let ends = ends.map(|(one, other)| (one.min(other), one.max(other)));
                (base, PlaceStep::At(ends))
            }
            _ => return Some((expr_path(place)?, Vec::new())),
        };
        let (name, mut steps) = self.place_steps(base)?;
        steps.push(step);
        Some((name, steps))
    }

    /// Whether a connection with `side` is of a net, as VHDL has it: a
    /// constant, a name with indices that do not change, or a conversion of
    /// one, which is any function of one argument (IEEE 1076, 6.5.7.1).
    fn is_net(&self, side: &ast::Expr) -> bool {
        match side {
            ast::Expr::Path(_) => true,
            ast::Expr::Field { base, .. } => self.is_net(base),
            ast::Expr::Index { base, index, .. } => {
                let fixed = |bound: &ast::Expr| self.eval_const(bound, &self.cur_env).is_some();
                self.is_net(base)
                    && match index.as_ref() {
                        ast::Expr::Range { lo, hi, .. } => fixed(lo) && fixed(hi),
                        ast::Expr::PartialRange { lo, hi, .. } => {
                            [lo, hi].into_iter().flatten().all(|bound| fixed(bound))
                        }
                        index => fixed(index),
                    }
            }
            ast::Expr::Call { callee, args, .. } => match (callee.as_ref(), args.as_slice()) {
                // `f(x)`, and `signed<8>(x)`, whose `<8>` is an index here.
                (ast::Expr::Path(_) | ast::Expr::Index { .. }, [argument]) => self.is_net(argument),
                (ast::Expr::Field { base, .. }, []) => self.is_net(base),
                _ => false,
            },
            constant => super::collect::connection_value_is_static(constant, self.resolved),
        }
    }

    /// Connect a whole port to a whole signal: `to` has the value of `from`,
    /// in the current driver context.
    pub(super) fn connect_whole(&mut self, to: SignalId, from: SignalId) {
        let span = (self.ctx_span.get(&self.cur_ctx).copied())
            .unwrap_or(self.out.signals[to.0 as usize].declaration_span);
        let body = ItemBody::Copy { to, from };
        self.push_item(span, body, None, Vec::new(), Vec::new());
    }

    pub(super) fn push_item(
        &mut self,
        span: crate::diag::Span,
        body: ItemBody,
        label: Option<String>,
        bindings: Vec<(String, i64)>,
        instances: Vec<(String, String)>,
    ) {
        let item = self.item(span, body, label, bindings, instances);
        self.item_places
            .insert((item.path.clone(), span, item.bindings.clone()));
        self.out.procedural_items.push(item);
        self.item_contexts.push(self.cur_ctx);
    }

    fn item(
        &self,
        span: crate::diag::Span,
        body: ItemBody,
        label: Option<String>,
        bindings: Vec<(String, i64)>,
        instances: Vec<(String, String)>,
    ) -> crate::ir::ProceduralItem {
        let path = self.cur_instance_path.clone();
        let aliases = self.port_aliases.get(&path).cloned().unwrap_or_default();
        crate::ir::ProceduralItem {
            path,
            span,
            body,
            label,
            bindings,
            instances,
            // Found from its process, once that is lowered.
            writes: Vec::new(),
            parts: Vec::new(),
            registers: Vec::new(),
            parameters: self.cur_env.clone(),
            parameter_enums: (self.cur_env.keys())
                .filter_map(|name| Some((name.clone(), self.parameter_enum(name)?)))
                .collect(),
            contributions: Vec::new(),
            aliases,
        }
    }
}
