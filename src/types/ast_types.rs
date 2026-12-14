//! Mapping written AST types to checked `Ty`, and diagnostic emission.

use super::*;

impl<'a> Checker<'a> {
    /// Convert an AST type into a checked type.
    pub(super) fn ast_ty(&self, t: &Type) -> Ty {
        match t {
            Type::Path(p) => self.path_ty(p),
            Type::Indexed {
                base,
                index,
                vector,
                ..
            } => {
                // Unconstrained (`[Char]`): width 0 = "set at use".
                let (width, low) = index
                    .as_deref()
                    .map(|index| self.index_shape(index))
                    .unwrap_or((0, 0));
                match self.ast_ty(base) {
                    // `unsigned<8>` sets a nominal array family's width; an
                    // array of those vectors is `[unsigned<8>; 4]`.
                    Ty::Array {
                        elem,
                        len: 0,
                        family: Some(family),
                        ..
                    } if *vector => Ty::Array {
                        elem,
                        len: width,
                        family: Some(family),
                        low,
                    },
                    v @ Ty::Array {
                        family: Some(_), ..
                    } => Ty::Array {
                        elem: Box::new(v),
                        len: width,
                        family: None,
                        // `[unsigned<8>; 10..13]` is labelled 10..13, so a
                        // partial range (`arr[..12]`) starts at 10 (#500).
                        low,
                    },
                    // A plain array's index always nests (Rust's `[T; N]`):
                    // `[[Char]; 5]` is five unconstrained texts, never
                    // `[Char; 5]` (#871).
                    // An array of elements keeps its declared lowest label:
                    // `[[integer; 2]; 10..11]` is indexed 10 and 11 (#448).
                    other => Ty::Array {
                        elem: Box::new(other),
                        len: width,
                        family: None,
                        low,
                    },
                }
            }
            // `Box<integer>` keeps its type arguments, and `Packet<8>` its
            // folded value argument, which tells it from `Packet<16>` (#779).
            // An argument that folds to neither (a parameter `W` in a generic
            // body) leaves the application bare, as before.
            Type::Generic { base, args, .. } => match self.ast_ty(base) {
                // `Vec<T>` (std's `vec` lang item) is its own type while
                // checking, so a fixed `[T]` is not one (vec phase 2); it
                // is the runtime array once checked (`finish`), as a
                // `String` is the runtime string.
                Ty::Named(id, _) if self.resolved.lang("vec") == Some(id) => {
                    match args.first().and_then(|arg| arg.as_type()) {
                        Some(element) => Ty::Named(id, vec![self.ast_ty(&element)]),
                        None => Ty::Error,
                    }
                }
                Ty::Named(id, _) => {
                    let types: Option<Vec<Ty>> =
                        args.iter()
                            .map(|arg| {
                                let value = match arg {
                                    GenericArg::Positional(e)
                                    | GenericArg::Named { value: e, .. } => self.const_int(e),
                                    _ => None,
                                };
                                value.map(Ty::Value).or_else(|| {
                                    arg.as_type()
                                        .map(|ty| self.ast_ty(&ty))
                                        .filter(|ty| !matches!(ty, Ty::Error))
                                })
                            })
                            .collect();
                    Ty::Named(id, types.unwrap_or_default())
                }
                other => other,
            },
            Type::View { view, .. } => self.path_ty(view),
            Type::Tuple { elems, .. } => {
                Ty::Tuple(elems.iter().map(|elem| self.ast_ty(elem)).collect())
            }
        }
    }

    /// The length and lowest index an index states: `[8]` is `(8, 0)`,
    /// `[3..-4]` is `(8, -4)` in either direction. Bounds fold as constants
    /// (a format's range is an expression after desugaring); an unknown one
    /// is length 0, "set at use".
    pub(super) fn index_shape(&self, index: &Expr) -> (u32, i64) {
        if let Expr::Range { lo, hi, .. } = index {
            let Some((lo, hi)) = self.const_int(lo).zip(self.const_int(hi)) else {
                return (width_of(index), 0);
            };
            let len = u32::try_from((hi - lo).abs() + 1).unwrap_or(0);
            return (len, i64::try_from(lo.min(hi)).unwrap_or(0));
        }
        (
            self.const_int(index)
                .and_then(|width| u32::try_from(width).ok())
                .unwrap_or_else(|| width_of(index)),
            0,
        )
    }

