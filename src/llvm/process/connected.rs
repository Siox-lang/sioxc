//! What a wide storage shares with many signals alike, moved in loops.
//!
//! The elements of a test's array are often ports of as many instances. Each
//! had code of its own, on an integer as wide as the whole array: the code
//! grew with the instances and the time to compile it with their square. Here
//! the bindings that follow one another in one pattern are the rows of a
//! table that a loop goes through, and each part is read and written alone,
//! where it lies in the storage.

use super::*;

/// Storages up to this wide have code for each binding: LLVM moves them in a
/// register. Of 250 bindings in 1,000 bits it took 5 s to combine the code.
const FEW_BITS: u32 = super::super::ABI_WORD_BITS;

/// Storages up to this wide observe each row with code of its own.
const IN_LINE_BITS: u32 = 1024;

/// Bindings repeated up to this many times have code of their own.
const FEW_ROWS: usize = 32;

/// How many bindings a pattern has at most: the leaves of a port, as a rule.
const LONGEST_PATTERN: usize = 64;

/// Some bindings of a storage, in their order.
pub(super) enum Moved {
    /// The binding at this position, which needs code of its own.
    One(usize),
    /// Bindings that only copy bits, a row for each repetition of them.
    Rows(Vec<Column>),
}

/// The part at one place of a pattern, in each of its rows.
pub(super) struct Column {
    width: u32,
    /// Its signals; without them it is all zeros, the codes of known values.
    signals: Option<Vec<SignalId>>,
    /// The lowest bit of each in the storage.
    offsets: Vec<u32>,
}

/// A part that a binding copies: its signal, its lowest bit in the storage
/// and its width.
type Part = (Option<SignalId>, u32, u32);

/// What has to be the same in each row for one code to move them all.
#[derive(PartialEq)]
struct Shape {
    signal: bool,
    width: u32,
    /// Whether it is whole bytes in the storage.
    bytes: bool,
    /// What a value for the signal is checked against, and whether it is a
    /// number with a sign.
    range: Option<(i64, i64)>,
    integer: bool,
}

fn shape(design: &Design, &(signal, offset, width): &Part) -> Shape {
    let of = signal.map(|signal| &design.signals[signal.0 as usize]);
    Shape {
        signal: signal.is_some(),
        width,
        bytes: (offset | width).is_multiple_of(8),
        range: of.and_then(|signal| signal.range),
        integer: of.is_some_and(|signal| signal.integer),
    }
}

/// How the bindings of `storage` that `observes` holds for by their direction
/// are observed.
pub(super) fn observed<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    observes: impl Fn(&LayoutDirection) -> bool,
) -> Vec<Moved> {
    let bindings = observed_bindings(design, storage, observes);
    moved(builder, design, storage, &bindings, true, &[])
}

/// The bindings of `storage` that `observes` holds for by their direction, in
/// their order, but for those that a later one covers every bit of: observed
/// in order, such a one is overwritten unseen. The variants of an overlay are
/// conditional on its tag, so they never overwrite nor are overwritten (#845).
fn observed_bindings(
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    observes: impl Fn(&LayoutDirection) -> bool,
) -> Vec<usize> {
    // From the last on, where the parts seen so far that are in no other of
    // them start, and where they end: both in one order.
    let mut later: BTreeMap<u32, u32> = BTreeMap::new();
    let mut seen = Vec::new();
    for (index, binding) in storage.bindings.iter().enumerate().rev() {
        if !observes(&binding.direction) {
            continue;
        }
        if overlay_guards(design, storage, &binding.projection).is_empty() {
            let slice = storage_binding_slice(design, storage.id, &binding.projection);
            if let Some((start, width)) = slice {
                let end = start + width;
                let before = later.range(..=start).next_back();
                if before.is_some_and(|(_, reach)| *reach >= end) {
                    continue;
                }
                while let Some((&inner, _)) =
                    (later.range(start..).next()).filter(|(_, reach)| **reach <= end)
                {
                    later.remove(&inner);
                }
                later.insert(start, end);
            }
        }
        seen.push(index);
    }
    seen.reverse();
    seen
}

