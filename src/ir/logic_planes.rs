//! Companion operations on every element at once.
//!
//! A companion holds one 4-bit discriminant per element. Unrolled one element
//! at a time, an operation slices each nibble out of the whole companion,
//! looks it up and shifts its result back: tens of steps per element, each on
//! a value as wide as the vector. Here a *plane* holds one bit per element, at
//! `4 * i`, so an operation is a fixed number of word operations whatever the
//! element count.
//!
//! A companion that is [`GROUPED`] has its planes side by side and takes
//! none of what follows to find them: [`grouped`] has its operations.
//!
//! A std truth table has 81 cells but tells few codes apart: `'L'` and `'H'`
//! act as their value bit does, `'U'` is one case and the other unknowns one
//! more. [`TablePlan`] groups each operand's codes by what the table does with
//! them and builds only the groups, and the value bits, its result depends on:
//! `xor` and `not` never look at a value bit. One group is never tested
//! itself, being what is left of them all (`'X'` is unknown and not `'U'`).
//!
//! The table is of a whole [`Elementwise`] expression, not of one operator: an
//! operator written as four steps, in std or by a user, is the one table those
//! steps give, and costs what that table costs. What an intermediate result
//! cannot hold is never tested for.
//!
//! Hardware builds the steps in its value arena and a testbench process in
//! LLVM; each gives its own [`PlaneOps`], so the two cannot disagree.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::design::LogicEncoding;
use super::storage::{GROUPED, GROUP_BITS};

mod grouped;

/// Operations on values of one width, that of a companion.
pub(crate) trait PlaneOps {
    type Value: Clone;
    /// `value` cut or zero-extended to the width.
    fn fit(&mut self, value: &Self::Value) -> Self::Value;
    /// A constant from low-word-first words.
    fn constant(&mut self, words: Vec<u64>) -> Self::Value;
    /// The words of a constant; those left out are zero.
    fn words(&self, value: &Self::Value) -> Option<Vec<u64>>;
    fn and(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value;
    fn or(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value;
    fn xor(&mut self, left: &Self::Value, right: &Self::Value) -> Self::Value;
    /// `value << amount` within the width.
    fn shl(&mut self, value: &Self::Value, amount: u32) -> Self::Value;
    fn shr(&mut self, value: &Self::Value, amount: u32) -> Self::Value;
}

/// A packed vector: its value plane, one bit per element, and its companion.
pub(crate) struct Packed<'v, V> {
    pub(crate) value: &'v V,
    pub(crate) meta: &'v V,
}

/// A sum of products over the bits of a point: per product, the bits it tests
/// (`care`) and the values they must have (`value`).
type Products = Vec<(u16, u16)>;

/// A small sum of products for `on`, excluding every point in `off`; the rest
/// are free. Greedy prime cover: the largest implicant first, which is minimal
/// or close to it for the four- and eight-bit functions here.
fn cover(on: &[bool], off: &[bool], vars: u32) -> Products {
    type Points = [u64; 4];
    let points = 1usize << vars;
    let set = |test: &dyn Fn(usize) -> bool| {
        let mut set: Points = [0; 4];
        for point in (0..points).filter(|&point| test(point)) {
            set[point / 64] |= 1 << (point % 64);
        }
        set
    };
    let off = set(&|point| off[point]);
    let mut implicants = Vec::new();
    for care in 0..points {
        // Every subset of `care` as the value its tested bits must have.
        let mut value = care;
        loop {
            let covered = set(&|point| point & care == value);
            if covered
                .iter()
                .zip(&off)
                .all(|(covered, off)| covered & off == 0)
            {
                implicants.push((care as u16, value as u16, covered));
            }
            if value == 0 {
                break;
            }
            value = (value - 1) & care;
        }
    }
    let mut uncovered = set(&|point| on[point]);
    let mut products = Products::new();
    while uncovered.iter().any(|word| *word != 0) {
        let gain = |covered: &Points| -> u32 {
            covered
                .iter()
                .zip(&uncovered)
                .map(|(a, b)| (a & b).count_ones())
                .sum()
        };
        let best = implicants
            .iter()
            .max_by_key(|(care, value, covered)| {
                // Fewer tested bits, then the lowest bits, for a stable choice.
                (
                    gain(covered),
                    std::cmp::Reverse(care.count_ones()),
                    std::cmp::Reverse((*care, *value)),
                )
            })
            .expect("a point outside `off` is its own implicant");
        for (word, covered) in uncovered.iter_mut().zip(&best.2) {
            *word &= !covered;
        }
        products.push((best.0, best.1));
    }
    products
}

/// The gates of a formula over a nibble's four bits. Each names functions by
/// their truth table: bit `n` is the result for nibble `n`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    And(u16, u16),
    AndNot(u16, u16),
    Or(u16, u16),
    Xor(u16, u16),
}

