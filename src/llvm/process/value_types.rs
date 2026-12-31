//! The per-block value cache, and signedness, layout, and constant queries on
//! Process values.

use super::*;
use siox::ir::logic_planes::Elementwise;

/// How many bits wider a cached contextual value may be and still be
/// truncated for a narrower read rather than built again.
const WIDER_CONTEXT_SEARCH: u32 = 64;

/// Per-function value cache. Pure subgraphs use one entry regardless of the
/// enclosing branch predicate; checked accesses and host/foreign effects
/// include that predicate so a shared arena node cannot execute or latch on
/// an unselected source path.
pub(super) struct ProcessValueCache<'ctx, 'checks> {
    /// Captured call results are values, not mutable state loads. Clearing
    /// state-dependent expressions must not execute a captured call again.
    pub(super) evaluated_calls: HashMap<(ProcessValueId, Option<IntValue<'ctx>>), IntValue<'ctx>>,
    pub(super) emitted:
        HashMap<(ProcessValueId, Option<IntValue<'ctx>>, Option<u32>), IntValue<'ctx>>,
    /// Contextually widened arithmetic is not a layout conversion. Keep its
    /// width/signedness cache separate, so one shared node is evaluated once
    /// per consumer format without colliding with packed-layout entries.
    pub(super) contextual:
        HashMap<(ProcessValueId, Option<IntValue<'ctx>>, u32, bool), IntValue<'ctx>>,
    /// Metadata depends on the complete consumer layout (including its
    /// source-owned element encoding), not just the number of value bits.
    pub(super) metadata:
        HashMap<(ProcessValueId, Option<IntValue<'ctx>>, SourceLayout), IntValue<'ctx>>,
    /// Distinct arena leaves can refer to the same physical state. Reuse its
    /// assembled ABI words until an immediate write or foreign call occurs.
    pub(super) signals: HashMap<(SignalId, ProcessSignalState, u32), IntValue<'ctx>>,
    /// The stored element an index of an array of vectors or structs reads,
    /// read once for its values and its codes.
    pub(super) composite_elements:
        HashMap<(ProcessValueId, Option<IntValue<'ctx>>), IntValue<'ctx>>,
    /// What a value gives per element, the same wherever it is emitted.
    pub(super) elementwise: HashMap<(ProcessValueId, SourceLayout), Elementwise<ElementInput>>,
    pub(super) activity_sensitive: &'checks [bool],
    pub(super) meta_free: &'checks [bool],
    pub(super) debug: Option<&'checks DebugInfo<'ctx, 'checks>>,
    /// Runtime-owned inspection views belong to the current test root.
    pub(super) debug_root: Option<u32>,
    pub(super) value_frames: Vec<debug::ValueFrame<'ctx>>,
    pub(super) source_location: Option<inkwell::debug_info::DILocation<'ctx>>,
    /// A shared function's `Parameter` values, bound to its LLVM arguments.
    pub(super) parameters: HashMap<ProcessValueId, IntValue<'ctx>>,
    /// Native debug parameters retain each actual consumer format as SSA.
    pub(super) debug_arguments: Option<debug::ValueArguments<'ctx>>,
    /// Selected source-call results and their SSA availability predicates.
    pub(super) source_results: debug::ValueResults<'ctx>,
    /// The arguments of debug calls that can fail, each with its failure.
    pub(super) failing_arguments: debug::ValueResults<'ctx>,
    /// What dominating blocks of the process computed.
    pub(super) inherited: Option<Inherited<'ctx>>,
    /// The arguments [`evaluate_given`](super::values::evaluate_given) built
    /// that hold an effect, each with its activity: their readers' are
    /// narrower, and read what was built.
    pub(super) given: Vec<(ProcessValueId, Option<IntValue<'ctx>>)>,
    /// Memoized [`exact_width`](Self::exact_width) of arena values.
    exact_widths: HashMap<ProcessValueId, Option<u32>>,
    /// Where set, a value holding checks and no effect is built once, and its
    /// checks latch when the statement ends ([`super::checks`]).
    pub(super) deferred: Option<Deferred<'ctx, 'checks>>,
    /// The latches emitted when they were last tested: those after may hold
    /// a failure nothing has stopped on ([`stop_on_failure`]).
    pub(super) tested: u32,
    /// Where set, signals are read in place in the state planes.
    pub(super) planes: Option<&'checks StatePlanes>,
}

/// Values by key, each with the block that computed it.
type ByBlock<K, V> = HashMap<K, Vec<(usize, V)>>;

/// The values of a process that read no mutable place, for the blocks that the
/// block computing them dominates. Each is held once: a copy per block took
/// blocks times values of memory.
pub(super) struct DominatedValues<'ctx> {
    /// Where the walk of the dominator tree enters and leaves each block.
    walk: Vec<(usize, usize)>,
    emitted: ByBlock<(ProcessValueId, Option<IntValue<'ctx>>, Option<u32>), IntValue<'ctx>>,
    contextual: ByBlock<(ProcessValueId, Option<IntValue<'ctx>>, u32, bool), IntValue<'ctx>>,
    metadata: ByBlock<(ProcessValueId, Option<IntValue<'ctx>>, SourceLayout), IntValue<'ctx>>,
}

impl<'ctx> DominatedValues<'ctx> {
    /// `dominators` holds each block's immediate one.
    pub(super) fn new(dominators: &[Option<usize>]) -> Self {
        let mut children = vec![Vec::new(); dominators.len()];
        for (block, dominator) in dominators.iter().enumerate() {
            if let Some(dominator) = dominator.filter(|dominator| *dominator != block) {
                children[dominator].push(block);
            }
        }
        // A block the entry cannot reach is a root of its own.
        let mut pending: Vec<(usize, bool)> = (0..dominators.len())
            .filter(|&block| dominators[block].is_none_or(|dominator| dominator == block))
            .map(|block| (block, false))
            .collect();
        let mut walk = vec![(0, 0); dominators.len()];
        let mut step = 0;
        while let Some((block, left)) = pending.pop() {
            if left {
                walk[block].1 = step;
            } else {
                walk[block].0 = step;
                pending.push((block, true));
                pending.extend(children[block].iter().map(|&child| (child, false)));
            }
            step += 1;
        }
        Self {
            walk,
            emitted: HashMap::new(),
            contextual: HashMap::new(),
            metadata: HashMap::new(),
        }
    }

    /// The value of `key` from `block` or one that dominates it.
    fn get<K: Eq + std::hash::Hash>(
        &self,
        values: &ByBlock<K, IntValue<'ctx>>,
        key: &K,
        block: usize,
    ) -> Option<IntValue<'ctx>> {
        let (enter, leave) = self.walk[block];
        (values.get(key)?.iter())
            .find(|(from, _)| self.walk[*from].0 <= enter && leave <= self.walk[*from].1)
            .map(|(_, value)| *value)
    }
}

/// [`DominatedValues`] as one block reads them.
pub(super) type Inherited<'ctx> = (
    std::rc::Rc<std::cell::RefCell<DominatedValues<'ctx>>>,
    usize,
);

impl<'ctx, 'checks> ProcessValueCache<'ctx, 'checks> {
    pub(super) fn new(activity_sensitive: &'checks [bool], meta_free: &'checks [bool]) -> Self {
        Self {
            evaluated_calls: HashMap::new(),
            emitted: HashMap::new(),
            contextual: HashMap::new(),
            metadata: HashMap::new(),
            signals: HashMap::new(),
            composite_elements: HashMap::new(),
            elementwise: HashMap::new(),
            activity_sensitive,
            meta_free,
            debug: None,
            debug_root: None,
            value_frames: Vec::new(),
            source_location: None,
            parameters: HashMap::new(),
            debug_arguments: None,
            source_results: HashMap::new(),
            failing_arguments: HashMap::new(),
            inherited: None,
            exact_widths: HashMap::new(),
            given: Vec::new(),
            deferred: None,
            tested: latches_emitted(),
            planes: None,
        }
    }

    /// A signed width that holds `id`'s exact value however wide it is built,
    /// from its operands' widths: every node beneath it then holds its own
    /// exact value too, so building it wider only sign-extends it. `None`
    /// where the value depends on the width it is built at (a logical right
    /// shift or unsigned division of a negative number, a shift by a run-time
    /// amount, an inlined body), or is unknown.
    pub(super) fn exact_width(&mut self, design: &Design, id: ProcessValueId) -> Option<u32> {
        const LIMIT: u32 = 4096;
        let values = &design.process_ir.values;
        let mut pending = vec![(id, false)];
        while let Some((id, ready)) = pending.pop() {
            if self.exact_widths.contains_key(&id) {
                continue;
            }
            let value = values.get(id.0 as usize)?;
            let operands: &[ProcessValueId] = match &value.kind {
                ProcessValueKind::Binary { left, right, .. } => &[*left, *right],
                ProcessValueKind::Select {
                    then_value,
                    else_value,
                    ..
                } => &[*then_value, *else_value],
                ProcessValueKind::Unary { operand, .. } => std::slice::from_ref(operand),
                _ => &[],
            };
            if !ready {
                pending.push((id, true));
                pending.extend(
                    operands
                        .iter()
                        .filter(|operand| !self.exact_widths.contains_key(operand))
                        .map(|operand| (*operand, false)),
                );
                continue;
            }
            let width =
                |operand: &ProcessValueId| self.exact_widths.get(operand).copied().flatten();
            let leaf = value.bit_width.map(|width| width.saturating_add(1));
            let exact = match &value.kind {
                ProcessValueKind::Binary {
                    operation,
                    left,
                    right,
                } => {
                    use ProcessBinaryOp as Op;
                    let constant = || {
                        crate::ir::arena_constant_integer(*right, values)
                            .and_then(|amount| u32::try_from(amount).ok())
                    };
                    match operation {
                        Op::Add | Op::Sub | Op::SignedAdd | Op::SignedSub => {
                            Some(width(left)?.max(width(right)?).saturating_add(1))
                        }
                        Op::Mul | Op::SignedMul => Some(width(left)?.saturating_add(width(right)?)),
                        Op::SignedDiv => Some(width(left)?.saturating_add(1)),
                        Op::SignedRem | Op::And | Op::Or | Op::Xor => {
                            Some(width(left)?.max(width(right)?))
                        }
                        // The operand is built one bit wider than the
                        // result: a shift by one or more narrows it by one.
                        Op::ArithmeticShr if constant().is_some_and(|amount| amount > 0) => {
                            Some(width(left)?.saturating_sub(1).max(1))
                        }
                        Op::ArithmeticShr => width(left),
                        Op::Shl => Some(width(left)?.saturating_add(constant()?)),
                        Op::Eq
                        | Op::Ne
                        | Op::Lt
                        | Op::Le
                        | Op::Gt
                        | Op::Ge
                        | Op::SignedLt
                        | Op::SignedLe
                        | Op::SignedGt
                        | Op::SignedGe => Some(2),
                        _ => None,
                    }
                }
                ProcessValueKind::Unary {
                    operation: ProcessUnaryOp::Neg,
                    operand,
                } => width(operand).map(|width| width.saturating_add(1)),
                ProcessValueKind::Unary {
                    operation: ProcessUnaryOp::Not,
                    operand,
                } => width(operand),
                ProcessValueKind::Select {
                    then_value,
                    else_value,
                    ..
                } => Some(width(then_value)?.max(width(else_value)?)),
                // Read at their own width and extended: one bit more holds
                // them. Not a parameter or a debug body's argument, which the
                // caller may have built wider than its node's width, nor an
                // inlined body, built at the reader's width.
                ProcessValueKind::Number(_)
                | ProcessValueKind::Unary { .. }
                | ProcessValueKind::Local { .. }
                | ProcessValueKind::Storage(_)
                | ProcessValueKind::StorageState { .. }
                | ProcessValueKind::Signal { .. }
                | ProcessValueKind::Field { .. }
                | ProcessValueKind::Index { .. }
                | ProcessValueKind::BitSlice { .. }
                | ProcessValueKind::PackedSlice { .. }
                | ProcessValueKind::CheckedIndex { .. }
                | ProcessValueKind::TableLookup { .. }
                | ProcessValueKind::RawResize { .. }
                | ProcessValueKind::MetaCompare { .. } => leaf,
                _ => None,
            };
            let exact = exact.filter(|_| {
                !self
                    .debug_arguments
                    .as_ref()
                    .is_some_and(|arguments| arguments.contains(id))
            });
            self.exact_widths
                .insert(id, exact.filter(|exact| *exact <= LIMIT));
        }
        self.exact_widths.get(&id).copied().flatten()
    }

    pub(super) fn requires_activity(&self, value: ProcessValueId) -> bool {
        self.debug
            .is_some_and(|debug| debug.value_requires_activity(value))
            || self
                .activity_sensitive
                .get(value.0 as usize)
                .copied()
                .unwrap_or(false)
    }

    pub(super) fn key(
        &self,
        value: ProcessValueId,
        active: Option<IntValue<'ctx>>,
        layout_width: Option<u32>,
    ) -> (ProcessValueId, Option<IntValue<'ctx>>, Option<u32>) {
        (
            value,
            self.requires_activity(value).then_some(active).flatten(),
            layout_width,
        )
    }

    pub(super) fn clear(&mut self) {
        self.emitted.clear();
        self.contextual.clear();
        self.metadata.clear();
        self.signals.clear();
        self.composite_elements.clear();
        self.source_results.clear();
        self.failing_arguments.clear();
        self.given.clear();
        self.inherited = None;
        self.forget_checks();
    }

    /// Cache `value` as `key`'s, under the activity its entry is stored by.
    pub(super) fn insert_emitted(
        &mut self,
        key: (ProcessValueId, Option<IntValue<'ctx>>, Option<u32>),
        value: IntValue<'ctx>,
    ) {
        let key = (key.0, self.stored(key.0, key.1), key.2);
        self.emitted.insert(key, value);
    }

    /// [`Self::insert_emitted`] for a value at a contextual width.
    pub(super) fn insert_contextual(
        &mut self,
        key: (ProcessValueId, Option<IntValue<'ctx>>, u32, bool),
        value: IntValue<'ctx>,
    ) {
        let key = (key.0, self.stored(key.0, key.1), key.2, key.3);
        self.contextual.insert(key, value);
    }

    /// [`Self::insert_emitted`] for a companion.
    pub(super) fn insert_metadata(
        &mut self,
        key: (ProcessValueId, Option<IntValue<'ctx>>, SourceLayout),
        value: IntValue<'ctx>,
    ) {
        let key = (key.0, self.stored(key.0, key.1), key.2);
        self.metadata.insert(key, value);
    }

    /// Hand the values that read no mutable place to the blocks `block`
    /// dominates. Within one activation without suspends, storage writes or
    /// runtime calls such a value is the same wherever it is read.
    pub(super) fn bequeath(
        &mut self,
        block: usize,
        place_free: &[bool],
        values: &mut DominatedValues<'ctx>,
    ) {
        fn hand<K: Eq + std::hash::Hash, V>(
            from: &mut HashMap<K, V>,
            to: &mut ByBlock<K, V>,
            block: usize,
            free: impl Fn(&K, &V) -> bool,
        ) {
            for (key, value) in from.extract_if(|key, value| free(key, value)) {
                to.entry(key).or_default().push((block, value));
            }
        }
        let mut emitted = std::mem::take(&mut self.emitted);
        let mut contextual = std::mem::take(&mut self.contextual);
        let mut metadata = std::mem::take(&mut self.metadata);
        // A value whose checks latched only where selected is not reused
        // where it may be reached otherwise.
        let free = |value: ProcessValueId, built: &IntValue<'ctx>| {
            place_free.get(value.0 as usize).copied().unwrap_or(false)
                && self.covered(value, *built)
        };
        hand(&mut emitted, &mut values.emitted, block, |key, value| {
            free(key.0, value)
        });
        hand(
            &mut contextual,
            &mut values.contextual,
            block,
            |key, value| free(key.0, value),
        );
        hand(&mut metadata, &mut values.metadata, block, |key, value| {
            free(key.0, value)
        });
        self.emitted = emitted;
        self.contextual = contextual;
        self.metadata = metadata;
    }

    /// The companion already built of `key`.
    pub(super) fn metadata_value(
        &self,
        key: &(ProcessValueId, Option<IntValue<'ctx>>, SourceLayout),
    ) -> Option<IntValue<'ctx>> {
        let active = key.1;
        let stored = self.stored(key.0, key.1);
        let normalized;
        let key = if stored == active {
            key
        } else {
            normalized = (key.0, stored, key.2.clone());
            &normalized
        };
        if let Some(value) = self.metadata.get(key).copied() {
            return self.reuse(key.0, active, value).then_some(value);
        }
        let (values, block) = self.inherited.as_ref()?;
        let values = values.borrow();
        values.get(&values.metadata, key, *block)
    }

    pub(super) fn emitted_value(
        &self,
        key: (ProcessValueId, Option<IntValue<'ctx>>, Option<u32>),
    ) -> Option<IntValue<'ctx>> {
        let active = key.1;
        let key = (key.0, self.stored(key.0, key.1), key.2);
        if let Some(value) = self.emitted.get(&key).copied() {
            return self.reuse(key.0, active, value).then_some(value);
        }
        let inherited = || {
            let (values, block) = self.inherited.as_ref()?;
            let values = values.borrow();
            values.get(&values.emitted, &key, *block)
        };
        inherited().or_else(|| {
            // Debug predicates must not re-expand a source value that already
            // ran unconditionally. Cache pruning ensures that it dominates.
            (self.debug.is_some() && key.1.is_some())
                .then(|| self.emitted.get(&(key.0, None, key.2)).copied())
                .flatten()
        })
    }

    pub(super) fn contextual_value(
        &self,
        key: (ProcessValueId, Option<IntValue<'ctx>>, u32, bool),
    ) -> Option<IntValue<'ctx>> {
        let active = key.1;
        let key = (key.0, self.stored(key.0, key.1), key.2, key.3);
        if let Some(value) = self.contextual.get(&key).copied() {
            return self.reuse(key.0, active, value).then_some(value);
        }
        let inherited = || {
            let (values, block) = self.inherited.as_ref()?;
            let values = values.borrow();
            values.get(&values.contextual, &key, *block)
        };
        inherited().or_else(|| {
            (self.debug.is_some() && key.1.is_some())
                .then(|| self.contextual.get(&(key.0, None, key.2, key.3)).copied())
                .flatten()
        })
    }

    /// The value of `key` already emitted at a wider contextual width with the
    /// same signedness, if one is cached. For a value whose exact width fits
    /// the narrower one, its low bits are what building it there would give.
    pub(super) fn wider_contextual_value(
        &self,
        key: (ProcessValueId, Option<IntValue<'ctx>>, u32, bool),
    ) -> Option<IntValue<'ctx>> {
        (key.2.saturating_add(1)..=key.2.saturating_add(WIDER_CONTEXT_SEARCH))
            .find_map(|width| self.contextual_value((key.0, key.1, width, key.3)))
    }

    /// Values available before a branch dominate both its arm and its join.
    /// Snapshot handles, not keys: invalidation can replace an existing key
    /// with a branch-only instruction, which must not escape the arm.
    pub(super) fn dominating_values(&self) -> std::collections::HashSet<IntValue<'ctx>> {
        self.emitted
            .values()
            .chain(self.contextual.values())
            .chain(self.metadata.values())
            .chain(self.signals.values())
            .chain(self.composite_elements.values())
            .chain(self.evaluated_calls.values())
            .copied()
            .chain(
                (self.source_results.values())
                    .chain(self.failing_arguments.values())
                    .flat_map(|(value, with)| [*value, *with]),
            )
            .collect()
    }

    /// Prune branch-only definitions without resurrecting invalidated reads.
    pub(super) fn retain_dominating(&mut self, values: &std::collections::HashSet<IntValue<'ctx>>) {
        self.emitted.retain(|_, value| values.contains(value));
        self.contextual.retain(|_, value| values.contains(value));
        self.metadata.retain(|_, value| values.contains(value));
        self.signals.retain(|_, value| values.contains(value));
        self.composite_elements
            .retain(|_, value| values.contains(value));
        self.evaluated_calls
            .retain(|_, value| values.contains(value));
        for results in [&mut self.source_results, &mut self.failing_arguments] {
            results.retain(|_, (value, with)| values.contains(value) && values.contains(with));
        }
    }

    /// What is cached now, for [`Self::restore_checked`].
    pub(super) fn held_values(&self) -> HeldValues<'ctx> {
        HeldValues {
            emitted: self.emitted.clone(),
            contextual: self.contextual.clone(),
            metadata: self.metadata.clone(),
            composite_elements: self.composite_elements.clone(),
            source_results: self.source_results.clone(),
        }
    }

    /// Forget the values that hold a check built since `held`: their failures
    /// were taken out again, so a reader must build them itself.
    pub(super) fn restore_checked(&mut self, held: HeldValues<'ctx>) {
        fn restore<K: Eq + std::hash::Hash, V: PartialEq>(
            values: &mut HashMap<K, V>,
            held: &HashMap<K, V>,
            checked: impl Fn(&K) -> bool,
        ) {
            values.retain(|key, value| !checked(key) || held.get(key) == Some(value));
        }
        let sensitive = self.activity_sensitive;
        let checked = |id: ProcessValueId| sensitive.get(id.0 as usize) == Some(&true);
        restore(&mut self.emitted, &held.emitted, |key| checked(key.0));
        restore(&mut self.contextual, &held.contextual, |key| checked(key.0));
        restore(&mut self.metadata, &held.metadata, |key| checked(key.0));
        restore(
            &mut self.composite_elements,
            &held.composite_elements,
            |key| checked(key.0),
        );
        restore(&mut self.source_results, &held.source_results, |key| {
            checked(key.0)
        });
    }
}

/// What a cache held when [`ProcessValueCache::held_values`] was called.
pub(super) struct HeldValues<'ctx> {
    emitted: HashMap<(ProcessValueId, Option<IntValue<'ctx>>, Option<u32>), IntValue<'ctx>>,
    contextual: HashMap<(ProcessValueId, Option<IntValue<'ctx>>, u32, bool), IntValue<'ctx>>,
    metadata: HashMap<(ProcessValueId, Option<IntValue<'ctx>>, SourceLayout), IntValue<'ctx>>,
    composite_elements: HashMap<(ProcessValueId, Option<IntValue<'ctx>>), IntValue<'ctx>>,
    source_results: debug::ValueResults<'ctx>,
}

/// Emit an arena value and convert it to the operation's contextual width.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_value_at<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    width: u32,
    signed: bool,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let request = cache.request(id, active);
    let value = process_value_at_built(
        context,
        module,
        builder,
        design,
        id,
        width,
        signed,
        active,
        index_sites,
        cache,
    );
    cache.finish(request, id, value);
    value
}

/// [`process_value_at`] once its request is recorded.
#[allow(clippy::too_many_arguments)]
fn process_value_at_built<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    width: u32,
    signed: bool,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    let _location = debug::ValueLocationGuard::new(builder, cache, value.span);
    if let Some(parameter) = cache.parameters.get(&id).copied() {
        debug::capture_value(builder, design, cache, id, parameter);
        return if signed && process_value_is_signed(design, id) {
            fit_signed(builder, parameter, width)
        } else {
            fit(builder, parameter, width)
        };
    }
    if let Some(parameter) = debug::argument_value(
        module,
        builder,
        design,
        cache,
        (id, width, signed, None),
        active,
    ) {
        debug::capture_value(builder, design, cache, id, parameter);
        return Some(parameter);
    }
    let natural_width = value.bit_width?;
    if matches!(value.kind, ProcessValueKind::SharedCall { .. }) {
        let narrow_integer = width > natural_width
            && natural_width < 64
            && matches!(value.ty, Some(siox::types::Ty::Integer));
        if !narrow_integer {
            let result = process_value(
                context,
                module,
                builder,
                design,
                id,
                active,
                index_sites,
                cache,
            )?;
            return if signed && process_value_is_signed(design, id) {
                fit_signed(builder, result, width)
            } else {
                fit(builder, result, width)
            };
        }
    }
    if let ProcessValueKind::InlineCall {
        operand, source, ..
    } = &value.kind
    {
        let key = (id, cache.key(id, active, None).1, width, signed);
        if let Some(value) = cache.contextual_value(key) {
            debug::capture_value(builder, design, cache, id, value);
            return Some(value);
        }
        if cache.debug.is_none() {
            evaluate_given(
                context,
                module,
                builder,
                design,
                id,
                active,
                index_sites,
                cache,
            )?;
        }
        let emitted = debug::inline_value(
            module,
            builder,
            design,
            id,
            *operand,
            source.as_deref(),
            width,
            signed,
            None,
            active,
            index_sites,
            cache,
            |builder, cache, active, operand| {
                process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    operand,
                    width,
                    signed,
                    active,
                    index_sites,
                    cache,
                )
            },
        )?;
        cache.insert_contextual(key, emitted);
        debug::capture_value(builder, design, cache, id, emitted);
        return Some(emitted);
    }
    // Arithmetic is evaluated in the width supplied by its consumer, not
    // necessarily in the minimum width recorded on the arena node. This is
    // observable for kernel integers: evaluating `0 - 7` as i3 first turns it
    // into `1`, and extending that result to the extern-C i64 ABI cannot
    // recover `-7`. The established digital emitter has the same `emit_at`
    // rule. Preserve explicit narrowing by taking this path only when a
    // consumer widens the expression.
    //
    // A value typed as a sized vector of exactly its own width wraps there
    // first: `d << 1` on a `signed<8>` is 50, and recomputed at a divisor's
    // wider width it was -206, so `-72 / (d << 1)` came out 0. (A raw
    // fixed-point product is wider than its type, and still widens.)
    let sized_vector = matches!(
        value.ty,
        Some(siox::types::Ty::Array { family: Some(_), len, .. }) if len == natural_width
    );
    // A kernel number shifts in its word: `n << 0` of a -1, read one bit wider
    // by a comparison, was 2^64 - 1, and `ufixed<8, 0>(n)` saturated to 255.
    let shifted_number = natural_width >= 64
        && matches!(
            value.ty,
            Some(siox::types::Ty::Integer | siox::types::Ty::Natural)
        )
        && matches!(
            value.kind,
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Shl,
                ..
            }
        );
    if width > natural_width && !sized_vector && !shifted_number {
        let key = (id, cache.key(id, active, None).1, width, signed);
        if let Some(value) = cache.contextual_value(key) {
            debug::capture_value(builder, design, cache, id, value);
            return Some(value);
        }
        let exact = cache.exact_width(design, id);
        if let Some(wider) = exact
            .filter(|exact| *exact <= width)
            .and_then(|_| cache.wider_contextual_value(key))
        {
            let value = fit(builder, wider, width)?;
            cache.insert_contextual(key, value);
            debug::capture_value(builder, design, cache, id, value);
            return Some(value);
        }
        // A value built at a width holding its exact value sign-extends to
        // any wider read: a loop's state, read one bit wider by each later
        // step, is then built once rather than once per step.
        if let Some(exact) = exact.filter(|exact| *exact < width) {
            if let Some(narrower) = (exact..width)
                .rev()
                .find_map(|narrower| cache.contextual_value((key.0, key.1, narrower, signed)))
            {
                let value = fit_signed(builder, narrower, width)?;
                cache.insert_contextual(key, value);
                debug::capture_value(builder, design, cache, id, value);
                return Some(value);
            }
        }
        let contextual = match &value.kind {
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::Neg,
                operand,
            } if !process_value_is_real(design, id) => {
                let operand = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *operand,
                    width,
                    signed,
                    active,
                    index_sites,
                    cache,
                )?;
                Some(builder.build_int_neg(operand, "pv.context.neg").ok()?)
            }
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => Some(process_binary(
                context,
                module,
                builder,
                design,
                id,
                operation,
                *left,
                *right,
                width,
                active,
                index_sites,
                cache,
            )?),
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => Some(process_select(
                context,
                module,
                builder,
                design,
                id,
                *condition,
                *then_value,
                *else_value,
                width,
                active,
                index_sites,
                cache,
            )?),
            _ => None,
        };
        if let Some(value) = contextual {
            cache.insert_contextual(key, value);
            debug::capture_value(builder, design, cache, id, value);
            return Some(value);
        }
    }
    let value = process_value(
        context,
        module,
        builder,
        design,
        id,
        active,
        index_sites,
        cache,
    )?;
    if signed && process_value_is_signed(design, id) {
        fit_signed(builder, value, width)
    } else {
        fit(builder, value, width)
    }
}

/// Emit a scalar select at its consumer's width while retaining the activity
/// predicates that make checked expressions in an unselected arm inert.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_select<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    condition: ProcessValueId,
    then_value: ProcessValueId,
    else_value: ProcessValueId,
    width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let condition = process_value(
        context,
        module,
        builder,
        design,
        condition,
        active,
        index_sites,
        cache,
    )?;
    let condition = as_condition(builder, condition)?;
    let source_frame = cache.debug.is_some() && !cache.value_frames.is_empty();
    if debug::requires_source_selection(design, cache, id, [then_value, else_value]) {
        return debug::selected_value(
            module,
            builder,
            design,
            id,
            condition,
            None,
            cache,
            |builder, _, id, cache| {
                process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    id,
                    width,
                    true,
                    active,
                    index_sites,
                    cache,
                )
            },
        );
    }
    let checked_arms = !source_frame
        && (cache.requires_activity(then_value) || cache.requires_activity(else_value));
    let (then_active, else_active) = if !checked_arms {
        (None, None)
    } else {
        let then_active =
            Some(cache.narrow(builder, active, condition, "pv.select.then.active")?);
        let not_selected = builder.build_not(condition, "pv.select.not").ok()?;
        let else_active =
            Some(cache.narrow(builder, active, not_selected, "pv.select.else.active")?);
        (then_active, else_active)
    };
    let then_value = process_value_at(
        context,
        module,
        builder,
        design,
        then_value,
        width,
        true,
        then_active,
        index_sites,
        cache,
    )?;
    let else_value = process_value_at(
        context,
        module,
        builder,
        design,
        else_value,
        width,
        true,
        else_active,
        index_sites,
        cache,
    )?;
    builder
        .build_select(condition, then_value, else_value, "pv.select")
        .ok()
        .map(|value| value.into_int_value())
}

/// Whether a scalar arena value denotes a signed mathematical result rather
/// than merely carrying a bit pattern whose high bit happens to be set.
///
/// This distinction matters when a signed operation widens an operand. The
/// minimum representation of the positive literal `3` is `i2 3`, but it must
/// zero-extend to `i65 3`; blindly sign-extending it would turn it into `-1`.
/// Conversely, a negative-capable kernel-integer signal and the result of a
/// signed arithmetic operation must preserve their sign. This mirrors the
/// established digital emitter's contextual signed-operand rules.
/// Whether a value reads as a signed kernel integer: any value it may take
/// (an arm of a selection, a call's result) does. Walked once per node, as
/// [`process_value_layout`] walks selections.
pub(super) fn process_value_is_signed(design: &Design, id: ProcessValueId) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![id];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        match process_value_signed_here(design, id) {
            Ok(true) => return true,
            Ok(false) => {}
            Err(next) => pending.extend(next),
        }
    }
    false
}

