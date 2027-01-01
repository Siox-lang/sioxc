//! Wide values a 64-bit word at a time.
//!
//! A whole-value `and`, `not` or copy of an `i1024` already becomes SIMD code
//! in LLVM, so it is left alone. An element at a run-time position is not:
//! shifting the whole integer to read or write one bit of 1,024 took some 200
//! machine instructions. Here such an access reads or changes only the word
//! that holds the element, and the next one when the element can reach into
//! it. A word at a run-time index is a lane of the value's 64-bit words,
//! which LLVM reads alone from memory when the value was loaded from there,
//! and a signal's is read through its word accessor.

use super::*;

/// Values up to this wide keep whole-value shifts: LLVM does them in two
/// registers, as cheaply as a word.
pub(super) const NARROW_BITS: u32 = 2 * WORD_BITS;

/// The most bits of an element that does not start and end with a byte for it
/// to be moved in memory, a word at a time.
pub(super) const PIECES_BITS: u32 = 16 * WORD_BITS;

const WORD_BITS: u32 = super::super::ABI_WORD_BITS;

/// How far [`process_bits`] follows operands before it takes a whole value.
const BITS_DEPTH: u32 = 32;

/// Where the 64-bit words of a wide value come from.
#[derive(Clone, Copy)]
pub(super) enum Words<'ctx> {
    /// Words `first..first + count` of a signal of `width` bits, read
    /// through `read`, or through `part` when they lie in one part of it.
    Signal {
        read: FunctionValue<'ctx>,
        part: Option<FunctionValue<'ctx>>,
        /// Reads a word at a run-time index at its own address, for a signal
        /// of whole words.
        at: Option<FunctionValue<'ctx>>,
        signal: SignalId,
        width: u32,
        first: u32,
        count: u32,
    },
    /// The lanes of a value.
    Lanes(inkwell::values::VectorValue<'ctx>),
    /// The `count` words of a value in memory, from `pointer` on. A word is
    /// read at its own address; its index is below `count` by the caller's
    /// bounded offset.
    Memory {
        pointer: PointerValue<'ctx>,
        count: u32,
    },
}

impl<'ctx> Words<'ctx> {
    /// The words of `value`.
    pub(super) fn of(builder: &Builder<'ctx>, value: IntValue<'ctx>) -> Option<Self> {
        Some(Self::Lanes(lanes(builder, value)?))
    }

    fn count(&self) -> u32 {
        match self {
            Self::Signal { count, .. } | Self::Memory { count, .. } => *count,
            Self::Lanes(lanes) => lanes.get_type().get_size(),
        }
    }

    /// The words `bits` bits from `low` on, when `low` starts a word.
    pub(super) fn narrow(&self, low: u32, bits: u32) -> Option<Self> {
        let Self::Signal {
            read,
            part,
            at,
            signal,
            width,
            first,
            count,
        } = *self
        else {
            return None;
        };
        let (skip, words) = (low / WORD_BITS, super::super::words_for(bits));
        (low.is_multiple_of(WORD_BITS) && skip.checked_add(words)? <= count).then_some(
            Self::Signal {
                read,
                part,
                at,
                signal,
                width,
                first: first + skip,
                count: words,
            },
        )
    }

    /// Word `index`, an `i32` below [`Self::count`].
    pub(super) fn word(
        &self,
        builder: &Builder<'ctx>,
        index: IntValue<'ctx>,
    ) -> Option<IntValue<'ctx>> {
        match *self {
            Self::Signal {
                read,
                part,
                at,
                signal,
                width,
                first,
                count,
            } => {
                let i32 = index.get_type();
                let signal = signal_operand(builder, signal);
                // A run-time word of a signal of whole words, at its address.
                if let Some(at) = at.filter(|_| {
                    index.get_zero_extended_constant().is_none() && super::super::whole_words(width)
                }) {
                    let index = match first {
                        0 => index,
                        _ => builder
                            .build_int_add(
                                index,
                                i32.const_int(u64::from(first), false),
                                "pv.word.at",
                            )
                            .ok()?,
                    };
                    let call = builder
                        .build_call(at, &[signal.into(), index.into()], "pv.word")
                        .ok()?;
                    return match call.try_as_basic_value() {
                        inkwell::values::ValueKind::Basic(word) => Some(word.into_int_value()),
                        _ => None,
                    };
                }
                // Words of one part are read from it, the part a constant.
                let words = super::super::part_words(width);
                let whole = super::super::words_for(width);
                if let Some(part) =
                    part.filter(|_| words < whole && first / words == (first + count - 1) / words)
                {
                    let index = match first % words {
                        0 => index,
                        at => builder
                            .build_int_add(index, i32.const_int(u64::from(at), false), "pv.word.at")
                            .ok()?,
                    };
                    let which = i32.const_int(u64::from(first / words), false);
                    let call = builder
                        .build_call(
                            part,
                            &[signal.into(), which.into(), index.into()],
                            "pv.word",
                        )
                        .ok()?;
                    return match call.try_as_basic_value() {
                        inkwell::values::ValueKind::Basic(word) => Some(word.into_int_value()),
                        _ => None,
                    };
                }
                let index = match first {
                    0 => index,
                    _ => builder
                        .build_int_add(index, i32.const_int(u64::from(first), false), "pv.word.at")
                        .ok()?,
                };
                let call = builder
                    .build_call(read, &[signal.into(), index.into()], "pv.word")
                    .ok()?;
                match call.try_as_basic_value() {
                    inkwell::values::ValueKind::Basic(word) => Some(word.into_int_value()),
                    _ => None,
                }
            }
            Self::Lanes(lanes) => {
                let lane = lane(builder, index, self.count())?;
                let word = builder.build_extract_element(lanes, lane, "pv.word");
                Some(word.ok()?.into_int_value())
            }
            Self::Memory { pointer, .. } => {
                let i64 = index.get_type().get_context().i64_type();
                let at = unsafe {
                    builder
                        .build_in_bounds_gep(i64, pointer, &[index], "pv.word.at")
                        .ok()?
                };
                let word = builder.build_load(i64, at, "pv.word").ok()?;
                Some(word.into_int_value())
            }
        }
    }
}

/// The words of `value` where it is a whole local or storage of `width`
/// bits in `layout`, its own: read from its state in memory.
pub(super) fn memory_words<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    value: ProcessValueId,
    layout: &SourceLayout,
    width: u32,
) -> Option<Words<'ctx>> {
    let node = design.process_ir.values.get(value.0 as usize)?;
    let name = match node.kind {
        ProcessValueKind::Local { process, local } => (local_width(design, process, local)?
            == width)
            .then(|| local_state_name(process, local))?,
        ProcessValueKind::Storage(storage) => (storage_state_width(design, storage)? == width)
            .then(|| storage_read_name(module, storage))?,
        _ => return None,
    };
    if reframed_from(design, value, layout).is_some() {
        return None;
    }
    Some(Words::Memory {
        pointer: state_slot(module, builder, &name)?.0,
        count: super::super::words_for(width),
    })
}

/// `value` as a vector of its 64-bit words, the low word first, above it
/// zero.
fn lanes<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
) -> Option<inkwell::values::VectorValue<'ctx>> {
    let count = super::super::words_for(value.get_type().get_bit_width());
    let padded = fit(builder, value, count.checked_mul(WORD_BITS)?)?;
    let ty = value.get_type().get_context().i64_type().vec_type(count);
    let lanes = builder.build_bit_cast(padded, ty, "pv.words").ok()?;
    Some(lanes.into_vector_value())
}

/// The value of `width` bits whose words `lanes` holds.
fn from_lanes<'ctx>(
    builder: &Builder<'ctx>,
    lanes: inkwell::values::VectorValue<'ctx>,
    width: u32,
) -> Option<IntValue<'ctx>> {
    let bits = lanes.get_type().get_size().checked_mul(WORD_BITS)?;
    let context = lanes.get_type().get_context();
    let ty = context
        .custom_width_int_type(std::num::NonZeroU32::new(bits)?)
        .ok()?;
    let value = builder.build_bit_cast(lanes, ty, "pv.joined").ok()?;
    fit(builder, value.into_int_value(), width)
}

