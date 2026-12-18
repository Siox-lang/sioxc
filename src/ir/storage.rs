//! How the backend stores an enum: the field an element takes and the code
//! each variant has in it.
//!
//! A field is 1, 2, 4, 8, ... bits wide, the smallest that holds every code,
//! so fields side by side fill a register and none straddles two. A code is
//! the compiler's own choice. The number the source gives a variant is read
//! back only where the source asks for it (`integer(x)`); everything else
//! names variants, which the lowering turns into codes.

use std::collections::{BTreeMap, HashMap};

use super::design::LogicEncoding;
use super::layout::{LayoutKind, SourceLayout};

/// The bits a field takes that holds values of `bits` bits.
pub(crate) fn field_bits(bits: u32) -> u32 {
    bits.max(1).next_power_of_two()
}

/// The widest field whose array is one packed signal. Wider elements are
/// signals of their own.
pub(crate) const WIDEST_PACKED_FIELD: u32 = 64;

/// The bits of a logic element's code.
pub const CODE_BITS: u32 = 4;

/// Whether a companion has the bits of its elements' codes grouped: those that
/// are not in the value plane, a group for each, one bit per element. Otherwise
/// it has a field of [`CODE_BITS`] per element, which says nothing of a `'0'`
/// or `'1'` but that the value plane has it.
pub const GROUPED: bool = true;

/// Whether the value plane of elements none of which is unknown is the number
/// they count as: grouped, it has the value of a binary code and the lowest bit
/// of any other, which every code but an unknown one has to be its value.
pub(crate) fn known_planes_count(encoding: &LogicEncoding) -> bool {
    let counts = |(code, bit): (&u64, &bool)| {
        let plane = match encoding.binary.contains(code) || !GROUPED {
            true => *bit,
            false => code & 1 == 1,
        };
        encoding.unknown.contains(code) || plane == *bit
    };
    encoding.value_bits.iter().all(counts)
}

/// The groups a companion is in, one after another.
pub const GROUPS: u32 = if GROUPED { CODE_BITS - 1 } else { 1 };

/// The bits each element has in a group.
pub const GROUP_BITS: u32 = if GROUPED { 1 } else { CODE_BITS };

/// The groups of a companion and the value plane before them: every bit of
/// every code, as lowering has a value's companion until it is stored. Not
/// grouped, that is the companion alone.
pub(crate) const CODE_GROUPS: u32 = if GROUPED { CODE_BITS } else { 1 };

/// Bits of a companion that stay together when elements move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompanionPart {
    /// The lowest one's place in the companion of the whole value.
    pub whole: u32,
    /// Its place in the companion of the elements alone.
    pub alone: u32,
    pub width: u32,
}

/// The width of a companion of `elements`.
pub fn companion_width(elements: u32) -> Option<u32> {
    elements.checked_mul(GROUPS * GROUP_BITS)
}

/// Where the companion of `total` elements has what belongs to the `width`
/// elements from `offset` on: all there is to read or write for a slice, an
/// element, or a field of a struct.
pub fn companion_parts(
    total: u32,
    offset: u32,
    width: u32,
) -> impl DoubleEndedIterator<Item = CompanionPart> + Clone {
    group_parts(GROUPS, total, offset, width)
}

/// [`companion_parts`] of a value that has `groups` of them.
pub(crate) fn group_parts(
    groups: u32,
    total: u32,
    offset: u32,
    width: u32,
) -> impl DoubleEndedIterator<Item = CompanionPart> + Clone {
    parts((groups, GROUP_BITS), total, offset, width)
}

fn parts(
    (groups, bits): (u32, u32),
    total: u32,
    offset: u32,
    width: u32,
) -> impl DoubleEndedIterator<Item = CompanionPart> + Clone {
    (0..groups).map(move |group| CompanionPart {
        whole: (group * total + offset) * bits,
        alone: group * width * bits,
        width: width * bits,
    })
}

/// The words that have ones where a value of `groups` has what belongs to the
/// `width` elements from `offset` on, of `total`.
pub(crate) fn group_mask(groups: u32, total: u32, offset: u32, width: u32) -> Vec<u64> {
    let bits = (groups * GROUP_BITS) as usize * total as usize;
    let mut words = vec![0u64; bits.div_ceil(64).max(1)];
    for part in group_parts(groups, total, offset, width) {
        for bit in part.whole..part.whole + part.width {
            words[bit as usize / 64] |= 1 << (bit % 64);
        }
    }
    words
}

