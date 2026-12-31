//! What a wide storage shares with many signals alike, moved in loops.
//!
//! The elements of a test's array are often ports of as many instances. Each
//! had code of its own, on an integer as wide as the whole array: the code
//! grew with the instances and the time to compile it with their square. Here
//! the bindings that follow one another in one pattern are the rows of a
//! table that a loop goes through, and each part is read and written alone,
//! where it lies in the storage.

use super::*;

/// Storages up to this wide have code for each binding: LLVM moves them in
/// registers.
const FEW_BITS: u32 = 1024;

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
        known && (bytes || width <= super::super::ABI_WORD_BITS)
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
            None => {
                let projection = &storage.bindings[index].projection;
                let Some((at, width)) = storage_binding_slice(design, storage.id, projection)
                else {
                    return false;
                };
                spans.push((at, at + width));
                if let Some(leaf) = stored_binding_leaf(design, storage.id, projection) {
                    let codes = leaf.offset + leaf.value;
                    spans.push((codes, codes + leaf.codes.unwrap_or(0)));
                }
            }
        }
    }
    spans.sort_unstable();
    spans.windows(2).all(|pair| pair[0].1 <= pair[1].0)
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
    at.add_incoming(&[
        (&i32.const_zero(), before),
        (&next, builder.get_insert_block()?),
    ]);
    let count = i32.const_int(rows as u64, false);
    let more = builder
        .build_int_compare(IntPredicate::ULT, next, count, "element.more")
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

/// Put what the signals of `columns` are now where the state `name`, of
/// `total` bits, has them.
#[allow(clippy::too_many_arguments)]
pub(super) fn observe_rows<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    planes: &StatePlanes,
    (name, total): (&str, u32),
    columns: &[Column],
) -> Option<()> {
    let pointer = state_slot(module, builder, name)?.0;
    for_each_position(context, builder, columns.first()?.offsets.len(), |at| {
        for column in columns {
            let value = match &column.signals {
                Some(signals) => {
                    let state = ProcessSignalState::Current;
                    element_signal_value(
                        context, module, builder, design, planes, signals, state, at,
                    )?
                }
                None => state_type(context, column.width).const_zero(),
            };
            let (offset, starts) = part_offset(module, builder, column, at)?;
            store_bits(context, builder, pointer, total, value, offset, starts)?;
        }
        Some(())
    })
}

/// Stage on the signals of `columns` what the state `name`, of `total` bits,
/// has for them. What is outside the range of one is reported at `span`.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_rows<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (name, total): (&str, u32),
    columns: &[Column],
    (span, range_sites): (siox::diag::Span, &HashMap<siox::diag::Span, u32>),
) -> Option<()> {
    let pointer = state_slot(module, builder, name)?.0;
    let site = range_site(context, builder, design, span, range_sites);
    for_each_position(context, builder, columns.first()?.offsets.len(), |at| {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
