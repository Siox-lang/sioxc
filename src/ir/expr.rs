//! Language-neutral digital expression representation.

use super::SignalId;

/// Stable index into [`super::Design::lookup_tables`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LookupTableId(pub usize);

/// One constant expression lookup table.
///
/// Values remain logical integers rather than backend storage bytes. This
/// keeps the IR independent of an ABI and lets a backend select the smallest
/// convenient integer storage type for `element_width`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LookupTable {
    /// Bits per element. A backend may widen this to convenient storage.
    pub element_width: u32,
    /// The table contents, indexed from zero.
    pub values: Vec<u64>,
}

/// IR expression. `::event`/`::old` are first-class so the scheduler can read
/// them directly; `clk.rising()` lowers into `Event`/`Old`/`Current`.
#[derive(Clone, Debug)]
pub enum Expr {
    /// A value of the arena, which decides its width and what it does.
    /// `reads` caches the signals it depends on.
    Canonical {
        /// Value in the design's canonical arena.
        value: super::ProcessValueId,
        /// First-seen distinct signal reads of that value graph.
        reads: std::sync::Arc<[SignalId]>,
    },
    /// An integer constant that fits one ABI word.
    Const(u64),
    /// An integer constant wider than one ABI word, low-word first.
    WideConst(Vec<u64>),
    /// A vector comparison awaiting its metavalue rule.
    ///
    /// `numeric_std` answers false when either operand holds an unknown, and
    /// true for `/=`. That cannot be decided while lowering: a computed
    /// operand's companion does not exist until `propagate_metavalues` has run,
    /// so a guard emitted here would silently skip exactly the operands worth
    /// guarding. Nor can it be recovered afterwards by matching the finished
    /// shape -- `<=`, `>=`, `==` and `/=` reach their answer through an inlined
    /// `Eq`/`Ord` method, leaving nothing that looks like a vector comparison.
    ///
    /// So the comparison is marked where it is built and resolved once the
    /// companions are known. `validate` rejects any that survive, since the
    /// backends have no meaning for one.
    MetaCmp {
        /// `/=` inverts the rule: unknown operands are definitely not equal.
        ne: bool,
        /// The compared values, whose companions decide the answer.
        operands: Vec<Expr>,
        /// The comparison as lowered, used once the rule is resolved.
        inner: Box<Expr>,
    },
    /// A `real` constant; evaluates to its f64 bit pattern.
    Real(f64),
    /// A logic literal such as `'0'` or `'X'`, kept symbolic until the
    /// std-derived encoding gives it a discriminant.
    Logic(char),
    /// The signal's value in this delta cycle.
    Current(SignalId),
    /// The signal's value in the previous delta cycle, the `'old` attribute.
    Old(SignalId),
    /// Whether the signal changed since the previous delta cycle, the `'event`
    /// attribute. First-class so the scheduler reads it directly.
    Event(SignalId),
    /// A prefix operation.
    Unary {
        /// Which operation.
        op: UnOp,
        /// The operand.
        rhs: Box<Expr>,
    },
    /// An infix operation.
    Binary {
        /// Which operation, including its signed and float variants.
        op: BinOp,
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
    },
    /// Bit slice `base[hi..lo]` (inclusive), value `(base >> lo) & mask(hi-lo+1)`.
    Slice {
        /// The value being sliced.
        base: Box<Expr>,
        /// Inclusive high bit index.
        hi: u32,
        /// Inclusive low bit index.
        lo: u32,
    },
    /// Constant table lookup. An index outside `values` evaluates to zero,
    /// matching the overshift semantics of the packed expression this
    /// replaces. Tables are std-derived data owned by the finished design.
    TableLookup {
        /// Which table in [`super::Design::lookup_tables`] to read.
        table: LookupTableId,
        /// The element to read; out-of-range yields zero.
        index: Box<Expr>,
    },
    /// A runtime index together with its declared-domain predicate. The value
    /// remains an ordinary expression; simulation backends use `valid` to
    /// latch a bounds failure only on the control-flow path that evaluates the
    /// access. `left`/`right` preserve the declaration's written direction for
    /// the diagnostic rather than reducing it to an anonymous min/max pair.
    CheckedIndex {
        /// The index value itself.
        index: Box<Expr>,
        /// Predicate that is true when `index` is inside the declared domain.
        valid: Box<Expr>,
        /// The declaration's written left bound.
        left: i64,
        /// The declaration's written right bound.
        right: i64,
        /// The access site, for the runtime failure report.
        span: crate::diag::Span,
    },
    /// `cond ? then : els` — produced by inlining operator-trait impl bodies
    /// (`if`/`else` chains of `return`s become nested selects).
    Select {
        /// The tested condition.
        cond: Box<Expr>,
        /// Value when `cond` holds.
        then: Box<Expr>,
        /// Value otherwise.
        els: Box<Expr>,
    },
    /// A foreign C call (`extern "C"` declarations, spec 3.27): `real`
    /// parameters/results are f64 (bit-pattern operands), everything else a
    /// 64-bit word. Native linking resolves the named symbol.
    CCall {
        /// The C symbol to call; native linking resolves it.
        name: String,
        /// The call arguments, in order.
        args: Vec<Expr>,
        /// Per argument, whether it is passed as an f64 rather than a word.
        f64_args: Vec<bool>,
        /// Per argument, whether it is a signed kernel `integer`.
        integer_args: Vec<bool>,
        /// Whether the result is an f64.
        f64_ret: bool,
        /// Whether the result is a signed kernel `integer`.
        integer_ret: bool,
        /// Per argument, the narrower C scalar its `std::ffi` type names.
        c_args: Vec<Option<CScalar>>,
        /// The narrower C scalar the result's `std::ffi` type names.
        c_ret: Option<CScalar>,
    },
    /// A reference that could not be lowered (unknown signal, unsupported form).
    Unknown,
}

