//! Planes of a companion that has a group for each bit of a code.
//!
//! A group is a plane already, as the value plane is: each bit of a result's
//! codes is one sum of products over the bits of its inputs' codes, on
//! `elements` bits, with nothing to spread or to bring to its place.

use super::*;
use crate::ir::storage::CODE_BITS;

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

/// The planes a sum of products reads, each built when first tested.
struct CodeBits<'i, V> {
    /// The value plane and the companion each bit is of.
    inputs: Vec<(&'i V, &'i V)>,
    planes: Vec<Option<V>>,
    elements: u32,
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
            elements,
            ones: ops.constant(mask(0..elements)),
        }
    }

    /// One bit per element where `products` hold.
    fn plane<O: PlaneOps<Value = V>>(&mut self, ops: &mut O, products: &Products) -> V {
        let used = tested([products]);
        for (variable, plane) in self.planes.iter_mut().enumerate() {
            if used >> variable & 1 == 1 && plane.is_none() {
                let (value, meta) = self.inputs[variable / CODE_BITS as usize];
                // What lies above a group is masked away with the result.
                *plane = Some(match variable as u32 % CODE_BITS {
                    0 => ops.fit(value),
                    bit => {
                        let meta = ops.fit(meta);
                        ops.shr(&meta, (bit - 1) * self.elements)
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
    let holds = known(ops, expression, inputs, elements, encoding).map(|known| known.holds);
    let plan = plan(&expression.cells, holds)?;
    let inputs = inputs.iter().map(|input| (input.value, input.meta));
    let mut code_bits = CodeBits::new(ops, inputs.collect(), elements);
    Some(bits.map(|bit| code_bits.plane(ops, &plan[bit])).collect())
}

pub(super) fn value_plane<O: PlaneOps, L: Clone + PartialEq>(
    ops: &mut O,
    expression: &Elementwise<L>,
    inputs: &[Packed<O::Value>],
    elements: u32,
    encoding: &LogicEncoding,
) -> Option<O::Value> {
    code_planes(ops, expression, inputs, elements, encoding, 0..1)?.pop()
}

pub(super) fn companion<O: PlaneOps, L: Clone + PartialEq>(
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

pub(super) fn unknown_plane<O: PlaneOps>(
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

pub(super) fn number_plane<O: PlaneOps>(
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
}
