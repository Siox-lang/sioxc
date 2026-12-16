//! Companion operations on every element at once.
//!
//! A companion holds one 4-bit discriminant per element. Unrolled one element
//! at a time, an operation slices each nibble out of the whole companion,
//! tests it and shifts its result back: tens of nodes per element, each on a
//! value as wide as the vector. A `signed<65>` testbench's shifts became 674k
//! LLVM instructions that way. Here each discriminant bit is a *plane*, the
//! element's bit at `4 * i`, so a membership test or a std truth table is a
//! fixed sum of products over the planes, whatever the element count.

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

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

/// The universe of discriminants an encoding gives elements.
fn universe(encoding: &LogicEncoding) -> Vec<u64> {
    let mut codes = encoding.value_bits.keys().copied().collect::<Vec<_>>();
    codes.sort_unstable();
    codes
}

/// Membership in `members` as a sum of products over a 4-bit discriminant.
fn set_products(members: &HashSet<u64>, encoding: &LogicEncoding) -> Products {
    let mut on = [false; 16];
    let mut off = [false; 16];
    for code in universe(encoding) {
        if let Some(slot) = usize::try_from(code).ok().filter(|code| *code < 16) {
            on[slot] = members.contains(&code);
            off[slot] = !members.contains(&code);
        }
    }
    cover(&on, &off, 4)
}

/// A table's cells, `(left, right, result)` in order.
type Cells = Vec<(u64, u64, u64)>;

thread_local! {
    /// Covers already computed for a table, keyed by its cells.
    static TABLE_PRODUCTS: RefCell<HashMap<Cells, Rc<[Products; 4]>>> = RefCell::default();
}

/// Each result bit of a two-operand table as a sum of products over the left
/// discriminant's bits (0..4) and the right's (4..8). A cell the table leaves
/// out is `0`, as in [`packed_logic_binary_table`]'s lookup.
fn table_products(
    table: &HashMap<(u64, u64), u64>,
    encoding: &LogicEncoding,
) -> Option<Rc<[Products; 4]>> {
    let codes = universe(encoding);
    if codes.iter().any(|code| *code >= 16) {
        return None;
    }
    let mut cells = codes
        .iter()
        .flat_map(|&left| codes.iter().map(move |&right| (left, right)))
        .map(|(left, right)| (left, right, table.get(&(left, right)).copied().unwrap_or(0)))
        .collect::<Vec<_>>();
    cells.sort_unstable();
    if cells.iter().any(|(_, _, result)| *result >= 16) {
        return None;
    }
    if let Some(products) = TABLE_PRODUCTS.with(|cache| cache.borrow().get(&cells).cloned()) {
        return Some(products);
    }
    let products: [Products; 4] = std::array::from_fn(|bit| {
        let mut on = [false; 256];
        let mut off = [false; 256];
        for &(left, right, result) in &cells {
            let point = (left | right << 4) as usize;
            on[point] = result >> bit & 1 == 1;
            off[point] = !on[point];
        }
        cover(&on, &off, 8)
    });
    let products = Rc::new(products);
    TABLE_PRODUCTS.with(|cache| cache.borrow_mut().insert(cells, products.clone()));
    Some(products)
}

/// The width of a plane of `elements` elements: bit `4 * i` of the last.
fn plane_width(elements: u32) -> u32 {
    4 * elements.saturating_sub(1) + 1
}

/// `nibble` in every one of `elements` nibbles.
fn splat(elements: u32, nibble: u64) -> Expr {
    let mut words = vec![0u64; (elements as usize).div_ceil(16)];
    for element in 0..elements as usize {
        words[element / 16] |= (nibble & 0xF) << (4 * (element % 16));
    }
    words_const(words)
}

/// A bit mask with `positions` set.
fn mask(positions: impl IntoIterator<Item = u32>) -> Expr {
    let mut words = Vec::<u64>::new();
    for position in positions {
        let word = position as usize / 64;
        if words.len() <= word {
            words.resize(word + 1, 0);
        }
        words[word] |= 1 << (position % 64);
    }
    words_const(words)
}

/// The planes of one operand's discriminants, and their complements once
/// asked for.
struct Planes {
    bits: [Expr; 4],
    inverse: [Option<Expr>; 4],
}

impl SourceValues {
    fn bound(&mut self, expression: &Expr, span: crate::diag::Span) -> Expr {
        let value = self.append(expression, span, None);
        self.reference(value)
    }

