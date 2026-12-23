//! An exact integer of any size, for packed words wider than `i128`.
//!
//! Two's complement over little-endian 64-bit limbs, sign-extended forever
//! from the top limb and kept in its shortest form, so equal numbers compare
//! equal. Only what constant packed words need: arithmetic, shifts, bitwise
//! operators, comparison and wrapping to a word's width.

use std::cmp::Ordering;

/// Exact results past this many bits are an overflow, not an allocation.
// ponytail: fixed cap; a packed word wider than 65536 bits does not fold.
pub(crate) const MAX_BITS: u32 = 1 << 16;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Wide(Vec<u64>);

impl Wide {
    pub(crate) fn zero() -> Self {
        Self(vec![0])
    }

    pub(crate) fn from_i128(value: i128) -> Self {
        Self(vec![value as u64, (value >> 64) as u64]).normalized()
    }

    /// From two's complement words, low first.
    pub(crate) fn from_words(words: &[u64]) -> Self {
        Self(if words.is_empty() {
            vec![0]
        } else {
            words.to_vec()
        })
        .normalized()
    }

    /// The shortest two's complement words, low first.
    pub(crate) fn limbs(&self) -> &[u64] {
        &self.0
    }

    pub(crate) fn to_i128(&self) -> Option<i128> {
        match self.0.as_slice() {
            [low] => Some(*low as i64 as i128),
            [low, high] => Some((u128::from(*high) << 64 | u128::from(*low)) as i128),
            _ => None,
        }
    }

    /// An integer literal's number: decimal, `0x` hex or `0b` binary.
    pub(crate) fn parse_literal(text: &str) -> Option<Self> {
        let text = text.replace('_', "");
        let (digits, radix) = if let Some(d) = text.strip_prefix("0x").or(text.strip_prefix("0X")) {
            (d, 16)
        } else if let Some(d) = text.strip_prefix("0b").or(text.strip_prefix("0B")) {
            (d, 2)
        } else {
            (text.as_str(), 10)
        };
        if digits.is_empty() {
            return None;
        }
        let radix_value = Self::from_i128(radix.into());
        let mut value = Self::zero();
        for digit in digits.chars() {
            let digit = Self::from_i128(digit.to_digit(radix)?.into());
            value = value.mul(&radix_value).add(&digit);
            if value.bits() > MAX_BITS {
                return None;
            }
        }
        Some(value)
    }

    pub(crate) fn is_negative(&self) -> bool {
        self.top() == u64::MAX
    }

    pub(crate) fn is_zero(&self) -> bool {
        self.0 == [0]
    }

    /// The bits this representation holds, sign included.
    pub(crate) fn bits(&self) -> u32 {
        u32::try_from(self.0.len() * 64).unwrap_or(u32::MAX)
    }

    fn top(&self) -> u64 {
        if self.0.last().is_some_and(|limb| (*limb as i64) < 0) {
            u64::MAX
        } else {
            0
        }
    }

    fn limb(&self, index: usize) -> u64 {
        self.0.get(index).copied().unwrap_or_else(|| self.top())
    }

    fn normalized(mut self) -> Self {
        while let [.., next, last] = self.0.as_slice() {
            let sign = if (*next as i64) < 0 { u64::MAX } else { 0 };
            if *last != sign {
                break;
            }
            self.0.pop();
        }
        if self.0.is_empty() {
            self.0.push(0);
        }
        self
    }

    fn zip(&self, other: &Self, op: impl Fn(u64, u64) -> u64) -> Self {
        let len = self.0.len().max(other.0.len());
        Self((0..len).map(|i| op(self.limb(i), other.limb(i))).collect()).normalized()
    }

    pub(crate) fn and(&self, other: &Self) -> Self {
        self.zip(other, |a, b| a & b)
    }

    pub(crate) fn or(&self, other: &Self) -> Self {
        self.zip(other, |a, b| a | b)
    }

    pub(crate) fn not(&self) -> Self {
        Self(self.0.iter().map(|limb| !limb).collect())
    }

    pub(crate) fn add(&self, other: &Self) -> Self {
        let len = self.0.len().max(other.0.len()) + 1;
        let mut carry = false;
        let limbs = (0..len)
            .map(|i| {
                let (sum, a) = self.limb(i).overflowing_add(other.limb(i));
                let (sum, b) = sum.overflowing_add(u64::from(carry));
                carry = a || b;
                sum
            })
            .collect();
        Self(limbs).normalized()
    }

    pub(crate) fn neg(&self) -> Self {
        self.not().add(&Self::from_i128(1))
    }