/// How what `storage` drives is moved to its signals. Each of `exact` is given
/// its number apart.
pub(super) fn driven<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    exact: &[ExactNumber<'ctx>],
) -> Vec<Moved> {
    let drives = (storage.bindings.iter().enumerate())
        .filter(|(_, binding)| binding.direction != LayoutDirection::Out)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    moved(builder, design, storage, &drives, false, exact)
}

/// How the `bindings` of `storage` are moved, by their positions: from their
/// signals to it when `observed`, or else from it to them.
fn moved<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    bindings: &[usize],
    observed: bool,
    exact: &[ExactNumber<'ctx>],
) -> Vec<Moved> {
    let each = || bindings.iter().map(|&index| Moved::One(index)).collect();
    if bindings.len() <= FEW_ROWS
        || storage_width(design, storage.id).is_none_or(|width| width <= FEW_BITS)
        || storage_meta_width(design, storage.id).is_some()
    {
        return each();
    }
    let parts: Vec<Option<Vec<Part>>> = (bindings.iter())
        .map(|&index| {
            let signal = storage.bindings[index].signal;
            let apart = exact.iter().any(|(port, _)| *port == signal);
            copied(builder, design, storage, index, observed).filter(|_| !apart)
        })
        .collect();
    if observed && !apart(design, storage, bindings, &parts) {
        return each();
    }
    let shapes: Vec<Option<Vec<Shape>>> = (parts.iter())
        .map(|parts| {
            Some(
                parts
                    .as_ref()?
                    .iter()
                    .map(|part| shape(design, part))
                    .collect(),
            )
        })
        .collect();
    let mut moved = Vec::new();
    let mut at = 0;
    while at < bindings.len() {
        let Some((pattern, rows)) = repeated_pattern(&shapes[at..]) else {
            moved.push(Moved::One(bindings[at]));
            at += 1;
            continue;
        };
        let mut columns = Vec::new();
        for first in at..at + pattern {
            let row = |row: usize| parts[first + row * pattern].as_deref().unwrap_or_default();
            for (place, &(signal, _, width)) in row(0).iter().enumerate() {
                columns.push(Column {
                    width,
                    signals: signal
                        .and_then(|_| (0..rows).map(|at| row(at)[place].0).collect::<Option<_>>()),
                    offsets: (0..rows).map(|at| row(at)[place].1).collect(),
                });
            }
        }
        moved.push(Moved::Rows(columns));
        at += pattern * rows;
    }
    moved
}

/// The parts that the binding at `index` of `storage` copies, when copying is
/// all there is to it.
fn copied<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    index: usize,
    observed: bool,
) -> Option<Vec<Part>> {
    let binding = &storage.bindings[index];
    let signal = design.signals.get(binding.signal.0 as usize)?;
    let (offset, width) = storage_binding_slice(design, storage.id, &binding.projection)?;
    if signal.width != width || !overlay_guards(design, storage, &binding.projection).is_empty() {
        return None;
    }
    let mut parts: Vec<Part> = vec![(Some(binding.signal), offset, width)];
    let leaf = stored_binding_leaf(design, storage.id, &binding.projection);
    if let Some((leaf, codes)) = leaf.and_then(|leaf| Some((leaf.offset + leaf.value, leaf.codes?)))
    {
        match design.meta_of.get(&binding.signal.0) {
            Some(&companion) if design.signal_width(SignalId(companion)) == Some(codes) => {
                parts.push((Some(SignalId(companion)), leaf, codes));
            }
            Some(_) => return None,
            None if observed => parts.push((None, leaf, codes)),
            None => {}
        }
    }
    let plain = parts.iter().all(|part| {
        let Shape { width, bytes, .. } = shape(design, part);
        // One of a shared body may be another in each process.
        let known = (part.0).is_none_or(|signal| signal_operand(builder, signal).is_const());
        known && (bytes || width <= words::PIECES_BITS)
    });
    plain.then_some(parts)
}