/// A value that parts of are replaced, each in the words that have it: LLVM
/// takes the square of their number over as many changes of the whole.
pub(super) struct Joined<'ctx> {
    ty: inkwell::types::IntType<'ctx>,
    words: Vec<IntValue<'ctx>>,
}

impl<'ctx> Joined<'ctx> {
    pub(super) fn new(builder: &Builder<'ctx>, value: IntValue<'ctx>) -> Option<Self> {
        let width = value.get_type().get_bit_width();
        let words = (0..width)
            .step_by(WORD_BITS as usize)
            .map(|from| {
                let word = extract_region(builder, value, from, WORD_BITS.min(width - from))?;
                fit(builder, word, WORD_BITS)
            })
            .collect::<Option<_>>()?;
        let ty = value.get_type();
        Some(Self { ty, words })
    }

    /// Replace the bits from `offset` on by `part`.
    pub(super) fn put(
        &mut self,
        builder: &Builder<'ctx>,
        part: IntValue<'ctx>,
        offset: u32,
    ) -> Option<()> {
        let end = offset.checked_add(part.get_type().get_bit_width())?;
        let mut from = offset;
        while from < end {
            let (word, bit) = (from / WORD_BITS, from % WORD_BITS);
            let bits = (WORD_BITS - bit).min(end - from);
            let piece = extract_region(builder, part, from - offset, bits)?;
            let word = self.words.get_mut(word as usize)?;
            *word = insert_region(builder, *word, piece, bit, bits)?;
            from += bits;
        }
        Some(())
    }

    pub(super) fn value(self, builder: &Builder<'ctx>) -> Option<IntValue<'ctx>> {
        let width = self.ty.get_bit_width();
        let mut value = self.ty.const_zero();
        for (from, word) in (0..).step_by(WORD_BITS as usize).zip(self.words) {
            let bits = WORD_BITS.min(width - from);
            value = insert_region(builder, value, fit(builder, word, bits)?, from, bits)?;
        }
        Some(value)
    }
}

/// The lane of word `index` of `count`: see [`word_lane`].
fn lane<'ctx>(
    builder: &Builder<'ctx>,
    index: IntValue<'ctx>,
    count: u32,
) -> Option<IntValue<'ctx>> {
    super::super::word_lane(builder, index, count)
}

/// Where bit `offset` (an `i64`) lies: its word, as an `i32`, and its bit in
/// that word.
fn position<'ctx>(
    builder: &Builder<'ctx>,
    offset: IntValue<'ctx>,
) -> Option<(IntValue<'ctx>, IntValue<'ctx>)> {
    let ty = offset.get_type();
    let word = builder
        .build_right_shift(offset, ty.const_int(6, false), false, "pv.word.index")
        .ok()?;
    let i32 = ty.get_context().i32_type();
    let word = builder
        .build_int_truncate(word, i32, "pv.word.index")
        .ok()?;
    let bit = builder
        .build_and(
            offset,
            ty.const_int(u64::from(WORD_BITS - 1), false),
            "pv.word.bit",
        )
        .ok()?;
    Some((word, bit))
}

/// `index + 1` when there is such a word of `count`, else the last one.
fn next_word<'ctx>(
    builder: &Builder<'ctx>,
    index: IntValue<'ctx>,
    count: u32,
) -> Option<(IntValue<'ctx>, IntValue<'ctx>)> {
    let ty = index.get_type();
    let next = builder
        .build_int_add(index, ty.const_int(1, false), "pv.word.next")
        .ok()?;
    let last = ty.const_int(u64::from(count - 1), false);
    let inside = builder
        .build_int_compare(IntPredicate::ULE, next, last, "pv.word.next.inside")
        .ok()?;
    let at = builder
        .build_select(inside, next, last, "pv.word.next")
        .ok()?
        .into_int_value();
    Some((at, inside))
}

/// The word that starts at `bit` of `low` and runs on into `high`. Shifted
/// in two steps so that `bit` zero needs no shift by a whole word; LLVM
/// makes a funnel shift of it.
fn joined_down<'ctx>(
    builder: &Builder<'ctx>,
    high: IntValue<'ctx>,
    low: IntValue<'ctx>,
    bit: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let ty = low.get_type();
    let (one, top) = (
        ty.const_int(1, false),
        ty.const_int(u64::from(WORD_BITS - 1), false),
    );
    let rest = builder.build_int_sub(top, bit, "pv.word.rest").ok()?;
    let up = builder.build_left_shift(high, one, "pv.word.up").ok()?;
    let up = builder.build_left_shift(up, rest, "pv.word.up").ok()?;
    let down = builder
        .build_right_shift(low, bit, false, "pv.word.down")
        .ok()?;
    builder.build_or(down, up, "pv.word.joined").ok()
}

/// The bits of `value << bit` that pass the top of the word, in the next one.
fn carried_up<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    bit: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let ty = value.get_type();
    let (one, top) = (
        ty.const_int(1, false),
        ty.const_int(u64::from(WORD_BITS - 1), false),
    );
    let rest = builder.build_int_sub(top, bit, "pv.word.rest").ok()?;
    let down = builder
        .build_right_shift(value, one, false, "pv.word.carry")
        .ok()?;
    builder
        .build_right_shift(down, rest, false, "pv.word.carry")
        .ok()
}

/// The low `width` bits set, as an `i64`.
fn low_ones(i64: inkwell::types::IntType<'_>, width: u32) -> IntValue<'_> {
    let bits = match width {
        64.. => u64::MAX,
        _ => (1u64 << width) - 1,
    };
    i64.const_int(bits, false)
}

/// Whether `width` bits from an offset that is a multiple of `2^aligned` can
/// run past the end of a word.
pub(super) fn can_straddle(width: u32, aligned: u32) -> bool {
    width > 1 << aligned.min(6)
}

/// Bits `offset..offset + width` of the value `words` holds, `width` at most
/// one word. `inside` says the word of `offset` is one of `words`; otherwise
/// a word past them reads zero. Only a part that can straddle reads two.
pub(super) fn read_window<'ctx>(
    builder: &Builder<'ctx>,
    words: &Words<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    straddle: bool,
    inside: bool,
) -> Option<IntValue<'ctx>> {
    let context = offset.get_type().get_context();
    let i64 = context.i64_type();
    let offset = fit(builder, offset, WORD_BITS)?;
    let (index, bit) = position(builder, offset)?;
    let count = words.count();
    let low = if inside {
        words.word(builder, index)?
    } else {
        let last = index.get_type().const_int(u64::from(count - 1), false);
        let within = builder
            .build_int_compare(IntPredicate::ULE, index, last, "pv.word.inside")
            .ok()?;
        let at = builder
            .build_select(within, index, last, "pv.word.at")
            .ok()?;
        let word = words.word(builder, at.into_int_value())?;
        let word = builder.build_select(within, word, i64.const_zero(), "pv.word");
        word.ok()?.into_int_value()
    };
    let window = if straddle {
        let (next, within) = next_word(builder, index, count)?;
        let high = words.word(builder, next)?;
        let high = builder
            .build_select(within, high, i64.const_zero(), "pv.word.high")
            .ok()?
            .into_int_value();
        joined_down(builder, high, low, bit)?
    } else {
        builder
            .build_right_shift(low, bit, false, "pv.word.down")
            .ok()?
    };
    fit(builder, window, width)
}

