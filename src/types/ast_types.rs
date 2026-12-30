//! Mapping written AST types to checked `Ty`, and diagnostic emission.

use super::*;

impl<'a> Checker<'a> {
    /// Convert an AST type into a checked type.
    pub(super) fn ast_ty(&self, t: &Type) -> Ty {
        if self
            .invalid_type_layouts
            .contains(&(t as *const Type as usize))
        {
            return Ty::Error;
        }
        let Some(normalized) = self.declarations.normalize_type(t) else {
            return Ty::Error;
        };
        self.normalized_ast_ty(normalized.as_ref())
    }

    /// Children share the completed alias expansion, rather than walking it again.
    fn normalized_ast_ty(&self, t: &Type) -> Ty {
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
                match self.normalized_ast_ty(base) {
                    // Only angle brackets set a vector family's own bounds.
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
            // Vec and other nominal types retain canonical arguments during
            // checking; runtime representation changes belong to finish().
            Type::Generic { base, args, .. } => match self.normalized_ast_ty(base) {
                Ty::Named(owner, _) => self.nominal_type(owner, Some(args)),
                // `Gray<8>` of `#[vector] struct Gray<W: integer>([Logic; W])`
                // is as wide as its arguments make that array.
                Ty::Array {
                    elem,
                    len: 0,
                    family: Some(family),
                    low: 0,
                } => {
                    let (len, low) = self.applied_shape(family, args);
                    Ty::Array {
                        elem,
                        len,
                        family: Some(family),
                        low,
                    }
                }
                ty => ty,
            },
            Type::View { .. } => self
                .declarations
                .applied_view(t)
                .map_or(Ty::Error, |(owner, _)| Ty::named(owner)),
            Type::Tuple { elems, .. } => Ty::Tuple(
                elems
                    .iter()
                    .map(|elem| self.normalized_ast_ty(elem))
                    .collect(),
            ),
        }
    }

    /// The length and lowest index of the array that `family` is declared
    /// over, with `args` for its parameters; length 0 where that is not known.
    fn applied_shape(&self, family: DefId, args: &[GenericArg]) -> (u32, i64) {
        let shape = || {
            let family = self.declarations.structure(family)?;
            let arguments = (self.declarations.arguments(&family.params, args)).ok()?;
            let base = (self.declarations).instantiate_type(&arguments, family.base.as_ref()?)?;
            match base.as_ref() {
                Type::Indexed {
                    index: Some(index), ..
                } => Some(self.index_shape(index)),
                _ => None,
            }
        };
        shape().unwrap_or((0, 0))
    }

    /// The length and lowest index an index states: `[8]` is `(8, 0)`,
    /// `[3..-4]` is `(8, -4)` in either direction. Bounds fold as constants
    /// (a format's range is an expression after desugaring); an unknown one
    /// is length 0, "set at use".
    pub(super) fn index_shape(&self, index: &Expr) -> (u32, i64) {
        if let Expr::Range { lo, hi, .. } = index {
            let Some((lo, hi)) = self.const_int(lo).zip(self.const_int(hi)) else {
                return (0, 0);
            };
            let (Ok(left), Ok(right)) = (i64::try_from(lo), i64::try_from(hi)) else {
                return (0, 0);
            };
            let len = lo
                .abs_diff(hi)
                .checked_add(1)
                .and_then(|len| u32::try_from(len).ok())
                .unwrap_or(0);
            return (len, left.min(right));
        }
        (
            self.const_int(index)
                .and_then(|width| u32::try_from(width).ok())
                .unwrap_or(0),
            0,
        )
    }

