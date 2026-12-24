//! Constructor binding and post-lowering driver/vector resolution.

use super::element_writers::add_bits;
use super::source_values::ElementInput;
use super::*;
use crate::ir::logic_planes::{every_code, Elementwise};
use crate::ir::storage::CODE_GROUPS;

/// What is a signal of its own outside an array of vectors or structs: a
/// vector, or one code or number.
#[derive(Clone)]
struct CompositePart {
    /// Its lowest bit in the signal, and its bits: a vector's codes too.
    offset: u32,
    bits: u32,
    /// The elements of a vector stored with its codes.
    vector: Option<u32>,
    /// How several drivers of it resolve, where its type says.
    resolve: Option<PartResolve>,
}

/// The type whose `Resolve` folds the drivers of a [`CompositePart`].
#[derive(Clone)]
struct PartResolve {
    element: ImplOwner,
    /// The code of an element that nothing drives, and the part all of it.
    code: u64,
    neutral: Vec<u64>,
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
        let companions: BTreeSet<u32> = self.out.meta_of.values().copied().collect();
        for (target, mut contexts) in clocked {
            if companions.contains(&target) {
                continue;
            }
            let events: BTreeSet<u32> = contexts.keys().copied().collect();
            let declared = self.out.signals[target as usize].declaration_span;
            // The continuous writers count as one more.
            let mut continuous = None;
            for driver in written.iter().filter(|write| !write.clocked) {
                // A contribution's stand-in: the item's own writes are read.
                if self.standin_contexts.contains(&driver.ctx) {
                    continue;
                }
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

    /// Several sources driving a signal with no `Resolve` where one of them
    /// is a procedural item: reported as resolution reports the others,
    /// which never sees the item's own writes.
    pub(super) fn report_item_conflicts(&mut self) {
        use std::collections::{BTreeMap, BTreeSet};
        let items: Vec<item_writes::Written> = (self.item_written().into_iter())
            .filter(|write| !write.clocked)
            .collect();
        if items.is_empty() {
            return;
        }
        let procedural: BTreeSet<u32> = items.iter().map(|write| write.ctx).collect();
        let companions: BTreeSet<u32> = self.out.meta_of.values().copied().collect();
        let mut by_target: BTreeMap<u32, BTreeMap<u32, Vec<(u32, u32)>>> = BTreeMap::new();
        let drivers = (self.hardware.drivers.iter())
            .filter(|driver| !self.standin_contexts.contains(&driver.ctx))
            .map(|driver| (driver.target, driver.ctx, &driver.part))
            .chain((items.iter()).map(|write| (write.target, write.ctx, &write.part)));
        for (target, ctx, part) in drivers {
            let bits = (by_target.entry(target.0).or_default())
                .entry(ctx)
                .or_default();
            match part.as_slice() {
                [] => add_bits(bits, (u32::MAX, 0)),
                part => part.iter().for_each(|&part| add_bits(bits, part)),
            }
        }
        for (target, contexts) in by_target {
            if contexts.len() < 2
                || companions.contains(&target)
                || self.resolves(target)
                || self.composite_resolves(target)
                || contexts.keys().all(|ctx| !procedural.contains(ctx))
            {
                continue;
            }
            for (path, writers) in self.contested_elements(SignalId(target), &contexts) {
                if writers.iter().any(|ctx| procedural.contains(ctx)) {
                    self.report_conflicting_sources(SignalId(target), &path, &writers);
                }
            }
        }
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

    pub(super) fn resolve_driver_contexts(&mut self) {
        use std::collections::BTreeMap;
        // target -> ctx -> ordered driver indices
        let mut by_target: BTreeMap<u32, BTreeMap<u32, Vec<usize>>> = BTreeMap::new();
        for (i, d) in self.hardware.drivers.iter().enumerate() {
            by_target
                .entry(d.target.0)
                .or_default()
                .entry(d.ctx)
                .or_default()
                .push(i);
        }
        // Drivers that disagree give an unknown, whatever each of them holds.
        // What they read needs its companion now: without it, a disabled
        // tristate output's "ZZZZ" folds as "0000".
        for (&target, contexts) in &by_target {
            if contexts.len() > 1 && self.element_resolve(target).is_some() {
                self.driven_companion(SignalId(target));
            }
        }
        self.discover_companions();
        let mut replaced = Vec::new();
        for (t, ctxs) in &by_target {
            // Metavalue companions are an implementation plane of their parent
            // signal. The parent's element-wise Resolve replaces their drivers
            // together; diagnosing the temporary per-context companion drivers
            // as an independent unresolved net would be a false conflict.
            if self.out.meta_of.values().any(|companion| companion == t) {
                continue;
            }
            if ctxs.len() < 2 {
                continue;
            }
            let owner = self.sig_type.get(t).copied();
            // The type's name, for output tables and messages only.
            let ty = owner.map(|owner| self.type_key(owner)).unwrap_or_default();
            let element_resolve = self.element_resolve(*t);
            // An array of vectors in one signal resolves where its contexts
            // write the same element, and only there.
            let composite = self.composite_elements.contains_key(t);
            let has_resolve = self.resolves(*t) && !composite;
            let path = self.out.signals[*t as usize].path.clone();
            let declaration_span = self.out.signals[*t as usize].declaration_span;
            let mut labels: Vec<String> = ctxs
                .keys()
                .filter_map(|context| self.out.process_labels.get(context).cloned())
                .collect();
            labels.sort();
            labels.dedup();
            if !has_resolve {
                let parts = (ctxs.iter())
                    .map(|(&ctx, drivers)| {
                        let mut bits = Vec::new();
                        for &index in drivers {
                            match self.hardware.drivers[index].part.as_slice() {
                                [] => add_bits(&mut bits, (u32::MAX, 0)),
                                part => part.iter().for_each(|&part| add_bits(&mut bits, part)),
                            }
                        }
                        (ctx, bits)
                    })
                    .collect();
                let contested = self.contested_elements(SignalId(*t), &parts);
                if composite && !contested.is_empty() && self.composite_resolves(*t) {
                    let conflicts = self.unresolved_elements(SignalId(*t), &parts);
                    if !conflicts.is_empty() {
                        for (path, writers) in conflicts {
                            self.report_conflicting_sources(SignalId(*t), &path, &writers);
                        }
                        continue;
                    }
                    self.last_ctx += 1;
                    let resolved_ctx = self.last_ctx;
                    if let Some(owner) = ctxs
                        .keys()
                        .find_map(|ctx| self.hardware.context_paths.get(ctx))
                        .cloned()
                    {
                        self.hardware.context_paths.insert(resolved_ctx, owner);
                    }
                    match self.resolve_composite_contexts(SignalId(*t), ctxs) {
                        Ok(value) => {
                            // What the drivers disagree on is a metavalue.
                            self.composite_inputs.insert(*t);
                            replaced.push((*t, value, labels, resolved_ctx));
                        }
                        Err(element) => {
                            self.report_no_resolve(&self.type_key(element), &path, declaration_span)
                        }
                    }
                    continue;
                }
                for (path, writers) in contested {
                    self.report_conflicting_sources(SignalId(*t), &path, &writers);
                }
                continue;
            }
            // Each resolved target is an independent implicit source context.
            // A shared synthetic context zero would merge unrelated targets
            // (even from different test roots) into one canonical CFG.
            self.last_ctx += 1;
            let resolved_ctx = self.last_ctx;
            if let Some(owner) = ctxs
                .keys()
                .find_map(|ctx| self.hardware.context_paths.get(ctx))
                .cloned()
            {
                self.hardware.context_paths.insert(resolved_ctx, owner);
            }
            // A forwarded array Resolve operates per element and preserves the
            // separate value/discriminant planes.
            if let Some(element) = element_resolve {
                let width = self.out.signals[*t as usize].width;
                // Folding unrolls per element, so an operand it repeats is
                // hoisted rather than deep-copied `width` times. Nothing
                // between the arm and the flush creates a signal.
                self.arm_meta_temps(resolved_ctx, declaration_span, None);
                let folded = self.resolve_vector_contexts(ctxs, width, element);
                let element = self.type_key(element);
                self.flush_meta_temps();
                if let Some((value, meta)) = folded {
                    let explicit = source_values::ExplicitMeta {
                        elements: width,
                        meta,
                    };
                    let value = self.with_metavalues(&value, explicit, declaration_span);
                    replaced.push((*t, value, labels, resolved_ctx));
                } else {
                    self.sink.emit(
                        crate::diag::Diagnostic::error(format!(
                            "could not instantiate element-wise `impl Resolve for {element}[]` folding `{path}`"
                        ))
                        .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                        .at(declaration_span)
                        .help(
                            "the element Resolve implementation must have a finite hardware form",
                        ),
                    );
                }
                continue;
            }

            if let Some(element) = self.code_resolve(*t) {
                match self.resolve_code_contexts(SignalId(*t), ctxs, element) {
                    Some(value) => replaced.push((*t, value, labels, resolved_ctx)),
                    None => {
                        self.report_no_resolve(&self.type_key(element), &path, declaration_span);
                    }
                }
                continue;
            }

            // Each context: fold its drivers (later overrides) over a 'Z' base.
            let neutral = self.neutral_code(&ty);
            let mut contributions = Vec::new();
            for idxs in ctxs.values() {
                let mut acc = Expr::Const(neutral);
                for &i in idxs {
                    let d = &self.hardware.drivers[i];
                    acc = match &d.cond {
                        None => d.expr.clone(),
                        Some(c) => {
                            self.source_select(c, &d.expr, &acc, d.span.unwrap_or(declaration_span))
                        }
                    };
                }
                contributions.push(acc);
            }
            // Pairwise resolve through a compact source-derived table for a
            // logic enum, or through the ordinary inlined impl for any other
            // user type.
            let mut it = contributions.into_iter();
            let mut folded = it.next().unwrap();
            for c in it {
                let layout = self.out.source_layouts.get(&path);
                let resolved = owner.and_then(|owner| {
                    self.resolve_pair(owner, folded.clone(), c, declaration_span, layout)
                });
                match resolved {
                    Some(r) => folded = r,
                    None => {
                        self.report_no_resolve(&ty, &path, declaration_span);
                        break;
                    }
                }
            }
            replaced.push((*t, folded, labels, resolved_ctx));
        }
        for (t, expr, labels, ctx) in replaced {
            self.hardware.drivers.retain(|d| d.target.0 != t);
            if !labels.is_empty() {
                self.out.resolved_process_labels.insert(t, labels);
            }
            self.hardware.drivers.push(Driver {
                span: self.cur_span,
                target: SignalId(t),
                cond: None,
                expr,
                ctx,
                part: Vec::new(),
            });
        }
    }

    /// Give each procedural item that writes a resolved signal beside other
    /// drivers a signal of its own to write, its contribution, and drive the
    /// signal from that as a concurrent assignment would: the contexts then
    /// fold through `Resolve` as any do. Every activation of an item that
    /// writes one continuously starts its contribution from the neutral
    /// value: beside others, it contributes nothing where it does not write.
    ///
    /// An element only one process writes holds what it wrote, as a VHDL
    /// driver does, whether or not an activation writes it again and whoever
    /// writes the elements beside it. The elements nothing writes have no
    /// driver, and start and stay neutral.
    pub(super) fn split_procedural_contributions(&mut self) {
        use std::collections::{BTreeMap, BTreeSet};
        let mut contexts: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        for driver in &self.hardware.drivers {
            (contexts.entry(driver.target.0).or_default()).insert(driver.ctx);
        }
        let mut writers: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (index, item) in self.out.procedural_items.iter().enumerate() {
            for signal in item.writes.iter().chain(&item.registers) {
                writers.entry(signal.0).or_default().push(index);
            }
        }
        for (signal, items) in writers {
            self.release_vectors(SignalId(signal), &items);
            if !self.resolves(signal) && !self.composite_resolves(signal) {
                continue;
            }
            let written = SignalId(signal);
            let overlaps: Vec<_> = (items.iter())
                .map(|&index| self.bits_others_write(written, index, &items))
                .collect();
            let drivers = contexts.get(&signal).map_or(0, BTreeSet::len);
            // Each writes elements of its own: as in VHDL they have one driver
            // each, and there is nothing to resolve.
            let apart = drivers == 0 && overlaps.iter().all(Option::is_none);
            let apart = apart
                .then(|| self.bits_written_apart(written, &items))
                .flatten();
            let shared = items.len() + drivers > 1 && apart.is_none();
            // An array of codes resolves each element as its element type
            // does, as a vector's resolved elements do.
            let element = (self.element_resolve(signal)).or_else(|| self.code_resolve(signal));
            let neutral = match element {
                Some(element) => (self.logic_encoding(&self.type_key(element)))
                    .filter(|encoding| encoding.binary_ops.contains_key("resolve"))
                    .and_then(LogicEncoding::high_impedance_value),
                None if shared => {
                    let ty = self.sig_type.get(&signal).copied();
                    let ty = ty.map(|ty| self.type_key(ty)).unwrap_or_default();
                    Some(self.neutral_code(&ty))
                }
                None => None,
            };
            for ((n, index), overlap) in items.into_iter().enumerate().zip(overlaps) {
                let continuous = self.out.procedural_items[index].writes.contains(&written);
                let neutral = neutral.filter(|_| continuous);
                // Its elements that it writes nowhere drive nothing.
                let driven = match shared {
                    true => self.contribution_signal(written, index, n),
                    false => written,
                };
                if self.signal_composite(written).is_some() {
                    if shared && continuous {
                        self.release_contribution(written, driven, index, overlap);
                    }
                    continue;
                }
                let Some(code) = neutral else {
                    continue;
                };
                let parts = &self.out.procedural_items[index].parts;
                let part = (parts.iter().find(|(signal, _)| *signal == written))
                    .map(|(_, bits)| apart.as_ref().unwrap_or(bits).clone());
                // An element of an array of codes is a value of its own, which
                // starts as any other that nothing drives.
                let released = shared || !self.code_elements.contains_key(&signal);
                if let (Some(bits), true) = (part, released) {
                    self.release_unwritten(written, driven, &bits, code);
                }
                if let Some(part) = overlap {
                    (self.out.procedural_items[index].neutral).push(NeutralStart {
                        signal: driven,
                        code,
                        part,
                    });
                }
            }
        }
    }

    /// The bits `(high, low)` of `signal` that `items`, none of which writes
    /// what another does, write together. `None` where some are clocked, some
    /// are not and some bits are neither's: what nothing drives starts as the
    /// kind of its writer says.
    fn bits_written_apart(&self, signal: SignalId, items: &[usize]) -> Option<Vec<(u32, u32)>> {
        let mut bits = Vec::new();
        for &index in items {
            let parts = &self.out.procedural_items[index].parts;
            let (_, part) = parts.iter().find(|(written, _)| *written == signal)?;
            part.iter().for_each(|&part| add_bits(&mut bits, part));
        }
        let continuous = |&index: &usize| {
            let item = &self.out.procedural_items[index];
            item.writes.contains(&signal)
        };
        let alike = items.iter().all(continuous) || !items.iter().any(continuous);
        let whole = [(self.out.signals[signal.0 as usize].width - 1, 0)];
        (alike || bits == whole).then_some(bits)
    }

    /// Start the elements that nothing writes of each vector in `signal`, an
    /// array of vectors or structs that `items` and its drivers write, all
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
        let mut write = |part: &[(u32, u32)]| match part {
            [] => add_bits(&mut written, (width.saturating_sub(1), 0)),
            part => part.iter().for_each(|&bits| add_bits(&mut written, bits)),
        };
        for &index in items {
            let mut parts = self.out.procedural_items[index].parts.iter();
            write(
                parts
                    .find(|(at, _)| *at == signal)
                    .map_or(&[], |(_, bits)| bits),
            );
        }
        (self.hardware.drivers.iter())
            .filter(|driver| driver.target == signal)
            .for_each(|driver| write(&driver.part));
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
    /// one of the `items` that write it, writes beside another item or a
    /// driver: empty for all of it, and `None` where it writes alone.
    fn bits_others_write(
        &self,
        signal: SignalId,
        index: usize,
        items: &[usize],
    ) -> Option<Vec<(u32, u32)>> {
        let width = self.out.signals[signal.0 as usize].width;
        let all = |part: &[(u32, u32)]| match part {
            [] => vec![(width.saturating_sub(1), 0)],
            part => part.to_vec(),
        };
        let written = |index: usize| {
            let parts = &self.out.procedural_items[index].parts;
            let part = parts.iter().find(|(written, _)| *written == signal);
            all(part.map_or(&[], |(_, bits)| bits))
        };
        let others = (items.iter().filter(|&&other| other != index))
            .flat_map(|&other| written(other))
            .chain(
                (self.hardware.drivers.iter())
                    .filter(|driver| driver.target == signal)
                    .flat_map(|driver| all(&driver.part)),
            );
        let own = written(index);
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

    /// Start the elements of `signal` outside `written`, bits `(high, low)`,
    /// as `code` in `driven`, the signal itself or a contribution to it:
    /// nothing drives them there.
    fn release_unwritten(
        &mut self,
        signal: SignalId,
        driven: SignalId,
        written: &[(u32, u32)],
        code: u64,
    ) {
        let width = self.out.signals[signal.0 as usize].width;
        let field = self.signal_field(signal);
        let codes = vec![code; (width / field) as usize];
        // Every element released, in the signal and in its companion.
        let (value, companion) = if self.code_elements.contains_key(&signal.0) {
            (crate::ir::storage::joined(&codes, field), None)
        } else {
            let encoding = (self.element_resolve(signal.0))
                .and_then(|element| self.logic_encoding(&self.type_key(element)));
            let Some(encoding) = encoding else {
                return;
            };
            let (value, companion) = encoding.packed(&codes);
            (value, Some(companion))
        };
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
        let init = &mut self.out.signals[driven.0 as usize].init;
        init.resize(init.len().max(width.div_ceil(64) as usize), 0);
        for &(low, bits) in &unwritten {
            copy_bits(&value, low, init, low, bits);
        }
        let Some(companion) = companion else {
            return;
        };
        let stored = self.driven_companion(driven);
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

    /// Release what the contribution `driven` of the procedural item `index`
    /// to `signal`, an array of vectors or structs, leaves to others: the
    /// parts it does not write from the start, and those it writes beside
    /// others, `overlap`, whenever it runs. A part without a `Resolve` has one
    /// writer, and is left alone.
    fn release_contribution(
        &mut self,
        signal: SignalId,
        driven: SignalId,
        index: usize,
        overlap: Option<Vec<(u32, u32)>>,
    ) {
        let width = self.out.signals[signal.0 as usize].width;
        let parts = self.composite_parts(signal);
        let whole = |part: &[(u32, u32)]| match part {
            [] => vec![(width - 1, 0)],
            part => part.to_vec(),
        };
        let written = (self.out.procedural_items[index].parts.iter())
            .find(|(at, _)| *at == signal)
            .map_or_else(|| whole(&[]), |(_, bits)| whole(bits));
        let init = &mut self.out.signals[driven.0 as usize].init;
        init.resize(init.len().max(width.div_ceil(64) as usize), 0);
        for (part, resolve) in
            (parts.iter()).filter_map(|part| Some((part, part.resolve.as_ref()?)))
        {
            let mut bits = vec![(part.offset, part.bits)];
            for &(high, low) in &written {
                bits = (bits.into_iter())
                    .flat_map(|(from, count)| {
                        let end = from + count;
                        [
                            (from, low.clamp(from, end)),
                            ((high + 1).clamp(from, end), end),
                        ]
                    })
                    .filter(|(from, end)| from < end)
                    .map(|(from, end)| (from, end - from))
                    .collect();
            }
            for (from, count) in bits {
                copy_bits(&resolve.neutral, from - part.offset, init, from, count);
            }
        }
        let Some(overlap) = overlap.map(|part| whole(&part)) else {
            return;
        };
        // The parts of each code together.
        let mut released: Vec<NeutralStart> = Vec::new();
        for part in &parts {
            let Some(resolve) = &part.resolve else {
                continue;
            };
            let (low, high) = (part.offset, part.offset + part.bits - 1);
            for &(h, l) in &overlap {
                let bits = (h.min(high), l.max(low));
                if bits.0 < bits.1 {
                    continue;
                }
                match (released.iter_mut()).find(|start| start.code == resolve.code) {
                    Some(start) => add_bits(&mut start.part, bits),
                    None => released.push(NeutralStart {
                        signal: driven,
                        code: resolve.code,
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
                    ..part.clone()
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
            let resolve = (owner.map(|owner| self.free_fns.impl_owner_of(owner)))
                .filter(|owner| self.operator_impls("Resolve", *owner).is_some())
                .and_then(|element| {
                    let key = self.type_key(element);
                    let code = self.neutral_code(&key);
                    let neutral = match leaf.codes {
                        true => {
                            let codes = vec![code; leaf.value as usize];
                            let (plane, companion) = self.logic_encoding(&key)?.packed(&codes);
                            let mut neutral = vec![0; bits.div_ceil(64) as usize];
                            copy_bits(&plane, 0, &mut neutral, 0, leaf.value);
                            let rest = bits - leaf.value;
                            copy_bits(&companion, 0, &mut neutral, leaf.value, rest);
                            neutral
                        }
                        false => vec![code],
                    };
                    Some(PartResolve {
                        element,
                        code,
                        neutral,
                    })
                });
            let count = match leaf.codes {
                true => 1,
                false => leaf.value / bits,
            };
            parts.extend((0..count).map(|position| CompositePart {
                offset: from + position * bits,
                bits,
                vector: leaf.codes.then_some(leaf.value),
                resolve: resolve.clone(),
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
        parts.iter().any(|part| part.resolve.is_some())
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
                for part in parts.iter().filter(|part| part.resolve.is_none()) {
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

    /// A signal like `signal` for the procedural item `index` to write
    /// instead, and a driver of `signal` reading it in a context of its own.
    fn contribution_signal(&mut self, signal: SignalId, index: usize, n: usize) -> SignalId {
        let id = SignalId(self.out.signals.len() as u32);
        let mut contribution = self.out.signals[signal.0 as usize].clone();
        let path = std::mem::take(&mut contribution.path);
        contribution.path = format!("{path}$driver{n}");
        if let Some(layout) = self.out.source_layouts.get(&path).cloned() {
            (self.out.source_layouts).insert(contribution.path.clone(), layout);
        }
        self.out.signals.push(contribution);
        if let Some(ty) = self.sig_type.get(&signal.0).cloned() {
            self.sig_type.insert(id.0, ty);
        }
        if let Some(element) = self.out.array_element_enums.get(&signal.0).cloned() {
            self.out.array_element_enums.insert(id.0, element);
        }
        if let Some(&companion) = self.out.meta_of.get(&signal.0) {
            let init = self.out.signals[companion as usize].init.clone();
            self.ensure_meta_companion(id, init);
        }
        self.procedural_driven.insert(id.0);
        let item = &self.out.procedural_items[index];
        let (span, owner, label) = (item.span, item.path.clone(), item.label.clone());
        let part = (item.parts.iter())
            .find(|(written, _)| *written == signal)
            .map(|(_, bits)| bits.clone())
            .unwrap_or_default();
        self.last_ctx += 1;
        let ctx = self.last_ctx;
        self.hardware.context_paths.insert(ctx, owner);
        self.ctx_span.insert(ctx, span);
        if let Some(label) = label {
            self.out.process_labels.insert(ctx, label);
        }
        let expr = (self.source_values.borrow_mut()).signal(id, ProcessSignalState::Current, span);
        self.standin_contexts.insert(ctx);
        self.hardware.drivers.push(Driver {
            span: Some(span),
            target: signal,
            cond: None,
            expr,
            ctx,
            part,
        });
        self.out.procedural_items[index]
            .contributions
            .push((signal, id));
        id
    }

    fn report_no_resolve(&mut self, ty: &str, path: &str, span: crate::diag::Span) {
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

    /// Two drivers of `ty` resolved: through a compact source-derived table for
    /// a logic enum, or through the inlined impl for any other type.
    fn resolve_pair(
        &self,
        ty: ImplOwner,
        left: Expr,
        right: Expr,
        span: crate::diag::Span,
        layout: Option<&SourceLayout>,
    ) -> Option<Expr> {
        let table = self
            .logic_encoding(&self.type_key(ty))
            .and_then(|encoding| encoding.binary_ops.get("resolve"));
        match table {
            Some(table) => {
                let mut arena = self.source_values.borrow_mut();
                Some(arena.binary_table(&left, &right, table, span))
            }
            None => self.inline_resolve(ty, left, right, span, layout),
        }
    }

    /// The value of an array of codes that several contexts drive. Each element
    /// resolves among the contexts that write it, as a signal of its own does:
    /// one that a single context writes takes what it writes.
    fn resolve_code_contexts(
        &self,
        signal: SignalId,
        contexts: &std::collections::BTreeMap<u32, Vec<usize>>,
        element: ImplOwner,
    ) -> Option<Expr> {
        let span = self.out.signals[signal.0 as usize].declaration_span;
        let field = self.signal_field(signal);
        let count = self.out.signals[signal.0 as usize].width / field;
        let drivers = |indices: &[usize]| -> Vec<&Driver> {
            (indices.iter())
                .map(|&index| &self.hardware.drivers[index])
                .collect()
        };
        let writers = |position: u32| -> Vec<u32> {
            let (hi, lo) = ElementSpan::one(position, field).bits();
            let writes = |driver: &&Driver| {
                driver.part.is_empty() || driver.part.iter().any(|&(h, l)| l <= lo && hi <= h)
            };
            (contexts.iter())
                .filter(|(_, indices)| drivers(indices).iter().any(writes))
                .map(|(&context, _)| context)
                .collect()
        };
        // From the first element to the last, as they are joined: the elements
        // the same contexts write, together.
        let mut parts: Vec<(ElementSpan, Vec<u32>)> = Vec::new();
        for position in (0..count).rev() {
            let writers = writers(position);
            match parts.last_mut() {
                Some((part, same)) if *same == writers && writers.len() < 2 => {
                    part.right = position;
                }
                _ => parts.push((ElementSpan::one(position, field), writers)),
            }
        }
        let neutral = Expr::Const(self.neutral_code(&self.type_key(element)));
        let layout = self.named_source_layout(element, span);
        let mut joined: Option<Expr> = None;
        for (part, writers) in parts {
            let (hi, lo) = part.bits();
            let value = match writers.as_slice() {
                [] | [_] => {
                    let drivers = writers
                        .first()
                        .map_or(Vec::new(), |at| drivers(&contexts[at]));
                    let whole = (drivers.iter()).fold(self.held(signal), |before, driver| {
                        self.driven(driver, driver.expr.clone(), &before, span)
                    });
                    let mut arena = self.source_values.borrow_mut();
                    arena.raw_slice(&whole, hi, lo, span)
                }
                writers => {
                    let mut seen = HashMap::new();
                    let mut resolved = None;
                    for context in writers {
                        let contribution = (drivers(&contexts[context]).iter())
                            .filter(|driver| {
                                let part = &driver.part;
                                part.is_empty() || part.iter().any(|&(h, l)| l <= lo && hi <= h)
                            })
                            .fold(neutral.clone(), |before, driver| {
                                let written = self.contribution(
                                    &driver.expr,
                                    (hi, lo),
                                    &[lo],
                                    &neutral,
                                    span,
                                    &mut seen,
                                );
                                self.driven(driver, written, &before, span)
                            });
                        resolved = Some(match resolved {
                            None => contribution,
                            Some(left) => self.resolve_pair(
                                element,
                                left,
                                contribution,
                                span,
                                layout.as_ref(),
                            )?,
                        });
                    }
                    resolved?
                }
            };
            joined = Some(match joined {
                None => value,
                Some(higher) => self.join_elements(&higher, &value, part.width(), span),
            });
        }
        joined
    }

    /// The value of an array of vectors or structs in one signal that several
    /// contexts drive. Each part of each element resolves among the contexts
    /// that write it, as a signal of its own does: one that a single context
    /// writes takes what it writes. The type whose `Resolve` has no hardware
    /// form otherwise.
    fn resolve_composite_contexts(
        &self,
        signal: SignalId,
        contexts: &std::collections::BTreeMap<u32, Vec<usize>>,
    ) -> Result<Expr, ImplOwner> {
        let span = self.out.signals[signal.0 as usize].declaration_span;
        let (width, field) = (
            self.out.signals[signal.0 as usize].width,
            self.signal_field(signal),
        );
        let parts = self.composite_parts(signal);
        let drivers = |indices: &[usize]| -> Vec<&Driver> {
            (indices.iter())
                .map(|&index| &self.hardware.drivers[index])
                .collect()
        };
        let writes = |driver: &Driver, (hi, lo): (u32, u32)| {
            driver.part.is_empty() || driver.part.iter().any(|&(h, l)| l <= hi && lo <= h)
        };
        // From the last part to the first, as they are joined: those the same
        // single context writes, together. Each has the padding above it.
        let mut runs: Vec<((u32, u32), &CompositePart, Vec<u32>)> = Vec::new();
        let mut hi = width - 1;
        for part in parts.iter().rev() {
            let bits = (part.offset + part.bits - 1, part.offset);
            let writers: Vec<u32> = (contexts.iter())
                .filter(|(_, indices)| drivers(indices).iter().any(|driver| writes(driver, bits)))
                .map(|(&context, _)| context)
                .collect();
            let top = std::mem::replace(&mut hi, part.offset.saturating_sub(1));
            match runs.last_mut() {
                Some((run, _, same)) if *same == writers && writers.len() < 2 => run.1 = bits.1,
                _ => runs.push(((top, bits.1), part, writers)),
            }
        }
        let mut joined: Option<Expr> = None;
        for ((hi, lo), part, writers) in runs {
            let value = match (writers.as_slice(), &part.resolve) {
                (writers @ [_, _, ..], Some(resolve)) => {
                    let bits = (lo + part.bits - 1, lo);
                    // Where a write of some of its element starts.
                    let element = lo / field * field;
                    let starts: Vec<u32> = (parts.iter())
                        .map(|part| part.offset)
                        .filter(|at| (element..element + field).contains(at))
                        .collect();
                    let neutral = words_const(resolve.neutral.clone());
                    let mut seen = HashMap::new();
                    let driven: Vec<Expr> = (writers.iter())
                        .map(|context| {
                            (drivers(&contexts[context]).iter())
                                .filter(|driver| writes(driver, bits))
                                .fold(neutral.clone(), |before, driver| {
                                    let written = self.contribution(
                                        &driver.expr,
                                        bits,
                                        &starts,
                                        &neutral,
                                        span,
                                        &mut seen,
                                    );
                                    self.driven(driver, written, &before, span)
                                })
                        })
                        .collect();
                    let codes = match part.vector {
                        // Stored with its codes, it is its value plane and then
                        // its companion: the codes, as they are resolved.
                        Some(elements) => self
                            .resolve_planes(&driven, elements, resolve.element, span)
                            .map(|(_, codes)| codes),
                        None => {
                            let layout = self.named_source_layout(resolve.element, span);
                            let mut driven = driven.into_iter();
                            let first = driven.next();
                            driven.fold(first, |left, right| {
                                self.resolve_pair(
                                    resolve.element,
                                    left?,
                                    right,
                                    span,
                                    layout.as_ref(),
                                )
                            })
                        }
                    };
                    let codes = codes.ok_or(resolve.element)?;
                    let mut arena = self.source_values.borrow_mut();
                    let codes = arena.raw_slice(&codes, part.bits - 1, 0, span);
                    arena.at_width(&codes, hi - lo + 1, span)
                }
                (writers, _) => {
                    let drivers = (writers.first()).map_or(Vec::new(), |at| drivers(&contexts[at]));
                    let whole = (drivers.iter()).fold(self.held(signal), |before, driver| {
                        self.driven(driver, driver.expr.clone(), &before, span)
                    });
                    let mut arena = self.source_values.borrow_mut();
                    arena.raw_slice(&whole, hi, lo, span)
                }
            };
            joined = Some(match joined {
                None => value,
                Some(higher) => self.join_elements(&higher, &value, hi - lo + 1, span),
            });
        }
        Ok(joined.unwrap_or_else(|| self.held(signal)))
    }

    /// `value` where `driver` applies, else `before`.
    fn driven(&self, driver: &Driver, value: Expr, before: &Expr, span: crate::diag::Span) -> Expr {
        match &driver.cond {
            None => value,
            Some(condition) => {
                self.source_select(condition, &value, before, driver.span.unwrap_or(span))
            }
        }
    }

    /// The bits `hi..=lo` that a driver's value gives a vector in an element,
    /// whose parts start at `starts`: `neutral` where the writes it is made of
    /// leave what the signal held.
    fn contribution(
        &self,
        value: &Expr,
        (hi, lo): (u32, u32),
        starts: &[u32],
        neutral: &Expr,
        span: crate::diag::Span,
        seen: &mut HashMap<ProcessValueId, Expr>,
    ) -> Expr {
        let Expr::Canonical { value: id, .. } = value else {
            return (self.source_values.borrow_mut()).raw_slice(value, hi, lo, span);
        };
        if let Some(known) = seen.get(id) {
            return known.clone();
        }
        let arena = self.source_values.borrow();
        let held = arena.holds.contains(id);
        let fixed = arena.slice_merges.get(id).cloned();
        let dynamic = arena.dynamic_merges.get(id).cloned();
        let choice = match &arena.ir.values[id.0 as usize].kind {
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => Some([*condition, *then_value, *else_value].map(|id| arena.reference(id))),
            _ => None,
        };
        drop(arena);
        let mut below =
            |value: &Expr| self.contribution(value, (hi, lo), starts, neutral, span, seen);
        let part = if held {
            neutral.clone()
        } else if let Some(merge) = fixed.filter(|merge| merge.hi < lo || hi < merge.lo) {
            below(&merge.base)
        } else if let Some(merge) = dynamic {
            // It hits where it starts at a part of the element, itself
            // among them, that holds these bits.
            let mut part = below(&merge.base);
            for &start in starts {
                if lo < start || start + merge.region_width <= hi {
                    continue;
                }
                let at = Expr::Const(u64::from(start));
                let hit = self.source_binary(BinOp::Eq, &merge.position, &at, span);
                let written = (self.source_values.borrow_mut()).raw_slice(
                    &merge.value,
                    hi - start,
                    lo - start,
                    span,
                );
                part = self.source_select(&hit, &written, &part, span);
            }
            part
        } else if let Some([condition, then_value, else_value]) = choice {
            let (then_value, else_value) = (below(&then_value), below(&else_value));
            self.source_select(&condition, &then_value, &else_value, span)
        } else {
            self.source_values
                .borrow_mut()
                .raw_slice(value, hi, lo, span)
        };
        seen.insert(*id, part.clone());
        part
    }

    /// Fold the drivers contributing to one signal through its type's `Resolve`
    /// impl, per element, rather than as one whole-vector expression.
    pub(super) fn resolve_vector_contexts(
        &self,
        contexts: &std::collections::BTreeMap<u32, Vec<usize>>,
        width: u32,
        element: ImplOwner,
    ) -> Option<(Expr, Expr)> {
        let encoding = self.logic_encoding(&self.type_key(element))?;
        let z = encoding.high_impedance_value()?;
        let span = self.meta_temps.borrow().anchor;
        let mut contributions = Vec::new();
        for indices in contexts.values() {
            let codes = vec![z; width as usize];
            let mut meta = source_values::ExplicitMeta::of(&codes).meta;
            for &index in indices {
                let driver = &self.hardware.drivers[index];
                let next_meta = {
                    let mut temps = self.meta_temps.borrow_mut();
                    let outer = temps.cond.clone();
                    let outer_guard = temps.guard;
                    let outer_element = temps.element.replace(self.type_key(element));
                    self.set_meta_guard(&mut temps, driver.cond.clone());
                    let metadata = self.codes(&driver.expr, width, &mut temps);
                    temps.cond = outer;
                    temps.guard = outer_guard;
                    temps.element = outer_element;
                    metadata
                };
                meta = match &driver.cond {
                    None => next_meta,
                    Some(condition) => {
                        let span = driver.span.unwrap_or(span);
                        self.source_select(condition, &next_meta, &meta, span)
                    }
                };
            }
            contributions.push(meta);
        }

        self.resolve_planes(&contributions, width, element, span)
    }

    /// The value and companion planes of a vector of `width` elements of
    /// `element` that `contributions`, each the codes one context drives,
    /// resolve to.
    pub(super) fn resolve_planes(
        &self,
        contributions: &[Expr],
        width: u32,
        element: ImplOwner,
        span: crate::diag::Span,
    ) -> Option<(Expr, Expr)> {
        let encoding = self.enum_encoding(element.0)?;
        let table = encoding.binary_ops.get("resolve");
        if let Some(resolved) =
            table.and_then(|table| self.resolve_groups(contributions, width, encoding, table, span))
        {
            return Some(resolved);
        }
        // One element at a time: through the impl where there is no table,
        // one lookup per element where the table fits no plan.
        let mut value = Expr::Const(0);
        let mut meta = Expr::Const(0);
        // Resolve one element all the way across the contexts before packing
        // it back into the two vector planes. Repacking after every pair and
        // slicing that expression apart for the next context duplicated the
        // whole accumulated vector once per element and grew exponentially.
        for index in 0..width {
            let mut incoming = contributions.iter();
            let first = incoming.next()?;
            let mut result =
                (self.source_values.borrow_mut()).code_element(first, (width, index), span);
            for codes in incoming {
                let right =
                    (self.source_values.borrow_mut()).code_element(codes, (width, index), span);
                result = match table {
                    Some(table) => self
                        .source_values
                        .borrow_mut()
                        .binary_table(&result, &right, table, span),
                    None => self.inline_resolve(element, result, right, span, None)?,
                };
            }
            let arena = &mut *self.source_values.borrow_mut();
            let value_bit = arena.value_bit(&result, encoding, span);
            let shifted = arena.binary(BinOp::Shl, &value_bit, &Expr::Const(index as u64), span);
            value = arena.binary(BinOp::Or, &value, &shifted, span);
            let placed = arena.companion_place(&result, CODE_GROUPS, 1, width, index, span);
            meta = arena.binary(BinOp::Or, &meta, &placed, span);
        }
        Some((value, meta))
    }

    /// What `contributions`, each the codes of `width` elements one context
    /// drives, resolve to through `table`, as one truth table over the groups
    /// of their codes: every element at once, one context after another.
    /// `None` when the encoding fits no plan.
    fn resolve_groups(
        &self,
        contributions: &[Expr],
        width: u32,
        encoding: &LogicEncoding,
        table: &HashMap<(u64, u64), u64>,
        span: crate::diag::Span,
    ) -> Option<(Expr, Expr)> {
        let input = |codes: &Expr| ElementInput(codes.clone());
        let whole = |codes: &Expr| Elementwise::input(input(codes), every_code(encoding));
        let mut contributions = contributions.iter();
        let mut codes = contributions.next()?.clone();
        // What the contexts so far resolve to: a further one reads it as the
        // codes it can hold.
        let mut resolved = whole(&codes);
        let arena = &mut *self.source_values.borrow_mut();
        for next in contributions {
            let both = [&resolved, &whole(next)];
            let expression = Elementwise::binary(table, both, [&codes, next].map(input), encoding);
            let inputs: Vec<(Expr, Expr)> = (expression.inputs())
                .map(|input| arena.stored_of(&input.0, width, span))
                .collect();
            codes = arena.elementwise_planes(&expression, &inputs, width, encoding, span)?;
            resolved = expression;
        }
        let (plane, meta) = arena.stored_of(&codes, width, span);
        let value = arena.number_plane(&plane, &meta, width, encoding, span);
        Some((value, codes))
    }

    /// Inline `impl Resolve for <ty>` over two already-lowered expressions.
    pub(super) fn inline_resolve(
        &self,
        ty: ImplOwner,
        a: Expr,
        b: Expr,
        span: crate::diag::Span,
        layout: Option<&SourceLayout>,
    ) -> Option<Expr> {
        let fns = self.operator_impls("Resolve", ty)?;
        let (f, _, _) = fns.first()?;
        f.body.as_ref()?;
        let mut env: HashMap<String, Val> = HashMap::new();
        env.insert("self".to_string(), Val::Scalar(a));
        if let Some(p) = f.params.iter().find(|p| !p.is_self) {
            if let Some(n) = &p.name {
                env.insert(n.text.clone(), Val::Scalar(b));
            }
        }
        let layout = layout
            .cloned()
            .or_else(|| self.named_source_layout(ty, span));
        let parameters: HashMap<String, SourceLayout> = env
            .keys()
            .filter_map(|name| Some((name.clone(), layout.clone()?)))
            .collect();
        let width = layout.as_ref().and_then(SourceLayout::packed_width);
        let mut saved_types = Vec::new();
        let mut saved_widths = Vec::new();
        for name in env.keys() {
            saved_types.push((
                name.clone(),
                self.param_types.borrow_mut().insert(name.clone(), ty),
            ));
            if let Some(w) = width.filter(|&w| w > 0) {
                saved_widths.push((
                    name.clone(),
                    self.param_widths.borrow_mut().insert(name.clone(), w),
                ));
            }
        }
        let inspection = super::source_bindings::SourceCallInspection {
            result: self.source_function_return_layout(f, &parameters),
            parameters: parameters.clone(),
        };
        let _shapes = self.source_shape_scope(
            parameters,
            f.ret
                .as_ref()
                .map(|ty| self.source_layout(ty, &self.cur_env)),
        );
        let out = self.inline_source_function(f, span, &mut env, Some(&inspection));
        for (name, prev) in saved_types.into_iter().rev() {
            match prev {
                Some(v) => self.param_types.borrow_mut().insert(name, v),
                None => self.param_types.borrow_mut().remove(&name),
            };
        }
        for (name, prev) in saved_widths.into_iter().rev() {
            match prev {
                Some(w) => self.param_widths.borrow_mut().insert(name, w),
                None => self.param_widths.borrow_mut().remove(&name),
            };
        }
        match out? {
            Val::Scalar(e) => Some(e),
            _ => None,
        }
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
