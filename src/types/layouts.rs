//! Declaration-aware layout validation; resolution checks names and arity only.

use super::*;
use crate::resolve::declarations::ArgumentError;

struct LayoutIssue {
    span: Span,
    message: String,
    declaration: Option<Span>,
    width: Option<i128>,
}

impl<'a> Checker<'a> {
    pub(super) fn check_source_layouts(&mut self, modules: &[Module]) {
        crate::syntax::visit::read_roots::modules(
            modules,
            &mut |ty| self.check_type_layout(ty),
            &mut |_| {},
        );
        crate::syntax::visit::read_roots::modules(modules, &mut |_| {}, &mut |value| {
            let Expr::Repeat { count, .. } = value else {
                return;
            };
            // As the type `[T; N]` it is the value of.
            let problem = match self.const_int(count) {
                Some(0) => Some("an array has at least 1 element".to_string()),
                Some(length) if length < 0 => {
                    Some(format!("an array cannot have {length} elements"))
                }
                _ => self.layout_width_problem(count),
            };
            if let Some(problem) = problem {
                self.error(codes::TYPE_MISMATCH, expr_span(count), problem);
            }
        });
    }

    /// A number kernel takes one range, `integer<0..5>`, and `natural` one of
    /// numbers it has. Anything else was no constraint at all.
    fn check_number_range(&mut self, base: &Type, args: &[GenericArg]) {
        let Type::Path(path) = base else {
            return;
        };
        let id = self.resolved.resolved(path.span);
        let is = |name: &str| id.is_some() && self.resolved.builtin(name) == id;
        let Some(kernel) = ["integer", "natural", "real"]
            .into_iter()
            .find(|name| is(name))
        else {
            return;
        };
        let bounds = match args {
            [GenericArg::Positional(Expr::Range { lo, hi, .. })] => Some([lo, hi]),
            // A range constant, or a parameter that is one.
            [GenericArg::Positional(Expr::Path(_)) | GenericArg::PositionalType(Type::Path(_))] => {
                return
            }
            _ => None,
        };
        let Some(bounds) = bounds else {
            let written = args.first().map_or(path.span, |argument| match argument {
                GenericArg::Positional(value) | GenericArg::Named { value, .. } => expr_span(value),
                _ => path.span,
            });
            return self.error_with_help(
                codes::TYPE_MISMATCH,
                written,
                format!("`{kernel}` takes one range"),
                format!("write `{kernel}<0..7>`"),
            );
        };
        for bound in bounds {
            if kernel == "natural" && self.constant_value(bound).is_some_and(|value| value < 0) {
                self.error_with_help(
                    codes::TYPE_MISMATCH,
                    expr_span(bound),
                    "a `natural` is never negative".to_string(),
                    "start its range at 0 or above, or use `integer`".to_string(),
                );
            }
        }
    }

    fn check_type_layout(&mut self, ty: &Type) {
        crate::syntax::visit::read::ty(
            ty,
            &mut |part| match part {
                Type::Indexed {
                    base,
                    index: Some(index),
                    vector,
                    span,
                } => {
                    self.check_layout_expression(index);
                    let one_bit = match index.as_ref() {
                        Expr::Range { lo, hi, .. } => self
                            .const_int(lo)
                            .zip(self.const_int(hi))
                            .is_some_and(|(left, right)| left == right),
                        _ => self.const_int(index) == Some(1),
                    };
                    if *vector
                        && one_bit
                        && matches!(base.as_ref(), Type::Path(path)
                        if self.resolved.resolved(path.span).is_some_and(|family| {
                            is_signed_word(self.resolved, family)
                        }))
                    {
                        self.error_with_help(
                            codes::TYPE_MISMATCH,
                            *span,
                            "a one-bit `signed` holds only its sign bit".to_string(),
                            "use `Bit` for one bit, or give `signed` two bits or more".to_string(),
                        );
                    }
                }
                Type::Generic { base, args, .. } => {
                    self.check_number_range(base, args);
                    for argument in args {
                        if let GenericArg::Positional(value) | GenericArg::Named { value, .. } =
                            argument
                        {
                            self.check_layout_expression(value);
                        }
                    }
                }
                _ => {}
            },
            &mut |_| {},
        );
        let mut issues = Vec::new();
        self.collect_layout_issues(ty, &mut HashSet::new(), &mut issues);
        if !issues.is_empty() {
            self.invalid_type_layouts.insert(ty as *const Type as usize);
        }
        for issue in issues {
            let mut diagnostic = Diagnostic::error(issue.message)
                .with_code(codes::TYPE_MISMATCH)
                .at(issue.span);
            if let Some(declaration) = issue.declaration {
                diagnostic = diagnostic.label(declaration, "layout declared here");
            }
            self.sink.emit(diagnostic);
        }
    }

