//! Semantic trait signatures, after resolution checks method presence and arity.

use super::*;

impl<'a> Checker<'a> {
    /// Alias and named-argument spelling cannot distinguish identical concrete impls.
    pub(super) fn check_duplicate_impls(&mut self, modules: &[Module]) {
        let mut seen = HashSet::new();
        for implementation in modules
            .iter()
            .flat_map(|module| &module.items)
            .filter_map(|item| match item {
                Item::Impl(implementation) if implementation.params.params.is_empty() => {
                    Some(implementation)
                }
                _ => None,
            })
        {
            let Some(path) = &implementation.trait_ else {
                continue;
            };
            let Some(trait_id) = self.resolved.resolved(path.span) else {
                continue;
            };
            let Some(contract) = self.declarations.trait_decl(trait_id) else {
                continue;
            };
            let owner = self.ast_ty(&implementation.target);
            if owner.contains_error() {
                continue;
            }
            let key = self
                .with_impl_scope(&owner, implementation, || {
                    let arguments = |parameters, arguments| {
                        super::applications::application_arguments(
                            parameters,
                            Some(arguments),
                            &self.declarations,
                            &self.enum_values,
                            |ty| self.ast_ty(ty),
                            |value, ty| {
                                consteval::evaluate_typed(
                                    value,
                                    ty,
                                    &self.constant_environment(),
                                    0,
                                )
                                .ok()
                            },
                        )
                    };
                    let trait_arguments = arguments(&contract.params, &implementation.trait_args)?;
                    if trait_arguments
                        .iter()
                        .any(|(_, argument)| argument.contains_error())
                    {
                        return None;
                    }
                    // Ty::Array's runtime shape does not yet retain every nominal argument.
                    let normalized = self.declarations.normalize_type(&implementation.target)?;
                    let owner_arguments =
                        if let Type::Generic { base, args, .. } = normalized.as_ref() {
                            let id = self.declarations.scalar_type_id(base)?;
                            Some(arguments(self.declarations.layout_params(id)?, args)?)
                        } else {
                            None
                        };
                    if owner_arguments.as_ref().is_some_and(|arguments| {
                        arguments
                            .iter()
                            .any(|(_, argument)| argument.contains_error())
                    }) {
                        return None;
                    }
                    Some((trait_id, owner.clone(), owner_arguments, trait_arguments))
                })
                .flatten();
            let Some(key) = key else { continue };
            if !seen.insert(key) {
                self.error_with_help(
                    codes::DUPLICATE_ITEM,
                    path.span,
                    format!(
                        "duplicate implementation of `{}` for `{}`",
                        crate::syntax::pretty::type_str(&Type::Path(path.clone())),
                        self.ty_display(&owner)
                    ),
                    "keep one `impl` block for this trait and type".to_string(),
                );
            }
        }
    }

