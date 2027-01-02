//! Constructor binding, and how signals that several items drive resolve.

use super::element_writers::add_bits;
use super::*;
use crate::ir::Resolution;

/// What is a signal of its own outside an array of vectors or structs: a
/// vector, or one code or number.
#[derive(Clone, Copy)]
struct CompositePart {
    /// Its lowest bit in the signal, and its bits: a vector's codes too.
    offset: u32,
    bits: u32,
    /// The elements of a vector stored with its codes.
    vector: Option<u32>,
    /// Whether its type has a `Resolve`.
    resolves: bool,
}

impl<'a> Lowering<'a> {
    /// Concrete parameter bindings written on an instance type
    /// (`Counter<W = 8>`, or positionally as `Counter<8>`).
    ///
    /// Positional args bind the declaration's parameters in order, matching
    /// `construct_type_params` — each takes the ones it owns, value params
    /// here and bare type params there. Dropping the positional form left the
    /// parameter unbound, which surfaced far downstream as "signal has unknown
    /// width (0)" rather than anything pointing at the instance.
    pub(super) fn construct_params(
        &self,
        ty: &ast::Type,
        entity_id: DefId,
        env: &HashMap<String, i64>,
    ) -> HashMap<String, i64> {
        let mut out = HashMap::new();
        let ast::Type::Generic { args, .. } = ty else {
            return out;
        };
        let decl = self.free_fns.entity(entity_id);
        for (i, a) in args.iter().enumerate() {
            match a {
                ast::GenericArg::Named { name, value } => {
                    if let Some(v) = self.eval_const(value, env) {
                        out.insert(name.text.clone(), v);
                    }
                }
                ast::GenericArg::Positional(e) => {
                    let Some(p) = decl.and_then(|d| d.params.params.get(i)) else {
                        continue;
                    };
                    // A bare type param is `construct_type_params`' business.
                    if p.bound.is_none() {
                        continue;
                    }
                    if let Some(v) = self.eval_const(e, env) {
                        out.insert(p.name.text.clone(), v);
                    }
                }
                ast::GenericArg::PositionalType(_) | ast::GenericArg::NamedType { .. } => {}
            }
        }
        out
    }

    /// Type-parameter bindings for a generic entity instance (`Buf<unsigned<8>>` ->
    /// `T -> unsigned<8>`): the entity's bare type params (bound `None`), matched to
    /// the construct's generic args positionally or by name.
    pub(super) fn construct_type_params(
        &self,
        ty: &ast::Type,
        entity_id: DefId,
    ) -> HashMap<String, ast::Type> {
        let mut out = HashMap::new();
        let (Some(decl), ast::Type::Generic { args, .. }) = (self.free_fns.entity(entity_id), ty)
        else {
            return out;
        };
        let type_params: Vec<&ast::Param> = decl
            .params
            .params
            .iter()
            .filter(|p| p.bound.is_none())
            .collect();
        for (i, a) in args.iter().enumerate() {
            match a {
                ast::GenericArg::Named { name, value } => {
                    if type_params.iter().any(|p| p.name.text == name.text) {
                        if let Some(t) = expr_to_type(value) {
                            out.insert(name.text.clone(), t);
                        }
                    }
                }
                ast::GenericArg::NamedType { name, ty } => {
                    if type_params.iter().any(|p| p.name.text == name.text) {
                        out.insert(name.text.clone(), ty.clone());
                    }
                }
                ast::GenericArg::Positional(e) => {
                    if let (Some(p), Some(t)) = (decl.params.params.get(i), expr_to_type(e)) {
                        if p.bound.is_none() {
                            out.insert(p.name.text.clone(), t);
                        }
                    }
                }
                ast::GenericArg::PositionalType(ty) => {
                    if let Some(p) = decl.params.params.get(i) {
                        if p.bound.is_none() {
                            out.insert(p.name.text.clone(), ty.clone());
                        }
                    }
                }
            }
        }
        out
    }

