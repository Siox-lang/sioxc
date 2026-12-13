//! Indexing: operand types, constant bounds, width fit, and custom `Index`
//! implementations.

use super::*;

impl<'a> Checker<'a> {
    /// A constant that cannot be represented in `width` bits is an error
    /// wherever it meets a sized vector — a conversion or a comparison. No
    /// signedness: a literal fits an N-bit vector if it lands in the union of
    /// the unsigned (`0..2^N`) and signed (`-2^(N-1)..`) ranges.
    pub(super) fn check_fits_width(&mut self, v: i128, width: u32, span: Span) {
        if !(1..=127).contains(&width) {
            return;
        }
        // Bounds in `i128`, so a literal up to `u64::MAX` (`0x8000_..` and
        // above, #410) is checked as any other: the unsigned top `2^width -
        // 1` and the signed bottom `-2^(width - 1)`.
        let hi = i128::MAX >> (127 - width);
        let lo = -(1i128 << (width - 1));
        if v < lo || v > hi {
            self.error(
                codes::TYPE_MISMATCH,
                span,
                format!("`{v}` does not fit in a {width}-bit vector"),
            );
        }
    }

    /// A literal's value for a width check: as [`Self::const_literal`], or
    /// an integer literal from `2^63` to `u64::MAX`, which no `i64` holds
    /// (#410).
    pub(super) fn fit_literal(e: &Expr) -> Option<i128> {
        Self::const_literal(e).map(i128::from).or_else(|| match e {
            Expr::Int { text, .. } => unsigned_lit_text(text).map(i128::from),
            _ => None,
        })
    }

    /// Const-fold a literal arithmetic expression (`3`, `0 - 3`). `None` once
    /// any operand is a runtime value.
    pub(super) fn const_literal(e: &Expr) -> Option<i64> {
        match e {
            Expr::Binary { op, lhs, rhs, .. } => {
                let (a, b) = (Self::const_literal(lhs)?, Self::const_literal(rhs)?);
                Some(match op {
                    BinOp::Add => a.checked_add(b)?,
                    BinOp::Sub => a.checked_sub(b)?,
                    BinOp::Mul => a.checked_mul(b)?,
                    BinOp::Div if b != 0 => a / b,
                    BinOp::Rem if b != 0 => a % b,
                    _ => return None,
                })
            }
            _ => signed_lit(e),
        }
    }

    /// A literal or named integer constant's value (`300`, `OFFSET + 1`):
    /// the width, bound and division checks read named constants too, and
    /// `let k: unsigned<8> = LIMIT` with `LIMIT = 300` stored 44 (#233).
    pub(super) fn constant_value(&self, e: &Expr) -> Option<i64> {
        Self::const_literal(e).or_else(|| self.const_int(e).and_then(|n| i64::try_from(n).ok()))
    }

    /// Whether a type may be used as an index. `Ty::Error` is admitted so one
    /// bad type does not cascade.
    pub(super) fn is_integer_like_index(ty: &Ty) -> bool {
        matches!(ty, Ty::Integer | Ty::Error)
            || matches!(
                ty,
                Ty::Array {
                    family: Some(_),
                    ..
                }
            )
    }

    /// Check an index value's type, naming `description` in any diagnostic.
    pub(super) fn check_index_value(
        &mut self,
        value: &Expr,
        sym: &HashMap<String, Ty>,
        description: &str,
    ) {
        let ty = self.type_of(value, sym);
        if Self::is_integer_like_index(&ty) {
            return;
        }
        self.error_with_help(
            codes::TYPE_MISMATCH,
            expr_span(value),
            format!(
                "{description} must be an integer or packed numeric value, found {}",
                self.ty_display(&ty)
            ),
            "convert it explicitly to `integer` or a packed numeric type".to_string(),
        );
    }

    /// Validate intrinsic array subscripts and every range endpoint. A custom
    /// scalar `Index<I, _>` may choose another input type, but `Range` itself
    /// always stores integer left/right bounds.
    pub(super) fn check_index_operand(
        &mut self,
        base: &Expr,
        index: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        match index {
            Expr::Range { lo, hi, .. } => {
                self.check_index_value(lo, sym, "range bound");
                self.check_index_value(hi, sym, "range bound");
            }
            Expr::PartialRange { lo, hi, .. } => {
                if let Some(lo) = lo {
                    self.check_index_value(lo, sym, "range bound");
                }
                if let Some(hi) = hi {
                    self.check_index_value(hi, sym, "range bound");
                }
            }
            _ if matches!(self.type_of(base, sym), Ty::Array { .. }) => {
                self.check_index_value(index, sym, "array index");
            }
            _ => {}
        }
    }