/// A C scalar a `std::ffi` type names in an `extern "C"` signature, passed at
/// its C width instead of as the 64-bit ABI word or a `double`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CScalar {
    /// `signed char`.
    I8,
    /// `unsigned char`.
    U8,
    /// `short`.
    I16,
    /// `unsigned short`.
    U16,
    /// `int`.
    I32,
    /// `unsigned int`.
    U32,
    /// `long`: the build host's width.
    Long,
    /// `unsigned long`: the build host's width.
    ULong,
    /// `float`.
    Float,
}

impl CScalar {
    /// The C scalar a `std::ffi` lang item stands for.
    pub fn from_lang(role: &str) -> Option<Self> {
        Some(match role {
            "c_schar" => Self::I8,
            "c_uchar" => Self::U8,
            "c_short" => Self::I16,
            "c_ushort" => Self::U16,
            "c_int" => Self::I32,
            "c_uint" => Self::U32,
            "c_long" => Self::Long,
            "c_ulong" => Self::ULong,
            "c_float" => Self::Float,
            _ => return None,
        })
    }

    /// Whether a C result of this type widens by sign extension.
    pub fn signed(self) -> bool {
        matches!(self, Self::I8 | Self::I16 | Self::I32 | Self::Long)
    }

    /// The C scalar `ty` names, directly or through type aliases; `alias`
    /// gives the type one alias path stands for.
    pub fn of<'t>(
        ty: &'t crate::syntax::ast::Type,
        resolved: &crate::resolve::Resolved,
        alias: impl Fn(&crate::syntax::ast::Path) -> Option<&'t crate::syntax::ast::Type>,
    ) -> Option<Self> {
        let mut ty = ty;
        // Original source nodes detect cycles without truncating valid alias chains.
        let mut seen = std::collections::HashSet::new();
        while seen.insert(ty as *const crate::syntax::ast::Type) {
            let crate::syntax::ast::Type::Path(path) = ty else {
                return None;
            };
            if let Some(role) = resolved
                .resolved(path.span)
                .or_else(|| resolved.declared(path.span))
                .and_then(|id| resolved.lang_of(id))
            {
                return Self::from_lang(role);
            }
            ty = alias(path)?;
        }
        None
    }
}

