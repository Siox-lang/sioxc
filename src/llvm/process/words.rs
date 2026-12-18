//! Wide values a 64-bit word at a time (step 5 of
//! `docs/proposals/packed-storage.md`).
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
        signal: SignalId,
        width: u32,
        first: u32,
        count: u32,
    },
    /// The lanes of a value.
    Lanes(inkwell::values::VectorValue<'ctx>),
}

impl<'ctx> Words<'ctx> {
    /// The words of `value`.
    pub(super) fn of(builder: &Builder<'ctx>, value: IntValue<'ctx>) -> Option<Self> {
        Some(Self::Lanes(lanes(builder, value)?))
    }

    fn count(&self) -> u32 {
        match self {
            Self::Signal { count, .. } => *count,
            Self::Lanes(lanes) => lanes.get_type().get_size(),
        }
    }

    /// The words `bits` bits from `low` on, when `low` starts a word.
    pub(super) fn narrow(&self, low: u32, bits: u32) -> Option<Self> {
        let Self::Signal {
            read,
            part,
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
                signal,
                width,
                first: first + skip,
                count: words,
            },
        )
    }

    /// Word `index`, an `i32` below [`Self::count`].
    fn word(&self, builder: &Builder<'ctx>, index: IntValue<'ctx>) -> Option<IntValue<'ctx>> {
        match *self {
            Self::Signal {
                read,
                part,
                signal,
                width,
                first,
                count,
            } => {
                let i32 = index.get_type();
                let signal = i32.const_int(u64::from(signal.0), false);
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
        }
    }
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

/// `base` with its bits `offset..offset + width` replaced by `part`, as
/// [`insert_dynamic_region`] does, changing only the word that holds them and,
/// when they can straddle, the next. `offset` lies inside `base`.
pub(super) fn write_window<'ctx>(
    builder: &Builder<'ctx>,
    base: IntValue<'ctx>,
    part: IntValue<'ctx>,
    offset: IntValue<'ctx>,
    width: u32,
    straddle: bool,
) -> Option<IntValue<'ctx>> {
    let i64 = base.get_type().get_context().i64_type();
    let total = base.get_type().get_bit_width();
    let ones = low_ones(i64, width);
    let part = fit(builder, part, WORD_BITS)?;
    let part = builder.build_and(part, ones, "pv.word.part").ok()?;
    let offset = fit(builder, offset, WORD_BITS)?;
    let (index, bit) = position(builder, offset)?;
    let original = lanes(builder, base)?;
    let words = Words::Lanes(original);
    let count = words.count();
    let mut lanes = original;
    let changed = |word: IntValue<'ctx>, mask: IntValue<'ctx>, placed: IntValue<'ctx>| {
        let keep = builder.build_not(mask, "pv.word.keep").ok()?;
        let kept = builder.build_and(word, keep, "pv.word.kept").ok()?;
        builder.build_or(kept, placed, "pv.word.changed").ok()
    };
    if straddle {
        // Placed first: past the last word this is the low word again, and
        // the low word's own change below replaces it.
        let (next, _) = next_word(builder, index, count)?;
        let mask = carried_up(builder, ones, bit)?;
        let placed = carried_up(builder, part, bit)?;
        let word = changed(words.word(builder, next)?, mask, placed)?;
        let lane = lane(builder, next, count)?;
        lanes = builder
            .build_insert_element(lanes, word, lane, "pv.word.insert")
            .ok()?;
    }
    let mask = builder.build_left_shift(ones, bit, "pv.word.mask").ok()?;
    let placed = builder.build_left_shift(part, bit, "pv.word.place").ok()?;
    let word = changed(words.word(builder, index)?, mask, placed)?;
    let lane = lane(builder, index, count)?;
    lanes = builder
        .build_insert_element(lanes, word, lane, "pv.word.insert")
        .ok()?;
    from_lanes(builder, lanes, total)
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
            let (read, part) = match state {
                ProcessSignalState::Current => ("sx_read_word", "sx.process.read.part"),
                ProcessSignalState::Old => ("sx.process.read.old", "sx.process.read.part.old"),
                ProcessSignalState::Event => return None,
            };
            (design.signal_width(*signal)? == width).then_some(Words::Signal {
                read: module.get_function(read)?,
                part: module.get_function(part),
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
        read, part, signal, ..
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
    design.process_ir.call_of(id).is_some()
        || match value.kind {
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
            && !cache.parameters.contains_key(&id)
            && design.process_ir.call_of(id).is_none();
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
        || design.process_ir.call_of(id).is_some()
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
            cache.emitted.insert(cache.key(id, active, None), value);
        }
        operands.push(combined);
    }
    let [part] = operands.as_slice() else {
        return None;
    };
    let value = whole(builder, *part, &placements, shape)?;
    cache.emitted.insert(cache.key(root, active, None), value);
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
