//! Source-defined logic encodings, signal construction, and metavalue planes.

use super::source_values::ElementInput;
use super::*;
use crate::ir::logic_planes::{every_code, Elementwise};
use crate::ir::storage::{
    bits_for, companion_parts, companion_width, counted_codes, field_bits, known_planes_count,
    logic_codes, stored_as, CODE_GROUPS, GROUPS,
};

/// The widest codes an element write at a run-time position changes in one
/// masked write: two words, as wide as the backend shifts a whole value.
const WHOLE_CODES_WRITE: u32 = 128;

/// A guarded companion graph larger than this binds to a temporary. Lower
/// limits bind many large but unchained companions (aggregate writes), whose
/// extra temporaries cost more than they save: 2048 compiled
/// `hardware_aggregate_writes_test` in 27 s against 16 s, 8192 in 16 s while a
/// 200-write chain still compiles in 65 s against 280 s.
const BIND_COMPANION_ABOVE: usize = 8192;

impl<'a> Lowering<'a> {
    /// Read the logic encodings and store each enum as codes: a logic enum as
    /// those [`logic_codes`] gives it, any other as [`counted_codes`]. From
    /// here on a variant's value is its code; [`Design::enum_numbers`] keeps
    /// the way back to the source's number.
    ///
    /// An enum and its newtypes (`Logic` over `ULogic`) convert as they are,
    /// so the base's codes are theirs too.
    pub(super) fn store_codes(&mut self) {
        let mut encodings = self.compute_logic_encodings();
        let numbers: HashMap<String, Vec<u64>> = (self.enum_variants.iter())
            .map(|(name, variants)| (name.clone(), variants.values().copied().collect()))
            .collect();
        for (name, variants) in &mut self.enum_variants {
            let mut root = name;
            let mut seen = std::collections::HashSet::new();
            while let Some(base) = self.enum_bases.get(root).filter(|_| seen.insert(root)) {
                root = base;
            }
            let codes = encodings.get(root).and_then(logic_codes);
            let codes = codes.unwrap_or_else(|| {
                let numbers = numbers.get(root).into_iter().flatten();
                counted_codes(numbers.copied())
            });
            for value in variants.values_mut() {
                *value = codes[value];
            }
            if let Some(first) = self.enum_first_disc.get_mut(name) {
                *first = codes[first];
            }
            // As wide as its codes, however large its numbers are.
            let highest = codes.values().copied().max().unwrap_or(0);
            (self.enum_reprs).insert(name.clone(), field_bits(bits_for(highest)));
            if codes.iter().any(|(number, code)| number != code) {
                let numbers = codes.iter().map(|(&number, &code)| (code, number));
                self.out
                    .enum_numbers
                    .insert(name.clone(), numbers.collect());
            }
        }
        for (name, encoding) in &mut encodings {
            if let Some(numbers) = self.out.enum_numbers.get(name) {
                let codes = numbers.iter().map(|(&code, &number)| (number, code));
                *encoding = stored_as(encoding, &codes.collect());
            }
        }
        self.logic_encodings = encodings;
    }

    /// Elaborate the std-owned `LogicEncoding` behaviour and ordinary logic
    /// operator implementations into data. VHDL's `std_logic_1164` keeps its
    /// value normalization and truth tables in the package; SIOX follows that
    /// dependency direction instead of teaching IR passes the enum order.
    fn compute_logic_encodings(&self) -> HashMap<String, LogicEncoding> {
        // A compiler hook trait keeps its short key (`is_compiler_trait`).
        const CONTRACT: &str = "LogicEncoding";
        let mut out = HashMap::new();
        let mut contracts = (self.op_impls.iter())
            .filter(|(name, ..)| *name == CONTRACT)
            .map(|(_, ty, methods)| (ty, methods))
            .collect::<Vec<_>>();
        contracts.sort_by_key(|(ty, _)| *ty);
        for (ty, methods) in contracts {
            let Some(variants) = self.enum_variants.get(ty) else {
                continue;
            };
            let method = |name: &str| {
                methods
                    .iter()
                    .find_map(|(function, _)| (function.name.text == name).then_some(*function))
            };
            let (Some(to_bool), Some(is_binary), Some(is_high_impedance), Some(to_x01)) = (
                method("to_bool"),
                method("is_binary"),
                method("is_high_impedance"),
                method("to_x01"),
            ) else {
                continue;
            };
            let mut encoding = LogicEncoding::default();
            for &disc in variants.values() {
                let env = HashMap::from([("self".to_string(), disc)]);
                let Some(bit) = eval_logic_function(to_bool, &env, variants) else {
                    continue;
                };
                let Some(binary) = eval_logic_function(is_binary, &env, variants) else {
                    continue;
                };
                let Some(high_impedance) = eval_logic_function(is_high_impedance, &env, variants)
                else {
                    continue;
                };
                let Some(x01) = eval_logic_function(to_x01, &env, variants) else {
                    continue;
                };
                encoding.value_bits.insert(disc, bit != 0);
                if binary != 0 {
                    encoding.binary.insert(disc);
                }
                if high_impedance != 0 {
                    encoding.high_impedance.insert(disc);
                }
                encoding.x01.insert(disc, x01);
            }
            // A partial table is unsafe: packed lowering must be able to
            // classify every member of the enum. Do not publish malformed
            // metadata and let the ordinary unsupported-expression paths
            // reject uses that require it.
            if variants
                .values()
                .any(|disc| !encoding.value_bits.contains_key(disc))
                || encoding
                    .binary
                    .iter()
                    .filter(|disc| encoding.value_bits.get(disc) == Some(&false))
                    .count()
                    != 1
                || encoding
                    .binary
                    .iter()
                    .filter(|disc| encoding.value_bits.get(disc) == Some(&true))
                    .count()
                    != 1
            {
                continue;
            }
            encoding
                .unknown
                .extend(encoding.x01.iter().filter_map(|(&disc, normalized)| {
                    (!encoding.binary.contains(normalized)).then_some(disc)
                }));

            // Logical behaviour remains ordinary operator-impl source. Fold it
            // for every pair now, once, rather than rediscovering a second
            // truth table in each backend.
            for op in ["and", "or", "xor", "nand", "nor", "xnor"] {
                let Some((function, _)) = self
                    .op_impls
                    .get(op, ty)
                    .and_then(|functions| functions.first())
                else {
                    continue;
                };
                let Some(rhs_name) = function
                    .params
                    .iter()
                    .find(|parameter| !parameter.is_self)
                    .and_then(|parameter| parameter.name.as_ref())
                    .map(|name| name.text.clone())
                else {
                    continue;
                };
                let mut table = HashMap::new();
                for &left in variants.values() {
                    for &right in variants.values() {
                        let env =
                            HashMap::from([("self".to_string(), left), (rhs_name.clone(), right)]);
                        if let Some(result) = eval_logic_function(function, &env, variants) {
                            table.insert((left, right), result);
                        }
                    }
                }
                encoding.binary_ops.insert(op.to_string(), table);
            }
            // Parallel-driver resolution is source-defined by the ordinary
            // `Resolve` trait too. Keep its complete enum table beside the
            // logical operator tables so repeated drivers lower to a compact
            // lookup instead of repeatedly cloning the implementation's
            // branch tree.
            if let Some((function, _)) = self
                .op_impls
                .get("Resolve", ty)
                .and_then(|functions| functions.first())
            {
                if let Some(rhs_name) = function
                    .params
                    .iter()
                    .find(|parameter| !parameter.is_self)
                    .and_then(|parameter| parameter.name.as_ref())
                    .map(|name| name.text.clone())
                {
                    let mut table = HashMap::new();
                    for &left in variants.values() {
                        for &right in variants.values() {
                            let env = HashMap::from([
                                ("self".to_string(), left),
                                (rhs_name.clone(), right),
                            ]);
                            if let Some(result) = eval_logic_function(function, &env, variants) {
                                table.insert((left, right), result);
                            }
                        }
                    }
                    encoding.binary_ops.insert("resolve".to_string(), table);
                }
            }
            if let Some((function, _)) = self
                .op_impls
                .get("not", ty)
                .and_then(|functions| functions.first())
            {
                let mut table = HashMap::new();
                for &disc in variants.values() {
                    let env = HashMap::from([("self".to_string(), disc)]);
                    if let Some(result) = eval_logic_function(function, &env, variants) {
                        table.insert(disc, result);
                    }
                }
                encoding.unary_ops.insert("not".to_string(), table);
            }

            // A derived enum has the same representation and variants. Make
            // the contract available under both `Logic` and its ULogic base so
            // literals, scalar signals, and packed family elements agree.
            out.insert(ty.to_owned(), encoding.clone());
            let mut current = ty;
            let mut seen = std::collections::HashSet::new();
            while seen.insert(current.to_string()) {
                let Some(base) = self.enum_bases.get(current) else {
                    break;
                };
                // Its own contract is the base's, whichever is read first.
                if self.op_impls.contains(CONTRACT, base) {
                    break;
                }
                out.entry(base.clone()).or_insert_with(|| encoding.clone());
                current = base;
            }
        }
        // A packed vector over a plain enum (`struct States([State; 2])`, no
        // `impl LogicEncoding`) packs as `Logic` does: the first two variants
        // are the value bit's 0 and 1, and the companion has the bits of
        // every code above its lowest (a code is 4 bits, so up to 16
        // variants). A plain enum has no metavalues, so nothing is unknown
        // (#561). One of a single variant or more than 16 is reported instead
        // (`report_unpackable_enum_families`, #775).
        let families: Vec<String> = self.array_families.iter().cloned().collect();
        for family in families {
            let Some(element) = self.array_element_enum(&family) else {
                continue;
            };
            if out.contains_key(&element) {
                continue;
            }
            let Some(variants) = self.enum_variants.get(&element) else {
                continue;
            };
            let mut discriminants: Vec<u64> = variants.values().copied().collect();
            discriminants.sort_unstable();
            if discriminants.len() < 2 || discriminants.len() > 16 {
                continue;
            }
            let mut encoding = LogicEncoding::default();
            for &disc in &discriminants {
                encoding.value_bits.insert(disc, disc == discriminants[1]);
                encoding.x01.insert(disc, disc);
            }
            encoding.binary.insert(discriminants[0]);
            encoding.binary.insert(discriminants[1]);
            out.insert(element, encoding);
        }
        out
    }