/// Whether no two of `bindings` have a bit of `storage` in common, so that
/// they may be observed in any order.
fn apart(
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    bindings: &[usize],
    parts: &[Option<Vec<Part>>],
) -> bool {
    let mut spans = Vec::new();
    for (&index, parts) in bindings.iter().zip(parts) {
        match parts {
            Some(parts) => spans.extend(parts.iter().map(|&(_, at, width)| (at, at + width))),
            None => match binding_spans(design, storage, &storage.bindings[index]) {
                Some(of) => spans.extend(of),
                None => return false,
            },
        }
    }
    spans.sort_unstable();
    spans.windows(2).all(|pair| pair[0].1 <= pair[1].0)
}

/// Where the value of `binding` starts and ends in `storage`, and where its
/// codes do.
fn binding_spans(
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    binding: &crate::ir::ProcessStorageBinding,
) -> Option<[(u32, u32); 2]> {
    let (at, width) = storage_binding_slice(design, storage.id, &binding.projection)?;
    let codes = stored_binding_leaf(design, storage.id, &binding.projection)
        .map_or((at, 0), |leaf| {
            (leaf.offset + leaf.value, leaf.codes.unwrap_or(0))
        });
    Some([(at, at + width), (codes.0, codes.0 + codes.1)])
}

/// Whether the bits from `start` to `end` have one of the `width` from `first` on.
fn overlaps((start, end): (u32, u32), (first, width): (u64, u32)) -> bool {
    u64::from(start) < first + u64::from(width) && first < u64::from(end)
}

/// Whether the signal of `binding` has to be staged after `written` in
/// `storage`. Whether a variant of a payload enum is the active one may be
/// decided elsewhere, and so may where the write is, as the test runs.
pub(super) fn touches(
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    binding: &crate::ir::ProcessStorageBinding,
    written: Option<Written<'_>>,
) -> bool {
    let Some((first, width)) = written.and_then(|written| {
        let first = written.offset.get_zero_extended_constant()?;
        Some((first, written.width))
    }) else {
        return true;
    };
    !overlay_guards(design, storage, &binding.projection).is_empty()
        || binding_spans(design, storage, binding)
            .is_none_or(|spans| spans.iter().any(|span| overlaps(*span, (first, width))))
}

/// The shortest pattern that repeats from the start of `shapes` on, most of
/// them, and how often it does.
fn repeated_pattern<T: PartialEq>(shapes: &[Option<T>]) -> Option<(usize, usize)> {
    let mut best = None;
    let mut covered = 0;
    for pattern in 1..=LONGEST_PATTERN.min(shapes.len() / (FEW_ROWS + 1)) {
        if shapes[pattern - 1].is_none() {
            break;
        }
        let same = (shapes[pattern..].iter().zip(shapes))
            .take_while(|(shape, before)| shape == before)
            .count();
        let rows = same / pattern + 1;
        if rows > FEW_ROWS && rows * pattern > covered {
            covered = rows * pattern;
            best = Some((pattern, rows));
        }
    }
    best
}

/// Emit code for each of `rows` positions, in a loop.
pub(super) fn for_each_position<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    rows: usize,
    each: impl FnOnce(IntValue<'ctx>) -> Option<()>,
) -> Option<()> {
    let i32 = context.i32_type();
    let ends = (i32.const_zero(), i32.const_int(rows as u64, false));
    for_each_between(context, builder, ends, each)
}

/// Emit code for each position from `first` on and before `end`, at least one,
/// in a loop.
fn for_each_between<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    (first, end): (IntValue<'ctx>, IntValue<'ctx>),
    each: impl FnOnce(IntValue<'ctx>) -> Option<()>,
) -> Option<()> {
    let i32 = context.i32_type();
    let before = builder.get_insert_block()?;
    let function = before.get_parent()?;
    let body = context.append_basic_block(function, "elements");
    let after = context.append_basic_block(function, "elements.done");
    builder.build_unconditional_branch(body).ok()?;
    builder.position_at_end(body);
    let at = builder.build_phi(i32, "element").ok()?;
    let position = at.as_basic_value().into_int_value();
    each(position)?;
    let next = builder
        .build_int_add(position, i32.const_int(1, false), "element.next")
        .ok()?;
    at.add_incoming(&[(&first, before), (&next, builder.get_insert_block()?)]);
    let more = builder
        .build_int_compare(IntPredicate::ULT, next, end, "element.more")
        .ok()?;
    builder.build_conditional_branch(more, body, after).ok()?;
    builder.position_at_end(after);
    Some(())
}