/// The words that change when bits `offset..offset + width` of `words` become `part`,
/// `width` at most one word: the one that holds them and, when they can straddle, the
/// next. To be stored in this order: past the last word the next is the low one again,
/// whose own change replaces it. `offset` lies inside `words`.
fn changed_words<'ctx>(
    builder: &Builder<'ctx>,
    words: &Words<'ctx>,
    part: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    straddle: bool,
) -> Option<Vec<(IntValue<'ctx>, IntValue<'ctx>)>> {
    let i64 = part.get_type().get_context().i64_type();
    let ones = low_ones(i64, width);
    let part = fit(builder, part, WORD_BITS)?;
    let part = builder.build_and(part, ones, "pv.word.part").ok()?;
    let offset = fit(builder, offset, WORD_BITS)?;
    let (index, bit) = position(builder, offset)?;
    let changed = |word: IntValue<'ctx>, mask: IntValue<'ctx>, placed: IntValue<'ctx>| {
        let keep = builder.build_not(mask, "pv.word.keep").ok()?;
        let kept = builder.build_and(word, keep, "pv.word.kept").ok()?;
        builder.build_or(kept, placed, "pv.word.changed").ok()
    };
    let mut found = Vec::new();
    if straddle {
        let (next, _) = next_word(builder, index, words.count())?;
        let mask = carried_up(builder, ones, bit)?;
        let placed = carried_up(builder, part, bit)?;
        found.push((next, changed(words.word(builder, next)?, mask, placed)?));
    }
    let mask = builder.build_left_shift(ones, bit, "pv.word.mask").ok()?;
    let placed = builder.build_left_shift(part, bit, "pv.word.place").ok()?;
    found.push((index, changed(words.word(builder, index)?, mask, placed)?));
    Some(found)
}

/// `base` with its bits `offset..offset + width` replaced by `part`, as
/// [`insert_dynamic_region`] does, changing only the words that hold them.
/// `offset` lies inside `base`.
pub(super) fn write_window<'ctx>(
    builder: &Builder<'ctx>,
    base: IntValue<'ctx>,
    part: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    straddle: bool,
) -> Option<IntValue<'ctx>> {
    let mut lanes = lanes(builder, base)?;
    let words = Words::Lanes(lanes);
    for (index, word) in changed_words(builder, &words, part, offset, width, straddle)? {
        let lane = lane(builder, index, words.count())?;
        lanes = builder
            .build_insert_element(lanes, word, lane, "pv.word.insert")
            .ok()?;
    }
    from_lanes(builder, lanes, base.get_type().get_bit_width())
}

/// [`write_window`] on the state of `total` bits at `pointer`, of which only the words
/// that change are stored.
#[allow(clippy::too_many_arguments)]
pub(super) fn store_window<'ctx>(
    builder: &Builder<'ctx>,
    pointer: PointerValue<'ctx>,
    total: u32,
    part: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    straddle: bool,
) -> Option<()> {
    let i64 = part.get_type().get_context().i64_type();
    let count = super::super::words_for(total);
    let words = Words::Memory { pointer, count };
    for (index, word) in changed_words(builder, &words, part, offset, width, straddle)? {
        // SAFETY: `offset` lies inside the state, and so do its words.
        let at = unsafe { builder.build_in_bounds_gep(i64, pointer, &[index], "pv.word.at") };
        let store = builder.build_store(at.ok()?, word).ok()?;
        store.set_alignment(4).ok()?;
    }
    Some(())
}

/// The words of `id` read at `width` bits when they are a signal's, or a
/// word-aligned run of them: read one at a time through the signal's
/// accessor, never the whole signal.
pub(super) fn signal_words<'ctx>(
    module: &Module<'ctx>,
    design: &Design,
    id: ProcessValueId,
    width: u32,
) -> Option<Words<'ctx>> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    if value.bit_width? != width {
        return None;
    }
    match &value.kind {
        ProcessValueKind::Signal { signals, state } => {
            let [signal] = signals.as_slice() else {
                return None;
            };
            let (read, part, at) = match state {
                ProcessSignalState::Current => {
                    ("sx_read_word", "sx.process.read.part", "sx.process.read.at")
                }
                ProcessSignalState::Old => (
                    "sx.process.read.old",
                    "sx.process.read.part.old",
                    "sx.process.read.at.old",
                ),
                ProcessSignalState::Event => return None,
            };
            (design.signal_width(*signal)? == width).then_some(Words::Signal {
                read: module.get_function(read)?,
                part: module.get_function(part),
                at: module.get_function(at),
                signal: *signal,
                width,
                first: 0,
                count: super::super::words_for(width),
            })
        }
        ProcessValueKind::RawResize { operand } => signal_words(module, design, *operand, width),
        ProcessValueKind::BitSlice { base, high, low } => {
            let whole = design.process_ir.values.get(base.0 as usize)?.bit_width?;
            // The slice must end where a word does, or where the signal does:
            // above it the words hold zero, as the slice does.
            let fits = high.checked_sub(*low)?.checked_add(1)? == width
                && *high < whole
                && (width.is_multiple_of(WORD_BITS) || *high + 1 == whole);
            signal_words(module, design, *base, whole)
                .filter(|_| fits)?
                .narrow(*low, width)
        }
        _ => None,
    }
}

/// The words of the companion of `id` read at `width` bits, when `id` is a
/// signal that has one.
pub(super) fn companion_signal_words<'ctx>(
    module: &Module<'ctx>,
    design: &Design,
    id: ProcessValueId,
    width: u32,
) -> Option<Words<'ctx>> {
    let Words::Signal {
        read,
        part,
        at,
        signal,
        ..
    } = signal_words(module, design, id, width)?
    else {
        return None;
    };
    if !matches!(
        design.process_ir.values.get(id.0 as usize)?.kind,
        ProcessValueKind::Signal { .. }
    ) {
        return None;
    }
    let companion = SignalId(*design.meta_of.get(&signal.0)?);
    let companion_width = companion_width(width)?;
    (design.signal_width(companion)? == companion_width).then_some(Words::Signal {
        read,
        part,
        at,
        signal: companion,
        width: companion_width,
        first: 0,
        count: super::super::words_for(companion_width),
    })
}

/// The amount of a shift when it is not one LLVM shifts by a constant:
/// [`process_binary`] takes a constant inside `width` apart.
fn run_time_amount(design: &Design, amount: ProcessValueId, width: u32) -> bool {
    siox::ir::arena_constant_integer(amount, &design.process_ir.values)
        .and_then(|amount| u64::try_from(amount).ok())
        .filter(|amount| *amount < u64::from(width))
        .is_none()
}

/// The constant amount of a shift inside `width`.
fn constant_amount(design: &Design, amount: ProcessValueId, width: u32) -> Option<u32> {
    siox::ir::arena_constant_integer(amount, &design.process_ir.values)
        .and_then(|amount| u32::try_from(amount).ok())
        .filter(|amount| *amount < width)
}

/// Whether [`process_value_at`] builds `value` at a width above its own as a
/// new operation there, rather than extending the value it has.
fn contextual(design: &Design, id: ProcessValueId, at: u32) -> bool {
    let Some(value) = design.process_ir.values.get(id.0 as usize) else {
        return true;
    };
    let natural = value.bit_width.unwrap_or(0);
    if at == natural {
        return matches!(value.kind, ProcessValueKind::InlineCall { .. });
    }
    if at < natural {
        return false;
    }
    let sized_vector = matches!(
        value.ty,
        Some(siox::types::Ty::Array { family: Some(_), len, .. }) if len == natural
    );
    match value.kind {
        ProcessValueKind::SharedCall { .. } => true,
        ProcessValueKind::Binary { .. } => !sized_vector,
        ProcessValueKind::Unary { .. }
        | ProcessValueKind::Select { .. }
        | ProcessValueKind::InlineCall { .. } => true,
        _ => false,
    }
}