/// One node's answer, or the values that decide it.
fn process_value_signed_here(
    design: &Design,
    id: ProcessValueId,
) -> Result<bool, Vec<ProcessValueId>> {
    let Some(value) = design.process_ir.values.get(id.0 as usize) else {
        return Ok(false);
    };
    // A checked index is its index, passed on unchanged: an `integer<0..2>`
    // holding 2 in two bits is no -2 because the check is typed `integer`.
    // Read as one, `vs[i] = 6` wrote `vs[1]`.
    if let ProcessValueKind::CheckedIndex { index, .. } = value.kind {
        return Err(vec![index]);
    }
    // A literal past the kernel word is the non-negative number it spells,
    // though the checker names it `integer`: sign-extended, `0x7FFF..F`
    // (127 bits) read as -1 and `0x7FFF..F + 1` came out 0.
    if matches!(
        value.kind,
        ProcessValueKind::Number(ProcessNumber::Integer(_))
    ) && matches!(value.ty, None | Some(siox::types::Ty::Integer))
        && value.bit_width.is_some_and(|width| width > 64)
    {
        return Ok(false);
    }
    // So is one of a type over `integer` that is held in just the bits it
    // needs: `2ns` is 2000000 in 21 bits, the highest of them set.
    if matches!(
        value.kind,
        ProcessValueKind::Number(ProcessNumber::Integer(_))
    ) && matches!(value.ty, Some(siox::types::Ty::Named(..)))
        && value.bit_width.is_some_and(|width| width < 64)
    {
        return Ok(false);
    }
    let event = matches!(
        value.kind,
        ProcessValueKind::Signal {
            state: ProcessSignalState::Event,
            ..
        }
    );
    if !event {
        if let Some(layout) = process_value_layout(design, id) {
            match layout.kind {
                LayoutKind::Scalar {
                    domain: siox::ir::ScalarDomain::Integer,
                    ..
                }
                | LayoutKind::Packed { .. } => return Ok(process_layout_is_signed(layout)),
                _ => {}
            }
        }
        if value
            .ty
            .as_ref()
            .is_some_and(|ty| process_type_is_signed(design, ty))
        {
            return Ok(true);
        }
    }
    Ok(match &value.kind {
        ProcessValueKind::InlineCall { operand, .. } => return Err(vec![*operand]),
        ProcessValueKind::Signal { signals, state } => {
            let [signal] = signals.as_slice() else {
                return Ok(false);
            };
            !matches!(state, ProcessSignalState::Event)
                && design.signals.get(signal.0 as usize).is_some_and(|signal| {
                    signal.integer && signal.range.map(|(left, _)| left < 0).unwrap_or(true)
                })
        }
        ProcessValueKind::Local { .. }
        | ProcessValueKind::Storage(_)
        | ProcessValueKind::RawResize { .. } => false,
        ProcessValueKind::Unary { operation, .. } => matches!(
            operation,
            ProcessUnaryOp::Neg | ProcessUnaryOp::RealToInteger | ProcessUnaryOp::NaturalToInteger
        ),
        ProcessValueKind::Binary { operation, .. } => matches!(
            operation,
            ProcessBinaryOp::SignedAdd
                | ProcessBinaryOp::SignedSub
                | ProcessBinaryOp::SignedMul
                | ProcessBinaryOp::SignedDiv
                | ProcessBinaryOp::SignedRem
                | ProcessBinaryOp::ArithmeticShr
        ),
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => return Err(vec![*then_value, *else_value]),
        ProcessValueKind::Match { arms, .. } => {
            return Err(arms.iter().map(|arm| arm.value).collect())
        }
        ProcessValueKind::CheckedIndex { index, .. } => return Err(vec![*index]),
        ProcessValueKind::ForeignCall { integer_result, .. } => *integer_result,
        _ => false,
    })
}