/// A `real` function the compiler emits natively, as a simulator builds in
/// `ieee.math_real`: declared in `core::intrinsics` (`extern "intrinsic"`),
/// lowered to LLVM's `llvm.<name>.f64`, never a C declaration in source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RealFunction {
    /// The square root.
    Sqrt,
    /// The sine, in radians.
    Sin,
    /// The cosine, in radians.
    Cos,
    /// `e` to the power of the operand.
    Exp,
    /// The natural logarithm.
    Log,
    /// Rounded toward minus infinity.
    Floor,
    /// Rounded toward plus infinity.
    Ceil,
    /// Rounded to the nearest integer, ties away from zero.
    Round,
    /// Rounded toward zero.
    Trunc,
    /// The tangent, in radians.
    Tan,
    /// The angle whose sine is the operand.
    Asin,
    /// The angle whose cosine is the operand.
    Acos,
    /// The angle whose tangent is the operand.
    Atan,
    /// The hyperbolic sine.
    Sinh,
    /// The hyperbolic cosine.
    Cosh,
    /// The hyperbolic tangent.
    Tanh,
    /// The logarithm in base 10.
    Log10,
    /// The logarithm in base 2.
    Log2,
    /// The cube root.
    Cbrt,
}

impl RealFunction {
    /// The one-argument intrinsic `core::intrinsics` declares by `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "sqrt" => Self::Sqrt,
            "sin" => Self::Sin,
            "cos" => Self::Cos,
            "exp" => Self::Exp,
            "log" => Self::Log,
            "floor" => Self::Floor,
            "ceil" => Self::Ceil,
            "round" => Self::Round,
            "trunc" => Self::Trunc,
            "tan" => Self::Tan,
            "asin" => Self::Asin,
            "acos" => Self::Acos,
            "atan" => Self::Atan,
            "sinh" => Self::Sinh,
            "cosh" => Self::Cosh,
            "tanh" => Self::Tanh,
            "log10" => Self::Log10,
            "log2" => Self::Log2,
            "cbrt" => Self::Cbrt,
            _ => return None,
        })
    }

    /// The LLVM intrinsic implementing it, or the C library's function where
    /// LLVM has none.
    pub fn llvm_name(self) -> &'static str {
        match self {
            Self::Sqrt => "llvm.sqrt.f64",
            Self::Sin => "llvm.sin.f64",
            Self::Cos => "llvm.cos.f64",
            Self::Exp => "llvm.exp.f64",
            Self::Log => "llvm.log.f64",
            Self::Floor => "llvm.floor.f64",
            Self::Ceil => "llvm.ceil.f64",
            Self::Round => "llvm.round.f64",
            Self::Trunc => "llvm.trunc.f64",
            Self::Tan => "llvm.tan.f64",
            Self::Asin => "llvm.asin.f64",
            Self::Acos => "llvm.acos.f64",
            Self::Atan => "llvm.atan.f64",
            Self::Sinh => "llvm.sinh.f64",
            Self::Cosh => "llvm.cosh.f64",
            Self::Tanh => "llvm.tanh.f64",
            Self::Log10 => "llvm.log10.f64",
            Self::Log2 => "llvm.log2.f64",
            Self::Cbrt => "cbrt",
        }
    }
}

/// A `real` function of two operands, as [`RealFunction`] is of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RealPairFunction {
    /// The first operand to the power of the second.
    Pow,
    /// The angle of the point `(second, first)`, in its own quadrant.
    Atan2,
    /// The length of the vector of the two, without overflow on the way.
    Hypot,
}

impl RealPairFunction {
    /// The two-argument intrinsic `core::intrinsics` declares by `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "pow" => Self::Pow,
            "atan2" => Self::Atan2,
            "hypot" => Self::Hypot,
            _ => return None,
        })
    }

    /// The LLVM intrinsic implementing it, or the C library's function where
    /// LLVM has none.
    pub fn llvm_name(self) -> &'static str {
        match self {
            Self::Pow => "llvm.pow.f64",
            Self::Atan2 => "llvm.atan2.f64",
            Self::Hypot => "hypot",
        }
    }
}

