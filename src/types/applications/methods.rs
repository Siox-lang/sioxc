//! Scoped signature arguments from the selected original implementation.

use super::*;

fn unknown(argument: &TypeArgument) -> bool {
    matches!(
        argument,
        TypeArgument::Type(Ty::Error) | TypeArgument::Value(None)
    )
}

fn bind(
    parameter: DefId,
    argument: &TypeArgument,
    bindings: &mut [(DefId, TypeArgument)],
) -> Option<()> {
    let Some((_, current)) = bindings.iter_mut().find(|(id, _)| *id == parameter) else {
        return Some(());
    };
    if std::mem::discriminant(current) != std::mem::discriminant(argument) {
        return None;
    }
    if unknown(argument) {
        return Some(());
    }
    if unknown(current) {
        *current = argument.clone();
    } else if !current.same_known_argument(argument) {
        return None;
    } else if !argument.contains_error() {
        *current = argument.clone();
    }
    Some(())
}

impl<'a> Checker<'a> {
    /// Infer a factory's original function binders from its expected result.
    pub(in crate::types) fn expected_factory_parameters(
        &self,
        function: &FnDecl,
        implementation: Option<&ImplDecl>,
        expected: &Ty,
    ) -> Option<Vec<Ty>> {
        let declared = function.ret.as_ref()?;
        let check = || {
            let mut bindings = application_arguments(
                &function.generics,
                None,
                &self.declarations,
                &self.enum_values,
                |ty| self.ast_ty(ty),
                |value, ty| {
                    consteval::evaluate_typed(value, ty, &self.constant_environment(), 0).ok()
                },
            )?
            .to_vec();
            self.method_pattern_arguments(declared, expected, &function.generics, &mut bindings)?;
            self.with_arguments(Some(&bindings), || {
                if !super::super::trait_contracts::signature_types_match(
                    &self.ast_ty(declared),
                    expected,
                ) {
                    return None;
                }
                function
                    .params
                    .iter()
                    .map(|parameter| Some(self.ast_ty(parameter.ty.as_ref()?)))
                    .collect()
            })
        };
        match implementation {
            Some(implementation) => self.with_impl_scope(expected, implementation, check)?,
            None => check(),
        }
    }

    /// Keep original impl/trait binders for arguments and results, not only Self.
    pub(in crate::types) fn ast_ty_for_method(
        &self,
        declared: &Type,
        owner: &Ty,
        method: MethodContract<'a>,
    ) -> Ty {
        self.ast_ty_for_impl(declared, owner, method.implementation)
    }

    /// Method, index and conversion signatures share the same original binder scope.
    pub(in crate::types) fn ast_ty_for_impl(
        &self,
        declared: &Type,
        owner: &Ty,
        implementation: &ImplDecl,
    ) -> Ty {
        self.with_impl_scope(owner, implementation, || {
            self.ast_ty_for_owner(declared, owner)
        })
        .unwrap_or(Ty::Error)
    }

    /// Original source bindings constrain every query of the same implementation.
    pub(in crate::types) fn with_impl_scope<R>(
        &self,
        owner: &Ty,
        implementation: &ImplDecl,
        evaluate: impl FnOnce() -> R,
    ) -> Option<R> {
        self.with_impl_operand_scope(owner, implementation, None, evaluate)
    }

    /// An array literal has no fixed element representation yet. Infer the
    /// conversion's source from its declared result without rebinding any
    /// surrounding parameters or changing how a typed receiver is matched.
    pub(in crate::types) fn contextual_impl_source(
        &self,
        implementation: &ImplDecl,
        source: &Type,
        expected: &Ty,
    ) -> Option<(Ty, Ty)> {
        let seed = application_arguments(
            &implementation.params,
            None,
            &self.declarations,
            &self.enum_values,
            |_| Ty::Error,
            |_, _| None,
        )?;
        self.with_arguments(Some(&seed), || {
            let mut inferred = seed.to_vec();
            self.method_pattern_arguments(
                &implementation.target,
                expected,
                &implementation.params,
                &mut inferred,
            )?;
            self.with_arguments(Some(&inferred), || {
                let source = self.ast_ty(source);
                let target = self.ast_ty(&implementation.target);
                (!source.contains_error() && !target.contains_error()).then_some((source, target))
            })
        })
    }

