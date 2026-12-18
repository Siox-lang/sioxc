//! Single bits as gates, over leaves of any kind.

use std::collections::HashMap;
use std::hash::Hash;

/// The result of a gate, or its inverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Bit(u32);

impl Bit {
    pub(super) const ZERO: Self = Self(0);
    pub(super) const ONE: Self = Self(1);

    pub(super) fn constant(value: bool) -> Self {
        Self(u32::from(value))
    }

    pub(super) fn not(self) -> Self {
        Self(self.0 ^ 1)
    }

    pub(super) fn inverted(self) -> bool {
        self.0 & 1 != 0
    }

    /// The same gate, inverted where `by` is.
    pub(super) fn inverted_by(self, by: Self) -> Self {
        Self(self.0 ^ (by.0 & 1))
    }

    /// The index of the gate it is the result of.
    pub(super) fn gate(self) -> usize {
        (self.0 >> 1) as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Gate<L> {
    /// The constant zero.
    Zero,
    Leaf(L),
    And(Bit, Bit),
    Xor(Bit, Bit),
}

/// Gates, each made once; a gate comes after those it reads.
pub(super) struct Gates<L> {
    pub(super) all: Vec<Gate<L>>,
    made: HashMap<Gate<L>, Bit>,
}

impl<L: Copy + Eq + Hash> Gates<L> {
    pub(super) fn new() -> Self {
        Self {
            all: vec![Gate::Zero],
            made: HashMap::new(),
        }
    }

    fn make(&mut self, gate: Gate<L>) -> Bit {
        let next = Bit((self.all.len() as u32) << 1);
        *self.made.entry(gate).or_insert_with(|| {
            self.all.push(gate);
            next
        })
    }

    pub(super) fn leaf(&mut self, leaf: L) -> Bit {
        self.make(Gate::Leaf(leaf))
    }

    pub(super) fn and(&mut self, left: Bit, right: Bit) -> Bit {
        if left == Bit::ZERO || right == Bit::ZERO || left == right.not() {
            return Bit::ZERO;
        }
        if left == Bit::ONE || left == right {
            return right;
        }
        if right == Bit::ONE {
            return left;
        }
        for (one, other) in [(left, right), (right, left)] {
            let Gate::And(a, b) = self.all[other.gate()] else {
                continue;
            };
            let excluded = one == a.not() || one == b.not();
            match other.inverted() {
                false if one == a || one == b => return other,
                false if excluded => return Bit::ZERO,
                true if one == a => return self.and(one, b.not()),
                true if one == b => return self.and(one, a.not()),
                true if excluded => return one,
                _ => {}
            }
        }
        self.make(Gate::And(left.min(right), left.max(right)))
    }

    pub(super) fn or(&mut self, left: Bit, right: Bit) -> Bit {
        self.and(left.not(), right.not()).not()
    }

    pub(super) fn xor(&mut self, left: Bit, right: Bit) -> Bit {
        // An inversion of either operand is one of the result.
        let by = Bit::ZERO.inverted_by(left).inverted_by(right);
        let (left, right) = (left.inverted_by(left), right.inverted_by(right));
        let bit = if left == right {
            Bit::ZERO
        } else if left == Bit::ZERO {
            right
        } else if right == Bit::ZERO {
            left
        } else {
            self.make(Gate::Xor(left.min(right), left.max(right)))
        };
        bit.inverted_by(by)
    }

    /// `then` where `condition` holds, else `other`.
    pub(super) fn select(&mut self, condition: Bit, then: Bit, other: Bit) -> Bit {
        // Each arm knows the condition: one that repeats its test is decided.
        let then = self.given(then, condition, 4);
        let other = self.given(other, condition.not(), 4);
        if then == other {
            return then;
        }
        if then == other.not() {
            return self.xor(condition, other);
        }
        let then = self.and(condition, then);
        let other = self.and(condition.not(), other);
        self.or(then, other)
    }

    /// `bit` where `known` holds, seen through `depth` gates.
    fn given(&mut self, bit: Bit, known: Bit, depth: u32) -> Bit {
        if bit.gate() == known.gate() {
            return Bit::constant(bit == known);
        }
        if depth == 0 {
            return bit;
        }
        let (Gate::And(left, right) | Gate::Xor(left, right)) = self.all[bit.gate()] else {
            return bit;
        };
        let new = [left, right].map(|operand| self.given(operand, known, depth - 1));
        if new == [left, right] {
            return bit;
        }
        match self.all[bit.gate()] {
            Gate::And(..) => self.and(new[0], new[1]),
            _ => self.xor(new[0], new[1]),
        }
        .inverted_by(bit)
    }

    pub(super) fn all_of(&mut self, bits: &[Bit]) -> Bit {
        match bits {
            [] => Bit::ONE,
            [bit] => *bit,
            _ => {
                let (low, high) = bits.split_at(bits.len() / 2);
                let (low, high) = (self.all_of(low), self.all_of(high));
                self.and(low, high)
            }
        }
    }

    /// The entry of `table` that `index` names.
    pub(super) fn table(&mut self, index: &[Bit], table: &dyn Fn(usize) -> bool) -> Bit {
        let Some((&high, low)) = index.split_last() else {
            return Bit::constant(table(0));
        };
        let then = self.table(low, &|entry| table(entry | 1 << low.len()));
        let other = self.table(low, table);
        self.select(high, then, other)
    }
}

/// The most leaves a function is simplified over.
const LEAVES: usize = 10;

/// What a gate gives for each combination of the leaves.
type Truth = [u64; 1 << (LEAVES - 6)];

/// Functions of a few leaves, each by the fewest gates found for it.
///
/// A `match` on an enum's codes compares them one after the other, and so do
/// the functions it is handed to. What that gives is often one gate, or leaves
/// out bits that the comparisons read.
pub(super) struct Functions {
    gates: Gates<usize>,
    /// The gate for a function, named for the one of a function and its inverse
    /// that gives zero where all leaves do.
    known: HashMap<Truth, Bit>,
    /// What each gate of the caller's was simplified to.
    done: HashMap<usize, Bit>,
}

impl Functions {
    pub(super) fn new() -> Self {
        let mut functions = Self {
            gates: Gates::new(),
            known: HashMap::from([([0; 1 << (LEAVES - 6)], Bit::ZERO)]),
            done: HashMap::new(),
        };
        for leaf in 0..LEAVES {
            let bit = functions.gates.leaf(leaf);
            functions.known.insert(leaf_truth(leaf), bit);
        }
        functions
    }

    /// `bit` of `gates` by fewer gates: whole if it depends on few leaves, else
    /// by its parts that do. All calls are for the same `gates`.
    pub(super) fn simplified<L: Copy + Eq + Hash>(
        &mut self,
        gates: &mut Gates<L>,
        bit: Bit,
    ) -> Bit {
        let plain = bit.inverted_by(bit);
        if let Some(done) = self.done.get(&bit.gate()) {
            return done.inverted_by(bit);
        }
        let simple = match (self.whole(gates, plain), gates.all[bit.gate()]) {
            (Some(simple), _) => simple,
            (None, Gate::And(left, right)) => {
                let left = self.simplified(gates, left);
                let right = self.simplified(gates, right);
                gates.and(left, right)
            }
            (None, Gate::Xor(left, right)) => {
                let left = self.simplified(gates, left);
                let right = self.simplified(gates, right);
                gates.xor(left, right)
            }
            (None, _) => plain,
        };
        self.done.insert(bit.gate(), simple);
        simple.inverted_by(bit)
    }

    /// A gate of few leaves, or `None` if it depends on more.
    fn whole<L: Copy + Eq + Hash>(&mut self, gates: &mut Gates<L>, bit: Bit) -> Option<Bit> {
        let mut cone = vec![bit.gate()];
        let (mut at, mut leaves) = (0, 0);
        while let Some(gate) = cone.get(at) {
            leaves += usize::from(matches!(gates.all[*gate], Gate::Leaf(_)));
            if let Gate::And(left, right) | Gate::Xor(left, right) = gates.all[*gate] {
                for gate in [left.gate(), right.gate()] {
                    if !cone.contains(&gate) {
                        cone.push(gate);
                    }
                }
            }
            at += 1;
            if leaves > LEAVES || cone.len() > 256 {
                return None;
            }
        }
        // A gate comes after what it reads, and so does its truth.
        cone.sort_unstable();
        let mut leaves = Vec::new();
        let mut truths: Vec<Truth> = Vec::with_capacity(cone.len());
        for gate in &cone {
            let truth = |bit: Bit| {
                let at = cone.binary_search(&bit.gate()).expect("read by the cone");
                inverted(truths[at], bit.inverted())
            };
            let both = |left, right, operation: fn(u64, u64) -> u64| {
                let (left, right) = (truth(left), truth(right));
                std::array::from_fn(|word| operation(left[word], right[word]))
            };
            let truth = match gates.all[*gate] {
                Gate::Zero => [0; 1 << (LEAVES - 6)],
                Gate::Leaf(leaf) if leaves.len() < LEAVES => {
                    leaves.push(leaf);
                    leaf_truth(leaves.len() - 1)
                }
                Gate::Leaf(_) => return None,
                Gate::And(left, right) => both(left, right, |left, right| left & right),
                Gate::Xor(left, right) => both(left, right, |left, right| left ^ right),
            };
            truths.push(truth);
        }
        let truth = *truths.last().expect("the bit is the last of its cone");
        let simple = self.function(inverted(truth, bit.inverted()));
        if self.size(simple) >= cone.len() - leaves.len() {
            return Some(bit);
        }
        Some(self.over(gates, simple, &leaves))
    }

    /// How many gates a function takes.
    fn size(&self, bit: Bit) -> usize {
        let mut pending = vec![bit.gate()];
        let mut seen = Vec::new();
        while let Some(gate) = pending.pop() {
            if let Gate::And(left, right) | Gate::Xor(left, right) = self.gates.all[gate] {
                if !seen.contains(&gate) {
                    seen.push(gate);
                    pending.extend([left.gate(), right.gate()]);
                }
            }
        }
        seen.len()
    }

    /// A function of `leaves`, as gates of theirs.
    fn over<L: Copy + Eq + Hash>(&self, gates: &mut Gates<L>, bit: Bit, leaves: &[L]) -> Bit {
        match self.gates.all[bit.gate()] {
            Gate::Zero => Bit::ZERO,
            Gate::Leaf(leaf) => gates.leaf(leaves[leaf]),
            Gate::And(left, right) => {
                let left = self.over(gates, left, leaves);
                let right = self.over(gates, right, leaves);
                gates.and(left, right)
            }
            Gate::Xor(left, right) => {
                let left = self.over(gates, left, leaves);
                let right = self.over(gates, right, leaves);
                gates.xor(left, right)
            }
        }
        .inverted_by(bit)
    }

    fn find(&self, truth: Truth) -> Option<Bit> {
        let turned = truth[0] & 1 != 0;
        let bit = *self.known.get(&inverted(truth, turned))?;
        Some(if turned { bit.not() } else { bit })
    }

    /// Gates for a function, a leaf at a time: first one that decides the
    /// result for one of its values or only inverts it, else the one that
    /// leaves the least.
    fn function(&mut self, truth: Truth) -> Bit {
        if let Some(bit) = self.find(truth) {
            return bit;
        }
        let leaves = (0..LEAVES).filter(|&leaf| depends(&truth, leaf));
        let halves = leaves.map(|leaf| {
            let [low, high] = [false, true].map(|value| cofactor(&truth, leaf, value));
            let cost = [low, high].map(|half| match self.find(half) {
                Some(bit) if bit.gate() == Bit::ZERO.gate() => 0,
                Some(_) => 1,
                None => 2 + (0..LEAVES).filter(|&leaf| depends(&half, leaf)).count(),
            });
            let turned = low == inverted(high, true);
            let cost = if turned { cost[0] } else { cost[0] + cost[1] };
            (cost, leaf, turned, low, high)
        });
        let (_, leaf, turned, low, high) = halves
            .min_by_key(|(cost, ..)| *cost)
            .expect("a function of no leaves is a constant");
        let leaf = self.gates.leaf(leaf);
        let low = self.function(low);
        let bit = if turned {
            self.gates.xor(leaf, low)
        } else {
            let high = self.function(high);
            self.gates.select(leaf, high, low)
        };
        let turned = truth[0] & 1 != 0;
        let plain = if turned { bit.not() } else { bit };
        self.known.insert(inverted(truth, turned), plain);
        bit
    }
}

fn inverted(truth: Truth, inverted: bool) -> Truth {
    if inverted {
        truth.map(|word| !word)
    } else {
        truth
    }
}

/// For each leaf of the lower six, the combinations of them that have it zero.
const LOW: [u64; 6] = [
    0x5555_5555_5555_5555,
    0x3333_3333_3333_3333,
    0x0F0F_0F0F_0F0F_0F0F,
    0x00FF_00FF_00FF_00FF,
    0x0000_FFFF_0000_FFFF,
    0x0000_0000_FFFF_FFFF,
];

fn leaf_truth(leaf: usize) -> Truth {
    std::array::from_fn(|word| match LOW.get(leaf) {
        Some(low) => !low,
        None if word >> (leaf - 6) & 1 != 0 => u64::MAX,
        None => 0,
    })
}

/// What is left of a function once `leaf` is known.
fn cofactor(truth: &Truth, leaf: usize, value: bool) -> Truth {
    let Some(low) = LOW.get(leaf) else {
        let step = 1 << (leaf - 6);
        return std::array::from_fn(|word| truth[if value { word | step } else { word & !step }]);
    };
    let shift = 1 << leaf;
    truth.map(|word| {
        let half = if value { word >> shift } else { word } & low;
        half | half << shift
    })
}

fn depends(truth: &Truth, leaf: usize) -> bool {
    cofactor(truth, leaf, false) != cofactor(truth, leaf, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `bit` gives for one combination of the leaves.
    fn value(gates: &Gates<usize>, bit: Bit, leaves: usize) -> bool {
        let gate = match gates.all[bit.gate()] {
            Gate::Zero => false,
            Gate::Leaf(leaf) => leaves >> leaf & 1 != 0,
            Gate::And(left, right) => value(gates, left, leaves) && value(gates, right, leaves),
            Gate::Xor(left, right) => value(gates, left, leaves) != value(gates, right, leaves),
        };
        gate != bit.inverted()
    }

    #[test]
    /// `match a { 1 => 1, 0 => 0, _ => a }` of a two-bit code is `a`.
    fn a_match_that_gives_its_operand_takes_no_gates() {
        let mut gates = Gates::new();
        let a = [gates.leaf(0), gates.leaf(1)];
        let one = gates.and(a[0], a[1].not());
        let zero = gates.and(a[0].not(), a[1].not());
        let mut functions = Functions::new();
        for (bit, expected) in [(0, a[0]), (1, a[1])] {
            let other = gates.select(zero, Bit::ZERO, a[bit]);
            let result = gates.select(one, Bit::constant(bit == 0), other);
            assert_eq!(functions.simplified(&mut gates, result), expected);
        }
    }

    #[test]
    /// Tables of every size give their entries, before simplifying and after.
    fn simpler_gates_give_the_same() {
        for leaves in 1..=LEAVES {
            for step in [3, 5, 7, 11] {
                let mut gates = Gates::new();
                let index: Vec<_> = (0..leaves).map(|leaf| gates.leaf(leaf)).collect();
                let entry = |index: usize| index % step == 1 || index % 13 == 4;
                let table = gates.table(&index, &entry);
                let simple = Functions::new().simplified(&mut gates, table);
                for index in 0..1 << leaves {
                    assert_eq!(value(&gates, table, index), entry(index), "{index}");
                    assert_eq!(value(&gates, simple, index), entry(index), "{index}");
                }
            }
        }
    }
}