/// A prefix operation in the digital IR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    /// Bitwise complement. A vector `not` lowers to [`BinOp::Xor`] against
    /// all-ones instead of reaching this.
    Not,
    /// Arithmetic negation.
    Neg,
    /// `integer(x)` on a `real`: the f64 *value* rounded to the nearest
    /// integer (a half away from zero, as in VHDL), not its bit pattern. Every other conversion is a raw resize, and a real
    /// reaching that path reinterpreted its bits — `integer(3.5)` gave the low
    /// word of `0x400C000000000000`, i.e. 0.
    RealToInt,
    /// `real(x)` on an integer: the integer's *value* as an f64, not its bits
    /// reinterpreted.
    IntToReal,
    /// `natural(i)`: the same word (checked only on the Process IR path).
    IntToNatural,
    /// `integer(n)`: the same word (checked only on the Process IR path).
    NaturalToInt,
    /// `natural(r)`: the f64's value, rounded as `integer(r)`, unsigned.
    RealToNatural,
    /// `real(n)`: an unsigned natural's value as an f64.
    NaturalToReal,
    /// The same word (checked only on the Process IR path).
    Fits {
        /// The bits it must fit.
        width: u32,
        /// Whether the top one is a sign.
        signed: bool,
    },
    /// The number a vector holds (checked only on the Process IR path).
    WordToNumber {
        /// The vector's length.
        width: u32,
        /// Whether its top bit is a sign.
        signed: bool,
    },
    /// A built-in `real` function (`core::intrinsics::sqrt`).
    Real(RealFunction),
}

/// An infix operation in the digital IR.
///
/// Unsigned, signed and float forms are separate variants rather than one
/// operation plus a type tag, so a backend never has to consult operand types
/// to know which machine instruction to emit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    /// Wrapping unsigned addition.
    Add,
    /// Wrapping unsigned subtraction.
    Sub,
    /// Wrapping unsigned multiplication.
    Mul,
    /// Unsigned division.
    Div,
    /// Unsigned remainder.
    Rem,
    /// Signed kernel-`integer` arithmetic. Add/subtract/multiply use the same
    /// bit operation as their unsigned counterparts, but retain signedness so
    /// a wider enclosing expression sign-extends their operands/results.
    SAdd,
    /// Signed counterpart of [`BinOp::Sub`].
    SSub,
    /// Signed counterpart of [`BinOp::Mul`].
    SMul,
    /// Signed division.
    SDiv,
    /// Signed remainder, with the dividend's sign.
    SRem,
    /// Bitwise conjunction.
    And,
    /// Bitwise disjunction.
    Or,
    /// Bitwise exclusive-or. Native like `And`/`Or` so the metavalue companion
    /// can apply the `std_logic_1164` table per element: std spells `xor` as
    /// `(a or b) - (a and b)`, which is right for two-valued arithmetic but
    /// makes the companion lowering see a subtraction and poison the whole
    /// vector. `nand`/`nor`/`xnor`/`not` all reduce to this.
    Xor,
    /// Left shift, shifting in zeroes.
    Shl,
    /// Logical right shift, shifting in zeroes.
    Shr,
    /// Arithmetic right shift for the signed kernel `integer`.
    AShr,
    /// Equality; yields 0 or 1.
    Eq,
    /// Inequality; yields 0 or 1.
    Ne,
    /// Unsigned less-than.
    Lt,
    /// Unsigned less-than-or-equal.
    Le,
    /// Unsigned greater-than.
    Gt,
    /// Unsigned greater-than-or-equal.
    Ge,
    /// Signed kernel-`integer` ordering comparisons.
    SLt,
    /// Signed less-than-or-equal.
    SLe,
    /// Signed greater-than.
    SGt,
    /// Signed greater-than-or-equal.
    SGe,
    /// Float arithmetic on f64-bit values (`real` operands).
    FAdd,
    /// Float subtraction.
    FSub,
    /// Float multiplication.
    FMul,
    /// Float division.
    FDiv,
    /// Float remainder, C's `fmod`.
    FRem,
    /// A two-operand float function of `core::intrinsics`, as `pow`.
    FCall(RealPairFunction),
    /// Float comparison on f64-bit values (`real` operands); the result is a
    /// `Bool` (0/1), computed with ordered IEEE-754 semantics — integer compare
    /// on the raw bits would misorder negatives and `±0.0`.
    FEq,
    /// Ordered float inequality.
    FNe,
    /// Ordered float less-than.
    FLt,
    /// Ordered float less-than-or-equal.
    FLe,
    /// Ordered float greater-than.
    FGt,
    /// Ordered float greater-than-or-equal.
    FGe,
}