pub(super) fn process_value_is_real(design: &Design, id: ProcessValueId) -> bool {
    let Some(value) = design.process_ir.values.get(id.0 as usize) else {
        return false;
    };
    if matches!(value.ty, Some(siox::types::Ty::Real))
        || process_value_layout(design, id).is_some_and(|layout| {
            matches!(
                layout.kind,
                LayoutKind::Scalar {
                    domain: siox::ir::ScalarDomain::Real,
                    ..
                }
            )
        })
    {
        return true;
    }
    match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Real(_)) => true,
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Neg,
            operand,
        } => process_value_is_real(design, *operand),
        ProcessValueKind::Binary { operation, .. } => matches!(
            operation,
            ProcessBinaryOp::FloatAdd
                | ProcessBinaryOp::FloatSub
                | ProcessBinaryOp::FloatMul
                | ProcessBinaryOp::FloatDiv
                | ProcessBinaryOp::FloatRem
                | ProcessBinaryOp::FloatCall(_)
        ),
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => {
            process_value_is_real(design, *then_value) || process_value_is_real(design, *else_value)
        }
        ProcessValueKind::ForeignCall { float_result, .. } => *float_result,
        ProcessValueKind::HostCall {
            operation: ProcessHostValueOp::Uniform,
            ..
        } => true,
        _ => false,
    }
}