    /// Additional checked input can bind parameters not present in the receiver.
    pub(in crate::types) fn with_impl_operand_scope<R>(
        &self,
        owner: &Ty,
        implementation: &ImplDecl,
        operand: Option<(&Type, &Ty)>,
        evaluate: impl FnOnce() -> R,
    ) -> Option<R> {
        let arguments = |params, args| {
            application_arguments(
                params,
                args,
                &self.declarations,
                &self.enum_values,
                |ty| self.ast_ty(ty),
                |value, ty| {
                    consteval::evaluate_typed(value, ty, &self.constant_environment(), 0).ok()
                },
            )
        };
        let seed = arguments(&implementation.params, None)?;
        let trait_declaration = implementation
            .trait_
            .as_ref()
            .and_then(|path| self.resolved.resolved(path.span))
            .and_then(|id| self.declarations.trait_decl(id));
        let mut seed = seed.to_vec();
        if let Some(declaration) = trait_declaration {
            let arguments = arguments(&declaration.params, None)?;
            for (id, argument) in arguments.iter() {
                match seed.iter_mut().find(|(parameter, _)| parameter == id) {
                    Some((_, current)) => *current = argument.clone(),
                    None => seed.push((*id, argument.clone())),
                }
            }
        }
        if let Ty::Named(_, Some(arguments)) = owner {
            for (id, argument) in arguments.iter() {
                match seed.iter_mut().find(|(parameter, _)| parameter == id) {
                    Some((_, current)) => *current = argument.clone(),
                    None => seed.push((*id, argument.clone())),
                }
            }
        }
        let previous_self = self.current_self_ty.replace(Some(owner.clone()));
        let result = self.with_arguments(Some(&seed), || {
            let mut inferred = seed.clone();
            self.method_pattern_arguments(
                &implementation.target,
                owner,
                &implementation.params,
                &mut inferred,
            )?;
            if let Some((pattern, actual)) = operand {
                self.with_arguments(Some(&inferred.clone()), || {
                    self.method_pattern_arguments(
                        pattern,
                        actual,
                        &implementation.params,
                        &mut inferred,
                    )
                })?;
            }
            self.with_arguments(Some(&inferred), || {
                let trait_arguments = match trait_declaration {
                    Some(declaration) => Some(arguments(
                        &declaration.params,
                        Some(&implementation.trait_args),
                    )?),
                    None => None,
                };
                Some(self.with_arguments(trait_arguments.as_deref(), evaluate))
            })
        });
        self.current_self_ty.replace(previous_self);
        result
    }