    /// `expression` at exactly `width` bits. A plane's natural width grows
    /// with every shift that built it, and a node is emitted once per width
    /// it is read at: planes left to drift from 446 to 449 bits emitted each
    /// product five times over.
    fn fit(&mut self, expression: &Expr, width: u32, span: crate::diag::Span) -> Expr {
        let operand = self.append(expression, span, None);
        let value = self.push_node(
            ProcessValue {
                span,
                ty: None,
                bit_width: Some(width),
                kind: ProcessValueKind::RawResize { operand },
            },
            None,
        );
        self.reference(value)
    }

    /// Bit `bit` of every one of `elements` discriminants, at `4 * i`.
    fn plane(
        &mut self,
        packed: &Expr,
        bit: u32,
        elements: u32,
        ones: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let shifted = match bit {
            0 => packed.clone(),
            _ => self.binary(BinOp::Shr, packed, &Expr::Const(u64::from(bit)), span),
        };
        let plane = self.binary(BinOp::And, &shifted, ones, span);
        self.fit(&plane, plane_width(elements), span)
    }

    fn literal(
        &mut self,
        planes: &mut [Planes],
        var: u32,
        positive: bool,
        ones: &Expr,
        span: crate::diag::Span,
    ) -> Expr {
        let operand = &mut planes[(var / 4) as usize];
        let bit = (var % 4) as usize;
        if positive {
            return operand.bits[bit].clone();
        }
        if let Some(inverse) = &operand.inverse[bit] {
            return inverse.clone();
        }
        let plane = operand.bits[bit].clone();
        let inverse = self.binary(BinOp::Xor, &plane, ones, span);
        let inverse = self.bound(&inverse, span);
        planes[(var / 4) as usize].inverse[bit] = Some(inverse.clone());
        inverse
    }

    /// One bit per element, at `4 * i`, where the products hold.
    fn sum_of_products(
        &mut self,
        products: &Products,
        planes: &mut [Planes],
        ones: &Expr,
        memo: &mut HashMap<(u16, u16), Expr>,
        span: crate::diag::Span,
    ) -> Expr {
        let mut sum: Option<Expr> = None;
        for &(care, value) in products {
            let term = match memo.get(&(care, value)) {
                Some(term) => term.clone(),
                None => {
                    let mut term: Option<Expr> = None;
                    for var in (0..16).filter(|var| care >> var & 1 == 1) {
                        let literal = self.literal(planes, var, value >> var & 1 == 1, ones, span);
                        term = Some(match term {
                            Some(term) => self.binary(BinOp::And, &term, &literal, span),
                            None => literal,
                        });
                    }
                    let term = term.unwrap_or_else(|| ones.clone());
                    memo.insert((care, value), term.clone());
                    term
                }
            };
            sum = Some(match sum {
                Some(sum) => self.binary(BinOp::Or, &sum, &term, span),
                None => term,
            });
        }
        sum.unwrap_or(Expr::Const(0))
    }

    /// Bit `i` of `value` moved to bit `4 * i`, for `elements` bits. Each
    /// step moves the elements whose index has one bit set, highest first:
    /// `ceil(log2(elements))` steps.
    fn spread_bits(&mut self, value: &Expr, elements: u32, span: crate::diag::Span) -> Expr {
        let mut positions = (0..elements).collect::<Vec<_>>();
        let steps = u32::BITS - elements.saturating_sub(1).leading_zeros();
        let width = plane_width(elements);
        let spread = self.binary(BinOp::And, value, &mask(0..elements), span);
        let mut spread = self.fit(&spread, width, span);
        for step in (0..steps).rev() {
            let distance = 3 << step;
            let moves = |index: &u32| index >> step & 1 == 1;
            let kept = mask(
                (0..elements)
                    .filter(|i| !moves(i))
                    .map(|i| positions[i as usize]),
            );
            let moved = mask((0..elements).filter(moves).map(|i| positions[i as usize]));
            let stay = self.binary(BinOp::And, &spread, &kept, span);
            let go = self.binary(BinOp::And, &spread, &moved, span);
            let gone = self.binary(BinOp::Shl, &go, &Expr::Const(u64::from(distance)), span);
            spread = self.binary(BinOp::Or, &stay, &gone, span);
            spread = self.fit(&spread, width, span);
            for index in (0..elements).filter(moves) {
                positions[index as usize] += distance;
            }
        }
        spread
    }

