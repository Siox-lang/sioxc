//! Bits that compute the same, as one operation on whole words.
//!
//! A gate for bit `at` of a word reads source bits at some place `bit`. Over
//! the elements of a loop those places are on a [`Line`]: `a[k]` for `y[k]` is
//! `bit = at`, a shift by one is `bit = at - 1`, a loop the other way
//! `bit = 63 - at`, one bit out of each four `bit = 4 * at`, and `en` for every
//! element `bit = 0`. Written with lines in the place of bits, the gates of
//! elements that are alike are the same gates, and each is one operation on
//! words that hold, at `at`, the bit the line gives for it.

use super::*;
use gates::Gate;

/// `den * bit = num * at + offset`, in lowest terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Line {
    word: ProcessValueId,
    slope: Slope,
    offset: i64,
}

/// How many source bits a step of the written word is: `num / den`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Slope {
    num: i64,
    den: i64,
}

impl Slope {
    const SAME: Self = Self { num: 1, den: 1 };
    /// One source bit for all.
    const NONE: Self = Self { num: 0, den: 1 };

    fn new(num: i64, den: i64) -> Self {
        let (mut a, mut b) = (num.abs(), den);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Self {
            num: num / a,
            den: den / a,
        }
    }

    fn line(self, source: Source, at: u32) -> Line {
        Line {
            word: source.word,
            slope: self,
            offset: self.den * i64::from(source.bit) - self.num * i64::from(at),
        }
    }
}

/// Where the bits of a word are for: the one for `at` is at
/// `(num * at + offset) / den`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Frame {
    slope: Slope,
    offset: i64,
    width: u32,
}

/// The bits of `root`, computed by the fewest different words, if that takes
/// fewer operations than `root` does.
pub(super) fn merge(
    arena: &mut Arena,
    root: ProcessValueId,
    (gates, bits): &(Gates<Source>, Vec<Bit>),
    width: u32,
) -> Option<ProcessValueId> {
    let mut words = Words::new(gates, bits)?;
    let cost = words.cost(arena);
    if cost >= arena.cost(root, &words.gates) {
        return None;
    }
    let whole = Frame {
        slope: Slope::SAME,
        offset: 0,
        width,
    };
    let mut result = None;
    for (bit, places) in std::mem::take(&mut words.classes) {
        if bit == Bit::ZERO {
            continue;
        }
        let mut word = words.value(arena, bit, whole);
        if places != ones(width) {
            let mask = arena.constant(&places);
            word = arena.binary(Op::And, word, mask);
        }
        result = Some(match result {
            Some(others) => arena.binary(Op::Or, others, word),
            None => word,
        });
    }
    Some(result.unwrap_or_else(|| arena.constant(&[0])))
}

struct Words {
    gates: Gates<Line>,
    /// Each different bit, with the places it is for.
    classes: Vec<(Bit, Vec<u64>)>,
    width: u32,
    made: HashMap<(Bit, Frame), ProcessValueId>,
}

impl Words {
    fn new(gates: &Gates<Source>, bits: &[Bit]) -> Option<Self> {
        let width = bits.len() as u32;
        let uses = uses(gates, bits)?;
        let lines = Lines::popular(&uses);
        let mut words = Self {
            gates: Gates::new(),
            classes: Vec::new(),
            width,
            made: HashMap::new(),
        };
        let mut class_of = HashMap::new();
        let mut known = HashMap::new();
        for (at, bit) in (0..).zip(bits) {
            let word = words.rewrite(gates, *bit, at, &lines, &mut known);
            let class = *class_of.entry(word).or_insert_with(|| {
                words
                    .classes
                    .push((word, vec![0; width.div_ceil(64) as usize]));
                words.classes.len() - 1
            });
            words.classes[class].1[at as usize / 64] |= 1 << (at % 64);
        }
        Some(words)
    }

    /// The gate for bit `at`, reading lines.
    fn rewrite(
        &mut self,
        gates: &Gates<Source>,
        bit: Bit,
        at: u32,
        lines: &Lines,
        known: &mut HashMap<(usize, u32), Bit>,
    ) -> Bit {
        let index = bit.gate();
        if let Some(word) = known.get(&(index, at)) {
            return word.inverted_by(bit);
        }
        let word = match gates.all[index] {
            Gate::Zero => Bit::ZERO,
            Gate::Leaf(source) => self.gates.leaf(lines.through(source, at)),
            Gate::And(left, right) => {
                let left = self.rewrite(gates, left, at, lines, known);
                let right = self.rewrite(gates, right, at, lines, known);
                self.gates.and(left, right)
            }
            Gate::Xor(left, right) => {
                let left = self.rewrite(gates, left, at, lines, known);
                let right = self.rewrite(gates, right, at, lines, known);
                self.gates.xor(left, right)
            }
        };
        known.insert((index, at), word);
        word.inverted_by(bit)
    }

