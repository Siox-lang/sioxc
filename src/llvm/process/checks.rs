//! The run-time checks of a block's values, latched once each under the
//! activity of the value that holds them.
//!
//! A checked index or fallible arithmetic latches only where its value is
//! selected: the arm of a `Select` or `Match`, or the right operand of a
//! logical `and`/`or`, runs under its condition. Keying each value by the
//! activity predicate it was reached under emitted a shared value once per
//! context: std's float `add_words`, whose early returns nest its word helpers
//! in selects, emitted its `x % (1 << n)` once per path that reached it.
//!
//! Here a value that holds a check (and no effect) is built once per block,
//! whatever its activity. Each build is an *instance*: the activity it was
//! built under, the instances it reached and the conditions on the way (the
//! arm of a select), and its checks. Reusing an instance under another
//! activity adds that activity to it. At the end of each statement the
//! activities are folded down the instances once, an `or` where several
//! reach one, and every check latches once under its instance's activity, in
//! the order the checks were built.
//!
//! Where a build cannot be replayed this way (an activity not built by
//! [`ProcessValueCache::narrow`] from its parent's), its reuse under another
//! activity builds it again, as before.

use super::*;

/// One run-time check of a value, waiting for its activity.
#[derive(Clone, Copy)]
pub(super) enum Check<'ctx> {
    /// A checked index: `valid` is false when `offending` leaves the site's
    /// declared range.
    Index {
        valid: IntValue<'ctx>,
        offending: IntValue<'ctx>,
        site: IntValue<'ctx>,
    },
    /// Arithmetic that failed where `failed` holds.
    Arithmetic {
        failed: IntValue<'ctx>,
        kind: ArithmeticFailure,
        span: siox::diag::Span,
    },
    /// A call whose arithmetic failed where `failed` holds, at `site`.
    Called {
        failed: IntValue<'ctx>,
        site: IntValue<'ctx>,
        kind: IntValue<'ctx>,
    },
}

/// The checks of one cache: the values that hold checks and no effect, and
/// what their builds recorded.
pub(super) struct Deferred<'ctx, 'checks> {
    /// The values whose activity keys their cache entries: an effect beneath
    /// them runs only where it is selected, so it is built per activity.
    pub(super) keyed: &'checks [bool],
    state: std::cell::RefCell<State<'ctx>>,
}

/// A request of a value being built: the frame [`ProcessValueCache::request`]
/// pushed, for [`ProcessValueCache::finish`].
#[derive(Clone, Copy)]
pub(super) struct Request {
    depth: usize,
    generation: u32,
}

#[derive(Clone, Default)]
pub(super) struct State<'ctx> {
    /// Bumped when the cache is cleared: requests from before are stale.
    generation: u32,
    /// The values being built, innermost last.
    frames: Vec<Frame<'ctx>>,
    instances: Vec<Instance<'ctx>>,
    /// The instance whose build gave a cached value.
    by_value: HashMap<(ProcessValueId, IntValue<'ctx>), usize>,
    /// `outer and condition`, built once.
    narrowed: HashMap<(Option<IntValue<'ctx>>, IntValue<'ctx>), IntValue<'ctx>>,
    /// What each narrowed activity was built from.
    origin: HashMap<IntValue<'ctx>, (Option<IntValue<'ctx>>, IntValue<'ctx>)>,
    /// Every check, in the order it was built.
    records: Vec<Record<'ctx>>,
    /// Checks outside any instance, latched once under their own activity.
    loose: Vec<usize>,
}

#[derive(Clone)]
struct Frame<'ctx> {
    node: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    instance: Option<usize>,
    /// The request found a cached value: nothing was built.
    reused: bool,
}