/// The truth tables of a nibble's own bits.
const NIBBLE_BITS: [u16; 4] = [0xAAAA, 0xCCCC, 0xF0F0, 0xFF00];

/// A test of a nibble for a set of codes, as the fewest gates that tell the
/// set from the encoding's other codes.
#[derive(Clone, Debug)]
struct Membership {
    /// The truth table tested; every gate in `gates` but the last feeds it.
    function: u16,
    /// The gates by the function each computes, operands first.
    gates: Vec<(u16, Gate)>,
}

impl Membership {
    /// `None` for a set no nibble holds.
    fn new(members: Codes, holds: Codes) -> Option<Self> {
        let on = members;
        // A clean element's nibble is zero, whatever the encoding's codes are.
        let off = (holds | 1) & !on;
        if on == 0 {
            return None;
        }
        let fits = |function: u16| function & on == on && function & off == 0;
        // Every function by its gate, level `n` holding those of `n` gates.
        let mut found: HashMap<u16, Option<Gate>> =
            NIBBLE_BITS.iter().map(|&bit| (bit, None)).collect();
        let mut levels = vec![NIBBLE_BITS.to_vec()];
        let function = loop {
            let last = levels.last().expect("the bits are level zero");
            if let Some(&function) = last.iter().find(|&&function| fits(function)) {
                break function;
            }
            let gates = levels.len();
            let mut level = Vec::new();
            for left in 0..gates {
                for &a in &levels[left] {
                    for &b in &levels[gates - 1 - left] {
                        for (function, gate) in [
                            (a & b, Gate::And(a, b)),
                            (a & !b, Gate::AndNot(a, b)),
                            (a | b, Gate::Or(a, b)),
                            (a ^ b, Gate::Xor(a, b)),
                        ] {
                            if function != 0 && !found.contains_key(&function) {
                                found.insert(function, Some(gate));
                                level.push(function);
                            }
                        }
                    }
                }
            }
            levels.push(level);
        };
        let mut gates = Vec::new();
        Self::collect(function, &found, &mut gates);
        Some(Self { function, gates })
    }

    fn collect(function: u16, found: &HashMap<u16, Option<Gate>>, gates: &mut Vec<(u16, Gate)>) {
        let Some(gate) = found[&function] else {
            return;
        };
        if gates.iter().any(|(built, _)| *built == function) {
            return;
        }
        let (Gate::And(a, b) | Gate::AndNot(a, b) | Gate::Or(a, b) | Gate::Xor(a, b)) = gate;
        Self::collect(a, found, gates);
        Self::collect(b, found, gates);
        gates.push((function, gate));
    }
}

/// A set of codes: bit `n` is code `n`.
pub(crate) type Codes = u16;

/// The set of `codes`; those past a nibble are in no companion.
fn code_set<'c>(codes: impl IntoIterator<Item = &'c u64>) -> Codes {
    let codes = codes.into_iter().filter(|code| **code < 16);
    codes.fold(0, |set, code| set | 1 << code)
}

/// Every code of `encoding`.
pub(crate) fn every_code(encoding: &LogicEncoding) -> Codes {
    code_set(encoding.value_bits.keys().chain(&encoding.binary))
}

/// The codes of an operand without a companion.
pub(crate) fn binary_codes(encoding: &LogicEncoding) -> Codes {
    code_set(&encoding.binary)
}

/// What a table gives, by the left code and then the right.
type Cells = [[u8; 16]; 16];

/// An expression that gives each element from the same element of at most two
/// inputs, as what it gives for each pair of codes they hold: the steps it is
/// written in are gone.
#[derive(Clone)]
pub(crate) struct Elementwise<L> {
    /// Each input with the codes it can hold.
    inputs: Vec<(L, Codes)>,
    cells: Rc<Cells>,
}