    pub(super) fn check_trait_signatures(&mut self, implementation: &ImplDecl) {
        let Some(contract) = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .and_then(|id| {
                // `Neg`, which no `use` names, is the compiler's own name for
                // `core`'s.
                (self.declarations.trait_decl(id)).or_else(|| {
                    (self.declarations).trait_decl(self.resolved.canonical_lang_item(id))
                })
            })
        else {
            return;
        };
        let Ok(arguments) = self
            .declarations
            .arguments(&contract.params, &implementation.trait_args)
        else {
            return;
        };
        if !self.check_trait_value_arguments(contract, implementation, &arguments) {
            return;
        }
        for item in &implementation.items {
            let ImplItem::Fn(function) = item else {
                continue;
            };
            let Some(required) = contract
                .items
                .iter()
                .find(|method| method.name.text == function.name.text)
            else {
                continue;
            };
            let expected = required
                .params
                .iter()
                .filter(|parameter| !parameter.is_self);
            let actual = function
                .params
                .iter()
                .filter(|parameter| !parameter.is_self);
            // Resolution diagnoses invalid shapes; their type comparison would cascade.
            if required.params.iter().any(|p| p.is_self)
                != function.params.iter().any(|p| p.is_self)
                || expected.clone().count() != actual.clone().count()
            {
                continue;
            }
            for (expected, actual) in expected.zip(actual) {
                let (Some(expected_type), Some(actual_type)) = (&expected.ty, &actual.ty) else {
                    continue;
                };
                let expected_type =
                    crate::syntax::assoc::implemented(expected_type, implementation);
                let Some(expected_type) = self
                    .declarations
                    .instantiate_type(&arguments, &expected_type)
                else {
                    continue;
                };
                let expected_type = self.ast_ty(&expected_type);
                let Some(actual_type) = self.declarations.normalize_type(actual_type) else {
                    continue;
                };
                let actual_type = self.ast_ty(&actual_type);
                if !signature_types_match(&expected_type, &actual_type) {
                    self.sink.emit(
                        Diagnostic::error(format!(
                            "`{}` takes `{}` in `{}`, not `{}`",
                            function.name.text,
                            self.ty_display(&expected_type),
                            contract.name.text,
                            self.ty_display(&actual_type)
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(actual.span)
                        .label(expected.span, "trait parameter declared here"),
                    );
                }
            }
            match (&required.ret, &function.ret) {
                (Some(expected), Some(actual)) => {
                    let written = crate::syntax::assoc::implemented(expected, implementation);
                    let Some(expected_type) =
                        self.declarations.instantiate_type(&arguments, &written)
                    else {
                        continue;
                    };
                    let expected_type = self.ast_ty(&expected_type);
                    let Some(actual_type) = self.declarations.normalize_type(actual) else {
                        continue;
                    };
                    let actual_type = self.ast_ty(&actual_type);
                    if !signature_types_match(&expected_type, &actual_type) {
                        self.sink.emit(
                            Diagnostic::error(format!(
                                "`{}` returns `{}` in `{}`, not `{}`",
                                function.name.text,
                                self.signature_type(&expected_type, &written),
                                contract.name.text,
                                self.signature_type(&actual_type, actual)
                            ))
                            .with_code(codes::TYPE_MISMATCH)
                            .at(type_span(actual))
                            .label(type_span(expected), "trait result declared here"),
                        );
                    }
                }
                (None, None) => {}
                (expected, actual) => {
                    let shown = |ty: &Option<Type>| {
                        ty.as_ref().map_or("nothing".to_string(), |ty| {
                            format!("`{}`", crate::syntax::pretty::type_str(ty))
                        })
                    };
                    let message = format!(
                        "`{}` returns {} in `{}`, not {}",
                        function.name.text,
                        shown(expected),
                        contract.name.text,
                        shown(actual)
                    );
                    self.sink.emit(
                        Diagnostic::error(message)
                            .with_code(codes::TYPE_MISMATCH)
                            .at(actual.as_ref().map(type_span).unwrap_or(function.name.span))
                            .label(required.name.span, "trait method declared here"),
                    );
                }
            }
        }
    }

    /// `ty` for a message: with its arguments as `written` when it has any.
    fn signature_type(&self, ty: &Ty, written: &Type) -> String {
        match ty {
            Ty::Named(_, Some(_)) => crate::syntax::pretty::type_str(written),
            _ => self.ty_display(ty),
        }
    }

    fn check_trait_value_arguments(
        &mut self,
        contract: &TraitDecl,
        implementation: &ImplDecl,
        arguments: &crate::resolve::declarations::AppliedArguments<'_>,
    ) -> bool {
        // Header values see the impl's explicit parameters, not trait-local names.
        let sym = implementation
            .params
            .params
            .iter()
            .filter_map(|parameter| {
                parameter
                    .bound
                    .as_ref()
                    .map(|bound| (parameter.name.text.clone(), self.ast_ty(bound)))
            })
            .collect();
        let before = self.sink.error_count();
        for parameter in &contract.params.params {
            let Some(value) = self
                .resolved
                .declared(parameter.name.span)
                .and_then(|id| arguments.value(id))
            else {
                continue;
            };
            let Some(bound) = parameter
                .bound
                .as_ref()
                .and_then(|bound| self.declarations.instantiate_type(arguments, bound))
            else {
                continue;
            };
            let expected = self.ast_ty(&bound);
            let errors = self.sink.error_count();
            self.check_expr(value, &sym);
            self.type_literals(&expected, value, LiteralSite::Typed, &sym);
            // Recovery-only data nested in a bound is still unknown, not a mismatch.
            if self.sink.error_count() != errors || !self.is_digital_ty(&expected) {
                continue;
            }
            if self.check_struct_literal_for_ty(&expected, value, &sym)
                || self.assignable(&expected, value, &sym)
            {
                self.check_value_range(&bound, value);
                continue;
            }
            let actual = self.type_of(value, &sym);
            if actual == Ty::Error {
                continue;
            }
            self.sink.emit(
                Diagnostic::error(format!(
                    "value argument for `{}` of trait `{}` has type {}, but {} is required",
                    parameter.name.text,
                    contract.name.text,
                    self.ty_display(&actual),
                    self.ty_display(&expected),
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(expr_span(value))
                .label(parameter.name.span, "trait value parameter declared here"),
            );
        }
        self.sink.error_count() == before
    }
}

/// Contracts do not admit assignment's integer/vector or nominal-family coercions.
pub(super) fn signature_types_match(expected: &Ty, actual: &Ty) -> bool {
    match (expected, actual) {
        (Ty::Error, _) | (_, Ty::Error) => true,
        (
            Ty::Array {
                elem: left,
                family: lf,
                ..
            },
            Ty::Array {
                elem: right,
                family: rf,
                ..
            },
            // Signatures do not admit Vec/array assignment conversions.
        ) => lf == rf && signature_types_match(left, right) && compatible(expected, actual, None),
        (Ty::Tuple(left), Ty::Tuple(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| signature_types_match(left, right))
        }
        _ => expected == actual,
    }
}