#[derive(Clone)]
struct Instance<'ctx> {
    /// The activity it was built under.
    active: Option<IntValue<'ctx>>,
    /// The instances it reached, each under its conditions on the way.
    edges: Vec<(usize, Vec<IntValue<'ctx>>)>,
    /// Its checks, by index into the records.
    records: Vec<usize>,
    /// Activities that reached it since the last statement.
    pending: Vec<Option<IntValue<'ctx>>>,
    /// Activities already folded into it.
    seen: Vec<Option<IntValue<'ctx>>>,
    /// Reached unconditionally: every later reach is covered.
    always: bool,
    /// Every activity its build used was narrowed from its own, so another
    /// activity carries down it.
    replayable: bool,
}

#[derive(Clone)]
struct Record<'ctx> {
    check: Check<'ctx>,
    /// The conditions from the instance's activity to the check's, or the
    /// check's own activity outside any instance.
    under: Result<Vec<IntValue<'ctx>>, Option<IntValue<'ctx>>>,
}

impl<'checks> Deferred<'_, 'checks> {
    pub(super) fn new(keyed: &'checks [bool]) -> Self {
        Self {
            keyed,
            state: Default::default(),
        }
    }
}

impl<'ctx> State<'ctx> {
    /// The conditions narrowing `outer` to `inner`, if it was narrowed so.
    fn relate(
        &self,
        outer: Option<IntValue<'ctx>>,
        inner: Option<IntValue<'ctx>>,
    ) -> Option<Vec<IntValue<'ctx>>> {
        // Every branch known not to run has one activity, the constant 0, so
        // it does not say which branch: under it nothing is related, and into
        // it no activity carries.
        let never = |active: Option<IntValue<'ctx>>| {
            active.filter(|active| active.get_zero_extended_constant() == Some(0))
        };
        if never(outer).is_some() {
            return None;
        }
        if let Some(inner) = never(inner) {
            return Some(vec![inner]);
        }
        let mut conditions = Vec::new();
        let mut current = inner;
        loop {
            if current == outer {
                conditions.reverse();
                return Some(conditions);
            }
            let (from, condition) = *self.origin.get(&current?)?;
            conditions.push(condition);
            current = from;
        }
    }

    /// The instance of the frame at `index`, made on first need.
    fn instance(&mut self, index: usize) -> usize {
        let mut first = index;
        while first > 0 && self.frames[first].instance.is_none() {
            first -= 1;
        }
        if self.frames[first].instance.is_some() {
            first += 1;
        }
        for frame in first..=index {
            let active = self.frames[frame].active;
            let instance = self.instances.len();
            self.instances.push(Instance {
                active,
                edges: Vec::new(),
                records: Vec::new(),
                pending: Vec::new(),
                seen: Vec::new(),
                always: false,
                replayable: true,
            });
            self.frames[frame].instance = Some(instance);
            self.reach(frame.checked_sub(1), instance, active);
        }
        self.frames[index].instance.expect("made above")
    }

    /// `instance` is reached under `active` from the frame at `parent`.
    fn reach(&mut self, parent: Option<usize>, instance: usize, active: Option<IntValue<'ctx>>) {
        let Some(parent) = parent else {
            self.instances[instance].pending.push(active);
            return;
        };
        let owner = self.instance(parent);
        match self.relate(self.frames[parent].active, active) {
            Some(conditions) => {
                let edges = &mut self.instances[owner].edges;
                if !edges.contains(&(instance, conditions.clone())) {
                    edges.push((instance, conditions));
                }
            }
            None => {
                self.instances[owner].replayable = false;
                self.instances[instance].pending.push(active);
            }
        }
    }
}