/// Where the part of `column` in row `at` starts in a state, and the lowest
/// bit that any starts at.
fn part_offset<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    column: &Column,
    at: IntValue<'ctx>,
) -> Option<(IntValue<'ctx>, u32)> {
    let starts = column.offsets.iter().fold(0, |all, offset| all | offset);
    let offset = entry_of(module, builder, &column.offsets, at)?;
    Some((fit(builder, offset, super::super::ABI_WORD_BITS)?, starts))
}

/// The `value` of the state `name`, of `total` bits, with what the signals of
/// `columns` are now where it has them.
#[allow(clippy::too_many_arguments)]
pub(super) fn observe_rows<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    planes: &StatePlanes,
    (name, total, value): (&str, u32, IntValue<'ctx>),
    columns: &[Column],
) -> Option<IntValue<'ctx>> {
    let observed = |column: &Column, at: IntValue<'ctx>| match &column.signals {
        Some(signals) => {
            let state = ProcessSignalState::Current;
            element_signal_value(context, module, builder, design, planes, signals, state, at)
        }
        None => Some(state_type(context, column.width).const_zero()),
    };
    let rows = columns.first()?.offsets.len();
    // Every commit does this. A few words are put together in registers:
    // stored part by part, they would be read before the stores are through.
    if total <= IN_LINE_BITS {
        let mut words = words::Joined::new(builder, value)?;
        for row in 0..rows {
            let at = context.i32_type().const_int(row as u64, false);
            for column in columns {
                words.put(builder, observed(column, at)?, column.offsets[row])?;
            }
        }
        return words.value(builder);
    }
    store_state(module, builder, name, total, value)?;
    let pointer = state_slot(module, builder, name)?.0;
    for_each_position(context, builder, rows, |at| {
        for column in columns {
            let (offset, starts) = part_offset(module, builder, column, at)?;
            let value = observed(column, at)?;
            store_bits(context, builder, pointer, total, value, offset, starts)?;
        }
        Some(())
    })?;
    state_value(context, module, builder, name, total)
}

/// The bits of a storage that a write gives a value: `width` of them, from
/// `offset` on. That is `base`, or some `step`s after it.
#[derive(Clone, Copy)]
pub(super) struct Written<'ctx> {
    pub(super) offset: IntValue<'ctx>,
    pub(super) width: u32,
    pub(super) base: u32,
    pub(super) step: u32,
}

/// The rows that have a bit of what a write gives a value, for each place it can
/// be at, in their order: of numbers out of range the first is reported.
struct Touched {
    /// Where the first place is, and how far apart they are. Places closer than
    /// a row is wide are taken together.
    base: u32,
    step: u32,
    /// Where the rows of each place start in `rows`, and where the last end.
    starts: Vec<u32>,
    rows: Vec<u32>,
}

/// The rows of `columns` that `written` touches, in a storage of `total` bits.
/// `None` where they are too many for a table: of a slice much wider than the
/// elements it can start at.
fn touched(columns: &[Column], total: u32, written: Written<'_>) -> Option<Touched> {
    let bits: u32 = columns.iter().map(|column| column.width).sum();
    let count = columns.first()?.offsets.len();
    let mut entries = 0;
    let mut step = written.step;
    if step == 0 {
        return None;
    }
    while step.checked_mul(2)? <= bits {
        step *= 2;
    }
    let reach = i64::from(step - written.step + written.width);
    let base = written.base % step;
    let (from, by) = (i64::from(base), i64::from(step));
    let mut places = vec![Vec::new(); (total - base).div_ceil(step) as usize];
    for row in 0..count {
        for column in columns {
            let at = i64::from(column.offsets[row]) - from;
            let first = ((at - reach).div_euclid(by) + 1).max(0) as usize;
            let end = (at + i64::from(column.width) + by - 1).div_euclid(by) as usize;
            for place in places.iter_mut().take(end).skip(first) {
                if place.last() == Some(&(row as u32)) {
                    continue;
                }
                place.push(row as u32);
                entries += 1;
                if entries > 8 * count {
                    return None;
                }
            }
        }
    }
    let ends = places.iter().scan(0, |end, rows| {
        *end += rows.len() as u32;
        Some(*end)
    });
    Some(Touched {
        base,
        step,
        starts: std::iter::once(0).chain(ends).collect(),
        rows: places.concat(),
    })
}