    fn method_pattern_arguments(
        &self,
        pattern: &Type,
        actual: &Ty,
        parameters: &Params,
        bindings: &mut [(DefId, TypeArgument)],
    ) -> Option<()> {
        let pattern = self.declarations.normalize_type(pattern)?;
        match (pattern.as_ref(), actual) {
            (Type::Path(path), actual) => {
                if let Some(parameter) = self.resolved.resolved(path.span) {
                    if self.resolved.parameter_kind(parameter)
                        == Some(crate::resolve::ParameterKind::Type)
                    {
                        bind(parameter, &TypeArgument::Type(actual.clone()), bindings)?;
                        return Some(());
                    }
                }
                let expected = self.with_arguments(Some(bindings), || self.ast_ty(&pattern));
                if !super::super::trait_contracts::signature_types_match(&expected, actual) {
                    return None;
                }
            }
            (Type::Generic { base, args, .. }, Ty::Named(owner, Some(actual)))
                if self.declarations.scalar_type_id(base) == Some(*owner) =>
            {
                let applied = self
                    .declarations
                    .arguments(self.declarations.layout_params(*owner)?, args)
                    .ok()?;
                for (parameter, argument) in actual.iter() {
                    match argument {
                        TypeArgument::Type(ty) => {
                            if let Some(pattern) = applied.type_argument(*parameter) {
                                self.method_pattern_arguments(pattern, ty, parameters, bindings)?;
                            }
                        }
                        TypeArgument::Value(_) => {
                            if let Some(Expr::Path(path)) = applied.value(*parameter) {
                                if let Some(parameter) =
                                    self.resolved.resolved(path.span).filter(|id| {
                                        parameters.params.iter().any(|parameter| {
                                            self.resolved.declared(parameter.name.span) == Some(*id)
                                        })
                                    })
                                {
                                    bind(parameter, argument, bindings)?;
                                    continue;
                                }
                            }
                            let expected =
                                self.with_arguments(Some(bindings), || self.ast_ty(&pattern));
                            let Ty::Named(_, Some(expected)) = expected else {
                                return None;
                            };
                            let (_, expected) = expected.iter().find(|(id, _)| id == parameter)?;
                            if !expected.same_known_argument(argument) {
                                return None;
                            }
                        }
                    }
                }
            }
            (Type::Tuple { elems, .. }, Ty::Tuple(actual)) => {
                if elems.len() != actual.len() {
                    return None;
                }
                for (pattern, actual) in elems.iter().zip(actual) {
                    self.method_pattern_arguments(pattern, actual, parameters, bindings)?;
                }
            }
            (
                Type::Generic { base, args, .. },
                Ty::Array {
                    elem,
                    len,
                    family: None,
                    ..
                },
            ) if self
                .resolved
                .lang(if *len == 0 { "vec" } else { "array" })
                .is_some_and(|vec| self.declarations.scalar_type_id(base) == Some(vec)) =>
            {
                // An array uses Vec's or Array's methods without manufacturing
                // a nominal application.
                let vec = self.declarations.scalar_type_id(base)?;
                let vec_parameters = self.declarations.layout_params(vec)?;
                let [element] = vec_parameters.params.as_slice() else {
                    return None;
                };
                let arguments = self.declarations.arguments(vec_parameters, args).ok()?;
                let element =
                    arguments.type_argument(self.resolved.declared(element.name.span)?)?;
                self.method_pattern_arguments(element, elem, parameters, bindings)?;
            }
            (Type::Indexed { base, index, .. }, Ty::Array { elem, len, .. }) => {
                let packed = matches!(
                    self.ast_ty(base),
                    Ty::Array {
                        family: Some(_),
                        len: 0,
                        ..
                    }
                );
                if !packed {
                    self.method_pattern_arguments(base, elem, parameters, bindings)?;
                }
                if let (Some(Expr::Path(path)), true) = (index.as_deref(), *len > 0) {
                    if let Some(parameter) = parameters.params.iter().find(|parameter| {
                        self.resolved.declared(parameter.name.span)
                            == self.resolved.resolved(path.span)
                    }) {
                        let value = match parameter.bound.as_ref().map(|bound| self.ast_ty(bound)) {
                            Some(Ty::Integer) => Some(consteval::Value::Integer(i128::from(*len))),
                            Some(Ty::Natural) => Some(consteval::Value::Natural(u64::from(*len))),
                            _ => None,
                        };
                        if let Some(value) = value {
                            bind(
                                self.resolved.declared(parameter.name.span)?,
                                &TypeArgument::Value(Some(ConstantArgument(value))),
                                bindings,
                            )?;
                        }
                    }
                }
                let expected = self.with_arguments(Some(bindings), || self.ast_ty(&pattern));
                if !super::super::trait_contracts::signature_types_match(&expected, actual) {
                    return None;
                }
            }
            (Type::View { target, .. }, actual) => {
                let backing = self
                    .view_backing_type(actual)
                    .map(|target| self.ast_ty(target));
                self.method_pattern_arguments(
                    target,
                    backing.as_ref().unwrap_or(actual),
                    parameters,
                    bindings,
                )?;
            }
            _ => {
                let expected = self.with_arguments(Some(bindings), || self.ast_ty(&pattern));
                if !super::super::trait_contracts::signature_types_match(&expected, actual) {
                    return None;
                }
            }
        }
        Some(())
    }
}