/// The words of the companion that holds `codes`, the first at the lowest bit.
/// A binary code is zero in it: the value plane has those.
pub fn companion_words(codes: &[u64], binary: &[u64]) -> Vec<u64> {
    words_of(GROUPED, codes, binary)
}

/// The words of every bit of `codes`: the value plane and then the companion
/// when they are grouped, else the companion.
pub(crate) fn code_words(codes: &[u64], binary: &[u64]) -> Vec<u64> {
    match GROUPED {
        true => layout_words((CODE_BITS, 1), 0, codes),
        false => companion_words(codes, binary),
    }
}

fn words_of(grouped: bool, codes: &[u64], binary: &[u64]) -> Vec<u64> {
    let known = |code: &u64| if binary.contains(code) { 0 } else { *code };
    let codes: Vec<u64> = codes.iter().map(known).collect();
    // The value plane has the lowest bit of a grouped code.
    match grouped {
        true => layout_words((CODE_BITS - 1, 1), 1, &codes),
        false => layout_words((1, CODE_BITS), 0, &codes),
    }
}

/// The words of `codes` without their lowest `skipped` bits, in groups.
fn layout_words(layout: (u32, u32), skipped: u32, codes: &[u64]) -> Vec<u64> {
    let total = codes.len() as u32;
    let bits = total as usize * (layout.0 * layout.1) as usize;
    let mut words = vec![0; bits.div_ceil(64).max(1)];
    for (element, code) in (0..).zip(codes) {
        let mut left = code >> skipped;
        for part in parts(layout, total, element, 1) {
            let mask = (1 << part.width) - 1;
            words[part.whole as usize / 64] |= (left & mask) << (part.whole % 64);
            left >>= part.width;
        }
    }
    words
}

/// Whether arrays of vectors are packed signals, each element in a field.
pub const PACKED_VECTORS: bool = true;

/// Whether arrays of structs are packed signals, each element in a field.
pub const PACKED_STRUCTS: bool = true;

/// Whether a vector of elements of `encoding` keeps codes beyond its value
/// plane: whether they can be more than the two binary values.
pub fn holds_codes(encoding: &LogicEncoding) -> bool {
    encoding.value_bits.len() > encoding.binary.len()
}

/// [`holds_codes`] of the enums in `encodings`, by name.
pub fn codes_held(encodings: &HashMap<String, LogicEncoding>) -> impl Fn(&str) -> bool + '_ {
    move |name| encodings.get(name).is_some_and(holds_codes)
}

/// A vector or scalar inside an element of an array that is stored in fields:
/// the element itself, or a field of a struct element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredLeaf {
    /// Its path from the element: empty for the element itself, `.x` for a
    /// field of it.
    pub path: String,
    /// Its own layout.
    pub layout: SourceLayout,
    /// Its lowest bit in the field.
    pub offset: u32,
    /// The bits of its value: the value plane of a vector.
    pub value: u32,
    /// Whether its companion follows the value plane: the codes of a vector of
    /// an enum that [`holds_codes`], grouped, lowest group first.
    pub codes: bool,
}

impl StoredLeaf {
    /// The bits it takes in the field.
    pub fn bits(&self) -> u32 {
        match self.codes {
            true => self.value + companion_width(self.value).unwrap_or(0),
            false => self.value,
        }
    }
}

/// The leaves of a value of `layout` stored as an element of an array, side by
/// side from the lowest bit: a vector its value plane and then, if its enum
/// `holds_codes`, its companion; a struct its fields' leaves, the first
/// declared lowest; an enum its code, a number and an array in one signal
/// their bits. `None` where a part cannot be stored so: a handle, a payload
/// enum, an array of separate signals.
pub fn stored_leaves(
    layout: &SourceLayout,
    holds_codes: &dyn Fn(&str) -> bool,
) -> Option<Vec<StoredLeaf>> {
    let mut leaves = Vec::new();
    let mut offset = 0;
    push_leaves(layout, "", holds_codes, &mut offset, &mut leaves)?;
    Some(leaves)
}