    /// The frame all of a gate's lines move in, if it is not that of the
    /// result; `Err` if any frame will do.
    fn frame(&self, arena: &Arena, gate: usize) -> Result<Option<Frame>, ()> {
        match self.gates.all[gate] {
            Gate::Zero => Err(()),
            Gate::Leaf(Line { slope, .. }) if slope == Slope::NONE => Err(()),
            Gate::Leaf(Line { slope, .. }) if slope == Slope::SAME => Ok(None),
            Gate::Leaf(line) => Ok(Some(Frame {
                slope: line.slope,
                offset: line.offset,
                width: arena.width(line.word).expect("a source has a width"),
            })),
            Gate::And(left, right) | Gate::Xor(left, right) => {
                match [left, right].map(|bit| self.frame(arena, bit.gate())) {
                    [Err(()), frame] | [frame, Err(())] => frame,
                    [Ok(Some(left)), Ok(Some(right))]
                        if left.slope == right.slope
                            && (left.offset - right.offset) % left.slope.den == 0 =>
                    {
                        Ok(Some(left))
                    }
                    _ => Ok(None),
                }
            }
        }
    }

    /// A word that holds `bit` for each place it is right for, and anything
    /// elsewhere.
    fn value(&mut self, arena: &mut Arena, bit: Bit, frame: Frame) -> ProcessValueId {
        if let Some(value) = self.made.get(&(bit, frame)) {
            return *value;
        }
        let gate = self.gates.all[bit.gate()];
        let moved = match self.frame(arena, bit.gate()) {
            Ok(Some(own)) if frame.slope == Slope::SAME => Some(own),
            _ => None,
        };
        let value = match (moved, gate) {
            (Some(own), _) => {
                let value = self.value(arena, bit, own);
                moved_to(arena, value, own, frame.width)
            }
            // `!(!a & !b)` is one operation, `a | b`.
            (None, Gate::And(left, right))
                if bit.inverted() && left.inverted() && right.inverted() =>
            {
                let left = self.value(arena, left.not(), frame);
                let right = self.value(arena, right.not(), frame);
                arena.binary(Op::Or, left, right)
            }
            _ if bit.inverted() => {
                let value = self.value(arena, bit.not(), frame);
                let ones = arena.constant(&ones(frame.width));
                arena.binary(Op::Xor, value, ones)
            }
            (None, Gate::Zero) => arena.constant(&[0]),
            (None, Gate::Leaf(line)) if line.slope == Slope::NONE => {
                let condition = arena.slice(line.word, line.offset as u32, 1);
                let then_value = arena.constant(&ones(frame.width));
                let else_value = arena.constant(&[0]);
                let kind = Kind::Select {
                    condition,
                    then_value,
                    else_value,
                };
                arena.push(kind, frame.width)
            }
            (None, Gate::Leaf(line)) => {
                let by = (line.offset - frame.offset) / frame.slope.den;
                match u32::try_from(by) {
                    Ok(by) => arena.slice(line.word, by, frame.width),
                    Err(_) => {
                        let by = by.unsigned_abs() as u32;
                        let kept = arena.slice(line.word, 0, frame.width - by);
                        arena.shl(kept, by)
                    }
                }
            }
            (None, Gate::And(left, right) | Gate::Xor(left, right)) => {
                let operation = match gate {
                    Gate::And(..) => Op::And,
                    _ => Op::Xor,
                };
                let left = self.value(arena, left, frame);
                let right = self.value(arena, right, frame);
                arena.binary(operation, left, right)
            }
        };
        self.made.insert((bit, frame), value);
        value
    }

