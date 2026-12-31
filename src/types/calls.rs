//! Calls: conversion and format arity, return types, argument contracts,
//! callee resolution, and instance placement.

use super::*;

impl<'a> Checker<'a> {
    /// Resolve `Matrix<T, R, C>(rows)` from the nominal result and the
    /// source impl's original binders, never from a wildcard array key.
    pub(super) fn check_applied_array_from(&mut self, call: &Expr, sym: &HashMap<String, Ty>) {
        let Expr::Call {
            callee,
            type_args,
            args,
            qualifier: None,
            bang: false,
            span,
        } = call
        else {
            return;
        };
        let (Expr::Path(path), [operand]) = (callee.as_ref(), args.as_slice()) else {
            return;
        };
        if type_args.is_empty() || self.function_id(path).is_some() {
            return;
        }
        let written = Type::Generic {
            base: Box::new(Type::Path(path.clone())),
            args: type_args.clone(),
            span: *span,
        };
        let target = self.ast_ty(&written);
        let Ty::Named(owner, _) = &target else { return };
        let Some(role) = self.resolved.lang("from") else {
            return;
        };
        let mut selected = None;
        let mut ambiguous = false;
        let mut has_array = false;
        let mut has_other = false;
        for implementation in self.declarations.implementations_for(*owner) {
            if implementation
                .trait_
                .as_ref()
                .and_then(|path| self.resolved.resolved(path.span))
                != Some(role)
            {
                continue;
            }
            let Some(source) = implementation
                .trait_args
                .first()
                .and_then(GenericArg::as_type)
            else {
                continue;
            };
            if !self
                .declarations
                .normalize_type(&source)
                .is_some_and(|ty| matches!(ty.as_ref(), Type::Indexed { vector: false, .. }))
            {
                has_other = true;
                continue;
            }
            has_array = true;
            let written = match operand {
                Expr::Array { elems, .. } => u32::try_from(elems.len()).ok(),
                Expr::Repeat { count, .. } => Some(self.index_shape(count).0),
                _ => None,
            };
            let concrete = if let Some(length) = written {
                let mut expected = self.ast_ty_for_impl(&source, &target, implementation);
                // In `Vec<T>([...])`, the result binds T, but only the
                // literal supplies the impl's N. Keep contextual element
                // typing (notably String) while retaining the actual extent.
                if let Ty::Array {
                    len, family: None, ..
                } = &mut expected
                {
                    if *len == 0 {
                        *len = length;
                    }
                }
                self.assignable(&expected, operand, sym).then_some(expected)
            } else {
                let actual = self.type_of(operand, sym);
                self.with_impl_operand_scope(
                    &target,
                    implementation,
                    Some((&source, &actual)),
                    || {
                        Self::assign_type_matches(&self.ast_ty(&source), &actual)
                            .then_some(actual.clone())
                    },
                )
                .flatten()
            };
            let Some(source) = concrete
                .filter(|ty| matches!(ty, Ty::Array { family: None, .. }) && !ty.contains_error())
            else {
                continue;
            };
            let Some(function) = implementation.items.iter().find_map(|item| match item {
                ImplItem::Fn(function) if function.name.text == "from" => {
                    self.resolved.declared(function.name.span)
                }
                _ => None,
            }) else {
                continue;
            };
            if selected.is_some() {
                ambiguous = true;
                break;
            }
            selected = Some(ArrayFromCall {
                source,
                target: target.clone(),
                function,
            });
        }
        if ambiguous {
            self.error(
                codes::TYPE_MISMATCH,
                *span,
                "more than one array conversion matches this call".into(),
            );
        } else if let Some(selected) = selected {
            self.array_from_calls.insert(*span, selected);
        } else if has_array && !has_other {
            let actual = self.type_of(operand, sym);
            if !actual.contains_error() {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(operand),
                    format!("no array conversion from `{}` to `{}` matches the declared element type and dimensions",
                        self.ty_display(&actual), self.ty_display(&target)),
                );
            }
        }
    }

    /// `unsigned({ v, u })` joins values of one type, as a concatenation that is
    /// stored does: a part of another is converted first.
    pub(super) fn check_joined_argument(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let [argument @ Expr::Concat { .. }] = args else {
            return;
        };
        let mut head = callee;
        while let Expr::Index { base, .. } = head {
            head = base;
        }
        let family = matches!(head, Expr::Path(path)
            if self.resolved.resolved(path.span).is_some_and(|id| self.is_array_family(id)));
        if !family && self.array_conversion(callee, args, sym).is_none() {
            return;
        }
        let joined = self.type_of(argument, sym);
        for (part, _) in self.family_conflicts(&joined, argument, sym) {
            let shown = crate::syntax::pretty::expr_string(part);
            let ty = self.type_of(part, sym);
            let message = format!(
                "a concatenation joins values of one type, and `{shown}` is `{}`",
                self.ty_display(&ty)
            );
            let help = "convert it where it is joined, e.g. `unsigned(v)` or `[Logic](u)`";
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(part),
                message,
                help.to_string(),
            );
        }
    }

    /// The length of `unsigned(v)`: that of `v`. `None` where the argument has
    /// none, or the family needs a format to say what its bits are.
    pub(super) fn converted_length(
        &self,
        family: DefId,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) -> Option<u32> {
        let [argument] = args else { return None };
        if !self.is_array_family(family)
            || numeric_rung(self.resolved, family).is_some_and(|(rung, _)| rung != 1)
        {
            return None;
        }
        // `unsigned("0101")` is the four elements its text spells.
        let made = Ty::Array {
            elem: Box::new(self.array_element_ty(family)),
            len: 0,
            family: Some(family),
            low: 0,
        };
        if let Some(ty) = self.literal_type(argument, &made) {
            self.record_type(argument, ty, sym);
        }
        match self.type_of(argument, sym) {
            Ty::Array { elem, len, .. } if *elem == self.array_element_ty(family) && len > 0 => {
                Some(len)
            }
            _ => None,
        }
    }

    /// `unsigned("01a1")`: text that makes a vector spells its elements.
    pub(super) fn check_spelled_argument(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let [argument @ Expr::StrLit { text, .. }] = args else {
            return;
        };
        let head = match callee {
            Expr::Index { base, .. } => base.as_ref(),
            callee => callee,
        };
        let family = match head {
            Expr::Path(path) => self.resolved.resolved(path.span),
            _ => None,
        };
        let element = match self.array_conversion(callee, args, sym) {
            Some(Ty::Array { elem, .. }) => *elem,
            _ => match family {
                Some(id) if self.is_array_family(id) => self.array_element_ty(id),
                _ => return,
            },
        };
        let Ty::Named(id, _) = element else { return };
        let Some(wrong) = (text.chars()).find(|ch| !self.enum_has_char_variant(id, *ch)) else {
            return;
        };
        self.error(
            codes::TYPE_MISMATCH,
            expr_span(argument),
            format!("`{wrong}` is no value of `{}`", self.ty_display(&element)),
        );
    }

    /// The array that `[T; N](x)` or `[T](x)` gives: an unsized one is as long
    /// as `x`. `None` for any other call.
    pub(super) fn array_conversion(
        &self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        let [argument] = args else { return None };
        let mut target = match callee {
            Expr::Index { .. } => self.ast_ty(&self.written_type_base(callee)?),
            Expr::Array { elems, .. } => {
                let [element @ Expr::Path(_)] = elems.as_slice() else {
                    return None;
                };
                Ty::Array {
                    elem: Box::new(self.ast_ty(&self.written_type_base(element)?)),
                    len: 0,
                    family: None,
                    low: 0,
                }
            }
            _ => return None,
        };
        let Ty::Array {
            len, family: None, ..
        } = &mut target
        else {
            return None;
        };
        if *len == 0 {
            if let Ty::Array { len: own, .. } = self.type_of(argument, sym) {
                *len = own;
            }
        }
        Some(target)
    }

    /// Check `[T; N](x)` and record the `From` it calls, as a value stored
    /// through an `Assign` is. Whether the call is one: an array of elements
    /// that no `From` makes has no constructor.
    pub(super) fn check_array_conversion(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) -> bool {
        let Some(target) = self.array_conversion(callee, args, sym) else {
            return false;
        };
        let argument = &args[0];
        let mut unsized_target = target.clone();
        if let Ty::Array { len, .. } = &mut unsized_target {
            *len = 0;
        }
        let makes_these = self.array_from_sigs.values().any(|implementation| {
            Self::assign_type_matches(&self.ast_ty(&implementation.target), &unsized_target)
        });
        if !makes_these {
            return false;
        }
        // A literal is read as the array it fills, and an array as itself. A
        // vector of the same elements is another type, though it may fit.
        let from = self.type_of(argument, sym);
        let vector = matches!(
            from,
            Ty::Array {
                family: Some(_),
                ..
            }
        );
        // Joined bits and text are of no family of their own yet.
        let open = matches!(argument, Expr::Concat { .. })
            && self.family_conflicts(&target, argument, sym).is_empty();
        if (!vector || open) && self.assignable(&target, argument, sym) {
            self.record_type(argument, target.clone(), sym);
            self.type_literals(&target, argument, LiteralSite::Typed, sym);
            if let Some(ty) = self.literal_type(argument, &target) {
                self.record_type(argument, ty, sym);
            }
            return true;
        }
        if from.contains_error() {
            return false;
        }
        let mut selected = None;
        for (function, implementation) in &self.array_from_sigs {
            let source = implementation
                .trait_args
                .first()
                .and_then(GenericArg::as_type);
            let Some(source) = source else { continue };
            if !Self::assign_type_matches(&self.ast_ty(&implementation.target), &unsized_target) {
                continue;
            }
            let fits = self.with_impl_operand_scope(
                &unsized_target,
                implementation,
                Some((&source, &from)),
                || Self::assign_type_matches(&self.ast_ty(&source), &from),
            );
            if fits == Some(true) {
                selected = Some(*function);
                break;
            }
        }
        let keys = (self.conversion_key(&target)).zip(self.conversion_key(&from));
        let (Some(function), Some((target_key, source_key))) = (selected, keys) else {
            // Text that spells other elements is reported by its character.
            if matches!((argument, &target), (Expr::StrLit { text, .. }, Ty::Array { elem, .. })
                if !self.spells(elem, text))
            {
                return true;
            }
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                format!(
                    "no conversion from `{}` to `{}`",
                    self.ty_display(&from),
                    self.ty_display(&target).replace("; 0]", "]")
                ),
                "`[T; N](x)` needs an `impl From<S> for [T]`".to_string(),
            );
            return true;
        };
        if let (Ty::Array { len, .. }, Ty::Array { len: own, .. }) = (&target, &from) {
            if *len != 0 && *own != 0 && len != own {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    expr_span(argument),
                    format!(
                        "width mismatch: `{}` has {len} elements but `{}` has {own}",
                        self.ty_display(&target),
                        self.ty_display(&from)
                    ),
                    "write the array without a length to take the value's, or `resize` the value"
                        .to_string(),
                );
                return true;
            }
        }
        self.conversions.insert(
            expr_span(argument),
            Conversion {
                source: from,
                target,
                function,
                target_key,
                source_key,
            },
        );
        true
    }

    /// Reject a named conversion unless its exact source/target pair is
    /// provided by `From` or by a total nominal derivation. Hardware lowering
    /// used to perform this check as a side effect, which meant test-only
    /// process code bypassed it and failed much later in the simulator.
    pub(super) fn check_conversion_route(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let [argument] = args else { return };
        let Expr::Path(path) = callee else { return };
        if self.function_id(path).is_some() {
            return;
        }
        let target_ty = self.path_ty(path);
        let Some(target) = self.type_kind_name(&target_ty) else {
            return;
        };
        if !self.is_struct_ty(&target_ty) && !self.is_enum_ty(&target_ty) {
            return;
        }
        // Nominal packed-array newtypes use the same explicit raw-resize
        // constructor as their underlying family (`Byte(201)`). They are not
        // trait conversions and therefore have no `From` route to validate.
        if self.is_packed_array_newtype(&target_ty) {
            return;
        }
        let source_ty = self.type_of(argument, sym);
        // A newtype over a number is made of what the number is made of, and
        // `integer(bits)` has no `From`: by its bits or by its value?
        // Nor is an array one `Bit`.
        let bits = matches!(&source_ty, Ty::Array { family: None, elem, .. } if **elem != Ty::Char)
            && (self.is_enum_ty(&target_ty) || self.is_number_newtype(&target_ty));
        let source = match bits {
            true => Some(self.ty_display(&source_ty)),
            false => self.type_kind_name(&source_ty),
        };
        let Some(source) = source else {
            return;
        };
        if self.conversion_exists(&target_ty, &source_ty) {
            return;
        }
        self.error_with_help(
            codes::TYPE_MISMATCH,
            expr_span(callee),
            format!(
                "no conversion from `{}` to `{}`",
                self.key_leaf(&source),
                self.key_leaf(&target)
            ),
            "`T(x)` needs an `impl From<S> for T`, or a derivation chain between the two types; conversions are never implicit".to_string(),
        );
    }

    /// `unsigned<4>(pkt)`, `integer(arr)`: a vector family or kernel type
    /// built from a struct or an unpacked array needs a `From` for that pair,
    /// as a struct or enum target does; without one it passed the checker
    /// and had no hardware form, or reread the bytes in a test (#327).
    /// `unsigned(v)` of a `[Logic]` stays: std declares it.
    pub(super) fn check_composite_conversion(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let [argument] = args else { return };
        let path = match callee {
            Expr::Path(path) => path,
            Expr::Index { base, .. } => match base.as_ref() {
                Expr::Path(path) => path,
                _ => return,
            },
            _ => return,
        };
        let target_ty = self.path_ty(path);
        if !matches!(
            target_ty,
            Ty::Integer
                | Ty::Natural
                | Ty::Real
                | Ty::Char
                | Ty::Array {
                    family: Some(_),
                    ..
                }
        ) {
            return;
        }
        if let Expr::Path(path) = callee {
            if self.function_id(path).is_some() {
                return;
            }
        }
        // A named value only: a literal reads through its target (`B("0110")`),
        // and typing a computed argument here ahead of the call's own check
        // would fix its type out of context. What this lookup records is
        // taken back, for the same reason.
        // A place built from names (`pkts[0]`, `pkt.inner`) and a struct
        // literal naming its type (`Pkt { .. }`) have a fixed type too; they
        // passed unchecked (#474).
        fn fixed_type(e: &Expr) -> bool {
            match e {
                Expr::Path(_) => true,
                Expr::Field { base, .. } | Expr::Index { base, .. } => fixed_type(base),
                Expr::Construct { ty, .. } => ty.is_some(),
                _ => false,
            }
        }
        // No number is in a text or a tuple, which were read as their bits.
        let scalar = !matches!(target_ty, Ty::Array { .. });
        let shown = crate::syntax::pretty::expr_string(callee);
        if let Some(what) = match argument {
            Expr::StrLit { .. } if scalar => Some("a text"),
            Expr::Tuple { .. } => Some("a tuple"),
            _ => None,
        } {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                format!("no conversion from {what} to `{shown}`"),
                "convert its elements one by one".to_string(),
            );
            return;
        }
        if !fixed_type(argument) {
            return;
        }
        let key = (
            argument as *const Expr as usize,
            sym as *const HashMap<String, Ty> as usize,
        );
        let span = expr_span(argument);
        let cached = self.type_cache.borrow().contains_key(&key);
        let recorded = self.expr_types.borrow().has(span);
        let instantiated = self.expr_types.borrow().contains_key(&span);
        let source_ty = self.type_of(argument, sym);
        if !cached {
            self.type_cache.borrow_mut().remove(&key);
        }
        if !recorded {
            self.expr_types.borrow_mut().forget(span, instantiated);
        }
        let composite = match &source_ty {
            text if self.is_string(text) => true,
            Ty::Tuple(_) => true,
            Ty::Named(id, _) => self
                .declarations
                .structure(*id)
                .is_some_and(|structure| !structure.fields.is_empty()),
            Ty::Array { family: None, .. } => self.checked_conversion_head(&source_ty).is_some(),
            _ => false,
        };
        if !composite || self.has_explicit_conversion(&target_ty, &source_ty, true) {
            return;
        }
        self.error_with_help(
            codes::TYPE_MISMATCH,
            expr_span(callee),
            format!(
                "no conversion from `{}` to `{}`",
                self.ty_display(&source_ty),
                crate::syntax::pretty::expr_string(callee)
            ),
            "`T(x)` needs an `impl From<S> for T`; build the value from the struct's fields \
             or the array's elements"
                .to_string(),
        );
    }

    /// Whether `target(x)` is defined for an `x` of type `source`: an
    /// `impl From<source> for target`, or a total nominal derivation.
    pub(super) fn conversion_exists(&self, target: &Ty, source: &Ty) -> bool {
        use super::conversion_heads::ConversionHead::Definition;
        matches!((self.checked_conversion_head(target), self.checked_conversion_head(source)),
            (Some(Definition(a)), Some(Definition(b))) if a == b)
            || self.has_explicit_conversion(target, source, true)
            || self.enum_conversion_is_total(target, source)
            || self.struct_conversion_is_total(target, source)
    }

    /// Whether `ty` is a newtype over `integer`, `natural` or `real`, however
    /// deep.
    fn is_number_newtype(&self, ty: &Ty) -> bool {
        let mut current = ty.clone();
        let mut seen = HashSet::new();
        while let Ty::Named(owner, _) = current {
            let base = self
                .declarations
                .structure(owner)
                .and_then(super::keys::newtype_base);
            let Some(base) = base.filter(|_| seen.insert(owner)) else {
                return false;
            };
            current = self.ast_ty(base);
        }
        matches!(current, Ty::Integer | Ty::Natural | Ty::Real)
    }

    /// A chain-connected enum conversion is total only when every source
    /// variant also exists in the target domain.
    fn enum_conversion_is_total(&self, target: &Ty, source: &Ty) -> bool {
        let (Ty::Named(target, _), Ty::Named(source, _)) = (target, source) else {
            return false;
        };
        let ancestor = |ancestor: DefId, descendant: DefId| {
            let mut current = descendant;
            let mut seen = HashSet::new();
            while let Some(base) = self.declarations.enum_base(current) {
                if !seen.insert(current) {
                    return false;
                }
                if base == ancestor {
                    return true;
                }
                current = base;
            }
            false
        };
        let connected = ancestor(*target, *source) || ancestor(*source, *target);
        connected
            && self
                .enum_values
                .members(*source)
                .zip(self.enum_values.members(*target))
                .is_some_and(|(source, target)| {
                    source
                        .iter()
                        .all(|(variant, _)| target.iter().any(|(member, _)| member == variant))
                })
    }

    /// A derived struct can always project to its base. Constructing in the
    /// other direction is representation-total only across fieldless newtype
    /// links such as `struct time(integer)`.
    fn struct_conversion_is_total(&self, target: &Ty, source: &Ty) -> bool {
        let ancestor = |descendant: &Ty, base: &Ty, fieldless: bool| {
            let mut current = descendant.clone();
            let mut seen = HashSet::new();
            while let Ty::Named(owner, _) = current {
                if !seen.insert(owner) {
                    return false;
                }
                let Some(structure) = self.declarations.structure(owner) else {
                    return false;
                };
                if fieldless && !structure.fields.is_empty() {
                    return false;
                }
                let Some(parent) = structure.base.as_ref() else {
                    return false;
                };
                current = self.ast_ty(parent);
                if &current == base {
                    return true;
                }
            }
            false
        };
        ancestor(source, target, false) || ancestor(target, source, true)
    }

    /// Compile-time fit check for conversion expressions with constant
    /// arguments: the value must be representable in the target container.
    pub(super) fn check_conversion_fit(&mut self, callee: &Expr, args: &[Expr], site: &Expr) {
        // Target family + width from the conversion callee shape.
        let width = match callee {
            Expr::Index { base, index, .. } => {
                let Expr::Path(path) = base.as_ref() else {
                    return;
                };
                if !self.is_array_family_path(path) {
                    return;
                }
                // A named constant or constant expression (`unsigned<W>`)
                // is checked as its value is: only a literal was (#438).
                match self.const_int(index).and_then(|w| i64::try_from(w).ok()) {
                    Some(w) => w,
                    None => return,
                }
            }
            Expr::Path(p)
                if p.segments.last().is_some_and(|name| name.text == "resize")
                    && self.function_id(p).is_none() =>
            {
                match args
                    .get(1)
                    .and_then(|width| self.const_int(width))
                    .and_then(|w| i64::try_from(w).ok())
                {
                    Some(w) => w,
                    None => return,
                }
            }
            _ => return,
        };
        // A width the layout cannot hold: `resize(x, -5)` underflowed into a
        // 4-billion-bit slice, or left the testbench unlowered (#172).
        if width < 1 || u32::try_from(width).is_err() {
            let at = match callee {
                Expr::Index { index, .. } => expr_span(index),
                _ => args
                    .get(1)
                    .map(expr_span)
                    .unwrap_or_else(|| expr_span(site)),
            };
            self.error(
                codes::TYPE_MISMATCH,
                at,
                if width < 1 {
                    format!("a width must be at least 1, not {width}")
                } else {
                    format!(
                        "width {width} exceeds the compiler layout maximum of {}",
                        u32::MAX
                    )
                },
            );
            return;
        }
        if width > 64 {
            return;
        }
        let Some(v) = args
            .first()
            .filter(|arg| !self.packed_value(arg))
            .and_then(|arg| self.const_int(arg).or_else(|| Self::fit_literal(arg)))
        else {
            return;
        };
        self.check_fits_width(v, width as u32, expr_span(site));
    }

    /// `T()` is explicit default construction and `T(value)` is conversion;
    /// no type constructor accepts more than one value. Several lowerers read
    /// only `args.first()`, so extra arguments otherwise vanished silently.
    pub(super) fn check_conversion_arity(&mut self, callee: &Expr, args: &[Expr]) {
        if args.len() <= 1 {
            return;
        }
        let is_conversion = match callee {
            Expr::Path(path) => {
                let Some(name) = path.segments.last().map(|segment| &segment.text) else {
                    return;
                };
                let associated = self
                    .associated_owner_key(path)
                    .is_some_and(|owner| self.has_method(owner, name));
                !associated
                    && self.function_id(path).is_none()
                    && self.conversion_ty(path).is_some()
            }
            Expr::Index { base, .. } => {
                matches!(base.as_ref(), Expr::Path(path) if self.conversion_ty(path).is_some())
            }
            _ => false,
        };
        if is_conversion {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                format!(
                    "a type constructor takes zero or one argument, but {} were given",
                    args.len()
                ),
            );
        }
    }

    /// `print!("{} {}", x)` silently rendered an empty slot, and a spare
    /// argument was silently dropped — in a testbench that is exactly where a
    /// wrong value costs you debugging time. Checking the shared source
    /// contract here keeps every Process IR consumer consistent.
    pub(super) fn check_format_arity(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let name = match callee {
            Expr::Path(p) if p.segments.len() == 1 => p.segments[0].text.as_str(),
            _ => return,
        };
        // `assert!`/`warn!(cond, "msg", args..)` and `write!(f, "msg", args..)`
        // put the format string second.
        let fmt_at = match name {
            "print" | "format" => 0,
            "assert" | "assert_eq" | "assert_ne" | "warn" | "write" => 1,
            _ => return,
        };
        let Some(Expr::StrLit { text, span }) = args.get(fmt_at) else {
            return;
        };
        for message in crate::syntax::format::errors(text) {
            self.error(codes::TYPE_MISMATCH, *span, message);
        }
        let want = crate::syntax::format::arity(text);
        let have = args.len().saturating_sub(fmt_at + 1);
        if want != have {
            self.error(
                codes::TYPE_MISMATCH,
                *span,
                format!("format string takes {want} argument(s) but {have} were given"),
            );
            return;
        }
        let specs = crate::syntax::format::parts(text)
            .into_iter()
            .filter_map(|part| match part {
                crate::syntax::format::FormatPart::Placeholder(spec) => Some(spec),
                crate::syntax::format::FormatPart::Text(_) => None,
            });
        for (spec, argument) in specs.zip(&args[fmt_at + 1..]) {
            self.close_type(argument, sym);
            self.check_format_spec(&spec, argument, sym);
        }
    }

    /// A spec asks for a notation the argument's type cannot have: hex of a
    /// real, or a precision on text or an enum. Numbers, vectors, and types
    /// with their own `Display` take every spec.
    fn check_format_spec(
        &mut self,
        spec: &crate::syntax::format::FormatSpec,
        argument: &Expr,
        sym: &HashMap<String, Ty>,
    ) {
        let ty = self.type_of(argument, sym);
        let text = match &ty {
            Ty::Char => true,
            Ty::Array {
                elem, family: None, ..
            } => matches!(elem.as_ref(), Ty::Char),
            _ => false,
        };
        let enumeration = matches!(&ty, Ty::Named(id, _)
            if self.resolved.kind_of(*id) == Some(crate::resolve::DefKind::Enum));
        let message = if spec.kind.is_radix() && matches!(ty, Ty::Real) {
            Some("a radix form (`x`, `X`, `b`, `o`) writes integers; this argument is a `real`")
        } else if (text || enumeration)
            && (spec.precision.is_some()
                || !matches!(
                    spec.kind,
                    crate::syntax::format::FormatKind::Display
                        | crate::syntax::format::FormatKind::Debug
                ))
        {
            Some("a precision or number notation applies to numbers; this argument is not one")
        } else {
            None
        };
        if let Some(message) = message {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(argument),
                message.to_string(),
            );
        }
    }

    /// Render a type for a diagnostic, resolving a named struct/enum/entity to
    /// its declared name. The free `ty_name` has no definition table, so it can
    /// only say "a named type" — never show that to a user.
    pub(super) fn ty_display(&self, t: &Ty) -> String {
        match t {
            Ty::Named(id, arguments) => {
                let name = self
                    .resolved
                    .def(*id)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| self.ty_name(t));
                // A value argument tells two instances apart, so it is shown:
                // `SrcPkt<8>`, not a bare `SrcPkt` for both (#779). Type
                // arguments alone are not: diagnostics name `Source`.
                match arguments {
                    Some(arguments)
                        if arguments
                            .iter()
                            .any(|(_, argument)| matches!(argument, TypeArgument::Value(_))) =>
                    {
                        format!(
                            "{name}<{}>",
                            arguments
                                .iter()
                                .map(|(_, argument)| self.type_argument_display(argument))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                    _ => name,
                }
            }
            // A length of 0 is a family whose width is not known here (a
            // width-generic parameter): its name says it, not `sfixed[0]`.
            Ty::Array {
                elem: _,
                len: 0,
                family: Some(family),
                ..
            } => self.family_name(*family).to_string(),
            // A format family (`struct ufixed<W, F>([Logic; W - F - 1 .. 0 - F])`)
            // shows its parameters: the length and the fraction width.
            Ty::Array {
                elem: _,
                len,
                family: Some(family),
                low,
            } if *low < 0
                || numeric_rung(self.resolved, *family).is_some_and(|(rung, _)| rung > 1) =>
            {
                format!("{}<{len}, {}>", self.family_name(*family), -low)
            }
            Ty::Array {
                elem: _,
                len,
                family: Some(family),
                ..
            } => {
                // A vector family's width is written `unsigned<8>`.
                format!("{}<{len}>", self.family_name(*family))
            }
            Ty::Array {
                elem,
                len,
                family: None,
                ..
            } => format!("[{}; {len}]", self.ty_display(elem)),
            Ty::Tuple(elems) => format!(
                "({})",
                elems
                    .iter()
                    .map(|elem| self.ty_display(elem))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            _ => self.ty_name(t),
        }
    }

    /// [`ty_name`] with this checker's family keys.
    pub(super) fn ty_name(&self, t: &Ty) -> String {
        ty_name(t, &|family| self.definition_key(family).unwrap_or_default())
    }

    /// Resolve a declared free-function return at its call site. Concrete
    /// returns are direct; a bare generic return (`-> T`) takes the type
    /// inferred from the corresponding value parameter.
    pub(super) fn free_call_return_type(
        &self,
        path: &Path,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) -> Ty {
        let name = path
            .segments
            .last()
            .map(|segment| segment.text.as_str())
            .unwrap_or("");
        let Some(function) = self.function_id(path) else {
            return self.runtime_call_return_type(name);
        };
        let Some(declaration) = self.callee_declaration(function) else {
            return self.runtime_call_return_type(name);
        };
        let Some(declared) = &declaration.ret else {
            return Ty::Void;
        };
        self.call_return_type(declared, function, args, sym)
    }

    /// One declared return type at a call site: a bare generic parameter
    /// (`T`) takes the type of the argument it was declared for, also as a
    /// position of a returned tuple (`-> (T, T)`).
    fn call_return_type(
        &self,
        declared: &Type,
        function: DefId,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) -> Ty {
        match declared {
            Type::Tuple { elems, .. } => Ty::Tuple(
                elems
                    .iter()
                    .map(|elem| self.call_return_type(elem, function, args, sym))
                    .collect(),
            ),
            // `-> [T; 2]`: an array of a bound parameter. It typed as an array
            // of errors, and `make_arr(42)[0]` did not lower (#204).
            Type::Indexed {
                base,
                index: Some(index),
                ..
            } if self.mentions_type_param(base, function) => {
                let elem = self.call_return_type(base, function, args, sym);
                match (
                    elem,
                    self.const_int(index)
                        .and_then(|len| u32::try_from(len).ok()),
                ) {
                    (Ty::Error, _) | (_, None) => Ty::Error,
                    (elem, Some(len)) => Ty::Array {
                        elem: Box::new(elem),
                        family: None,
                        len,
                        low: 0,
                    },
                }
            }
            // `-> unsigned<W>` of `fn id<W: integer>(x: unsigned<W>)`: `W`
            // is the length of the argument declared with it (#386).
            Type::Indexed {
                base,
                index: Some(index),
                vector,
                span,
            } if self.value_generic(index, function).is_some() => {
                let parameter = self.value_generic(index, function).unwrap();
                let Some(declaration) = self.callee_declaration(function) else {
                    return Ty::Error;
                };
                let length = declaration
                    .params
                    .iter()
                    .filter(|p| !p.is_self)
                    .zip(args)
                    .find_map(|(parameter_decl, argument)| {
                        let Some(Type::Indexed {
                            index: Some(declared),
                            ..
                        }) = parameter_decl.ty.as_ref()
                        else {
                            return None;
                        };
                        (self.value_generic(declared, function) == Some(parameter))
                            .then(|| match self.type_of(argument, sym) {
                                Ty::Array { len, .. } => Some(len),
                                _ => None,
                            })
                            .flatten()
                    });
                let Some(length) = length else {
                    return self.ast_ty(declared);
                };
                self.ast_ty(&Type::Indexed {
                    base: base.clone(),
                    vector: *vector,
                    index: Some(Box::new(Expr::Int {
                        text: length.to_string(),
                        span: *span,
                    })),
                    span: *span,
                })
            }
            Type::Path(path) if path.segments.len() == 1 => {
                let Some(parameter_id) = self.resolved.resolved(path.span) else {
                    return self.ast_ty(declared);
                };
                match self.declarations.module_function(function) {
                    Some(declaration)
                        if declaration.generics.params.iter().any(|parameter| {
                            self.resolved.declared(parameter.name.span) == Some(parameter_id)
                        }) =>
                    {
                        // Bound where it appears in a parameter, directly
                        // (`x: T`) or as an element (`arr: [T; 4]`, `p: (T, U)`).
                        self.infer_type_argument(declaration, parameter_id, args, sym)
                            .unwrap_or(Ty::Error)
                    }
                    _ => self.ast_ty(declared),
                }
            }
            // `-> Option<unsigned<W>>`, `-> Option<T>`: each type argument
            // bound as a bare return type is. Unbound, `W` was left open,
            // and the result had no width.
            Type::Generic { .. } => {
                let Ty::Named(id, Some(mut arguments)) = self.ast_ty(declared) else {
                    return self.ast_ty(declared);
                };
                let unchanged = || Ty::Named(id, Some(arguments.clone()));
                let Some(normalized) = self.declarations.normalize_type(declared) else {
                    return unchanged();
                };
                let Type::Generic { args: written, .. } = normalized.as_ref() else {
                    return unchanged();
                };
                let Some(parameters) = self.declarations.layout_params(id) else {
                    return unchanged();
                };
                let Ok(written) = self.declarations.arguments(parameters, written) else {
                    return unchanged();
                };
                for position in 0..arguments.len() {
                    let (parameter, argument) = &arguments[position];
                    let (Some(ty), TypeArgument::Type(current)) =
                        (written.type_argument(*parameter), argument)
                    else {
                        continue;
                    };
                    let bound = self.call_return_type(ty, function, args, sym);
                    if !matches!(bound, Ty::Error) && &bound != current {
                        std::sync::Arc::make_mut(&mut arguments)[position].1 =
                            TypeArgument::Type(bound);
                    }
                }
                Ty::Named(id, Some(arguments))
            }
            _ => self.ast_ty(declared),
        }
    }

    /// A width variable must be this function's original integer parameter.
    fn value_generic(&self, index: &Expr, function: DefId) -> Option<DefId> {
        let Expr::Path(path) = index else {
            return None;
        };
        let id = self.resolved.resolved(path.span)?;
        self.declarations
            .function(function)?
            .generics
            .params
            .iter()
            .find(|parameter| self.resolved.declared(parameter.name.span) == Some(id))
            .and_then(|parameter| parameter.bound.as_ref())
            .filter(|bound| matches!(self.ast_ty(bound), Ty::Integer))
            .map(|_| id)
    }

    /// Prefer a known non-literal binding; preserve partial information when
    /// no complete argument is available, then fall back to contextual literals.
    pub(super) fn infer_type_argument(
        &self,
        declaration: &crate::syntax::ast::FnDecl,
        parameter: DefId,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        let mut inferred = None;
        let mut best = u8::MAX;
        for (declared, argument) in declaration
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
            .zip(args)
        {
            let Some(declared) = declared.ty.as_ref() else {
                continue;
            };
            let mut occurrences = Vec::new();
            self.type_param_occurrences(
                declared,
                &self.type_of(argument, sym),
                Some(argument),
                parameter,
                &mut occurrences,
            );
            for (ty, position) in occurrences {
                if matches!(ty, Ty::Error) {
                    continue;
                }
                let priority = if position.is_some_and(Self::is_contextual_literal) {
                    2
                } else if ty.contains_error() {
                    1
                } else {
                    0
                };
                if priority < best {
                    inferred = Some(ty);
                    best = priority;
                    if best == 0 {
                        return inferred;
                    }
                }
            }
        }
        inferred
    }

    /// What a resolved parameter stands for when `ty` takes an argument
    /// of type `argument`.
    pub(super) fn bind_type_param(&self, ty: &Type, argument: &Ty, parameter: DefId) -> Option<Ty> {
        match (ty, argument) {
            _ if self.is_direct_type_param(ty, parameter) => {
                (!matches!(argument, Ty::Error)).then(|| argument.clone())
            }
            (Type::Indexed { base, .. }, Ty::Array { elem, .. }) => {
                self.bind_type_param(base, elem, parameter)
            }
            (Type::Tuple { elems, .. }, Ty::Tuple(arguments)) => elems
                .iter()
                .zip(arguments)
                .find_map(|(elem, argument)| self.bind_type_param(elem, argument, parameter)),
            (Type::Generic { base, args, .. }, Ty::Named(owner, Some(actual))) => {
                let Type::Path(path) = base.as_ref() else {
                    return None;
                };
                if self.resolved.resolved(path.span) != Some(*owner) {
                    return None;
                }
                let params = self.declarations.layout_params(*owner)?;
                let applied = self.declarations.arguments(params, args).ok()?;
                actual.iter().find_map(|(id, argument)| match argument {
                    TypeArgument::Type(ty) => {
                        self.bind_type_param(applied.type_argument(*id)?, ty, parameter)
                    }
                    TypeArgument::Value(_) => None,
                })
            }
            _ => None,
        }
    }

    /// Whether `ty` names one of `function`'s type parameters.
    fn mentions_type_param(&self, ty: &Type, function: DefId) -> bool {
        let Some(declaration) = self.declarations.module_function(function) else {
            return false;
        };
        declaration.generics.params.iter().any(|parameter| {
            self.resolved
                .declared(parameter.name.span)
                .is_some_and(|parameter| {
                    self.bind_type_param(ty, &Ty::Integer, parameter).is_some()
                })
        })
    }

    /// Return contracts for compiler/runtime-provided functions which have no
    /// source `FnDecl`. Context-sized file reads deliberately remain unknown;
    /// their initializer target determines the result layout.
    pub(super) fn runtime_call_return_type(&self, name: &str) -> Ty {
        match name {
            "rand" | "randint" => Ty::Integer,
            "uniform" => Ty::Real,
            "exists" => self.bool_ty(),
            "seed" | "print" | "assert" | "assert_eq" | "assert_ne" | "warn" | "write"
            | "await" | "wait" | "tick" | "clock" | "stop" | "finish" => Ty::Void,
            "read" | "resize" => Ty::Error,
            // `format!`: a `String` (alloc proposal).
            "format" => self.resolved.lang("String").map_or(Ty::Error, Ty::named),
            _ => Ty::Error,
        }
    }

    /// A call to a *declared* function must pass one argument per parameter.
    /// Nothing checked this: a short call left a parameter unbound, and a short
    /// `extern "C"` call passed a garbage argument to real native code.
    /// Conversions, method calls and runtime-provided std functions have no
    /// declaration here and are skipped.
    pub(super) fn check_call_arity(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let Expr::Path(p) = callee else { return };
        let Some(name) = p.segments.last() else {
            return;
        };
        // Every type has a default, also the one a parameter stands for.
        if let [.., owner, _] = p.segments.as_slice() {
            let parameter = (self.resolved.resolved(owner.span))
                .and_then(|id| self.resolved.parameter_kind(id));
            if name.text == "default"
                && args.is_empty()
                && parameter == Some(crate::resolve::ParameterKind::Type)
            {
                return;
            }
        }
        if let Some(owner) = self.associated_owner_key(p) {
            if self.has_method(owner, &name.text)
                || (matches!(name.text.as_str(), "default" | "new")
                    && self.associated_conversion_ty(p).is_some())
            {
                return;
            }
        }
        let Some(function) = self.function_id(p) else {
            // No declaration here is normal for a conversion (`unsigned<8>(x)`,
            // `Logic(b)`) and for the runtime-provided std functions, and a
            // mistake for anything else — but the two were indistinguishable,
            // so a misspelled or unimported call passed every stage and failed
            // in the backend as "unsupported call `abs` in testbench
            // expression", blaming the emitter for a missing `use`.
            // `rising(clk)`: a method called as a free function. The checker
            // took any method name for one, which no lowering supports, and
            // hardware failed (E-P017) (#634). Methods are called on their
            // receiver (spec 3.20).
            // With no arguments too (`rising()`, `default()`), which no
            // lowering supports either; a `static fn` is called through its
            // type, not on a receiver (#710).
            let method_only = p.segments.len() == 1
                && self.callee_is_declared(p)
                && !self.callee_is_declared_as_function(p);
            if method_only {
                let shown = |arguments: &[Expr]| {
                    arguments
                        .iter()
                        .map(crate::syntax::pretty::expr_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let (message, help) = match self.static_method_owner(&name.text) {
                    Some(owner) => (
                        format!("`{}` is an associated function, not a function", name.text),
                        format!(
                            "call it through its type: `{}::{}({})`",
                            owner.map_or("Type".to_string(), |(owner, _)| {
                                self.key_leaf(&self.method_owner_name(owner)).to_string()
                            }),
                            name.text,
                            shown(args)
                        ),
                    ),
                    None => (
                        format!("`{}` is a method, not a function", name.text),
                        match args.split_first() {
                            Some((receiver, rest)) => format!(
                                "call it on its receiver: `{}.{}({})`",
                                crate::syntax::pretty::expr_string(receiver),
                                name.text,
                                shown(rest)
                            ),
                            None => format!("call it on its receiver: `value.{}()`", name.text),
                        },
                    ),
                };
                self.error_with_help(codes::UNKNOWN_NAME, expr_span(callee), message, help);
                return;
            }
            if !self.callee_is_declared(p) {
                self.error_with_help(
                    codes::UNKNOWN_NAME,
                    expr_span(callee),
                    format!("unknown function `{}`", name.text),
                    "declare it, or import it with `use` — a std function needs \
                     its module (`use std::math::abs;`)"
                        .to_string(),
                );
            }
            return;
        };
        let Some(declaration) = self.callee_declaration(function) else {
            return;
        };
        let receiver_member = self.methods.values().any(|method| {
            std::ptr::eq(method.function, declaration)
                && method.has_receiver()
                && !self.is_entity_ty(&self.ast_ty(&method.implementation.target))
        });
        if receiver_member && p.segments.len() == 1 {
            self.error_with_help(
                codes::INVALID_METHOD_CALL,
                expr_span(callee),
                format!(
                    "`{}` has a receiver, so a bare call cannot supply it",
                    name.text
                ),
                format!(
                    "call it on a value: `self.{}(...)` in a member with a receiver",
                    name.text
                ),
            );
            return;
        }
        let want = declaration
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
            .count();
        if args.len() != want {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                format!(
                    "`{}` takes {want} argument(s) but {} were given",
                    name.text,
                    args.len()
                ),
            );
            return;
        }
        self.check_call_arg_types(function, &name.text, args, sym);
    }

    /// Each argument must be assignable to its parameter, by the same rule an
    /// assignment uses. Only the count was checked, so a `real` handed to an
    /// `integer` parameter passed its f64 bits through as an integer, and a
    /// `signed<8>` passed its raw bit pattern — `abs(-5)` returned 251.
    pub(super) fn check_call_arg_types(
        &mut self,
        function: DefId,
        name: &str,
        args: &[Expr],
        sym: &HashMap<String, Ty>,
    ) {
        let Some(declaration) = self.callee_declaration(function) else {
            return;
        };
        // A generic callee binds its own parameters: inside an instantiation
        // (`f((x, x))` in `f<T>` with `T = integer`) the outer binding does
        // not apply to its `x: T`.
        let generic = self
            .declarations
            .module_function(function)
            .is_some_and(|declaration| !declaration.generics.params.is_empty());
        for (arg, parameter) in args.iter().zip(
            declaration
                .params
                .iter()
                .filter(|parameter| !parameter.is_self),
        ) {
            let Some(pty) = &parameter.ty else { continue };
            let saved = generic.then(|| self.type_bindings.replace(HashMap::new()));
            let want = self.ast_ty(pty);
            if let Some(saved) = saved {
                self.type_bindings.replace(saved);
            }
            // A generic parameter's own type is known only at the call.
            if want != Ty::Error {
                self.type_literals(&want, arg, LiteralSite::Typed, sym);
                self.check_value_range(pty, arg);
            }
            if self.check_struct_literal_for_ty(&want, arg, sym) {
                continue;
            }
            // `check_bits({ a, a })` with `a: [integer; 2]` (#218).
            if self.report_bitless_concat(&want, arg, sym) {
                continue;
            }
            if want == Ty::Error || self.site_assignable(&want, arg, sym) {
                continue;
            }
            let got = self.type_of(arg, sym);
            if got == Ty::Error {
                continue;
            }
            let got = self.stored_type(&want, arg, sym);
            let message = format!(
                "cannot pass {} to a {} parameter of `{name}` without an explicit conversion",
                self.ty_display(&got),
                self.ty_display(&want)
            );
            let help = format!(
                "wrap it in a conversion, e.g. `{}(...)`",
                self.ty_display(&want)
            );
            self.report_store_mismatch(message, &want, arg, Some(help), sym);
        }
    }

    /// Compiler/runtime-provided functions have no source `FnDecl`, so retain
    /// their complete public contract here: arity, argument domains, macro
    /// spelling, and removed migration forms. This keeps malformed calls from
    /// reaching Process IR lowering or the fixed runtime ABI.
    pub(super) fn check_runtime_call_contract(
        &mut self,
        callee: &Expr,
        type_args: &[GenericArg],
        args: &[Expr],
        bang: bool,
        sym: &HashMap<String, Ty>,
    ) {
        let Expr::Path(path) = callee else { return };
        let Some(name) = path.segments.last() else {
            return;
        };
        if let Some(owner) = self.associated_owner_key(path) {
            if self.has_method(owner, &name.text)
                || (matches!(name.text.as_str(), "default" | "new")
                    && self.associated_conversion_ty(path).is_some())
            {
                return;
            }
        }
        let function = name.text.as_str();
        // A source declaration shadows a runtime primitive with the same
        // leaf name (`fn read<Bus>(bus)` is common in protocol traits).
        if self.function_id(path).is_some() {
            if !type_args.is_empty() {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(callee),
                    "explicit call type arguments are currently reserved for `read<T>`".to_string(),
                );
            }
            return;
        }
        if function == "read" {
            if type_args.len() != 1 {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    expr_span(callee),
                    "`read` needs exactly one constructed type".to_string(),
                    "write `read<String>(\"text.txt\")` for UTF-8 text or `read<integer>(\"data.bin\")` for binary"
                        .to_string(),
                );
            } else if let Some(requested_type) = type_args[0].type_ref() {
                // `read<Vec<integer>>` reads a whole file; a `[T]` cannot
                // hold one, its length is fixed by its value (vec phase 5).
                let declared = self.ast_ty(requested_type);
                if let Ty::Array {
                    elem,
                    len: 0,
                    family: None,
                    ..
                } = &declared
                {
                    let help = if matches!(elem.as_ref(), Ty::Char) {
                        "read text as `read<String>(path)`".to_string()
                    } else {
                        format!(
                            "read a whole file as `read<Vec<{}>>(path)`",
                            self.ty_display(elem)
                        )
                    };
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        type_head_span(requested_type).unwrap_or(expr_span(callee)),
                        format!(
                            "`read<[{}]>` cannot hold a file of any length",
                            self.ty_display(elem)
                        ),
                        help,
                    );
                    return;
                }
                let requested = runtime_view(&declared, self.resolved.lang("vec"));
                // A runtime array's element: `integer`, a sized packed
                // numeric, or a fixed array of them (`[[unsigned<8>; 4]]`).
                fn element(ty: &Ty) -> bool {
                    match ty {
                        Ty::Integer => true,
                        Ty::Array {
                            len,
                            family: Some(_),
                            ..
                        } => *len > 0,
                        Ty::Array {
                            elem,
                            len,
                            family: None,
                            ..
                        } => *len > 0 && element(elem),
                        _ => false,
                    }
                }
                // `read<[Logic]>`: a character enum reads as text.
                let symbols = |ty: &Ty| matches!(ty, Ty::Named(id, _) if self.is_char_enum(*id));
                let supported = matches!(requested, Ty::Integer)
                    // `read<String>`: the file's text.
                    || self.is_string(&requested)
                    || matches!(
                        requested,
                        Ty::Array {
                            ref elem,
                            family: None,
                            ..
                        } if matches!(elem.as_ref(), Ty::Char)
                    )
                    || matches!(
                        requested,
                        Ty::Array {
                            len,
                            family: Some(_),
                            ..
                        } if len > 0
                    )
                    // `read<Vec<unsigned<16>>>`: as many elements as the file holds.
                    || matches!(
                        &requested,
                        Ty::Array {
                            elem,
                            len: 0,
                            family: None,
                            ..
                        } if element(elem) || symbols(elem)
                    );
                if !supported {
                    self.error(
                        codes::TYPE_MISMATCH,
                        type_head_span(requested_type).unwrap_or(expr_span(callee)),
                        "`read<T>` needs `String`, `integer`, a sized packed numeric type constructible from `integer`, a `Vec` of one or of fixed arrays of one (`Vec<T>`), or of a character enum such as `Logic` (read as text)"
                            .to_string(),
                    );
                }
            } else {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(callee),
                    "`read<T>` needs a type, not a value".to_string(),
                );
            }
        } else if !type_args.is_empty() && self.conversion_ty(path).is_none() {
            // A conversion names its target's arguments: `Vector<integer,
            // 3>([1, 2, 3])` as `unsigned<8>(x)` does.
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                "explicit call type arguments are currently reserved for `read<T>`".to_string(),
            );
        }
        if matches!(function, "tick" | "clock") {
            let replacement = if function == "tick" {
                "drive the clock and `await` each half-period explicitly"
            } else {
                "write `clk = not clk after <half-period>;`"
            };
            self.error_with_help(
                codes::UNKNOWN_NAME,
                expr_span(callee),
                format!("`{function}()` was removed"),
                replacement.to_string(),
            );
            return;
        }

        let exact = match function {
            "rand" | "uniform" | "stop" | "finish" => Some(0),
            "seed" | "exists" | "read" => Some(1),
            "randint" | "resize" => Some(2),
            _ => None,
        };
        if let Some(expected) = exact {
            if args.len() != expected {
                self.error(
                    codes::TYPE_MISMATCH,
                    expr_span(callee),
                    format!(
                        "`{function}` takes {expected} argument(s) but {} were given",
                        args.len()
                    ),
                );
                return;
            }
        } else if matches!(
            function,
            "print" | "assert" | "assert_eq" | "assert_ne" | "warn" | "write" | "format"
        ) && args.is_empty()
        {
            self.error(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                format!("`{function}!` needs at least one argument"),
            );
            return;
        } else if !matches!(
            function,
            "print"
                | "format"
                | "assert"
                | "assert_eq"
                | "assert_ne"
                | "warn"
                | "write"
                | "rand"
                | "uniform"
                | "stop"
                | "finish"
                | "seed"
                | "exists"
                | "read"
                | "await"
                | "randint"
                | "resize"
        ) {
            return;
        }

        if matches!(
            function,
            "print" | "assert" | "assert_eq" | "assert_ne" | "warn" | "write"
        ) && !bang
        {
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(callee),
                format!("`{function}` is a macro-like compiler primitive"),
                format!("write `{function}!(...)`"),
            );
            return;
        }

        match function {
            "seed" | "randint" => {
                for argument in args {
                    if !self.assignable(&Ty::Integer, argument, sym) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            expr_span(argument),
                            format!("`{function}` expects integer argument(s)"),
                        );
                    }
                }
            }
            "exists" | "read" => {
                let Some(argument) = args.first() else { return };
                // A testbench resolves any string path when it runs; a
                // hardware read happens at compile time and its lowering asks
                // for a literal.
                let path = self.type_of(argument, sym);
                let string = matches!(argument, Expr::StrLit { .. })
                    || self.is_string(&path)
                    || matches!(path, Ty::Array {
                        elem, family: None, ..
                    } if matches!(elem.as_ref(), Ty::Char));
                if !string {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        expr_span(argument),
                        format!("`{function}` needs a file path string"),
                        format!(
                            "write `{function}(\"path/to/file\")`, or pass a `String` or `[Char; N]`"
                        ),
                    );
                }
            }
            "print" | "format" => {
                let Some(format) = args.first() else { return };
                if !matches!(format, Expr::StrLit { .. }) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(format),
                        format!("`{function}!` needs a string-literal format"),
                    );
                }
            }
            "write" => {
                // `write!(f, "fmt", ..)` appends to a `Display::fmt` output.
                let formatter = self.type_of(&args[0], sym);
                let is_formatter = matches!(&formatter, Ty::Named(id, _)
                    if self.resolved.lang("formatter") == Some(*id));
                if !is_formatter && !self.is_string(&formatter) && !matches!(formatter, Ty::Error) {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        expr_span(&args[0]),
                        "`write!` writes to a `Formatter` or a `String`".to_string(),
                        "use it in `impl Display for T { fn fmt(f: Formatter) { write!(f, ..); } }`, \
                         append to a `String`, or print with `print!`"
                            .to_string(),
                    );
                }
                if !matches!(args.get(1), Some(Expr::StrLit { .. })) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(args.get(1).unwrap_or(&args[0])),
                        "`write!` needs a string-literal format after what it writes to"
                            .to_string(),
                    );
                }
            }
            // A time, an edge or a condition. `await 5;` was accepted as an
            // always-true condition and waited for nothing.
            "await" => {
                let Some(argument) = args.first() else {
                    return;
                };
                let delay = self.await_operand_is_time(argument, sym);
                // `await <condition> for <time>`: the timeout is a time and
                // the awaited thing an edge or condition, not a time.
                if let Some(timeout) = args.get(1) {
                    if !self.await_operand_is_time(timeout, sym) {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            expr_span(timeout),
                            "the timeout after `for` must be a time".to_string(),
                            "write a duration with its unit: `await done == '1' for 8us;`"
                                .to_string(),
                        );
                    }
                    if delay {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            expr_span(argument),
                            "`await … for` waits for a condition or an edge, not a time"
                                .to_string(),
                            "a plain delay is `await 8us;`".to_string(),
                        );
                        return;
                    }
                }
                if delay {
                    return;
                }
                let ty = self.type_of(argument, sym);
                if matches!(ty, Ty::Integer | Ty::Real) {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        expr_span(argument),
                        "`await` takes a time, an edge or a condition, not a number".to_string(),
                        "a time needs its unit (`await 5ns;`); a count compares (`await n == 5;`)"
                            .to_string(),
                    );
                } else {
                    self.check_condition(argument, sym);
                }
            }
            "assert" | "assert_eq" | "assert_ne" | "warn" => {
                let Some(condition) = args.first() else {
                    return;
                };
                self.check_condition(condition, sym);
                if let Some(message) = args.get(1) {
                    if !matches!(message, Expr::StrLit { .. }) {
                        self.error(
                            codes::TYPE_MISMATCH,
                            expr_span(message),
                            format!("`{function}!` message must be a string literal"),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn await_operand_is_time(&self, operand: &Expr, sym: &HashMap<String, Ty>) -> bool {
        let ty = self.type_of(operand, sym);
        is_time_operand(Some(&ty), self.resolved)
    }

    /// Whether a bare call name is something the language declares somewhere:
    /// a `fn`, a type used as a conversion, or one of the runtime-provided std
    /// functions with no source declaration. Anything else does not exist.
    pub(super) fn callee_is_declared(&self, path: &Path) -> bool {
        self.callee_is_declared_as_function(path)
            || path.segments.last().is_some_and(|last| {
                self.method_overloads
                    .keys()
                    .any(|(_, method)| method == &last.text)
            })
    }

    /// Runtime primitives and source-selected value/function declarations, without methods.
    pub(super) fn callee_is_declared_as_function(&self, path: &Path) -> bool {
        let Some(last) = path.segments.last() else {
            return false;
        };
        let key = self.path_key(path);
        let name = key.as_deref().unwrap_or(&last.text);
        // Runtime-provided (std::rand, std::fs) — declared by the runtime, not
        // by a `fn`. Kept beside `check_runtime_call_arity`'s list.
        if matches!(
            name,
            "rand" | "uniform" | "randint" | "seed" | "exists" | "read" | "format"
        ) {
            return true;
        }
        // Primitives the compiler implements rather than std declaring: the
        // stimulus and reporting forms, simulation control (`stop`/`finish`,
        // spec 3.24), and the width builtin. Kept in step with the emitter's
        // own match — anything it handles by name belongs here.
        if matches!(
            name,
            "print"
                | "assert"
                | "assert_eq"
                | "assert_ne"
                | "warn"
                | "write"
                | "await"
                | "wait"
                | "tick"
                | "clock"
                | "stop"
                | "finish"
                | "resize"
        ) {
            return true;
        }
        // A conversion names a value type. Entities are instantiated with a
        // struct literal and are never callable values.
        if self.conversion_ty(path).is_some() {
            return true;
        }
        self.function_id(path).is_some()
    }

    /// A unique static owner improves the suggestion; ambiguity must not pick one.
    pub(super) fn static_method_owner(
        &self,
        name: &str,
    ) -> Option<Option<(Option<MethodOwner>, MethodContract<'a>)>> {
        let mut owners = self
            .methods
            .iter()
            .filter(|((_, method), contract)| method == name && contract.function.is_static)
            .map(|((owner, _), contract)| (*owner, *contract));
        let first = owners.next()?;
        Some(owners.all(|(owner, _)| owner == first.0).then_some(first))
    }

    /// The definition a call's path names, when it resolves to a function.
    pub(super) fn function_id(&self, path: &Path) -> Option<DefId> {
        self.resolved.resolved(path.span).filter(|id| {
            self.resolved.kind_of(*id) == Some(DefKind::Fn)
                // An impl member called by its bare name (#391).
                || (path.segments.len() == 1 && self.bare_member(*id).is_some())
        })
    }

    /// A non-generic member of a non-generic impl: its own impl's bodies call
    /// it by its bare name, checked like a free function's call (#391); a
    /// generic one is left to its qualified calls.
    fn bare_member(&self, id: DefId) -> Option<&'a FnDecl> {
        self.declarations
            .impl_method(id)
            .filter(|(function, implementation)| {
                implementation.params.params.is_empty() && function.generics.params.is_empty()
            })
            .map(|(function, _)| function)
    }

    /// The declaration behind [`Self::function_id`]: a free function or a
    /// bare-called impl member.
    pub(super) fn callee_declaration(&self, function: DefId) -> Option<&'a FnDecl> {
        self.declarations
            .function(function)
            .or_else(|| self.bare_member(function))
    }

    /// A conversion target is the checked, alias-normalized value type selected
    /// by the source path, never another declaration with the same leaf name.
    pub(super) fn conversion_ty(&self, path: &Path) -> Option<Ty> {
        self.checked_conversion_ty(self.path_ty(path))
    }

    fn checked_conversion_ty(&self, ty: Ty) -> Option<Ty> {
        let value_type = match &ty {
            Ty::Integer | Ty::Natural | Ty::Real | Ty::Char => true,
            Ty::Array { .. } => {
                let mut element = &ty;
                while let Ty::Array { elem, .. } = element {
                    element = elem;
                }
                self.entity_id(element).is_none()
            }
            Ty::Named(id, _) => {
                self.resolved.kind_of(*id) == Some(DefKind::Struct)
                    || self.is_enum_ty(&ty)
                    || self.resolved.builtin("string") == Some(*id)
            }
            _ => false,
        };
        value_type.then_some(ty)
    }

    /// Preserve the qualifier's resolver span for synthetic `T::new()` calls.
    pub(super) fn associated_conversion_ty(&self, path: &Path) -> Option<Ty> {
        self.checked_conversion_ty(self.associated_owner_ty(path)?)
    }

    /// The write restrictions `self` carries inside an impl on a view: each
    /// leaf the role declares `in` is an input there, so `self.<leaf>` cannot
    /// be driven. Empty for any other impl target, where `self` is plain data.
    pub(super) fn self_view_dirs(&self, target: &Type) -> PortDirs {
        let mut dirs = PortDirs::default();
        let Some((_, view)) = self.declarations.applied_view(target) else {
            return dirs;
        };
        for field in &view.fields {
            if field.dir == Direction::In {
                dirs.illegal.insert(format!("self.{}", field.name.text));
            }
        }
        dirs
    }

    /// Retain an enclosing generic scope; the caller restores the old flag.
    pub(super) fn push_generic_scope(&self, params: &Params) -> bool {
        self.in_generic_scope
            .replace(self.in_generic_scope.get() || !params.params.is_empty())
    }

    /// An entity may be instantiated only at the root layer of another
    /// entity's body, or inside a generate `for`/`if`. A `match` arm and a
    /// function body are neither.
    ///
    /// Both used to be accepted and then quietly dropped: elaboration gathers
    /// instances from the root, from a generate-`for` and from a generate-`if`
    /// and from nothing else, so an instance in a `match` arm simply never
    /// existed — the design compiled and ran without it. A function was worse,
    /// failing much later with "the driver for `y` contains an Unknown", which
    /// names neither the function nor the instantiation.
    ///
    /// Instantiating from a function would also mean a function could bring a
    /// process into being, which only an entity may do.
    pub(super) fn check_instance_placement(&mut self, l: &LetDecl) {
        let Some(_) =
            l.ty.as_ref()
                .and_then(|ty| self.declarations.entity_type_id(ty))
        else {
            return;
        };
        if l.is_static {
            self.error_with_help(
                codes::INSTANCE_PLACEMENT,
                l.span,
                "a `static let` cannot hold an entity".to_string(),
                "an instance is hardware, built once where it is declared: instantiate it at \
                 the top of an entity body and wire it through ports"
                    .to_string(),
            );
            return;
        }
        let context = if self.in_fn_body.get() {
            "a function"
        } else if self.in_match_arm.get() {
            "a `match` arm"
        } else if self.in_process.get() {
            "a process"
        } else {
            return;
        };
        self.error_with_help(
            codes::INSTANCE_PLACEMENT,
            l.span,
            format!("an entity cannot be instantiated in {context}"),
            "hardware is structural: instantiate at the top of an entity body, \
             or inside a generate `for`/`if` whose condition folds to a \
             constant. A `match` on a signal selects a value at run time, and \
             cannot bring an instance into being"
                .to_string(),
        );
    }

    /// Whether `t` names an entity — i.e. an array of it is an *instance*
    /// array, which is always declared with a plain element count.
    pub(super) fn is_entity_ty(&self, t: &Ty) -> bool {
        matches!(t, Ty::Named(id, _)
            if self.resolved.def(*id).map(|d| d.kind) == Some(DefKind::Entity))
    }
}