/// How many low bits `id` read at `at` bits can have set, when that is known.
fn significant_bits(design: &Design, id: ProcessValueId, at: u32, depth: u32) -> Option<u32> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    let natural = value.bit_width?;
    let own = if at <= natural {
        Some(at)
    } else {
        (!contextual(design, id, at)).then_some(natural)
    };
    let operands = at.max(natural);
    let inner = match &value.kind {
        _ if depth == 0 => None,
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
            let top = words.iter().rposition(|word| *word != 0);
            Some(top.map_or(0, |top| {
                top as u32 * WORD_BITS + (WORD_BITS - words[top].leading_zeros())
            }))
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } if !contextual(design, id, natural) => {
            let left = significant_bits(design, *left, operands, depth - 1);
            let right = significant_bits(design, *right, operands, depth - 1);
            match operation {
                ProcessBinaryOp::And => match (left, right) {
                    (Some(left), Some(right)) => Some(left.min(right)),
                    (bound, None) | (None, bound) => bound,
                },
                ProcessBinaryOp::Or | ProcessBinaryOp::Xor => Some(left?.max(right?)),
                _ => None,
            }
        }
        _ => None,
    };
    match (own, inner) {
        (Some(own), Some(inner)) => Some(own.min(inner)),
        (bound, None) | (None, bound) => bound,
    }
}

/// How many low bits of `id` are known to be zero, at any width: it counts
/// the multiples of a power of two that indexes and their strides make.
pub(super) fn aligned_bits(design: &Design, id: ProcessValueId, depth: u32) -> u32 {
    let Some(value) = design.process_ir.values.get(id.0 as usize) else {
        return 0;
    };
    let operand = |id: &ProcessValueId| match depth {
        0 => 0,
        _ => aligned_bits(design, *id, depth - 1),
    };
    let aligned = match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
            match words.iter().position(|word| *word != 0) {
                Some(at) => at as u32 * WORD_BITS + words[at].trailing_zeros(),
                None => u32::MAX,
            }
        }
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match operation {
            ProcessBinaryOp::Mul => operand(left).saturating_add(operand(right)),
            ProcessBinaryOp::Shl => match constant_amount(design, *right, u32::MAX) {
                Some(amount) => operand(left).saturating_add(amount),
                None => 0,
            },
            ProcessBinaryOp::And => operand(left).max(operand(right)),
            ProcessBinaryOp::Add
            | ProcessBinaryOp::Sub
            | ProcessBinaryOp::Or
            | ProcessBinaryOp::Xor => operand(left).min(operand(right)),
            _ => 0,
        },
        ProcessValueKind::RawResize { operand: inner } => operand(inner),
        ProcessValueKind::BitSlice { base, low: 0, .. } => operand(base),
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => operand(then_value).min(operand(else_value)),
        _ => 0,
    };
    aligned.min(WORD_BITS)
}

/// What building a value needs besides the value cache.
#[derive(Clone, Copy)]
struct Reader<'a, 'ctx> {
    context: &'ctx Context,
    module: &'a Module<'ctx>,
    builder: &'a Builder<'ctx>,
    design: &'a Design,
    active: Option<IntValue<'ctx>>,
    index_sites: &'a HashMap<IndexSite, u32>,
}

impl<'ctx> Reader<'_, 'ctx> {
    /// `process_value_at(id, width)`, without a sign.
    fn value_at(
        &self,
        cache: &mut ProcessValueCache<'ctx, '_>,
        id: ProcessValueId,
        width: u32,
    ) -> Option<IntValue<'ctx>> {
        process_value_at(
            self.context,
            self.module,
            self.builder,
            self.design,
            id,
            width,
            false,
            self.active,
            self.index_sites,
            cache,
        )
    }

    fn natural(&self, id: ProcessValueId) -> Option<u32> {
        self.design.process_ir.values.get(id.0 as usize)?.bit_width
    }

    /// Bits `low..low + width` of `id` read at `at` bits: see [`process_bits`].
    fn bits(
        &self,
        cache: &mut ProcessValueCache<'ctx, '_>,
        (id, at): (ProcessValueId, u32),
        (low, width): (u32, u32),
        depth: u32,
    ) -> Option<IntValue<'ctx>> {
        let (builder, design) = (self.builder, self.design);
        let value = design.process_ir.values.get(id.0 as usize)?;
        let natural = value.bit_width?;
        let ty = self
            .context
            .custom_width_int_type(std::num::NonZeroU32::new(width)?)
            .ok()?;
        let emitted = cache.emitted_value(cache.key(id, self.active, None));
        let follow = depth > 0
            && at > NARROW_BITS
            && low.checked_add(width)? <= at
            && emitted.is_none()
            && cache.debug.is_none()
            && !cache.parameters.contains_key(&id);
        if follow {
            let next = depth - 1;
            if at < natural {
                return self.bits(cache, (id, natural), (low, width), next);
            }
            if at > natural && !contextual(design, id, at) {
                if low >= natural {
                    return Some(ty.const_zero());
                }
                if low + width <= natural {
                    return self.bits(cache, (id, natural), (low, width), next);
                }
            } else if let Some(bits) = match &value.kind {
                ProcessValueKind::Binary {
                    operation:
                        operation @ (ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor),
                    left,
                    right,
                } => {
                    let left = self.bits(cache, (*left, at), (low, width), next)?;
                    let right = self.bits(cache, (*right, at), (low, width), next)?;
                    apply(builder, operation, left, right)
                }
                ProcessValueKind::Binary {
                    operation: operation @ (ProcessBinaryOp::Shl | ProcessBinaryOp::Shr),
                    left,
                    right,
                } => {
                    let shift_width = at.max(self.natural(*right)?);
                    match (constant_amount(design, *right, at), operation) {
                        (Some(amount), ProcessBinaryOp::Shl) if low >= amount => {
                            self.bits(cache, (*left, shift_width), (low - amount, width), next)
                        }
                        (Some(amount), ProcessBinaryOp::Shl) if low + width <= amount => {
                            Some(ty.const_zero())
                        }
                        (Some(amount), ProcessBinaryOp::Shr)
                            if low + amount + width <= shift_width =>
                        {
                            self.bits(cache, (*left, shift_width), (low + amount, width), next)
                        }
                        (None, ProcessBinaryOp::Shr) if width <= WORD_BITS => {
                            self.shifted_window(cache, (*left, *right, at), (low, width))
                        }
                        _ => None,
                    }
                }
                ProcessValueKind::BitSlice {
                    base,
                    high,
                    low: from,
                } if at == natural && low + width <= high.checked_sub(*from)? + 1 => {
                    let whole = self.natural(*base)?;
                    (*high < whole)
                        .then(|| self.bits(cache, (*base, whole), (from + low, width), next))
                        .flatten()
                }
                ProcessValueKind::RawResize { operand } if at == natural => {
                    let whole = self.natural(*operand)?;
                    (low + width <= whole)
                        .then(|| self.bits(cache, (*operand, whole), (low, width), next))
                        .flatten()
                }
                _ => None,
            } {
                return Some(bits);
            }
        }
        let whole = match emitted.filter(|_| at <= natural) {
            Some(value) => fit(builder, value, at)?,
            None => self.value_at(cache, id, at)?,
        };
        extract_region(builder, whole, low, width)
    }

    /// Bits `low..low + width` of `left >> right` at `at` bits, as
    /// [`process_binary`] shifts: an amount at or past `at` gives zero. Only
    /// the words of `left` that hold them are read.
    fn shifted_window(
        &self,
        cache: &mut ProcessValueCache<'ctx, '_>,
        (left, right, at): (ProcessValueId, ProcessValueId, u32),
        (low, width): (u32, u32),
    ) -> Option<IntValue<'ctx>> {
        let (builder, design) = (self.builder, self.design);
        let shift_width = at.max(self.natural(right)?);
        let aligned = aligned_bits(design, right, BITS_DEPTH).min(low.trailing_zeros());
        let straddle = can_straddle(width, aligned);
        let words = match signal_words(self.module, design, left, shift_width) {
            Some(words) => words,
            None => {
                let value = self.value_at(cache, left, shift_width)?;
                // A value only in registers goes through the stack for a lane
                // at a run-time index, which costs more than a shift when two
                // words are needed. One loaded from memory is read there.
                let loaded = value.as_instruction().is_some_and(|value| {
                    value.get_opcode() == inkwell::values::InstructionOpcode::Load
                });
                if straddle && !loaded {
                    return None;
                }
                Words::of(builder, value)?
            }
        };
        let amount = self.value_at(cache, right, shift_width)?;
        let (outside, amount) = in_range(builder, amount, at)?;
        let mut offset = fit(builder, amount, WORD_BITS)?;
        if low > 0 {
            let low = offset.get_type().const_int(u64::from(low), false);
            offset = builder.build_int_add(offset, low, "pv.word.offset").ok()?;
        }
        let window = read_window(builder, &words, offset, width, straddle, low == 0)?;
        let zero = window.get_type().const_zero();
        let window = builder
            .build_select(outside, zero, window, "pv.shift.result")
            .ok()?;
        Some(window.into_int_value())
    }
}