fn push_leaves(
    layout: &SourceLayout,
    path: &str,
    holds_codes: &dyn Fn(&str) -> bool,
    offset: &mut u32,
    leaves: &mut Vec<StoredLeaf>,
) -> Option<()> {
    let leaf = |value: u32, codes: bool| StoredLeaf {
        path: path.to_owned(),
        layout: layout.clone(),
        offset: *offset,
        value,
        codes,
    };
    let leaf = match &layout.kind {
        LayoutKind::Scalar { width, .. } if *width != 0 => leaf(*width, false),
        LayoutKind::Packed {
            width,
            family,
            element_enum,
            ..
        } if *width != 0 => {
            let codes = !family.is_empty() && element_enum.as_deref().is_some_and(holds_codes);
            leaf(*width, codes)
        }
        LayoutKind::Struct { fields, .. } if !layout.is_overlay() && !fields.is_empty() => {
            for field in fields {
                let path = format!("{path}.{}", field.name);
                push_leaves(&field.layout, &path, holds_codes, offset, leaves)?;
            }
            return Some(());
        }
        _ => return None,
    };
    *offset = offset.checked_add(leaf.bits())?;
    leaves.push(leaf);
    Some(())
}

/// The field an element of `bits` bits takes: the smallest power of two up to
/// [`WIDEST_PACKED_FIELD`], whole 64-bit words above, so that none straddles a
/// register.
pub fn element_field(bits: u32) -> Option<u32> {
    match bits {
        0 => None,
        1..=WIDEST_PACKED_FIELD => Some(field_bits(bits)),
        _ => bits.checked_next_multiple_of(64),
    }
}

/// The field an element of `layout` takes in an array that is one signal, if
/// it is a vector or a struct that can be stored so.
pub fn composite_field(layout: &SourceLayout, holds_codes: &dyn Fn(&str) -> bool) -> Option<u32> {
    let composite = match &layout.kind {
        LayoutKind::Packed { family, .. } => PACKED_VECTORS && !family.is_empty(),
        LayoutKind::Struct { .. } => PACKED_STRUCTS && !kept_apart(layout),
        _ => false,
    };
    if !composite {
        return None;
    }
    let leaves = stored_leaves(layout, holds_codes)?;
    element_field(leaves.iter().map(StoredLeaf::bits).sum())
}

/// Whether the leaves of `layout`, or of a struct in it, stay signals of
/// their own: a view or a direction gives each its own direction, and a
/// labelled generate's record (`Entity#label`, `syntax::generate`) is a scope
/// whose signals its iterations' processes drive, not a value.
fn kept_apart(layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Struct { name, view, fields } => {
            name.contains('#')
                || view.is_some()
                || (fields.iter())
                    .any(|field| field.direction.is_some() || kept_apart(&field.layout))
        }
        LayoutKind::Array { element, .. } => kept_apart(element),
        _ => false,
    }
}

/// Where each bit of a value of `layout`, an array of vectors or structs,
/// goes as it is stored, from that value as a file holds it: its elements'
/// value bits side by side, the first lowest. `(from, to, width)` triples;
/// `None` for any other layout.
pub fn file_segments(
    layout: &SourceLayout,
    holds_codes: &dyn Fn(&str) -> bool,
) -> Option<Vec<u32>> {
    let element = layout.composite_element()?;
    let field = layout.field();
    let count = u32::try_from(layout.bit_width()?)
        .ok()?
        .checked_div(field)?;
    let leaves = stored_leaves(element, holds_codes)?;
    let bits: u32 = leaves.iter().map(|leaf| leaf.value).sum();
    let mut segments = Vec::new();
    for k in 0..count {
        // The left element is the highest field.
        let position = count - 1 - k;
        let mut from = k.checked_mul(bits)?;
        for leaf in &leaves {
            segments.extend([from, position * field + leaf.offset, leaf.value]);
            from = from.checked_add(leaf.value)?;
        }
    }
    Some(segments)
}

/// The bits `value` needs.
pub(crate) fn bits_for(value: u64) -> u32 {
    (u64::BITS - value.leading_zeros()).max(1)
}

