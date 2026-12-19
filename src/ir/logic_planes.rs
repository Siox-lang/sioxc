//! Companion operations on every element at once.
//!
//! A companion has a group for each bit of a code above the lowest, which the
//! value plane has: one bit per element in each. A group is a plane already,
//! as the value plane is, so each bit of a result's codes is one sum of
//! products over the bits of its inputs' codes, on `elements` bits, with
//! nothing to spread or to bring to its place: a fixed number of word
//! operations whatever the element count.
//!
//! The table is of a whole [`Elementwise`] expression, not of one operator: an
//! operator written as four steps, in std or by a user, is the one table those
//! steps give, and costs what that table costs. What an operand cannot hold is
//! never tested for.
//!
//! Hardware builds the steps in its value arena and a testbench process in
//! LLVM; each gives its own [`PlaneOps`], so the two cannot disagree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::design::LogicEncoding;
use super::layout::{LayoutKind, SourceLayout};
use super::storage::CODE_BITS;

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

/// The points of a function of at most eight bits, one bit each.
type Points = [u64; 4];

thread_local! {
    static COVERS: RefCell<HashMap<(Points, Points, u32), Products>> = RefCell::default();
}

/// A small sum of products for `on`, excluding every point in `off`; the rest
/// are free. Greedy prime cover: the largest implicant first, which is minimal
/// or close to it for the functions of one or two codes here. The same
/// function, for another operator or encoding, is covered once.
fn cover(on: &[bool], off: &[bool], vars: u32) -> Products {
    let points = 1usize << vars;
    let set = |test: &dyn Fn(usize) -> bool| {
        let mut set: Points = [0; 4];
        for point in (0..points).filter(|&point| test(point)) {
            set[point / 64] |= 1 << (point % 64);
        }
        set
    };
    let key = (set(&|point| on[point]), set(&|point| off[point]), vars);
    if let Some(products) = COVERS.with(|covers| covers.borrow().get(&key).cloned()) {
        return products;
    }
    let (mut uncovered, off, _) = key;
    // Every cube, each bit tested for 0, for 1 or not at all, with the points
    // it covers: those of a wider one and a bit's plane.
    let mut cubes: Vec<(u16, u16, Points)> = vec![(0, 0, set(&|_| true))];
    for var in 0..vars {
        let ones = set(&|point| point >> var & 1 == 1);
        let zeros: Points = std::array::from_fn(|word| !ones[word]);
        let bit = 1 << var;
        let mut narrowed = Vec::with_capacity(cubes.len() * 3);
        for (care, value, covered) in cubes {
            let within = |plane: &Points| -> Points {
                std::array::from_fn(|word| covered[word] & plane[word])
            };
            narrowed.push((care | bit, value, within(&zeros)));
            narrowed.push((care | bit, value | bit, within(&ones)));
            narrowed.push((care, value, covered));
        }
        cubes = narrowed;
    }
    // Which cubes are implicants, by what they test and for which values.
    let mut implicant = vec![false; points * points];
    for (care, value, covered) in &cubes {
        let disjoint = covered.iter().zip(&off).all(|(set, off)| set & off == 0);
        implicant[usize::from(*care) * points + usize::from(*value)] = disjoint;
    }
    let implicant =
        |care: u16, value: u16| implicant[usize::from(care) * points + usize::from(value)];
    // The largest implicant is a prime one: any that tests a bit less covers
    // as much with fewer tests. So only primes are weighed, as many as the
    // function has, not the 3^8 cubes.
    let prime = |(care, value): (u16, u16)| {
        let mut tested = (0..vars)
            .map(|var| 1u16 << var)
            .filter(|bit| care & bit != 0);
        implicant(care, value) && tested.all(|bit| !implicant(care & !bit, value & !bit))
    };
    let primes: Vec<_> = (cubes.into_iter())
        .filter(|(care, value, _)| prime((*care, *value)))
        .collect();
    let mut products = Products::new();
    while uncovered.iter().any(|word| *word != 0) {
        let gain = |covered: &Points| -> u32 {
            covered
                .iter()
                .zip(&uncovered)
                .map(|(a, b)| (a & b).count_ones())
                .sum()
        };
        let best = primes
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
    COVERS.with(|covers| covers.borrow_mut().insert(key, products.clone()));
    products
}

/// A set of codes: bit `n` is code `n`.
pub(crate) type Codes = u16;

/// The set of `codes`; those wider than a code are in no companion.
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

/// A table's result as a cell; one wider than a code is kept apart from them
/// all.
fn result(code: Option<&u64>) -> u8 {
    code.map_or(0, |&code| u8::try_from(code).unwrap_or(u8::MAX))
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

/// One bit per element, at bit `i`, where the products hold over `planes`; a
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

/// The codes each operand of `expression` can hold: of one whose companion is
/// a constant zero, the binary ones alone.
fn held<O: PlaneOps, L>(
    ops: &O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    encoding: &LogicEncoding,
) -> [Codes; 2] {
    let binary = binary_codes(encoding);
    [0, 1].map(|side| {
        let (Some((_, holds)), Some(Packed { meta, .. })) =
            (expression.inputs.get(side), inputs.get(side))
        else {
            return binary;
        };
        let clean = |words: Vec<u64>| words.iter().all(|word| *word == 0);
        match ops.words(meta).is_some_and(clean) {
            true => binary,
            false => holds | binary,
        }
    })
}

/// Where each bit of the codes an expression gives is set, over the bits of
/// its inputs' codes: the first input's from the lowest, then the second's.
type CodePlan = [Products; CODE_BITS as usize];

/// A table's cells and the codes its operands hold.
type PlanKey = (Cells, [Codes; 2]);

thread_local! {
    static PLANS: RefCell<HashMap<PlanKey, Option<Rc<CodePlan>>>> = RefCell::default();
}

/// The plan of `cells`, or `None` when a result is no code of a field.
fn plan(cells: &Cells, holds: [Codes; 2]) -> Option<Rc<CodePlan>> {
    let key = (*cells, holds);
    if let Some(plan) = PLANS.with(|plans| plans.borrow().get(&key).cloned()) {
        return plan;
    }
    let codes = 1usize << CODE_BITS;
    let cell = |point: usize| {
        let (left, right) = (point % codes, point / codes);
        let held = holds[0] >> left & 1 == 1 && holds[1] >> right & 1 == 1;
        held.then(|| usize::from(cells[left][right]))
    };
    let points = (0..codes * codes).map(cell).collect::<Vec<_>>();
    let plan = points.iter().flatten().all(|code| *code < codes).then(|| {
        Rc::new(std::array::from_fn(|bit| {
            let [off, on] = [false, true].map(|set| {
                let is = |code: usize| (code >> bit & 1 == 1) == set;
                let points = points.iter().map(|code| code.is_some_and(is));
                points.collect::<Vec<_>>()
            });
            cover(&on, &off, 2 * CODE_BITS)
        }))
    });
    PLANS.with(|plans| plans.borrow_mut().insert(key, plan.clone()));
    plan
}

/// Where the bits of an element's code are.
#[derive(Clone, Copy)]
enum Spread {
    /// The lowest in the value plane, bit `b` in group `b - 1` of the
    /// companion, a group as many bits as there are elements.
    Grouped(u32),
    /// Each in one value, bit `b` this many bits above the lowest.
    Interleaved(u32),
}

/// The planes a sum of products reads, each built when first tested.
struct CodeBits<'i, V> {
    /// The value plane and the companion each bit is of; for interleaved
    /// codes, the codes twice.
    inputs: Vec<(&'i V, &'i V)>,
    planes: Vec<Option<V>>,
    spread: Spread,
    /// A one where each element's lowest bit is.
    ones: V,
}

impl<'i, V: Clone> CodeBits<'i, V> {
    /// Over the bits of the codes of each of `inputs`.
    fn new<O: PlaneOps<Value = V>>(
        ops: &mut O,
        inputs: Vec<(&'i V, &'i V)>,
        elements: u32,
    ) -> Self {
        Self {
            planes: vec![None; inputs.len() * CODE_BITS as usize],
            inputs,
            spread: Spread::Grouped(elements),
            ones: ops.constant(mask(0..elements)),
        }
    }

    /// Over the bits of the codes of each of `inputs`, `stride` apart from
    /// where `starts` has an element's lowest bit.
    fn interleaved<O: PlaneOps<Value = V>>(
        ops: &mut O,
        inputs: &[&'i V],
        starts: &[u64],
        stride: u32,
    ) -> Self {
        Self {
            planes: vec![None; inputs.len() * CODE_BITS as usize],
            inputs: inputs.iter().map(|codes| (*codes, *codes)).collect(),
            spread: Spread::Interleaved(stride),
            ones: ops.constant(starts.to_vec()),
        }
    }

    /// One bit per element where `products` hold, at its lowest bit.
    fn plane<O: PlaneOps<Value = V>>(&mut self, ops: &mut O, products: &Products) -> V {
        let used = tested([products]);
        for (variable, plane) in self.planes.iter_mut().enumerate() {
            if used >> variable & 1 == 1 && plane.is_none() {
                let (value, meta) = self.inputs[variable / CODE_BITS as usize];
                // What lies between and above the bits read is masked away
                // with the result.
                *plane = Some(match (variable as u32 % CODE_BITS, self.spread) {
                    (0, _) => ops.fit(value),
                    (bit, Spread::Grouped(elements)) => {
                        let meta = ops.fit(meta);
                        ops.shr(&meta, (bit - 1) * elements)
                    }
                    (bit, Spread::Interleaved(stride)) => {
                        let codes = ops.fit(value);
                        ops.shr(&codes, bit * stride)
                    }
                });
            }
        }
        let plane = sum_of_products(ops, products, &self.planes, &self.ones);
        ops.and(&plane, &self.ones)
    }
}

/// Each bit of the codes `expression` gives, as a plane.
fn code_planes<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
    bits: std::ops::Range<usize>,
) -> Option<Vec<O::Value>> {
    // An input without a companion has its codes in its value plane.
    let binary = [false, true].map(|bit| encoding.binary_value(bit));
    if binary != [Some(0), Some(1)] {
        return None;
    }
    let holds = held(ops, expression, inputs, encoding);
    let plan = plan(&expression.cells, holds)?;
    let inputs = inputs.iter().map(|input| (input.value, input.meta));
    let mut code_bits = CodeBits::new(ops, inputs.collect(), elements);
    Some(bits.map(|bit| code_bits.plane(ops, &plan[bit])).collect())
}

/// The value plane of `expression`, the lowest bit of each code, as
/// [`companion`] has the other bits; `None` when the encoding does not fit a
/// plan.
pub(crate) fn value_plane<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    code_planes(ops, expression, inputs, elements, encoding, 0..1)?.pop()
}