pub(super) fn process_type_is_signed(design: &Design, ty: &siox::types::Ty) -> bool {
    matches!(ty, siox::types::Ty::Integer)
        || matches!(
            ty,
            siox::types::Ty::Array {
                family: Some(family),
                ..
            } if design.signed_families.contains(family)
        )
}

/// The vector whose number `value` is: the operand of `integer(u)`.
pub(super) fn number_of_vector(
    design: &Design,
    value: &siox::ir::ProcessValue,
) -> Option<ProcessValueId> {
    let (ProcessValueKind::RawResize { operand }
    | ProcessValueKind::Unary {
        operation: ProcessUnaryOp::WordToNumber { .. },
        operand,
    }) = value.kind
    else {
        return None;
    };
    let number = matches!(
        value.ty,
        Some(siox::types::Ty::Integer | siox::types::Ty::Natural)
    );
    let of_vector = matches!(
        design.process_ir.values.get(operand.0 as usize)?.ty,
        Some(siox::types::Ty::Array {
            family: Some(_),
            ..
        })
    );
    (number && of_vector).then_some(operand)
}

/// Whether `id` is an `integer` declared with a negative bound
/// (`integer<-8..7>`): kept in its range's bits, in two's complement. A
/// narrow `integer` without one (an enum's code) is unsigned.
pub(super) fn declared_negative_integer(design: &Design, id: ProcessValueId) -> bool {
    declared_integer_sign(design, id) == Some(true)
}