    /// Spec 3.14 + Resolve: a signal driven from several contexts folds what
    /// each of them drives through the type's `Resolve` impl; a type without
    /// one is unresolved, and parallel drivers are an elaboration error.
    /// A register written from more than one process (or from a process and
    /// a concurrent statement) is several drivers, as a combinational net
    /// is. Only combinational drivers were ever compared, so two clocked
    /// writers silently became last-wins: `pa: v = a; pb: v = b;` on a `Bit`
    /// kept `b` with no E-P014, and two processes clocking disjoint slices of
    /// an `unsigned` clobbered each other's half.
    ///
    /// A resolved type is not reported here: a clocked process has a driver
    /// as any other has, which holds between its edges, and
    /// [`Self::resolve_writers`] folds them.
    pub(super) fn report_clocked_conflicts(&mut self) {
        use std::collections::{BTreeMap, BTreeSet};
        // Per signal: each context's first write, and the bits it writes.
        type Writes = (crate::diag::Span, Vec<(u32, u32)>);
        let mut clocked: BTreeMap<u32, BTreeMap<u32, Writes>> = BTreeMap::new();
        let all = |part: &[(u32, u32)]| match part {
            [] => vec![(u32::MAX, 0)],
            part => part.to_vec(),
        };
        let written = self.written();
        for update in written.iter().filter(|write| write.clocked) {
            let site = update
                .span
                .unwrap_or(self.out.signals[update.target.0 as usize].declaration_span);
            let writes = clocked
                .entry(update.target.0)
                .or_default()
                .entry(update.ctx)
                .or_insert((site, Vec::new()));
            (all(&update.part).into_iter()).for_each(|bits| add_bits(&mut writes.1, bits));
        }
        let mut unclocked: HashMap<u32, Vec<_>> = HashMap::new();
        for driver in written.iter().filter(|write| !write.clocked) {
            unclocked.entry(driver.target.0).or_default().push(driver);
        }
        for (target, mut contexts) in clocked {
            let events: BTreeSet<u32> = contexts.keys().copied().collect();
            let declared = self.out.signals[target as usize].declaration_span;
            // The continuous writers count as one more.
            let mut continuous = None;
            for driver in unclocked.get(&target).into_iter().flatten() {
                if !events.contains(&driver.ctx) {
                    let ctx = *continuous.get_or_insert(driver.ctx);
                    let site = driver.span.unwrap_or(declared);
                    let writes = contexts.entry(ctx).or_insert((site, Vec::new()));
                    (all(&driver.part).into_iter()).for_each(|bits| add_bits(&mut writes.1, bits));
                }
            }
            if contexts.len() < 2 {
                continue;
            }
            let composite = self.composite_resolves(target);
            if self.resolves(target) && !composite {
                continue;
            }
            let parts = (contexts.iter())
                .map(|(&ctx, (_, part))| (ctx, part.clone()))
                .collect();
            let contested = match composite {
                true => self.unresolved_elements(SignalId(target), &parts),
                false => self.contested_elements(SignalId(target), &parts),
            };
            for (path, writers) in contested {
                if writers.is_disjoint(&events) {
                    continue;
                }
                let mut diagnostic = crate::diag::Diagnostic::error(format!(
                    "`{path}` is written by {} processes, and at least one writes it clocked",
                    writers.len()
                ))
                .with_code(crate::diag::codes::CONFLICTING_DRIVERS);
                let (clocked, other): (Vec<u32>, Vec<u32>) =
                    writers.iter().partition(|ctx| events.contains(ctx));
                for (index, ctx) in clocked.iter().chain(&other).enumerate() {
                    let site = contexts[ctx].0;
                    diagnostic = if index == 0 {
                        diagnostic.at(site).label(site, "written here")
                    } else {
                        diagnostic.label(site, "and here")
                    };
                }
                diagnostic = diagnostic.label(declared, "register declared here");
                self.sink.emit(diagnostic.help(
                    "each process is a separate driver, and only one source may drive a \
                     register: write it from a single process",
                ));
            }
        }
    }

    /// Several sources driving what has no `Resolve`: gives the signals.
    pub(super) fn report_conflicts(&mut self) -> HashSet<u32> {
        use std::collections::BTreeMap;
        let mut by_target: BTreeMap<u32, BTreeMap<u32, Vec<(u32, u32)>>> = BTreeMap::new();
        for write in self.written().iter().filter(|write| !write.clocked) {
            let bits = (by_target.entry(write.target.0).or_default())
                .entry(write.ctx)
                .or_default();
            match write.part.as_slice() {
                [] => add_bits(bits, (u32::MAX, 0)),
                part => part.iter().for_each(|&part| add_bits(bits, part)),
            }
        }
        let mut conflicts = HashSet::new();
        for (target, contexts) in by_target {
            let signal = SignalId(target);
            let composite = self.composite_resolves(target);
            if contexts.len() < 2 || self.resolves(target) && !composite {
                continue;
            }
            let contested = match composite {
                true => self.unresolved_elements(signal, &contexts),
                false => self.contested_elements(signal, &contexts),
            };
            for (path, writers) in contested {
                self.report_conflicting_sources(signal, &path, &writers);
                conflicts.insert(target);
            }
        }
        conflicts
    }