    pub(crate) fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    /// The magnitude's limbs, low first, and whether the number is negative.
    fn magnitude(&self) -> (Vec<u64>, bool) {
        let negative = self.is_negative();
        let mut limbs = if negative { self.neg() } else { self.clone() }.0;
        limbs.push(0);
        (limbs, negative)
    }

    fn signed(mut limbs: Vec<u64>, negative: bool) -> Self {
        limbs.push(0);
        let value = Self(limbs).normalized();
        if negative {
            value.neg()
        } else {
            value
        }
    }

    pub(crate) fn mul(&self, other: &Self) -> Self {
        let ((a, an), (b, bn)) = (self.magnitude(), other.magnitude());
        let mut product = vec![0u64; a.len() + b.len()];
        for (i, &x) in a.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &y) in b.iter().enumerate() {
                let sum = u128::from(x) * u128::from(y) + u128::from(product[i + j]) + carry;
                product[i + j] = sum as u64;
                carry = sum >> 64;
            }
            product[i + b.len()] = carry as u64;
        }
        Self::signed(product, an != bn)
    }

    /// The truncated quotient and the remainder, which takes the dividend's
    /// sign; `None` for a zero divisor.
    pub(crate) fn div_rem(&self, other: &Self) -> Option<(Self, Self)> {
        if other.is_zero() {
            return None;
        }
        let ((a, an), (b, bn)) = (self.magnitude(), other.magnitude());
        let divisor = Self(b).normalized();
        let mut quotient = vec![0u64; a.len()];
        let mut remainder = Self::zero();
        for bit in (0..a.len() * 64).rev() {
            remainder = remainder
                .shl(1)
                .or(&Self::from_i128(((a[bit / 64] >> (bit % 64)) & 1).into()));
            if remainder.cmp(&divisor) != Ordering::Less {
                remainder = remainder.sub(&divisor);
                quotient[bit / 64] |= 1 << (bit % 64);
            }
        }
        Some((
            Self::signed(quotient, an != bn),
            Self::signed(remainder.0, an),
        ))
    }

    /// `self * 2^shift`.
    pub(crate) fn shl(&self, shift: u32) -> Self {
        let (words, bits) = ((shift / 64) as usize, shift % 64);
        let mut limbs = vec![0u64; words];
        let mut carry = 0;
        for i in 0..=self.0.len() {
            let limb = self.limb(i);
            limbs.push(if bits == 0 {
                limb
            } else {
                limb << bits | carry
            });
            carry = if bits == 0 { 0 } else { limb >> (64 - bits) };
        }
        Self(limbs).normalized()
    }

    /// Arithmetic shift right: `floor(self / 2^shift)`.
    pub(crate) fn shr(&self, shift: u32) -> Self {
        let (words, bits) = ((shift / 64) as usize, shift % 64);
        if words >= self.0.len() {
            return Self(vec![self.top()]);
        }
        let limbs = (words..self.0.len())
            .map(|i| {
                let low = self.limb(i) >> bits;
                if bits == 0 {
                    low
                } else {
                    low | self.limb(i + 1) << (64 - bits)
                }
            })
            .collect();
        Self(limbs).normalized()
    }

    /// The low `width` bits, read as unsigned or as two's complement.
    pub(crate) fn wrap(&self, width: u32, signed: bool) -> Self {
        if width == 0 {
            return Self::zero();
        }
        let mut limbs = self.words(width);
        let top = (width - 1) % 64 + 1;
        let last = limbs.last_mut().expect("a word of at least one bit");
        if signed && (*last >> (top - 1)) & 1 == 1 {
            if top < 64 {
                *last |= u64::MAX << top;
            }
            limbs.push(u64::MAX);
        } else {
            limbs.push(0);
        }
        Self(limbs).normalized()
    }

    /// The low `width` bits as 64-bit words, low first, unused bits clear.
    pub(crate) fn words(&self, width: u32) -> Vec<u64> {
        let count = width.div_ceil(64).max(1) as usize;
        let mut limbs: Vec<u64> = (0..count).map(|i| self.limb(i)).collect();
        let top = width % 64;
        if top != 0 {
            limbs[count - 1] &= (1 << top) - 1;
        }
        limbs
    }
}

impl Ord for Wide {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.is_negative(), other.is_negative()) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => {
                let difference = self.sub(other);
                if difference.is_zero() {
                    Ordering::Equal
                } else if difference.is_negative() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
        }
    }
}

impl PartialOrd for Wide {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::Wide;

    fn w(value: i128) -> Wide {
        Wide::from_i128(value)
    }