impl<L: Clone + PartialEq> Elementwise<L> {
    pub(crate) fn input(input: L, holds: Codes) -> Self {
        let mut cells = [[0; 16]; 16];
        for (code, row) in (0..).zip(&mut cells) {
            *row = [code; 16];
        }
        Self {
            inputs: vec![(input, holds)],
            cells: Rc::new(cells),
        }
    }

    /// `code` in every element.
    pub(crate) fn constant(code: u64) -> Self {
        let code = u8::try_from(code).unwrap_or(u8::MAX);
        Self {
            inputs: Vec::new(),
            cells: Rc::new([[code; 16]; 16]),
        }
    }

    pub(crate) fn unary(table: &HashMap<u64, u64>, operand: &Self) -> Self {
        let mut cells = [[0; 16]; 16];
        for (left, right) in operand.points() {
            let code = u64::from(operand.cells[left][right]);
            cells[left][right] = result(table.get(&code));
        }
        Self {
            inputs: operand.inputs.clone(),
            cells: Rc::new(cells),
        }
    }

    /// Both operands whole if they read two inputs between them, else an
    /// operand as the input `whole` gives for it.
    pub(crate) fn binary(
        table: &HashMap<(u64, u64), u64>,
        operands: [&Self; 2],
        whole: [L; 2],
        encoding: &LogicEncoding,
    ) -> Self {
        let [left, right] = operands;
        let [whole_left, whole_right] = whole;
        let whole_left = Self::input(whole_left, left.holds(encoding));
        let whole_right = Self::input(whole_right, right.holds(encoding));
        Self::joined(table, left, right)
            .or_else(|| Self::joined(table, left, &whole_right))
            .or_else(|| Self::joined(table, &whole_left, right))
            .or_else(|| Self::joined(table, &whole_left, &whole_right))
            .expect("two operands are two inputs")
    }

    fn joined(table: &HashMap<(u64, u64), u64>, left: &Self, right: &Self) -> Option<Self> {
        let mut inputs = left.inputs.clone();
        for (input, holds) in &right.inputs {
            if !inputs.iter().any(|(known, _)| known == input) {
                inputs.push((input.clone(), *holds));
            }
        }
        if inputs.len() > 2 {
            return None;
        }
        let place = |operand: &Self| {
            [0, 1].map(|index| {
                let (input, _) = operand.inputs.get(index)?;
                inputs.iter().position(|(known, _)| known == input)
            })
        };
        let places = [place(left), place(right)];
        let mut joined = Self {
            inputs,
            cells: Rc::new([[0; 16]; 16]),
        };
        let mut cells = [[0; 16]; 16];
        for (first, second) in joined.points() {
            let codes = [first, second];
            let [left, right] = [left, right].map(|operand| &operand.cells);
            let code = |cells: &Cells, [a, b]: [Option<usize>; 2]| {
                let code = |place: Option<usize>| place.map_or(0, |place| codes[place]);
                u64::from(cells[code(a)][code(b)])
            };
            let operands = (code(left, places[0]), code(right, places[1]));
            cells[first][second] = result(table.get(&operands));
        }
        joined.cells = Rc::new(cells);
        Some(joined)
    }

    /// Every pair of codes the inputs can hold; any for one there is not.
    fn points(&self) -> Vec<(usize, usize)> {
        let codes = |index: usize| {
            let holds = self
                .inputs
                .get(index)
                .map_or(Codes::MAX, |(_, holds)| *holds);
            (0..16).filter(move |code| holds >> code & 1 == 1)
        };
        codes(0)
            .flat_map(|left| codes(1).map(move |right| (left, right)))
            .collect()
    }

    /// The codes an element of the result can hold, the two a value bit gives
    /// among them.
    fn holds(&self, encoding: &LogicEncoding) -> Codes {
        let codes = self.points().into_iter();
        let codes = codes.map(|(left, right)| u64::from(self.cells[left][right]));
        binary_codes(encoding) | code_set(&codes.collect::<Vec<_>>())
    }

    pub(crate) fn inputs(&self) -> impl Iterator<Item = &L> {
        self.inputs.iter().map(|(input, _)| input)
    }
}