/// Whether a shift `amount` is at or past `width`, and the amount to shift
/// by: zero then, as [`process_binary`] has it.
fn in_range<'ctx>(
    builder: &Builder<'ctx>,
    amount: IntValue<'ctx>,
    width: u32,
) -> Option<(IntValue<'ctx>, IntValue<'ctx>)> {
    let ty = amount.get_type();
    let outside = builder
        .build_int_compare(
            IntPredicate::UGE,
            amount,
            ty.const_int(u64::from(width), false),
            "pv.shift.oob",
        )
        .ok()?;
    let amount = builder
        .build_select(outside, ty.const_zero(), amount, "pv.shift.amount")
        .ok()?
        .into_int_value();
    Some((outside, amount))
}

/// Bits `low..low + width` of `id` read at `at` bits, as
/// `process_value_at(id, at)` without a sign has them: a run-time element of
/// a wide value reads only the words that hold it. Any value or shape this
/// does not follow is built whole, as before, and its bits taken from it.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_bits<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    (id, at): (ProcessValueId, u32),
    (low, width): (u32, u32),
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let reader = Reader {
        context,
        module,
        builder,
        design,
        active,
        index_sites,
    };
    reader.bits(cache, (id, at), (low, width), BITS_DEPTH)
}

/// A value of a bitwise chain that is zero but for the word at a run-time
/// position and, when its element can reach there, the next: an element
/// placed by a shift of a run-time amount. Its other words are `rest`'s.
#[derive(Clone, Copy)]
struct Sparse<'ctx> {
    amount: ProcessValueId,
    /// What the other words hold; `None` is zero.
    rest: Option<IntValue<'ctx>>,
    low: IntValue<'ctx>,
    high: Option<IntValue<'ctx>>,
}

/// One operand of a bitwise chain.
#[derive(Clone, Copy)]
enum Part<'ctx> {
    /// A value as wide as the chain, and its words when they are a signal's.
    Whole(IntValue<'ctx>, Option<Words<'ctx>>),
    Sparse(Sparse<'ctx>),
}

/// Where the shifts by one run-time amount place their elements in a value
/// of the chain's width.
#[derive(Clone, Copy)]
struct Placement<'ctx> {
    amount: ProcessValueId,
    outside: IntValue<'ctx>,
    word: IntValue<'ctx>,
    next: IntValue<'ctx>,
    bit: IntValue<'ctx>,
    /// The amount is a multiple of two to this power.
    aligned: u32,
}

/// An element placed into a value of `width` bits by a shift of a run-time
/// amount (`v << i`): the value shifted, the amount, and how many bits of the
/// value can be set.
fn placed_element(
    design: &Design,
    id: ProcessValueId,
    width: u32,
) -> Option<(ProcessValueId, ProcessValueId, u32)> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    let ProcessValueKind::Binary {
        operation: ProcessBinaryOp::Shl,
        left,
        right,
    } = value.kind
    else {
        return None;
    };
    let natural = value.bit_width?;
    if natural > width
        || (natural < width && !contextual(design, id, width))
        || !run_time_amount(design, right, width)
    {
        return None;
    }
    let right_width = design.process_ir.values.get(right.0 as usize)?.bit_width?;
    let bits = significant_bits(design, left, width.max(right_width), BITS_DEPTH)?;
    (bits <= WORD_BITS).then_some((left, right, bits.max(1)))
}

/// A bitwise chain of `width` bits, as [`process_bitwise_chain`] builds it,
/// with each element placed at a run-time position (`v << i`) kept to the
/// word, or two, it changes: `(y & !(m << i)) | (v << i)` changes one word of
/// `y` where it shifted three whole values. `Some(None)` when the chain
/// places no such element, which is then built whole.
#[allow(clippy::too_many_arguments)]
pub(super) fn sparse_chain<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    root: ProcessValueId,
    width: u32,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<Option<IntValue<'ctx>>> {
    if width <= NARROW_BITS || cache.debug.is_some() {
        return Some(None);
    }
    let reader = Reader {
        context,
        module,
        builder,
        design,
        active,
        index_sites,
    };
    let chained = |cache: &ProcessValueCache<'ctx, '_>, id: ProcessValueId| {
        let node = design.process_ir.values.get(id.0 as usize)?;
        let operands = match node.kind {
            ProcessValueKind::Binary {
                operation: ProcessBinaryOp::And | ProcessBinaryOp::Or | ProcessBinaryOp::Xor,
                left,
                right,
            } if node.bit_width == Some(width) => Some((left, right)),
            _ => None,
        };
        operands.filter(|_| cache.emitted_value(cache.key(id, active, None)).is_none())
    };
    // Look before building: most chains place nothing.
    let mut pending = vec![root];
    let mut places = false;
    while let Some(id) = pending.pop() {
        match chained(cache, id) {
            Some((left, right)) => pending.extend([left, right]),
            None => places |= placed_element(design, id, width).is_some(),
        }
    }
    if !places {
        return Some(None);
    }
    let shape = (width, super::super::words_for(width));
    let mut placements: Vec<Placement<'ctx>> = Vec::new();
    let mut pending = vec![(root, false)];
    let mut operands: Vec<Part<'ctx>> = Vec::new();
    while let Some((id, ready)) = pending.pop() {
        if !ready {
            if let Some((left, right)) = chained(cache, id) {
                pending.extend([(id, true), (right, false), (left, false)]);
                continue;
            }
            let part = match placed_element(design, id, width) {
                Some((element, amount, bits)) => {
                    let placement = match placements.iter().find(|p| p.amount == amount) {
                        Some(placement) => *placement,
                        None => {
                            let placement = reader.place(cache, amount, width)?;
                            placements.push(placement);
                            placement
                        }
                    };
                    reader.placed(cache, (element, amount, bits), &placement, width)?
                }
                None => {
                    let value = match cache.emitted_value(cache.key(id, active, None)) {
                        Some(value) => fit(builder, value, width)?,
                        None => reader.value_at(cache, id, width)?,
                    };
                    Part::Whole(value, signal_words(module, design, id, width))
                }
            };
            operands.push(part);
            continue;
        }
        let ProcessValueKind::Binary { operation, .. } =
            &design.process_ir.values[id.0 as usize].kind
        else {
            return None;
        };
        let right = operands.pop()?;
        let left = operands.pop()?;
        let combined = combine(builder, operation, left, right, &placements, shape)?;
        if let Part::Whole(value, _) = combined {
            cache.insert_emitted(cache.key(id, active, None), value);
        }
        operands.push(combined);
    }
    let [part] = operands.as_slice() else {
        return None;
    };
    let value = whole(builder, *part, &placements, shape)?;
    cache.insert_emitted(cache.key(root, active, None), value);
    Some(Some(value))
}