/// Whether the range that `id`, an `integer`, is declared with has negative
/// numbers; `None` without a range.
pub(super) fn declared_integer_sign(design: &Design, id: ProcessValueId) -> Option<bool> {
    if let Some(LayoutKind::Scalar {
        domain: siox::ir::ScalarDomain::Integer,
        value_range: Some((left, _)),
        ..
    }) = process_value_layout(design, id).map(|layout| &layout.kind)
    {
        return Some(*left < 0);
    }
    match &design
        .process_ir
        .values
        .get(id.0 as usize)
        .map(|value| &value.kind)
    {
        Some(ProcessValueKind::InlineCall { operand, .. }) => {
            declared_integer_sign(design, *operand)
        }
        Some(ProcessValueKind::Signal { signals, state })
            if !matches!(state, ProcessSignalState::Event) =>
        {
            let [signal] = signals.as_slice() else {
                return None;
            };
            let signal = design.signals.get(signal.0 as usize)?;
            let (left, _) = signal.range.filter(|_| signal.integer)?;
            Some(left < 0)
        }
        _ => None,
    }
}

pub(super) fn process_layout_is_signed(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Scalar {
            domain: siox::ir::ScalarDomain::Integer,
            value_range,
            ..
        } => value_range.is_none_or(|(left, _)| left < 0),
        LayoutKind::Packed { signed, .. } => *signed,
        _ => false,
    }
}

