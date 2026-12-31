//! Indexing: operand types, constant bounds, width fit, and custom `Index`
//! implementations.

use super::*;

impl<'a> Checker<'a> {
    pub(super) fn register_index_contract(&mut self, path: &Path, implementation: &'a ImplDecl) {
        let Some(hook) = self.resolved.resolved(path.span) else {
            return;
        };
        if !matches!(self.resolved.lang_of(hook), Some("index" | "index_assign")) {
            return;
        }
        let hook = self.trait_capability_id(hook);
        if let Some(owner) = self.written_nominal_owner(&implementation.target) {
            self.index_sigs
                .entry((hook, owner))
                .or_default()
                .push(implementation);
        }
    }

    pub(super) fn index_contracts(&self, receiver: &Ty, role: &str) -> &[&'a ImplDecl] {
        let Some(hook) = self.resolved.lang(role) else {
            return &[];
        };
        self.checked_nominal_owner(receiver)
            .and_then(|owner| self.index_sigs.get(&(hook, owner)))
            .map_or(&[], Vec::as_slice)
    }

    /// Instantiate the selected overload without erasing widths, values or tuple shape.
    pub(super) fn index_contract_type(
        &self,
        implementation: &ImplDecl,
        owner: &Ty,
        position: usize,
    ) -> Ty {
        let Some(contract) = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .and_then(|id| self.declarations.trait_decl(id))
        else {
            return Ty::Error;
        };
        let Some(parameter) = contract
            .params
            .params
            .get(position)
            .and_then(|parameter| self.resolved.declared(parameter.name.span))
        else {
            return Ty::Error;
        };
        let Ok(arguments) = self
            .declarations
            .arguments(&contract.params, &implementation.trait_args)
        else {
            return Ty::Error;
        };
        arguments.type_argument(parameter).map_or(Ty::Error, |ty| {
            self.ast_ty_for_impl(ty, owner, implementation)
        })
    }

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

    /// A number stored in a vector of `len` elements must be one it has: 200 is
    /// no `signed<8>` and -1 no `unsigned<8>`. One written in hexadecimal,
    /// octal or binary is a bit pattern: `0xFF` is -1 in a `signed<8>`.
    pub(super) fn check_vector_number(
        &mut self,
        v: i128,
        lhs: &Ty,
        family: DefId,
        len: u32,
        value: &Expr,
    ) {
        let pattern = matches!(value, Expr::Int { text, .. }
            if text.starts_with("0x") || text.starts_with("0b") || text.starts_with("0o"));
        let Some((1, signed)) = numeric_rung(self.resolved, family).filter(|_| !pattern) else {
            return self.check_fits_width(v, len, expr_span(value));
        };
        if !(1..=127).contains(&len) {
            return;
        }
        let (low, high) = match signed {
            true => (-(1i128 << (len - 1)), (1i128 << (len - 1)) - 1),
            false => (0, i128::MAX >> (127 - len)),
        };
        if v < low || v > high {
            let ty = self.ty_display(lhs);
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(value),
                format!("`{v}` does not fit in {ty}, which holds {low} to {high}"),
                "a hexadecimal or binary literal is a bit pattern, and a written conversion \
                 of a variable keeps the low bits"
                    .to_string(),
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
        consteval::integer(e, |_| None)
            .ok()
            .and_then(|n| i64::try_from(n).ok())
    }

    /// A literal or named integer constant's value (`300`, `OFFSET + 1`):
    /// the width, bound and division checks read named constants too, and
    /// `let k: unsigned<8> = LIMIT` with `LIMIT = 300` stored 44 (#233).
    pub(super) fn constant_value(&self, e: &Expr) -> Option<i64> {
        self.const_int(e).and_then(|n| i64::try_from(n).ok())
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
                for bound in [lo, hi] {
                    self.check_index_value(bound, sym, "range bound");
                    self.check_folds(bound, constants::Use::Slice);
                }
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

    /// Written labels for a resolved constant or a local, in source order.
    pub(super) fn declared_array_labels(&self, base: &Expr) -> Option<(i64, i64)> {
        if let Expr::Path(path) = base {
            if let Some(constant) = self.declarations.constant_path(path) {
                return self.declared_index_bounds(&constant.ty);
            }
        }
        if let Expr::Call { callee, .. } = base {
            if let Expr::Path(path) = callee.as_ref() {
                if let Some(result) = self
                    .function_id(path)
                    .and_then(|id| self.callee_declaration(id))
                    .and_then(|function| function.ret.as_ref())
                    .and_then(|ty| self.declared_index_bounds(ty))
                {
                    return Some(result);
                }
            }
        }
        // A slice keeps the labels of what it is taken from.
        if let Expr::Index { base, index, .. } = base {
            let (lo, hi) = match index.as_ref() {
                Expr::Range { lo, hi, .. } => (Some(lo), Some(hi)),
                Expr::PartialRange { lo, hi, .. } => (lo.as_ref(), hi.as_ref()),
                _ => return None,
            };
            let open = self.declared_array_labels(base);
            return Some((
                lo.map_or(open.map(|(left, _)| left), |lo| self.constant_value(lo))?,
                hi.map_or(open.map(|(_, right)| right), |hi| self.constant_value(hi))?,
            ));
        }
        declared_labels_of(base, &self.array_bounds)
    }

    /// The labels a variable of the open type `declared` (`[T]`, `unsigned`)
    /// has from its value, as in VHDL.
    pub(super) fn value_labels(
        &self,
        declared: &Ty,
        value: &Expr,
        sym: &HashMap<String, Ty>,
    ) -> Option<(i64, i64)> {
        if !matches!(declared, Ty::Array { len: 0, .. }) {
            return None;
        }
        self.declared_array_labels(value).or_else(|| {
            let ty = self.type_of(value, sym);
            let plain = matches!(ty, Ty::Array { family: None, .. });
            self.known_index_bounds(value, &ty).filter(|_| plain)
        })
    }

    /// Inference and diagnostics consume the same array index domain.
    pub(super) fn known_index_bounds(&self, base: &Expr, ty: &Ty) -> Option<(i64, i64)> {
        let Ty::Array { len, low, .. } = ty else {
            return None;
        };
        self.declared_array_labels(base)
            .map(|(left, right)| (left.min(right), left.max(right)))
            .or_else(|| {
                let offset = len.checked_sub(1)?;
                Some((*low, low.checked_add(i64::from(offset))?))
            })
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
        let ty = self.type_of(base, sym);
        let Some((lo, hi)) = self.known_index_bounds(base, &ty) else {
            return;
        };
        let noun = match &ty {
            Ty::Array {
                family: Some(_), ..
            } => "bit",
            Ty::Array { elem, .. } if self.is_entity_ty(elem) => "instance",
            _ => "element",
        };
        if hi < lo {
            return; // parametric: not known yet
        }
        let len = i128::from(hi) - i128::from(lo) + 1;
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
            if self.is_array_family_path(path) {
                return;
            }
        }
        let base_ty = runtime_view(&self.type_of(base, sym), self.resolved.lang("vec"));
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
        let input = self.type_kind_name(&self.type_of(index, sym));
        let found = self
            .index_contracts(&base_ty, "index")
            .iter()
            .any(|implementation| {
                let expected = self.index_contract_type(implementation, &base_ty, 0);
                self.assignable(&expected, index, sym)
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