/// Each variant's code by its source number, for a logic enum of up to 16
/// values that has unknown ones. `None` leaves it to [`counted_codes`].
///
/// The two binary values are 0 and 1, so a vector of them is its own bits
/// spread out. The field's top bit is set on the unknown values only, so one
/// mask finds them all. The low bit is the value of a known one; of an unknown
/// one it tells apart the two kinds that std's operators do (`'U'`, and the
/// rest, which act alike). The bits between tell apart what is then left.
pub(crate) fn logic_codes(encoding: &LogicEncoding) -> Option<BTreeMap<u64, u64>> {
    let count = encoding.value_bits.len();
    if encoding.unknown.is_empty() || count > 16 {
        return None;
    }
    let top = 1u64 << (field_bits(bits_for(count as u64 - 1)) - 1);
    let number = |bit| encoding.binary_value(bit);
    let mut numbers: Vec<u64> = encoding.value_bits.keys().copied().collect();
    // The binary values and the unknown that operations give come first of
    // their kinds, then source order.
    let first = [number(false)?, number(true)?, encoding.canonical_unknown()?];
    numbers.sort_by_key(|number| (!first.contains(number), *number));

    let mut codes = BTreeMap::new();
    let mut left_over = Vec::new();
    // The first of each kind, and how many it has so far.
    let mut kinds: Vec<(u64, u64)> = Vec::new();
    let mut known = [0u64; 2];
    for &number in &numbers {
        let (base, kind, member, end) = if encoding.unknown.contains(&number) {
            let kind = kinds
                .iter()
                .position(|(first, _)| act_alike(encoding, *first, number))
                .unwrap_or_else(|| {
                    kinds.push((number, 0));
                    kinds.len() - 1
                });
            let member = &mut kinds[kind].1;
            *member += 1;
            (top, kind as u64, *member - 1, 2 * top)
        } else {
            let bit = encoding.value_bits[&number];
            let member = &mut known[usize::from(bit)];
            *member += 1;
            (0, u64::from(bit), *member - 1, top)
        };
        let code = base + 2 * member + kind;
        if kind < 2 && code < end {
            codes.insert(number, code);
        } else {
            left_over.push(number);
        }
    }
    for number in left_over {
        let free = |code: &u64| !codes.values().any(|taken| taken == code);
        let half = if encoding.unknown.contains(&number) {
            top
        } else {
            0
        };
        let code = (half..2 * top).chain(0..half).find(free)?;
        codes.insert(number, code);
    }
    Some(codes)
}

/// Each variant's code by its source number: 0, 1, 2, ... in the order of the
/// numbers. So an enum takes the bits its count of values needs, whatever the
/// numbers are, and one numbered from 0 without gaps keeps them.
pub(crate) fn counted_codes(numbers: impl IntoIterator<Item = u64>) -> BTreeMap<u64, u64> {
    let mut numbers: Vec<u64> = numbers.into_iter().collect();
    // Negative ones are the high half of `u64`.
    numbers.sort_unstable_by_key(|&number| number as i64);
    numbers.dedup();
    numbers.into_iter().zip(0..).collect()
}

/// Whether every operator treats two values as one operand. Resolution does
/// not count: it tells apart values that no expression does.
fn act_alike(encoding: &LogicEncoding, one: u64, other: u64) -> bool {
    let unary = encoding
        .unary_ops
        .values()
        .all(|table| table.get(&one) == table.get(&other));
    let operators = encoding.binary_ops.iter();
    unary
        && operators
            .filter(|(symbol, _)| *symbol != "resolve")
            .all(|(_, table)| {
                encoding.value_bits.keys().all(|&with| {
                    table.get(&(one, with)) == table.get(&(other, with))
                        && table.get(&(with, one)) == table.get(&(with, other))
                })
            })
}

/// `encoding` over the codes its values are stored as. A table that gives
/// something other than a value of the enum has no meaning over codes and is
/// left out.
pub(crate) fn stored_as(encoding: &LogicEncoding, codes: &BTreeMap<u64, u64>) -> LogicEncoding {
    let code = |number: &u64| codes[number];
    let all = |numbers: &std::collections::HashSet<u64>| numbers.iter().map(code).collect();
    LogicEncoding {
        value_bits: (encoding.value_bits.iter())
            .map(|(number, bit)| (code(number), *bit))
            .collect(),
        binary: all(&encoding.binary),
        unknown: all(&encoding.unknown),
        high_impedance: all(&encoding.high_impedance),
        x01: (encoding.x01.iter())
            .map(|(number, x01)| (code(number), code(x01)))
            .collect(),
        binary_ops: (encoding.binary_ops.iter())
            .filter_map(|(symbol, table)| {
                let table = table.iter().map(|((left, right), result)| {
                    Some(((code(left), code(right)), *codes.get(result)?))
                });
                Some((symbol.clone(), table.collect::<Option<_>>()?))
            })
            .collect(),
        unary_ops: (encoding.unary_ops.iter())
            .filter_map(|(symbol, table)| {
                let table = (table.iter())
                    .map(|(operand, result)| Some((code(operand), *codes.get(result)?)));
                Some((symbol.clone(), table.collect::<Option<_>>()?))
            })
            .collect(),
    }
}