    /// Unknown widths still diagnose unresolved values and constant-zero divisors.
    fn check_layout_expression(&mut self, value: &Expr) {
        if self.const_int(value).is_some() {
            return;
        }
        let mut unknown = Vec::new();
        let mut attribute_bases = HashSet::new();
        crate::syntax::visit::read::expr(value, &mut |_| {}, &mut |expression| match expression {
            Expr::Path(path)
                if path.segments.len() == 1 && self.resolved.resolved(path.span).is_none() =>
            {
                unknown.push((path.span, path.segments[0].text.clone()));
            }
            Expr::SysAttr { base, .. } => {
                if let Expr::Path(path) = base.as_ref() {
                    attribute_bases.insert(path.span);
                }
            }
            Expr::Binary {
                op: BinOp::Div | BinOp::Rem,
                rhs,
                span,
                ..
            } if self.const_int(rhs) == Some(0) => {
                self.error(
                    codes::TYPE_MISMATCH,
                    *span,
                    "division by a constant zero".to_string(),
                );
            }
            _ => {}
        });
        // Attribute objects have a lexical declaration lookup in the expander.
        for (span, name) in unknown {
            if !attribute_bases.contains(&span) {
                self.error(
                    codes::UNKNOWN_NAME,
                    span,
                    format!("cannot find value `{name}` in this scope"),
                );
            }
        }
    }