    /// A packed vector over a plain enum carries each element's code whole in
    /// its value plane and companion, [`CODE_BITS`](crate::ir::storage::CODE_BITS)
    /// bits, so its enum may have at most 16 variants; one
    /// of a single variant carries nothing. Either had no encoding, and its
    /// elements were silently truncated to their value bit, or a testbench
    /// write aborted the run (#775).
    pub(super) fn report_unpackable_enum_families(&mut self) {
        let mut families: Vec<String> = self.array_families.iter().cloned().collect();
        families.sort();
        for family in families {
            let Some(element) = self.array_element_enum(&family) else {
                continue;
            };
            if self.logic_encodings.contains_key(&element) {
                continue;
            }
            let Some(count) = self.enum_variants.get(&element).map(|v| v.len()) else {
                continue;
            };
            let Some(declaration) = self.structs.get(&family) else {
                continue;
            };
            if (2..=16).contains(&count) {
                continue;
            }
            let short = |key: &str| key.rsplit("::").next().unwrap_or(key).to_string();
            let variants = if count == 1 {
                "one variant".to_string()
            } else {
                format!("{count} variants")
            };
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "`{}` packs `{}`, which has {variants}; a packed vector holds an enum \
                     of 2 to 16 variants",
                    short(&family),
                    short(&element)
                ))
                .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                .at(declaration.span)
                .help(format!(
                    "use a plain array (`let ops: {}[2];`), or an enum of 2 to 16 variants",
                    short(&element)
                )),
            );
        }
    }

    /// Allocate the next driver context. Writes within one context override;
    /// writes across contexts resolve.
    pub(super) fn next_ctx(&mut self) -> u32 {
        self.last_ctx += 1;
        self.cur_ctx = self.last_ctx;
        if !self.cur_instance_path.is_empty() {
            self.hardware
                .context_paths
                .insert(self.cur_ctx, self.cur_instance_path.clone());
        }
        self.cur_ctx
    }

    /// A fresh driver context tied to the source site that created it, so a
    /// later conflict can point at the connection rather than just the signal.
    pub(super) fn next_ctx_at(&mut self, span: crate::diag::Span) -> u32 {
        let ctx = self.next_ctx();
        self.ctx_span.insert(ctx, span);
        ctx
    }

    /// Create a signal and return its id, recording its width, domain and
    /// declaration anchor.
    pub(super) fn add_signal(
        &mut self,
        entity: &str,
        name: &str,
        width: u32,
        declaration_span: crate::diag::Span,
    ) {
        let id = SignalId(self.out.signals.len() as u32);
        self.out.signals.push(Signal {
            path: format!("{entity}.{name}"),
            declaration_span,
            width,
            real: false,
            integer: false,
            char: false,
            range: None,
            init: vec![0],
            enum_type: None,
        });
        self.locals.insert(name.to_string(), id);
    }

    /// Ensure a `Logic`-vector signal has its metavalue companion — an extra
    /// signal holding what the value plane does not say of each element's code,
    /// laid out as [`companion_parts`](crate::ir::storage::companion_parts)
    /// gives, so a read reconstructs the exact value (`'X'` vs `'Z'` vs …). The
    /// companion is a normal signal,
    /// so the engines store/reset it for free. Created only where a metavalue
    /// appears, so metavalue-free designs are untouched. Initial discriminants
    /// are arbitrary-width word vectors, so the companion scales with the
    /// source vector rather than stopping at one ABI word.
    pub(super) fn ensure_meta_companion(&mut self, id: SignalId, discs: Vec<u64>) {
        if let Some(&cid) = self.out.meta_of.get(&id.0) {
            self.out.signals[cid as usize].init = discs;
            return;
        }
        let sig = &self.out.signals[id.0 as usize];
        let companion = Signal {
            path: format!("{}$meta", sig.path),
            declaration_span: sig.declaration_span,
            width: self.companion_bits(sig.width),
            real: false,
            integer: false,
            char: false,
            range: None,
            init: discs,
            enum_type: None,
        };
        let cid = self.out.signals.len() as u32;
        self.out.signals.push(companion);
        self.out.meta_of.insert(id.0, cid);
    }

    /// The metavalue companion for a *driven* vector: existing one, or a fresh
    /// all-clean (`init = 0`) companion. Never overwrites an init companion.
    pub(super) fn driven_companion(&mut self, id: SignalId) -> u32 {
        if let Some(&c) = self.out.meta_of.get(&id.0) {
            return c;
        }
        let sig = &self.out.signals[id.0 as usize];
        let companion = Signal {
            path: format!("{}$meta", sig.path),
            declaration_span: sig.declaration_span,
            width: self.companion_bits(sig.width),
            real: false,
            integer: false,
            char: false,
            range: None,
            init: vec![0],
            enum_type: None,
        };
        let cid = self.out.signals.len() as u32;
        self.out.signals.push(companion);
        self.out.meta_of.insert(id.0, cid);
        cid
    }

    /// Test storage can acquire non-binary packed elements at runtime, even
    /// when its reset initializer is clean. Register connected input planes
    /// before normalizing hardware so dependent drivers carry those planes.
    pub(super) fn prepare_test_input_metavalues(
        &mut self,
        modules: &[Module],
        hierarchy: &Hierarchy,
    ) {
        let mut inputs = std::collections::BTreeSet::new();
        for &root in &hierarchy.roots {
            let entity = hierarchy.instance(root).entity_id;
            let Some(declaration) = self.entities.get(&entity) else {
                continue;
            };
            if !is_test_entity(declaration, self.resolved) {
                continue;
            }
            let root_path = hierarchy.root_path(root);
            let Some(implementations) = self.impls.get(&entity) else {
                continue;
            };
            for implementation in implementations {
                for item in &implementation.items {
                    let ast::ImplItem::Let(storage) = item else {
                        continue;
                    };
                    if !self
                        .out
                        .source_layouts
                        .contains_key(&format!("{root_path}.{}", storage.name.text))
                    {
                        continue;
                    }
                    for binding in super::source_processes::testbench_bindings(
                        &storage.name.text,
                        modules,
                        self.resolved,
                        hierarchy,
                        root,
                        &root_path,
                        &self.out,
                    ) {
                        if matches!(
                            binding.direction,
                            LayoutDirection::In | LayoutDirection::InOut
                        ) && self.carries_metavalues(binding.signal)
                        {
                            inputs.insert(binding.signal.0);
                        }
                        let input = matches!(
                            binding.direction,
                            LayoutDirection::In | LayoutDirection::InOut
                        );
                        if input && self.composite_holds_codes(binding.signal) {
                            self.composite_inputs.insert(binding.signal.0);
                        }
                    }
                }
            }
        }
        for input in inputs {
            self.driven_companion(SignalId(input));
        }
        // A signal a procedural process writes holds what the process
        // computes, metavalues included. One a driver reads has its
        // companion now, for the driver to carry the codes on; the processes
        // decide the rest once they are lowered
        // (`companions::settle_procedural_companions`).
        let mut read = Vec::new();
        for driver in &self.hardware.drivers {
            crate::ir::query::read_set(&driver.expr, &mut read);
            if let Some(condition) = &driver.cond {
                crate::ir::query::read_set(condition, &mut read);
            }
        }
        for block in &self.hardware.event_blocks {
            crate::ir::query::read_set(&block.condition, &mut read);
            for update in &block.updates {
                crate::ir::query::read_set(&update.expr, &mut read);
                if let Some(condition) = &update.cond {
                    crate::ir::query::read_set(condition, &mut read);
                }
            }
        }
        let read: HashSet<u32> = read.into_iter().map(|signal| signal.0).collect();
        let mut written: Vec<u32> = self.procedural_driven.iter().copied().collect();
        written.sort_unstable();
        for signal in written {
            if self.carries_metavalues(SignalId(signal)) && read.contains(&signal) {
                self.driven_companion(SignalId(signal));
            }
            if self.composite_holds_codes(SignalId(signal)) {
                self.composite_inputs.insert(signal);
            }
        }
    }

    /// Whether `signal` is a number or a character, which has no metavalue
    /// to hold: what is assigned to it is converted, as `sext(a)` to an
    /// `integer` is.
    fn holds_no_metavalue(&self, signal: SignalId) -> bool {
        let signal = &self.out.signals[signal.0 as usize];
        signal.integer || signal.real || signal.char
    }

    /// Whether a packed signal's elements take a value its value bit alone
    /// does not hold: a metavalue, or a plain enum's third variant (#561).
    fn carries_metavalues(&self, signal: SignalId) -> bool {
        self.out
            .array_element_enums
            .get(&signal.0)
            .and_then(|element| self.logic_encodings.get(element))
            .is_some_and(|encoding| encoding.value_bits.len() > encoding.binary.len())
    }

    /// The codes of `width` elements a driver expression produces, or `None` if
    /// it is provably clean: its companion, with the value plane that is stored
    /// beside it before it. Recursive operands
    /// derive their own widths from the IR rather than inheriting a narrowed
    /// destination width, and their codes are resized to the count that is
    /// asked for. Covers: a signal
    /// read (its companion — copies and port
    /// connections carry the metavalue), `numeric_std` arithmetic (any metavalue
    /// operand poisons the whole result to `'X'`), and a mux (per branch).
    /// Logical/relational is a follow-on.
    pub(super) fn lower_meta_ir(
        &self,
        e: &Expr,
        width: u32,
        temps: &mut MetaTemps,
    ) -> Option<Expr> {
        match e {
            Expr::Canonical { value, .. } => {
                let explicit = self
                    .source_values
                    .borrow()
                    .explicit_meta
                    .get(value)
                    .cloned();
                if let Some(explicit) = explicit {
                    return Some(self.resized(&explicit.meta, explicit.elements, width, temps));
                }
                if !self
                    .source_values
                    .borrow_mut()
                    .may_have_meta(*value, &self.out.meta_of)
                {
                    return None;
                }
                if let Some(result) = temps.free_meta.get(&(*value, width)) {
                    return result.clone();
                }
                let key = (*value, width, temps.ctx, temps.guard);
                if let Some(result) = temps.source_meta.get(&key) {
                    temps.bound = true;
                    return result.clone();
                }
                // Built under an enclosing selection's activity, which holds
                // whenever this one does.
                for frame in temps.shared.iter().rev() {
                    let key = (*value, width, temps.ctx, frame.guard);
                    if let Some(result) = temps.source_meta.get(&key) {
                        temps.bound = true;
                        return result.clone();
                    }
                }
                // Read by both arms of an enclosing selection: build it under
                // that selection's activity, so the other arm finds it above.
                // Built per arm, a chain of writes doubled at every link.
                if let Some(frame) = temps
                    .shared
                    .iter()
                    .position(|frame| frame.values.contains(value))
                {
                    let inner = temps.shared.split_off(frame);
                    let cond = std::mem::replace(&mut temps.cond, inner[0].cond.clone());
                    let guard = std::mem::replace(&mut temps.guard, inner[0].guard);
                    let result = self.lower_meta_ir(e, width, temps);
                    temps.cond = cond;
                    temps.guard = guard;
                    temps.shared.extend(inner);
                    return result;
                }
                let merge = self.source_values.borrow().merge_meta.get(value).cloned();
                let mut guarded = false;
                let outer_bound = std::mem::take(&mut temps.bound);
                // These codes give the value plane that is stored: what
                // computes them is where `value` is in the source, as what
                // computes `value` is, to a debugger.
                let anchor = temps.anchor;
                temps.anchor = self.source_values.borrow().ir.values[value.0 as usize].span;
                let meta = match merge {
                    Some(merge) => Some(self.merged_meta(&merge, width, temps)),
                    None if self.source_values.borrow().slice_merges.contains_key(value) => {
                        let merge = self.source_values.borrow().slice_merges[value].clone();
                        let meta = self.slice_merged_meta(&merge, temps);
                        Some(self.resized(&meta, merge.width, width, temps))
                    }
                    None if self
                        .source_values
                        .borrow()
                        .dynamic_merges
                        .contains_key(value) =>
                    {
                        let merge = self.source_values.borrow().dynamic_merges[value].clone();
                        let meta = self.dynamic_merged_meta(&merge, temps);
                        Some(self.resized(&meta, merge.width, width, temps))
                    }
                    // A companion of what a signal holds is held as well.
                    None if self.source_values.borrow().holds.contains(value) => {
                        match self.source_node(*value) {
                            Expr::Current(signal) => {
                                (self.out.meta_of.get(&signal.0)).map(|&companion| {
                                    let held = self.held(SignalId(companion));
                                    self.signal_codes(e, &held, signal, width, temps)
                                })
                            }
                            _ => None,
                        }
                    }
                    None if self.source_values.borrow().disjoint_joins.contains(value) => {
                        match self.source_node(*value) {
                            Expr::Binary {
                                op: BinOp::Or,
                                lhs,
                                rhs,
                            } => {
                                // A part that reaches no element has no codes
                                // to join.
                                let mut part = |part: &Expr| match self.reach(part, width) {
                                    0 => Expr::Const(0),
                                    part_width => {
                                        let meta = self.codes(part, part_width, temps);
                                        self.resized(&meta, part_width, width, temps)
                                    }
                                };
                                let (lhs, rhs) = (part(&lhs), part(&rhs));
                                let mut arena = self.source_values.borrow_mut();
                                Some(arena.codes_or(&lhs, &rhs, width, temps.anchor))
                            }
                            node => self.lower_meta_ir(&node, width, temps),
                        }
                    }
                    None => {
                        let node = self.source_values.borrow().operation(*value);
                        guarded = matches!(node, Expr::Select { .. });
                        (self.lower_meta_ir(&node, width, temps))
                            .map(|codes| self.call_codes(*value, codes, width, temps))
                    }
                };
                temps.anchor = anchor;
                let meta = meta.map(|expression| {
                    match self.bind_source_value(Val::Scalar(expression), temps.anchor, None) {
                        Val::Scalar(expression) => expression,
                        Val::Fields(_) => unreachable!(),
                    }
                });
                // A guarded write's companion selects between the new value's
                // and the previous one's, so a chain of guarded writes to one
                // local grows by a write's companion each time. Once it is
                // large, bind it to a temporary: the next write reads one
                // signal, where inline every write carried the whole chain
                // back to the first and each temporary re-emitted it.
                let meta = meta.map(|expression| {
                    if guarded && self.companion_exceeds(&expression, BIND_COMPANION_ABOVE) {
                        if temps.bound {
                            return materialize(expression, self.code_bits(width), temps);
                        }
                        // Free of any activity, so is its temporary, and the
                        // writes after this one all read the same.
                        let cond = temps.cond.take();
                        let bound = materialize(expression, self.code_bits(width), temps);
                        temps.cond = cond;
                        temps.bound = false;
                        bound
                    } else {
                        expression
                    }
                });
                if temps.bound {
                    temps.source_meta.insert(key, meta.clone());
                } else {
                    (temps.free_meta).insert((*value, width), meta.clone());
                }
                temps.bound |= outer_bound;
                meta
            }
            // A logic enum signal is its own code: one element's codes
            // (`o[1] = a` with `a = 'X'` kept `'0'`).
            Expr::Current(id) | Expr::Old(id) if !self.out.meta_of.contains_key(&id.0) => {
                let logic = width == 1
                    && self.out.signals[id.0 as usize]
                        .enum_type
                        .as_deref()
                        .is_some_and(|ty| {
                            self.logic_encodings
                                .keys()
                                .any(|key| key.rsplit("::").next() == ty.rsplit("::").next())
                        });
                logic.then(|| e.clone())
            }
            Expr::Current(id) | Expr::Old(id) => self.out.meta_of.get(&id.0).map(|&companion| {
                let companion = match e {
                    Expr::Old(_) => Expr::Old(SignalId(companion)),
                    _ => Expr::Current(SignalId(companion)),
                };
                self.signal_codes(e, &companion, *id, width, temps)
            }),
            Expr::Binary {
                op: BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem,
                lhs,
                rhs,
            } => {
                let lhs_width = self.meta_expr_width(lhs, width);
                let rhs_width = self.meta_expr_width(rhs, width);
                let anchor = temps.anchor;
                let mut operands = Vec::with_capacity(2);
                let cond = [
                    (self.lower_meta_ir(lhs, lhs_width, temps), lhs_width),
                    (self.lower_meta_ir(rhs, rhs_width, temps), rhs_width),
                ]
                .into_iter()
                .inspect(|operand| operands.push(operand.clone()))
                .filter_map(|(meta, operand_width)| {
                    let encoding = self.element_encoding(temps.element.as_deref())?;
                    // The test of a signal's companion is built once per
                    // driver, however many operations read it.
                    meta.map(|meta| {
                        let meta = self.tested_companion(meta, operand_width, temps);
                        let leaf = match &meta {
                            Expr::Current(signal) => Some((false, signal.0, operand_width)),
                            Expr::Old(signal) => Some((true, signal.0, operand_width)),
                            _ => None,
                        };
                        if let Some(test) = leaf.and_then(|leaf| temps.unknown_tests.get(&leaf)) {
                            return test.clone();
                        }
                        let test = self.source_values.borrow_mut().unknown_elements(
                            &meta,
                            operand_width,
                            encoding,
                            temps.anchor,
                        );
                        if let Some(leaf) = leaf {
                            temps.unknown_tests.insert(leaf, test.clone());
                        }
                        test
                    })
                })
                .reduce(|a, b| self.source_binary(BinOp::Or, &a, &b, anchor))?;
                let encoding = self.element_encoding(temps.element.as_deref())?;
                let known = self.known_codes(e, &operands, encoding, width, temps);
                // Of elements that are never unknown, none is unknown now.
                let Some(unknown) = encoding.canonical_unknown() else {
                    return Some(known);
                };
                let all_x = vec![unknown; width as usize];
                let all_x = source_values::ExplicitMeta::of(&all_x).meta;
                let mut arena = self.source_values.borrow_mut();
                Some(arena.codes_select(&cond, &all_x, &known, width, temps.anchor))
            }
            Expr::Select { cond, then, els } => {
                let outer = temps.cond.clone();
                let outer_guard = temps.guard;
                let shared = self.shared_meta_values(then, els);
                let frames = temps.shared.len();
                if !shared.is_empty() {
                    temps.shared.push(crate::ir::passes::SharedArms {
                        values: shared,
                        cond: outer.clone(),
                        guard: outer_guard,
                    });
                }
                let then_guard =
                    self.source_write_guard(&outer, cond.as_ref().clone(), temps.anchor);
                self.set_meta_guard(temps, then_guard);
                let mt = self.lower_meta_ir(then, width, temps);
                let negative = self.source_binary(BinOp::Eq, cond, &Expr::Const(0), temps.anchor);
                let else_guard = self.source_write_guard(&outer, negative, temps.anchor);
                self.set_meta_guard(temps, else_guard);
                let me = self.lower_meta_ir(els, width, temps);
                temps.shared.truncate(frames);
                temps.cond = outer;
                temps.guard = outer_guard;
                if mt.is_none() && me.is_none() {
                    return None;
                }
                let mt = mt.unwrap_or_else(|| self.clean_codes(then, width, temps));
                let me = me.unwrap_or_else(|| self.clean_codes(els, width, temps));
                let mut arena = self.source_values.borrow_mut();
                Some(arena.codes_select(cond, &mt, &me, width, temps.anchor))
            }
            Expr::Binary {
                op: BinOp::And | BinOp::Or | BinOp::Xor,
                ..
            }
            | Expr::Unary { op: UnOp::Not, .. } => self.elementwise_meta(e, width, temps),
            // A slice selects elements, so it selects their discriminants.
            // Without this a slice had no companion and `"0000X100"[3..0]` came
            // back `1100`, the metavalue replaced by the value plane's bit for
            // it.
            Expr::Slice { base, hi, lo } => {
                let base_width = self.meta_expr_width(base, width.max(hi + 1));
                let m = self.lower_meta_ir(base, base_width, temps)?;
                let elements = base_width.max(hi + 1);
                let m = self.resized(&m, base_width, elements, temps);
                let sliced = self.source_values.borrow_mut().companion_slice(
                    &m,
                    CODE_GROUPS,
                    elements,
                    (*hi, *lo),
                    temps.anchor,
                );
                Some(self.resized(&sliced, hi - lo + 1, width, temps))
            }
            // A shift moves elements, so it moves their discriminants with
            // them. Without this the result had no companion at all and
            // `"0000X100" << 2` came back `00110000` -- the metavalue silently
            // replaced by the value plane's bit for it -- where VHDL gives
            // `00X10000`. Elements shifted in are `'0'`, of which a companion
            // says nothing, exactly what shifting in zeroes produces.
            Expr::Binary {
                op: op @ (BinOp::Shl | BinOp::Shr),
                lhs,
                rhs,
            } => {
                let lhs_width = self.meta_expr_width(lhs, width);
                let m = self.lower_meta_ir(lhs, lhs_width, temps)?;
                let elements = lhs_width.max(width);
                let m = self.resized(&m, lhs_width, elements, temps);
                let shifted = (self.source_values.borrow_mut()).companion_shift(
                    *op,
                    &m,
                    (CODE_GROUPS, elements),
                    rhs,
                    temps.anchor,
                );
                let shifted = self.resized(&shifted, elements, width, temps);
                if !self.is_number(lhs) {
                    return Some(shifted);
                }
                // A number has bits above its elements, which a right shift
                // brings down: the value plane is what the shift gives.
                let value = self.source_binary(*op, lhs, rhs, temps.anchor);
                let mut arena = self.source_values.borrow_mut();
                Some(arena.with_plane(&value, &shifted, width, temps.anchor))
            }
            _ => None,
        }
    }

    /// Whether `e` is the result of arithmetic, a number rather than
    /// elements: its value has bits above the elements it is stored in.
    fn is_number(&self, e: &Expr) -> bool {
        let node = match e {
            Expr::Canonical { value, .. } => self.source_node(*value),
            e => e.clone(),
        };
        match node {
            Expr::Binary {
                op: BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem,
                ..
            }
            | Expr::Unary { op: UnOp::Neg, .. } => true,
            Expr::Binary {
                op: BinOp::Shl | BinOp::Shr | BinOp::AShr,
                lhs,
                ..
            } => self.is_number(&lhs),
            _ => false,
        }
    }

    /// The companion of a range write: the base's outside `lo..=hi` and the
    /// value's inside.
    fn slice_merged_meta(
        &self,
        merge: &super::source_values::SliceMerge,
        temps: &mut MetaTemps,
    ) -> Expr {
        let slice_width = merge.hi - merge.lo + 1;
        let base = self.codes(&merge.base, merge.width, temps);
        let value_width = self.meta_expr_width(&merge.value, slice_width);
        let value = self.codes(&merge.value, value_width, temps);
        let value = self.resized(&value, value_width, slice_width, temps);
        self.source_values.borrow_mut().companion_replace(
            &base,
            &value,
            slice_width,
            merge.width,
            merge.lo,
            temps.anchor,
        )
    }

    /// [`Self::slice_merged_meta`] where the elements are chosen at run time.
    fn dynamic_merged_meta(
        &self,
        merge: &super::source_values::DynamicMerge,
        temps: &mut MetaTemps,
    ) -> Expr {
        let anchor = temps.anchor;
        let base = self.codes(&merge.base, merge.width, temps);
        let value = self.codes(&merge.value, merge.region_width, temps);
        let mut arena = self.source_values.borrow_mut();
        // Codes of up to two words are written whole; wider ones a group at
        // a time, each of which the backend writes a word at a time.
        if self.code_bits(merge.width) <= WHOLE_CODES_WRITE {
            let place = (merge.region_width, merge.width);
            return arena.codes_write(&base, &value, &merge.position, place, anchor);
        }
        let base = arena.companion_groups(&base, CODE_GROUPS, merge.width, anchor);
        let value = arena.companion_groups(&value, CODE_GROUPS, merge.region_width, anchor);
        drop(arena);
        let groups = base.into_iter().zip(value).map(|(base, value)| {
            self.merge_dynamic_slice(
                base,
                merge.position.clone(),
                merge.region_width,
                value,
                merge.width,
                anchor,
            )
        });
        let groups = groups.collect();
        (self.source_values.borrow_mut()).companion_of_groups(groups, merge.width, anchor)
    }

    /// The companion of an element write: the base's, with the element's
    /// replaced by the written value's (a literal's, or a copied element's).
    fn merged_meta(
        &self,
        merge: &super::source_values::MetaMerge,
        width: u32,
        temps: &mut MetaTemps,
    ) -> Expr {
        let anchor = temps.anchor;
        let base = self.codes(&merge.base, width, temps);
        let element = match merge.literal {
            Some(discriminant) => Expr::Const(discriminant),
            None if merge.discriminant => merge.element.clone(),
            None => self.codes(&merge.element, 1, temps),
        };
        (self.source_values.borrow_mut())
            .companion_replace(&base, &element, 1, width, merge.bit, anchor)
    }

    /// The bits of a companion of `elements`.
    fn companion_bits(&self, elements: u32) -> u32 {
        companion_width(elements).unwrap_or(u32::MAX)
    }

    /// The bits of the codes of `elements`.
    pub(super) fn code_bits(&self, elements: u32) -> u32 {
        elements.saturating_mul(CODE_GROUPS)
    }

    /// The codes of `width` elements of `e`, with or without a companion.
    pub(super) fn codes(&self, e: &Expr, width: u32, temps: &mut MetaTemps) -> Expr {
        match self.lower_meta_ir(e, width, temps) {
            Some(codes) => codes,
            None => self.clean_codes(e, width, temps),
        }
    }

    /// The codes of `width` elements of `e`, which has no companion: its value
    /// plane, and zeros above it.
    fn clean_codes(&self, e: &Expr, width: u32, temps: &MetaTemps) -> Expr {
        // An operation whose operands alone are in the arena yet.
        let value = match e {
            Expr::Binary { op, lhs, rhs } => self.source_binary(*op, lhs, rhs, temps.anchor),
            value => value.clone(),
        };
        (self.source_values.borrow_mut()).plane_codes(&value, width, temps.anchor)
    }

    /// The codes of `width` elements of `value`, whose result has the codes
    /// `codes`. A vector stores the value plane of its codes, not
    /// what the value's own operations give: where `value` is a call, it
    /// stays around that plane, so a debugger still finds the call, and each
    /// of its bindings shows the plane of the value it is bound to. Codes
    /// whose plane is not stored as the value leave the call where it is.
    fn call_codes(
        &self,
        value: ProcessValueId,
        codes: Expr,
        width: u32,
        temps: &MetaTemps,
    ) -> Expr {
        let source = match &self.source_values.borrow().ir.values[value.0 as usize].kind {
            ProcessValueKind::InlineCall { source, .. } if temps.stores_value => source.clone(),
            _ => return codes,
        };
        let mut source = *source;
        for binding in source.parameters.iter_mut().chain(&mut source.locals) {
            binding.value = (binding.value).map(|bound| self.bound_plane(bound, width, temps));
        }
        let mut arena = self.source_values.borrow_mut();
        arena.called_codes(value, &codes, source, width, temps.anchor)
    }

    /// What a binding to `value` shows: the value plane of its codes, where
    /// those were built, of as many elements as `value` has; `value` itself
    /// where they were not, or it has none.
    fn bound_plane(
        &self,
        value: ProcessValueId,
        fallback: u32,
        temps: &MetaTemps,
    ) -> ProcessValueId {
        let expression = self.source_values.borrow().reference(value);
        let width = self.meta_expr_width(&expression, fallback);
        let guarded = (value, width, temps.ctx, temps.guard);
        let built =
            (temps.free_meta.get(&(value, width))).or_else(|| temps.source_meta.get(&guarded));
        let Some(Some(codes)) = built else {
            return value;
        };
        let mut arena = self.source_values.borrow_mut();
        let (plane, _) = arena.stored_of(codes, width, temps.anchor);
        arena.append(&plane, temps.anchor, None)
    }

    /// The companion that the unknown test of an operand with the `codes` of
    /// `elements` reads: the test reads whole groups of it as it is, a
    /// signal's as the signal stores it.
    fn tested_companion(&self, codes: Expr, elements: u32, temps: &MetaTemps) -> Expr {
        let mut arena = self.source_values.borrow_mut();
        let (_, companion) = arena.stored_of(&codes, elements, temps.anchor);
        companion
    }

    /// The codes of `width` elements of `e`, an arithmetic operation, where
    /// its `operands` (each its codes, if it has any, and its elements) are
    /// all known. Where a `+ - *` gives unknowns throughout once one is not,
    /// it adds or multiplies their value planes as they are stored, if those
    /// are the numbers known elements count as.
    fn known_codes(
        &self,
        e: &Expr,
        operands: &[(Option<Expr>, u32)],
        encoding: &LogicEncoding,
        width: u32,
        temps: &MetaTemps,
    ) -> Expr {
        let Expr::Binary {
            op: op @ (BinOp::Add | BinOp::Sub | BinOp::Mul),
            lhs,
            rhs,
        } = e
        else {
            return self.clean_codes(e, width, temps);
        };
        if !known_planes_count(encoding) {
            return self.clean_codes(e, width, temps);
        }
        let mut arena = self.source_values.borrow_mut();
        let mut plane = |operand: &Expr, (codes, elements): &(Option<Expr>, u32)| match codes {
            Some(codes) => (arena.stored_of(codes, *elements, temps.anchor)).0,
            None => operand.clone(),
        };
        let (lhs, rhs) = (plane(lhs, &operands[0]), plane(rhs, &operands[1]));
        let value = arena.binary(*op, &lhs, &rhs, temps.anchor);
        arena.plane_codes(&value, width, temps.anchor)
    }

    /// The codes of `width` elements of a read of `signal`, given the read of
    /// its companion.
    fn signal_codes(
        &self,
        value: &Expr,
        companion: &Expr,
        signal: SignalId,
        width: u32,
        temps: &MetaTemps,
    ) -> Expr {
        if self.is_element(signal) {
            return value.clone();
        }
        let elements = self.element_count(signal);
        let codes =
            (self.source_values.borrow_mut()).read_codes(value, companion, elements, temps.anchor);
        self.resized(&codes, elements, width, temps)
    }

    /// Whether a signal is one element, not a vector of them.
    fn is_element(&self, signal: SignalId) -> bool {
        self.out.signals[signal.0 as usize].enum_type.is_some()
    }

    /// The elements of a vector signal.
    fn element_count(&self, signal: SignalId) -> u32 {
        self.out.signals[signal.0 as usize].width
    }

    /// The companion of `from` elements as that of `to`.
    fn resized(&self, meta: &Expr, from: u32, to: u32, temps: &MetaTemps) -> Expr {
        (self.source_values.borrow_mut()).companion_resize(meta, from, to, temps.anchor)
    }

    /// Best available element width for a lowered value expression. Constants
    /// inherit their contextual fallback; signal reads and slices are exact.
    /// Keeping this structural avoids baking type-family widths into the IR and
    /// is enough to prevent a narrow outer slice from hiding unknown elements
    /// in a wider computed operand.
    pub(super) fn meta_expr_width(&self, expr: &Expr, fallback: u32) -> u32 {
        match expr {
            Expr::Canonical { value, .. } => {
                let key = (*value, fallback);
                if let Some(width) = self.source_values.borrow().meta_width.get(&key).copied() {
                    return width;
                }
                let width = match self.source_node(*value) {
                    // Parts side by side: as many elements as they reach.
                    Expr::Binary {
                        op: BinOp::Or,
                        lhs,
                        rhs,
                    } if self.source_values.borrow().disjoint_joins.contains(value) => {
                        match self.reach(&lhs, fallback).max(self.reach(&rhs, fallback)) {
                            0 => fallback,
                            reach => reach,
                        }
                    }
                    node => self.meta_expr_width(&node, fallback),
                };
                self.source_values
                    .borrow_mut()
                    .meta_width
                    .insert(key, width);
                width
            }
            Expr::Current(id) | Expr::Old(id) => self
                .out
                .signals
                .get(id.0 as usize)
                .map(|signal| signal.width)
                .unwrap_or(fallback),
            Expr::Slice { hi, lo, .. } => hi.saturating_sub(*lo) + 1,
            Expr::Select { then, els, .. } => self
                .meta_expr_width(then, fallback)
                .max(self.meta_expr_width(els, fallback)),
            Expr::Unary { rhs, .. } => self.meta_expr_width(rhs, fallback),
            Expr::Binary {
                op: BinOp::Shl | BinOp::Shr | BinOp::AShr,
                lhs,
                ..
            } => self.meta_expr_width(lhs, fallback),
            Expr::Binary { lhs, rhs, .. } => self
                .meta_expr_width(lhs, fallback)
                .max(self.meta_expr_width(rhs, fallback)),
            _ => fallback,
        }
    }

    /// The elements up to the highest that a part of a join reaches: one
    /// moved up past those below it reaches as far above them, and a
    /// constant as far as its highest one.
    fn reach(&self, part: &Expr, fallback: u32) -> u32 {
        let node = match part {
            Expr::Canonical { value, .. } => self.source_node(*value),
            part => part.clone(),
        };
        let highest = |words: &[u64]| {
            let top = words.iter().rposition(|word| *word != 0);
            top.map_or(0, |at| {
                at as u32 * 64 + u64::BITS - words[at].leading_zeros()
            })
        };
        match node {
            Expr::Const(word) => highest(&[word]),
            Expr::WideConst(words) => highest(&words),
            Expr::Binary {
                op: BinOp::Shl,
                lhs,
                rhs,
            } => match (*rhs, self.reach(&lhs, fallback)) {
                (_, 0) => 0,
                (Expr::Const(by), reach) => {
                    reach.saturating_add(u32::try_from(by).unwrap_or(u32::MAX))
                }
                _ => self.meta_expr_width(part, fallback),
            },
            _ => self.meta_expr_width(part, fallback),
        }
    }

    /// `expression`, `elements` wide, as what it gives per element: its
    /// bitwise steps as far down as two inputs give them.
    fn elementwise(
        &self,
        expression: &Expr,
        elements: u32,
        encoding: &LogicEncoding,
    ) -> Option<Elementwise<ElementInput>> {
        let whole = |expression: &Expr| ElementInput(expression.clone());
        let input = |expression: &Expr| Elementwise::input(whole(expression), every_code(encoding));
        let node = match expression {
            Expr::Canonical { value, .. } => {
                let arena = self.source_values.borrow();
                if let Some(known) = arena.known_elementwise(*value, elements, encoding) {
                    return Some(known);
                }
                arena.operation(*value)
            }
            expression => expression.clone(),
        };
        // Above a narrower operand every element is `'0'`.
        let operand = |operand: &Expr| match self.meta_expr_width(operand, elements) {
            width if width == elements => self.elementwise(operand, elements, encoding),
            _ => Some(input(operand)),
        };
        let uniform = |words: &[u64]| {
            let bit = |element: u32| {
                let word = words.get(element as usize / 64).copied().unwrap_or(0);
                word >> (element % 64) & 1 == 1
            };
            let uniform = (1..elements).all(|element| bit(element) == bit(0));
            uniform.then(|| encoding.binary_value(bit(0)))?
        };
        let found = match &node {
            Expr::Const(word) => uniform(&[*word]).map(Elementwise::constant),
            Expr::WideConst(words) => uniform(words).map(Elementwise::constant),
            Expr::Binary { op, lhs, rhs } => {
                let symbol = match op {
                    BinOp::And => Some("and"),
                    BinOp::Or => Some("or"),
                    BinOp::Xor => Some("xor"),
                    _ => None,
                };
                match symbol {
                    Some(symbol) => {
                        let table = encoding.binary_ops.get(symbol)?;
                        let operands = [&operand(lhs)?, &operand(rhs)?];
                        let whole = [whole(lhs), whole(rhs)];
                        Some(Elementwise::binary(table, operands, whole, encoding))
                    }
                    None => None,
                }
            }
            Expr::Unary { op: UnOp::Not, rhs } => {
                let table = encoding.unary_ops.get("not")?;
                Some(Elementwise::unary(table, &operand(rhs)?))
            }
            _ => None,
        };
        let found = found.unwrap_or_else(|| input(expression));
        if let Expr::Canonical { value, .. } = expression {
            let mut arena = self.source_values.borrow_mut();
            arena.elementwise.insert((*value, elements), found.clone());
        }
        Some(found)
    }

    /// The encoding and operator tables of the elements `element` names, or
    /// std's default logic type's where nothing names them.
    fn element_encoding(&self, element: Option<&str>) -> Option<&LogicEncoding> {
        element
            .and_then(|element| self.logic_encoding(element))
            .or_else(|| self.logic_encoding(DEFAULT_LOGIC_TYPE))
    }

    /// The enum of the elements of the vectors `expression` reads, where all
    /// of them have the same one.
    fn read_element(&self, expression: &Expr) -> Option<String> {
        let reads = match expression {
            Expr::Current(signal) | Expr::Old(signal) => vec![*signal],
            Expr::Canonical { reads, .. } => reads.to_vec(),
            _ => return None,
        };
        let mut elements = reads
            .iter()
            .filter_map(|signal| self.out.array_element_enums.get(&signal.0));
        let first = elements.next()?;
        elements
            .all(|element| element == first)
            .then(|| first.clone())
    }

    /// The companion of a bitwise expression, each element the one its
    /// element's tables give for its operands' (`0 and X = 0`, `1 or X = 1`).
    fn elementwise_meta(&self, e: &Expr, width: u32, temps: &mut MetaTemps) -> Option<Expr> {
        let encoding = self.element_encoding(temps.element.as_deref())?;
        let expression = self.elementwise(e, width, encoding)?;
        let mut clean = true;
        // Each plane is read by several products, as one value of the arena
        // that all of them share: a signal bound to it would add a process
        // and a delta, and save nothing.
        let inputs = expression
            .inputs()
            .map(|input| {
                let own = self.meta_expr_width(&input.0, width);
                let meta = self.lower_meta_ir(&input.0, own, temps);
                clean &= meta.is_none();
                let Some(meta) = meta else {
                    return (input.0.clone(), Expr::Const(0));
                };
                self.code_planes(meta, own, width, temps)
            })
            .collect::<Vec<_>>();
        if clean {
            return None;
        }
        let arena = &mut *self.source_values.borrow_mut();
        arena.elementwise_planes(&expression, &inputs, width, encoding, temps.anchor)
    }

    /// The value plane and the companion of `width` elements of `codes` of
    /// `own`.
    fn code_planes(&self, codes: Expr, own: u32, width: u32, temps: &MetaTemps) -> (Expr, Expr) {
        let codes = self.resized(&codes, own, width, temps);
        (self.source_values.borrow_mut()).stored_of(&codes, width, temps.anchor)
    }

    /// Whether the arena graph under `expression` holds more than `limit`
    /// nodes; the walk stops at the limit.
    fn companion_exceeds(&self, expression: &Expr, limit: usize) -> bool {
        let Expr::Canonical { value, .. } = expression else {
            return false;
        };
        let arena = self.source_values.borrow();
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![*value];
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                if seen.len() > limit {
                    return true;
                }
                crate::ir::process::for_each_process_value_dependency(
                    &arena.ir.values[id.0 as usize].kind,
                    |dependency| pending.push(dependency),
                );
            }
        }
        false
    }

    /// The values with companions that both arms of a selection read.
    fn shared_meta_values(
        &self,
        then: &Expr,
        els: &Expr,
    ) -> std::collections::HashSet<ProcessValueId> {
        let (Expr::Canonical { value: then, .. }, Expr::Canonical { value: els, .. }) = (then, els)
        else {
            return Default::default();
        };
        let arena = &mut *self.source_values.borrow_mut();
        let mut reach = |root: ProcessValueId| {
            let mut seen = std::collections::HashSet::new();
            let mut pending = vec![root];
            while let Some(id) = pending.pop() {
                if arena.may_have_meta(id, &self.out.meta_of) && seen.insert(id) {
                    pending.extend(crate::ir::process::process_value_dependencies(
                        &arena.ir.values[id.0 as usize].kind,
                    ));
                }
            }
            seen
        };
        let then = reach(*then);
        let els = reach(*els);
        then.intersection(&els).copied().collect()
    }

    /// Record activity as an arena identity so hoists and companion memo keys
    /// use the same guard. A value under another guard must not reuse an
    /// inactive temporary from an earlier write.
    pub(super) fn set_meta_guard(&self, temps: &mut MetaTemps, condition: Option<Expr>) {
        match condition {
            Some(condition) => {
                let arena = &mut *self.source_values.borrow_mut();
                let guard = arena.append(&condition, temps.anchor, None);
                temps.cond = Some(arena.reference(guard));
                temps.guard = Some(guard);
            }
            None => {
                temps.cond = None;
                temps.guard = None;
            }
        }
    }

    /// Discovery needs existence, not an unrolled companion expression. Keep
    /// this query aligned with lower_meta_ir and memoize canonical DAG nodes
    /// for one discovery epoch without appending discarded source values.
    pub(super) fn source_meta_exists(
        &self,
        expression: &Expr,
        memo: &mut HashMap<ProcessValueId, bool>,
    ) -> bool {
        match expression {
            Expr::Canonical { value, .. } => {
                if self
                    .source_values
                    .borrow()
                    .explicit_meta
                    .contains_key(value)
                {
                    return true;
                }
                // An element write of a metavalue or a logic enum value: the
                // merged expression's operands carry no companion of their own.
                if self
                    .source_values
                    .borrow()
                    .merge_meta
                    .get(value)
                    .is_some_and(|merge| merge.metavalue || merge.discriminant)
                {
                    return true;
                }
                if let Some(present) = memo.get(value) {
                    return *present;
                }
                if !self
                    .source_values
                    .borrow_mut()
                    .may_have_meta(*value, &self.out.meta_of)
                {
                    memo.insert(*value, false);
                    return false;
                }
                let present = self.source_meta_exists(&self.source_node(*value), memo);
                memo.insert(*value, present);
                present
            }
            Expr::Current(signal) | Expr::Old(signal) => self.out.meta_of.contains_key(&signal.0),
            Expr::Select { then, els, .. } => {
                self.source_meta_exists(then, memo) || self.source_meta_exists(els, memo)
            }
            Expr::Slice { base, .. }
            | Expr::Unary {
                op: UnOp::Not,
                rhs: base,
            } => self.source_meta_exists(base, memo),
            Expr::Binary {
                op:
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Rem
                    | BinOp::And
                    | BinOp::Or
                    | BinOp::Xor,
                lhs,
                rhs,
            } => self.source_meta_exists(lhs, memo) || self.source_meta_exists(rhs, memo),
            Expr::Binary {
                op: BinOp::Shl | BinOp::Shr,
                lhs,
                ..
            } => self.source_meta_exists(lhs, memo),
            _ => false,
        }
    }

    /// Give every signal that can hold a metavalue its companion.
    pub(super) fn discover_companions(&mut self) {
        // A newly discovered companion can make a downstream copy discoverable,
        // so this is a fixed point over the finite set of value signals. No
        // companion drivers are added during discovery: that keeps companion
        // expressions terminal and makes the bound explicit.
        loop {
            let given = self.find_composite_codes();
            let mut presence = HashMap::new();
            let companion_ids: std::collections::HashSet<u32> =
                self.out.meta_of.values().copied().collect();
            let mut discovered = Vec::new();
            for d in &self.hardware.drivers {
                if companion_ids.contains(&d.target.0)
                    || self.out.meta_of.contains_key(&d.target.0)
                    || self.composite_elements.contains_key(&d.target.0)
                    || self.holds_no_metavalue(d.target)
                {
                    continue;
                }
                let n = self.out.signals[d.target.0 as usize].width;
                if n != 0 && self.source_meta_exists(&d.expr, &mut presence) {
                    discovered.push(d.target);
                }
            }
            for block in &self.hardware.event_blocks {
                for update in &block.updates {
                    if companion_ids.contains(&update.target.0)
                        || self.out.meta_of.contains_key(&update.target.0)
                        || self.composite_elements.contains_key(&update.target.0)
                        || self.holds_no_metavalue(update.target)
                    {
                        continue;
                    }
                    let n = self.out.signals[update.target.0 as usize].width;
                    if n != 0 && self.source_meta_exists(&update.expr, &mut presence) {
                        discovered.push(update.target);
                    }
                }
            }
            discovered.sort_by_key(|signal| signal.0);
            discovered.dedup();
            if discovered.is_empty() && !given {
                break;
            }
            for target in discovered {
                self.driven_companion(target);
            }
        }
    }

    /// Propagate metavalues through operators: drive each vector target's
    /// companion from [`Self::lower_meta_ir`] of its value. Runs after drivers are
    /// lowered.
    pub(super) fn propagate_metavalues(&mut self) {
        self.discover_companions();
        self.store_read_codes();

        // Emit exactly one companion write beside every write of a signal
        // that has a companion. Clean writes deliberately emit zero: without
        // that write a later clean override changed the value plane while an
        // earlier `X`/`Z` remained stale in the discriminant plane.
        let companion_ids: std::collections::HashSet<u32> =
            self.out.meta_of.values().copied().collect();
        // Operands hoisted out of the per-element unrolls below. Ids continue
        // from the current signal count and the signals are appended, in
        // creation order, once both write kinds are lowered.
        // Seeded only so the sink is constructible; every lowering below sets
        // `ctx`/`anchor` from the write it is lowering before using it.
        let anchor = self
            .out
            .signals
            .first()
            .map(|signal| signal.declaration_span)
            .unwrap_or_else(|| crate::diag::Span::new(crate::diag::FileId(0), 0..0));
        let mut temps = MetaTemps::new(self.out.signals.len() as u32, 0, anchor);
        let mut drivers = Vec::with_capacity(self.hardware.drivers.len() * 2);
        for mut driver in std::mem::take(&mut self.hardware.drivers) {
            if companion_ids.contains(&driver.target.0) {
                drivers.push(driver);
                continue;
            }
            let companion = self.out.meta_of.get(&driver.target.0).copied();
            temps.ctx = driver.ctx;
            temps.anchor = self.out.signals[driver.target.0 as usize].declaration_span;
            temps.element = self.out.array_element_enums.get(&driver.target.0).cloned();
            self.set_meta_guard(&mut temps, driver.cond.clone());
            if self.composite_elements.contains_key(&driver.target.0) {
                self.store_leaf_codes(&mut driver.expr, &mut temps);
                drivers.push(driver);
                continue;
            }
            let elements = self.element_count(driver.target);
            // A driver of some elements has the whole value all the same: its
            // part only names the elements it writes.
            let meta = companion
                .map(|_| self.stored(driver.target, &mut driver.expr, elements, &mut temps));
            let cond = driver.cond.clone();
            let ctx = driver.ctx;
            let span = driver.span;
            // A group of every part, then the next group.
            let part = (0..GROUPS as usize).flat_map(|group| {
                let part = driver.part.iter().filter_map(move |&(hi, lo)| {
                    companion_parts(elements, lo, hi - lo + 1).nth(group)
                });
                part.map(|part| (part.whole + part.width - 1, part.whole))
            });
            let part = part.collect();
            drivers.push(driver);
            if let (Some(companion), Some(expr)) = (companion, meta) {
                drivers.push(Driver {
                    target: SignalId(companion),
                    cond,
                    expr,
                    ctx,
                    span,
                    part,
                });
            }
        }
        self.hardware.drivers = drivers;

        // A clocked update reads what it computes at its edge, and only then.
        // A temporary is a signal of its own that settles a delta after its
        // inputs change, so an update reading one at the edge took the value
        // of the edge before: `a = (a << 1) or b` moved every second clock.
        // An update keeps what it computes in itself.
        let hoist = std::mem::replace(&mut temps.hoist, false);
        for block_index in 0..self.hardware.event_blocks.len() {
            let block_ctx = self.hardware.event_blocks[block_index].ctx;
            let block_condition = self.hardware.event_blocks[block_index].condition.clone();
            let mut updates =
                Vec::with_capacity(self.hardware.event_blocks[block_index].updates.len() * 2);
            for mut update in std::mem::take(&mut self.hardware.event_blocks[block_index].updates) {
                if companion_ids.contains(&update.target.0) {
                    updates.push(update);
                    continue;
                }
                let companion = self.out.meta_of.get(&update.target.0).copied();
                temps.ctx = block_ctx;
                temps.anchor = self.out.signals[update.target.0 as usize].declaration_span;
                temps.element = self.out.array_element_enums.get(&update.target.0).cloned();
                let guard = match &update.cond {
                    Some(condition) => self.source_write_guard(
                        &Some(block_condition.clone()),
                        condition.clone(),
                        update.span.unwrap_or(temps.anchor),
                    ),
                    None => Some(block_condition.clone()),
                };
                self.set_meta_guard(&mut temps, guard);
                if self.composite_elements.contains_key(&update.target.0) {
                    self.store_leaf_codes(&mut update.expr, &mut temps);
                    updates.push(update);
                    continue;
                }
                let meta = companion.map(|_| {
                    let width = self.out.signals[update.target.0 as usize].width;
                    self.stored(update.target, &mut update.expr, width, &mut temps)
                });
                let cond = update.cond.clone();
                let span = update.span;
                updates.push(update);
                if let (Some(companion), Some(expr)) = (companion, meta) {
                    updates.push(NextUpdate {
                        target: SignalId(companion),
                        cond,
                        expr,
                        span,
                        part: Vec::new(),
                    });
                }
            }
            self.hardware.event_blocks[block_index].updates = updates;
        }
        temps.hoist = hoist;

        // A comparison whose operand is computed (`(a or b) != a`) tests that
        // operand's companion, built here where every companion is known, for
        // the comparison to read when it is resolved.
        // So does an element of a computed vector (`f(l)[0]`), which read
        // `'0'` for an `'X'`.
        let computed: Vec<(ProcessValueId, u32)> = {
            let arena = self.source_values.borrow();
            let mut seen = std::collections::HashSet::new();
            arena
                .ir
                .values
                .iter()
                .enumerate()
                // Bits of codes are no element of a vector.
                .filter(|(id, _)| !arena.is_raw(ProcessValueId(*id as u32)))
                .filter_map(|(_, value)| match &value.kind {
                    ProcessValueKind::MetaCompare { operands, .. } => Some(operands.clone()),
                    ProcessValueKind::BitSlice { base, high, low } if high == low => {
                        // The root of a chain of slices (`f(v)[2]` reads the
                        // slice `f` returns): reconstruction looks there.
                        let (mut root, mut offset) = (*base, *low);
                        while let ProcessValueKind::BitSlice { base, high, low } =
                            &arena.ir.values[root.0 as usize].kind
                        {
                            if high < low {
                                break;
                            }
                            root = *base;
                            offset += low;
                        }
                        // A shifted read (`v[i]`) takes the shifted vector's.
                        let shifted = offset == 0
                            && matches!(
                                arena.ir.values[root.0 as usize].kind,
                                ProcessValueKind::Binary {
                                    operation: ProcessBinaryOp::Shr,
                                    ..
                                }
                            );
                        (!shifted).then(|| vec![root])
                    }
                    _ => None,
                })
                .flatten()
                .filter(|operand| {
                    !matches!(
                        arena.ir.values[operand.0 as usize].kind,
                        ProcessValueKind::Signal { .. } | ProcessValueKind::Number(_)
                    ) && seen.insert(*operand)
                })
                .map(|operand| (operand, 0))
                .collect()
        };
        temps.cond = None;
        temps.guard = None;
        // The operand itself is what the comparison reads; its codes give
        // only what is unknown of it.
        temps.stores_value = false;
        for (operand, _) in computed {
            let expression = self.source_values.borrow().reference(operand);
            // Widths are assigned later; the companion pass measures it.
            let width = self.meta_expr_width(&expression, 0);
            if width == 0 {
                continue;
            }
            temps.element = self.read_element(&expression);
            let Some(meta) = self.lower_meta_ir(&expression, width, &mut temps) else {
                continue;
            };
            // The codes come after the comparison in the arena: its
            // reconstruction takes them up before it.
            let bits = self.code_bits(width);
            let codes = {
                let mut arena = self.source_values.borrow_mut();
                let codes = arena.at_width(&meta, bits, temps.anchor);
                arena.append(&codes, temps.anchor, None)
            };
            let encoding = self.element_encoding(temps.element.as_deref()).cloned();
            let codes = source_values::ComputedCodes {
                codes,
                elements: width,
                encoding,
            };
            self.compare_companions.insert(operand, codes);
        }

        self.materialize_meta_temps(&mut temps);
    }

    /// The companion to store for `width` elements of `value`, which becomes
    /// the value plane to store beside it.
    fn stored(
        &self,
        target: SignalId,
        value: &mut Expr,
        width: u32,
        temps: &mut MetaTemps,
    ) -> Expr {
        let Some(codes) = self.lower_meta_ir(value, width, temps) else {
            return Expr::Const(0);
        };
        // A signal of one element has its code whole, and a temporary is
        // read as what was bound to it.
        let bound = self.out.metavalue_temps.contains(&target.0);
        if bound || self.is_element(target) {
            return Expr::Const(0);
        }
        let (plane, meta) =
            (self.source_values.borrow_mut()).stored_of(&codes, width, temps.anchor);
        // What is no vector of such elements, a number that was read from one,
        // keeps its value and has their unknowns beside it.
        if self.holds_metavalues(target) {
            *value = plane;
        }
        meta
    }

    /// Turn everything a sink hoisted into ordinary combinational signals.
    ///
    /// Temporaries are created inner-to-outer and `topo_order` sorts drivers by
    /// dependency before emission, so appending them is enough. The ids were
    /// handed out from the signal count when the sink was armed, which is why
    /// nothing may create a signal between arming and draining.
    pub(super) fn materialize_meta_temps(&mut self, temps: &mut MetaTemps) {
        for temp in std::mem::take(&mut temps.made) {
            debug_assert_eq!(temp.id as usize, self.out.signals.len());
            self.out.signals.push(Signal {
                path: format!("$metatmp{}", temp.id),
                declaration_span: temp.anchor,
                width: temp.width,
                real: false,
                integer: false,
                char: false,
                range: None,
                init: vec![0],
                enum_type: None,
            });
            self.out.metavalue_temps.insert(temp.id);
            self.hardware.drivers.push(Driver {
                target: SignalId(temp.id),
                cond: temp.cond,
                expr: temp.expr,
                ctx: temp.ctx,
                span: None,
                part: Vec::new(),
            });
        }
    }

    /// Arm [`Lowering::meta_temps`] so the `&self` helpers hoist instead of
    /// inlining. Ids continue from the current signal count.
    pub(super) fn arm_meta_temps(&self, ctx: u32, anchor: crate::diag::Span, guard: Option<Expr>) {
        let mut temps = MetaTemps::new(self.out.signals.len() as u32, ctx, anchor);
        self.set_meta_guard(&mut temps, guard);
        *self.meta_temps.borrow_mut() = temps;
    }

    /// Materialize whatever the armed sink collected and leave it non-hoisting
    /// again. Safe to call when nothing was armed or nothing hoisted.
    pub(super) fn flush_meta_temps(&mut self) {
        let mut temps =
            std::mem::replace(&mut *self.meta_temps.borrow_mut(), MetaTemps::inline_only());
        self.materialize_meta_temps(&mut temps);
    }

    /// Rewrite each single-element read of a metavalue vector into its 9-value
    /// reconstruction from the value bit and the companion.
    /// A post-pass so it sees driven companions (created in propagation), not
    /// just init ones.
    pub(super) fn reconstruct_reads(&mut self) {
        let meta_of = self.out.meta_of.clone();
        // Companion id -> how many elements it describes, so the comparison
        // guard can ask its per-element question without the signal table.
        let elems: HashMap<u32, u32> = meta_of
            .iter()
            .map(|(&base, &companion)| (companion, self.out.signals[base as usize].width))
            .collect();
        let encodings: HashMap<u32, LogicEncoding> = meta_of
            .iter()
            .filter_map(|(&base, &companion)| {
                let element = self.out.array_element_enums.get(&base)?;
                self.logic_encodings
                    .get(element)
                    .cloned()
                    .map(|encoding| (companion, encoding))
            })
            .collect();
        let default_encoding = self.logic_encodings.get(DEFAULT_LOGIC_TYPE).cloned();
        let computed = self.compare_companions.clone();
        let layouts: HashMap<u32, SourceLayout> = meta_of
            .keys()
            .filter_map(|&base| {
                let path = &self.out.signals[base as usize].path;
                Some((base, self.out.source_layouts.get(path)?.clone()))
            })
            .collect();
        let arena = self.source_values.get_mut();
        let mapped = arena.reconstruct_metavalues(
            &meta_of,
            &elems,
            &encodings,
            default_encoding.as_ref(),
            &computed,
            &layouts,
        );
        // What the lints read of the procedural items too.
        let drafts = [&mut self.hardware, &mut self.deferred, &mut self.combined];
        for expression in drafts.into_iter().flat_map(HardwareDraft::expressions_mut) {
            arena.remap_expression(expression, &mapped);
        }
    }
}