impl<'ctx> Reader<'_, 'ctx> {
    /// Where elements shifted by `amount` go in a value of `width` bits, with
    /// [`process_binary`]'s range check: an amount past it places nothing.
    fn place(
        &self,
        cache: &mut ProcessValueCache<'ctx, '_>,
        amount: ProcessValueId,
        width: u32,
    ) -> Option<Placement<'ctx>> {
        let builder = self.builder;
        let value = self.value_at(cache, amount, width.max(self.natural(amount)?))?;
        let (outside, safe) = in_range(builder, value, width)?;
        let (word, bit) = position(builder, fit(builder, safe, WORD_BITS)?)?;
        let (next, _) = next_word(builder, word, super::super::words_for(width))?;
        Some(Placement {
            amount,
            outside,
            word,
            next,
            bit,
            aligned: aligned_bits(self.design, amount, BITS_DEPTH),
        })
    }

    /// `element << amount` in a value of `width` bits, as its words at the
    /// placement.
    fn placed(
        &self,
        cache: &mut ProcessValueCache<'ctx, '_>,
        (element, amount, bits): (ProcessValueId, ProcessValueId, u32),
        placement: &Placement<'ctx>,
        width: u32,
    ) -> Option<Part<'ctx>> {
        let builder = self.builder;
        let shift_width = width.max(self.natural(amount)?);
        let read = WORD_BITS.min(shift_width);
        let element = self.bits(cache, (element, shift_width), (0, read), BITS_DEPTH)?;
        let element = fit(builder, element, WORD_BITS)?;
        let zero = element.get_type().const_zero();
        let element = builder
            .build_select(placement.outside, zero, element, "pv.place.element")
            .ok()?
            .into_int_value();
        let low = builder
            .build_left_shift(element, placement.bit, "pv.place.low")
            .ok()?;
        let high = match can_straddle(bits, placement.aligned) {
            true => Some(carried_up(builder, element, placement.bit)?),
            false => None,
        };
        Some(Part::Sparse(Sparse {
            amount,
            rest: None,
            low,
            high,
        }))
    }
}

/// Word `index` of a whole part.
fn word_of<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    words: Option<Words<'ctx>>,
    index: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    match words {
        Some(words) => words.word(builder, index),
        None => Words::of(builder, value)?.word(builder, index),
    }
}

/// `operation` of a bitwise chain on two words, or two values.
fn apply<'ctx>(
    builder: &Builder<'ctx>,
    operation: &ProcessBinaryOp,
    left: IntValue<'ctx>,
    right: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    match operation {
        ProcessBinaryOp::And => builder.build_and(left, right, "pv.and").ok(),
        ProcessBinaryOp::Or => builder.build_or(left, right, "pv.or").ok(),
        ProcessBinaryOp::Xor => builder.build_xor(left, right, "pv.xor").ok(),
        _ => None,
    }
}

/// `operation` on the other words of two parts; `None` is zero.
fn apply_rest<'ctx>(
    builder: &Builder<'ctx>,
    operation: &ProcessBinaryOp,
    left: Option<IntValue<'ctx>>,
    right: Option<IntValue<'ctx>>,
) -> Option<Option<IntValue<'ctx>>> {
    Some(match (left, right) {
        (Some(left), Some(right)) => Some(apply(builder, operation, left, right)?),
        _ if *operation == ProcessBinaryOp::And => None,
        (rest, None) | (None, rest) => rest,
    })
}

/// `operation` on two parts of a chain.
fn combine<'ctx>(
    builder: &Builder<'ctx>,
    operation: &ProcessBinaryOp,
    left: Part<'ctx>,
    right: Part<'ctx>,
    placements: &[Placement<'ctx>],
    shape: (u32, u32),
) -> Option<Part<'ctx>> {
    let at = |amount| placements.iter().find(|p| p.amount == amount).copied();
    match (left, right) {
        (Part::Whole(left, _), Part::Whole(right, _)) => {
            Some(Part::Whole(apply(builder, operation, left, right)?, None))
        }
        (Part::Whole(value, words), Part::Sparse(sparse))
        | (Part::Sparse(sparse), Part::Whole(value, words)) => {
            let placement = at(sparse.amount)?;
            let low = word_of(builder, value, words, placement.word)?;
            let high = match sparse.high {
                Some(high) => {
                    let word = word_of(builder, value, words, placement.next)?;
                    Some(apply(builder, operation, word, high)?)
                }
                None => None,
            };
            Some(Part::Sparse(Sparse {
                rest: apply_rest(builder, operation, Some(value), sparse.rest)?,
                low: apply(builder, operation, low, sparse.low)?,
                high,
                ..sparse
            }))
        }
        (Part::Sparse(left), Part::Sparse(right)) if left.amount == right.amount => {
            let placement = at(left.amount)?;
            // Without a word of its own there, a part has its other words'.
            let high_of = |sparse: Sparse<'ctx>| match (sparse.high, sparse.rest) {
                (Some(high), _) => Some(high),
                (None, Some(rest)) => word_of(builder, rest, None, placement.next),
                (None, None) => Some(sparse.low.get_type().const_zero()),
            };
            let high = match (left.high, right.high) {
                (None, None) => None,
                _ => Some(apply(builder, operation, high_of(left)?, high_of(right)?)?),
            };
            Some(Part::Sparse(Sparse {
                rest: apply_rest(builder, operation, left.rest, right.rest)?,
                low: apply(builder, operation, left.low, right.low)?,
                high,
                ..left
            }))
        }
        (left, right) => {
            // Two run-time positions: the left one is built whole.
            let left = Part::Whole(whole(builder, left, placements, shape)?, None);
            combine(builder, operation, left, right, placements, shape)
        }
    }
}

/// A part as a value of the chain's width.
fn whole<'ctx>(
    builder: &Builder<'ctx>,
    part: Part<'ctx>,
    placements: &[Placement<'ctx>],
    (width, words): (u32, u32),
) -> Option<IntValue<'ctx>> {
    let sparse = match part {
        Part::Whole(value, _) => return Some(value),
        Part::Sparse(sparse) => sparse,
    };
    let placement = placements.iter().find(|p| p.amount == sparse.amount)?;
    let rest = match sparse.rest {
        Some(rest) => rest,
        None => sparse
            .low
            .get_type()
            .get_context()
            .custom_width_int_type(std::num::NonZeroU32::new(width)?)
            .ok()?
            .const_zero(),
    };
    let mut joined = lanes(builder, rest)?;
    // The next word first: past the last word it is this one again, and
    // this word's own value then replaces it.
    if let Some(high) = sparse.high {
        let lane = lane(builder, placement.next, words)?;
        joined = builder
            .build_insert_element(joined, high, lane, "pv.place.insert")
            .ok()?;
    }
    let lane = lane(builder, placement.word, words)?;
    joined = builder
        .build_insert_element(joined, sparse.low, lane, "pv.place.insert")
        .ok()?;
    from_lanes(builder, joined, width)
}

/// How far [`patched`] follows the operations that join a value.
const PATCH_DEPTH: u32 = 8;

/// A wide value as another with some of its words replaced: what
/// [`sparse_chain`] and [`write_window`] build for an element written at a
/// run-time position, and concatenations of such, as a companion's groups
/// are joined.
struct Patched<'ctx> {
    /// The value but for the words below.
    rest: IntValue<'ctx>,
    /// The index of each replaced word (an `i32`) and the word, in the order
    /// they apply: a later one at the same index replaces an earlier one.
    words: Vec<(IntValue<'ctx>, IntValue<'ctx>)>,
    /// The words the indexes lie in, `low..high`.
    lanes: (u32, u32),
}

/// The operand `index` of `instruction` as a value.
fn operand_value<'ctx>(
    instruction: inkwell::values::InstructionValue<'ctx>,
    index: u32,
) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
    match instruction.get_operand(index)? {
        inkwell::values::Operand::Value(value) => Some(value),
        inkwell::values::Operand::Block(_) => None,
    }
}