/// A table's result as a cell; one past a nibble is kept apart from them all.
fn result(code: Option<&u64>) -> u8 {
    code.map_or(0, |&code| u8::try_from(code).unwrap_or(u8::MAX))
}

/// What is known of an operand before it is read.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Known {
    /// The codes it can hold.
    holds: Codes,
    /// Every element has this value bit.
    value: Option<bool>,
}

/// A table's result nibbles from its operands' groups and value bits.
struct TablePlan {
    /// Per operand, the tests its variables are: whether a nibble is in any
    /// group, then whether it is in each but the first.
    tests: [Vec<Membership>; 2],
    /// Per distinct non-binary result but the first, where it is the result;
    /// before them, where any is. Over the left tests, the left value bit,
    /// the right tests and the right value bit, in that order.
    results: Vec<Products>,
    /// The results, in the order of `results`.
    nibbles: Vec<u64>,
}

/// A table's cells, its codes' value bits and what its operands are known as.
type PlanKey = (Cells, Vec<(u64, bool, bool)>, [Known; 2]);

thread_local! {
    static PLANS: RefCell<HashMap<PlanKey, Option<Rc<TablePlan>>>> = RefCell::default();
}

impl TablePlan {
    /// The plan of `table`, or `None` when the encoding has no 0/1 pair or a
    /// code outside a nibble.
    fn new(cells: &Cells, encoding: &LogicEncoding, known: [Known; 2]) -> Option<Rc<Self>> {
        let mut codes = encoding
            .value_bits
            .iter()
            .map(|(&code, &bit)| (code, bit, encoding.binary.contains(&code)))
            .collect::<Vec<_>>();
        codes.sort_unstable();
        let key = (*cells, codes, known);
        if let Some(plan) = PLANS.with(|plans| plans.borrow().get(&key).cloned()) {
            return plan;
        }
        let plan = Self::build(cells, encoding, &key.1, known).map(Rc::new);
        PLANS.with(|plans| plans.borrow_mut().insert(key, plan.clone()));
        plan
    }

