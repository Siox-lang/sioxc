//! Lexical source shapes and aggregate projections over canonical leaf values.

use super::*;

/// Source signature specialization that must not change body lowering.
#[derive(Default)]
pub(super) struct SourceCallInspection {
    pub(super) parameters: HashMap<String, SourceLayout>,
    pub(super) result: Option<SourceLayout>,
}

#[derive(Default)]
pub(super) struct SourceShapeFrame {
    pub(super) values: HashMap<String, SourceLayout>,
    pub(super) return_layout: Option<SourceLayout>,
    pub(super) function: bool,
    pub(super) source: Option<crate::ir::ProcessValueInline>,
    pub(super) extent: Option<crate::diag::Span>,
    /// What an inlined body's parameters are written as (`self` the
    /// receiver's type, `rhs` its argument's), generic arguments applied:
    /// a call in the body binds its own impl's parameters from them.
    pub(super) written: HashMap<DefId, ast::Type>,
}

pub(super) struct SourceShapeGuard<'a>(&'a std::cell::RefCell<Vec<SourceShapeFrame>>);

impl Drop for SourceShapeGuard<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().pop();
    }
}

impl Lowering<'_> {
    pub(super) fn source_shape_scope(
        &self,
        values: HashMap<String, SourceLayout>,
        return_layout: Option<SourceLayout>,
    ) -> SourceShapeGuard<'_> {
        self.source_shapes.borrow_mut().push(SourceShapeFrame {
            values,
            return_layout,
            function: true,
            source: None,
            extent: None,
            written: HashMap::new(),
        });
        SourceShapeGuard(&self.source_shapes)
    }

    pub(super) fn source_lexical_scope(
        &self,
        extent: Option<crate::diag::Span>,
    ) -> SourceShapeGuard<'_> {
        self.source_shapes.borrow_mut().push(SourceShapeFrame {
            extent,
            ..SourceShapeFrame::default()
        });
        SourceShapeGuard(&self.source_shapes)
    }

    /// Retain source identity over the same canonical operands as hardware.
    pub(super) fn inline_source_function(
        &self,
        function: &ast::FnDecl,
        call: crate::diag::Span,
        env: &mut HashMap<String, Val>,
        inspection: Option<&SourceCallInspection>,
    ) -> Option<Val> {
        let body = function.body.as_ref()?;
        let mut parameters = Vec::new();
        for parameter in &function.params {
            let name = parameter
                .name
                .as_ref()
                .map_or("self", |name| name.text.as_str());
            let value = env.get_mut(name)?;
            let mut fields = Vec::new();
            let id = match value {
                Val::Scalar(expression) => {
                    let mut arena = self.source_values.borrow_mut();
                    let id = arena.append(expression, parameter.span, None);
                    *expression = arena.reference(id);
                    Some(id)
                }
                Val::Fields(values) => {
                    let mut arena = self.source_values.borrow_mut();
                    for (name, expression) in values {
                        let id = arena.append(expression, parameter.span, None);
                        *expression = arena.reference(id);
                        fields.push((name.clone(), Some(id)));
                    }
                    None
                }
            };
            parameters.push(crate::ir::ProcessValueBinding {
                name: name.to_owned(),
                span: parameter.span,
                scope: None,
                // A concrete formal owns its inspection type. Operator bodies
                // deliberately hide packed execution shapes; retain their
                // source types separately without changing body dispatch.
                layout: parameter
                    .ty
                    .as_ref()
                    .map(|ty| self.source_layout(ty, &self.cur_env))
                    .filter(|layout| layout.bit_width().is_some())
                    .or_else(|| {
                        inspection
                            .and_then(|types| types.parameters.get(name))
                            .cloned()
                    })
                    .or_else(|| self.source_bound_layout(name)),
                value: id,
                fields,
            });
        }
        let name = self
            .resolved
            .declared(function.name.span)
            .and_then(|id| self.resolved.qualified_name(id))
            .unwrap_or_else(|| function.name.text.clone());
        let source = crate::ir::ProcessValueInline {
            name,
            function: function.span,
            call,
            result_span: body.span,
            result_layout: inspection
                .and_then(|types| types.result.clone())
                .or_else(|| self.source_return_layout()),
            aggregate: None,
            branches: Vec::new(),
            parameters,
            locals: Vec::new(),
        };
        self.source_shapes.borrow_mut().last_mut()?.source = Some(source);
        let result = self.inline_block(&body.stmts, env);
        let mut source = self.source_shapes.borrow_mut().last_mut()?.source.take()?;
        let (result, result_span) = result?;
        source.result_span = result_span;
        let mut arena = self.source_values.borrow_mut();
        // Each expansion appends fresh boundaries. Keep their shared source
        // identity independent of subsequent arena compaction/remapping.
        let expansion = arena.ir.values.len() as u64;
        let mut wrap = |expression: Expr, path: Option<String>| {
            source.aggregate = path.map(|path| (expansion, path));
            let operand = arena.append(&expression, source.result_span, None);
            let node = &arena.ir.values[operand.0 as usize];
            let value = ProcessValue {
                span: call,
                ty: node.ty.clone(),
                bit_width: node.bit_width,
                kind: ProcessValueKind::InlineCall {
                    operand,
                    source: Box::new(source.clone()),
                },
            };
            let layout = arena.ir.value_layouts[operand.0 as usize].clone();
            let id = arena.push_node(value, layout);
            arena.reference(id)
        };
        Some(match result {
            Val::Scalar(expression) => Val::Scalar(wrap(expression, None)),
            Val::Fields(fields) => Val::Fields(
                fields
                    .into_iter()
                    .map(|(name, value)| (name.clone(), wrap(value, Some(name))))
                    .collect(),
            ),
        })
    }

    /// Whether `value` is computed from a parameter of the function being
    /// inlined.
    pub(super) fn reads_source_parameter(&self, value: &Expr) -> bool {
        let frames = self.source_shapes.borrow();
        let source = (frames.iter().rev())
            .find(|frame| frame.function)
            .and_then(|frame| frame.source.as_ref());
        let Some(source) = source else {
            return false;
        };
        let bound = |id: &ProcessValueId| {
            (source.parameters.iter()).any(|parameter| {
                parameter.value == Some(*id)
                    || (parameter.fields.iter()).any(|(_, field)| *field == Some(*id))
            })
        };
        let arena = self.source_values.borrow();
        arena.reachable(value).iter().any(bound)
    }

    pub(super) fn source_inline_local(
        &self,
        name: &str,
        span: crate::diag::Span,
        layout: Option<SourceLayout>,
        value: &mut Val,
    ) {
        let mut frames = self.source_shapes.borrow_mut();
        let scope = frames.last().and_then(|frame| frame.extent);
        let Some(source) = frames
            .iter_mut()
            .rev()
            .find(|frame| frame.function)
            .and_then(|frame| frame.source.as_mut())
        else {
            return;
        };
        let mut arena = self.source_values.borrow_mut();
        let mut fields = Vec::new();
        let id = match value {
            Val::Scalar(expression) => {
                let id = arena.append(expression, span, None);
                *expression = arena.reference(id);
                Some(id)
            }
            Val::Fields(values) => {
                for (name, expression) in values {
                    let id = arena.append(expression, span, None);
                    *expression = arena.reference(id);
                    fields.push((name.clone(), Some(id)));
                }
                None
            }
        };
        source.locals.push(crate::ir::ProcessValueBinding {
            name: name.to_owned(),
            span,
            scope,
            layout,
            value: id,
            fields,
        });
    }

    /// Return locations belong to the selected arm, not its reused value ID.
    pub(super) fn source_inline_select(
        &self,
        condition: Expr,
        (then_value, then_span): (Val, crate::diag::Span),
        (else_value, else_span): (Val, crate::diag::Span),
        span: crate::diag::Span,
    ) -> (Val, crate::diag::Span) {
        let value = self.source_select_value(condition, then_value, else_value, span);
        if let Some(source) = self
            .source_shapes
            .borrow_mut()
            .iter_mut()
            .rev()
            .find(|frame| frame.function)
            .and_then(|frame| frame.source.as_mut())
        {
            let mut record = |expression: &Expr| {
                if let Expr::Canonical { value, .. } = expression {
                    source.branches.push((*value, [then_span, else_span]));
                }
            };
            match &value {
                Val::Scalar(expression) => record(expression),
                Val::Fields(fields) => {
                    for (_, expression) in fields {
                        record(expression);
                    }
                }
            }
        }
        (value, span)
    }

    pub(super) fn source_return_layout(&self) -> Option<SourceLayout> {
        self.source_shapes
            .borrow()
            .iter()
            .rev()
            .find(|frame| frame.function)
            .and_then(|frame| frame.return_layout.clone())
    }

    pub(super) fn bind_source_shape(&self, name: String, layout: SourceLayout) {
        if let Some(frame) = self.source_shapes.borrow_mut().last_mut() {
            frame.values.insert(name, layout);
        }
    }

    /// Record the written types of the innermost function frame's parameters.
    pub(super) fn bind_written_parameters(&self, written: HashMap<DefId, ast::Type>) {
        if let Some(frame) = self.source_shapes.borrow_mut().last_mut() {
            frame.written = written;
        }
    }

    /// The written type of a parameter of the body being lowered.
    pub(super) fn source_written_parameter(&self, id: DefId) -> Option<ast::Type> {
        for frame in self.source_shapes.borrow().iter().rev() {
            if let Some(ty) = frame.written.get(&id) {
                return Some(ty.clone());
            }
            if frame.function {
                break;
            }
        }
        None
    }

    pub(super) fn source_bound_layout(&self, name: &str) -> Option<SourceLayout> {
        for frame in self.source_shapes.borrow().iter().rev() {
            if let Some(layout) = frame.values.get(name) {
                return Some(layout.clone());
            }
            // A caller's same-spelled local is never a callee parameter.
            if frame.function {
                break;
            }
        }
        None
    }

    pub(super) fn source_function_return_layout(
        &self,
        function: &ast::FnDecl,
        shapes: &HashMap<String, SourceLayout>,
    ) -> Option<SourceLayout> {
        let ty = function.ret.as_ref()?;
        if let ast::Type::Path(path) = ty {
            if path.segments.len() == 1 {
                let name = &path.segments[0].text;
                if name == "Self" {
                    return shapes.get("self").cloned();
                }
                // The function's own binder, by identity, not its spelling.
                let binder = self.resolved.resolved(path.span).filter(|&binder| {
                    function.generics.params.iter().any(|parameter| {
                        self.resolved.declared(parameter.name.span) == Some(binder)
                    })
                });
                if let Some(binder) = binder {
                    return function.params.iter().find_map(|parameter| {
                        (matches!(&parameter.ty, Some(ast::Type::Path(written))
                            if self.resolved.resolved(written.span) == Some(binder)))
                        .then(|| shapes.get(&parameter.name.as_ref()?.text).cloned())
                        .flatten()
                    });
                }
            }
        }
        let declared = self.source_layout(ty, &self.cur_env);
        if declared.bit_width().is_some() {
            return Some(declared);
        }
        self.body_result_layout(function, |name| shapes.get(name).cloned())
            .or(Some(declared))
    }

    /// The shape a function with an unsized result (`-> [Logic]`) returns,
    /// read from its body (see [`returned_shapes`]): a returned `let`'s
    /// declared type, or a returned parameter's argument (`parameter`).
    pub(super) fn body_result_layout(
        &self,
        function: &ast::FnDecl,
        parameter: impl Fn(&str) -> Option<SourceLayout>,
    ) -> Option<SourceLayout> {
        // A returned local sized from a parameter (`let r: [Logic; v::length]`)
        // reads that parameter's attributes from its argument's shape.
        let mut env = self.cur_env.clone();
        for name in function.params.iter().map(|parameter| {
            parameter
                .name
                .as_ref()
                .map_or("self", |name| name.text.as_str())
        }) {
            let Some(range) = parameter(name).and_then(|layout| layout.index_range()) else {
                continue;
            };
            for (attribute, value) in [
                ("left", range.left),
                ("right", range.right),
                ("high", range.left.max(range.right)),
                ("low", range.left.min(range.right)),
                ("length", range.left.abs_diff(range.right) as i64 + 1),
            ] {
                env.insert(format!("{name}::{attribute}"), value);
            }
        }
        returned_shapes(function)
            .into_iter()
            .find_map(|(name, declared)| match declared {
                Some(ty) => {
                    Some(self.source_layout(ty, &env)).filter(|layout| layout.bit_width().is_some())
                }
                None => parameter(name),
            })
    }

    /// What one index step of an array selects: an element, or for a
    /// constant slice (`arr[1..2]`, `arr[2..]`) a sub-array numbered by
    /// position from 0, as an index into a slice counts (#314).
    pub(super) fn array_step_layout(
        &self,
        layout: &SourceLayout,
        index: &ast::Expr,
    ) -> Option<SourceLayout> {
        let LayoutKind::Array { element, .. } = &layout.kind else {
            return None;
        };
        if !matches!(
            index,
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) {
            return Some((**element).clone());
        }
        let length = i64::try_from(self.slice_labels(layout, index)?.len()).ok()?;
        Some(SourceLayout {
            span: layout.span,
            kind: LayoutKind::Array {
                range: Some(crate::ir::LayoutRange {
                    left: 0,
                    right: length - 1,
                }),
                element: element.clone(),
            },
        })
    }

    /// The labels a constant slice of an array selects, in its order:
    /// `arr[3..1]` is 3, 2, 1, and an open end is the array's own.
    pub(super) fn slice_labels(
        &self,
        layout: &SourceLayout,
        index: &ast::Expr,
    ) -> Option<Vec<i64>> {
        let range = layout.index_range()?;
        let (lo, hi) = match index {
            ast::Expr::Range { lo, hi, .. } => (Some(lo.as_ref()), Some(hi.as_ref())),
            ast::Expr::PartialRange { lo, hi, .. } => (lo.as_deref(), hi.as_deref()),
            _ => return None,
        };
        let bound = |bound: Option<&ast::Expr>, open: i64| match bound {
            Some(bound) => self.eval_const(bound, &self.cur_env),
            None => Some(open),
        };
        Some(loop_range(bound(lo, range.left)?, bound(hi, range.right)?))
    }

    /// Recover a concrete shape without copying an operand AST into its users.
    pub(super) fn source_operand_layout(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<SourceLayout> {
        // A widened operand has its promoted format, not its declaration's.
        if let Some(crate::types::Ty::Array {
            len,
            family: Some(family),
            low,
            ..
        }) = self.promotion_of(expression)
        {
            return Some(SourceLayout {
                span: ast::expr_span(expression),
                kind: self.family_packed_kind(*family, *len, *low)?,
            });
        }
        if let Some(layout) = self.source_call_layout(expression) {
            let root = access_steps(expression).map(|(root, _)| root);
            if root.as_ref().is_none_or(|root| !env.contains_key(root)) {
                return Some(layout);
            }
        }
        if let Some((root, steps)) = access_steps(expression) {
            if env.contains_key(&root) {
                let mut layout = self.source_bound_layout(&root)?;
                for step in steps {
                    layout = match (step, &layout.kind) {
                        (AccessStep::Field(name), LayoutKind::Struct { fields, .. }) => fields
                            .iter()
                            .find(|field| field.name == name)?
                            .layout
                            .clone(),
                        (AccessStep::Index(index), LayoutKind::Array { .. }) => {
                            self.array_step_layout(&layout, index)?
                        }
                        (AccessStep::Index(index), LayoutKind::Packed { .. }) => {
                            self.source_packed_result_layout(&layout, index, env)?
                        }
                        _ => return None,
                    };
                }
                return Some(layout);
            }
        }
        if let Some(ty) = self.block_local_type(expression) {
            return Some(self.source_layout(&ty, &self.cur_env));
        }
        // A constant has its declared type's shape: `self[3]` of an operator
        // body bound to one indexes it as it would a signal.
        if let Some(constant) = match expression {
            ast::Expr::Path(path) => self.free_fns.constant_owner(path),
            _ => None,
        }
        .and_then(|owner| self.free_fns.declarations().constant(owner))
        {
            return Some(self.source_layout(&constant.ty, &self.cur_env));
        }
        if let Some(layout) = self.persisted_operand_layout(expression) {
            return Some(layout);
        }
        match expression {
            ast::Expr::Field { base, field, .. } => {
                let layout = self.source_operand_layout(base, env)?;
                let LayoutKind::Struct { fields, .. } = layout.kind else {
                    return None;
                };
                fields
                    .into_iter()
                    .find(|candidate| candidate.name == field.text)
                    .map(|field| field.layout)
            }
            ast::Expr::SysAttr { base, attr, .. } if attr.text == "old" => {
                self.source_operand_layout(base, env)
            }
            ast::Expr::Call { callee, args, .. } => {
                if let Some(argument) = self.generic_return_argument(callee, args) {
                    return self.source_operand_layout(argument, env);
                }
                // `unsigned(v)`: the argument's shape under the new family.
                if let ast::Expr::Path(path) = callee.as_ref() {
                    if let ([argument], Some(family)) = (
                        args.as_slice(),
                        self.type_path_owner(path)
                            .and_then(|family| self.family_of(family)),
                    ) {
                        let mut layout = self.source_operand_layout(argument, env)?;
                        if let LayoutKind::Packed {
                            width,
                            field,
                            family: target,
                            owner,
                            signed,
                            range,
                            element_enum,
                            element_owner,
                            ..
                        } = &mut layout.kind
                        {
                            *signed = self.family_signed(family);
                            *target = self.type_key((family, None));
                            *owner = Some(family);
                            // Codes become the bits of the family's own.
                            if *field > 1 {
                                *width /= *field;
                                *field = 1;
                                *range = Some(LayoutRange {
                                    left: i64::from(*width) - 1,
                                    right: 0,
                                });
                                *element_enum = self.family_element_enum(family);
                                *element_owner = self.free_fns.family_element_enum(family);
                            }
                        }
                        return Some(layout);
                    }
                }
                // `unsigned<8>(x)`: that family at that width. Without it a
                // method on the conversion (`unsigned<8>(64).count_ones()`)
                // had no shape for `self[i]`.
                if let ast::Expr::Index { base, index, .. } = callee.as_ref() {
                    if let ast::Expr::Path(path) = base.as_ref() {
                        if let Some(family) = self.type_path_owner(path) {
                            if let Some(family) = self.family_of(family) {
                                let (left, right) = match index.as_ref() {
                                    ast::Expr::Range { lo, hi, .. } => (
                                        self.eval_const(lo, &self.cur_env)?,
                                        self.eval_const(hi, &self.cur_env)?,
                                    ),
                                    width => (self.eval_const(width, &self.cur_env)? - 1, 0),
                                };
                                return Some(SourceLayout {
                                    span: ast::expr_span(expression),
                                    kind: LayoutKind::Packed {
                                        width: u32::try_from(left.abs_diff(right) + 1).ok()?,
                                        field: 1,
                                        range: Some(crate::ir::LayoutRange { left, right }),
                                        element: None,
                                        element_enum: self.family_element_enum(family),
                                        element_owner: self.free_fns.family_element_enum(family),
                                        signed: self.family_signed(family),
                                        owner: Some(family),
                                        family: self.type_key((family, None)),
                                    },
                                });
                            }
                        }
                    }
                }
                if let ast::Expr::Field { base, field, .. } = callee.as_ref() {
                    let family = self.operand_type(base)?;
                    let function = self.find_method(family, &field.text, None)?;
                    if self.free_fns.returns_self(function) {
                        return self.source_operand_layout(base, env);
                    }
                    // The result as written for this receiver: a generic
                    // impl's `-> Matrix<T, C, R>` with its parameters bound
                    // from the receiver's and arguments' types. Laid out
                    // unbound it was opaque, and a method on the result
                    // (`a.transpose().apply(v)`) could not index `self`.
                    let declared = self
                        .argument_written_type(expression)
                        .map(|ty| self.source_layout(&ty, &self.cur_env));
                    if declared
                        .as_ref()
                        .is_some_and(|layout| layout.bit_width().is_some())
                    {
                        return declared;
                    }
                    // `-> T` of a generic method: the returned argument's
                    // shape (`return val`), or the receiver field's
                    // (`return self.item`). The declared `T` had none, and
                    // the result had no aggregate form (#234, #235).
                    let parameters = function
                        .params
                        .iter()
                        .filter(|parameter| !parameter.is_self)
                        .zip(args)
                        .collect::<Vec<_>>();
                    let from_argument = self.body_result_layout(function, |name| {
                        let (_, argument) = parameters.iter().find(|(parameter, _)| {
                            parameter.name.as_ref().is_some_and(|n| n.text == name)
                        })?;
                        self.source_operand_layout(argument, env)
                    });
                    let from_field = || {
                        let field = function.body.as_ref()?.stmts.iter().find_map(|statement| {
                            let ast::Stmt::Return {
                                value: Some(ast::Expr::Field { base, field, .. }),
                                ..
                            } = statement
                            else {
                                return None;
                            };
                            matches!(base.as_ref(), ast::Expr::Path(path)
                                if path.segments.len() == 1 && path.segments[0].text == "self")
                            .then_some(field)
                        })?;
                        let LayoutKind::Struct { fields, .. } =
                            self.source_operand_layout(base, env)?.kind
                        else {
                            return None;
                        };
                        fields
                            .into_iter()
                            .find(|candidate| candidate.name == field.text)
                            .map(|candidate| candidate.layout)
                    };
                    return from_argument.or_else(from_field).or(declared);
                }
                let function = self.free_fns.get(callee)?;
                // `Point::create(x) -> Self` is a `Point`: `Self` is the
                // qualifying type, and laid out bare it was opaque (#266).
                if self.free_fns.returns_self(function) {
                    if let ast::Expr::Path(path) = callee.as_ref() {
                        if path.segments.len() >= 2 {
                            let owner = ast::Type::Path(ast::Path {
                                segments: path.segments[..path.segments.len() - 1].to_vec(),
                                span: path.segments[path.segments.len() - 2].span,
                            });
                            let layout = self.source_layout(&owner, &self.cur_env);
                            if layout.bit_width().is_some() {
                                return Some(layout);
                            }
                        }
                    }
                }
                let declared = self.source_layout(function.ret.as_ref()?, &self.cur_env);
                if declared.bit_width().is_some() {
                    return Some(declared);
                }
                // `-> (A, B)` / `-> Pair<A, B>`: each type parameter is the
                // layout of the argument it binds. Left opaque, the result
                // had no aggregate form in hardware (#258).
                let bound: HashMap<String, SourceLayout> = function
                    .generics
                    .params
                    .iter()
                    .filter_map(|generic| {
                        let (_, argument) = function
                            .params
                            .iter()
                            .filter(|parameter| !parameter.is_self)
                            .zip(args)
                            .find(|(parameter, _)| {
                                matches!(&parameter.ty, Some(ast::Type::Path(path))
                                    if path.segments.len() == 1
                                        && path.segments[0].text == generic.name.text)
                            })?;
                        Some((
                            generic.name.text.clone(),
                            self.source_operand_layout(argument, env)?,
                        ))
                    })
                    .collect();
                if !bound.is_empty() {
                    let holds = crate::ir::storage::codes_held(&self.out.logic_encodings);
                    let substituted = substitute_opaque(declared.clone(), &bound, &holds);
                    if substituted.bit_width().is_some() {
                        return Some(substituted);
                    }
                }
                // `-> [Logic]`: the size is the body's.
                let parameters = function
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .zip(args)
                    .collect::<Vec<_>>();
                self.body_result_layout(function, |name| {
                    let (_, argument) = parameters.iter().find(|(parameter, _)| {
                        parameter.name.as_ref().is_some_and(|n| n.text == name)
                    })?;
                    self.source_operand_layout(argument, env)
                })
                .or(Some(declared))
            }
            // `Pair { .a = 10, .b = 20 }` names its type.
            ast::Expr::Construct { ty: Some(ty), .. } => {
                Some(self.source_layout(ty, &self.cur_env))
                    .filter(|layout| layout.bit_width().is_some())
            }
            ast::Expr::Binary {
                op: ast::BinOp::Custom { symbol, .. },
                lhs,
                rhs,
                ..
            } => {
                let receiver = if matches!(lhs.as_ref(), ast::Expr::Int { .. }) {
                    rhs.as_ref()
                } else {
                    lhs.as_ref()
                };
                let family = self.operand_type(receiver)?;
                let function = self.source_binary_operator(
                    symbol,
                    family,
                    self.operand_type(rhs),
                    ast::expr_span(expression),
                )?;
                let declared = self.source_layout(function.ret.as_ref()?, &self.cur_env);
                if declared.bit_width().is_some() {
                    return Some(declared);
                }
                // A bare Self/family retains its receiver's format; only an
                // explicit result constraint replaces that contextual shape.
                self.source_operand_layout(receiver, env)
            }
            // A struct operator's result is its impl's return type, which
            // need not be its left operand's: `R x K` times `K x C` (#888).
            ast::Expr::Binary { lhs, .. } => self
                .argument_written_type(expression)
                .map(|ty| self.source_layout(&ty, &self.cur_env))
                .filter(|layout| matches!(layout.kind, LayoutKind::Struct { .. }))
                .or_else(|| self.source_operand_layout(lhs, env)),
            ast::Expr::Unary { rhs, .. } => self.source_operand_layout(rhs, env),
            ast::Expr::IfExpr { then, els, .. } => self
                .source_operand_layout(then, env)
                .or_else(|| self.source_operand_layout(els, env)),
            _ => None,
        }
    }

    fn persisted_operand_layout(&self, expression: &ast::Expr) -> Option<SourceLayout> {
        let (root, steps) = access_steps(expression)?;
        let mut layout = self.persisted_layout(&root)?.clone();
        for step in steps {
            layout = match (step, &layout.kind) {
                (AccessStep::Field(name), LayoutKind::Struct { fields, .. }) => fields
                    .iter()
                    .find(|field| field.name == name)?
                    .layout
                    .clone(),
                (AccessStep::Index(index), LayoutKind::Array { .. }) => {
                    self.array_step_layout(&layout, index)?
                }
                (AccessStep::Index(index), LayoutKind::Packed { .. }) => {
                    self.source_packed_result_layout(&layout, index, &HashMap::new())?
                }
                _ => return None,
            };
        }
        Some(layout)
    }

    pub(super) fn lower_source_argument(
        &self,
        expression: &ast::Expr,
        ty: Option<&ast::Type>,
        env: &HashMap<String, Val>,
    ) -> (Val, Option<SourceLayout>) {
        // Concrete formals own storage; unconstrained parameters keep the argument's shape.
        let declared = ty
            .map(|ty| self.source_layout(ty, &self.cur_env))
            .filter(|layout| layout.bit_width().is_some_and(|width| width > 0));
        let layout = declared.or_else(|| self.source_operand_layout(expression, env));
        let value = match &layout {
            Some(layout)
                if matches!(
                    layout.kind,
                    LayoutKind::Array { .. } | LayoutKind::Struct { .. }
                ) || (layout.field() > 1 && Self::reads_shape(expression, layout))
                    || layout.composite_element().is_some()
                    || matches!(
                        expression,
                        ast::Expr::StrLit { .. } | ast::Expr::BitStrLit { .. }
                    ) && matches!(layout.kind, LayoutKind::Packed { .. }) =>
            {
                self.lower_shaped_source(expression, env, layout)
            }
            _ => self.lower_val_env(expression, env),
        };
        let value = match &layout {
            Some(layout) => {
                self.bind_value_layout(value, layout.clone(), ast::expr_span(expression))
            }
            None => value,
        };
        (value, layout)
    }

    pub(super) fn source_env_attribute(
        &self,
        base: &ast::Expr,
        attribute: &str,
        env: &HashMap<String, Val>,
    ) -> Option<Expr> {
        let (root, _) = access_steps(base)?;
        if !env.contains_key(&root) {
            return None;
        }
        let layout = self.source_operand_layout(base, env)?;
        if attribute == "length" {
            return Some(Expr::Const(layout.length()?));
        }
        let range = layout.index_range()?;
        let value = match attribute {
            "left" => range.left,
            "right" => range.right,
            "high" => range.left.max(range.right),
            "low" => range.left.min(range.right),
            "ascending" => i64::from(range.ascending()),
            _ => return None,
        };
        Some(if value < 0 {
            self.source_values.borrow_mut().unary(
                ProcessUnaryOp::Neg,
                &Expr::Const(value.unsigned_abs()),
                ast::expr_span(base),
            )
        } else {
            Expr::Const(value as u64)
        })
    }

    /// A constant slice bound, including one over a function receiver's
    /// shape (`self[self::low..self::high]`), which the source-level folder
    /// cannot see; `env` holds an inlined body's `self::low`.
    fn slice_bound(&self, bound: &ast::Expr, env: &HashMap<String, Val>) -> Option<i64> {
        fn shape_arithmetic(expression: &ast::Expr) -> bool {
            match expression {
                ast::Expr::Int { .. } | ast::Expr::SysAttr { .. } => true,
                ast::Expr::Binary { lhs, rhs, .. } => {
                    shape_arithmetic(lhs) && shape_arithmetic(rhs)
                }
                _ => false,
            }
        }
        self.eval_const(bound, &self.cur_env).or_else(|| {
            shape_arithmetic(bound)
                .then(|| self.constant_expr(&self.lower_scalar_env(bound, env)))?
        })
    }

    pub(super) fn source_packed_slice_bounds(
        &self,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<ElementSpan> {
        let range = layout.index_range()?;
        let (left, right) = match index {
            ast::Expr::Range { lo, hi, .. } => {
                (self.slice_bound(lo, env)?, self.slice_bound(hi, env)?)
            }
            ast::Expr::PartialRange { lo, hi, .. } => (
                lo.as_deref()
                    .map(|lo| self.eval_const(lo, &self.cur_env))
                    .unwrap_or(Some(range.left))?,
                hi.as_deref()
                    .map(|hi| self.eval_const(hi, &self.cur_env))
                    .unwrap_or(Some(range.right))?,
            ),
            _ => return None,
        };
        Some(ElementSpan {
            left: range.bit_position(left)?,
            right: range.bit_position(right)?,
            field: layout.field(),
        })
    }

    /// The enum the elements of a packed layout are: its family's, or the one
    /// a plain array names.
    pub(super) fn element_owner(&self, layout: &SourceLayout) -> Option<DefId> {
        match &layout.kind {
            LayoutKind::Packed {
                owner: Some(family),
                ..
            } => self.free_fns.family_element_enum(*family),
            LayoutKind::Packed { element_owner, .. } => *element_owner,
            _ => None,
        }
    }

    pub(super) fn source_packed_result_layout(
        &self,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<SourceLayout> {
        let kind = if matches!(
            index,
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        ) {
            let count = self.source_packed_slice_bounds(layout, index, env)?.count();
            let LayoutKind::Packed {
                field,
                family,
                owner,
                signed,
                element_enum,
                element,
                element_owner,
                ..
            } = &layout.kind
            else {
                return None;
            };
            LayoutKind::Packed {
                element: element.clone(),
                element_owner: *element_owner,
                width: count.checked_mul(*field)?,
                field: *field,
                family: family.clone(),
                owner: *owner,
                signed: *signed,
                // `[Bit; 4]` is `0..3`, a vector of four `3..0`.
                range: Some(if family.is_empty() {
                    LayoutRange {
                        left: 0,
                        right: i64::from(count - 1),
                    }
                } else {
                    LayoutRange {
                        left: i64::from(count - 1),
                        right: 0,
                    }
                }),
                element_enum: element_enum.clone(),
            }
        } else if let Some(element) = layout.composite_element() {
            // An element of an array of vectors or structs is one.
            return Some(element.clone());
        } else {
            // An element of a plain array is its enum's value; one of a vector
            // is the bit its encoding gives.
            let (width, element, owner) = match &layout.kind {
                LayoutKind::Packed {
                    field,
                    family,
                    element_enum,
                    element_owner,
                    ..
                } if family.is_empty() => (*field, element_enum.clone(), *element_owner),
                _ => (1, None, None),
            };
            LayoutKind::Scalar {
                width,
                domain: element
                    .clone()
                    .map_or(ScalarDomain::Bits, ScalarDomain::Enum),
                owner,
                nominal: element,
                value_range: None,
            }
        };
        Some(SourceLayout {
            span: ast::expr_span(index),
            kind,
        })
    }

    /// Elements of a packed value, as they are written: against the declared
    /// direction, the first one still becomes the highest, so their order
    /// reverses.
    pub(super) fn packed_elements(
        &self,
        value: &Expr,
        part: ElementSpan,
        span: crate::diag::Span,
    ) -> Expr {
        if !part.reversed() {
            let (hi, lo) = part.bits();
            return self.source_slice(value, hi, lo, span);
        }
        part.positions()
            .map(|position| {
                let (hi, lo) = ElementSpan::one(position, part.field).bits();
                let mut arena = self.source_values.borrow_mut();
                arena.raw_slice(value, hi, lo, span)
            })
            .reduce(|higher, next| self.join_elements(&higher, &next, part.field, span))
            .unwrap_or(Expr::Unknown)
    }

    /// `base` with `value` written to the elements of `part`, as they are
    /// written. `width` is the whole value's.
    pub(super) fn merge_elements(
        &self,
        base: Expr,
        part: ElementSpan,
        value: Expr,
        width: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let value = if part.reversed() {
            self.packed_elements(&value, part.alone(), span)
        } else {
            value
        };
        let (hi, lo) = part.bits();
        self.merge_slice(base, hi, lo, value, width, span)
    }

    /// `higher` above the `width` bits of `lower`.
    pub(super) fn join_elements(
        &self,
        higher: &Expr,
        lower: &Expr,
        width: u32,
        span: crate::diag::Span,
    ) -> Expr {
        let shifted = self.source_binary(BinOp::Shl, higher, &Expr::Const(u64::from(width)), span);
        let joined = self.source_binary(BinOp::Or, &shifted, lower, span);
        if let Expr::Canonical { value, .. } = &joined {
            let mut arena = self.source_values.borrow_mut();
            arena.disjoint_joins.insert(*value);
        }
        joined
    }

    /// The element a constant, in-range index selects.
    pub(super) fn constant_packed_index(
        &self,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<ElementSpan> {
        let range = layout.index_range()?;
        let position =
            range.bit_position(self.constant_expr(&self.lower_scalar_env(index, env))?)?;
        Some(ElementSpan::one(position, layout.field()))
    }

    pub(super) fn source_packed_access(
        &self,
        value: Expr,
        layout: &SourceLayout,
        index: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let span = ast::expr_span(index);
        let range = matches!(
            index,
            ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
        );
        if let Some(element) = layout.composite_element().filter(|_| !range) {
            let field = self.composite_field_at(&value, layout, index, env)?;
            let value = self.element_value(&field, element, span);
            return Some(self.bind_value_layout(value, element.clone(), span));
        }
        let result = if range {
            let part = self.source_packed_slice_bounds(layout, index, env)?;
            self.packed_elements(&value, part, span)
        } else if let Some(part) = self.constant_packed_index(layout, index, env) {
            // A constant index (`v[v::low + k]` in an unrolled loop) is one
            // element; only a runtime one needs the checked mux.
            self.packed_elements(&value, part, span)
        } else {
            let range = layout.index_range()?;
            let labels = loop_range(range.left, range.right);
            let lowered = self.bind_source_expression(self.lower_scalar_env(index, env), span);
            let (&first, rest) = labels.split_first()?;
            let mut valid = self.source_binary(
                BinOp::Eq,
                &lowered,
                &self.source_index_label(first, span),
                span,
            );
            for &label in rest {
                let equal = self.source_binary(
                    BinOp::Eq,
                    &lowered,
                    &self.source_index_label(label, span),
                    span,
                );
                valid = self.source_binary(BinOp::Or, &valid, &equal, span);
            }
            let checked = self.source_values.borrow_mut().checked_index(
                &lowered,
                &valid,
                range.left,
                range.right,
                span,
            );
            let mut result = Expr::Const(0);
            for label in labels.into_iter().rev() {
                let part = ElementSpan::one(range.bit_position(label)?, layout.field());
                let condition = self.source_binary(
                    BinOp::Eq,
                    &checked,
                    &self.source_index_label(label, span),
                    span,
                );
                let selected = self.packed_elements(&value, part, span);
                result = self.source_select(&condition, &selected, &result, span);
            }
            result
        };
        Some(self.bind_value_layout(
            Val::Scalar(result),
            self.source_packed_result_layout(layout, index, env)?,
            span,
        ))
    }

    /// Access an environment-bound aggregate with the same checked domain as
    /// a signal/local read. Aggregate selections retain all leaves, so a
    /// nested call can accept a runtime-selected array or struct whole.
    pub(super) fn source_env_access(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let (root, _) = access_steps(expression)?;
        let value = env.get(&root)?.clone();
        self.source_access_value(
            expression,
            env,
            value,
            self.source_bound_layout(&root),
            false,
        )
    }

    /// Constants have the same field/index domains as other shaped values.
    pub(super) fn source_constant_access(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let (path, steps) = access_path(expression)?;
        if steps.is_empty() {
            return None;
        }
        let declaration = self.free_fns.declarations().constant_path(path)?;
        let owner = self.free_fns.constant_decl_owner(declaration)?;
        if let Some(layout) = self.const_layouts.get(&owner) {
            if let Some(value) = self.const_table_read(owner, layout, &steps, env) {
                return Some(value);
            }
        }
        // A packed constant (`U[1]`, `W[2..1]` of a bit pattern) is one
        // scalar, indexed and sliced as a packed signal's value is.
        let value = match self.const_struct_value(&(owner, String::new())) {
            Some(fields) => Val::Fields(fields),
            None => Val::Scalar(self.const_values.get(&(owner, String::new()))?.clone()),
        };
        let layout = self.source_layout(&declaration.ty, &self.cur_env);
        self.source_access_value(expression, env, value, Some(layout), true)
    }

    /// Runtime-selected signal aggregates have no scalar root. Project their
    /// existing leaf values exactly like argument aggregates, without copying
    /// a selected source expression once per destination leaf.
    pub(super) fn source_signal_aggregate_access(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let (root, _) = access_steps(expression)?;
        if env.contains_key(&root) || self.block_local_named(&root).is_some() {
            return None;
        }
        let selected_layout = self.persisted_operand_layout(expression)?;
        if !matches!(
            selected_layout.kind,
            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
        ) {
            return None;
        }
        let layout = self.persisted_layout(&root)?.clone();
        let value = self.aggregate_signal_val(&root)?;
        self.source_access_value(expression, env, value, Some(layout), false)
    }

    /// A selected local aggregate has no signal root. Use the same shape-aware
    /// projection as parameters instead of forcing it through scalar access.
    pub(super) fn source_block_aggregate_access(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        let (root, steps) = access_steps(expression)?;
        if steps.is_empty() || env.contains_key(&root) {
            return None;
        }
        let (_, binding) = self.block_local_named(&root)?;
        let layout = self.source_operand_layout(expression, env)?;
        if !matches!(
            layout.kind,
            LayoutKind::Array { .. } | LayoutKind::Struct { .. }
        ) {
            return None;
        }
        let layout = self.source_layout(&binding.ty, &self.cur_env);
        self.source_access_value(expression, env, binding.value, Some(layout), false)
    }

    pub(super) fn source_access_value(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
        value: Val,
        layout: Option<SourceLayout>,
        constant: bool,
    ) -> Option<Val> {
        let (_, steps) = access_steps(expression)?;
        self.source_access_steps(&steps, env, value, layout, constant)
    }

    /// A read through an element of an array of vectors or structs in one
    /// signal (`ps[i].x`, `s.ps[i].v[3]`): that signal's value, then each
    /// step from it.
    pub(super) fn source_composite_access(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
    ) -> Option<Val> {
        self.source_composite_read(expression, env, false)
    }

    /// [`Self::source_composite_access`], of the signal's previous value
    /// where `old` (`ps[i]::old`).
    pub(super) fn source_composite_read(
        &self,
        expression: &ast::Expr,
        env: &HashMap<String, Val>,
        old: bool,
    ) -> Option<Val> {
        let (root, steps) = access_steps(expression)?;
        if env.contains_key(&root) {
            return None;
        }
        // A block local holds its value whole.
        if let Some((_, binding)) = self.block_local_named(&root) {
            let layout = self.source_layout(&binding.ty, &self.cur_env);
            if old || steps.is_empty() || layout.composite_element().is_none() {
                return None;
            }
            let value @ Val::Scalar(_) = binding.value else {
                return None;
            };
            return self.source_access_steps(&steps, env, value, Some(layout), false);
        }
        let (signal, path, at) = self.composite_root(expression)?;
        let layout = self.persisted_layout(&path)?.clone();
        let value = Val::Scalar(match old {
            true => Expr::Old(signal),
            false => Expr::Current(signal),
        });
        self.source_access_steps(&steps[at..], env, value, Some(layout), false)
    }

    /// The index `index`, lowered to `value`, as the word its labels are
    /// compared with, none of them below zero where `natural`. Kernel index
    /// arithmetic needs a word boundary: -1 must not evaluate in its literal
    /// operand's one bit.
    pub(super) fn source_index_word(&self, index: &ast::Expr, value: Expr, natural: bool) -> Expr {
        let span = ast::expr_span(index);
        let nonnegative_word = self.constant_expr(&value).is_some_and(|value| value >= 0)
            || (natural
                && matches!(self.expr_types.get(&span),
                Some(crate::types::Ty::Array { family: Some(_), len, .. })
                    if *len > 0 && *len < i64::BITS
                        && self.source_evaluated_width(&value) == Some(*len)));
        if nonnegative_word {
            return self.bind_source_expression(value, span);
        }
        let value = self.source_slice(&value, 63, 0, span);
        self.bind_source_scalar(value, span, crate::types::Ty::Integer)
    }

    /// `value`, of `layout`, read through `steps`.
    pub(super) fn source_access_steps(
        &self,
        steps: &[AccessStep<'_>],
        env: &HashMap<String, Val>,
        mut value: Val,
        mut layout: Option<SourceLayout>,
        constant: bool,
    ) -> Option<Val> {
        fn project(value: &Val, prefix: &str) -> Option<Val> {
            let Val::Fields(fields) = value else {
                return None;
            };
            if let Some((_, value)) = fields.iter().find(|(name, _)| name == prefix) {
                return Some(Val::Scalar(value.clone()));
            }
            let fields = fields
                .iter()
                .filter_map(|(name, value)| {
                    let suffix = name.strip_prefix(prefix)?;
                    let suffix = if let Some(suffix) = suffix.strip_prefix('.') {
                        suffix
                    } else if suffix.starts_with('[') {
                        suffix
                    } else {
                        return None;
                    };
                    Some((suffix.to_owned(), value.clone()))
                })
                .collect::<Vec<_>>();
            (!fields.is_empty()).then_some(Val::Fields(fields))
        }
        fn zero(value: &Val) -> Val {
            match value {
                Val::Scalar(_) => Val::Scalar(Expr::Const(0)),
                Val::Fields(fields) => Val::Fields(
                    fields
                        .iter()
                        .map(|(name, _)| (name.clone(), Expr::Const(0)))
                        .collect(),
                ),
            }
        }
        for &step in steps {
            match step {
                AccessStep::Field(name) => {
                    value = project(&value, name)?;
                    layout = layout.as_ref().and_then(|layout| match &layout.kind {
                        LayoutKind::Struct { fields, .. } => fields
                            .iter()
                            .find(|field| field.name == name)
                            .map(|field| field.layout.clone()),
                        _ => None,
                    });
                }
                AccessStep::Index(index) => {
                    if let (Val::Scalar(scalar), Some(shape)) = (&value, &layout) {
                        if matches!(shape.kind, LayoutKind::Packed { .. }) {
                            value = self.source_packed_access(scalar.clone(), shape, index, env)?;
                            layout = Some(self.source_packed_result_layout(shape, index, env)?);
                            continue;
                        }
                    }
                    // A constant slice (`arr[1..2]`): the elements it
                    // selects, under their own labels (#314).
                    if matches!(
                        index,
                        ast::Expr::Range { .. } | ast::Expr::PartialRange { .. }
                    ) {
                        let labels = self.slice_labels(layout.as_ref()?, index)?;
                        let shape = self.array_step_layout(layout.as_ref()?, index)?;
                        let Val::Fields(fields) = &value else {
                            return None;
                        };
                        let mut selected = Vec::new();
                        for (position, label) in labels.into_iter().enumerate() {
                            let element = format!("[{label}]");
                            for (name, leaf) in fields {
                                let Some(rest) = name.strip_prefix(&element) else {
                                    continue;
                                };
                                if rest.is_empty() || rest.starts_with(['.', '[']) {
                                    selected.push((format!("[{position}]{rest}"), leaf.clone()));
                                }
                            }
                        }
                        value = Val::Fields(selected);
                        layout = Some(shape);
                        continue;
                    }
                    let LayoutKind::Array {
                        range: Some(range),
                        element,
                    } = &layout.as_ref()?.kind
                    else {
                        return None;
                    };
                    let index_value = self.lower_scalar_env(index, env);
                    let indices = loop_range(range.left, range.right);
                    // A constant's element at a constant label is that
                    // element, which an element read of it slices directly
                    // (`T[0][2]`): no mux. A runtime value keeps its checked
                    // selection's demand boundary.
                    if let Some(label) = constant
                        .then(|| self.constant_expr(&index_value))
                        .flatten()
                        .filter(|label| indices.contains(label))
                    {
                        value = project(&value, &format!("[{label}]"))?;
                        layout = Some((**element).clone());
                        continue;
                    }
                    let lowered = self.source_index_word(
                        index,
                        index_value,
                        range.left.min(range.right) >= 0,
                    );
                    let span = ast::expr_span(index);
                    let (&first, rest) = indices.split_first()?;
                    let mut valid = self.source_binary(
                        BinOp::Eq,
                        &lowered,
                        &self.source_index_label(first, span),
                        span,
                    );
                    for &position in rest {
                        let equal = self.source_binary(
                            BinOp::Eq,
                            &lowered,
                            &self.source_index_label(position, span),
                            span,
                        );
                        valid = self.source_binary(BinOp::Or, &valid, &equal, span);
                    }
                    let checked = self.source_values.borrow_mut().checked_index(
                        &lowered,
                        &valid,
                        range.left,
                        range.right,
                        span,
                    );
                    let mut selected = None;
                    for position in indices.into_iter().rev() {
                        let candidate = project(&value, &format!("[{position}]"))?;
                        let otherwise = selected.unwrap_or_else(|| zero(&candidate));
                        selected = Some(self.bind_source_value(
                            self.source_select_value(
                                self.source_binary(
                                    BinOp::Eq,
                                    &checked,
                                    &self.source_index_label(position, span),
                                    span,
                                ),
                                candidate,
                                otherwise,
                                span,
                            ),
                            span,
                            None,
                        ));
                    }
                    value = selected?;
                    layout = Some((**element).clone());
                }
            }
        }
        Some(value)
    }
}

/// What a function's body returns by name, with the type a returned `let`
/// declares: where an unsized result (`-> [Logic]`) gets its size. A name
/// without a type is a parameter (or an untyped local, which says nothing).
pub(super) fn returned_shapes(function: &ast::FnDecl) -> Vec<(&str, Option<&ast::Type>)> {
    fn returned<'s>(statements: &'s [ast::Stmt], out: &mut Vec<&'s ast::Expr>) {
        for statement in statements {
            match statement {
                ast::Stmt::Return {
                    value: Some(value), ..
                } => out.push(value),
                ast::Stmt::If(branch) => {
                    returned(&branch.then.stmts, out);
                    let mut rest = branch.else_.as_deref();
                    while let Some(next) = rest {
                        match next {
                            ast::ElseBranch::Block(block) => {
                                returned(&block.stmts, out);
                                rest = None;
                            }
                            ast::ElseBranch::If(inner) => {
                                returned(&inner.then.stmts, out);
                                rest = inner.else_.as_deref();
                            }
                        }
                    }
                }
                ast::Stmt::Match(m) => m.arms.iter().for_each(|arm| returned(&arm.body.stmts, out)),
                ast::Stmt::For { body, .. } | ast::Stmt::While { body, .. } => {
                    returned(&body.stmts, out)
                }
                _ => {}
            }
        }
    }
    let Some(body) = function.body.as_ref() else {
        return Vec::new();
    };
    let mut values = Vec::new();
    returned(&body.stmts, &mut values);
    values
        .into_iter()
        .filter_map(|value| {
            let ast::Expr::Path(path) = value else {
                return None;
            };
            let [segment] = path.segments.as_slice() else {
                return None;
            };
            let name = segment.text.as_str();
            let declared = body.stmts.iter().find_map(|statement| match statement {
                ast::Stmt::Let(l) if l.name.text == name => l.ty.as_ref(),
                _ => None,
            });
            Some((name, declared))
        })
        .collect()
}

/// `layout` with each opaque leaf named by a bound type parameter replaced
/// by that parameter's layout.
fn substitute_opaque(
    layout: SourceLayout,
    bound: &HashMap<String, SourceLayout>,
    holds: &dyn Fn(&str) -> bool,
) -> SourceLayout {
    let kind = match layout.kind {
        LayoutKind::Opaque { name, .. } if bound.contains_key(&name) => {
            return bound[&name].clone()
        }
        LayoutKind::Struct {
            name,
            view,
            owner,
            fields,
            overlay,
        } => LayoutKind::Struct {
            name,
            view,
            owner,
            overlay,
            fields: fields
                .into_iter()
                .map(|field| crate::ir::LayoutField {
                    layout: substitute_opaque(field.layout, bound, holds),
                    ..field
                })
                .collect(),
        },
        LayoutKind::Array { range, element } => {
            let element = substitute_opaque(*element, bound, holds);
            return SourceLayout::array(layout.span, range, element, holds);
        }
        other => other,
    };
    SourceLayout {
        span: layout.span,
        kind,
    }
}
