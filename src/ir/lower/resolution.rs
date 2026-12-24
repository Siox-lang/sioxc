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
    /// The code of what nothing drives, where its type has a `Resolve`.
    neutral: Option<u64>,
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

    /// Spec 3.14 + Resolve: a signal driven from several contexts folds each
    /// context's contribution (its override chain over a 'Z' base) through
    /// the type's `Resolve` impl; a type without one is unresolved, and
    /// parallel drivers are an elaboration error.
    /// A register written from more than one process (or from a process and
    /// a concurrent statement) is several drivers, as a combinational net
    /// is. Only combinational drivers were ever compared, so two clocked
    /// writers silently became last-wins: `pa: v = a; pb: v = b;` on a `Bit`
    /// kept `b` with no E-P014, and two processes clocking disjoint slices of
    /// an `unsigned` clobbered each other's half.
    // ponytail: a resolved type is rejected too, rather than resolved; that
    // needs one register per process, combined like the combinational case.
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
        for (target, mut contexts) in clocked {
            let events: BTreeSet<u32> = contexts.keys().copied().collect();
            let declared = self.out.signals[target as usize].declaration_span;
            // The continuous writers count as one more.
            let mut continuous = None;
            for driver in written.iter().filter(|write| !write.clocked) {
                if driver.target.0 == target && !events.contains(&driver.ctx) {
                    let ctx = *continuous.get_or_insert(driver.ctx);
                    let site = driver.span.unwrap_or(declared);
                    let writes = contexts.entry(ctx).or_insert((site, Vec::new()));
                    (all(&driver.part).into_iter()).for_each(|bits| add_bits(&mut writes.1, bits));
                }
            }
            if contexts.len() < 2 {
                continue;
            }
            let resolved = self.resolves(target);
            let parts = (contexts.iter())
                .map(|(&ctx, (_, part))| (ctx, part.clone()))
                .collect();
            for (path, writers) in self.contested_elements(SignalId(target), &parts) {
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
                self.sink.emit(diagnostic.help(if resolved {
                    "each process is a separate driver; registers do not resolve across \
                     processes yet, so write this one from a single process"
                } else {
                    "each process is a separate driver, and only one source may drive a \
                     register: write it from a single process"
                }));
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
        let sites: Vec<(crate::diag::Span, String)> = contexts
            .iter()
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
    /// Every activation of an item that writes such bits continuously starts
    /// its contribution to them from the neutral value: beside others, it
    /// contributes nothing where it does not write. A bit only one item writes
    /// holds what it wrote, as a VHDL driver does, whether or not an
    /// activation writes it again and whoever writes the elements beside it.
    /// So items that each write elements of their own write the signal itself.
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
            self.release_vectors(signal, &items);
            if conflicts.contains(&target)
                || !self.resolves(target) && !self.composite_resolves(target)
            {
                continue;
            }
            self.release_unwritten(signal, &items);
            let overlaps: Vec<_> = (items.iter())
                .map(|&index| self.bits_others_write(signal, index, &items))
                .collect();
            if overlaps.iter().all(Option::is_none) {
                continue;
            }
            let mut driven = Vec::new();
            for ((n, &index), overlap) in items.iter().enumerate().zip(overlaps) {
                if let ItemBody::Copy { from, .. } = self.out.procedural_items[index].body {
                    absorbed.insert(index);
                    driven.push(from);
                    continue;
                }
                let contribution = self.contribution_signal(signal, index, n);
                driven.push(contribution);
                if let Some(overlap) = overlap {
                    self.release_contribution(signal, contribution, index, &overlap);
                }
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
            neutral: Vec::new(),
        };
        self.out.procedural_items.push(item);
    }

    /// Start the elements that nothing writes of each vector in `signal`, an
    /// array of vectors or structs that `items` write, all
    /// high impedance, as those of a vector of its own are. A vector nothing
    /// writes any of keeps its value.
    fn release_vectors(&mut self, signal: SignalId, items: &[usize]) {
        let Some(element) = self.signal_composite(signal) else {
            return;
        };
        let (width, field) = (
            self.out.signals[signal.0 as usize].width,
            self.signal_field(signal),
        );
        let mut written = Vec::new();
        for &index in items {
            let bits = self.item_bits(signal, index);
            bits.into_iter()
                .for_each(|bits| add_bits(&mut written, bits));
        }
        let written = |bit: u32| (written.iter()).any(|&(high, low)| (low..=high).contains(&bit));
        let mut released = Vec::new();
        for leaf in self
            .element_leaves(element)
            .iter()
            .filter(|leaf| leaf.codes)
        {
            let neutral = (self.element_owner(&leaf.layout))
                .map(|element| self.free_fns.impl_owner_of(element))
                .filter(|element| self.operator_impls("Resolve", *element).is_some())
                .and_then(|element| self.logic_encoding(&self.type_key(element)))
                .and_then(|encoding| {
                    let code = encoding.high_impedance_value()?;
                    Some(encoding.packed(&vec![code; leaf.value as usize]))
                });
            let Some((plane, codes)) = neutral else {
                continue;
            };
            for from in (0..width / field).map(|position| position * field + leaf.offset) {
                let free: Vec<u32> = (0..leaf.value).filter(|bit| !written(from + bit)).collect();
                if free.len() == leaf.value as usize {
                    continue;
                }
                for bit in free {
                    released.push((plane.clone(), bit, from + bit));
                    for part in crate::ir::storage::companion_parts(leaf.value, bit, 1) {
                        let at = from + leaf.value + part.whole;
                        released.push((codes.clone(), part.whole, at));
                    }
                }
            }
        }
        if released.is_empty() {
            return;
        }
        let init = &mut self.out.signals[signal.0 as usize].init;
        init.resize(init.len().max(width.div_ceil(64) as usize), 0);
        for (value, from, at) in released {
            copy_bits(&value, from, init, at, 1);
        }
    }

    /// The bits `(high, low)` of `signal` that the procedural item `index`,
    /// one of the `items` that write it, writes beside another: empty for all
    /// of it, and `None` where it writes alone.
    fn bits_others_write(
        &self,
        signal: SignalId,
        index: usize,
        items: &[usize],
    ) -> Option<Vec<(u32, u32)>> {
        let width = self.out.signals[signal.0 as usize].width;
        let others: Vec<_> = (items.iter().filter(|&&other| other != index))
            .flat_map(|&other| self.item_bits(signal, other))
            .collect();
        let own = self.item_bits(signal, index);
        let mut shared = Vec::new();
        for (high, low) in others {
            for &(own_high, own_low) in &own {
                let (high, low) = (high.min(own_high), low.max(own_low));
                if low <= high {
                    add_bits(&mut shared, (high, low));
                }
            }
        }
        match shared.as_slice() {
            [] => None,
            [(high, 0)] if high + 1 == width => Some(Vec::new()),
            _ => {
                shared.sort_unstable();
                Some(shared)
            }
        }
    }

    /// Start the elements of the vector `signal` that none of `items` writes
    /// as high impedance: nothing drives them. Where a clock updates others of
    /// them, they keep what they are declared with.
    fn release_unwritten(&mut self, signal: SignalId, items: &[usize]) {
        let clocked = |&index: &usize| {
            let registers = &self.out.procedural_items[index].registers;
            registers.contains(&signal)
        };
        if items.iter().any(clocked) {
            return;
        }
        let element = self.element_resolve(signal.0);
        let encoding = (element.and_then(|element| self.logic_encoding(&self.type_key(element))))
            .filter(|encoding| encoding.binary_ops.contains_key("resolve"));
        let Some((encoding, code)) =
            encoding.and_then(|encoding| Some((encoding, encoding.high_impedance_value()?)))
        else {
            return;
        };
        let width = self.out.signals[signal.0 as usize].width;
        let written: Vec<_> = (items.iter())
            .flat_map(|&index| self.item_bits(signal, index))
            .collect();
        let mut runs = Vec::new();
        written.iter().for_each(|&bits| add_bits(&mut runs, bits));
        runs.sort_unstable();
        let mut unwritten = Vec::new();
        let mut from = 0;
        for (high, low) in runs {
            if from < low {
                unwritten.push((from, low - from));
            }
            from = high + 1;
        }
        if from < width {
            unwritten.push((from, width - from));
        }
        if unwritten.is_empty() {
            return;
        }
        // Every element released, in the signal and in its companion.
        let (value, companion) = encoding.packed(&vec![code; width as usize]);
        let init = &mut self.out.signals[signal.0 as usize].init;
        init.resize(init.len().max(width.div_ceil(64) as usize), 0);
        for &(low, bits) in &unwritten {
            copy_bits(&value, low, init, low, bits);
        }
        let stored = self.driven_companion(signal);
        let stored = &mut self.out.signals[stored as usize];
        let words = stored.width.div_ceil(64) as usize;
        stored.init.resize(stored.init.len().max(words), 0);
        for &(low, bits) in &unwritten {
            for part in crate::ir::storage::companion_parts(width, low, bits) {
                copy_bits(
                    &companion,
                    part.whole,
                    &mut stored.init,
                    part.whole,
                    part.width,
                );
            }
        }
    }

    /// Release what the item `index` writes of `signal` beside others, the
    /// bits `overlap` or all of it, whenever it runs: its `contribution` to
    /// them is then what it writes and no more. A part of an array of vectors
    /// or structs that has no `Resolve` has one writer, and is left alone.
    fn release_contribution(
        &mut self,
        signal: SignalId,
        contribution: SignalId,
        index: usize,
        overlap: &[(u32, u32)],
    ) {
        let item = &self.out.procedural_items[index];
        if !item.writes.contains(&signal) {
            return;
        }
        if self.signal_composite(signal).is_none() {
            let element = self.element_resolve(signal.0);
            let ty = element
                .or_else(|| self.code_resolve(signal.0))
                .or_else(|| self.sig_type.get(&signal.0).copied());
            let ty = ty.map(|ty| self.type_key(ty)).unwrap_or_default();
            let start = NeutralStart {
                signal: contribution,
                code: self.neutral_code(&ty),
                part: overlap.to_vec(),
            };
            self.out.procedural_items[index].neutral.push(start);
            return;
        }
        let parts = self.composite_parts(signal);
        let overlap = match overlap {
            [] => vec![(self.out.signals[signal.0 as usize].width - 1, 0)],
            part => part.to_vec(),
        };
        // The parts of each code together.
        let mut released: Vec<NeutralStart> = Vec::new();
        for part in &parts {
            let Some(code) = part.neutral else {
                continue;
            };
            let (low, high) = (part.offset, part.offset + part.bits - 1);
            for &(h, l) in &overlap {
                let bits = (h.min(high), l.max(low));
                if bits.0 < bits.1 {
                    continue;
                }
                match (released.iter_mut()).find(|start| start.code == code) {
                    Some(start) => add_bits(&mut start.part, bits),
                    None => released.push(NeutralStart {
                        signal: contribution,
                        code,
                        part: vec![bits],
                    }),
                }
            }
        }
        (self.out.procedural_items[index].neutral).extend(released);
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
            let neutral = (owner.map(|owner| self.free_fns.impl_owner_of(owner)))
                .filter(|owner| self.operator_impls("Resolve", *owner).is_some())
                .map(|owner| self.neutral_code(&self.type_key(owner)));
            let count = match leaf.codes {
                true => 1,
                false => leaf.value / bits,
            };
            parts.extend((0..count).map(|position| CompositePart {
                offset: from + position * bits,
                bits,
                vector: leaf.codes.then_some(leaf.value),
                neutral,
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
        parts.iter().any(|part| part.neutral.is_some())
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
                for part in parts.iter().filter(|part| part.neutral.is_none()) {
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
        self.out.signals.push(contribution);
        self.type_like(id, signal);
        if let Some(&companion) = self.out.meta_of.get(&signal.0) {
            let init = self.out.signals[companion as usize].init.clone();
            self.ensure_meta_companion(id, init);
        }
        (self.out.procedural_items[index].contributions).push((signal, id));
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

    /// The code a driver of `ty` has where it drives nothing.
    fn neutral_code(&self, ty: &str) -> u64 {
        self.logic_encoding(ty)
            .and_then(LogicEncoding::high_impedance_value)
            .or_else(|| self.out.new_defaults.get(ty).copied())
            .unwrap_or(0)
    }
}

/// Copy `width` bits of `from`, at bit `from_at` on, to bit `to_at` of `to`.
fn copy_bits(from: &[u64], from_at: u32, to: &mut [u64], to_at: u32, width: u32) {
    for bit in 0..width {
        let (read, write) = ((from_at + bit) as usize, (to_at + bit) as usize);
        let set = (from.get(read / 64)).is_some_and(|word| word >> (read % 64) & 1 == 1);
        let mask = 1 << (write % 64);
        if set {
            to[write / 64] |= mask;
        } else {
            to[write / 64] &= !mask;
        }
    }
}