    /// Interpret a collected method signature at a call site. Signatures are
    /// stored as source `Type`s, so a direct `Self` must be rebound to the
    /// receiver/associated owner rather than the impl-local resolver symbol.
    pub(super) fn ast_ty_for_owner(&self, t: &Type, owner: &Ty) -> Ty {
        if matches!(t, Type::Path(path) if path.segments.len() == 1 && path.segments[0].text == "Self")
        {
            return owner.clone();
        }
        // `-> Option<unsigned>` of a method on an `unsigned<8>`: the
        // unsized family in an argument is the receiver's sized type, as a
        // bare `-> unsigned` result is.
        if let Ty::Array {
            family: Some(family),
            len,
            ..
        } = owner
        {
            if *len > 0 {
                if let Ty::Named(id, arguments) = self.ast_ty(t) {
                    if !arguments.is_empty() {
                        let arguments = arguments
                            .into_iter()
                            .map(|argument| match &argument {
                                Ty::Array {
                                    family: Some(written),
                                    len: 0,
                                    ..
                                } if written == family => owner.clone(),
                                _ => argument,
                            })
                            .collect();
                        return Ty::Named(id, arguments);
                    }
                }
            }
        }
        // An impl's parameters at the receiver's arguments: `-> V` of
        // `impl<K, V> M<K, V>`, called on an `M<integer, Bit>`, is a `Bit`.
        // A runtime store is a `Vec` of its element: `-> T` of `Vec::pop` on
        // a `Vec<integer>` is an `integer`.
        let (arguments, head) = match owner {
            Ty::Named(_, arguments) if !arguments.is_empty() => {
                (arguments.clone(), self.ty_head(owner))
            }
            Ty::Array {
                elem,
                len: 0,
                family: None,
                ..
            } => (vec![elem.as_ref().clone()], self.method_head(owner)),
            _ => (Vec::new(), None),
        };
        let Some(positions) = head.and_then(|head| self.type_param_positions.get(&head)) else {
            return self.ast_ty(t);
        };
        let mut bindings = self.type_bindings.borrow().clone();
        for (name, position) in positions {
            if let Some(argument) = arguments.get(*position) {
                bindings.insert(name.clone(), argument.clone());
            }
        }
        let saved = self.type_bindings.replace(bindings);
        let ty = self.ast_ty(t);
        self.type_bindings.replace(saved);
        ty
    }

    /// A resolved type-name span as a `Ty`. A **type parameter** (`T` in a
    /// generic entity/struct/impl) is opaque, so it types as `Error` — it
    /// suppresses the assignment/type checks that can't be meaningful until the
    /// parameter is bound at elaboration.
    pub(super) fn named_ty(&self, span: Span) -> Ty {
        match self.resolved.resolved(span) {
            // A type parameter is its call's argument type while a generic
            // body is checked for that call, and unknown otherwise.
            Some(id) if self.resolved.def(id).map(|d| d.kind) == Some(DefKind::Param) => self
                .resolved
                .def(id)
                .and_then(|d| self.type_bindings.borrow().get(&d.name).cloned())
                .unwrap_or(Ty::Error),
            Some(id) => Ty::Named(id, Vec::new()),
            None => Ty::Error,
        }
    }