/// Emit code for each row in `touched` by a write at `offset`, in a loop.
fn for_each_touched<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    touched: &Touched,
    offset: IntValue<'ctx>,
    each: impl FnOnce(IntValue<'ctx>) -> Option<()>,
) -> Option<()> {
    let offset = fit(builder, offset, super::super::ABI_WORD_BITS)?;
    let number = |number: u32| offset.get_type().const_int(u64::from(number), false);
    let after = builder
        .build_int_sub(offset, number(touched.base), "written.after")
        .ok()?;
    let place = builder
        .build_int_unsigned_div(after, number(touched.step), "written.place")
        .ok()?;
    let place = fit(builder, place, 32)?;
    let next = place.get_type().const_int(1, false);
    let next = (builder.build_int_add(place, next, "written.next")).ok()?;
    let first = entry_of(module, builder, &touched.starts, place)?;
    let end = entry_of(module, builder, &touched.starts, next)?;
    let function = builder.get_insert_block()?.get_parent()?;
    let rows = context.append_basic_block(function, "written.rows");
    let done = context.append_basic_block(function, "written.done");
    let any = builder
        .build_int_compare(IntPredicate::ULT, first, end, "written.any")
        .ok()?;
    builder.build_conditional_branch(any, rows, done).ok()?;
    builder.position_at_end(rows);
    for_each_between(context, builder, (first, end), |at| {
        each(entry_of(module, builder, &touched.rows, at)?)
    })?;
    builder.build_unconditional_branch(done).ok()?;
    builder.position_at_end(done);
    Some(())
}

/// The rows of `columns` that have one of the `width` bits from `first` on.
fn columns_at(columns: &[Column], first: u64, width: u32) -> Vec<Column> {
    let rows: Vec<usize> = (0..columns.first().map_or(0, |column| column.offsets.len()))
        .filter(|&row| {
            (columns.iter()).any(|column| {
                let at = column.offsets[row];
                overlaps((at, at + column.width), (first, width))
            })
        })
        .collect();
    (columns.iter())
        .map(|column| Column {
            width: column.width,
            signals: (column.signals.as_ref())
                .map(|signals| rows.iter().map(|&row| signals[row]).collect()),
            offsets: rows.iter().map(|&row| column.offsets[row]).collect(),
        })
        .collect()
}

/// Stage on the signals of `columns` what the state `name`, of `total` bits,
/// has for them, or for those that share a bit with what is `written`. What is
/// outside the range of one is reported at `span`.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_rows<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (name, total): (&str, u32),
    (columns, written): (&[Column], Option<Written<'ctx>>),
    (span, range_sites): (siox::diag::Span, &HashMap<siox::diag::Span, u32>),
) -> Option<()> {
    let pointer = state_slot(module, builder, name)?.0;
    let site = range_site(context, builder, design, span, range_sites);
    let at_place;
    let columns = match written {
        Some(Written { offset, width, .. }) if offset.is_const() => {
            at_place = columns_at(columns, offset.get_zero_extended_constant()?, width);
            &at_place
        }
        _ => columns,
    };
    let count = columns.first()?.offsets.len();
    if count == 0 {
        return Some(());
    }
    let stage = |at| {
        for column in columns {
            let (offset, starts) = part_offset(module, builder, column, at)?;
            let part = load_bits(
                context,
                builder,
                pointer,
                total,
                column.width,
                offset,
                starts,
            )?;
            let signals = column.signals.as_ref()?;
            let signal = element_operand(module, builder, signals, at)?;
            let like = design.signals.get(signals[0].0 as usize)?;
            let staged = match like.range {
                Some(_) => {
                    let checked = range_candidate(builder, like, part)?;
                    latch_range_failure_at(module, builder, signal, checked, site)?;
                    fit(builder, checked, column.width)?
                }
                None => part,
            };
            stage_signal_at(module, builder, signal, staged)?;
        }
        Some(())
    };
    let touched = (written.filter(|written| !written.offset.is_const()))
        .and_then(|written| Some((written.offset, touched(columns, total, written)?)));
    match touched {
        Some((offset, touched)) => {
            for_each_touched(context, module, builder, &touched, offset, stage)
        }
        None => for_each_position(context, builder, count, stage),
    }
}