/// A constant shift amount of `instruction`'s second operand, at any width:
/// LLVM reads a constant's number only up to 64 bits.
fn constant_operand(instruction: inkwell::values::InstructionValue<'_>) -> Option<u64> {
    let amount = operand_value(instruction, 1)?;
    if !amount.is_int_value() {
        return None;
    }
    let amount = amount.into_int_value();
    if !amount.is_constant_int() {
        return None;
    }
    let ty = amount.get_type();
    if ty.get_bit_width() <= WORD_BITS {
        return amount.get_zero_extended_constant();
    }
    let low = amount
        .const_truncate(ty.get_context().i64_type())
        .get_zero_extended_constant()?;
    // Constants are unique, so the same number is the same value.
    (ty.const_int(low, false) == amount).then_some(low)
}

/// The 64-bit words of `value` that can be other than zero, `low..high`,
/// by the operations that built it.
fn occupied(value: IntValue<'_>, depth: u32) -> (u32, u32) {
    let width = value.get_type().get_bit_width();
    let all = (0, super::super::words_for(width));
    if value.is_constant_int() && value.is_null() {
        return (0, 0);
    }
    let Some(instruction) = value.as_instruction().filter(|_| depth > 0) else {
        return all;
    };
    let inner = |index| {
        operand_value(instruction, index)
            .filter(|operand| operand.is_int_value())
            .map(|operand| occupied(operand.into_int_value(), depth - 1))
    };
    use inkwell::values::InstructionOpcode as Op;
    let (low, high) = match instruction.get_opcode() {
        Op::ZExt => inner(0).unwrap_or(all),
        Op::Shl => match (inner(0), constant_operand(instruction)) {
            (Some((low, high)), Some(amount)) if amount < u64::from(width) => {
                let amount = amount as u32;
                (
                    (low * WORD_BITS + amount) / WORD_BITS,
                    (high * WORD_BITS + amount).div_ceil(WORD_BITS),
                )
            }
            _ => all,
        },
        Op::Or | Op::Xor => match (inner(0), inner(1)) {
            (Some(left), Some(right)) if left.0 == left.1 => right,
            (Some(left), Some(right)) if right.0 == right.1 => left,
            (Some(left), Some(right)) => (left.0.min(right.0), left.1.max(right.1)),
            _ => all,
        },
        Op::And => match (inner(0), inner(1)) {
            (Some(left), Some(right)) => (left.0.max(right.0), left.1.min(right.1)),
            _ => all,
        },
        _ => all,
    };
    (low.min(all.1), high.min(all.1).max(low.min(all.1)))
}

/// `value` as another with some of its words replaced, when it was built so.
fn patched<'ctx>(
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    depth: u32,
) -> Option<Patched<'ctx>> {
    let instruction = value.as_instruction().filter(|_| depth > 0)?;
    let ty = value.get_type();
    let width = ty.get_bit_width();
    let words = super::super::words_for(width);
    let int = |index| {
        operand_value(instruction, index)
            .filter(|operand| operand.is_int_value())
            .map(|operand| operand.into_int_value())
    };
    use inkwell::values::InstructionOpcode as Op;
    match instruction.get_opcode() {
        // The words of a vector of them with some inserted.
        Op::BitCast => {
            let mut lanes = operand_value(instruction, 0)?;
            let mut replaced = Vec::new();
            while let Some(insert) = lanes
                .is_vector_value()
                .then(|| lanes.into_vector_value().as_instruction())
                .flatten()
                .filter(|insert| insert.get_opcode() == Op::InsertElement)
            {
                let word = operand_value(insert, 1)?.into_int_value();
                let lane = operand_value(insert, 2)?.into_int_value();
                if word.get_type().get_bit_width() != WORD_BITS {
                    return None;
                }
                replaced.push((lane, word));
                lanes = operand_value(insert, 0)?;
            }
            if !lanes.is_vector_value() {
                return None;
            }
            let vector = lanes.into_vector_value();
            let element = vector.get_type().get_element_type();
            if replaced.is_empty()
                || !element.is_int_type()
                || element.into_int_type().get_bit_width() != WORD_BITS
                || vector.get_type().get_size() != words
                || !width.is_multiple_of(WORD_BITS)
            {
                return None;
            }
            replaced.reverse();
            // The words of a value are that value.
            let rest = match vector
                .as_instruction()
                .filter(|cast| cast.get_opcode() == Op::BitCast)
                .and_then(|cast| operand_value(cast, 0))
                .filter(|whole| whole.is_int_value() && whole.into_int_value().get_type() == ty)
            {
                Some(whole) => whole.into_int_value(),
                None => builder
                    .build_bit_cast(vector, ty, "pv.rest")
                    .ok()?
                    .into_int_value(),
            };
            Some(Patched {
                rest,
                words: replaced,
                lanes: (0, words),
            })
        }
        Op::ZExt => {
            let inner = patched(builder, int(0)?, depth - 1)?;
            let rest = builder.build_int_z_extend(inner.rest, ty, "pv.rest").ok()?;
            Some(Patched { rest, ..inner })
        }
        Op::Trunc => {
            let inner = patched(builder, int(0)?, depth - 1)?;
            if !width.is_multiple_of(WORD_BITS) || inner.lanes.1 > words {
                return None;
            }
            let rest = builder.build_int_truncate(inner.rest, ty, "pv.rest").ok()?;
            Some(Patched { rest, ..inner })
        }
        // Moved up by whole words, every word with it.
        Op::Shl => {
            let amount = constant_operand(instruction)?;
            if amount >= u64::from(width) || amount % u64::from(WORD_BITS) != 0 {
                return None;
            }
            let shift = u32::try_from(amount).ok()? / WORD_BITS;
            let inner = patched(builder, int(0)?, depth - 1)?;
            if inner.lanes.1 + shift > words {
                return None;
            }
            let rest = builder
                .build_left_shift(inner.rest, ty.const_int(amount, false), "pv.rest")
                .ok()?;
            let words = inner
                .words
                .into_iter()
                .map(|(lane, word)| {
                    let by = lane.get_type().const_int(u64::from(shift), false);
                    Some((builder.build_int_add(lane, by, "pv.rest.lane").ok()?, word))
                })
                .collect::<Option<_>>()?;
            Some(Patched {
                rest,
                words,
                lanes: (inner.lanes.0 + shift, inner.lanes.1 + shift),
            })
        }
        // Side by side: each side's replaced words are zero in the other.
        Op::Or => {
            let (left, right) = (int(0)?, int(1)?);
            let sides = [left, right].map(|side| (side, patched(builder, side, depth - 1)));
            if sides.iter().all(|(_, patched)| patched.is_none()) {
                return None;
            }
            let mut rest = None;
            let mut replaced = Vec::new();
            let mut lanes = (words, 0);
            for (index, (side, patched)) in sides.iter().enumerate() {
                let (other, _) = sides[1 - index];
                let value = match patched {
                    Some(patched) => {
                        let (low, high) = occupied(other, PATCH_DEPTH);
                        if low < high && low < patched.lanes.1 && patched.lanes.0 < high {
                            return None;
                        }
                        replaced.extend(patched.words.iter().copied());
                        lanes = (lanes.0.min(patched.lanes.0), lanes.1.max(patched.lanes.1));
                        patched.rest
                    }
                    None => *side,
                };
                rest = Some(match rest {
                    Some(rest) => builder.build_or(rest, value, "pv.rest").ok()?,
                    None => value,
                });
            }
            Some(Patched {
                rest: rest?,
                words: replaced,
                lanes,
            })
        }
        _ => None,
    }
}