pub(super) fn layout_for_type<'a>(
    design: &'a Design,
    ty: &siox::types::Ty,
) -> Option<&'a SourceLayout> {
    let mut candidates = design
        .process_ir
        .storages
        .iter()
        .filter(|storage| storage.ty.as_ref() == Some(ty))
        .filter_map(|storage| storage.layout.as_ref())
        .chain(
            design
                .process_ir
                .processes
                .iter()
                .flat_map(|process| &process.locals)
                .filter(|local| local.ty.as_ref() == Some(ty))
                .filter_map(|local| local.layout.as_ref()),
        );
    let first = candidates.next()?;
    // Same shape, declared in different places (`v: unsigned<8>` and a
    // function's `-> unsigned<8>`), is one layout: spans only anchor
    // diagnostics (#483).
    // A number's range is that of its declaration: -23 is no `integer<0..15>`
    // for the design holding one, and was read as 2^64 - 23.
    let ranged = matches!(
        first.kind,
        LayoutKind::Scalar {
            value_range: Some(_),
            ..
        }
    );
    // Nor does an `unsigned` of no length say which: `unsigned<16>(k) xor e`
    // was cut to the 8 bits of another function's.
    let open = matches!(ty, siox::types::Ty::Array { len: 0, .. })
        && matches!(first.kind, LayoutKind::Packed { .. });
    (!ranged && !open && candidates.all(|candidate| candidate.kind == first.kind)).then_some(first)
}