    /// A constant bit index or slice outside a packed vector's width has no
    /// hardware meaning — it lowered to `Unknown` and surfaced much later as a
    /// generic "no engine can run this design". Both packed vectors and data
    /// arrays use their declared labels; a width/count spelling falls back to
    /// `0..len-1`.
    pub(super) fn check_index_bounds(
        &mut self,
        base: &Expr,
        index: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        // What we can bound-check, and how to name it. A packed vector, a
        // data array or an instance array may carry nonzero declared labels.
        let (lo, hi, noun) = match self.type_of(base, sym) {
            Ty::Array {
                len,
                family: Some(_),
                low,
                ..
            } => declared_bounds_of(base, &self.array_bounds)
                .map(|(lo, hi)| (lo, hi, "bit"))
                .unwrap_or((low, low + len as i64 - 1, "bit")),
            // `[Sub; 10..12]` is `s[10]` to `s[12]` (#485).
            Ty::Array {
                elem,
                len,
                family: None,
                low,
            } if self.is_entity_ty(&elem) => (low, low + len as i64 - 1, "instance"),
            // A data array's bounds come from its declaration, not its
            // length: `[Logic; 15..8]` is indexed `8..15`.
            // An array literal (`[10, 20, 30][5]`) is labelled from 0. It was
            // not checked at all and failed to lower (#198, #213). A field or
            // element of a declaration keeps labels its checked type lacks.
            Ty::Array {
                family: None, len, ..
            } => match declared_bounds_of(base, &self.array_bounds) {
                Some((lo, hi)) => (lo, hi, "element"),
                None if len > 0 && matches!(base, Expr::Array { .. }) => {
                    (0, len as i64 - 1, "element")
                }
                // A constant array (`ARR[999]`) has its declared labels;
                // hardware read past them as 0 in silence (#228).
                None => match base {
                    Expr::Path(path) => match self
                        .const_def(path)
                        .and_then(|id| self.const_types.get(&id))
                        .and_then(|ty| self.declared_index_bounds(ty))
                    {
                        Some((left, right)) => (left.min(right), left.max(right), "element"),
                        None => return,
                    },
                    // `get_arr()[3]` of `fn get_arr() -> [integer; 3..5]` (#894).
                    Expr::Call { callee, .. } => match callee.as_ref() {
                        Expr::Path(path) => match self
                            .function_id(path)
                            .and_then(|id| self.fn_return_types.get(&id)?.as_ref())
                            .and_then(|ty| self.declared_index_bounds(ty))
                        {
                            Some((left, right)) => (left.min(right), left.max(right), "element"),
                            None => return,
                        },
                        _ => return,
                    },
                    _ => return,
                },
            },
            _ => return,
        };
        if hi < lo {
            return; // parametric: not known yet
        }
        let len = hi - lo + 1;
        let positions: Vec<&Expr> = match index {
            Expr::Range { lo, hi, .. } => vec![lo.as_ref(), hi.as_ref()],
            Expr::PartialRange { lo, hi, .. } => lo
                .iter()
                .chain(hi.iter())
                .map(|bound| bound.as_ref())
                .collect(),
            _ => vec![index],
        };
        let constants: Vec<(i64, &Expr)> = positions
            .into_iter()
            .filter_map(|e| Some((self.constant_value(e)?, e)))
            .collect();
        for (v, e) in constants {
            if v < lo || v > hi {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(e),
                    match noun {
                        "bit" => {
                            format!("bit {v} is outside `{lo}..{hi}` of this {len}-bit vector")
                        }
                        "instance" => format!(
                            "instance {v} is outside `{lo}..{hi}` of this {len}-instance array"
                        ),
                        _ => {
                            format!("index {v} is outside `{lo}..{hi}` of this {len}-element array")
                        }
                    },
                );
            }
        }
    }

    /// Check indexing of a type that supplies its own index contract rather than
    /// being a built-in array.
    pub(super) fn check_custom_index(
        &mut self,
        base: &Expr,
        index: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        // `std::fixed::ufixed[3..-4](x)`, an expanded `ufixed<8, 4>(x)`: a
        // family named by its path is the family's sized type, not a value
        // to index.
        if let Expr::Path(path) = base {
            if self
                .path_key(path)
                .is_some_and(|key| self.is_array_family(&key))
            {
                return;
            }
        }
        let base_ty = runtime_view(&self.type_of(base, sym));
        // A `String` indexes as text does: a `Char` (alloc proposal).
        if matches!(base_ty, Ty::Array { .. }) || self.is_string(&base_ty) {
            return;
        }
        let Some(owner) = self.type_kind_name(&base_ty) else {
            return;
        };
        if matches!(index, Expr::PartialRange { .. }) {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(index),
                format!(
                    "partial range indexing on `{owner}` has no declared bounds; use an explicit `left..right` range"
                ),
            );
            return;
        }
        let input = if matches!(index, Expr::Range { .. } | Expr::PartialRange { .. }) {
            self.type_kind_name(&self.ty_from_head("Range"))
        } else {
            self.type_kind_name(&self.type_of(index, sym))
        };
        let found = self
            .index_sigs
            .get(&("Index".to_string(), owner.clone()))
            .is_some_and(|sigs| {
                sigs.iter()
                    .any(|(i, _, _)| self.index_type_matches(i, input.as_deref(), &owner, &base_ty))
            });
        if !found {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(index),
                format!(
                    "indexing `{owner}` needs `impl Index<{}, Output> for {owner}`",
                    input.as_deref().unwrap_or("_"),
                ),
            );
        }
    }
}
