//! Expression type inference, and the type a view is backed by.

use super::*;

impl<'a> Checker<'a> {
    /// Intrinsic radix expansion keeps its source-declared result domain.
    pub(super) fn radix_literal_type(&self, base: char, digits: &str) -> Ty {
        if !crate::syntax::is_radix_prefix(base) {
            return Ty::Error;
        }
        let Some([target]) = self.prefix_types.get(&base.to_string()).map(Vec::as_slice) else {
            return Ty::Error;
        };
        let count = crate::syntax::radix_digits(digits).try_fold(0u32, |count, digit| {
            digit
                .is_digit(crate::syntax::radix_of(base))
                .then_some(())?;
            count.checked_add(1)
        });
        let Some(width) = count
            .filter(|count| *count != 0)
            .and_then(|count| count.checked_mul(crate::syntax::bits_per_digit(base)))
        else {
            return Ty::Error;
        };
        let Ty::Array {
            elem,
            family,
            len,
            low,
        } = self.ast_ty(target)
        else {
            return Ty::Error;
        };
        if !self.is_enum_ty(&elem) {
            return Ty::Error;
        }
        if len != 0 && len != width {
            return Ty::Error;
        }
        Ty::Array {
            elem,
            family,
            len: width,
            low,
        }
    }

    /// Whether a system event/history attribute can observe this type.
    /// Named values are classified from their resolved declaration instead of
    /// being accepted blindly (in particular, entity instances are not data).
    pub(super) fn is_digital_ty(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Void | Ty::Error => false,
            Ty::Named(id, _) => self
                .resolved
                .kind_of(*id)
                .is_some_and(|kind| matches!(kind, DefKind::Struct | DefKind::Enum)),
            Ty::Array { elem, .. } => self.is_digital_ty(elem),
            Ty::Tuple(elems) => elems.iter().all(|elem| self.is_digital_ty(elem)),
            _ => true,
        }
    }

    // --- type inference core ------------------------------------------------

    /// Best-effort type of an expression given the in-scope value table. Unknown
    /// or unsupported cases yield [`Ty::Error`], which suppresses dependent
    /// checks rather than producing a false positive.
    pub(super) fn type_of(&self, e: &Expr, sym: &HashMap<String, Ty>) -> Ty {
        let key = (
            e as *const Expr as usize,
            sym as *const HashMap<String, Ty> as usize,
        );
        if let Some(cached) = self.type_cache.borrow().get(&key).cloned() {
            return cached;
        }
        let ty = self.infer_type_of(e, sym);
        self.type_cache.borrow_mut().insert(key, ty.clone());
        self.expr_types
            .borrow_mut()
            .insert(expr_span(e), ty.clone());
        ty
    }

    /// Record what a constructor's values say of its type where nothing around
    /// it does: `match Some(7) { .. }`, `print!("{:?}", Some((1, Ok('1'))))`.
    pub(super) fn close_type(&self, e: &Expr, sym: &HashMap<String, Ty>) {
        if self.type_of(e, sym).contains_error() {
            self.closed_type(e, sym);
        }
    }

    fn closed_type(&self, e: &Expr, sym: &HashMap<String, Ty>) -> Ty {
        let open = self.type_of(e, sym);
        if !open.contains_error() {
            return open;
        }
        let closed = match e {
            Expr::Tuple { elems, .. } => {
                Ty::Tuple(elems.iter().map(|it| self.closed_type(it, sym)).collect())
            }
            Expr::Call {
                callee,
                args,
                qualifier: None,
                ..
            } => {
                let Expr::Path(path) = callee.as_ref() else {
                    return open;
                };
                let Some((method, ret)) = (path.segments.len() >= 2)
                    .then(|| self.associated_owner_key(path))
                    .flatten()
                    .and_then(|owner| self.method(owner, &path.segments.last()?.text))
                    .and_then(|method| Some((method, method.function.ret.as_ref()?)))
                else {
                    return open;
                };
                let mut bindings = HashMap::new();
                for parameter in &method.implementation.params.params {
                    let Some(id) = self.resolved.declared(parameter.name.span) else {
                        continue;
                    };
                    let given = method.parameters().zip(args).find(|(declared, _)| {
                        (declared.ty.as_ref()).is_some_and(|ty| self.is_direct_type_param(ty, id))
                    });
                    if let Some((_, argument)) = given {
                        bindings.insert(id, self.closed_type(argument, sym));
                    }
                }
                let saved = self.type_bindings.replace(bindings);
                let closed = self.ast_ty(ret);
                self.type_bindings.replace(saved);
                closed
            }
            _ => return open,
        };
        if !closed.contains_error() {
            self.record_type(e, closed.clone(), sym);
        }
        closed
    }

    /// The type an expression has for what is around it, instead of its own.
    pub(super) fn record_type(&self, e: &Expr, ty: Ty, sym: &HashMap<String, Ty>) {
        let key = (
            e as *const Expr as usize,
            sym as *const HashMap<String, Ty> as usize,
        );
        self.type_cache.borrow_mut().insert(key, ty.clone());
        self.expr_types.borrow_mut().insert(expr_span(e), ty);
    }

    /// Infer an expression's type without reporting; [`Self::check_expr`] reports.
    pub(super) fn infer_type_of(&self, e: &Expr, sym: &HashMap<String, Ty>) -> Ty {
        match e {
            // A numeric literal is `integer`, or `real` when it has a point.
            Expr::Int { text, .. } if text.contains('.') => Ty::Real,
            Expr::Int { .. } => Ty::Integer,
            Expr::IfExpr { then, els, .. } => self.joined_value_type(&[then, els], sym),
            Expr::Match { arms, .. } => {
                let values: Vec<&Expr> = arms.iter().filter_map(MatchArm::value_expr).collect();
                self.joined_value_type(&values, sym)
            }
            // A suffix defined by `impl Suffix for T` types the literal as T;
            // an unknown one is reported where the literal is checked.
            Expr::SuffixLit { suffix, .. } => {
                if let Some(targets) = self.suffix_types.get(&suffix.text) {
                    return match targets.as_slice() {
                        [implementation] => self.ast_ty(&implementation.target),
                        _ => Ty::Error,
                    };
                }
                Ty::Error
            }
            Expr::BitStrLit { base, digits, .. } => self.radix_literal_type(*base, digits),
            // A char literal defaults to `Char`; an annotation/target
            // overrides it (Bit/Logic/enum) via `assignable`.
            Expr::CharLit { .. } => Ty::Char,
            // A string literal is `string` = `[Char; N]`.
            Expr::StrLit { text, .. } => Ty::Array {
                elem: Box::new(Ty::Char),
                len: text.chars().count() as u32,
                family: None,
                low: 0,
            },
            Expr::Path(p) => {
                if let Some(ty) = self
                    .resolved
                    .resolved(p.span)
                    .filter(|id| self.resolved.kind_of(*id) == Some(DefKind::Const))
                    .and_then(|id| self.declarations.constant(id))
                    .map(|declaration| &declaration.ty)
                {
                    return self.ast_ty(ty);
                }
                if p.segments.len() == 1 {
                    sym.get(&p.segments[0].text).cloned().unwrap_or(Ty::Error)
                } else {
                    // `Enum::Variant` and Boolean literals carry their
                    // resolver-selected owner, including inherited variants.
                    self.declarations
                        .enum_owner(p)
                        .map_or_else(|| self.named_ty(p.span), Ty::named)
                }
            }
            Expr::SysAttr { base, attr, span } => match attr.text.as_str() {
                // `'event` has the registered Boolean type.
                "event" => self.bool_ty(),
                "old" => self.type_of(base, sym),
                "length" | "high" | "low" | "left" | "right" => {
                    // `integer::low`, `[Logic; 8]::length`: VHDL's type
                    // attributes, folded to their constant (#539).
                    if let Some(shape) = self.type_shape_value(base, attr, *span) {
                        return shape.map_or(Ty::Error, |(_, ty)| ty);
                    }
                    // A computed base's type is what `fold_value_lengths`
                    // reads its length from: `(a + b)::length` recorded none.
                    if !matches!(base.as_ref(), Expr::Path(_)) {
                        self.type_of(base, sym);
                    }
                    Ty::Integer
                }
                "ascending" => self.bool_ty(),
                name => self
                    .type_attr(base, name, sym)
                    .map_or(Ty::Error, |(_, _, ty)| ty),
            },
            Expr::Binary { op, lhs, rhs, .. } => {
                self.type_chosen_operands(lhs, rhs, sym);
                if is_comparison(op) {
                    return self.bool_ty();
                }
                let lhs_ty = self.type_of(lhs, sym);
                let rhs_ty = self.type_of(rhs, sym);
                // A character literal on the left is the right operand's
                // variant: `'1' and u` is a `Logic`, not a `Char` (#190).
                let lhs_ty = if matches!(lhs.as_ref(), Expr::CharLit { .. })
                    && matches!(rhs_ty, Ty::Named(_, _))
                    && self.assignable(&rhs_ty, lhs, sym)
                {
                    rhs_ty.clone()
                } else {
                    lhs_ty
                };
                // Mixed numbers promote (spec 3.17).
                if matches!(
                    op,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
                ) {
                    if let Some(promoted) = self.numeric_promotion(&lhs_ty, &rhs_ty) {
                        return promoted;
                    }
                }
                let op_str = crate::syntax::pretty::bin_op(op);
                let contextual_rhs = self.is_literal_of(&lhs_ty, rhs, sym);
                let numeric_kernel_coercion = matches!(
                    (&lhs_ty, &rhs_ty),
                    (
                        Ty::Array {
                            family: Some(_),
                            ..
                        },
                        Ty::Integer
                    )
                );
                if let Some(Some(output)) = self.operator_output(
                    op_str,
                    &lhs_ty,
                    &rhs_ty,
                    contextual_rhs || numeric_kernel_coercion,
                ) {
                    return output;
                }
                // Runtime lowering promotes either ordering of mixed
                // integer/real arithmetic to f64. This applies only to
                // arithmetic: a real shift count (or logical/custom operator)
                // does not turn the whole expression into a real value.
                if matches!(
                    op,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
                ) && (matches!(lhs_ty, Ty::Real) || matches!(rhs_ty, Ty::Real))
                {
                    return Ty::Real;
                }
                if matches!(op, BinOp::Custom { .. }) {
                    // A literal on the left takes the right operand's type
                    // (`255 xor a`), as the operator check accepts it.
                    if Self::is_contextual_literal(lhs) && self.assignable(&rhs_ty, lhs, sym) {
                        if let Some(Some(output)) =
                            self.operator_output(op_str, &rhs_ty, &rhs_ty, false)
                        {
                            return output;
                        }
                    }
                    // An operator lifted from the element (`for [T]`) gives
                    // the array: `(a xor b) xor c` read `a xor b` as an
                    // error and rejected the outer `xor`.
                    if let BinOp::Custom { symbol, .. } = op {
                        if is_liftable_array_key(symbol)
                            && self
                                .array_operand_element(&lhs_ty)
                                .zip(self.array_operand_element(&rhs_ty))
                                .is_some_and(|(left, right)| {
                                    self.checked_nominal_owner(left).is_some_and(|owner| {
                                        self.checked_nominal_owner(right) == Some(owner)
                                            && self.has_operator_impl(symbol, left)
                                    })
                                })
                        {
                            return lhs_ty;
                        }
                    }
                    return Ty::Error;
                }
                // An integer literal joins the other operand's numeric type
                // (`100 / r` with r: signed<8> is an signed<8>, via the std
                // `impl Div<signed> for integer`; `1 + n` with n: natural is
                // a natural).
                if matches!(lhs_ty, Ty::Integer)
                    && Self::is_contextual_literal(lhs)
                    && matches!(self.type_of(rhs, sym), Ty::Natural)
                {
                    return Ty::Natural;
                }
                if matches!(lhs_ty, Ty::Integer) {
                    if let r @ Ty::Array {
                        family: Some(_), ..
                    } = self.type_of(rhs, sym)
                    {
                        return r;
                    }
                }
                // A mixed-operand operator impl (`10 + 5i`) yields the
                // impl-owning operand's type.
                if !matches!(lhs_ty, Ty::Named(_, _)) {
                    if let Ty::Named(id, _) = self.type_of(rhs, sym) {
                        let has_impl = self.has_operator_capability(op_str, &Ty::named(id));
                        if has_impl {
                            return Ty::named(id);
                        }
                        // No impl: the operator error says so, and the
                        // recovery type keeps it from also failing as a
                        // mistyped initializer (`let z: Complex = 2 - a`).
                        if matches!(lhs_ty, Ty::Integer | Ty::Real)
                            && self.resolved.kind_of(id) == Some(DefKind::Struct)
                        {
                            return Ty::Error;
                        }
                    }
                }
                lhs_ty
            }
            Expr::Unary {
                op: UnOp::Not, rhs, ..
            } => {
                let rhs_ty = self.type_of(rhs, sym);
                self.unary_operator_output("not", &rhs_ty).unwrap_or(rhs_ty)
            }
            // `flip x`: its `UnaryOperator<"flip", Out>`'s result.
            Expr::Unary {
                op: UnOp::Custom { symbol, .. },
                rhs,
                ..
            } => {
                let rhs_ty = self.type_of(rhs, sym);
                let key = crate::syntax::ast::unary_operator_key(symbol);
                self.unary_operator_output(&key, &rhs_ty)
                    .unwrap_or(Ty::Error)
            }
            Expr::Unary { rhs, .. } => self.type_of(rhs, sym),
            // A name-less struct literal (`ty: None`) takes its type from the
            // assignment target, which `type_of` does not see here.
            Expr::Construct { ty, .. } => ty.as_ref().map(|t| self.ast_ty(t)).unwrap_or(Ty::Error),
            Expr::Tuple { elems, .. } => {
                Ty::Tuple(elems.iter().map(|elem| self.type_of(elem, sym)).collect())
            }
            // A concatenation is an anonymous packed Logic array, as wide as
            // its parts when each one's width is known: unsized, `{ a, b }`
            // of 4 and 8 bits was accepted into an `unsigned<10>` (#183).
            Expr::Concat { parts, .. } => {
                let len = parts
                    .iter()
                    .try_fold(0u32, |total, part| {
                        // Text is the elements it spells.
                        let text = match part {
                            Expr::CharLit { ch, .. } => Some(ch.to_string()),
                            _ => crate::types::consteval::literal_bits(part),
                        };
                        if let Some(text) = text {
                            let (_, element) = self.default_packed_word();
                            let count = u32::try_from(text.chars().count()).ok()?;
                            return match self.spells(&element, &text) {
                                true => total.checked_add(count),
                                false => None,
                            };
                        }
                        let ty = self.type_of(part, sym);
                        if !self.concatenable(&ty) {
                            return None;
                        }
                        let width = match ty {
                            Ty::Array { len, .. } if len > 0 => len,
                            Ty::Named(..) if self.implements_role(&ty, "logic_encoding") => 1,
                            _ => return None,
                        };
                        total.checked_add(width)
                    })
                    .unwrap_or(0);
                // It has the type of its parts: joined arrays of bits are one too.
                let (mut family, element) = self.default_packed_word();
                let arrays = parts.iter().filter_map(|part| match part {
                    Expr::StrLit { .. } | Expr::BitStrLit { .. } => None,
                    part => match self.type_of(part, sym) {
                        Ty::Array { elem, family, .. } => {
                            Some(family.is_none() && *elem == element)
                        }
                        _ => None,
                    },
                });
                let arrays: Vec<bool> = arrays.collect();
                if !arrays.is_empty() && arrays.iter().all(|plain| *plain) {
                    family = None;
                }
                Ty::Array {
                    elem: Box::new(element),
                    family,
                    len,
                    low: 0,
                }
            }
            // An array literal: element type from the first element, length
            // from the count.
            Expr::Array { elems, .. } => {
                let elem = elems
                    .first()
                    .map(|e| self.type_of(e, sym))
                    .unwrap_or(Ty::Error);
                Ty::Array {
                    elem: Box::new(elem),
                    len: elems.len() as u32,
                    family: None,
                    low: 0,
                }
            }
            Expr::Repeat { value, count, .. } => {
                let (len, low) = self.index_shape(count);
                Ty::Array {
                    elem: Box::new(self.type_of(value, sym)),
                    len,
                    family: None,
                    low,
                }
            }
            Expr::Range { .. } | Expr::PartialRange { .. } => {
                self.resolved.lang("range").map_or(Ty::Error, Ty::named)
            }
            Expr::Index { base, index, .. } => {
                let base_ty = runtime_view(&self.type_of(base, sym), self.resolved.lang("vec"));
                let is_range = matches!(
                    index.as_ref(),
                    Expr::Range { .. } | Expr::PartialRange { .. }
                );
                // `s[i]` of a `String` is one of its characters, `s[a..b]`
                // a `String`.
                if self.is_string(&base_ty) {
                    return if is_range { base_ty } else { Ty::Char };
                }
                match &base_ty {
                    Ty::Array {
                        elem,
                        family,
                        len: base_len,
                        low: base_low,
                    } if is_range => {
                        // A bound is a literal or a named constant: `x[0..HI]`
                        // typed as width 0, assignable to any width (#661).
                        let lit = |e: &Expr| self.constant_value(e);
                        // An open end of an element array's slice (`s[2..]` of
                        // a `[Char; 5]`) is the array's own: the slice is sized
                        // too, rather than read as a runtime `[T]`.
                        let open = || {
                            let Expr::PartialRange { lo, hi, .. } = index.as_ref() else {
                                return None;
                            };
                            let (left, right) = self.declared_array_labels(base).or_else(|| {
                                if family.is_some() {
                                    return None;
                                }
                                let offset = base_len.checked_sub(1)?;
                                Some((*base_low, base_low.checked_add(i64::from(offset))?))
                            })?;
                            let bound = |given: &Option<Box<Expr>>, default| match given {
                                Some(given) => lit(given),
                                None => Some(default),
                            };
                            Some((bound(lo, left)?, bound(hi, right)?))
                        };
                        // In a testbench an unsized `[T]` is a runtime array,
                        // and so is its slice: sized, `let c: [Char] =
                        // r[1..3]` gave `c` fixed storage for a handle.
                        let runtime = self.in_testbench.get() && family.is_none() && *base_len == 0;
                        let width = if runtime {
                            0
                        } else {
                            match index.as_ref() {
                                Expr::Range { lo, hi, .. } => {
                                    lit(lo).zip(lit(hi)).and_then(|(left, right)| {
                                        u32::try_from(left.abs_diff(right)).ok()?.checked_add(1)
                                    })
                                }
                                _ => None,
                            }
                            .or_else(|| {
                                let (left, right) = open()?;
                                u32::try_from(left.abs_diff(right).checked_add(1)?).ok()
                            })
                            .unwrap_or(0)
                        };
                        // A range is a slice at any width: `v[0..0]` is a
                        // one-element vector, as `v(0 downto 0)` is in VHDL and
                        // `&v[0..1]` in Rust; `v[0]` is the element. Decaying
                        // it broke generic code at `W = 1` (#199).
                        // A fixed or float format's slice keeps its binary
                        // point: `x[0..-2]` of a `ufixed<8, 4>` is a
                        // `ufixed<3, 2>`, its lowest label `-2` (#301).
                        // An array's slice keeps its labels, as in VHDL.
                        let low = if (*base_low < 0 || family.is_none()) && width > 0 {
                            let bounds = match index.as_ref() {
                                Expr::Range { lo, hi, .. } => lit(lo).zip(lit(hi)),
                                Expr::PartialRange { .. } => open(),
                                _ => None,
                            };
                            bounds.map_or(0, |(left, right)| left.min(right))
                        } else {
                            0
                        };
                        Ty::Array {
                            elem: elem.clone(),
                            family: *family,
                            len: width,
                            low,
                        }
                    }
                    Ty::Array { elem, .. } if !is_range => {
                        // An unconstrained array (`len` 0: a runtime string or
                        // `[T]`) checks its bounds when the test runs.
                        if self
                            .constant_value(index)
                            .zip(self.known_index_bounds(base, &base_ty))
                            .is_some_and(|(index, (low, high))| index < low || index > high)
                        {
                            Ty::Error
                        } else {
                            elem.as_ref().clone()
                        }
                    }
                    _ => self
                        .index_contracts(&base_ty, "index")
                        .iter()
                        .find_map(|implementation| {
                            let expected = self.index_contract_type(implementation, &base_ty, 0);
                            self.assignable(&expected, index, sym)
                                .then(|| self.index_contract_type(implementation, &base_ty, 1))
                        })
                        .unwrap_or(Ty::Error),
                }
            }
            // Conversion expressions type as their target (spec 3.17):
            // `unsigned<16>(x)`, `signed<8>(x)`, `integer(x)`, `resize(x, n)`.
            Expr::Call {
                callee,
                type_args,
                args,
                qualifier,
                span,
                ..
            } => {
                if args.is_empty() {
                    if let Some(target) =
                        consteval::Source::new(&self.declarations).default_target(callee, type_args)
                    {
                        return self.ast_ty(&target);
                    }
                }
                // `S(1)`, `G<8>(1)`, `model::S(1)` of a newtype, whose
                // operators are looked up by it.
                if let Expr::Path(path) = callee.as_ref() {
                    if (self.resolved.resolved(path.span)).is_some_and(|id| self.is_newtype(id)) {
                        let head = Type::Path(path.clone());
                        return self.ast_ty(&match type_args.is_empty() {
                            true => head,
                            false => Type::Generic {
                                base: Box::new(head),
                                args: type_args.clone(),
                                span: *span,
                            },
                        });
                    }
                }
                if let Some(target) = self.array_conversion(callee, args, sym) {
                    return target;
                }
                match callee.as_ref() {
                    Expr::Index { base, index, .. } => {
                        let head = match base.as_ref() {
                            Expr::Path(path) => self.resolved.resolved(path.span),
                            _ => None,
                        };
                        let (w, low) = self.index_shape(index);
                        match head.filter(|owner| self.is_array_family(*owner)) {
                            Some(head) => Ty::Array {
                                elem: Box::new(self.array_element_ty(head)),
                                family: Some(head),
                                len: w,
                                low,
                            },
                            None => Ty::Error,
                        }
                    }
                    Expr::Path(p) if p.segments.len() == 1 => match self.path_ty(p) {
                        // `unsigned(v)` is as long as the vector it converts.
                        Ty::Named(id, _)
                        | Ty::Array {
                            family: Some(id),
                            len: 0,
                            ..
                        } if self.converted_length(id, args, sym).is_some() => Ty::Array {
                            elem: Box::new(self.array_element_ty(id)),
                            family: Some(id),
                            len: self.converted_length(id, args, sym).unwrap_or(0),
                            low: 0,
                        },
                        // A named struct/enum: a `From` conversion, typed as the
                        // target (fn calls and kernel conversions fall through).
                        target @ Ty::Named(id, _)
                            if self.resolved.kind_of(id).is_some_and(|kind| {
                                matches!(kind, DefKind::Struct | DefKind::Enum)
                            }) =>
                        {
                            if type_args.is_empty() {
                                target
                            } else {
                                self.ast_ty(&Type::Generic {
                                    base: Box::new(Type::Path(p.clone())),
                                    args: type_args.clone(),
                                    span: *span,
                                })
                            }
                        }
                        target @ (Ty::Integer | Ty::Natural | Ty::Real | Ty::Char) => target,
                        // `W(1)` of `struct W(unsigned<8>)`, whose operators
                        // are looked up by it.
                        target @ Ty::Array {
                            family: Some(_),
                            len: 1..,
                            ..
                        } if type_args.is_empty() => target,
                        // Resize keeps the argument's element and nominal family.
                        _ if p.segments[0].text == "resize" && self.function_id(p).is_none() => {
                            // A named width too: `resize(v, WIDTH)` (#239).
                            let w = args
                                .get(1)
                                .and_then(|width| self.constant_value(width))
                                .unwrap_or(0)
                                .max(0) as u32;
                            let (elem, family) = match args.first().map(|a| self.type_of(a, sym)) {
                                Some(Ty::Array { elem, family, .. }) => (elem, family),
                                _ => (Box::new(self.default_packed_word().1), None),
                            };
                            Ty::Array {
                                elem,
                                family,
                                len: w,
                                low: 0,
                            }
                        }
                        _ => self.free_call_return_type(p, args, sym),
                    },
                    Expr::Path(path) if path.segments.len() >= 2 => {
                        let name = &path.segments[path.segments.len() - 1].text;
                        let owner = self.associated_owner_key(path);
                        let specialized = qualifier
                            .as_deref()
                            .map(|qualifier| self.ast_ty(qualifier))
                            .or_else(|| self.associated_owner_ty(path))
                            .and_then(|applied| self.specialized_static(&applied, name))
                            .or_else(|| self.static_overload(owner, name, args, sym));
                        match specialized
                            .or_else(|| owner.and_then(|owner| self.method(owner, name)))
                        {
                            // `ufixed<6, 2>::resize(x)`: the applied type is
                            // `Self`, and so is a result of the bare family.
                            Some(method) => match method.function.ret.as_ref() {
                                Some(ret) if qualifier.is_some() => {
                                    let applied = qualifier
                                        .as_deref()
                                        .map_or(Ty::Error, |qualifier| self.ast_ty(qualifier));
                                    if matches!(ret, Type::Path(_)) && self.type_owner(ret) == owner
                                    {
                                        applied
                                    } else {
                                        let result = self.ast_ty_for_method(ret, &applied, method);
                                        sized_as(result, &applied)
                                    }
                                }
                                Some(ret) => self.ast_ty_for_method(
                                    ret,
                                    &self.associated_owner_ty(path).unwrap_or(Ty::Error),
                                    method,
                                ),
                                None => Ty::Void,
                            },
                            None if name == "default"
                                && matches!(self.associated_owner_ty(path),
                                Some(Ty::Named(id, _)) if self.resolved.lang("vec") == Some(id)) =>
                            {
                                Ty::Array {
                                    elem: Box::new(Ty::Error),
                                    len: 0,
                                    family: None,
                                    low: 0,
                                }
                            }
                            None if matches!(name.as_str(), "default" | "new") => self
                                .associated_conversion_ty(path)
                                .unwrap_or_else(|| self.free_call_return_type(path, args, sym)),
                            None => self.free_call_return_type(path, args, sym),
                        }
                    }
                    // A method call `recv.method(args)` types as the method's
                    // declared return type (spec 3.20); the receiver's type head
                    // selects the impl. An unknown method or a `self`-only method
                    // (no return) is opaque (`Error` suppresses further checks).
                    Expr::Field { base, field, .. } => {
                        let recv = self.type_of(base, sym);
                        let method = self
                            .specialized_receiver_method(&recv, &field.text)
                            .map(|method| (method, None))
                            .or_else(|| {
                                self.receiver_method_head(base, &recv)
                                    .and_then(|h| self.method(h, &field.text))
                                    .map(|method| (method, None))
                            })
                            .or_else(|| {
                                let (backing, head) = self.receiver_method_backing(base, &recv)?;
                                let method = self.method(head, &field.text)?;
                                Some((method, Some(backing)))
                            })
                            .or_else(|| {
                                let method = self.blanket_method(&field.text)?;
                                Some((method, None))
                            });
                        match method {
                            Some((method, backing)) => match &method.function.ret {
                                Some(ret) => self.ast_ty_for_method(
                                    ret,
                                    backing.as_ref().unwrap_or(&recv),
                                    method,
                                ),
                                None => Ty::Void,
                            },
                            None => Ty::Error,
                        }
                    }
                    _ => Ty::Error,
                }
            }
            // A data field access (`p.data`, `self.data`): the field's declared
            // type. This was `Ty::Error`, which suppresses every check that
            // consults it — so the strict assignment-width rule had nothing to
            // compare and `self.data = wide` truncated a 16-bit value into an
            // 8-bit field in silence.
            Expr::Field { base, field, .. } => {
                let recv = self.type_of(base, sym);
                // A tuple position, `t.0`.
                if let Ty::Tuple(elems) = &recv {
                    return field
                        .text
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| elems.get(index).cloned())
                        .unwrap_or(Ty::Error);
                }
                match self.applied_field_type(&recv, &field.text) {
                    Some(ty) => ty,
                    // An instance's port (`dut.z`): its declared type. As an
                    // error it read untyped, and `print!("{}", dut.z)` of an
                    // aggregate port found no way to print it.
                    None => self
                        .entity_id(&recv)
                        .and_then(|id| self.entities.get(&id))
                        .and_then(|ports| ports.iter().find(|port| port.name == field.text))
                        .map(|port| port.ty.clone())
                        .unwrap_or(Ty::Error),
                }
            }
        }
    }

    /// Render the selected backing for the still-legacy method registries.
    pub(super) fn view_backing(&self, ty: &Ty) -> Option<String> {
        self.type_key(self.view_backing_type(ty)?)
    }

    /// Retain the selected target's resolver spans instead of recovering a type
    /// from the compatibility layout name. Checked applied views carry their
    /// specific declaration rather than the shared lexical overload group.
    pub(super) fn view_backing_type(&self, ty: &Ty) -> Option<&Type> {
        let Ty::Named(view, _) = ty else {
            return None;
        };
        self.declarations.view(*view).map(|view| &view.target)
    }
}

