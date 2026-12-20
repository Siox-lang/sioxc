//! Specialization of source impls for hardware inline calls.

use super::*;
use crate::resolve::ParameterKind;

#[derive(Default)]
struct ImplBindings {
    types: HashMap<DefId, ast::Type>,
    values: HashMap<DefId, (i64, ast::Expr)>,
}

impl Lowering<'_> {
    pub(super) fn hardware_impl_instance(
        &self,
        function: &ast::FnDecl,
        receiver: &ast::Expr,
        operands: &[ast::Expr],
    ) -> Option<ast::FnDecl> {
        let implementation = self.free_fns.owner(function)?;
        let binders = implementation
            .params
            .params
            .iter()
            .filter_map(|p| self.resolved.declared(p.name.span))
            .collect::<HashSet<_>>();
        if binders.is_empty() {
            return None;
        }
        let mut bindings = ImplBindings::default();
        if let Some(written) = self.argument_written_type(receiver) {
            self.bind_hardware_type(&implementation.target, &written, &binders, &mut bindings)?;
        }
        for (parameter, operand) in function.params.iter().filter(|p| !p.is_self).zip(operands) {
            if let (Some(pattern), Some(written)) =
                (&parameter.ty, self.argument_written_type(operand))
            {
                self.bind_hardware_type(pattern, &written, &binders, &mut bindings)?;
            }
        }
        let values = bindings
            .values
            .into_iter()
            .map(|(id, (_, expr))| (id, expr))
            .collect();
        self.free_fns
            .declarations()
            .instantiate_function(function, bindings.types, &values)
    }

    /// What the parameters of an inlined `function` are written as, read in
    /// the caller: `self` the receiver's type, another parameter its
    /// argument's, or for a literal the instance's declared type. The body's
    /// own calls bind their impls from these (`self.dot(rhs)` in a generic
    /// operator body).
    pub(super) fn inline_written_parameters(
        &self,
        function: &ast::FnDecl,
        instance: Option<&ast::FnDecl>,
        receiver: &ast::Expr,
        operands: &[ast::Expr],
    ) -> HashMap<DefId, ast::Type> {
        let mut operands = operands.iter();
        let mut written = HashMap::new();
        for (index, parameter) in function.params.iter().enumerate() {
            let argument = if parameter.is_self {
                Some(receiver)
            } else {
                operands.next()
            };
            let ty = argument
                .and_then(|argument| self.argument_written_type(argument))
                .or_else(|| instance?.params.get(index)?.ty.clone());
            if let (Some(id), Some(ty)) = (self.free_fns.declarations().parameter_id(parameter), ty)
            {
                written.insert(id, ty);
            }
        }
        written
    }

    fn bind_hardware_type(
        &self,
        pattern: &ast::Type,
        actual: &ast::Type,
        binders: &HashSet<DefId>,
        bindings: &mut ImplBindings,
    ) -> Option<()> {
        use ast::Type;
        let declarations = self.free_fns.declarations();
        let pattern = declarations.normalize_type(pattern)?;
        let actual = declarations.normalize_type(actual)?;
        let type_binder = |path: &ast::Path| {
            self.resolved.resolved(path.span).filter(|id| {
                binders.contains(id)
                    && self.resolved.parameter_kind(*id) == Some(ParameterKind::Type)
            })
        };
        match (pattern.as_ref(), actual.as_ref()) {
            (Type::Path(path), actual) if type_binder(path).is_some() => {
                let id = type_binder(path)?;
                if let Some(previous) = bindings.types.get(&id) {
                    if !super::source_processes::process_layout_same_shape(
                        &self.source_layout(previous, &self.cur_env),
                        &self.source_layout(actual, &self.cur_env),
                    ) {
                        return None;
                    }
                } else {
                    bindings.types.insert(id, actual.clone());
                }
            }
            (
                Type::Generic { base, args, .. },
                Type::Generic {
                    base: given,
                    args: actual,
                    ..
                },
            ) => {
                let owner = declarations.scalar_type_id(base)?;
                if declarations.scalar_type_id(given) != Some(owner) {
                    return None;
                }
                let params = declarations.layout_params(owner)?;
                let pattern = declarations.arguments(params, args).ok()?;
                let actual = declarations.arguments(params, actual).ok()?;
                for id in self.resolved.definition_parameters(owner) {
                    if let (Some(pattern), Some(actual)) =
                        (pattern.type_argument(*id), actual.type_argument(*id))
                    {
                        self.bind_hardware_type(pattern, actual, binders, bindings)?;
                    } else if let (Some(pattern), Some(actual)) =
                        (pattern.value(*id), actual.value(*id))
                    {
                        self.bind_hardware_value(pattern, actual, binders, bindings)?;
                    }
                }
            }
            (
                Type::Indexed {
                    base,
                    index,
                    vector,
                    ..
                },
                Type::Indexed {
                    base: actual,
                    index: actual_index,
                    vector: actual_vector,
                    ..
                },
            ) if vector == actual_vector => {
                self.bind_hardware_type(base, actual, binders, bindings)?;
                if let Some((pattern, actual)) = index.as_deref().zip(actual_index.as_deref()) {
                    self.bind_hardware_value(pattern, actual, binders, bindings)?;
                }
            }
            (Type::Tuple { elems, .. }, Type::Tuple { elems: actual, .. })
                if elems.len() == actual.len() =>
            {
                for (pattern, actual) in elems.iter().zip(actual) {
                    self.bind_hardware_type(pattern, actual, binders, bindings)?;
                }
            }
            // A non-generic position contributes no substitution. Its
            // compatibility was checked before hardware lowering.
            _ => {}
        }
        Some(())
    }

    fn bind_hardware_value(
        &self,
        pattern: &ast::Expr,
        actual: &ast::Expr,
        binders: &HashSet<DefId>,
        bindings: &mut ImplBindings,
    ) -> Option<()> {
        let ast::Expr::Path(path) = pattern else {
            return Some(());
        };
        let Some(id) = self.resolved.resolved(path.span).filter(|id| {
            binders.contains(id) && self.resolved.parameter_kind(*id) == Some(ParameterKind::Value)
        }) else {
            return Some(());
        };
        let value = self.eval_const(actual, &self.cur_env)?;
        if let Some((previous, _)) = bindings.values.get(&id) {
            return (*previous == value).then_some(());
        }
        // Freeze the caller's value before the expression crosses into a
        // callee with its own local/constant bindings.
        let span = ast::expr_span(pattern);
        let literal = ast::Expr::Int {
            text: value.unsigned_abs().to_string(),
            span,
        };
        let literal = if value.is_negative() {
            ast::Expr::Unary {
                op: ast::UnOp::Neg,
                rhs: Box::new(literal),
                span,
            }
        } else {
            literal
        };
        bindings.values.insert(id, (value, literal));
        Some(())
    }
}