/// `value` without operations that leave it as it is: an `and` with all
/// ones, an `or` or `xor` with zero, as a chain's other words come out.
fn plain(value: IntValue<'_>) -> IntValue<'_> {
    let mut value = value;
    while let Some(instruction) = value.as_instruction() {
        use inkwell::values::InstructionOpcode as Op;
        let identity: fn(IntValue<'_>) -> bool = match instruction.get_opcode() {
            Op::And => |side| side.is_constant_int() && side == side.get_type().const_all_ones(),
            Op::Or | Op::Xor => |side| side.is_constant_int() && side.is_null(),
            _ => return value,
        };
        let sides = [0, 1].map(|index| {
            operand_value(instruction, index)
                .filter(|side| side.is_int_value())
                .map(|side| side.into_int_value())
        });
        value = match sides {
            [Some(left), Some(right)] if identity(right) => left,
            [Some(left), Some(right)] if identity(left) => right,
            _ => return value,
        };
    }
    value
}

/// Where the low `bits` bits of `value` come from: bits `offset..` of
/// another value, through slices and casts.
fn slice_of(value: IntValue<'_>, bits: u32, depth: u32) -> (IntValue<'_>, u32) {
    let value = plain(value);
    let own = (value, 0);
    let Some(instruction) = value.as_instruction().filter(|_| depth > 0) else {
        return own;
    };
    let Some(inner) = operand_value(instruction, 0).filter(|inner| inner.is_int_value()) else {
        return own;
    };
    let inner = inner.into_int_value();
    let inner_width = inner.get_type().get_bit_width();
    use inkwell::values::InstructionOpcode as Op;
    match instruction.get_opcode() {
        Op::Trunc => slice_of(inner, bits, depth - 1),
        Op::ZExt if bits <= inner_width => slice_of(inner, bits, depth - 1),
        Op::LShr => match constant_operand(instruction).and_then(|by| u32::try_from(by).ok()) {
            Some(by) if by.checked_add(bits).is_some_and(|end| end <= inner_width) => {
                let (from, offset) = slice_of(inner, bits + by, depth - 1);
                (from, offset + by)
            }
            _ => own,
        },
        _ => own,
    }
}

/// The parts of `value` side by side: each part's value, the bit of it the
/// part starts at, where the part lies in `value` and its width.
fn side_by_side<'ctx>(
    value: IntValue<'ctx>,
    at: u32,
    parts: &mut Vec<(IntValue<'ctx>, u32, u32, u32)>,
    depth: u32,
) -> Option<()> {
    let value = plain(value);
    let width = value.get_type().get_bit_width();
    let instruction = value.as_instruction().filter(|_| depth > 0);
    use inkwell::values::InstructionOpcode as Op;
    match instruction.map(|instruction| (instruction, instruction.get_opcode())) {
        Some((instruction, Op::Or)) => {
            for index in 0..2 {
                let side = operand_value(instruction, index)?.into_int_value();
                side_by_side(side, at, parts, depth - 1)?;
            }
            Some(())
        }
        Some((instruction, Op::ZExt)) => {
            let inner = operand_value(instruction, 0)?.into_int_value();
            side_by_side(inner, at, parts, depth - 1)
        }
        Some((instruction, Op::Shl)) => {
            let by = u32::try_from(constant_operand(instruction)?).ok()?;
            let inner = operand_value(instruction, 0)?.into_int_value();
            let mut shifted = Vec::new();
            side_by_side(inner, at.checked_add(by)?, &mut shifted, depth - 1)?;
            // Bits shifted past the top are gone.
            let inside = shifted
                .iter()
                .all(|(_, _, place, bits)| place + bits <= at + width);
            inside.then(|| parts.extend(shifted))
        }
        _ => {
            let (from, offset) = slice_of(value, width, PATCH_DEPTH);
            parts.push((from, offset, at, width));
            Some(())
        }
    }
}

/// `value` when it puts the slices of one value back where they were.
fn reassembled(value: IntValue<'_>) -> IntValue<'_> {
    let mut parts = Vec::new();
    let width = value.get_type().get_bit_width();
    if side_by_side(value, 0, &mut parts, PATCH_DEPTH).is_none() || parts.len() < 2 {
        return value;
    }
    let from = parts[0].0;
    parts.sort_by_key(|part| part.2);
    let mut next = 0;
    for (part, offset, at, bits) in parts {
        if part != from || offset != at || at != next {
            return value;
        }
        next = at + bits;
    }
    if next == width && from.get_type().get_bit_width() == width {
        from
    } else {
        value
    }
}

/// The block that alone leads to `block`, as a write's check for a latched
/// failure leads on to the rest of the process.
fn only_predecessor(
    block: inkwell::basic_block::BasicBlock<'_>,
) -> Option<inkwell::basic_block::BasicBlock<'_>> {
    let edge = block.get_first_use()?;
    if edge.get_next_use().is_some() {
        return None;
    }
    match edge.get_user() {
        inkwell::values::AnyValueEnum::InstructionValue(branch) => branch.get_parent(),
        _ => None,
    }
}

/// Whether the process being built has staged `value` as all of `signal`
/// already, on its one way here, with nothing else staged into it or called
/// since.
fn staged_already(builder: &Builder<'_>, signal: IntValue<'_>, value: IntValue<'_>) -> bool {
    let whole = format!("sx.process.stage.i{}", value.get_type().get_bit_width());
    let mut block = builder.get_insert_block();
    let mut instruction = block.and_then(|block| block.get_last_instruction());
    let mut blocks = PATCH_DEPTH;
    loop {
        let Some(at) = instruction else {
            // Back through the block that alone leads here.
            blocks = match blocks.checked_sub(1) {
                Some(left) => left,
                None => return false,
            };
            block = block.and_then(only_predecessor);
            instruction = block.and_then(|block| block.get_last_instruction());
            if block.is_none() {
                return false;
            }
            continue;
        };
        instruction = at.get_previous_instruction();
        if at.get_opcode() != inkwell::values::InstructionOpcode::Call {
            continue;
        }
        let callee = at
            .get_operand(at.get_num_operands() - 1)
            .and_then(|callee| match callee {
                inkwell::values::Operand::Value(callee) if callee.is_pointer_value() => callee
                    .into_pointer_value()
                    .get_name()
                    .to_str()
                    .ok()
                    .map(String::from),
                _ => None,
            });
        let Some(callee) = callee else {
            return false;
        };
        let same = callee.starts_with("sx.process.stage.")
            && operand_value(at, 0).is_some_and(|staged| staged.into_int_value() == signal);
        if callee == whole && same {
            return operand_value(at, 1).is_some_and(|staged| staged.into_int_value() == value);
        }
        let harmless = callee.starts_with("llvm.")
            || callee.starts_with("sx.process.read")
            || callee == "sx_read_word"
            || (callee.starts_with("sx.process.stage.") && !same);
        if !harmless {
            return false;
        }
    }
}

/// Stage `value`, all of `signal`, as [`stage_signal`] does. A value that
/// is another with a few words replaced stages that other and then those
/// words alone, in `pending`: an element written at a run-time position
/// costs a copy and a word, where the changed value went through the stack.
pub(super) fn stage_signal_value<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    signal: SignalId,
    value: IntValue<'ctx>,
) -> Option<()> {
    // The words are lanes as memory holds them, the low one first only on a
    // little-endian target.
    let width = value.get_type().get_bit_width();
    let by_word = module
        .get_function(&format!("sx.process.stage.word.i{width}"))
        .filter(|_| cfg!(target_endian = "little"));
    let patched = by_word.and_then(|stage| Some((stage, patched(builder, value, PATCH_DEPTH)?)));
    let Some((stage_word, patched)) = patched else {
        return stage_signal(module, builder, signal, value);
    };
    let operand = signal_operand(builder, signal);
    // Written whole first (`y = a; y[i] = v;`), it is staged already.
    let rest = reassembled(plain(patched.rest));
    if !staged_already(builder, operand, rest) {
        stage_signal(module, builder, signal, rest)?;
    }
    for (lane, word) in patched.words {
        builder
            .build_call(stage_word, &[operand.into(), lane.into(), word.into()], "")
            .ok()?;
    }
    Some(())
}