/// The companion of `expression` over `elements` elements, given each of its
/// inputs; `None` when the encoding does not fit a plan.
pub(crate) fn companion<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    let groups = code_planes(ops, expression, inputs, elements, encoding, 1..4)?;
    let mut companion: Option<O::Value> = None;
    for (group, plane) in (0..).zip(groups) {
        let placed = match group {
            0 => plane,
            _ => ops.shl(&plane, group * elements),
        };
        companion = Some(match companion {
            Some(companion) => ops.or(&companion, &placed),
            None => placed,
        });
    }
    companion
}

/// Where an array in one signal keeps the bits of its elements' codes, and
/// of which enum they are: what an operator on all its elements at once
/// reads and writes, in either engine.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ArrayCodes {
    /// The enum of the elements.
    pub(crate) element: String,
    /// The bits of the array.
    pub(crate) width: u32,
    /// A one where each element's code has its lowest bit.
    pub(crate) starts: Vec<u64>,
    /// How far apart the bits of one code are.
    pub(crate) stride: u32,
    /// The bits of a code that are stored.
    pub(crate) bits: u32,
}

impl ArrayCodes {
    /// Where `layout` keeps the codes of its elements: an array of an enum
    /// each code in a field, its bits side by side; an array of vectors of
    /// one each vector in a field, its elements' bits a group apart.
    pub(crate) fn of(
        layout: &SourceLayout,
        encodings: &HashMap<String, LogicEncoding>,
    ) -> Option<Self> {
        let LayoutKind::Packed {
            width,
            field,
            family,
            element_enum,
            element,
            ..
        } = &layout.kind
        else {
            return None;
        };
        if !family.is_empty() || *field == 0 {
            return None;
        }
        let count = width / field;
        let mut starts = vec![0u64; (*width as usize).div_ceil(64).max(1)];
        let mut start = |at: u32| starts[at as usize / 64] |= 1 << (at % 64);
        let (name, stride, bits) = match (element_enum, element.as_deref()) {
            (Some(name), None) => {
                (0..count).for_each(|position| start(position * field));
                (name.clone(), 1, *field)
            }
            (
                None,
                Some(SourceLayout {
                    kind:
                        LayoutKind::Packed {
                            width: length,
                            family: vector,
                            element_enum: Some(name),
                            element: None,
                            ..
                        },
                    ..
                }),
            ) if !vector.is_empty() => {
                for position in 0..count {
                    (0..*length).for_each(|at| start(position * field + at));
                }
                // A vector that holds no more than the binary values keeps its
                // value plane alone.
                let holds = super::storage::codes_held(encodings)(name);
                (name.clone(), *length, if holds { CODE_BITS } else { 1 })
            }
            _ => return None,
        };
        Some(Self {
            element: name,
            width: *width,
            starts,
            stride,
            bits,
        })
    }