pub(super) fn signal_layout<'a>(
    design: &'a Design,
    signals: &[SignalId],
) -> Option<&'a SourceLayout> {
    let first = design.signals.get(signals.first()?.0 as usize)?;
    let mut candidates = design
        .source_layouts
        .iter()
        .filter(|(path, _)| {
            first.path == **path
                || first
                    .path
                    .strip_prefix(path.as_str())
                    .is_some_and(|suffix| suffix.starts_with('.') || suffix.starts_with('['))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    candidates.into_iter().find_map(|(root, layout)| {
        let suffix = first.path.strip_prefix(root)?;
        let mut prefixes = vec![""];
        let mut offset = 0usize;
        while offset < suffix.len() {
            let rest = &suffix[offset..];
            let consumed = if let Some(field) = rest.strip_prefix('.') {
                1 + field.find(['.', '[']).unwrap_or(field.len())
            } else if let Some(index) = rest.strip_prefix('[') {
                1 + index.find(']')? + 1
            } else {
                return None;
            };
            offset = offset.checked_add(consumed)?;
            prefixes.push(&suffix[..offset]);
        }
        prefixes.into_iter().rev().find_map(|projection| {
            let path = format!("{root}{projection}");
            let field = format!("{path}.");
            let element = format!("{path}[");
            let leaves = design
                .signals
                .iter()
                .enumerate()
                .filter(|(_, signal)| {
                    signal.path == path
                        || signal.path.starts_with(&field)
                        || signal.path.starts_with(&element)
                })
                .filter_map(|(index, _)| u32::try_from(index).ok())
                .filter(|index| {
                    !design.meta_of.values().any(|companion| companion == index)
                        && !design.metavalue_temps.contains(index)
                })
                .map(SignalId)
                .collect::<Vec<_>>();
            (leaves == signals)
                .then(|| projection_slice(layout, projection).map(|slice| slice.layout))
                .flatten()
        })
    })
}

/// Recursive layout carried by one arena value. This is intentionally based
/// only on finalized IR metadata: backends never consult source syntax.
pub(super) fn process_value_layout(design: &Design, id: ProcessValueId) -> Option<&SourceLayout> {
    if let Some(layout) = design
        .process_ir
        .value_layouts
        .get(id.0 as usize)
        .and_then(Option::as_ref)
    {
        return Some(layout);
    }
    let value = design.process_ir.values.get(id.0 as usize)?;
    match &value.kind {
        ProcessValueKind::InlineCall { operand, .. } => process_value_layout(design, *operand),
        ProcessValueKind::Storage(storage) => {
            let storage = design.process_ir.storages.get(storage.0 as usize)?;
            storage.layout.as_ref().or_else(|| {
                storage
                    .ty
                    .as_ref()
                    .and_then(|ty| layout_for_type(design, ty))
            })
        }
        ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => {
            let storage = design.process_ir.storages.get(storage.0 as usize)?;
            storage.layout.as_ref().or_else(|| {
                storage
                    .ty
                    .as_ref()
                    .and_then(|ty| layout_for_type(design, ty))
            })
        }
        ProcessValueKind::StorageState { .. } => None,
        ProcessValueKind::Local { process, local } => {
            let local = design
                .process_ir
                .processes
                .get(process.0 as usize)?
                .locals
                .get(local.0 as usize)?;
            local
                .layout
                .as_ref()
                .or_else(|| local.ty.as_ref().and_then(|ty| layout_for_type(design, ty)))
        }
        ProcessValueKind::Signal { signals, .. } => signal_layout(design, signals),
        ProcessValueKind::Field { base, field } => {
            field_slice(process_value_layout(design, *base)?, field).map(|slice| slice.layout)
        }
        ProcessValueKind::Index { base, index } => {
            let layout = process_value_layout(design, *base)?;
            let LayoutKind::Array { element, .. } = &layout.kind else {
                return None;
            };
            if let Some(index) = process_constant_i64(design, *index) {
                array_slice(layout, index).map(|slice| slice.layout)
            } else {
                Some(element)
            }
        }
        // A selection has its arms' layout when every arm agrees. Walked
        // once per node: recursing into both arms of nested selections over
        // shared values (a loop of guarded element writes) was exponential.
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => {
            let mut seen = std::collections::HashSet::new();
            let mut pending = vec![*then_value, *else_value];
            let mut found: Option<&SourceLayout> = None;
            while let Some(arm) = pending.pop() {
                if !seen.insert(arm) {
                    continue;
                }
                let retained = design
                    .process_ir
                    .value_layouts
                    .get(arm.0 as usize)
                    .and_then(Option::as_ref);
                if let (
                    None,
                    Some(ProcessValueKind::Select {
                        then_value,
                        else_value,
                        ..
                    }),
                ) = (
                    retained,
                    design
                        .process_ir
                        .values
                        .get(arm.0 as usize)
                        .map(|v| &v.kind),
                ) {
                    pending.extend([*then_value, *else_value]);
                    continue;
                }
                let layout = process_value_layout(design, arm)?;
                match found {
                    None => found = Some(layout),
                    Some(previous) if source_layout_same_shape(previous, layout) => {}
                    Some(_) => return None,
                }
            }
            found
        }
        ProcessValueKind::Construct { ty, .. } => value
            .ty
            .as_ref()
            .or(ty.as_ref())
            .and_then(|ty| layout_for_type(design, ty)),
        ProcessValueKind::Array(_) => value.ty.as_ref().and_then(|ty| layout_for_type(design, ty)),
        _ => value.ty.as_ref().and_then(|ty| layout_for_type(design, ty)),
    }
}

/// Width to use while emitting one value through an expected source layout.
///
/// Recursive arrays and structs are represented as one packed Process value,
/// so their canonical width belongs to the value itself. The layout remains
/// necessary for field/element offsets, but must not manufacture a missing
/// aggregate width. Scalar and packed-vector layouts may still provide a
/// consumer width for the ordinary widening/coercion path.
pub(super) fn process_value_width_in_layout(
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
) -> Option<u32> {
    match layout.kind {
        // An element a runtime index selects from a child's aggregate port
        // (`line.links[r]`) carries no width of its own; it is the layout's
        // (#307).
        LayoutKind::Array { .. } | LayoutKind::Struct { .. } => {
            let value = design.process_ir.values.get(id.0 as usize)?;
            // A literal, and a call returning one, is built in the layout: a
            // generic `swap(3, 4)` of two integers as two `unsigned<8>`.
            let built = matches!(
                value.kind,
                ProcessValueKind::Construct { .. } | ProcessValueKind::InlineCall { .. }
            );
            (built.then(|| layout_width(layout)).flatten())
                .or(value.bit_width)
                .or_else(|| layout_width(layout))
        }
        LayoutKind::Scalar { .. } | LayoutKind::Packed { .. } | LayoutKind::Opaque { .. } => {
            layout_width(layout)
        }
    }
}

/// Evaluate a source-layout attribute without consulting the AST. These are
/// elaboration metadata, so direct process code materializes a constant rather
/// than calling the simulation runtime.
pub(super) fn process_layout_attribute(
    design: &Design,
    base: ProcessValueId,
    attribute: &str,
) -> Option<u64> {
    if attribute == "length" {
        if let Some(text) = process_string(design, base) {
            return u64::try_from(text.chars().count()).ok();
        }
        if let Some(value) = design.process_ir.values.get(base.0 as usize) {
            if let Some(siox::types::Ty::Array { len, .. }) = value.ty.as_ref() {
                return (*len != 0)
                    .then_some(u64::from(*len))
                    .or_else(|| value.bit_width.map(u64::from));
            }
        }
    }
    let layout = process_value_layout(design, base)?;
    if attribute == "length" {
        return match &layout.kind {
            LayoutKind::Array {
                range: Some(range), ..
            } => range.len(),
            LayoutKind::Packed { width, field, .. } => Some(u64::from(*width / *field)),
            LayoutKind::Scalar { width, .. } => Some(u64::from(*width)),
            LayoutKind::Opaque { width, .. } => width.map(u64::from),
            LayoutKind::Struct { .. } | LayoutKind::Array { range: None, .. } => None,
        };
    }
    let range = layout.index_range()?;
    let signed = match attribute {
        "left" => range.left,
        "right" => range.right,
        "high" => range.left.max(range.right),
        "low" => range.left.min(range.right),
        "ascending" => return process_bool_discriminant(design, range.ascending()),
        _ => return None,
    };
    Some(u64::from_ne_bytes(signed.to_ne_bytes()))
}

/// A Boolean's discriminant, from the `bool` lang item lowering recorded.
pub(super) fn process_bool_discriminant(design: &Design, value: bool) -> Option<u64> {
    Some(design.bool_discriminants?[usize::from(value)])
}

pub(super) fn process_constant_i64(design: &Design, id: ProcessValueId) -> Option<i64> {
    match &design.process_ir.values.get(id.0 as usize)?.kind {
        ProcessValueKind::InlineCall {
            operand,
            given,
            written,
            ..
        } if given.is_empty() && written.is_empty() => process_constant_i64(design, *operand),
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
            let [word] = words.as_slice() else {
                return None;
            };
            Some(*word as i64)
        }
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Neg,
            operand,
        } => process_constant_i64(design, *operand)?.checked_neg(),
        _ => None,
    }
}