    /// Convert a type path into a checked type, mapping the kernel names
    /// directly.
    pub(super) fn path_ty(&self, p: &Path) -> Ty {
        if p.segments.len() == 1 {
            match p.segments[0].text.as_str() {
                "integer" => Ty::Integer,
                "natural" => Ty::Natural,
                "real" => Ty::Real,
                "Char" => Ty::Char,
                "Self" => self
                    .current_self_ty
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| self.named_ty(p.span)),
                // Elaboration-time range constants (`const BYTE: range`);
                // opaque to value checking.
                "range" => Ty::Error,
                _ => self.named_path_ty(p),
            }
        } else if let Some(projected) = self.parameter_projection(p) {
            projected
        } else {
            self.named_path_ty(p)
        }
    }

    /// `S::Item` with `S` a generic parameter: the type its binding's trait
    /// impl names, kept by `syntax::assoc` as the hidden alias `IntSrc$Item`
    /// (#901). Unbound, as in a generic body checked on its own, it is
    /// opaque.
    fn parameter_projection(&self, p: &Path) -> Option<Ty> {
        let [first, name] = p.segments.as_slice() else {
            return None;
        };
        let id = self.resolved.resolved(first.span)?;
        if self.resolved.def(id)?.kind != DefKind::Param {
            return None;
        }
        let Ty::Named(definition, _) = self.named_ty(first.span) else {
            return Some(Ty::Error);
        };
        let key = format!("{}${}", self.definition_key(definition)?, name.text);
        match self.aliases.get(&key) {
            Some(ty) => Some(self.ast_ty(&ty.clone())),
            None => Some(Ty::Error),
        }
    }

    /// Convert a path naming a nominal type into a checked type.
    pub(super) fn named_path_ty(&self, path: &Path) -> Ty {
        let Some(key) = self.path_key(path) else {
            return self.named_ty(path.span);
        };
        match self.aliases.get(&key) {
            // A cyclic alias has no type; `Error` also suppresses the
            // follow-on diagnostics the cycle would otherwise cause.
            Some(_) if !self.expanding.borrow_mut().insert(key.clone()) => Ty::Error,
            Some(ty) => {
                let ty = ty.clone();
                let result = self.ast_ty(&ty);
                self.expanding.borrow_mut().remove(&key);
                result
            }
            // A nominal array family (`struct F([Logic])`): the first index
            // supplies its unconstrained base length.
            // A sized base (`struct Word([Logic; 15..8])`, `struct Byte(
            // unsigned<8>)`) gives it its length: unsized, a `Word` took or
            // gave any width (#244).
            None if self.is_array_family(&key) => {
                let sized = match self.structs.get(&key).and_then(|(base, _)| base.as_ref()) {
                    Some(Type::Indexed {
                        index: Some(index), ..
                    }) => match index.as_ref() {
                        Expr::Range { lo, hi, .. } => self
                            .constant_value(lo)
                            .zip(self.constant_value(hi))
                            .map(|(a, b)| (a.abs_diff(b) + 1, a.min(b))),
                        width => self
                            .constant_value(width)
                            .filter(|width| *width > 0)
                            .map(|width| (width as u64, 0)),
                    },
                    // A newtype of a sized newtype (`struct Outer(Inner)` of
                    // `struct Inner(unsigned<8>)`) is as long as its base
                    // (#711); a cyclic chain stays unsized.
                    Some(base @ Type::Path(_)) => {
                        if self.expanding.borrow_mut().insert(key.clone()) {
                            let base = self.ast_ty(base);
                            self.expanding.borrow_mut().remove(&key);
                            match base {
                                Ty::Array { len, low, .. } if len > 0 => {
                                    Some((u64::from(len), low))
                                }
                                _ => None,
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                let (len, low) = sized
                    .and_then(|(len, low)| Some((u32::try_from(len).ok()?, low)))
                    .unwrap_or((0, 0));
                Ty::Array {
                    elem: Box::new(self.array_element_ty(&key)),
                    family: Some(key),
                    len,
                    low,
                }
            }
            None => self.named_ty(path.span),
        }
    }

    /// Resolve a `use` alias chain transitively. Cycles stop the walk and
    /// return `None` so callers can suppress follow-on diagnostics.
    pub(super) fn resolve_alias_type(&self, ty: &Type) -> Option<Type> {
        let mut current = ty.clone();
        let mut seen = HashSet::new();
        loop {
            let Type::Path(p) = &current else {
                return Some(current);
            };
            let key = self.path_key(p)?;
            if !seen.insert(key.clone()) {
                return None;
            }
            let Some(alias) = self.aliases.get(&key) else {
                return Some(current);
            };
            current = alias.clone();
        }
    }

    /// Emit an error diagnostic with a stable code at `span`.
    pub(super) fn error(&mut self, code: &'static str, span: Span, msg: String) {
        self.sink
            .emit(Diagnostic::error(msg).with_code(code).at(span));
    }

    /// Emit an error diagnostic carrying a suggested fix.
    pub(super) fn error_with_help(
        &mut self,
        code: &'static str,
        span: Span,
        msg: String,
        help: String,
    ) {
        self.sink
            .emit(Diagnostic::error(msg).with_code(code).at(span).help(help));
    }

    /// Emit a warning diagnostic carrying a suggested fix.
    pub(super) fn warn(&mut self, code: &'static str, span: Span, msg: String, help: &str) {
        self.sink.emit(
            Diagnostic::warning(msg)
                .with_code(code)
                .at(span)
                .help(help.to_string()),
        );
    }

    /// The enum name if `t` is a symbolic enum value (`Bit`/`Logic`/`Bool` or a
    /// user `enum`) — the types whose values are written as char/variant
    /// literals, not numbers. `None` for numerics (`unsigned`/`signed`/`integer`/
    /// `real`), `Char`, and non-enums.
    pub(super) fn enum_operand_name(&self, t: &Ty) -> Option<String> {
        match t {
            Ty::Named(id, ..) => {
                let d = self.resolved.def(*id)?;
                matches!(d.kind, DefKind::Enum).then(|| self.definition_key(*id))?
            }
            _ => None,
        }
    }
}
