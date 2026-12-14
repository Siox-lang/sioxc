//! Calls: conversion and format arity, return types, argument contracts,
//! callee resolution, and instance placement.

use super::*;

impl<'a> Checker<'a> {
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
        let Some(target) = self.path_key(path) else {
            return;
        };
        if !self.structs.contains_key(&target) && !self.enum_variants.contains_key(&target) {
            return;
        }
        // Nominal packed-array newtypes use the same explicit raw-resize
        // constructor as their underlying family (`Byte(201)`). They are not
        // trait conversions and therefore have no `From` route to validate.
        if self.is_packed_array_newtype(&target) {
            return;
        }
        let source_ty = self.type_of(argument, sym);
        let Some(source) = self.type_kind_name(&source_ty) else {
            return;
        };
        if self.conversion_exists(&target, &source) {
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
        let [head] = path.segments.as_slice() else {
            return;
        };
        let target = head.text.as_str();
        let kernel = matches!(target, "integer" | "natural" | "real" | "Char");
        let family = self
            .path_key(path)
            .is_some_and(|key| self.is_array_family(&key));
        if !kernel && !family {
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
        if !fixed_type(argument) {
            return;
        }
        let key = (
            argument as *const Expr as usize,
            sym as *const HashMap<String, Ty> as usize,
        );
        let span = expr_span(argument);
        let cached = self.type_cache.borrow().contains_key(&key);
        let recorded = self.expr_types.borrow().contains_key(&span);
        let source_ty = self.type_of(argument, sym);
        if !cached {
            self.type_cache.borrow_mut().remove(&key);
        }
        if !recorded {
            self.expr_types.borrow_mut().remove(&span);
        }
        let short = |key: &str| key.rsplit("::").next().unwrap_or(key).to_string();
        let source = match &source_ty {
            Ty::Named(id, ..) => {
                let key = self.definition_key(*id);
                let record = key.as_ref().is_some_and(|key| {
                    self.structs
                        .get(key)
                        .is_some_and(|(_, fields)| !fields.is_empty())
                });
                if !record {
                    return;
                }
                key
            }
            Ty::Array {
                family: None, elem, ..
            } => self.ty_head(elem),
            _ => return,
        };
        let Some(source) = source else { return };
        let routed = self.conversion_sigs.iter().any(|(to, from)| {
            short(to) == target && (short(from) == short(&source) || from == "*")
        });
        if routed {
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
    pub(super) fn conversion_exists(&self, target: &str, source: &str) -> bool {
        target == source
            || self
                .conversion_sigs
                .contains(&(target.to_string(), source.to_string()))
            || self
                .conversion_sigs
                .contains(&(target.to_string(), "*".to_string()))
            || self.enum_conversion_is_total(target, source)
            || self.struct_conversion_is_total(target, source)
    }

    /// A chain-connected enum conversion is total only when every source
    /// variant also exists in the target domain.
    fn enum_conversion_is_total(&self, target: &str, source: &str) -> bool {
        let ancestor = |ancestor: &str, descendant: &str| {
            let mut current = descendant;
            let mut seen = HashSet::new();
            while let Some(base) = self.enum_bases.get(current) {
                if !seen.insert(current.to_string()) {
                    return false;
                }
                if base == ancestor {
                    return true;
                }
                current = base;
            }
            false
        };
        let connected = ancestor(target, source) || ancestor(source, target);
        connected
            && self
                .enum_variants
                .get(source)
                .zip(self.enum_variants.get(target))
                .is_some_and(|(source, target)| {
                    source.iter().all(|variant| target.contains(variant))
                })
    }

    /// Whether `name` derives transitively from `base` as a struct.
    fn struct_derives_from(&self, name: &str, base: &str) -> bool {
        let mut current = name.to_string();
        let mut seen = HashSet::new();
        while seen.insert(current.clone()) {
            let Some((Some(parent), _)) = self.structs.get(&current) else {
                return false;
            };
            let Some(parent) = self.type_key(parent) else {
                return false;
            };
            if parent == base {
                return true;
            }
            current = parent;
        }
        false
    }

    /// A derived struct can always project to its base. Constructing in the
    /// other direction is representation-total only across fieldless newtype
    /// links such as `struct time(integer)`.
    fn struct_conversion_is_total(&self, target: &str, source: &str) -> bool {
        if self.struct_derives_from(source, target) {
            return true;
        }
        let mut current = target.to_string();
        let mut seen = HashSet::new();
        while seen.insert(current.clone()) {
            let Some((Some(parent), fields)) = self.structs.get(&current) else {
                return false;
            };
            if !fields.is_empty() {
                return false;
            }
            let Some(parent) = self.type_key(parent) else {
                return false;
            };
            if parent == source {
                return true;
            }
            current = parent;
        }
        false
    }

    /// Compile-time fit check for conversion expressions with constant
    /// arguments: the value must be representable in the target container.
    pub(super) fn check_conversion_fit(&mut self, callee: &Expr, args: &[Expr], site: &Expr) {
        // Target family + width from the conversion callee shape.
        let width = match callee {
            Expr::Index { base, index, .. } => {
                let head = match base.as_ref() {
                    Expr::Path(path) => self.path_key(path),
                    _ => return,
                };
                if !head.is_some_and(|key| self.array_families.contains(&key)) {
                    return;
                }
                // A named constant or constant expression (`unsigned<W>`)
                // is checked as its value is: only a literal was (#438).
                match self.const_int(index).and_then(|w| i64::try_from(w).ok()) {
                    Some(w) => w,
                    None => return,
                }
            }
            Expr::Path(p) if p.segments.last().is_some_and(|name| name.text == "resize") => {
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
        /// Fold a constant integer expression, or `None` when it is not constant.
        fn const_fold(e: &Expr) -> Option<i64> {
            match e {
                Expr::Binary { op, lhs, rhs, .. } => {
                    let (a, b) = (const_fold(lhs)?, const_fold(rhs)?);
                    match op {
                        BinOp::Add => a.checked_add(b),
                        BinOp::Sub => a.checked_sub(b),
                        BinOp::Mul => a.checked_mul(b),
                        BinOp::Div => a.checked_div(b),
                        BinOp::Rem => a.checked_rem(b),
                        _ => None,
                    }
                }
                _ => signed_lit(e),
            }
        }
        let Some(v) = args.first().and_then(|arg| {
            const_fold(arg)
                .or_else(|| self.constant_value(arg))
                .map(i128::from)
                .or_else(|| Self::fit_literal(arg))
        }) else {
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
                    .is_some_and(|owner| self.methods.contains_key(&(owner, name.clone())));
                let target = self.path_key(path).unwrap_or_else(|| name.clone());
                !associated && self.function_id(path).is_none() && self.is_conversion_name(&target)
            }
            Expr::Index { base, .. } => {
                matches!(base.as_ref(), Expr::Path(path) if self.path_key(path)
                    .is_some_and(|name| self.is_conversion_name(&name)))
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
            "assert" | "warn" | "write" => 1,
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
        let enumeration = matches!(&ty, Ty::Named(id, ..)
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
            // A value argument tells two instances apart, so it is shown:
            // `SrcPkt<8>`, not a bare `SrcPkt` for both (#779).
            Ty::Named(id, arguments) if arguments.iter().any(|a| matches!(a, Ty::Value(_))) => {
                let name = self
                    .resolved
                    .def(*id)
                    .map_or_else(|| ty_name(t), |d| d.name.clone());
                let arguments: Vec<String> = arguments.iter().map(|a| self.ty_display(a)).collect();
                format!("{name}<{}>", arguments.join(", "))
            }
            Ty::Value(value) => value.to_string(),
            Ty::Named(id, ..) => self
                .resolved
                .def(*id)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| ty_name(t)),
            // A length of 0 is a family whose width is not known here (a
            // width-generic parameter): its name says it, not `sfixed[0]`.
            Ty::Array {
                elem: _,
                len: 0,
                family: Some(name),
                ..
            } => self.key_leaf(name).to_string(),
            // A format family (`struct ufixed<W, F>([Logic; W - F - 1 .. 0 - F])`)
            // shows its parameters: the length and the fraction width.
            Ty::Array {
                elem: _,
                len,
                family: Some(name),
                low,
            } if *low < 0 => format!("{}<{len}, {}>", self.key_leaf(name), -low),
            Ty::Array {
                elem: _,
                len,
                family: Some(name),
                ..
            } => {
                // A vector family's width is written `unsigned<8>`.
                format!("{}<{len}>", self.key_leaf(name))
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
            _ => ty_name(t),
        }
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
        let Some(declared) = self.fn_return_types.get(&function) else {
            return self.runtime_call_return_type(name);
        };
        let Some(declared) = declared else {
            return Ty::Void;
        };
        let declared = declared.clone();
        self.call_return_type(&declared, function, args, sym)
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
                let name = self.value_generic(index, function).unwrap_or_default();
                let Some((_, params)) = self.generic_fns.get(&function) else {
                    return Ty::Error;
                };
                let length = params.iter().zip(args).find_map(|(parameter, argument)| {
                    let Some(Type::Indexed {
                        index: Some(declared),
                        ..
                    }) = parameter
                    else {
                        return None;
                    };
                    (self.value_generic(declared, function).as_deref() == Some(name.as_str()))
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
                let parameter_name = &path.segments[0].text;
                match self.generic_fns.get(&function) {
                    Some((generics, params))
                        if generics
                            .iter()
                            .any(|parameter| parameter.name.text == *parameter_name) =>
                    {
                        // Bound where it appears in a parameter, directly
                        // (`x: T`) or as an element (`arr: [T; 4]`, `p: (T, U)`).
                        params
                            .iter()
                            .zip(args)
                            .find_map(|(parameter, argument)| {
                                Self::bind_type_param(
                                    parameter.as_ref()?,
                                    &self.type_of(argument, sym),
                                    parameter_name,
                                )
                            })
                            .unwrap_or(Ty::Error)
                    }
                    _ => self.ast_ty(declared),
                }
            }
            // `-> Option<unsigned<W>>`, `-> Option<T>`: each type argument
            // bound as a bare return type is. Unbound, `W` was left open,
            // and the result had no width.
            Type::Generic { args: written, .. } => {
                let Ty::Named(id, mut arguments) = self.ast_ty(declared) else {
                    return self.ast_ty(declared);
                };
                if arguments.len() == written.len() {
                    for (argument, written) in arguments.iter_mut().zip(written) {
                        let Some(ty) = written.as_type() else {
                            continue;
                        };
                        let bound = self.call_return_type(&ty, function, args, sym);
                        if !matches!(bound, Ty::Error) {
                            *argument = bound;
                        }
                    }
                }
                Ty::Named(id, arguments)
            }
            _ => self.ast_ty(declared),
        }
    }

    /// What `name` stands for when a parameter written `ty` takes an argument
    /// of type `argument`.
    /// The value parameter (`W` of `<W: integer>`) `index` names, if any.
    fn value_generic(&self, index: &Expr, function: DefId) -> Option<String> {
        let Expr::Path(path) = index else {
            return None;
        };
        let [segment] = path.segments.as_slice() else {
            return None;
        };
        let (generics, _) = self.generic_fns.get(&function)?;
        generics
            .iter()
            .any(|parameter| {
                parameter.name.text == segment.text
                    && parameter
                        .bound
                        .as_ref()
                        .and_then(type_head_name)
                        .is_some_and(|head| head == "integer")
            })
            .then(|| segment.text.clone())
    }

    /// Every type `name` takes where it appears inside `ty` (`(T, T)` gives
    /// two), for bound and consistency checks.
    /// Each type `name` takes inside a declared parameter type, with the
    /// expression that gives it where the argument spells that position
    /// (`(42, true)`'s `42`), so a literal can be told from a typed value.
    /// A generic struct's arguments (`Box<T>` of a `Box<integer>`) count,
    /// as `Ty` carries them (#622).
    pub(super) fn type_param_occurrences<'e>(
        ty: &Type,
        argument: &Ty,
        expression: Option<&'e Expr>,
        name: &str,
        out: &mut Vec<(Ty, Option<&'e Expr>)>,
    ) {
        match (ty, argument) {
            _ if Self::is_direct_type_param(ty, name) => out.push((argument.clone(), expression)),
            (Type::Indexed { base, .. }, Ty::Array { elem, .. }) => {
                Self::type_param_occurrences(base, elem, None, name, out)
            }
            (Type::Tuple { elems, .. }, Ty::Tuple(arguments)) => {
                let parts = match expression {
                    Some(Expr::Tuple { elems, .. }) if elems.len() == arguments.len() => {
                        elems.iter().map(Some).collect()
                    }
                    _ => vec![None; arguments.len()],
                };
                for ((elem, argument), part) in elems.iter().zip(arguments).zip(parts) {
                    Self::type_param_occurrences(elem, argument, part, name, out);
                }
            }
            (Type::Generic { args, .. }, Ty::Named(_, arguments)) => {
                for (arg, argument) in args.iter().zip(arguments) {
                    if let Some(arg) = arg.as_type() {
                        Self::type_param_occurrences(&arg, argument, None, name, out);
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn bind_type_param(ty: &Type, argument: &Ty, name: &str) -> Option<Ty> {
        match (ty, argument) {
            _ if Self::is_direct_type_param(ty, name) => {
                (!matches!(argument, Ty::Error)).then(|| argument.clone())
            }
            (Type::Indexed { base, .. }, Ty::Array { elem, .. }) => {
                Self::bind_type_param(base, elem, name)
            }
            (Type::Tuple { elems, .. }, Ty::Tuple(arguments)) => elems
                .iter()
                .zip(arguments)
                .find_map(|(elem, argument)| Self::bind_type_param(elem, argument, name)),
            // `a: Vector<T, 3>` given a `Vector<integer, 3>` (#886).
            (Type::Generic { args, .. }, Ty::Named(_, arguments))
                if args.len() == arguments.len() =>
            {
                args.iter().zip(arguments).find_map(|(arg, argument)| {
                    Self::bind_type_param(&arg.as_type()?, argument, name)
                })
            }
            _ => None,
        }
    }

    /// Whether `ty` names one of `function`'s type parameters.
    fn mentions_type_param(&self, ty: &Type, function: DefId) -> bool {
        let Some((generics, _)) = self.generic_fns.get(&function) else {
            return false;
        };
        generics.iter().any(|parameter| {
            Self::bind_type_param(ty, &Ty::Integer, &parameter.name.text).is_some()
        })
    }

    /// Return contracts for compiler/runtime-provided functions which have no
    /// source `FnDecl`. Context-sized file reads deliberately remain unknown;
    /// their initializer target determines the result layout.
    pub(super) fn runtime_call_return_type(&self, name: &str) -> Ty {
        match name {
            "rand" | "randint" => Ty::Integer,
            "uniform" => Ty::Real,
            "exists" => self.ty_from_head("Bool"),
            "seed" | "print" | "assert" | "warn" | "write" | "await" | "wait" | "tick"
            | "clock" | "stop" | "finish" => Ty::Void,
            "read" | "resize" => Ty::Error,
            // `format!`: a `String` (alloc proposal).
            "format" => self
                .resolved
                .lang("String")
                .map_or(Ty::Error, |string| Ty::Named(string, Vec::new())),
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
        if let Some(owner) = self.associated_owner_key(p) {
            if self
                .methods
                .contains_key(&(owner.clone(), name.text.clone()))
                || (matches!(name.text.as_str(), "default" | "new")
                    && self.is_conversion_name(&owner))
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
            let callee_key = self.path_key(p).unwrap_or_else(|| name.text.clone());
            // `rising(clk)`: a method called as a free function. The checker
            // took any method name for one, which no lowering supports, and
            // hardware failed (E-P017) (#634). Methods are called on their
            // receiver (spec 3.20).
            // With no arguments too (`rising()`, `default()`), which no
            // lowering supports either; a `static fn` is called through its
            // type, not on a receiver (#710).
            let method_only = p.segments.len() == 1
                && self.callee_is_declared(&callee_key)
                && !self.callee_is_declared_as_function(&callee_key);
            if method_only {
                let shown = |arguments: &[Expr]| {
                    arguments
                        .iter()
                        .map(crate::syntax::pretty::expr_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let (message, help) = match self.static_owners.get(&name.text) {
                    Some(owner) => (
                        format!("`{}` is an associated function, not a function", name.text),
                        format!(
                            "call it through its type: `{}::{}({})`",
                            owner
                                .as_deref()
                                .map_or("Type", |owner| self.key_leaf(owner)),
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
            if !self.callee_is_declared(&callee_key) {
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
        if self.receiver_members.contains(&function) && p.segments.len() == 1 {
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
        let Some(&want) = self.fn_arity.get(&function) else {
            return;
        };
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
        let Some(params) = self.fn_param_types.get(&function).cloned() else {
            return;
        };
        // A generic callee binds its own parameters: inside an instantiation
        // (`f((x, x))` in `f<T>` with `T = integer`) the outer binding does
        // not apply to its `x: T`.
        let generic = self.generic_fns.contains_key(&function);
        for (arg, pty) in args.iter().zip(params.iter()) {
            let Some(pty) = pty else { continue };
            let saved = generic.then(|| self.type_bindings.replace(HashMap::new()));
            let want = self.ast_ty(pty);
            if let Some(saved) = saved {
                self.type_bindings.replace(saved);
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
            self.error_with_help(
                codes::TYPE_MISMATCH,
                expr_span(arg),
                format!(
                    "cannot pass {} to a {} parameter of `{name}` without an explicit conversion",
                    self.ty_display(&got),
                    self.ty_display(&want)
                ),
                format!(
                    "wrap it in a conversion, e.g. `{}(...)`",
                    self.ty_display(&want)
                ),
            );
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
            if self
                .methods
                .contains_key(&(owner.clone(), name.text.clone()))
                || (matches!(name.text.as_str(), "default" | "new")
                    && self.is_conversion_name(&owner))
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
                let requested = runtime_view(&declared);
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
                let symbols = |ty: &Ty| matches!(ty, Ty::Named(id, ..) if self.is_char_enum(*id));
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
        } else if !type_args.is_empty()
            && !self.is_conversion_name(&self.path_key(path).unwrap_or_else(|| name.text.clone()))
        {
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
        } else if matches!(function, "print" | "assert" | "warn" | "write" | "format")
            && args.is_empty()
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

        if matches!(function, "print" | "assert" | "warn" | "write") && !bang {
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
            "print" => {
                let Some(format) = args.first() else { return };
                if !matches!(format, Expr::StrLit { .. }) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(format),
                        "`print!` needs a string-literal format".to_string(),
                    );
                }
            }
            "write" => {
                // `write!(f, "fmt", ..)` appends to a `Display::fmt` output.
                let formatter = self.type_of(&args[0], sym);
                let is_formatter = matches!(&formatter, Ty::Named(id, ..)
                    if self.resolved.def(*id).is_some_and(|d| d.name == "Formatter"));
                if !is_formatter {
                    self.error_with_help(
                        codes::TYPE_MISMATCH,
                        expr_span(&args[0]),
                        "`write!` writes to a `Formatter`".to_string(),
                        "use it in `impl Display for T { fn fmt(f: Formatter) { write!(f, ..); } }`, \
                         or print with `print!`"
                            .to_string(),
                    );
                }
                if !matches!(args.get(1), Some(Expr::StrLit { .. })) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        expr_span(args.get(1).unwrap_or(&args[0])),
                        "`write!` needs a string-literal format after the formatter".to_string(),
                    );
                }
            }
            // A time, an edge or a condition. `await 5;` was accepted as an
            // always-true condition and waited for nothing.
            "await" => {
                let Some(argument) = args.first() else {
                    return;
                };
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
                    if self.await_operand_is_time(argument, sym) {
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
                // A suffixed literal (`5ns`) is a time; lowering checks its
                // range.
                if matches!(argument, Expr::SuffixLit { .. }) {
                    return;
                }
                let ty = self.type_of(argument, sym);
                if self.await_operand_is_time(argument, sym) {
                } else if matches!(ty, Ty::Integer | Ty::Real) {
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
            "assert" | "warn" => {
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

    /// Whether an `await` operand is a time: a suffixed literal (`5ns`) or a
    /// value of `time`.
    fn await_operand_is_time(&mut self, operand: &Expr, sym: &HashMap<String, Ty>) -> bool {
        if matches!(operand, Expr::SuffixLit { .. }) {
            return true;
        }
        let ty = self.type_of(operand, sym);
        self.type_kind_name(&ty)
            .is_some_and(|name| name.rsplit("::").next() == Some("time"))
    }

    /// Whether a bare call name is something the language declares somewhere:
    /// a `fn`, a type used as a conversion, or one of the runtime-provided std
    /// functions that never reach `fn_arity`. Anything else does not exist.
    pub(super) fn callee_is_declared(&self, name: &str) -> bool {
        // Runtime-provided (std::rand, std::fs) — declared by the runtime, not
        // by a `fn`. Kept beside `check_runtime_call_arity`'s list.
        if matches!(
            name,
            "rand" | "uniform" | "randint" | "seed" | "exists" | "read"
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
        if self.is_conversion_name(name) {
            return true;
        }
        // A method reached through UFCS-ish sugar, or a trait method the
        // receiver supplies: if any type implements a method of this name it
        // is not an unknown *function*.
        self.callee_is_declared_as_function(name) || self.methods.keys().any(|(_, m)| m == name)
    }

    /// [`Self::callee_is_declared`] without the method fallback: a runtime
    /// function, a compiler primitive or a conversion.
    pub(super) fn callee_is_declared_as_function(&self, name: &str) -> bool {
        matches!(
            name,
            "rand" | "uniform" | "randint" | "seed" | "exists" | "read"
        ) || matches!(
            name,
            "print"
                | "assert"
                | "warn"
                | "write"
                | "await"
                | "wait"
                | "tick"
                | "clock"
                | "stop"
                | "finish"
                | "resize"
        ) || self.is_conversion_name(name)
    }

    /// The definition a call's path names, when it resolves to a function.
    pub(super) fn function_id(&self, path: &Path) -> Option<DefId> {
        self.resolved.resolved(path.span).filter(|id| {
            self.resolved.kind_of(*id) == Some(DefKind::Fn)
                // An impl member called by its bare name (#391).
                || (path.segments.len() == 1 && self.fn_arity.contains_key(id))
        })
    }

    /// Whether `name` is one of the built-in conversions rather than an ordinary
    /// call.
    pub(super) fn is_conversion_name(&self, name: &str) -> bool {
        if matches!(name, "integer" | "natural" | "real" | "Char")
            || self.is_array_family(name)
            || self.structs.contains_key(name)
            || self.enum_variants.contains_key(name)
        {
            return true;
        }
        let Some(alias) = self.aliases.get(name) else {
            return false;
        };
        self.resolve_alias_type(alias)
            .as_ref()
            .and_then(|ty| self.type_key(ty))
            .is_some_and(|head| !self.entities.contains_key(&head))
    }

    /// The write restrictions `self` carries inside an impl on a view: each
    /// leaf the role declares `in` is an input there, so `self.<leaf>` cannot
    /// be driven. Empty for any other impl target, where `self` is plain data.
    pub(super) fn self_view_dirs(&self, target: &Type) -> PortDirs {
        let mut dirs = PortDirs::default();
        let Some(key) = self.type_key(target) else {
            return dirs;
        };
        let Some(leaves) = self.view_dirs.get(&key) else {
            return dirs;
        };
        for (field, dir) in leaves {
            if *dir == Direction::In {
                dirs.illegal.insert(format!("self.{field}"));
            }
        }
        dirs
    }

    /// Bring `names` into scope as generic parameters, returning the previous
    /// set for the caller to restore.
    pub(super) fn push_type_params<'n>(
        &self,
        names: impl Iterator<Item = &'n String>,
    ) -> HashSet<String> {
        let mut scope = self.type_params.borrow_mut();
        let saved = scope.clone();
        scope.extend(names.cloned());
        saved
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
        let Some(head) = l.ty.as_ref().and_then(|ty| self.type_key(ty)) else {
            return;
        };
        if !self.entities.contains_key(&head)
            || self.type_params.borrow().contains(self.key_leaf(&head))
        {
            return;
        }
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
        matches!(t, Ty::Named(id, ..)
            if self.resolved.def(*id).map(|d| d.kind) == Some(DefKind::Entity))
    }
}
