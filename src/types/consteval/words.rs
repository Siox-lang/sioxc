//! Functions over vectors of no written length, run on a constant: a method of
//! `unsigned` (`K.count_ones()`), `fn ones_in(x: unsigned)`, and an operator
//! that std declares (`xor`). Each parameter is as long as its argument, as
//! where the design runs.

use super::aggregates::Word;
use super::*;
use crate::syntax::ast::type_span;

/// An argument: its value, and the type its parameter has for it.
type Bound<'a> = (Value, Option<Cow<'a, Type>>);

impl<'a> Interpreter<'a> {
    /// Whether `ty` is a packed word of no length: `unsigned`.
    pub(super) fn is_open_word(&self, ty: &Type) -> bool {
        (self.environment.source())
            .and_then(|source| source.open_word(ty))
            .is_some()
    }

    /// Whether a call of `callee` gives a packed word whose length its type
    /// does not say.
    pub(super) fn returns_open(&self, callee: &Expr) -> bool {
        let Some(source) = self.environment.source() else {
            return false;
        };
        let open =
            |function: &FnDecl| (function.ret.as_ref()).is_some_and(|ty| self.is_open_word(ty));
        match callee {
            Expr::Field { base, field, .. } if self.has_word(base) => {
                [false, true].into_iter().any(|signed| {
                    (source.word_method(field, Word { width: 1, signed }))
                        .is_some_and(|(function, _)| open(function))
                })
            }
            _ => source.any_function(callee).is_some_and(open),
        }
    }

    /// `ty`, a packed word of no length, at `word`'s: `unsigned<8>`.
    fn at_width(&self, ty: &Type, word: Word) -> Option<Type> {
        let signed = self.environment.source()?.open_word(ty)?;
        let span = type_span(ty);
        (signed == word.signed).then(|| Type::Indexed {
            base: Box::new(ty.clone()),
            index: Some(Box::new(Expr::Int {
                text: word.width.to_string(),
                span,
            })),
            vector: true,
            span,
        })
    }

    /// The value of `expression` as one of `ty`, a word of no length, and the
    /// type that has it.
    pub(super) fn open_word(
        &mut self,
        expression: &Expr,
        ty: &Type,
        depth: u32,
    ) -> Result<(Value, Word, Type), NotConstant> {
        let (value, word) = self.packed_operand(expression, depth)?;
        (word.and_then(|word| Some((Value::from_exact(value), word, self.at_width(ty, word)?))))
            .ok_or(NotConstant {
                span: expr_span(expression),
                reason: Reason::Unsupported,
            })
    }

    /// `base.method(args)` of a packed word.
    pub(super) fn word_method(
        &mut self,
        base: &Expr,
        method: &Ident,
        arguments: &[Expr],
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let (value, word) = self.packed_operand(base, depth + 1)?;
        let word = word.ok_or_else(fail)?;
        let source = self.environment.source().ok_or_else(fail)?;
        let (function, implementation) = source.word_method(method, word).ok_or_else(fail)?;
        let ty = (self.at_width(&implementation.target, word)).ok_or_else(fail)?;
        let mut bound = vec![(Value::from_exact(value), Some(Cow::Owned(ty)))];
        bound.extend(self.open_arguments(function, arguments, depth, span)?);
        self.run_open(function, bound, depth, span)
    }

    /// A call of a function with a parameter of no length.
    pub(super) fn open_function(
        &mut self,
        callee: &Expr,
        arguments: &[Expr],
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let function = (self.environment.source())
            .and_then(|source| source.any_function(callee))
            .filter(|function| {
                // Each type parameter is what an argument is of.
                let named = |name: &str| {
                    (function.params.iter()).any(|parameter| {
                        matches!(&parameter.ty, Some(Type::Path(path)) if path.is_name(name))
                    })
                };
                let generics = &function.generics.params;
                (generics.iter()).all(|generic| named(&generic.name.text))
                    && (!generics.is_empty()
                        || (function.params.iter())
                            .filter_map(|parameter| parameter.ty.as_ref())
                            .any(|ty| self.is_open_word(ty)))
            })
            .ok_or(NotConstant {
                span,
                reason: Reason::Unsupported,
            })?;
        let bound = self.open_arguments(function, arguments, depth, span)?;
        self.run_open(function, bound, depth, span)
    }

    /// `left xor right`: an operator std declares for two words of one kind.
    pub(super) fn word_operator(
        &mut self,
        symbol: &str,
        operands: [&Wide; 2],
        word: Word,
        depth: u32,
        span: Span,
    ) -> Result<(Wide, Option<Word>), NotConstant> {
        let fail = || NotConstant {
            span,
            reason: Reason::Unsupported,
        };
        let source = self.environment.source().ok_or_else(fail)?;
        let (function, implementation) = source.word_operator(symbol, word).ok_or_else(fail)?;
        let ty = (self.at_width(&implementation.target, word)).ok_or_else(fail)?;
        let bound = (operands.into_iter())
            .map(|value| {
                (
                    Value::from_exact(value.clone()),
                    Some(Cow::Owned(ty.clone())),
                )
            })
            .collect();
        let value = self.run_open(function, bound, depth, span)?;
        let word = self.returned.take().ok_or_else(fail)?;
        Ok((value.exact().ok_or_else(fail)?, Some(word)))
    }