    #[test]
    fn small_operations_agree_with_i128() {
        let values = [
            0,
            1,
            -1,
            7,
            -7,
            i64::MAX as i128,
            i64::MIN as i128,
            u64::MAX as i128,
            -(u64::MAX as i128),
            1 << 100,
            -(1 << 100) + 3,
        ];
        for &a in &values {
            assert_eq!(w(a).to_i128(), Some(a));
            assert_eq!(w(a).neg(), w(-a));
            assert_eq!(w(a).not(), w(!a));
            for &b in &values {
                assert_eq!(w(a).add(&w(b)), w(a + b), "{a} + {b}");
                assert_eq!(w(a).sub(&w(b)), w(a - b), "{a} - {b}");
                assert_eq!(w(a).and(&w(b)), w(a & b), "{a} and {b}");
                assert_eq!(w(a).or(&w(b)), w(a | b), "{a} or {b}");
                assert_eq!(w(a).cmp(&w(b)), a.cmp(&b), "{a} cmp {b}");
                if let Some(product) = a.checked_mul(b) {
                    assert_eq!(w(a).mul(&w(b)), w(product), "{a} * {b}");
                }
                if b != 0 {
                    let (q, r) = w(a).div_rem(&w(b)).unwrap();
                    assert_eq!((q, r), (w(a / b), w(a % b)), "{a} / {b}");
                }
            }
            for shift in [0, 1, 5, 63, 64, 65, 100] {
                if (a << shift) >> shift == a {
                    assert_eq!(w(a).shl(shift), w(a << shift), "{a} << {shift}");
                }
                assert_eq!(w(a).shr(shift), w(a >> shift), "{a} >> {shift}");
            }
        }
        assert!(w(1).div_rem(&Wide::zero()).is_none());
    }

    #[test]
    fn values_past_i128_are_exact() {
        let two_127 = w(1).shl(127);
        assert_eq!(two_127.limbs(), [0, 1 << 63, 0]);
        assert_eq!(two_127.to_i128(), None);
        assert!(!two_127.is_negative());
        assert_eq!(w(i128::MAX).add(&w(1)), two_127);
        assert_eq!(w(i128::MIN).neg(), two_127);
        let two_255 = w(1).shl(255);
        assert_eq!(two_255.shr(255), w(1));
        assert_eq!(two_255.neg().shr(300), w(-1));
        assert_eq!(two_127.mul(&two_127), w(1).shl(254));
        assert_eq!(two_255.div_rem(&two_127).unwrap(), (w(1).shl(128), w(0)));
        // 2^255 = 57896...19968, so 2^255 + 12345 leaves 313 by 1000.
        let odd = two_255.add(&w(12345));
        assert_eq!(odd.div_rem(&w(-1000)).unwrap().1, w(313));
        assert_eq!(odd.neg().div_rem(&w(1000)).unwrap().1, w(-313));
        let (q, _) = odd.div_rem(&w(-1000)).unwrap();
        assert_eq!(q.mul(&w(-1000)).add(&w(313)), odd);
        assert!(two_255 > two_127 && two_255.neg() < two_127.neg());
        assert_eq!(
            Wide::parse_literal("0x1_0000_0000_0000_0000_0000_0000_0000_0000"),
            Some(w(1).shl(128))
        );
        assert_eq!(
            Wide::parse_literal("340282366920938463463374607431768211456"),
            Some(w(1).shl(128))
        );
        assert_eq!(Wide::parse_literal("0b101"), Some(w(5)));
        assert_eq!(Wide::parse_literal("0x"), None);
    }

    #[test]
    fn wrapping_reads_a_words_low_bits() {
        // Unsigned: modulo 2^width.
        assert_eq!(w(-1).wrap(200, false), w(1).shl(200).sub(&w(1)));
        assert_eq!(w(1).shl(200).wrap(200, false), w(0));
        assert_eq!(w(1).shl(128).add(&w(3)).wrap(128, false), w(3));
        // Signed: two's complement at the width.
        assert_eq!(w(1).shl(199).wrap(200, true), w(1).shl(199).neg());
        assert_eq!(w(1).shl(127).wrap(128, true), w(i128::MIN));
        assert_eq!(w(-5).wrap(129, true), w(-5));
        assert_eq!(w(200).wrap(8, true), w(-56));
        assert_eq!(w(-1).wrap(64, false), w(u64::MAX.into()));
        assert_eq!(w(5).wrap(0, false), w(0));
        // The stored words, low first.
        assert_eq!(w(-1).words(129), vec![u64::MAX, u64::MAX, 1]);
        assert_eq!(w(-2).words(64), vec![u64::MAX - 1]);
        assert_eq!(w(3).words(1), vec![1]);
    }
}
