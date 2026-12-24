//! Free helper functions over AST patterns, types, and literals.

use super::*;

/// Whether the union of `intervals` contains every value of `lo..hi`.
pub(super) fn covered_by(lo: i128, hi: i128, intervals: &[(i128, i128)]) -> bool {
    let mut sorted = intervals.to_vec();
    sorted.sort_unstable();
    let mut frontier = lo;
    for (a, b) in sorted {
        if a > frontier {
            return false;
        }
        if b >= hi {
            return true;
        }
        frontier = frontier.max(b + 1);
    }
    false
}

/// An interval as a pattern: `3`, `0..7`, or an open end (`..7`, `8..`).
pub(super) fn show_interval(lo: i128, hi: i128) -> String {
    match (lo == i128::MIN, hi == i128::MAX) {
        _ if lo == hi => format!("`{lo}`"),
        (true, true) => "`_`".to_string(),
        (true, false) => format!("`..{hi}`"),
        (false, true) => format!("`{lo}..`"),
        (false, false) => format!("`{lo}..{hi}`"),
    }
}

/// Every character pattern in a pattern tree, flattening or-patterns.
pub(super) fn collect_char_patterns(p: &Pattern, out: &mut Vec<(char, Span)>) {
    match p {
        Pattern::CharLit { ch, span } => out.push((*ch, *span)),
        Pattern::Or { alts, .. } => {
            for a in alts {
                collect_char_patterns(a, out);
            }
        }
        _ => {}
    }
}

/// A pattern's covered enum-variant names and whether it contains a wildcard,
/// flattening or-patterns (`A | B` covers both; `A | _` is a wildcard).
pub(super) fn pattern_covers(p: &Pattern) -> (Vec<String>, bool) {
    match p {
        Pattern::Wildcard => (Vec::new(), true),
        Pattern::Path(pp) if pp.segments.len() >= 2 => {
            (vec![pp.segments.last().unwrap().text.clone()], false)
        }
        // A char-valued enum declares its variants as character literals
        // (`enum Logic { '0', '1', … }`), so the pattern names one directly.
        Pattern::CharLit { ch, .. } => (vec![format!("'{ch}'")], false),
        Pattern::Or { alts, .. } => {
            let mut vars = Vec::new();
            let mut wild = false;
            for a in alts {
                let (v, w) = pattern_covers(a);
                vars.extend(v);
                wild |= w;
            }
            (vars, wild)
        }
        _ => (Vec::new(), false),
    }
}

/// The span of a type's head name segment (for resolving its definition).
pub(super) fn type_head_span(ty: &Type) -> Option<Span> {
    match ty {
        Type::Path(p) => p.segments.first().map(|s| s.span),
        Type::Generic { base, .. } | Type::Indexed { base, .. } => type_head_span(base),
        Type::View { view, .. } => Some(view.span),
        Type::Tuple { .. } => None,
    }
}

/// The leading name of a type expression.
pub(super) fn type_head_name(ty: &Type) -> Option<&str> {
    match ty {
        Type::Path(p) => p.segments.first().map(|s| s.text.as_str()),
        Type::Generic { base, .. } | Type::Indexed { base, .. } => type_head_name(base),
        Type::View { view, .. } => view.segments.last().map(|i| i.text.as_str()),
        Type::Tuple { .. } => None,
    }
}

/// Requested construction type of a `read<T>(path)` expression.
pub(super) fn read_call_type(expression: &Expr) -> Option<&Type> {
    let Expr::Call {
        callee, type_args, ..
    } = expression
    else {
        return None;
    };
    let Expr::Path(path) = callee.as_ref() else {
        return None;
    };
    match type_args.as_slice() {
        [arg] if crate::syntax::is_fs_read_path(path) => arg.type_ref(),
        _ => None,
    }
}

/// A dotted path string for a write target: `Expr::Path` or a `Field` chain
/// (`bus.ready` -> "bus.ready").
pub(super) fn path_string(e: &Expr) -> Option<String> {
    match e {
        Expr::Path(p) if p.segments.len() == 1 => Some(p.segments[0].text.clone()),
        Expr::Field { base, field, .. } => Some(format!("{}.{}", path_string(base)?, field.text)),
        _ => None,
    }
}

/// The leftmost identifier of a field/index access chain (`bus.ready` -> `bus`,
/// `a[3]` -> `a`, `p.f.g` -> `p`), for the plain-input-port write check.
pub(super) fn target_root_name(e: &Expr) -> Option<String> {
    match e {
        Expr::Path(p) if p.segments.len() == 1 => Some(p.segments[0].text.clone()),
        Expr::Field { base, .. } | Expr::Index { base, .. } => target_root_name(base),
        _ => None,
    }
}