    fn build(
        cells: &Cells,
        encoding: &LogicEncoding,
        codes: &[(u64, bool, bool)],
        known: [Known; 2],
    ) -> Option<Self> {
        let binary = [encoding.binary_value(false)?, encoding.binary_value(true)?];
        if codes.iter().any(|(code, ..)| *code >= 16) {
            return None;
        }
        // Only a non-binary result has a companion nibble.
        let cell = |left: u64, right: u64| {
            let result = u64::from(cells[left as usize][right as usize]);
            if encoding.binary.contains(&result) {
                0
            } else {
                result
            }
        };
        let held = known.map(|known| {
            let held = codes.iter().copied();
            held.filter(|(code, ..)| known.holds >> code & 1 == 1)
                .collect::<Vec<_>>()
        });
        if held[0].iter().any(|&(left, ..)| {
            let mut right = held[1].iter();
            right.any(|&(right, ..)| cell(left, right) >= 16)
        }) {
            return None;
        }
        // The codes the table treats unlike their own value bit, grouped by
        // the results they give.
        let groups = [false, true].map(|right| {
            let row = |code: u64| {
                held[usize::from(!right)]
                    .iter()
                    .map(|&(other, ..)| match right {
                        false => cell(code, other),
                        true => cell(other, code),
                    })
                    .collect::<Vec<_>>()
            };
            let mut groups: Vec<(Vec<u64>, HashSet<u64>)> = Vec::new();
            for &(code, bit, _) in &held[usize::from(right)] {
                let results = row(code);
                if results == row(binary[usize::from(bit)]) {
                    continue;
                }
                match groups.iter_mut().find(|(row, _)| *row == results) {
                    Some((_, members)) => {
                        members.insert(code);
                    }
                    None => groups.push((results, [code].into())),
                }
            }
            groups
                .into_iter()
                .map(|(_, members)| members)
                .collect::<Vec<_>>()
        });
        let vars = groups[0].len() + groups[1].len() + 2;
        if vars > 16 {
            return None;
        }
        let mut groups = groups;
        for groups in &mut groups {
            // The largest group is the one left over.
            groups.sort_by_key(|members| {
                (
                    std::cmp::Reverse(members.len()),
                    members.iter().min().copied(),
                )
            });
        }
        // A point's code per operand; `None` where the point cannot occur.
        let code = |point: usize, side: usize| -> Option<u64> {
            let groups = &groups[side];
            let value = point >> groups.len() & 1 == 1;
            let tests = point & ((1 << groups.len()) - 1);
            let group = match tests {
                0 if known[side].value.is_some_and(|known| known != value) => return None,
                0 => return Some(binary[usize::from(value)]),
                1 => 0,
                _ if tests & 1 == 1 && (tests >> 1).is_power_of_two() => {
                    (tests >> 1).trailing_zeros() as usize + 1
                }
                _ => return None,
            };
            // Every code of a group gives the same results.
            groups[group].iter().min().copied()
        };
        let outcomes = (0..1usize << vars)
            .map(|point| {
                let left = code(point, 0)?;
                let right = code(point >> (groups[0].len() + 1), 1)?;
                Some(cell(left, right))
            })
            .collect::<Vec<_>>();
        let holds = |test: &dyn Fn(u64) -> bool| {
            let side = |wanted: bool| {
                outcomes
                    .iter()
                    .map(|outcome| outcome.is_some_and(|nibble| test(nibble) == wanted))
                    .collect::<Vec<_>>()
            };
            let on = side(true);
            if vars <= 8 {
                return cover(&on, &side(false), vars as u32);
            }
            // Too many to search, and no std table needs it: a product each.
            let every = u16::MAX >> (16 - vars);
            let points = on.iter().zip(0..=u16::MAX).filter(|(on, _)| **on);
            points.map(|(_, point)| (every, point)).collect()
        };
        let mut nibbles = outcomes
            .iter()
            .flatten()
            .copied()
            .filter(|nibble| *nibble != 0)
            .collect::<Vec<_>>();
        nibbles.sort_unstable();
        nibbles.dedup();
        let mut places = nibbles
            .into_iter()
            .map(|result| (result, holds(&|nibble| nibble == result)))
            .collect::<Vec<_>>();
        // The result that takes the most to test is the one left over.
        places.sort_by_key(|(result, products)| {
            let literals = products.iter().map(|(care, _)| care.count_ones());
            (std::cmp::Reverse(literals.sum::<u32>()), *result)
        });
        let nibbles = places.iter().map(|(nibble, _)| *nibble).collect();
        let mut results = places
            .into_iter()
            .map(|(_, products)| products)
            .collect::<Vec<_>>();
        if let Some(first) = results.first_mut() {
            *first = holds(&|nibble| nibble != 0);
        }
        let [left, right] = [0, 1].map(|side| {
            let groups = &groups[side];
            (0..groups.len())
                .map(|index| {
                    let members = match index {
                        0 => code_set(groups.iter().flatten()),
                        _ => code_set(&groups[index]),
                    };
                    Membership::new(members, known[side].holds)
                })
                .collect::<Option<Vec<_>>>()
        });
        Some(Self {
            tests: [left?, right?],
            results,
            nibbles,
        })
    }
}

/// Which variables any of `products` tests.
fn tested<'p>(products: impl IntoIterator<Item = &'p Products>) -> u16 {
    products
        .into_iter()
        .flatten()
        .fold(0, |tested, (care, _)| tested | care)
}

/// A bit mask with `positions` set.
fn mask(positions: impl IntoIterator<Item = u32>) -> Vec<u64> {
    let mut words = vec![0];
    for position in positions {
        let word = position as usize / 64;
        if words.len() <= word {
            words.resize(word + 1, 0);
        }
        words[word] |= 1 << (position % 64);
    }
    words
}

/// A plane with every element's bit set.
fn ones<O: PlaneOps>(ops: &mut O, elements: u32) -> O::Value {
    ops.constant(mask((0..elements).map(|element| GROUP_BITS * element)))
}

/// A packed companion and its copies shifted so each of a nibble's bits comes
/// to bit `4 * i`. The other bits are whatever lands there: a test masks its
/// result, once, not every bit it reads.
struct Nibbles<V> {
    packed: V,
    shifted: [Option<V>; 4],
}

impl<V: Clone> Nibbles<V> {
    fn new<O: PlaneOps<Value = V>>(ops: &mut O, meta: &V) -> Self {
        Self {
            packed: ops.fit(meta),
            shifted: Default::default(),
        }
    }