impl<'ctx> ProcessValueCache<'ctx, '_> {
    /// Whether `id` holds a check and no effect, so its build is shared by
    /// every activity it is reached under.
    pub(super) fn deferring(&self, id: ProcessValueId) -> bool {
        self.deferred.as_ref().is_some_and(|deferred| {
            self.activity_sensitive
                .get(id.0 as usize)
                .copied()
                .unwrap_or(false)
                && !deferred.keyed.get(id.0 as usize).copied().unwrap_or(true)
        })
    }

    /// The activity a cache entry of `id` is stored under.
    pub(super) fn stored(
        &self,
        id: ProcessValueId,
        active: Option<IntValue<'ctx>>,
    ) -> Option<IntValue<'ctx>> {
        if self.deferring(id) {
            return None;
        }
        // Built already under an activity this one was narrowed from.
        let outer = self.deferred.as_ref().and_then(|deferred| {
            let state = deferred.state.borrow();
            (self.given.iter())
                .find(|(given, outer)| *given == id && state.relate(*outer, active).is_some())
        });
        outer.map_or(active, |(_, outer)| *outer)
    }

    /// `outer and condition`: the activity of an operand selected where
    /// `condition` holds, built once per pair.
    pub(super) fn narrow(
        &self,
        builder: &Builder<'ctx>,
        outer: Option<IntValue<'ctx>>,
        condition: IntValue<'ctx>,
        name: &str,
    ) -> Option<IntValue<'ctx>> {
        let Some(deferred) = &self.deferred else {
            return match outer {
                Some(outer) => builder.build_and(outer, condition, name).ok(),
                None => Some(condition),
            };
        };
        narrow(
            &mut deferred.state.borrow_mut(),
            builder,
            outer,
            condition,
            name,
        )
    }

    /// Begin a request of `id` under `active`.
    pub(super) fn request(
        &self,
        id: ProcessValueId,
        active: Option<IntValue<'ctx>>,
    ) -> Option<Request> {
        if !self.deferring(id) {
            return None;
        }
        let mut state = self.deferred.as_ref()?.state.borrow_mut();
        state.frames.push(Frame {
            node: id,
            active,
            instance: None,
            reused: false,
        });
        Some(Request {
            depth: state.frames.len() - 1,
            generation: state.generation,
        })
    }

    /// End the request: a value it built is an instance, for its reuse.
    pub(super) fn finish(
        &self,
        request: Option<Request>,
        id: ProcessValueId,
        built: Option<IntValue<'ctx>>,
    ) {
        let (Some(request), Some(deferred)) = (request, &self.deferred) else {
            return;
        };
        let mut state = deferred.state.borrow_mut();
        if state.generation != request.generation || state.frames.len() <= request.depth {
            return;
        }
        if let Some(value) = built.filter(|_| !state.frames[request.depth].reused) {
            let instance = state.instance(request.depth);
            let replayable = state.instances[instance].replayable
                && (state.instances[instance].edges.iter())
                    .all(|(child, _)| state.instances[*child].replayable);
            state.instances[instance].replayable = replayable;
            state.by_value.insert((id, value), instance);
        }
        state.frames.truncate(request.depth);
    }

    /// A cached `value` of `id` is reused under `active`: whether it may be.
    /// A value no build here recorded, or one whose build cannot carry
    /// another activity down, is built again.
    pub(super) fn reuse(
        &self,
        id: ProcessValueId,
        active: Option<IntValue<'ctx>>,
        value: IntValue<'ctx>,
    ) -> bool {
        if !self.deferring(id) {
            return true;
        }
        let Some(deferred) = &self.deferred else {
            return true;
        };
        let mut state = deferred.state.borrow_mut();
        let Some(&instance) = state.by_value.get(&(id, value)) else {
            return false;
        };
        if !state.instances[instance].replayable && state.instances[instance].active != active {
            return false;
        }
        // The request's own frame is not its parent.
        let mut parent = state.frames.len().checked_sub(1);
        if let Some(top) = parent.filter(|&top| {
            let frame = &state.frames[top];
            frame.node == id && frame.instance.is_none() && !frame.reused
        }) {
            state.frames[top].reused = true;
            parent = top.checked_sub(1);
        }
        state.reach(parent, instance, active);
        true
    }

    /// A check of `id` built under `active`: latched now where `id` is
    /// built per activity, else when the statement ends.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check(
        &self,
        context: &'ctx Context,
        module: &Module<'ctx>,
        builder: &Builder<'ctx>,
        design: &Design,
        id: ProcessValueId,
        check: Check<'ctx>,
        active: Option<IntValue<'ctx>>,
    ) -> Option<()> {
        // `x % 2`: the divisor is not 0.
        if let Check::Arithmetic { failed, .. } = check {
            if failed.get_zero_extended_constant() == Some(0) {
                return Some(());
            }
        }
        let Some(deferred) = self.deferred.as_ref().filter(|_| self.deferring(id)) else {
            return latch(context, module, builder, design, check, active);
        };
        let mut state = deferred.state.borrow_mut();
        let index = state.records.len();
        let under = match state.frames.len().checked_sub(1) {
            Some(top) => {
                let instance = state.instance(top);
                match state.relate(state.frames[top].active, active) {
                    Some(conditions) => {
                        state.instances[instance].records.push(index);
                        Ok(conditions)
                    }
                    None => {
                        state.instances[instance].replayable = false;
                        state.loose.push(index);
                        Err(active)
                    }
                }
            }
            None => {
                state.loose.push(index);
                Err(active)
            }
        };
        state.records.push(Record { check, under });
        Some(())
    }

    /// Whether every check beneath the cached `value` of `id` was latched
    /// unconditionally, so that a block this one dominates may reuse it.
    pub(super) fn covered(&self, id: ProcessValueId, value: IntValue<'ctx>) -> bool {
        if !self.deferring(id) {
            return true;
        }
        let Some(deferred) = &self.deferred else {
            return true;
        };
        let state = deferred.state.borrow();
        state
            .by_value
            .get(&(id, value))
            .is_some_and(|instance| state.instances[*instance].always)
    }

    /// The builds so far, for [`Self::restore_checks`] once a branch from
    /// here has latched its own: they hold in that branch only.
    pub(super) fn checks(&self) -> Option<State<'ctx>> {
        Some(self.deferred.as_ref()?.state.borrow().clone())
    }

    /// Go back to the builds of `checks`.
    pub(super) fn restore_checks(&mut self, checks: Option<State<'ctx>>) {
        if let (Some(deferred), Some(checks)) = (&self.deferred, checks) {
            deferred.state.replace(checks);
        }
    }

    /// Drop what builds recorded without latching it: they were removed.
    pub(super) fn discard_checks(&mut self) {
        if let Some(deferred) = &self.deferred {
            let mut state = deferred.state.borrow_mut();
            state.loose.clear();
            for instance in &mut state.instances {
                instance.pending.clear();
            }
        }
        self.forget_checks();
    }

    /// Forget every build: what follows builds its values again.
    pub(super) fn forget_checks(&mut self) {
        if let Some(deferred) = &self.deferred {
            let mut state = deferred.state.borrow_mut();
            debug_assert!(
                state.loose.is_empty()
                    && state
                        .instances
                        .iter()
                        .all(|instance| instance.pending.is_empty()),
                "checks are latched before the values holding them are forgotten"
            );
            let generation = state.generation.wrapping_add(1);
            *state = State {
                generation,
                ..Default::default()
            };
        }
    }
}