/// Port-direction facts for the write-to-input check within one impl.
#[derive(Clone, Default)]
pub(super) struct PortDirs {
    /// Names whose write is illegal exactly: a bare `in` port, or an `in`
    /// bus-mode leaf (`bus.ready`).
    pub(super) illegal: HashSet<String>,
    /// Plain (non-bus-mode) `in` ports — writing *any* field/index of one is
    /// illegal too (it has no writable parts).
    pub(super) plain_in_roots: HashSet<String>,
    /// `const`s declared in this impl. A write to one is not storage at all,
    /// and reached the emitter as "unknown signal `K`" — a message naming
    /// something the author had in fact declared.
    pub(super) consts: HashSet<String>,
    /// `for` variables in scope. Each iteration binds one afresh, so a write
    /// is meaningless (VHDL: a loop parameter is a constant; Rust: E0384).
    pub(super) loop_vars: HashSet<String>,
}

/// The type `self` has inside an impl: the backing struct for a view-applied
/// target (`impl Bus BusOut` -> `Bus`), the target itself otherwise.
pub(super) fn self_ty(im: &ImplDecl) -> &Type {
    match &im.target {
        Type::View { target, .. } => target,
        other => other,
    }
}

/// Whether an expression is exactly the `self` receiver.
pub(super) fn is_self_value(expression: &Expr) -> bool {
    matches!(
        expression,
        Expr::Path(path)
            if path.segments.len() == 1 && path.segments[0].text == "self"
    )
}

/// Whether an impl is a blanket one over any array, as in
/// `impl<T: Op> Op for [T]`.
pub(super) fn is_blanket_array_impl(im: &ImplDecl) -> bool {
    let Type::Indexed {
        base, index: None, ..
    } = &im.target
    else {
        return false;
    };
    let Some(head) = type_head_name(base) else {
        return false;
    };
    im.params.params.iter().any(|param| param.name.text == head)
}

/// Keys whose element-wise array forwarding lowering can perform. std may
/// declare a blanket `for [T]` impl only for these; the list had `and`/`or`/
/// `not` and not the rest of the logic family, so `[Logic; 3] xor [Logic; 3]` had
/// no implementation at all while `and` on the same operands worked.
pub(super) fn is_liftable_array_key(key: &str) -> bool {
    matches!(
        key,
        "Resolve" | "and" | "or" | "not" | "xor" | "nand" | "nor" | "xnor"
    )
}

/// Width of a bracketed type index when it is a literal (`unsigned<8>` -> 8);
/// otherwise `0`, meaning "parametric / not yet known".
pub(super) fn width_of(index: &Expr) -> u32 {
    // A declared range states a length too: `[Bit; 3..0]` is four elements, in
    // either direction. Without this it measured 0, so a range-declared array
    // rejected an array-literal initializer as `[Bit; 0]` — while the same type
    // took a *string* literal, which is sized from the literal instead.
    if let Expr::Range { lo, hi, .. } = index {
        if let (Some(lo), Some(hi)) = (signed_lit(lo), signed_lit(hi)) {
            // A range wide enough to overflow is unrepresentable anyway; 0
            // keeps it "not yet known", which is what rejects it later.
            return hi
                .checked_sub(lo)
                .and_then(i64::checked_abs)
                .and_then(|len| len.checked_add(1))
                .and_then(|len| u32::try_from(len).ok())
                .unwrap_or(0);
        }
    }
    signed_lit(index)
        .and_then(|width| u32::try_from(width).ok())
        .unwrap_or(0)
}

/// Whether an operator is one of the six comparisons, which yield `Bool`
/// rather than their operands' family.
pub(super) fn is_comparison(op: &BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
    )
}

/// The element of a `Vec<T>`, when `ty` is one.
pub(super) fn vec_element(ty: &Ty, vec: Option<DefId>) -> Option<&Ty> {
    match ty {
        Ty::Named(id, Some(arguments)) if Some(*id) == vec => match arguments.as_ref() {
            [(_, TypeArgument::Type(element))] => Some(element),
            _ => None,
        },
        _ => None,
    }
}

/// A `Vec<T>` as the runtime array `[T]` it is stored as; anything else as
/// it is.
pub(super) fn runtime_view(ty: &Ty, vec: Option<DefId>) -> Ty {
    match vec_element(ty, vec) {
        Some(element) => Ty::Array {
            elem: Box::new(element.clone()),
            len: 0,
            family: None,
            low: 0,
        },
        None => ty.clone(),
    }
}