    /// The element type whose `Resolve` folds a packed vector element-wise.
    fn element_resolve(&self, signal: u32) -> Option<ImplOwner> {
        self.sig_type
            .get(&signal)
            .and_then(|family| self.family_element(*family))
            .filter(|element| {
                self.operator_impls("Resolve", *element)
                    .is_some_and(|functions| {
                        functions.iter().any(|(_, _, implementation)| {
                            self.free_fns
                                .blanket_operator_accepts("Resolve", 1, implementation)
                        })
                    })
            })
    }

    /// Whether several drivers of a signal fold through a `Resolve` impl,
    /// its own or its elements'.
    pub(super) fn resolves(&self, signal: u32) -> bool {
        self.sig_type
            .get(&signal)
            .is_some_and(|ty| self.operator_impls("Resolve", *ty).is_some())
            || self.element_resolve(signal).is_some()
            || self.code_resolve(signal).is_some()
    }

    /// The element type whose `Resolve` folds each element of an array of
    /// codes, as it does a signal of its own.
    fn code_resolve(&self, signal: u32) -> Option<ImplOwner> {
        (self.code_elements.get(&signal))
            .map(|&(element, _)| (element, None))
            .filter(|element| self.operator_impls("Resolve", *element).is_some())
    }

    /// Lead with the mistake (several sources driving one signal), not its
    /// symptom (a missing `Resolve` impl) — the usual cause is a miswired bus,
    /// e.g. two producers on one net.
    fn report_conflicting_sources(
        &mut self,
        signal: SignalId,
        path: &str,
        contexts: &std::collections::BTreeSet<u32>,
    ) {
        // Point at each contributing connection when we know where it came
        // from. Each source is named by its process or assignment label when
        // it has one: `conflicting source 2 (`sum`)`.
        // A process of a test that writes a connected port comes first: it is
        // the mistake.
        let (processes, others): (Vec<u32>, Vec<u32>) =
            (contexts.iter()).partition(|&ctx| self.process_contexts.contains(ctx));
        let sites: Vec<(crate::diag::Span, String)> = (processes.iter().chain(&others))
            .filter_map(|c| {
                let span = self.ctx_span.get(c).copied()?;
                let name = self
                    .out
                    .process_labels
                    .get(c)
                    .and_then(|label| label.rsplit("::").next())
                    .map(|label| format!(" (`{label}`)"))
                    .unwrap_or_default();
                Some((span, name))
            })
            .collect();
        let mut d = crate::diag::Diagnostic::error(format!(
            "`{path}` is driven by {} conflicting sources",
            contexts.len()
        ))
        .with_code(crate::diag::codes::CONFLICTING_DRIVERS);
        let declared = &self.out.signals[signal.0 as usize];
        if let Some(((first, first_name), rest)) = sites.split_first() {
            d = d.at(*first);
            if !first_name.is_empty() {
                d = d.label(*first, format!("conflicting source 1{first_name}"));
            }
            for (i, (s, name)) in rest.iter().enumerate() {
                d = d.label(*s, format!("conflicting source {}{name}", i + 2));
            }
            d = d.label(declared.declaration_span, "signal declared here");
        } else {
            d = d.at(declared.declaration_span);
        }
        // A kernel type has no recorded name: `` for `integer` (#154).
        let ty = self
            .signal_element(signal)
            .or_else(|| Some(self.type_key(*self.sig_type.get(&signal.0)?)))
            .unwrap_or_default();
        let ty = match ty.as_str() {
            "" if declared.integer => "integer",
            "" if declared.real => "real",
            "" if declared.char => "Char",
            "" => "its type",
            named => named,
        };
        let help = format!(
            "only one source may drive `{path}`; a bus needs converse endpoints (one side \
             driving each leaf). To have several drivers fold instead, `{ty}` needs an \
             `impl Resolve` (as `Logic` has)"
        );
        self.sink.emit(d.help(help));
    }