fn narrow<'ctx>(
    state: &mut State<'ctx>,
    builder: &Builder<'ctx>,
    outer: Option<IntValue<'ctx>>,
    condition: IntValue<'ctx>,
    name: &str,
) -> Option<IntValue<'ctx>> {
    if let Some(narrowed) = state.narrowed.get(&(outer, condition)) {
        return Some(*narrowed);
    }
    let narrowed = match outer {
        Some(outer) => builder.build_and(outer, condition, name).ok()?,
        None => condition,
    };
    state.narrowed.insert((outer, condition), narrowed);
    // `outer and true` is `outer`, which is not made from itself.
    if outer != Some(narrowed) {
        (state.origin.entry(narrowed)).or_insert((outer, condition));
    }
    Some(narrowed)
}

fn latch<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    check: Check<'ctx>,
    active: Option<IntValue<'ctx>>,
) -> Option<()> {
    match check {
        Check::Index {
            valid,
            offending,
            site,
        } => latch_index_failure(context, module, builder, valid, offending, active, site),
        Check::Arithmetic { failed, kind, span } => {
            latch_arithmetic_failure(context, module, builder, design, failed, kind, active, span)
        }
        Check::Called { failed, site, kind } => {
            record_arithmetic_failure(context, module, builder, failed, [site, kind], active)
        }
    }
}