    /// Nested Self and owner parameters share the actual receiver application.
    pub(super) fn ast_ty_for_owner(&self, t: &Type, owner: &Ty) -> Ty {
        let previous_self = self.current_self_ty.replace(Some(owner.clone()));
        let arguments = if let Ty::Named(_, arguments) = owner {
            arguments.as_deref()
        } else {
            None
        };
        let previous_arguments = self.bind_arguments(arguments);
        let mut result = self.ast_ty(t);
        self.restore_arguments(previous_arguments);
        self.current_self_ty.replace(previous_self);
        // A bare family in Option<unsigned> inherits the receiver's format,
        // without changing original parameter IDs or neighboring value arguments.
        match (owner, &mut result) {
            (
                Ty::Array {
                    family: Some(family),
                    len,
                    ..
                },
                Ty::Named(_, Some(arguments)),
            ) if *len > 0 => {
                let bare = |argument: &TypeArgument| {
                    matches!(argument,
                    TypeArgument::Type(Ty::Array { family: Some(written), len: 0, .. }) if written == family)
                };
                if arguments.iter().any(|(_, argument)| bare(argument)) {
                    for (_, argument) in std::sync::Arc::make_mut(arguments) {
                        if bare(argument) {
                            *argument = TypeArgument::Type(owner.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        result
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
                .type_bindings
                .borrow()
                .get(&id)
                .cloned()
                .unwrap_or(Ty::Error),
            Some(id) => self.nominal_type(id, None),
            None => Ty::Error,
        }
    }

    /// Whether `p` names a kernel scalar (`integer`, `natural`, `real`,
    /// `Char`) by its declaration, through aliases: a user namesake does not.
    pub(super) fn names_kernel_scalar(&self, p: &Path) -> bool {
        matches!(
            self.resolved
                .resolved(p.span)
                .and_then(|id| self.resolved.kind_of(id)),
            Some(DefKind::Builtin | DefKind::TypeAlias)
        ) && matches!(
            self.path_ty(p),
            Ty::Integer | Ty::Natural | Ty::Real | Ty::Char
        )
    }

    /// Convert a resolved type path into a checked type. An ordinary import
    /// can use a kernel spelling without becoming that kernel declaration.
    pub(super) fn path_ty(&self, p: &Path) -> Ty {
        if let [head] = p.segments.as_slice() {
            if head.text == "Self" {
                return self
                    .current_self_ty
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| self.named_ty(p.span));
            }
        } else if let Some(projected) = self.parameter_projection(p) {
            return projected;
        }
        if let Some(owner) = self.resolved.resolved(p.span) {
            let kernel = self.primitive_scalar_ty(owner);
            if !matches!(kernel, Ty::Error) {
                return kernel;
            }
            // Builtin `range` declarations remain opaque to value checking.
            if self.resolved.builtin("range") == Some(owner) {
                return Ty::Error;
            }
        }
        self.named_path_ty(p)
    }

    /// `S::Item` with `S` a generic parameter: the type its binding's trait
    /// impl names. Unbound, as in a generic body checked on its own, it is
    /// opaque.
    fn parameter_projection(&self, p: &Path) -> Option<Ty> {
        let [first, name] = p.segments.as_slice() else {
            return None;
        };
        let id = self.resolved.resolved(first.span)?;
        if self.resolved.def(id)?.kind != DefKind::Param {
            return None;
        }
        // `syntax::assoc` wrote the bound's trait into the name read here.
        let owner = self.checked_nominal_owner(&self.named_ty(first.span));
        Some(
            owner
                .filter(|owner| *owner != id)
                .and_then(|owner| self.declarations.projection(owner, &name.text))
                .map_or(Ty::Error, |ty| self.ast_ty(ty)),
        )
    }

    /// Convert a path naming a nominal type into a checked type.
    pub(super) fn named_path_ty(&self, path: &Path) -> Ty {
        if let Some(view) = self
            .resolved
            .resolved(path.span)
            .filter(|id| self.resolved.kind_of(*id) == Some(DefKind::View))
        {
            return self
                .declarations
                .unique_view_target(view)
                .map_or(Ty::Error, |_| Ty::named(view));
        }
        if self
            .resolved
            .resolved(path.span)
            .and_then(|id| self.resolved.kind_of(id))
            == Some(DefKind::TypeAlias)
        {
            return self.ast_ty(&Type::Path(path.clone()));
        }
        let Some(owner) = self.resolved.resolved(path.span) else {
            return self.named_ty(path.span);
        };
        match self.is_array_family(owner) {
            // A nominal array family (`struct F([Logic])`): the first index
            // supplies its unconstrained base length.
            // A sized base (`struct Word([Logic; 15..8])`, `struct Byte(
            // unsigned<8>)`) gives it its length: unsized, a `Word` took or
            // gave any width (#244).
            true => {
                let base = self
                    .declarations
                    .structure(owner)
                    .and_then(|structure| structure.base.as_ref())
                    .and_then(|base| self.declarations.array_representation(base));
                let sized = match base.as_deref() {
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
                    _ => None,
                };
                let (len, low) = sized
                    .and_then(|(len, low)| Some((u32::try_from(len).ok()?, low)))
                    .unwrap_or((0, 0));
                Ty::Array {
                    elem: Box::new(self.array_element_ty(owner)),
                    family: Some(owner),
                    len,
                    low,
                }
            }
            false => self.named_ty(path.span),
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
            Ty::Named(id, _) => {
                let d = self.resolved.def(*id)?;
                matches!(d.kind, DefKind::Enum).then(|| self.definition_key(*id))?
            }
            _ => None,
        }
    }
}