    /// What a gate reads: an earlier gate, or one of the nibble's bits.
    fn operand<O: PlaneOps<Value = V>>(
        &mut self,
        ops: &mut O,
        built: &HashMap<u16, V>,
        function: u16,
    ) -> V {
        if let Some(gate) = built.get(&function) {
            return gate.clone();
        }
        let bit = NIBBLE_BITS
            .iter()
            .position(|&bit| bit == function)
            .expect("a gate reads an earlier gate or a nibble's bit");
        if bit == 0 {
            return self.packed.clone();
        }
        self.shifted[bit]
            .get_or_insert_with(|| ops.shr(&self.packed, bit as u32))
            .clone()
    }

    /// One bit per element, at `4 * i`, where its nibble is a member.
    fn members<O: PlaneOps<Value = V>>(
        &mut self,
        ops: &mut O,
        membership: &Membership,
        ones: &V,
    ) -> V {
        let mut built = HashMap::new();
        for &(function, gate) in &membership.gates {
            let (Gate::And(a, b) | Gate::AndNot(a, b) | Gate::Or(a, b) | Gate::Xor(a, b)) = gate;
            let a = self.operand(ops, &built, a);
            let b = self.operand(ops, &built, b);
            let result = match gate {
                Gate::And(..) => ops.and(&a, &b),
                Gate::Or(..) => ops.or(&a, &b),
                Gate::Xor(..) => ops.xor(&a, &b),
                Gate::AndNot(..) => {
                    let both = ops.and(&a, &b);
                    ops.xor(&a, &both)
                }
            };
            built.insert(function, result);
        }
        let member = self.operand(ops, &built, membership.function);
        ops.and(&member, ones)
    }
}

/// One bit per element, at `4 * i`, where the products hold over `planes`; a
/// literal several products share is tested once.
fn sum_of_products<O: PlaneOps>(
    ops: &mut O,
    products: &[(u16, u16)],
    planes: &[Option<O::Value>],
    ones: &O::Value,
) -> O::Value {
    if products.is_empty() {
        return ops.constant(vec![0]);
    }
    if products.iter().any(|(care, _)| *care == 0) {
        return ones.clone();
    }
    let holds = |(care, value): &(u16, u16), var: usize, positive: bool| {
        care >> var & 1 == 1 && (value >> var & 1 == 1) == positive
    };
    let (var, positive) = (0..planes.len())
        .flat_map(|var| [(var, true), (var, false)])
        .max_by_key(|&(var, positive)| {
            let uses = products
                .iter()
                .filter(|product| holds(product, var, positive))
                .count();
            (uses, std::cmp::Reverse(var), positive)
        })
        .expect("a product tests a variable");
    let (with, without) = products
        .iter()
        .copied()
        .partition::<Vec<_>, _>(|product| holds(product, var, positive));
    let with = with
        .into_iter()
        .map(|(care, value)| (care & !(1 << var), value & !(1 << var)))
        .collect::<Vec<_>>();
    let plane = planes[var].clone().expect("a tested plane is built");
    let literal = if positive {
        plane
    } else {
        ops.xor(&plane, ones)
    };
    let term = if with.iter().any(|(care, _)| *care == 0) {
        literal
    } else {
        let rest = sum_of_products(ops, &with, planes, ones);
        ops.and(&literal, &rest)
    };
    if without.is_empty() {
        return term;
    }
    let rest = sum_of_products(ops, &without, planes, ones);
    ops.or(&term, &rest)
}

/// Bit `i` of `value` moved to bit `4 * i`, for `elements` bits. Each step
/// moves the elements whose index has one bit set, highest first: the shifted
/// copies that land between the new positions are masked away.
fn spread_bits<O: PlaneOps>(ops: &mut O, value: &O::Value, elements: u32) -> O::Value {
    if let Some(words) = ops.words(value) {
        return ops.constant(mask((0..elements).filter_map(|element| {
            let word = words.get(element as usize / 64).copied().unwrap_or(0);
            (word >> (element % 64) & 1 == 1).then_some(4 * element)
        })));
    }
    let steps = u32::BITS - elements.saturating_sub(1).leading_zeros();
    let value = ops.fit(value);
    let elements_mask = ops.constant(mask(0..elements));
    let mut spread = ops.and(&value, &elements_mask);
    for step in (0..steps).rev() {
        let moved = ops.shl(&spread, 3 << step);
        let both = ops.or(&spread, &moved);
        let low = (1 << step) - 1;
        let positions = ops.constant(mask(
            (0..elements).map(|element| (element & !low) * 4 + (element & low)),
        ));
        spread = ops.and(&both, &positions);
    }
    spread
}