    /// About how many instructions the words take, 64 bits at a time.
    fn cost(&self, arena: &Arena) -> usize {
        // Only the words with a bit someone asks for are computed.
        let mut asked = vec![0_u64; self.gates.all.len()];
        let part = self.width.div_ceil(64).div_ceil(64) as usize;
        let mut cost = 0;
        for (bit, places) in &self.classes {
            let words = (places.chunks(part).enumerate())
                .filter(|(_, places)| places.iter().any(|word| *word != 0))
                .fold(0, |words, (at, _)| words | 1 << at);
            asked[bit.gate()] |= words;
            if self.classes.len() > 1 && *bit != Bit::ZERO {
                cost += 2 * words.count_ones() as usize;
            }
        }
        let frames: Vec<_> = (0..self.gates.all.len())
            .map(|gate| self.frame(arena, gate).ok().flatten())
            .collect();
        let mut entered = HashSet::new();
        for gate in (0..self.gates.all.len()).rev() {
            let words = asked[gate].count_ones() as usize;
            if words == 0 {
                continue;
            }
            cost += match self.gates.all[gate] {
                Gate::Zero => 0,
                Gate::Leaf(line) if line.slope == Slope::NONE => 1 + words,
                Gate::Leaf(line) if line.slope == Slope::SAME => match line.offset % 64 {
                    0 => 0,
                    _ if arena.width(line.word) <= Some(64) => 1,
                    _ => 3 * words,
                },
                Gate::Leaf(_) => words,
                Gate::And(left, right) | Gate::Xor(left, right) => {
                    for operand in [left.gate(), right.gate()] {
                        asked[operand] |= asked[gate];
                        if frames[gate].is_none() {
                            if let Some(frame) = frames[operand] {
                                entered.insert((operand, frame));
                            }
                        }
                    }
                    words
                }
            } * part;
        }
        for (bit, _) in &self.classes {
            if let Some(frame) = frames[bit.gate()] {
                entered.insert((bit.gate(), frame));
            }
        }
        // A line through another place of the same element is the same move.
        let moves: HashSet<_> = entered
            .into_iter()
            .map(|(gate, frame)| match self.gates.all[gate] {
                Gate::Leaf(line) => (line.word.0 as usize, true, frame.slope, {
                    line.offset.rem_euclid(frame.slope.num.abs())
                }),
                _ => (gate, false, frame.slope, 0),
            })
            .collect();
        for (_, _, slope, _) in moves {
            let elements = i64::from(self.width) / slope.den;
            let steps = 64 - elements.leading_zeros() as i64;
            let widest = elements * slope.den.max(slope.num.abs());
            let turned = 1 + i64::from(slope.num < 0 && slope.num.abs() != slope.den);
            cost += (4 * steps * turned * ((widest + 63) / 64)) as usize;
        }
        cost
    }
}

/// The source bits each bit depends on, in the order its gates read them.
fn uses(gates: &Gates<Source>, bits: &[Bit]) -> Option<Vec<Vec<Source>>> {
    let mut seen = vec![u32::MAX; gates.all.len()];
    // Elements that each depend on all before are not alike, and take long.
    let mut fuel = 4096 + 256 * bits.len();
    let mut uses = Vec::with_capacity(bits.len());
    for (at, bit) in (0..).zip(bits) {
        let mut pending = vec![bit.gate()];
        let mut sources = Vec::new();
        while let Some(gate) = pending.pop() {
            if std::mem::replace(&mut seen[gate], at) == at {
                continue;
            }
            fuel = fuel.checked_sub(1)?;
            match gates.all[gate] {
                Gate::Zero => {}
                Gate::Leaf(source) => sources.push(source),
                Gate::And(left, right) | Gate::Xor(left, right) => {
                    pending.extend([right.gate(), left.gate()]);
                }
            }
        }
        uses.push(sources);
    }
    Some(uses)
}

/// The lines that bits are read along.
struct Lines {
    slopes: Vec<Slope>,
    /// How many uses are on each.
    uses: HashMap<Line, u32>,
}

impl Lines {
    /// Lines of other slopes than the usual two only if a bit is alone on
    /// those.
    fn popular(uses: &[Vec<Source>]) -> Self {
        let mut lines = Self {
            slopes: Vec::new(),
            uses: HashMap::new(),
        };
        lines.add(Slope::SAME, uses);
        lines.add(Slope::NONE, uses);
        let alone = (0..).zip(uses).any(|(at, sources)| {
            let mut lines_of = sources.iter().map(|source| lines.through(*source, at));
            lines_of.any(|line| lines.uses[&line] == 1)
        });
        if alone {
            for slope in slopes(uses) {
                lines.add(slope, uses);
            }
        }
        lines
    }

    fn add(&mut self, slope: Slope, uses: &[Vec<Source>]) {
        for (at, sources) in (0..).zip(uses) {
            for source in sources {
                *self.uses.entry(slope.line(*source, at)).or_insert(0) += 1;
            }
        }
        self.slopes.push(slope);
    }