    /// Its codes as [`interleaved_codes`] reads and writes them.
    pub(crate) fn interleaved(&self) -> Interleaved<'_> {
        Interleaved {
            starts: &self.starts,
            stride: self.stride,
            bits: self.bits,
        }
    }
}

/// Codes side by side, each element's bits `stride` apart from its lowest,
/// which `starts` has a one for: the fields of an array of a logic enum
/// (stride 1), or the planes of arrays of vectors in fields (stride the
/// vector's length).
pub(crate) struct Interleaved<'s> {
    pub(crate) starts: &'s [u64],
    pub(crate) stride: u32,
    /// The bits of a code that are stored.
    pub(crate) bits: u32,
}

/// The codes `expression` gives where its `inputs` are interleaved codes, at
/// the same places: each bit of them one sum of products over the bits of
/// all elements at once. `None` when a result is no code of `layout.bits`
/// bits.
pub(crate) fn interleaved_codes<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[&O::Value],
    layout: &Interleaved,
) -> Option<O::Value> {
    let Interleaved {
        starts,
        stride,
        bits,
    } = *layout;
    // A constant input holds the codes it has, no more; an input that is not
    // there, one code, which no result depends on.
    let holds = [0, 1].map(|side| {
        let Some((_, holds)) = expression.inputs.get(side) else {
            return 1;
        };
        let holds = *holds;
        let Some(words) = inputs.get(side).and_then(|input| ops.words(input)) else {
            return holds;
        };
        let code = |start: usize| {
            let at = |b: u32| start + (b * stride) as usize;
            (0..bits).fold(0u64, |code, b| code | u64::from(bit_of(&words, at(b))) << b)
        };
        let elements = (0..starts.len() * 64).filter(|&at| bit_of(starts, at));
        code_set(&elements.map(code).collect::<Vec<_>>())
    });
    let plan = plan(&expression.cells, holds)?;
    if plan[bits.min(CODE_BITS) as usize..]
        .iter()
        .any(|products| !products.is_empty())
    {
        return None;
    }
    let mut code_bits = CodeBits::interleaved(ops, inputs, starts, stride);
    let mut codes: Option<O::Value> = None;
    for (bit, products) in (0..).zip(&plan[..bits.min(CODE_BITS) as usize]) {
        if products.is_empty() {
            continue;
        }
        let plane = code_bits.plane(ops, products);
        let placed = match bit {
            0 => plane,
            _ => ops.shl(&plane, bit * stride),
        };
        codes = Some(match codes {
            Some(codes) => ops.or(&codes, &placed),
            None => placed,
        });
    }
    Some(codes.unwrap_or_else(|| ops.constant(vec![0])))
}