impl Checker<'_> {
    /// The written type a base names, when it names one: `integer`,
    /// `Byte` (an alias), `[Logic; 8]`, `unsigned<7..0>`.
    pub(super) fn written_type_base(&self, base: &Expr) -> Option<Type> {
        let root = match base {
            Expr::Path(path) => path,
            Expr::Index { base: inner, .. } => match inner.as_ref() {
                Expr::Path(path) => path,
                _ => return None,
            },
            // `ufixed<8, 4>()`, which `ufixed<8, 4>::low` reads (#893).
            Expr::Call {
                callee,
                type_args,
                qualifier: None,
                args,
                bang: false,
                span,
            } if args.is_empty() => match callee.as_ref() {
                // A format family's arguments are its bounds by now:
                // `ufixed[3..-4]()`.
                Expr::Index { .. } if type_args.is_empty() => {
                    return self.written_type_base(callee);
                }
                Expr::Path(path)
                    if !type_args.is_empty()
                        && self
                            .resolved
                            .resolved(path.span)
                            .and_then(|id| self.resolved.kind_of(id))
                            .is_some_and(|kind| {
                                matches!(kind, DefKind::Struct | DefKind::TypeAlias)
                            }) =>
                {
                    return Some(Type::Generic {
                        base: Box::new(Type::Path(path.clone())),
                        args: type_args.clone(),
                        span: *span,
                    });
                }
                _ => return None,
            },
            _ => return None,
        };
        let id = self.resolved.resolved(root.span)?;
        let names_type = match self.resolved.kind_of(id)? {
            DefKind::Builtin => matches!(
                self.resolved.builtin_name(id),
                Some("integer" | "natural" | "real" | "Char")
            ),
            DefKind::Struct | DefKind::Enum | DefKind::TypeAlias => true,
            _ => false,
        };
        if !names_type {
            return None;
        }
        GenericArg::Positional(base.clone()).as_type()
    }

    /// `integer::low`, `integer<0..255>::high` (through an alias),
    /// `natural::high`, `[Logic; 8]::length`, `unsigned<7..0>::left`: a type's
    /// shape attributes, as VHDL's `T::low`, recorded as the constant they
    /// read. They lowered to an invalid value (#539). `None` when `base` is
    /// not a type; a type with no such attribute (`real::low`) is reported.
    /// Record the constant a type's shape attribute reads, or report one
    /// the type does not have. Called from `check_expr`; `None` when `base`
    /// is not a type.
    pub(super) fn type_shape_attribute(
        &mut self,
        base: &Expr,
        attr: &Ident,
        span: Span,
    ) -> Option<Ty> {
        match self.type_shape_value(base, attr, span)? {
            Some((value, ty)) => {
                self.type_attr_reads.insert(span, value);
                Some(ty)
            }
            None => {
                self.error(
                    codes::TYPE_MISMATCH,
                    span,
                    format!(
                        "`{}::{}` has no value: a type's `::{}` is defined for {}",
                        crate::syntax::pretty::expr_string(base),
                        attr.text,
                        attr.text,
                        if attr.text == "length" {
                            "array types"
                        } else {
                            "integer and array types"
                        }
                    ),
                );
                Some(Ty::Error)
            }
        }
    }

    /// The constant a type's shape attribute reads and its type: `Some(None)`
    /// when `base` is a type without that attribute, `None` when it is no
    /// type.
    pub(super) fn type_shape_value(
        &self,
        base: &Expr,
        attr: &Ident,
        span: Span,
    ) -> Option<Option<(Expr, Ty)>> {
        let written = self.written_type_base(base)?;
        let resolved = self.declarations.normalize_type(&written)?;
        let int = |value: i128| -> Expr {
            let magnitude = Expr::Int {
                text: value.unsigned_abs().to_string(),
                span,
            };
            if value >= 0 {
                return magnitude;
            }
            // `0 - n`; `i64::MIN` as `(0 - (2^63 - 1)) - 1`, which no literal
            // overflows.
            let zero = Expr::Int {
                text: "0".to_string(),
                span,
            };
            let sub = |lhs: Expr, rhs: Expr| Expr::Binary {
                op: BinOp::Sub,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            };
            if value == i128::from(i64::MIN) {
                let one = Expr::Int {
                    text: "1".to_string(),
                    span,
                };
                let max = Expr::Int {
                    text: i64::MAX.to_string(),
                    span,
                };
                return sub(sub(zero, max), one);
            }
            sub(zero, magnitude)
        };
        let name = attr.text.as_str();
        let (left, right, result) = match self.ast_ty(resolved.as_ref()) {
            Ty::Integer => {
                let (low, high) = self
                    .declared_range(resolved.as_ref())
                    .unwrap_or((i64::MIN, i64::MAX));
                (i128::from(low), i128::from(high), Ty::Integer)
            }
            Ty::Natural => match self.declared_range(resolved.as_ref()) {
                Some((low, high)) => (i128::from(low), i128::from(high), Ty::Natural),
                None => (0, i128::from(u64::MAX), Ty::Natural),
            },
            Ty::Array { len, low, .. } if len > 0 => {
                // A written range keeps its direction; a width counts up.
                let range = match resolved.as_ref() {
                    Type::Indexed {
                        index: Some(index), ..
                    } => match index.as_ref() {
                        Expr::Range { lo, hi, .. } => self.const_int(lo).zip(self.const_int(hi)),
                        _ => None,
                    },
                    _ => None,
                };
                let (left, right) =
                    range.unwrap_or((i128::from(low), i128::from(low) + i128::from(len) - 1));
                (left, right, Ty::Integer)
            }
            _ => return Some(None),
        };
        let value = match name {
            "left" => left,
            "right" => right,
            "high" => left.max(right),
            "low" => left.min(right),
            _ if matches!(result, Ty::Natural)
                || !matches!(self.ast_ty(resolved.as_ref()), Ty::Array { .. }) =>
            {
                return Some(None);
            }
            _ => left.abs_diff(right) as i128 + 1,
        };
        Some(Some((int(value), result)))
    }
}

/// `ty` with each unsized word of `applied`'s family as `applied`: the
/// `unsigned` of `-> Option<unsigned>` in `unsigned<8>::f(x)`, as that of
/// `-> unsigned` is.
pub(crate) fn sized_as(ty: Ty, applied: &Ty) -> Ty {
    let Ty::Array {
        family: Some(family),
        len: len @ 1..,
        low,
        ..
    } = applied
    else {
        return ty;
    };
    match ty {
        Ty::Array {
            family: Some(own),
            len: 0,
            elem,
            ..
        } if own == *family => Ty::Array {
            elem,
            len: *len,
            family: Some(own),
            low: *low,
        },
        Ty::Named(id, Some(arguments)) => {
            let arguments = (arguments.iter().cloned())
                .map(|(slot, argument)| match argument {
                    TypeArgument::Type(ty) => (slot, TypeArgument::Type(sized_as(ty, applied))),
                    value => (slot, value),
                })
                .collect();
            Ty::Named(id, Some(arguments))
        }
        Ty::Tuple(elements) => Ty::Tuple(
            (elements.into_iter())
                .map(|element| sized_as(element, applied))
                .collect(),
        ),
        ty => ty,
    }
}