    /// The line through a use that most others are on.
    fn through(&self, source: Source, at: u32) -> Line {
        let lines = self.slopes.iter().map(|slope| slope.line(source, at));
        // The first of equals, so from the last on.
        lines
            .rev()
            .max_by_key(|line| self.uses[line])
            .expect("there are always two slopes")
    }
}

/// The slopes between the same use of different places, most seen first.
fn slopes(uses: &[Vec<Source>]) -> Vec<Slope> {
    let mut slopes: Vec<(Slope, u32)> = Vec::new();
    for (at, sources) in uses.iter().enumerate().take(64) {
        for step in (0..7).map(|power| 1 << power) {
            let Some(others) = uses.get(at + step) else {
                break;
            };
            let words = sources.iter().map(|source| source.word);
            if !words.eq(others.iter().map(|source| source.word)) {
                continue;
            }
            for (this, that) in sources.iter().zip(others) {
                let by = i64::from(that.bit) - i64::from(this.bit);
                let slope = Slope::new(by, step as i64);
                if slope == Slope::SAME || slope == Slope::NONE {
                    continue;
                }
                match slopes.iter_mut().find(|(known, _)| *known == slope) {
                    Some((_, seen)) => *seen += 1,
                    None => slopes.push((slope, 1)),
                }
            }
        }
    }
    slopes.sort_by_key(|(_, seen)| std::cmp::Reverse(*seen));
    slopes.truncate(4);
    slopes.into_iter().map(|(slope, _)| slope).collect()
}

/// `value`, whose bits lie in `frame`, with each moved to its place in a word
/// of `width` bits.
fn moved_to(arena: &mut Arena, value: ProcessValueId, frame: Frame, width: u32) -> ProcessValueId {
    let Slope { num, den } = frame.slope;
    let places: Vec<(u32, u32)> = (0..width)
        .filter_map(|at| {
            let bit = num * i64::from(at) + frame.offset;
            let bit = (bit % den == 0).then_some(bit / den)?;
            let bit = u32::try_from(bit).ok().filter(|bit| *bit < frame.width)?;
            Some((at, bit))
        })
        .collect();
    let (Some((first, bit)), Some((_, last))) = (places.first(), places.last()) else {
        return arena.constant(&[0]);
    };
    let count = places.len() as u32;
    let (from, to) = (num.unsigned_abs() as u32, den as u32);
    let mut word = arena.slice(value, *bit.min(last), from * (count - 1) + 1);
    if from > 1 {
        let mask = arena.constant(&mask((0..count).map(|element| from * element)));
        word = arena.binary(Op::And, word, mask);
    }
    // Turn the order around where the elements are closest.
    if from > to {
        word = spaced(arena, word, count, from, to);
    }
    if num < 0 {
        word = turned(arena, word, count, from.min(to));
    }
    if from < to {
        word = spaced(arena, word, count, from, to);
    }
    arena.shl(word, *first)
}

/// Elements `from` bits apart, put `to` bits apart: each power of two of the
/// difference at once, for the elements that have it to go.
fn spaced(
    arena: &mut Arena,
    mut word: ProcessValueId,
    count: u32,
    from: u32,
    to: u32,
) -> ProcessValueId {
    let powers = (0..u32::BITS - (count - 1).leading_zeros()).map(|power| 1 << power);
    let mut powers: Vec<u32> = powers.collect();
    if to > from {
        // Outermost first, so that nothing is moved onto another.
        powers.reverse();
    }
    let mut places: Vec<u32> = (0..count).map(|element| from * element).collect();
    for power in powers {
        let next: Vec<_> = (0..count)
            .zip(&places)
            .map(|(element, place)| place + to * (element & power) - from * (element & power))
            .collect();
        word = moved(arena, word, &places, &next);
        places = next;
    }
    word
}

/// Elements `apart` bits apart in the opposite order.
fn turned(arena: &mut Arena, mut word: ProcessValueId, count: u32, apart: u32) -> ProcessValueId {
    let powers = u32::BITS - (count - 1).leading_zeros();
    let mut places: Vec<u32> = (0..count).map(|element| apart * element).collect();
    for power in (0..powers).rev() {
        let next: Vec<_> = places
            .iter()
            .map(|place| ((place / apart) ^ (1 << power)) * apart)
            .collect();
        word = moved(arena, word, &places, &next);
        places = next;
    }
    let unused = (1 << powers) - count;
    arena.slice(word, unused * apart, (count - 1) * apart + 1)
}