/// Whether bit `at` of `words` is set.
fn bit_of(words: &[u64], at: usize) -> bool {
    words
        .get(at / 64)
        .is_some_and(|word| word >> (at % 64) & 1 == 1)
}

/// One bit per element where its code is in `members`, told from the other
/// codes of `holds` by the bits of a code from `first` on.
fn members<O: PlaneOps>(
    ops: &mut O,
    (value, meta): (&O::Value, &O::Value),
    first: u32,
    (members, holds): (Codes, Codes),
    elements: u32,
) -> O::Value {
    let points = 1usize << (CODE_BITS - first);
    // A code the bits do not tell from a member is taken for one.
    let any = |codes: Codes| {
        let codes = (0..1usize << CODE_BITS).filter(move |code| codes >> code & 1 == 1);
        let mut points = vec![false; points];
        codes.for_each(|code| points[code >> first] = true);
        points
    };
    let on = any(members);
    let off = any(holds & !members);
    let off = off.iter().zip(&on).map(|(off, on)| *off && !on);
    let products = cover(&on, &off.collect::<Vec<_>>(), CODE_BITS - first);
    let products = products.into_iter();
    let products = products.map(|(care, value)| (care << first, value << first));
    CodeBits::new(ops, vec![(value, meta)], elements).plane(ops, &products.collect())
}