    /// Resolve each signal that several items drive, as the last word on its
    /// value: an item more, whose process reads what each of them drives. An
    /// item that others drive the same bits beside writes a signal of its own
    /// instead, its contribution; a connection is read where it comes from,
    /// and those are the items returned, which need no process.
    ///
    /// A contribution is the item's driver, as VHDL has it (LRM 14.7.2): it
    /// starts with what the signal is declared with and holds what the item
    /// last wrote, whether or not an activation writes it again. To give way
    /// an item writes the value that does, `'Z'` for a `Logic`. An element
    /// nothing writes has no driver and keeps what it is declared with. So
    /// items that each write elements of their own write the signal itself.
    pub(super) fn resolve_writers(&mut self, conflicts: &HashSet<u32>) -> HashSet<usize> {
        let mut writers: std::collections::BTreeMap<u32, Vec<usize>> = Default::default();
        for (index, item) in self.out.procedural_items.iter().enumerate() {
            for signal in item.writes.iter().chain(&item.registers) {
                writers.entry(signal.0).or_default().push(index);
            }
        }
        let mut absorbed = HashSet::new();
        for (target, items) in writers {
            let signal = SignalId(target);
            if conflicts.contains(&target)
                || !self.resolves(target) && !self.composite_resolves(target)
            {
                continue;
            }
            if !self.written_together(signal, &items) {
                continue;
            }
            let mut driven = Vec::new();
            for (n, &index) in items.iter().enumerate() {
                if let ItemBody::Copy { from, .. } = self.out.procedural_items[index].body {
                    absorbed.insert(index);
                    driven.push(from);
                    continue;
                }
                driven.push(self.contribution_signal(signal, index, n));
            }
            let runs = (self.runs(signal, &items).into_iter())
                .map(|(bits, writers)| (bits, writers.iter().map(|&at| driven[at]).collect()))
                .collect();
            self.push_resolution(Resolution { signal, runs }, &items);
        }
        absorbed
    }

    /// The bits `(high, low)` of `signal` that the item `index` writes.
    fn item_bits(&self, signal: SignalId, index: usize) -> Vec<(u32, u32)> {
        let parts = &self.out.procedural_items[index].parts;
        match parts.iter().find(|(written, _)| *written == signal) {
            Some((_, bits)) => bits.clone(),
            None => vec![(self.out.signals[signal.0 as usize].width.max(1) - 1, 0)],
        }
    }

    /// The bits `(high, low)` of `signal` that resolve apart from the others,
    /// lowest first, and to which vector or value of an array of vectors or
    /// structs they belong. The codes of a vector go with its elements.
    fn resolved_units(&self, signal: SignalId) -> Vec<((u32, u32), usize)> {
        let width = self.out.signals[signal.0 as usize].width;
        if self.signal_composite(signal).is_some() {
            let parts = self.composite_parts(signal);
            return (parts.iter().enumerate())
                .flat_map(|(at, part)| {
                    let (count, bits) = match part.vector {
                        Some(elements) => (elements, 1),
                        None => (1, part.bits),
                    };
                    (0..count).map(move |unit| {
                        let low = part.offset + unit * bits;
                        ((low + bits - 1, low), at)
                    })
                })
                .collect();
        }
        let field = match self.code_resolve(signal.0) {
            Some(_) => self.signal_field(signal),
            None if self.element_resolve(signal.0).is_some() => 1,
            None => width.max(1),
        };
        (0..width / field)
            .map(|at| ((at * field + field - 1, at * field), 0))
            .collect()
    }

    /// The bits of `signal` that the same of `items` write, together, and
    /// which of them. All of it is one where that is so everywhere.
    fn runs(&self, signal: SignalId, items: &[usize]) -> Vec<((u32, u32), Vec<usize>)> {
        let written: Vec<_> = (items.iter())
            .map(|&index| self.item_bits(signal, index))
            .collect();
        let mut runs: Vec<((u32, u32), Vec<usize>, usize)> = Vec::new();
        for ((high, low), of) in self.resolved_units(signal) {
            let writers: Vec<usize> = (written.iter().enumerate())
                .filter(|(_, bits)| bits.iter().any(|&(h, l)| l <= high && low <= h))
                .map(|(at, _)| at)
                .collect();
            match runs.last_mut() {
                Some((bits, same, at)) if *at == of && bits.0 + 1 == low && *same == writers => {
                    bits.0 = high;
                }
                _ => runs.push(((high, low), writers, of)),
            }
        }
        if (runs.windows(2)).all(|pair| pair[0].1 == pair[1].1) {
            let whole = (self.out.signals[signal.0 as usize].width.max(1) - 1, 0);
            return (runs.into_iter().take(1))
                .map(|(_, writers, _)| (whole, writers))
                .collect();
        }
        (runs.into_iter())
            .map(|(bits, writers, _)| (bits, writers))
            .collect()
    }