/// One bit per element, at `GROUP_BITS * i`, where `meta`, the companion of
/// elements with codes of `holds`, holds an unknown; `None` for an encoding
/// without any.
pub(crate) fn unknown_plane<O: PlaneOps>(
    ops: &mut O,
    meta: &O::Value,
    holds: Codes,
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    if GROUPED {
        return grouped::unknown_plane(ops, meta, holds, elements, encoding);
    }
    let membership = Membership::new(code_set(&encoding.unknown), holds)?;
    let ones = ones(ops, elements);
    Some(Nibbles::new(ops, meta).members(ops, &membership, &ones))
}

/// One bit per element where a read of the vector `input` as a number has
/// one: its value plane, but for an element whose code has another lowest bit
/// than its value. Elements hold codes of `holds`.
pub(crate) fn number_plane<O: PlaneOps>(
    ops: &mut O,
    input: Packed<O::Value>,
    holds: Codes,
    elements: u32,
    encoding: &LogicEncoding,
) -> O::Value {
    match GROUPED {
        true => grouped::number_plane(ops, input, holds, elements, encoding),
        false => input.value.clone(),
    }
}

/// The value plane of `expression` where it is the lowest bit of each code,
/// as [`companion`] has the other bits. `None` where it is not: there the
/// operation itself gives it from its inputs' value planes.
pub(crate) fn value_plane<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    match GROUPED {
        true => grouped::value_plane(ops, expression, inputs, elements, encoding),
        false => None,
    }
}

/// What each operand of `expression` is known as before it is read.
fn known<O: PlaneOps, L>(
    ops: &O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
) -> [Known; 2] {
    let binary = binary_codes(encoding);
    [0, 1].map(|side| {
        let (Some((_, holds)), Some(Packed { value, meta })) =
            (expression.inputs.get(side), inputs.get(side))
        else {
            return Known {
                holds: binary,
                value: Some(false),
            };
        };
        let clean = |words: Vec<u64>| words.iter().all(|word| *word == 0);
        let values = ops.words(value);
        let bit = |element: u32| {
            let words = values.as_ref()?;
            let word = words.get(element as usize / 64).copied().unwrap_or(0);
            Some(word >> (element % 64) & 1 == 1)
        };
        Known {
            holds: match ops.words(meta).is_some_and(clean) {
                true => binary,
                false => holds | binary,
            },
            value: bit(0).filter(|first| (1..elements).all(|i| bit(i) == Some(*first))),
        }
    })
}