/// One bit per element where `meta`, the companion of elements with codes of
/// `holds`, holds an unknown; `None` for an encoding without any.
pub(crate) fn unknown_plane<O: PlaneOps>(
    ops: &mut O,
    meta: &O::Value,
    holds: Codes,
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    let unknown = code_set(&encoding.unknown);
    let sets = (unknown, holds | binary_codes(encoding));
    (unknown != 0).then(|| members(ops, (meta, meta), 1, sets, elements))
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
    let set = encoding.value_bits.iter().filter(|(_, bit)| **bit);
    let set = code_set(set.map(|(code, _)| code));
    let sets = (set, holds | binary_codes(encoding));
    members(ops, (input.value, input.meta), 0, sets, elements)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every implicant weighed, as `cover` did before it weighed the primes
    /// only and kept what it found.
    fn every_implicant_cover(on: &[bool], off: &[bool], vars: u32) -> Products {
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
                (covered.iter().zip(&uncovered))
                    .map(|(a, b)| (a & b).count_ones())
                    .sum()
            };
            let best = (implicants.iter())
                .max_by_key(|(care, value, covered)| {
                    (
                        gain(covered),
                        std::cmp::Reverse(care.count_ones()),
                        std::cmp::Reverse((*care, *value)),
                    )
                })
                .unwrap();
            for (word, covered) in uncovered.iter_mut().zip(&best.2) {
                *word &= !covered;
            }
            products.push((best.0, best.1));
        }
        products
    }

    /// Weighing the prime implicants only gives the products weighing every
    /// one gave, over functions of one to eight bits of every density.
    #[test]
    fn a_cover_weighs_the_primes_only_and_finds_the_same() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..240 {
            let vars = 1 + round % 8;
            let points = 1usize << vars;
            let (on_below, off_below) = [(3, 6), (1, 2), (5, 8), (2, 4)][round as usize / 8 % 4];
            let (mut on, mut off) = (vec![false; points], vec![false; points]);
            for point in 0..points {
                let draw = next() % 8;
                on[point] = draw < on_below;
                off[point] = (on_below..off_below).contains(&draw);
            }
            assert_eq!(
                cover(&on, &off, vars),
                every_implicant_cover(&on, &off, vars),
                "round {round}, {vars} bits"
            );
        }
    }

    /// Planes as numbers of one width.
    struct Numbers(u32);

    impl PlaneOps for Numbers {
        type Value = u128;
        fn fit(&mut self, value: &u128) -> u128 {
            value & ((1 << self.0) - 1)
        }
        fn constant(&mut self, words: Vec<u64>) -> u128 {
            (0..)
                .zip(words)
                .fold(0, |all, (at, word)| all | u128::from(word) << (64 * at))
        }
        fn words(&self, _: &u128) -> Option<Vec<u64>> {
            None
        }
        fn and(&mut self, left: &u128, right: &u128) -> u128 {
            left & right
        }
        fn or(&mut self, left: &u128, right: &u128) -> u128 {
            left | right
        }
        fn xor(&mut self, left: &u128, right: &u128) -> u128 {
            left ^ right
        }
        fn shl(&mut self, value: &u128, amount: u32) -> u128 {
            self.fit(&(value << amount))
        }
        fn shr(&mut self, value: &u128, amount: u32) -> u128 {
            value >> amount
        }
    }

    /// The value plane and the companion of `codes`.
    fn stored(codes: &[u64]) -> (u128, u128) {
        let elements = codes.len();
        let bit = |bit: u32| {
            let set = (0..elements).filter(|&at| codes[at] >> bit & 1 == 1);
            set.fold(0u128, |plane, at| plane | 1 << at)
        };
        let groups = (1..CODE_BITS).map(|group| bit(group) << ((group as usize - 1) * elements));
        (bit(0), groups.fold(0, |meta, group| meta | group))
    }

    /// The codes of `elements` with this value plane and companion.
    fn codes((value, meta): (u128, u128), elements: usize) -> Vec<u64> {
        let code = |at: usize| {
            let groups = (1..CODE_BITS as usize)
                .map(|group| ((meta >> ((group - 1) * elements + at) & 1) as u64) << group);
            groups.fold((value >> at & 1) as u64, |code, bit| code | bit)
        };
        (0..elements).map(code).collect()
    }

    /// Tables that tell every pair of codes apart, of an encoding whose value
    /// bits are not the lowest bits of its codes: each element of a result is
    /// what the table gives, whatever lies beside it.
    #[test]
    fn every_bit_of_a_code_is_one_function_of_its_operands_codes() {
        let all = [0u64, 1, 2, 3, 8, 9, 10, 12, 14];
        let encoding = LogicEncoding {
            value_bits: all
                .iter()
                .map(|&code| (code, code == 1 || code == 3))
                .collect(),
            binary: [0, 1].into(),
            unknown: [8, 9, 10, 12, 14].into(),
            ..Default::default()
        };
        let table = |seed: u64| {
            let cell = move |left: u64, right: u64| {
                all[((left * 7 + right * 3 + left * right * seed + seed) % 9) as usize]
            };
            let pairs = all
                .iter()
                .flat_map(|&left| all.iter().map(move |&right| (left, right)));
            pairs
                .map(|(left, right)| ((left, right), cell(left, right)))
                .collect()
        };
        let elements = 11;
        let pick = |seed: usize| {
            let code = |at: usize| all[(at * at + at * seed + seed) % 9];
            (0..elements).map(code).collect::<Vec<_>>()
        };
        let mut ops = Numbers(3 * elements as u32);
        for seed in 0..4 {
            let table: HashMap<(u64, u64), u64> = table(seed);
            let input = |name| Elementwise::input(name, every_code(&encoding));
            let (a, b) = (input("a"), input("b"));
            let inner = Elementwise::binary(&table, [&a, &b], ["a", "b"], &encoding);
            let nested = Elementwise::binary(&table, [&inner, &a], ["inner", "a"], &encoding);
            let (left, right) = (pick(seed as usize), pick(seed as usize + 5));
            let (first, second) = (stored(&left), stored(&right));
            let inputs = [&first, &second].map(|(value, meta)| Packed { value, meta });
            let run = |ops: &mut Numbers| {
                let value = value_plane(ops, &nested, &inputs, elements as u32, &encoding);
                let meta = companion(ops, &nested, &inputs, elements as u32, &encoding);
                codes((value.unwrap(), meta.unwrap()), elements)
            };
            let expected = left.iter().zip(&right);
            let expected = expected.map(|(l, r)| table[&(table[&(*l, *r)], *l)]);
            assert_eq!(run(&mut ops), expected.collect::<Vec<_>>());
        }
        let picked = pick(2);
        let (value, meta) = stored(&picked);
        let holds = every_code(&encoding);
        let unknown = unknown_plane(&mut ops, &meta, holds, elements as u32, &encoding);
        let number = number_plane(
            &mut ops,
            Packed {
                value: &value,
                meta: &meta,
            },
            holds,
            elements as u32,
            &encoding,
        );
        for (at, code) in picked.iter().enumerate() {
            assert_eq!(
                unknown.unwrap() >> at & 1 == 1,
                encoding.unknown.contains(code)
            );
            assert_eq!(number >> at & 1 == 1, encoding.value_bits[code]);
        }
        assert_eq!(unknown.unwrap() >> elements, 0);
    }

    /// Codes in fields, and planes of vectors in fields, give what the table
    /// gives each element, whatever lies beside it: the fields of `[E; 5]`
    /// (stride 1), and `[V<3>; 2]` whose fields of 16 bits have their three
    /// elements' planes 3 bits apart, with a bit to spare.
    #[test]
    fn interleaved_codes_are_what_the_table_gives_each_element() {
        let all = [0u64, 1, 2, 3, 8, 9, 10, 12, 14];
        let encoding = LogicEncoding {
            value_bits: all.iter().map(|&code| (code, code == 1)).collect(),
            binary: [0, 1].into(),
            unknown: [8, 9, 10, 12, 14].into(),
            ..Default::default()
        };
        let table: HashMap<(u64, u64), u64> = (all.iter())
            .flat_map(|&left| all.iter().map(move |&right| (left, right)))
            .map(|(l, r)| ((l, r), all[((l * 5 + r * 7 + l * r) % 9) as usize]))
            .collect();
        let not: HashMap<u64, u64> = (0..9).map(|at| (all[at], all[(at * 4 + 1) % 9])).collect();
        // Element `e` of each layout: where its lowest bit is.
        let layouts: [(Vec<u32>, u32); 2] = [((0..5).map(|e| 4 * e).collect(), 1), {
            let starts = (0..2).flat_map(|field| (0..3).map(move |at| 16 * field + at));
            (starts.collect(), 3)
        }];
        for (starts, stride) in layouts {
            let mut ops = Numbers(64);
            let place = |codes: &[u64]| {
                let bits = starts.iter().zip(codes).flat_map(|(start, code)| {
                    (0..CODE_BITS).map(move |b| (code >> b & 1) << (start + b * stride))
                });
                bits.fold(0u128, |all, bit| all | u128::from(bit))
            };
            let read = |codes: u128| {
                let code = |start: &u32| {
                    let bit = |b: u32| ((codes >> (start + b * stride)) & 1) as u64;
                    (0..CODE_BITS).fold(0, |code, b| code | bit(b) << b)
                };
                starts.iter().map(code).collect::<Vec<_>>()
            };
            let pick = |seed: usize| {
                let code = |at: usize| all[(at * 7 + seed * 3 + at * seed) % 9];
                (0..starts.len()).map(code).collect::<Vec<_>>()
            };
            let mask = super::mask(starts.iter().copied());
            let layout = Interleaved {
                starts: &mask,
                stride,
                bits: CODE_BITS,
            };
            let input = |name| Elementwise::input(name, every_code(&encoding));
            let (a, b) = (input("a"), input("b"));
            let inverted = Elementwise::unary(&not, &a);
            let both = Elementwise::binary(&table, [&inverted, &b], ["na", "b"], &encoding);
            for seed in 0..3 {
                let (left, right) = (pick(seed), pick(seed + 4));
                let inputs = [place(&left), place(&right)];
                let inputs = [&inputs[0], &inputs[1]];
                let codes = interleaved_codes(&mut ops, &both, &inputs, &layout).unwrap();
                let expected = left.iter().zip(&right).map(|(l, r)| table[&(not[l], *r)]);
                assert_eq!(read(codes), expected.collect::<Vec<_>>());
                let codes = interleaved_codes(&mut ops, &inverted, &inputs[..1], &layout);
                let expected = left.iter().map(|l| not[l]);
                assert_eq!(read(codes.unwrap()), expected.collect::<Vec<_>>());
            }
        }
    }

    /// An input without a companion holds `'0'` and `'1'` alone, so no bit of
    /// a companion is read for it.
    #[test]
    fn a_clean_input_is_read_from_its_value_plane() {
        let encoding = LogicEncoding {
            value_bits: [(0, false), (1, true), (8, false)].into(),
            binary: [0, 1].into(),
            unknown: [8].into(),
            ..Default::default()
        };
        let and = |left: u64, right: u64| match (left, right) {
            (0, _) | (_, 0) => 0,
            (1, 1) => 1,
            _ => 8,
        };
        let codes = [0u64, 1, 8];
        let table = codes
            .iter()
            .flat_map(|&l| codes.iter().map(move |&r| ((l, r), and(l, r))));
        let table: HashMap<(u64, u64), u64> = table.collect();
        let input = |name| Elementwise::input(name, binary_codes(&encoding));
        let both = Elementwise::binary(&table, [&input("a"), &input("b")], ["a", "b"], &encoding);
        let plan = plan(&both.cells, [binary_codes(&encoding); 2]).unwrap();
        // The lowest bit of each: nothing else of a code.
        assert_eq!(plan[0], [(0b1_0001, 0b1_0001)]);
        assert!(plan[1..].iter().all(|products| products.is_empty()));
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
}