    /// Add the item that resolves a signal `items` drive, of the instance that
    /// declares it.
    fn push_resolution(&mut self, resolution: Resolution, items: &[usize]) {
        let signal = resolution.signal;
        let mut labels: Vec<String> = (items.iter())
            .filter_map(|&index| self.out.procedural_items[index].label.clone())
            .collect();
        labels.sort();
        labels.dedup();
        let declared = &self.out.signals[signal.0 as usize];
        let item = crate::ir::ProceduralItem {
            path: declared.path.clone(),
            span: declared.declaration_span,
            label: (!labels.is_empty()).then(|| labels.join(" + ")),
            body: ItemBody::Resolution(resolution),
            writes: vec![signal],
            bindings: Vec::new(),
            instances: Vec::new(),
            parts: Vec::new(),
            registers: Vec::new(),
            parameters: HashMap::new(),
            parameter_enums: Vec::new(),
            contributions: Vec::new(),
            aliases: Vec::new(),
        };
        self.out.procedural_items.push(item);
    }

    /// Whether two of `items` write a bit of `signal` in common.
    fn written_together(&self, signal: SignalId, items: &[usize]) -> bool {
        let mut written: Vec<_> = (items.iter())
            .flat_map(|&item| {
                let bits = self.item_bits(signal, item).into_iter();
                bits.map(move |(high, low)| (low, high, item))
            })
            .collect();
        written.sort_unstable();
        // By their first bits, one that shares a bit with any before it shares
        // its first with the one that reaches furthest, or those two do.
        let mut furthest: Option<(u32, usize)> = None;
        for (low, high, item) in written {
            if furthest.is_some_and(|(reach, other)| low <= reach && other != item) {
                return true;
            }
            furthest = furthest.max(Some((high, item)));
        }
        false
    }

    /// The parts of every element of `signal`, an array of vectors or structs
    /// in one signal, the lowest first: what is a signal of its own elsewhere
    /// and resolves as one. A vector is one part, and an element of an array of
    /// codes, as an enum field, another.
    fn composite_parts(&self, signal: SignalId) -> Vec<CompositePart> {
        let Some(element) = self.signal_composite(signal) else {
            return Vec::new();
        };
        let field = self.signal_field(signal);
        let mut one = Vec::new();
        self.push_parts(element, 0, &mut one);
        (0..self.out.signals[signal.0 as usize].width / field)
            .flat_map(|position| {
                one.iter().map(move |part| CompositePart {
                    offset: position * field + part.offset,
                    ..*part
                })
            })
            .collect()
    }

    fn push_parts(&self, element: &SourceLayout, from: u32, parts: &mut Vec<CompositePart>) {
        for leaf in self.element_leaves(element) {
            let from = from + leaf.offset;
            let (owner, bits) = match &leaf.layout.kind {
                LayoutKind::Packed {
                    element: Some(element),
                    field,
                    ..
                } => {
                    for position in 0..leaf.value / field {
                        self.push_parts(element, from + position * field, parts);
                    }
                    continue;
                }
                LayoutKind::Packed { field, .. } if !leaf.codes => {
                    (self.element_owner(&leaf.layout), *field)
                }
                LayoutKind::Scalar { owner, .. } => (*owner, leaf.value),
                _ => (self.element_owner(&leaf.layout), leaf.bits()),
            };
            let resolves = (owner.map(|owner| self.free_fns.impl_owner_of(owner)))
                .is_some_and(|owner| self.operator_impls("Resolve", owner).is_some());
            let count = match leaf.codes {
                true => 1,
                false => leaf.value / bits,
            };
            parts.extend((0..count).map(|position| CompositePart {
                offset: from + position * bits,
                bits,
                vector: leaf.codes.then_some(leaf.value),
                resolves,
            }));
        }
    }

    /// Whether `signal` is an array of vectors or structs in one signal, some
    /// part of which resolves among several drivers.
    fn composite_resolves(&self, signal: u32) -> bool {
        let Some(element) = self.signal_composite(SignalId(signal)) else {
            return false;
        };
        let mut parts = Vec::new();
        self.push_parts(element, 0, &mut parts);
        parts.iter().any(|part| part.resolves)
    }