/// The bits at `from`, the only ones set in `word`, moved to `to`.
fn moved(arena: &mut Arena, word: ProcessValueId, from: &[u32], to: &[u32]) -> ProcessValueId {
    let mut ways: Vec<i64> = Vec::new();
    for (from, to) in from.iter().zip(to) {
        let way = i64::from(*to) - i64::from(*from);
        if !ways.contains(&way) {
            ways.push(way);
        }
    }
    ways.sort_unstable();
    let shifted = |arena: &mut Arena, word, way: i64| {
        let by = way.unsigned_abs() as u32;
        if way < 0 {
            arena.slice(word, by, u32::MAX)
        } else {
            arena.shl(word, by)
        }
    };
    let set: HashSet<i64> = from.iter().map(|place| i64::from(*place)).collect();
    // One mask will do if no bit that stays or moves lands on another.
    let apart = from.iter().zip(to).all(|(from, to)| {
        let (from, to) = (i64::from(*from), i64::from(*to));
        ways.iter()
            .all(|way| to - way == from || !set.contains(&(to - way)))
    });
    let mut result = None;
    for way in ways {
        let part = if apart {
            shifted(arena, word, way)
        } else {
            let these = from
                .iter()
                .zip(to)
                .filter(|(from, to)| i64::from(**to) - i64::from(**from) == way);
            let mask = arena.constant(&mask(these.map(|(from, _)| *from)));
            let part = arena.binary(Op::And, word, mask);
            shifted(arena, part, way)
        };
        result = Some(match result {
            Some(others) => arena.binary(Op::Or, others, part),
            None => part,
        });
    }
    let result = result.expect("there are elements to move");
    if !apart {
        return result;
    }
    let mask = arena.constant(&mask(to.iter().copied()));
    arena.binary(Op::And, result, mask)
}

fn mask(places: impl Iterator<Item = u32>) -> Vec<u64> {
    let mut words = vec![0];
    for at in places {
        let word = at as usize / 64;
        if word >= words.len() {
            words.resize(word + 1, 0);
        }
        words[word] |= 1 << (at % 64);
    }
    words
}

fn ones(width: u32) -> Vec<u64> {
    mask(0..width)
}

impl Arena<'_> {
    fn binary(
        &mut self,
        operation: Op,
        left: ProcessValueId,
        right: ProcessValueId,
    ) -> ProcessValueId {
        let width = self.width(left).max(self.width(right));
        let kind = Kind::Binary {
            operation,
            left,
            right,
        };
        self.push(kind, width.expect("an added value has a width"))
    }

    /// `width` bits of a value, or as many as it has.
    fn slice(&mut self, base: ProcessValueId, low: u32, width: u32) -> ProcessValueId {
        let own = self.width(base).expect("a source has a width");
        let width = width.min(own.saturating_sub(low));
        if width == own {
            return base;
        }
        if width == 0 {
            return self.constant(&[0]);
        }
        let high = low + width - 1;
        self.push(Kind::BitSlice { base, high, low }, width)
    }

    /// A value, moved up; as much wider.
    fn shl(&mut self, left: ProcessValueId, by: u32) -> ProcessValueId {
        if by == 0 {
            return left;
        }
        let own = self.width(left).expect("an added value has a width");
        let right = self.constant(&[u64::from(by)]);
        let kind = Kind::Binary {
            operation: Op::Shl,
            left,
            right,
        };
        self.push(kind, own + by)
    }

    /// About how many instructions a value takes, from the words `gates` reads.
    fn cost(&self, root: ProcessValueId, gates: &Gates<Line>) -> usize {
        let mut seen: HashSet<_> = gates
            .all
            .iter()
            .filter_map(|gate| match gate {
                Gate::Leaf(line) => Some(line.word),
                _ => None,
            })
            .collect();
        let mut pending = vec![root];
        let mut cost = 0;
        while let Some(id) = pending.pop() {
            let id = self.same(id);
            if !seen.insert(id) {
                continue;
            }
            for_each_process_value_dependency(self.kind(id), |operand| pending.push(operand));
            let words = self.width(id).unwrap_or(64).div_ceil(64) as usize;
            cost += match self.kind(id) {
                Kind::BitSlice { low: 0, .. }
                | Kind::Number(_)
                | Kind::Signal { .. }
                | Kind::InlineCall { .. }
                | Kind::RawResize { .. } => 0,
                Kind::BitSlice { .. } => 1,
                Kind::Binary {
                    operation: Op::Shl | Op::Shr,
                    ..
                } => 1,
                _ => words,
            };
        }
        cost
    }
}