/// Whether a value of type `rhs` may be assigned to `lhs` with no conversion.
/// A width of `0` is "not yet known" (parametric) and assumed compatible — the
/// concrete width check happens after elaboration.
pub(super) fn compatible(lhs: &Ty, rhs: &Ty, vec: Option<DefId>) -> bool {
    use Ty::*;
    if matches!(lhs, Error) || matches!(rhs, Error) {
        return true;
    }
    // Vec copies to/from a plain array; fixed target lengths are checked at
    // runtime. Compare borrowed elements without building temporary array types.
    if let (
        Some(left),
        Array {
            elem: right,
            family: None,
            ..
        },
    ) = (vec_element(lhs, vec), rhs)
    {
        return compatible(left, right, vec);
    }
    if let (
        Array {
            elem: left,
            family: None,
            ..
        },
        Some(right),
    ) = (lhs, vec_element(rhs, vec))
    {
        return compatible(left, right, vec);
    }
    match (lhs, rhs) {
        (Real, Real) | (Char, Char) | (Natural, Natural) => true,
        // `integer` is the number kernel; it coerces to/from any bit vector
        // (a unsigned<8> accepts `42`, and a vector's value is an integer).
        (Integer, Integer) => true,
        (
            Integer,
            Array {
                family: Some(_), ..
            },
        )
        | (
            Array {
                family: Some(_), ..
            },
            Integer,
        ) => true,
        (Named(..), Named(..)) => lhs.same_known_type(rhs),
        (Tuple(a), Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| compatible(a, b, vec))
        }
        // All indexed collections use the same shape. Nominal families do not
        // gate assignment; their behavior lives in trait implementations.
        // A binary point does: a fixed or float format keeps its fraction at
        // negative indices, so `ufixed<8, 4>` (`3..-4`) into `ufixed<8, 2>`
        // (`5..-2`) would reread every bit at another weight. Other ranges are
        // labels (`unsigned<15..8>` into `unsigned<8>` is the same number).
        (
            Array {
                elem: ea,
                len: la,
                family: fa,
                low: low_a,
            },
            Array {
                elem: eb,
                len: lb,
                family: fb,
                low: low_b,
            },
        ) => {
            compatible(ea, eb, vec)
                && (*la == 0 || *lb == 0 || la == lb)
                && (*la == 0
                    || *lb == 0
                    || fa.is_none()
                    || fb.is_none()
                    || (*low_a >= 0 && *low_b >= 0)
                    || low_a == low_b)
        }
        _ => false,
    }
}

/// When a string literal (`"c"`) is used where a character, logic scalar, or
/// bit vector is expected, explain that `"..."` is a *string* (a `Char` array)
/// and point at the right form: `'c'` for a single value, `0b...` or
/// `x"..."` for a bit vector. There is no `b"..."` literal; the radix
/// prefixes are `x` and `o` (#534). Assigning a string to a `Char` array is fine, so no hint there.
pub(super) fn strlit_help(lhs: &Ty, value: &Expr) -> Option<String> {
    let Expr::StrLit { text, .. } = value else {
        return None;
    };
    let scalar = if matches!(lhs, Ty::Char) {
        "Char"
    } else {
        "a named type"
    };
    match lhs {
        Ty::Char | Ty::Named(_, _) => Some(if text.chars().count() == 1 {
            format!("`\"{text}\"` is a string; for a single {scalar} value use a character literal `'{text}'`")
        } else {
            format!("`\"{text}\"` is a string (a `Char` array); a {scalar} is one character, written `'c'`")
        }),
        Ty::Array {
            family: Some(_),
            ..
        } => Some(format!(
            "`\"{text}\"` is a string; for a bit vector use a binary literal `0b{text}` or a hex bit-string `x\"...\"`"
        )),
        Ty::Array { .. } => None,
        _ => None,
    }
}