    /// The elements of `signal`, an array of vectors or structs, that more
    /// than one of `writers` writes in a part without a `Resolve`, by name.
    fn unresolved_elements(
        &self,
        signal: SignalId,
        writers: &std::collections::BTreeMap<u32, Vec<(u32, u32)>>,
    ) -> Vec<(String, std::collections::BTreeSet<u32>)> {
        let parts = self.composite_parts(signal);
        let writers = (writers.iter())
            .filter_map(|(&ctx, written)| {
                let mut bits = Vec::new();
                for part in parts.iter().filter(|part| !part.resolves) {
                    for &(high, low) in written {
                        let (high, low) =
                            (high.min(part.offset + part.bits - 1), low.max(part.offset));
                        if low <= high {
                            add_bits(&mut bits, (high, low));
                        }
                    }
                }
                (!bits.is_empty()).then_some((ctx, bits))
            })
            .collect();
        self.contested_elements(signal, &writers)
    }

    /// A signal like `signal` for the item `index` to write instead: what it
    /// drives of it.
    fn contribution_signal(&mut self, signal: SignalId, index: usize, n: usize) -> SignalId {
        let id = SignalId(self.out.signals.len() as u32);
        let mut contribution = self.out.signals[signal.0 as usize].clone();
        contribution.path = format!("{}$driver{n}", contribution.path);
        // What an item writes through an `inout` port is the port's driver:
        // it starts with what the port does, not with what the net it is
        // connected to is declared with (IEEE 1076, 14.7.3.2).
        // The driver of a port on a part of a signal is one of what the item
        // writes as the port.
        let item = &mut self.out.procedural_items[index];
        let written = (item.contributions.iter()).position(|(_, drive)| *drive == signal);
        let written = written.map_or(signal, |at| item.contributions.remove(at).0);
        let port = item.aliases.iter().find(|(_, net)| *net == written);
        let start = port.map_or(signal, |(port, _)| *port);
        contribution.init = self.out.signals[start.0 as usize].init.clone();
        self.out.signals.push(contribution);
        self.type_like(id, signal);
        if self.out.meta_of.contains_key(&signal.0) {
            let companion = self.out.meta_of.get(&start.0);
            let init =
                companion.map(|&companion| self.out.signals[companion as usize].init.clone());
            self.ensure_meta_companion(id, init.unwrap_or_else(|| vec![0]));
        }
        (self.out.procedural_items[index].contributions).push((written, id));
        id
    }

    /// Give the added signal `id` the type of `like`, which decides how its
    /// drivers resolve and how it is laid out.
    pub(super) fn type_like(&mut self, id: SignalId, like: SignalId) {
        let (path, from) = (
            self.out.signals[id.0 as usize].path.clone(),
            &self.out.signals[like.0 as usize].path,
        );
        if let Some(layout) = self.out.source_layouts.get(from).cloned() {
            self.out.source_layouts.entry(path).or_insert(layout);
        }
        if let Some(ty) = self.sig_type.get(&like.0).copied() {
            self.sig_type.insert(id.0, ty);
        }
        if let Some(element) = self.out.array_element_enums.get(&like.0).cloned() {
            self.out.array_element_enums.insert(id.0, element);
        }
        if let Some(elements) = self.code_elements.get(&like.0).copied() {
            self.code_elements.insert(id.0, elements);
        }
        if let Some(elements) = self.composite_elements.get(&like.0).cloned() {
            self.composite_elements.insert(id.0, elements);
        }
    }

    /// Report a signal whose type has a `Resolve` that no process can fold.
    pub(super) fn report_no_resolve(&mut self, signal: SignalId) {
        let owner = (self.element_resolve(signal.0))
            .or_else(|| self.code_resolve(signal.0))
            .or_else(|| self.sig_type.get(&signal.0).copied());
        let ty = owner.map(|owner| self.type_key(owner)).unwrap_or_default();
        let declared = &self.out.signals[signal.0 as usize];
        let (path, span) = (declared.path.clone(), declared.declaration_span);
        self.sink.emit(
            crate::diag::Diagnostic::error(format!(
                "could not inline `impl Resolve for {ty}` folding `{path}`"
            ))
            .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
            .at(span)
            .help("the Resolve implementation must have a finite hardware form"),
        );
    }
}
