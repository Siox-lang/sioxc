//! Source-defined logic encodings, signal construction, and metavalue planes.

use super::*;
use crate::ir::logic_tables::LogicTables;
use crate::ir::storage::{companion_width, counted_codes, logic_codes, stored_as};
use crate::types::enum_values::EnumValues;

/// The operators of two values that a logic enum has a table of.
const LOGIC_OPERATORS: [&str; 7] = ["and", "or", "xor", "nand", "nor", "xnor", "resolve"];

/// What the impls of one of them are found by.
fn operator_key(operator: &'static str) -> &'static str {
    match operator {
        "resolve" => "Resolve",
        symbol => symbol,
    }
}

impl<'a> Lowering<'a> {
    /// Read the logic encodings and store each enum as codes: a logic enum as
    /// those [`logic_codes`] gives it, any other as [`counted_codes`]. From
    /// here on a lowered variant is its code ([`Self::code_of`]);
    /// [`Design::enum_numbers`] keeps the way back to the source's number.
    ///
    /// An enum and its newtypes (`Logic` over `ULogic`) convert as they are,
    /// so the base's codes are theirs too. One with an unknown number was
    /// reported and keeps its numbers.
    pub(super) fn store_codes(&mut self, tables: &mut LogicTables) {
        let mut encodings = self.compute_logic_encodings(tables);
        let mut stored = HashMap::new();
        for (owner, _) in self.free_fns.declarations().enumerations() {
            let mut root = owner;
            let mut seen = std::collections::HashSet::from([owner]);
            while let Some(base) = self.free_fns.declarations().enum_base(root) {
                if !seen.insert(base) {
                    break;
                }
                root = base;
            }
            let numbers = |owner| -> Option<Vec<u64>> {
                let members = self.free_fns.enum_members(owner)?.iter();
                members
                    .map(|(_, number)| EnumValues::word((*number)?))
                    .collect()
            };
            let (Some(own), Some(base)) = (numbers(owner), numbers(root)) else {
                continue;
            };
            let codes = encodings.get(&root).and_then(logic_codes);
            let codes = codes.unwrap_or_else(|| counted_codes(base));
            if own.iter().all(|number| codes.contains_key(number)) {
                stored.insert(owner, codes);
            } else {
                stored.insert(owner, counted_codes(own));
            }
        }
        for (&owner, codes) in &stored {
            if let Some(encoding) = encodings.get_mut(&owner) {
                *encoding = stored_as(encoding, codes);
            }
            if codes.iter().any(|(number, code)| number != code) {
                if let Some(name) = self.free_fns.enum_id_key(owner) {
                    let numbers = codes.iter().map(|(&number, &code)| (code, number));
                    self.out.enum_numbers.insert(name, numbers.collect());
                }
            }
        }
        self.free_fns.set_enum_codes(stored);
        self.encoded_enum_owners = encodings.keys().copied().collect();
        self.out.logic_encodings = encodings
            .into_iter()
            .filter_map(|(owner, encoding)| Some((self.free_fns.enum_id_key(owner)?, encoding)))
            .collect();
    }

    /// The code the variant of `owner` that the source numbers `number` is
    /// stored as; `None` when no variant has that number.
    pub(super) fn code_of(&self, owner: DefId, number: u64) -> Option<u64> {
        self.free_fns.enum_code(owner, number)
    }

    /// The source's number of the variant of `owner` stored as `code`.
    pub(super) fn number_of(&self, owner: DefId, code: u64) -> u64 {
        self.free_fns.enum_number(owner, code)
    }

    /// Elaborate the std-owned `LogicEncoding` behaviour and ordinary logic
    /// operator implementations into data. VHDL's `std_logic_1164` keeps its
    /// value normalization and truth tables in the package; SIOX follows that
    /// dependency direction instead of teaching IR passes the enum order.
    ///
    /// The tables are over the source's numbers, as the evaluator computes
    /// them; [`Self::store_codes`] turns them into codes.
    ///
    /// Those of `std` are taken from `tables`, or added there: one whose impls are all in
    /// `std`, and so are the same in every program.
    fn compute_logic_encodings(&self, tables: &mut LogicTables) -> HashMap<DefId, LogicEncoding> {
        // A compiler hook trait keeps its short key (`is_compiler_trait`).
        const CONTRACT: &str = "LogicEncoding";
        let constants = super::constant_values::EnumConstants::new(self);
        let mut out = HashMap::new();
        let mut contracts = (self.op_impls.iter())
            .filter(|(name, ..)| *name == CONTRACT)
            .map(|(_, ty, methods)| (ty, methods))
            .collect::<Vec<_>>();
        contracts.sort_by_key(|(ty, _)| (ty.0 .0, ty.1.map(|backing| backing.0)));
        for (ty, methods) in contracts {
            let Some(owner) = methods.iter().find_map(|(_, _, implementation)| {
                let hook = self
                    .resolved
                    .resolved(implementation.trait_.as_ref()?.span)?;
                (self.resolved.lang_of(hook) == Some("logic_encoding")).then(|| {
                    self.free_fns
                        .declarations()
                        .scalar_type_id(&implementation.target)
                })?
            }) else {
                continue;
            };
            let Some(members) = self.free_fns.enum_members(owner) else {
                continue;
            };
            let variants = members
                .iter()
                .filter_map(|(_, disc)| EnumValues::word((*disc)?));
            let method = |name: &str| {
                methods
                    .iter()
                    .find_map(|(function, _, _)| (function.name.text == name).then_some(*function))
            };
            let (Some(to_bool), Some(is_binary), Some(is_high_impedance), Some(to_x01)) = (
                method("to_bool"),
                method("is_binary"),
                method("is_high_impedance"),
                method("to_x01"),
            ) else {
                continue;
            };
            let kept = self.kept_logic_table(owner, ty, methods, tables);
            let stored = kept.as_ref().and_then(|name| tables.get(name));
            let known = stored.is_some();
            let mut encoding = stored.unwrap_or_default();
            for disc in variants.clone().filter(|_| !known) {
                let (Some(bit), Some(binary), Some(high_impedance), Some(x01)) = (
                    constants.predicate(to_bool, owner, disc),
                    constants.predicate(is_binary, owner, disc),
                    constants.predicate(is_high_impedance, owner, disc),
                    constants.enumeration(to_x01, owner, disc, None),
                ) else {
                    continue;
                };
                encoding.value_bits.insert(disc, bit);
                if binary {
                    encoding.binary.insert(disc);
                }
                if high_impedance {
                    encoding.high_impedance.insert(disc);
                }
                encoding.x01.insert(disc, x01);
            }
            // A partial table cannot safely classify packed enum values.
            if variants
                .clone()
                .any(|disc| !encoding.value_bits.contains_key(&disc))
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

            for op in LOGIC_OPERATORS.into_iter().filter(|_| !known) {
                let Some(functions) = self.op_impls.get(operator_key(op), ty) else {
                    continue;
                };
                let mut table = HashMap::new();
                for left in variants.clone() {
                    for right in variants.clone() {
                        if let Some(result) = constants.binary(functions, owner, left, right) {
                            table.insert((left, right), result);
                        }
                    }
                }
                encoding.binary_ops.insert(op.to_string(), table);
            }
            if let Some((function, _, _)) = self
                .op_impls
                .get("not", ty)
                .and_then(|functions| functions.first())
                .filter(|_| !known)
            {
                let mut table = HashMap::new();
                for disc in variants.clone() {
                    if let Some(result) = constants.enumeration(function, owner, disc, None) {
                        table.insert(disc, result);
                    }
                }
                encoding.unary_ops.insert("not".to_string(), table);
            }

            if let Some(name) = kept.filter(|_| !known) {
                tables.add(name, &encoding);
            }

            // Derived enums share representation, not source expression identities.
            out.insert(owner, encoding.clone());
            let mut current = owner;
            let mut seen = std::collections::HashSet::new();
            while seen.insert(current) {
                let Some(base) = self.free_fns.declarations().enum_base(current) else {
                    break;
                };
                // Its own contract is the base's, whichever is read first.
                if self.op_impls.get(CONTRACT, (base, None)).is_some() {
                    break;
                }
                out.entry(base).or_insert_with(|| encoding.clone());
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
        let families: Vec<DefId> = self.array_families.iter().copied().collect();
        for family in families {
            let Some(owner) = self.free_fns.family_element_enum(family) else {
                continue;
            };
            if out.contains_key(&owner) {
                continue;
            }
            let Some(variants) = self.free_fns.enum_members(owner) else {
                continue;
            };
            let mut discriminants: Vec<u64> = variants
                .iter()
                .filter_map(|(_, value)| EnumValues::word((*value)?))
                .collect();
            // As `counted_codes` orders them: negative ones first.
            discriminants.sort_unstable_by_key(|&number| number as i64);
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
            out.insert(owner, encoding);
        }
        out
    }

    /// What the table of `owner` is kept as, if it depends on nothing but `std`: the
    /// enum, its `contract` and every operator it is computed from are there.
    fn kept_logic_table(
        &self,
        owner: DefId,
        ty: ImplOwner,
        contract: &OperatorCandidates<'_>,
        tables: &LogicTables,
    ) -> Option<String> {
        let own = |functions: &OperatorCandidates<'_>| {
            let mut files = functions.iter().map(|(_, _, found)| found.span.file);
            files.all(|file| tables.files.contains(&file))
        };
        let definition = self.resolved.def(owner)?;
        let operators = LOGIC_OPERATORS.into_iter().map(operator_key).chain(["not"]);
        (definition
            .span
            .is_some_and(|span| tables.files.contains(&span.file))
            && own(contract)
            && operators
                .filter_map(|key| self.op_impls.get(key, ty))
                .all(|functions| own(functions)))
        .then(|| {
            let module = definition.module.as_deref().unwrap_or_default();
            format!("{module}::{}", definition.name)
        })
    }

    /// A packed vector over a plain enum carries each element's code whole in
    /// its value plane and companion, [`CODE_BITS`](crate::ir::storage::CODE_BITS)
    /// bits, so its enum may have at most 16 variants; one
    /// of a single variant carries nothing. Either had no encoding, and its
    /// elements were silently truncated to their value bit, or a testbench
    /// write aborted the run (#775).
    pub(super) fn report_unpackable_enum_families(&mut self) {
        let mut families: Vec<(String, DefId)> = self
            .array_families
            .iter()
            .filter_map(|&owner| Some((self.free_fns.nominal_type_key(owner)?, owner)))
            .collect();
        families.sort_by(|left, right| left.0.cmp(&right.0));
        for (family, owner) in families {
            let Some(element_enum) = self.free_fns.family_element_enum(owner) else {
                continue;
            };
            // The encoding table is keyed by the element's output name.
            let Some(element) = self.free_fns.enum_id_key(element_enum) else {
                continue;
            };
            if self.logic_encoding(&element).is_some() {
                continue;
            }
            let Some(members) = self.free_fns.enum_members(element_enum) else {
                continue;
            };
            let count = members.len();
            let Some(declaration) = self.free_fns.declarations().structure(owner) else {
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
    pub(super) fn prepare_test_input_metavalues(&mut self, hierarchy: &Hierarchy) {
        let mut inputs = std::collections::BTreeSet::new();
        for &root in &hierarchy.roots {
            let entity = hierarchy.instance(root).entity_id;
            let Some(declaration) = self.free_fns.entity(entity) else {
                continue;
            };
            if !is_test_entity(declaration, self.resolved) {
                continue;
            }
            let root_path = hierarchy.root_path(root);
            let Some(implementations) = self.impls.get(&entity) else {
                continue;
            };
            let ports = super::source_processes::ConnectedPorts::new(
                hierarchy,
                root,
                &self.free_fns,
                &self.out,
            );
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
                        &ports,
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
                    }
                }
            }
        }
        for input in inputs {
            self.driven_companion(SignalId(input));
        }
    }

    /// Whether a packed signal's elements take a value its value bit alone
    /// does not hold: a metavalue, or a plain enum's third variant (#561).
    pub(super) fn carries_metavalues(&self, signal: SignalId) -> bool {
        self.out
            .array_element_enums
            .get(&signal.0)
            .and_then(|element| self.logic_encoding(element))
            .is_some_and(|encoding| encoding.value_bits.len() > encoding.binary.len())
    }

    /// The bits of a companion of `elements`.
    fn companion_bits(&self, elements: u32) -> u32 {
        companion_width(elements).unwrap_or(u32::MAX)
    }
}