/// `codes` side by side in fields of `field` bits, low word first: the last
/// one is the lowest, as an array's last element is.
pub(crate) fn joined(codes: &[u64], field: u32) -> Vec<u64> {
    let length = codes.len() * field as usize;
    let mut words = vec![0u64; length.div_ceil(64).max(1)];
    for (position, code) in codes.iter().rev().enumerate() {
        let at = position * field as usize;
        words[at / 64] |= (code & (u64::MAX >> (64 - field))) << (at % 64);
    }
    words
}

/// The source numbers of an enum's codes as one constant, low word first, and
/// the bits each takes: the number of `code` is at bit `code * bits`.
pub(crate) fn number_table(numbers: &HashMap<u64, u64>) -> (Vec<u64>, u32) {
    let highest = |values: &mut dyn Iterator<Item = u64>| values.max().unwrap_or(0);
    let bits = field_bits(bits_for(highest(&mut numbers.values().copied())));
    let length = (highest(&mut numbers.keys().copied()) + 1) * u64::from(bits);
    let mut words = vec![0u64; length.div_ceil(64) as usize];
    for (code, number) in numbers {
        let at = code * u64::from(bits);
        words[(at / 64) as usize] |= number << (at % 64);
    }
    (words, bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last code is the lowest, whatever word it falls in.
    #[test]
    fn joined_codes_run_down_to_the_lowest_bit() {
        assert_eq!(joined(&[1, 0, 1, 1], 1), [0b1011]);
        assert_eq!(joined(&[2, 0, 1], 2), [0b10_00_01]);
        assert_eq!(joined(&[8, 3], 4), [0x83]);
        let codes: Vec<u64> = (0..17).map(|code| code % 16).collect();
        assert_eq!(joined(&codes, 4), [0x1234_5678_9abc_def0, 0]);
        assert_eq!(joined(&[7, 5], 64), [5, 7]);
        assert_eq!(joined(&[], 4), [0]);
    }

    /// `levels` by number: `0`/`1` known, anything else unknown. Equal
    /// characters act alike; the first of each known level is the binary one.
    fn encoding(levels: &str) -> LogicEncoding {
        let levels: Vec<char> = levels.chars().collect();
        let numbers = || 0..levels.len() as u64;
        let level = |number: u64| levels[number as usize];
        let first = |wanted: char| numbers().find(|&number| level(number) == wanted).unwrap();
        let unknown = |number: u64| !matches!(level(number), '0' | '1');
        let normal = |number: u64| {
            if unknown(number) {
                first('X')
            } else {
                first(level(number))
            }
        };
        let and = |left: u64, right: u64| match (level(left), level(right)) {
            ('0', _) | (_, '0') => first('0'),
            (one, other) if one == 'U' || other == 'U' => first('U'),
            ('1', '1') => first('1'),
            _ => first('X'),
        };
        LogicEncoding {
            value_bits: numbers()
                .map(|number| (number, level(number) == '1'))
                .collect(),
            binary: [first('0'), first('1')].into(),
            unknown: numbers().filter(|&number| unknown(number)).collect(),
            x01: numbers().map(|number| (number, normal(number))).collect(),
            binary_ops: [(
                "and".to_string(),
                numbers()
                    .flat_map(|left| numbers().map(move |right| (left, right)))
                    .map(|(left, right)| ((left, right), and(left, right)))
                    .collect(),
            )]
            .into(),
            ..Default::default()
        }
    }

    #[test]
    /// What the parts of some elements name is the companion those have alone,
    /// whichever way a companion is laid out.
    fn parts_are_the_companion_of_the_elements_alone() {
        let bit = |words: &[u64], at: u32| words[at as usize / 64] >> (at % 64) & 1;
        let codes: Vec<u64> = (0..70)
            .map(|at| [0, 1, 2, 3, 8, 9, 10, 12, 14][at * at % 9])
            .collect();
        for grouped in [false, true] {
            let whole = words_of(grouped, &codes, &[0, 1]);
            for (offset, width) in [(0, 70), (0, 1), (69, 1), (3, 64), (60, 10)] {
                let some = &codes[offset as usize..(offset + width) as usize];
                let alone = words_of(grouped, some, &[0, 1]);
                let mut covered = 0;
                let layout = if grouped { (3, 1) } else { (1, 4) };
                for part in parts(layout, 70, offset, width) {
                    for at in 0..part.width {
                        assert_eq!(bit(&whole, part.whole + at), bit(&alone, part.alone + at));
                    }
                    covered += part.width;
                }
                assert_eq!(covered, width * if grouped { 3 } else { 4 });
            }
        }
    }

    #[test]
    fn a_field_is_the_smallest_power_of_two() {
        let fields: Vec<u32> = (1..=9).map(field_bits).collect();
        assert_eq!(fields, [1, 2, 4, 4, 8, 8, 8, 8, 16]);
        assert_eq!([0, 1, 2, 3, 4, 15, 16].map(bits_for), [1, 1, 2, 2, 3, 4, 5]);
    }

    #[test]
    fn the_top_bit_is_set_on_the_unknown_codes_only() {
        // As std declares them: 0, 1, Z, X, U, W, L, H, -.
        let encoding = encoding("01XXUX01X");
        let codes = logic_codes(&encoding).unwrap();
        assert_eq!((codes[&0], codes[&1]), (0, 1));
        assert_eq!((codes[&6], codes[&7]), (2, 3), "weak values keep their bit");
        for number in 0..9 {
            let unknown = encoding.unknown.contains(&number);
            assert_eq!(codes[&number] >> 3 == 1, unknown, "{number}");
        }
        let kind = |number: u64| codes[&number] & 1;
        assert_eq!([2, 3, 5, 8].map(kind), [0; 4], "what acts alike");
        assert_eq!(kind(4), 1);
    }

    #[test]
    fn every_value_has_its_own_code_in_the_field() {
        // Small fields, and more of one kind than its codes: no rule can hold
        // for all of them, but the codes stay apart.
        for levels in ["01X", "01XX", "X01", "U1X0", "01000X", "01UUUUUUX", "1XU0"] {
            let encoding = encoding(levels);
            let codes = logic_codes(&encoding).unwrap();
            let mut taken: Vec<u64> = codes.values().copied().collect();
            taken.sort_unstable();
            taken.dedup();
            assert_eq!(taken.len(), levels.len(), "{levels}: {codes:?}");
            let field = field_bits(bits_for(levels.len() as u64 - 1));
            assert!(taken.iter().all(|code| code >> field == 0), "{levels}");
            assert_eq!(codes[&encoding.binary_value(false).unwrap()], 0);
            assert_eq!(codes[&encoding.binary_value(true).unwrap()], 1);
        }
    }

    #[test]
    fn the_count_of_values_sizes_an_enum_without_unknowns() {
        let mut two = encoding("01X");
        two.unknown.clear();
        assert_eq!(logic_codes(&two), None);
        for (numbers, width) in [
            (vec![12], 1),
            (vec![200, 0], 1),
            (vec![30, 10, 20], 2),
            ((0..16).map(|number| number * 1000).collect(), 4),
            ((1..=17).collect(), 5),
            (vec![7, -5i64 as u64, 1], 2),
        ] {
            let codes = counted_codes(numbers.iter().copied());
            let mut sorted = numbers;
            sorted.sort_unstable_by_key(|&number| number as i64);
            let in_order: Vec<u64> = sorted.iter().map(|number| codes[number]).collect();
            assert_eq!(in_order, (0..sorted.len() as u64).collect::<Vec<_>>());
            assert_eq!(bits_for(codes.len() as u64 - 1), width, "{sorted:?}");
        }
    }

    #[test]
    fn tables_say_the_same_over_codes() {
        let encoding = encoding("01XXUX01X");
        let codes = logic_codes(&encoding).unwrap();
        let stored = stored_as(&encoding, &codes);
        for ((left, right), result) in &encoding.binary_ops["and"] {
            let cell = (codes[left], codes[right]);
            assert_eq!(stored.binary_ops["and"][&cell], codes[result]);
        }
        assert_eq!(
            stored.canonical_unknown(),
            encoding.canonical_unknown().map(|number| codes[&number])
        );
    }

    #[test]
    fn a_number_is_found_at_its_code() {
        for numbers in [
            HashMap::from([(0, 0), (1, 1), (8, 3), (14, 8)]),
            HashMap::from([(0, 300), (1, 2), (3, 65_535)]),
            HashMap::from([(0, u64::MAX), (1, 1)]),
        ] {
            let (words, bits) = number_table(&numbers);
            for (code, number) in numbers {
                let at = code * u64::from(bits);
                let word = words[(at / 64) as usize] >> (at % 64);
                let mask = u64::MAX >> (64 - bits);
                assert_eq!(word & mask, number);
            }
        }
    }
}