    /// The discriminant planes of `elements` elements: the companion's where
    /// it holds a non-binary value, the value plane's binary value elsewhere.
    fn operand_planes(
        &mut self,
        value: &Expr,
        meta: &Expr,
        elements: u32,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Planes {
        let ones = &splat(elements, 1);
        let binary = &set_products(&encoding.binary, encoding);
        let meta = self.bound(meta, span);
        let mut meta_planes = vec![Planes {
            bits: std::array::from_fn(|bit| self.plane(&meta, bit as u32, elements, ones, span)),
            inverse: Default::default(),
        }];
        let mut memo = HashMap::new();
        let is_binary = self.sum_of_products(binary, &mut meta_planes, ones, &mut memo, span);
        let is_meta = self.binary(BinOp::Xor, &is_binary, ones, span);
        let is_meta = self.bound(&is_meta, span);
        let [Planes { bits, .. }] = <[Planes; 1]>::try_from(meta_planes).ok().unwrap();
        let low = encoding.binary_value(false).unwrap_or(0);
        let high = encoding.binary_value(true).unwrap_or(low);
        let mut high_bits = None;
        let planes = std::array::from_fn::<_, 4, _>(|bit| bit).map(|bit| {
            let binary = match (low >> bit & 1, high >> bit & 1) {
                (0, 0) => Expr::Const(0),
                (1, 1) => is_binary.clone(),
                (low_bit, _) => {
                    let set = high_bits
                        .get_or_insert_with(|| {
                            let spread = self.spread_bits(value, elements, span);
                            self.binary(BinOp::And, &spread, &is_binary, span)
                        })
                        .clone();
                    if low_bit == 0 {
                        set
                    } else {
                        self.binary(BinOp::Xor, &set, &is_binary, span)
                    }
                }
            };
            let kept = self.binary(BinOp::And, &bits[bit], &is_meta, span);
            let plane = self.binary(BinOp::Or, &kept, &binary, span);
            self.bound(&plane, span)
        });
        Planes {
            bits: planes,
            inverse: Default::default(),
        }
    }

    /// Whether any of `elements` elements of `meta` holds an unknown, as
    /// [`Self::unknown_elements`] asks it one element at a time.
    pub(in crate::ir::lower) fn any_unknown_plane(
        &mut self,
        meta: &Expr,
        elements: u32,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Expr {
        let ones = splat(elements, 1);
        let meta = self.bound(meta, span);
        let mut planes = vec![Planes {
            bits: std::array::from_fn(|bit| self.plane(&meta, bit as u32, elements, &ones, span)),
            inverse: Default::default(),
        }];
        let products = set_products(&encoding.unknown, encoding);
        let unknown =
            self.sum_of_products(&products, &mut planes, &ones, &mut HashMap::new(), span);
        self.binary(BinOp::Ne, &unknown, &Expr::Const(0), span)
    }

    /// The companion of `left op right` over `elements` elements, `op` given
    /// by its std truth table; `None` when the encoding does not fit planes.
    pub(in crate::ir::lower) fn table_planes(
        &mut self,
        left: (&Expr, &Expr),
        right: (&Expr, &Expr),
        elements: u32,
        table: &HashMap<(u64, u64), u64>,
        encoding: &LogicEncoding,
        span: crate::diag::Span,
    ) -> Option<Expr> {
        let products = table_products(table, encoding)?;
        let ones = splat(elements, 1);
        let binary = set_products(&encoding.binary, encoding);
        let mut planes = vec![
            self.operand_planes(left.0, left.1, elements, encoding, span),
            self.operand_planes(right.0, right.1, elements, encoding, span),
        ];
        let mut memo = HashMap::new();
        let result = products
            .iter()
            .map(|products| {
                let plane = self.sum_of_products(products, &mut planes, &ones, &mut memo, span);
                self.bound(&plane, span)
            })
            .collect::<Vec<_>>();
        // Only a non-binary result has a companion nibble.
        let mut result_planes = vec![Planes {
            bits: std::array::from_fn(|bit| result[bit].clone()),
            inverse: Default::default(),
        }];
        let is_binary = self.sum_of_products(
            &binary,
            &mut result_planes,
            &ones,
            &mut HashMap::new(),
            span,
        );
        let is_meta = self.binary(BinOp::Xor, &is_binary, &ones, span);
        let is_meta = self.bound(&is_meta, span);
        let mut companion = Expr::Const(0);
        for (bit, plane) in result.iter().enumerate() {
            let kept = self.binary(BinOp::And, plane, &is_meta, span);
            let placed = match bit {
                0 => kept,
                _ => self.binary(BinOp::Shl, &kept, &Expr::Const(bit as u64), span),
            };
            companion = self.binary(BinOp::Or, &companion, &placed, span);
        }
        Some(self.fit(&companion, 4 * elements, span))
    }
}