    fn layout_width_problem(&self, index: &Expr) -> Option<String> {
        if let Expr::Range { lo, hi, .. } = index {
            let (Some(left), Some(right)) = (self.const_int(lo), self.const_int(hi)) else {
                return None;
            };
            let Some(length) = left.abs_diff(right).checked_add(1) else {
                return Some(format!(
                    "range exceeds the compiler layout maximum of {}",
                    u32::MAX
                ));
            };
            return (length > u128::from(u32::MAX)).then(|| {
                format!(
                    "range contains {length} elements, exceeding the compiler layout maximum of {}",
                    u32::MAX
                )
            });
        }
        match self.const_int(index) {
            Some(width) if width < 0 => Some("a type width cannot be negative".to_string()),
            Some(0) => Some("a type width must be at least 1".to_string()),
            Some(width) if u32::try_from(width).is_err() => Some(format!(
                "type width {width} exceeds the compiler layout maximum of {}",
                u32::MAX
            )),
            None => {
                // A literal outside the analysis domain still exceeds a layout.
                if let Expr::Int { text, .. } = index {
                    if !text.contains('.') {
                        return Some(format!(
                            "type width {text} exceeds the compiler layout maximum of {}",
                            u32::MAX
                        ));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn collect_layout_issues(
        &self,
        ty: &Type,
        active: &mut HashSet<DefId>,
        issues: &mut Vec<LayoutIssue>,
    ) {
        match ty {
            Type::Path(_) => {}
            Type::Indexed { base, index, .. } => {
                self.collect_layout_issues(base, active, issues);
                if let Some(index) = index.as_deref() {
                    if let Some(message) = self.layout_width_problem(index) {
                        issues.push(LayoutIssue {
                            span: expr_span(index),
                            message,
                            declaration: None,
                            width: self.const_int(index),
                        });
                    }
                }
            }
            Type::Generic { base, args, span } => {
                self.collect_layout_issues(base, active, issues);
                let owner = match base.as_ref() {
                    Type::Path(path) => self.resolved.resolved(path.span),
                    _ => None,
                };
                let parameters = owner.and_then(|id| self.declarations.layout_params(id));
                if owner.is_some_and(|id| self.resolved.kind_of(id) == Some(DefKind::TypeAlias))
                    && !self.declarations.valid_alias_arguments(ty)
                {
                    return; // Alias normalization has already diagnosed this application.
                }
                if let (Some(owner), Some(parameters)) = (owner, parameters) {
                    // Arity already has a resolver diagnostic; do not cascade.
                    if args.len() != parameters.params.len() {
                        return;
                    }
                    self.collect_applied_layout(owner, parameters, args, *span, active, issues);
                } else {
                    for argument in args {
                        if let Some(ty) = argument.type_ref() {
                            self.collect_layout_issues(ty, active, issues);
                        }
                    }
                    // Alias targets retain their source identities and width expressions.
                    if let Some(std::borrow::Cow::Owned(normalized)) =
                        self.declarations.normalize_type(ty)
                    {
                        self.collect_layout_issues(&normalized, active, issues);
                    }
                }
            }
            Type::View { target, .. } => self.collect_layout_issues(target, active, issues),
            Type::Tuple { elems, .. } => {
                for elem in elems {
                    self.collect_layout_issues(elem, active, issues);
                }
            }
        }
    }

    fn collect_applied_layout(
        &self,
        owner: DefId,
        parameters: &Params,
        args: &[GenericArg],
        span: Span,
        active: &mut HashSet<DefId>,
        issues: &mut Vec<LayoutIssue>,
    ) {
        let name = self
            .resolved
            .def(owner)
            .map(|definition| definition.name.as_str())
            .unwrap_or("<type>");
        let arguments = match self.declarations.arguments(parameters, args) {
            Ok(arguments) => arguments,
            Err(error) => {
                let (message, span, parameter) = match error {
                    ArgumentError::UnknownName {
                        name: argument,
                        span,
                    } => (
                        format!("`{name}` has no template parameter named `{argument}`"),
                        span,
                        None,
                    ),
                    ArgumentError::Duplicate { parameter, span } => (
                        format!(
                            "template parameter `{}` of `{name}` is supplied more than once",
                            parameters.params[parameter].name.text
                        ),
                        span,
                        Some(parameter),
                    ),
                    ArgumentError::ExpectedType { parameter, span } => (
                        format!(
                            "template parameter `{}` of `{name}` requires a type argument",
                            parameters.params[parameter].name.text
                        ),
                        span,
                        Some(parameter),
                    ),
                    ArgumentError::ExpectedValue { parameter, span } => (
                        format!(
                            "template parameter `{}` of `{name}` requires a value argument",
                            parameters.params[parameter].name.text
                        ),
                        span,
                        Some(parameter),
                    ),
                    ArgumentError::Count { .. } | ArgumentError::Unresolved => return,
                };
                issues.push(LayoutIssue {
                    span,
                    message,
                    declaration: parameter.map(|position| parameters.params[position].name.span),
                    width: None,
                });
                return;
            }
        };
        // Argument order follows declarations, not the binding HashMap's iteration order.
        let before = issues.len();
        for parameter in &parameters.params {
            if let Some(ty) = self
                .resolved
                .declared(parameter.name.span)
                .and_then(|id| arguments.type_argument(id))
            {
                self.collect_layout_issues(ty, active, issues);
            }
        }
        if issues.len() != before {
            return;
        }
        // `B<9>` of a `B<N: integer<1..4>>`.
        for parameter in &parameters.params {
            let range = (parameter.bound.as_ref()).and_then(|bound| self.declared_range(bound));
            let value =
                (self.resolved.declared(parameter.name.span)).and_then(|id| arguments.value(id));
            let (Some((left, right)), Some(value)) = (range, value) else {
                continue;
            };
            let (low, high) = (left.min(right), left.max(right));
            if let Some(value) = (self.constant_value(value)).filter(|v| !(low..=high).contains(v))
            {
                issues.push(LayoutIssue {
                    span,
                    message: format!(
                        "`{}` of `{name}` takes {low}..{high}, not {value}",
                        parameter.name.text
                    ),
                    declaration: Some(parameter.name.span),
                    width: None,
                });
                return;
            }
        }
        // Check syntactically nested arguments before guarding declaration expansion.
        if !active.insert(owner) {
            return;
        }
        for source in self.declarations.layout_types(owner) {
            // Invalid declarations are diagnosed at their definition, not at every use.
            self.collect_layout_issues(source, active, issues);
            let invalid_declaration = issues.len() != before;
            issues.truncate(before);
            if invalid_declaration {
                continue;
            }
            let Some(instantiated) = self.declarations.instantiate_type(&arguments, source) else {
                continue;
            };
            self.collect_layout_issues(&instantiated, active, issues);
            if issues.len() != before {
                // Keep one application diagnostic, at the arguments that made it invalid.
                issues.truncate(before + 1);
                let issue = &mut issues[before];
                issue.declaration.get_or_insert(type_span(source));
                issue.span = span;
                issue.message = match issue.width {
                    Some(width) if width < 1 => format!(
                        "these arguments give `{name}` a width of {width}; a type width must be at least 1"
                    ),
                    _ => format!("these arguments give `{name}` an invalid layout: {}", issue.message),
                };
                break;
            }
        }
        active.remove(&owner);
    }
}