/// `written` in `storage`, if a signal it drives and that shares no bit with it
/// already has or will have the value the storage has. Not one the design
/// drives too.
pub(super) fn written_alone<'ctx>(
    storage: &crate::ir::ProcessStorage,
    written: Written<'ctx>,
) -> Option<Written<'ctx>> {
    let shared =
        |binding: &crate::ir::ProcessStorageBinding| binding.direction == LayoutDirection::InOut;
    (!storage.bindings.iter().any(shared)).then_some(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_touches_the_rows_it_shares_a_bit_with() {
        let context = Context::create();
        // Rows of a flag and a number, 20 bits apart, in an order of their own.
        let row = |at: u32| (at * 7 % 40) * 20;
        let columns = [(0, 1), (3, 9)].map(|(within, width)| Column {
            width,
            signals: None,
            offsets: (0..36).map(|at| row(at) + within).collect(),
        });
        // An element, its number, one of its bits, two elements, any one bit.
        for (width, base, step) in [(20, 0, 20), (9, 3, 20), (1, 5, 20), (40, 0, 20), (1, 0, 1)] {
            let offset = context.i64_type().const_zero();
            let written = Written {
                offset,
                width,
                base,
                step,
            };
            let touched = touched(&columns, 800, written).expect("few rows");
            assert!(
                touched.starts.len() <= 102,
                "{} places",
                touched.starts.len()
            );
            for first in (base..=800 - width).step_by(step as usize) {
                let place = ((first - touched.base) / touched.step) as usize;
                let [from, to] = [place, place + 1].map(|at| touched.starts[at] as usize);
                let found = &touched.rows[from..to];
                assert!(found.is_sorted(), "{found:?}");
                let shares = |row: &u32| {
                    (columns.iter()).any(|column| {
                        let at = column.offsets[*row as usize];
                        overlaps((at, at + column.width), (first.into(), width))
                    })
                };
                let rows: Vec<u32> = (0..36).filter(shares).collect();
                match step {
                    20 => assert_eq!(found, rows),
                    _ => assert!(rows.iter().all(|row| found.contains(row)) && found.len() <= 2),
                }
            }
        }
        // Every slice of half of them would list half of the rows.
        let half = Written {
            offset: context.i64_type().const_zero(),
            width: 400,
            base: 0,
            step: 20,
        };
        assert!(touched(&columns, 800, half).is_none());
    }

    #[test]
    fn the_shortest_pattern_that_covers_most_is_found() {
        let of = |text: &str| -> Vec<Option<char>> {
            text.chars().map(|c| (c != '-').then_some(c)).collect()
        };
        let found = |text: String| repeated_pattern(&of(&text));
        assert_eq!(found("a".repeat(33)), Some((1, 33)));
        assert_eq!(found("a".repeat(32)), None);
        assert_eq!(found("ab".repeat(40)), Some((2, 40)));
        assert_eq!(found("aab".repeat(40) + "aa"), Some((3, 40)));
        assert_eq!(
            found("ab".repeat(33) + "-" + &"ab".repeat(9)),
            Some((2, 33))
        );
        assert_eq!(found("a-".repeat(40)), None);
        assert_eq!(found("-".repeat(40)), None);
    }
}