/// Render a checked type the way the source spells it, for diagnostics;
/// `family` gives a family declaration's key (`std::bits::unsigned`).
pub(super) fn ty_name(t: &Ty, family: &dyn Fn(DefId) -> String) -> String {
    match t {
        Ty::Real => "real".to_string(),
        Ty::Integer => "integer".to_string(),
        Ty::Natural => "natural".to_string(),
        Ty::Char => "Char".to_string(),
        Ty::Named(_, _) => "a named type".to_string(),
        Ty::Array {
            family: Some(id),
            len: 0,
            ..
        } => family(*id),
        Ty::Array {
            family: Some(id),
            len,
            ..
        } => {
            // A vector family's width is written `unsigned<8>`.
            let name = family(*id);
            format!("{}<{len}>", name.rsplit("::").next().unwrap_or(&name))
        }
        Ty::Array { .. } => "an array".to_string(),
        Ty::Tuple(elems) => format!(
            "({})",
            elems
                .iter()
                .map(|elem| ty_name(elem, family))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Void => "no value".to_string(),
        Ty::Error => "<unknown>".to_string(),
    }
}

/// A declared array name's labels in written order, `'left` then `'right`.
pub(super) fn declared_labels_of(
    base: &Expr,
    bounds: &std::cell::RefCell<HashMap<String, (i64, i64)>>,
) -> Option<(i64, i64)> {
    let Expr::Path(p) = base else { return None };
    let [seg] = p.segments.as_slice() else {
        return None;
    };
    bounds.borrow().get(&seg.text).copied()
}

/// A signed integer literal's value, including a negative one.
pub(super) fn signed_lit(e: &Expr) -> Option<i64> {
    match e {
        Expr::Int { text, .. } => i64::try_from(unsigned_lit_text(text)?).ok(),
        Expr::Unary {
            op: UnOp::Neg, rhs, ..
        } => match rhs.as_ref() {
            // Permit the full signed domain, including `-0x8000_0000_0000_0000`,
            // whose unsigned magnitude cannot first pass through i64.
            Expr::Int { text, .. } => i64::try_from(-i128::from(unsigned_lit_text(text)?)).ok(),
            _ => signed_lit(rhs)?.checked_neg(),
        },
        _ => None,
    }
}

/// An unsigned integer literal's value, honouring radix prefixes and `_`
/// separators.
pub(super) fn unsigned_lit_text(text: &str) -> Option<u64> {
    u64::try_from(unsigned_lit_magnitude(text)?).ok()
}

/// Preserve the analysis domain before a consumer chooses its ABI boundary.
pub(super) fn unsigned_lit_magnitude(text: &str) -> Option<u128> {
    let text = text.replace('_', "");
    if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u128::from_str_radix(digits, 16).ok()
    } else if let Some(digits) = text.strip_prefix("0b").or_else(|| text.strip_prefix("0B")) {
        u128::from_str_radix(digits, 2).ok()
    } else {
        text.parse().ok()
    }
}

/// The element count an explicit range covers, when both bounds are
/// constant.
pub(super) fn explicit_range_len(e: &Expr) -> Option<u32> {
    let Expr::Range { lo, hi, .. } = e else {
        return None;
    };
    let lo = signed_lit(lo)?;
    let hi = signed_lit(hi)?;
    u32::try_from((i128::from(lo) - i128::from(hi)).unsigned_abs())
        .ok()?
        .checked_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vec_views_use_explicit_identity_and_preserve_element_contracts() {
        let vector = |owner, parameter, element| {
            Ty::Named(
                DefId(owner),
                Some(vec![(DefId(parameter), TypeArgument::Type(element))].into()),
            )
        };
        let array = |element, len| Ty::Array {
            elem: Box::new(element),
            len,
            family: None,
            low: 0,
        };
        let first = vector(10, 11, Ty::Integer);
        let second = vector(20, 21, Ty::Real);
        let snapshot = first.clone();
        let integers = array(Ty::Integer, 4);
        for _ in 0..2 {
            assert_eq!(vec_element(&first, Some(DefId(10))), Some(&Ty::Integer));
            assert_eq!(vec_element(&second, Some(DefId(20))), Some(&Ty::Real));
            assert_eq!(vec_element(&first, Some(DefId(20))), None);
            assert_eq!(vec_element(&first, None), None);
            assert_eq!(runtime_view(&first, Some(DefId(10))), array(Ty::Integer, 0));
            assert_eq!(runtime_view(&first, Some(DefId(20))), first);
            assert!(compatible(&first, &integers, Some(DefId(10))));
            assert!(compatible(&integers, &first, Some(DefId(10))));
            assert!(!compatible(&first, &integers, None));
            assert!(!compatible(&second, &integers, Some(DefId(20))));
        }
        assert!(compatible(
            &Ty::Tuple(vec![first.clone(), Ty::Char]),
            &Ty::Tuple(vec![integers.clone(), Ty::Char]),
            Some(DefId(10)),
        ));
        let packed = |len| Ty::Array {
            elem: Box::new(Ty::Integer),
            family: Some(DefId(30)),
            len,
            low: 0,
        };
        let sized = vector(10, 11, packed(8));
        assert!(compatible(&sized, &array(packed(8), 3), Some(DefId(10))));
        assert!(!compatible(&sized, &array(packed(16), 3), Some(DefId(10))));
        let unknown_value = Ty::Named(
            DefId(10),
            Some(vec![(DefId(11), TypeArgument::Value(None))].into()),
        );
        assert_eq!(vec_element(&unknown_value, Some(DefId(10))), None);
        let extra = Ty::Named(
            DefId(10),
            Some(
                vec![
                    (DefId(11), TypeArgument::Type(Ty::Integer)),
                    (DefId(12), TypeArgument::Value(None)),
                ]
                .into(),
            ),
        );
        assert_eq!(vec_element(&extra, Some(DefId(10))), None);
        assert_eq!(
            first, snapshot,
            "queries cannot modify source argument records"
        );
    }
}