    /// The arguments of a call of `function`, as its parameters take them.
    fn open_arguments(
        &mut self,
        function: &'a FnDecl,
        arguments: &[Expr],
        depth: u32,
        span: Span,
    ) -> Result<Vec<Bound<'a>>, NotConstant> {
        let fail = |reason| NotConstant { span, reason };
        let parameters: Vec<_> = (function.params.iter())
            .filter(|parameter| !parameter.is_self)
            .collect();
        if parameters.len() != arguments.len() {
            return Err(fail(Reason::ArityMismatch));
        }
        (parameters.into_iter().zip(arguments))
            .map(|(parameter, argument)| {
                let ty = parameter.ty.as_ref();
                let ty = ty.ok_or_else(|| fail(Reason::Unsupported))?;
                if self.is_open_word(ty) {
                    let (value, _, ty) = self.open_word(argument, ty, depth + 1)?;
                    return Ok((value, Some(Cow::Owned(ty))));
                }
                // `v: T` has the argument's own type.
                let open = matches!(ty, Type::Path(path) if (function.generics.params.iter())
                    .any(|parameter| path.is_name(&parameter.name.text)));
                if open {
                    let own = (self.declared_type(argument)).filter(|ty| self.is_word_type(ty));
                    let own = own.ok_or_else(|| fail(Reason::Unsupported))?;
                    let (value, _) = self.packed_operand(argument, depth + 1)?;
                    return Ok((Value::from_exact(value), Some(Cow::Owned(own))));
                }
                let value = self.declared_expression(argument, ty, None, depth + 1)?;
                Ok((value, Some(Cow::Borrowed(ty))))
            })
            .collect()
    }

    fn run_open(
        &mut self,
        function: &'a FnDecl,
        arguments: Vec<Bound<'a>>,
        depth: u32,
        span: Span,
    ) -> Result<Value, NotConstant> {
        let fail = |reason| NotConstant { span, reason };
        if depth > 64 {
            return Err(fail(Reason::RecursionLimit));
        }
        let body = function.body.as_ref();
        let body = body.ok_or_else(|| fail(Reason::Unsupported))?;
        if function.params.len() != arguments.len() {
            return Err(fail(Reason::ArityMismatch));
        }
        let bindings = (function.params.iter().zip(arguments))
            .map(|(parameter, (value, ty))| {
                Some(LocalBinding {
                    key: self.environment.parameter_key(parameter)?,
                    value: Some(value),
                    ty,
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| fail(Reason::Unsupported))?;
        let expected = (function.ret.as_ref()).and_then(|ty| self.environment.enum_type(ty, None));
        self.locals.push(LocalFrame {
            bindings,
            receiver: None,
            return_type: function.ret.as_ref(),
            applied: None,
        });
        let result = self.statements(&body.stmts, expected, depth);
        self.locals.pop();
        result?.ok_or_else(|| fail(Reason::Unsupported))
    }
}

impl<'i, 'a: 'i> Source<'i, 'a> {
    /// Whether `ty`, a packed word of no length, is a signed one. `None` for
    /// any other type.
    fn open_word(&self, ty: &Type) -> Option<bool> {
        let normalized = self.normalized_type(ty)?;
        let Type::Path(_) = normalized.as_ref() else {
            return None;
        };
        let family = self.type_id(&normalized, None)?;
        match crate::types::numeric_rung(self.resolved(), family)? {
            (1, signed) => Some(signed),
            _ => None,
        }
    }

    /// The impls of the packed word of `word`'s kind.
    fn word_impls(&self, word: Word) -> impl Iterator<Item = &'a ImplDecl> + use<'_, 'i, 'a> {
        crate::types::numeric_family(self.resolved(), 1, word.signed)
            .into_iter()
            .flat_map(|family| self.implementations(family))
    }

    /// The method `name` that a packed word has of its own.
    pub(super) fn word_method(
        &self,
        name: &Ident,
        word: Word,
    ) -> Option<(&'a FnDecl, &'a ImplDecl)> {
        self.word_impls(word)
            .filter(|implementation| implementation.trait_.is_none())
            .find_map(|implementation| Some((method(implementation, &name.text)?, implementation)))
            .filter(|(function, _)| {
                function.params.first().is_some_and(|first| first.is_self)
                    && function.generics.params.is_empty()
            })
    }

    /// The operator `symbol` declared for two packed words of one kind.
    fn word_operator(&self, symbol: &str, word: Word) -> Option<(&'a FnDecl, &'a ImplDecl)> {
        self.word_impls(word)
            .filter(|implementation| {
                let role = (implementation.trait_.as_ref())
                    .and_then(|path| self.resolved().resolved(path.span))
                    .and_then(|id| self.resolved().lang_of(id));
                let own = |argument: &GenericArg| {
                    let ty = match argument {
                        GenericArg::Positional(Expr::Path(path)) => Type::Path(path.clone()),
                        GenericArg::PositionalType(ty) => ty.clone(),
                        _ => return false,
                    };
                    self.open_word(&ty) == Some(word.signed)
                };
                role == Some("binary_operator")
                    && matches!(implementation.trait_args.as_slice(),
                        [GenericArg::Positional(Expr::StrLit { text, .. }), right, ..]
                            if text == symbol && own(right))
            })
            .find_map(|implementation| Some((method(implementation, "apply")?, implementation)))
    }
}

fn method<'a>(implementation: &'a ImplDecl, name: &str) -> Option<&'a FnDecl> {
    implementation.items.iter().find_map(|item| match item {
        crate::syntax::ast::ImplItem::Fn(function) if function.name.text == name => Some(function),
        _ => None,
    })
}