/// Convert an arbitrary-width scalar to the one-bit condition domain.
pub(super) fn as_condition<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    if value.get_type().get_bit_width() == 1 {
        Some(value)
    } else {
        builder
            .build_int_compare(
                IntPredicate::NE,
                value,
                value.get_type().const_zero(),
                "pv.condition",
            )
            .ok()
    }
}

pub(super) fn source_layout_same_shape(left: &SourceLayout, right: &SourceLayout) -> bool {
    match (&left.kind, &right.kind) {
        (
            LayoutKind::Scalar {
                width: left_width,
                domain: left_domain,
                nominal: left_nominal,
                value_range: left_range,
                ..
            },
            LayoutKind::Scalar {
                width: right_width,
                domain: right_domain,
                nominal: right_nominal,
                value_range: right_range,
                ..
            },
        ) => {
            left_width == right_width
                && left_domain == right_domain
                && left_nominal == right_nominal
                && left_range == right_range
        }
        (
            LayoutKind::Packed {
                width: left_width,
                field: left_field,
                family: left_family,
                range: left_range,
                element_enum: left_element,
                element: left_composite,
                ..
            },
            LayoutKind::Packed {
                width: right_width,
                field: right_field,
                family: right_family,
                range: right_range,
                element_enum: right_element,
                element: right_composite,
                ..
            },
        ) => {
            left_width == right_width
                && left_field == right_field
                && left_family == right_family
                && left_range == right_range
                && left_element == right_element
                && match (left_composite, right_composite) {
                    (Some(left), Some(right)) => source_layout_same_shape(left, right),
                    (left, right) => left.is_none() && right.is_none(),
                }
        }
        (
            LayoutKind::Array {
                range: left_range,
                element: left_element,
            },
            LayoutKind::Array {
                range: right_range,
                element: right_element,
            },
        ) => left_range == right_range && source_layout_same_shape(left_element, right_element),
        (
            LayoutKind::Struct {
                name: left_name,
                view: left_view,
                fields: left_fields,
                ..
            },
            LayoutKind::Struct {
                name: right_name,
                view: right_view,
                fields: right_fields,
                ..
            },
        ) => {
            left_name == right_name
                && left_view == right_view
                && left_fields.len() == right_fields.len()
                && left_fields.iter().zip(right_fields).all(|(left, right)| {
                    left.name == right.name
                        && left.direction == right.direction
                        && source_layout_same_shape(&left.layout, &right.layout)
                })
        }
        (
            LayoutKind::Opaque {
                name: left_name,
                width: left_width,
            },
            LayoutKind::Opaque {
                name: right_name,
                width: right_width,
            },
        ) => left_name == right_name && left_width == right_width,
        _ => false,
    }
}