/// The companion of `expression` over `elements` elements, given each of its
/// inputs; `None` when the encoding does not fit a [`TablePlan`].
pub(crate) fn companion<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    if GROUPED {
        return grouped::companion(ops, expression, inputs, elements, encoding);
    }
    let known = known(ops, expression, inputs, elements, encoding);
    let plan = TablePlan::new(&expression.cells, encoding, known)?;
    let ones = ones(ops, elements);
    let used = tested(&plan.results);
    let mut planes = Vec::new();
    for (side, tests) in plan.tests.iter().enumerate() {
        let mut nibbles = None;
        for test in tests {
            let needed = used >> planes.len() & 1 == 1;
            planes.push(needed.then(|| {
                nibbles
                    .get_or_insert_with(|| Nibbles::new(ops, inputs[side].meta))
                    .members(ops, test, &ones)
            }));
        }
        let needed = used >> planes.len() & 1 == 1;
        planes.push(needed.then(|| spread_bits(ops, inputs[side].value, elements)));
    }
    // Where each result is: the first is where any is and no other is.
    let mut places = plan
        .results
        .iter()
        .map(|products| sum_of_products(ops, products, &planes, &ones))
        .collect::<Vec<_>>();
    for other in 1..places.len() {
        places[0] = ops.xor(&places[0], &places[other]);
    }
    let mut companion: Option<O::Value> = None;
    for (place, nibble) in places.iter().zip(&plan.nibbles) {
        for bit in (0..4).filter(|bit| nibble >> bit & 1 == 1) {
            let placed = match bit {
                0 => place.clone(),
                _ => ops.shl(place, bit),
            };
            companion = Some(match companion {
                Some(companion) => ops.or(&companion, &placed),
                None => placed,
            });
        }
    }
    let companion = companion.unwrap_or_else(|| ops.constant(vec![0]));
    Some(ops.fit(&companion))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `not` is `xor` with ones: the fewest operations any table takes, and
    /// no value bit read.
    #[test]
    fn not_reads_only_the_companion() {
        let encoding = LogicEncoding {
            value_bits: (0..9).map(|code| (code, code == 1 || code == 7)).collect(),
            binary: [0, 1].into(),
            unknown: [2, 3, 4, 5, 8].into(),
            ..Default::default()
        };
        let unknown = |code| encoding.unknown.contains(&code);
        // std's `xor`: `'U'` (4) wins over the other unknowns, which give
        // `'X'` (3).
        let table = (0..9)
            .flat_map(|left| (0..9).map(move |right| (left, right)))
            .map(|(left, right)| {
                let result = match (left, right) {
                    (4, _) | (_, 4) => 4,
                    _ if unknown(left) || unknown(right) => 3,
                    _ => u64::from(encoding.value_bits[&left] != encoding.value_bits[&right]),
                };
                ((left, right), result)
            })
            .collect();
        let input = Elementwise::input(0, every_code(&encoding));
        let ones = Elementwise::constant(1);
        let not = Elementwise::binary(&table, [&input, &ones], [0, 1], &encoding);
        assert_eq!(not.inputs, [(0, every_code(&encoding))]);
        let known = [every_code(&encoding), binary_codes(&encoding)]
            .map(|holds| Known { holds, value: None });
        let plan = TablePlan::new(&not.cells, &encoding, known).unwrap();
        assert_eq!(plan.nibbles, [3, 4]);
        // Any unknown, and `'U'`: the left's two tests, nothing else.
        assert_eq!(plan.results, [vec![(0b01, 0b01)], vec![(0b10, 0b10)]]);
        let gates = plan.tests[0]
            .iter()
            .map(|test| test.gates.len())
            .collect::<Vec<_>>();
        assert_eq!(gates, [2, 2]);
    }

    /// However an expression is written, its table is what its steps give one
    /// after another; past two inputs a step is an input of the next.
    #[test]
    fn an_expression_is_the_table_its_steps_give() {
        let encoding = LogicEncoding {
            value_bits: (0..9).map(|code| (code, code == 1)).collect(),
            binary: [0, 1].into(),
            ..Default::default()
        };
        // No operator's table: every cell is its own case.
        let table = (0..9)
            .flat_map(|left| (0..9).map(move |right| ((left, right), (left * 5 + right * 2) % 9)))
            .collect::<HashMap<(u64, u64), u64>>();
        let step = |left, right| table[&(left, right)];
        let input = |name| Elementwise::input(name, every_code(&encoding));
        let (a, b, c) = (input("a"), input("b"), input("c"));
        let join = |left: &Elementwise<_>, right: &Elementwise<_>, whole| {
            Elementwise::binary(&table, [left, right], whole, &encoding)
        };
        let inner = join(&a, &b, ["a", "b"]);
        let nested = join(&inner, &a, ["inner", "a"]);
        assert_eq!(nested.inputs().collect::<Vec<_>>(), [&"a", &"b"]);
        for (left, right) in nested.points() {
            let (l, r) = (left as u64, right as u64);
            let steps = step(step(l, r), l);
            assert_eq!(u64::from(nested.cells[left][right]), steps);
        }
        let three = join(&inner, &c, ["inner", "c"]);
        assert_eq!(three.inputs().collect::<Vec<_>>(), [&"inner", &"c"]);
        for (left, right) in three.points() {
            let steps = step(left as u64, right as u64);
            assert_eq!(u64::from(three.cells[left][right]), steps);
        }
    }

    /// What an intermediate cannot hold is not tested for: one that is only
    /// ever `3` or binary is told apart by one of the nibble's bits.
    #[test]
    fn a_test_ignores_codes_its_operand_cannot_hold() {
        let test = Membership::new(1 << 3, 0b1011).unwrap();
        assert_eq!(test.gates, []);
        assert_eq!(test.function, NIBBLE_BITS[1]);
    }
}