/// Leave the process if a check has failed since the last test, with what
/// `cache` holds back latched first. An effect outside the process calls it
/// between building its arguments and running, so none is given a stand-in;
/// where nothing latched since, it emits nothing. A shared function has no
/// failing exit and no such effect: what calls it tests.
pub(super) fn stop_on_failure<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    flush_checks(context, module, builder, design, cache)?;
    if latches_emitted() == cache.tested {
        return Some(());
    }
    if let Some(failed) = failing_exit(builder) {
        exit_on_latched_failure(context, module, builder, failed)?;
    }
    cache.tested = latches_emitted();
    Some(())
}

/// Latch the checks of the values built or reused since the last call, each
/// once under the activities that reached it, in the order they were built.
pub(super) fn flush_checks<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    cache: &ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let Some(deferred) = &cache.deferred else {
        return Some(());
    };
    let mut state = deferred.state.borrow_mut();
    let state = &mut *state;
    // The instances reached since the last call and those beneath them,
    // each after every instance that reaches it.
    let mut order = Vec::new();
    let mut visited = vec![false; state.instances.len()];
    let mut pending = (0..state.instances.len())
        .filter(|&instance| !state.instances[instance].pending.is_empty())
        .map(|instance| (instance, false))
        .collect::<Vec<_>>();
    while let Some((instance, done)) = pending.pop() {
        if done {
            order.push(instance);
            continue;
        }
        if std::mem::replace(&mut visited[instance], true) {
            continue;
        }
        pending.push((instance, true));
        pending.extend(
            (state.instances[instance].edges.iter())
                .filter(|(child, _)| !visited[*child])
                .map(|(child, _)| (*child, false)),
        );
    }
    let mut delta = HashMap::new();
    for &instance in order.iter().rev() {
        let reached = std::mem::take(&mut state.instances[instance].pending);
        let node = &mut state.instances[instance];
        if node.always {
            continue;
        }
        let mut new = Vec::new();
        for active in reached {
            if !node.seen.contains(&active) && !new.contains(&active) {
                new.push(active);
            }
        }
        if new.is_empty() {
            continue;
        }
        node.seen.extend(new.iter().copied());
        let active = if new.contains(&None) {
            node.always = true;
            None
        } else {
            let mut new = new.into_iter().flatten();
            let first = new.next()?;
            Some(new.try_fold(first, |any, active| {
                builder.build_or(any, active, "pv.check.active").ok()
            })?)
        };
        delta.insert(instance, active);
        for (child, conditions) in state.instances[instance].edges.clone() {
            let mut reached = active;
            for condition in conditions {
                reached = Some(narrow(state, builder, reached, condition, "pv.check.path")?);
            }
            state.instances[child].pending.push(reached);
        }
    }
    let mut latches = std::mem::take(&mut state.loose)
        .into_iter()
        .map(|record| (record, None))
        .collect::<Vec<_>>();
    for (instance, active) in &delta {
        latches.extend(
            (state.instances[*instance].records.iter()).map(|record| (*record, Some(*active))),
        );
    }
    latches.sort_unstable_by_key(|(record, _)| *record);
    for (record, active) in latches {
        let check = state.records[record].check;
        let active = match (&state.records[record].under, active) {
            (Ok(conditions), Some(mut active)) => {
                for condition in conditions.clone() {
                    active = Some(narrow(state, builder, active, condition, "pv.check.path")?);
                }
                active
            }
            (Err(active), _) => *active,
            (Ok(_), None) => continue,
        };
        latch(context, module, builder, design, check, active)?;
    }
    Some(())
}
