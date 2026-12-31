//! What must be constant is: an array's length, a range's bounds, a generic
//! argument, a signal's initial value. Each asks the shared evaluator the
//! question lowering asks later, in the kernel's 64 bits, so that a value the
//! design cannot be built from is reported at its source, in one wording.

use super::*;
use consteval::{NotConstant, Reason, Value};

/// Where a constant stands, for what it may be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// An index of a type: a width, a length, or an end of its range.
    Index,
    /// An end of a ranged number's range (`integer<0..N>`), which may lie
    /// past the number's own.
    Limit,
    /// A value argument, at its parameter's type.
    Argument,
}

/// What a place outside a type does with a value the design cannot be built
/// from, for one wording of the report.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    Loop,
    Condition,
    Pattern,
    Slice,
    Initial,
    /// The initial value of a signal that wraps.
    InitialWord,
}

impl Use {
    fn description(self) -> &'static str {
        match self {
            Self::Loop => "a loop's bound",
            Self::Condition => "a generate condition",
            Self::Pattern => "a pattern's bound",
            Self::Slice => "a slice's bound",
            Self::Initial | Self::InitialWord => "a signal's initial value",
        }
    }
}

fn is_zero(value: &Value) -> bool {
    match value {
        Value::Real(value) => *value == 0.0,
        value => value.exact().is_some_and(|value| value.is_zero()),
    }
}

/// The names that hold a value only while the design runs.
fn runtime_names(modules: &[Module], resolved: &Resolved) -> HashSet<DefId> {
    fn in_block(statements: &[Stmt], found: &mut impl FnMut(&Ident)) {
        for statement in statements {
            match statement {
                Stmt::Let(declaration) => found(&declaration.name),
                Stmt::Process(process) => in_block(&process.body.stmts, found),
                Stmt::For { body, .. } | Stmt::While { body, .. } => in_block(&body.stmts, found),
                Stmt::If(branch) => branches(branch, found),
                Stmt::Match(selection) => {
                    for arm in &selection.arms {
                        in_block(&arm.body.stmts, found);
                    }
                }
                _ => {}
            }
        }
    }
    fn branches(branch: &IfStmt, found: &mut impl FnMut(&Ident)) {
        in_block(&branch.then.stmts, found);
        match branch.else_.as_deref() {
            Some(ElseBranch::Block(block)) => in_block(&block.stmts, found),
            Some(ElseBranch::If(next)) => branches(next, found),
            None => {}
        }
    }
    fn members(items: &[ImplItem], found: &mut impl FnMut(&Ident)) {
        for item in items {
            match item {
                ImplItem::Let(declaration) => found(&declaration.name),
                ImplItem::Process(process) => in_block(&process.body.stmts, found),
                ImplItem::Stmt(statement) => in_block(std::slice::from_ref(statement), found),
                ImplItem::Block(scope) => members(&scope.items, found),
                _ => {}
            }
        }
    }
    let mut names = HashSet::new();
    let mut found = |name: &Ident| names.extend(resolved.declared(name.span));
    for item in modules.iter().flat_map(|module| &module.items) {
        match item {
            Item::Entity(entity) => entity.ports.iter().for_each(|port| found(&port.name)),
            Item::Impl(implementation) => members(&implementation.items, &mut found),
            _ => {}
        }
    }
    names
}

impl<'a> Checker<'a> {
    pub(super) fn check_type_constants(&mut self, modules: &'a [Module]) {
        let runtime = runtime_names(modules, self.resolved);
        let mut found = Vec::new();
        crate::syntax::visit::read_roots::modules(
            modules,
            &mut |ty| {
                // One report is enough for a type of a width no layout has.
                if (self.invalid_type_layouts).contains(&(ty as *const Type as usize)) {
                    return;
                }
                crate::syntax::visit::read::ty(
                    ty,
                    &mut |part| self.type_constants(part, &runtime, &mut found),
                    &mut |_| {},
                );
            },
            &mut |_| {},
        );
        crate::syntax::visit::read_roots::modules(modules, &mut |_| {}, &mut |value| {
            if let Expr::Repeat { count, .. } = value {
                let ends = match count.as_ref() {
                    Expr::Range { lo, hi, .. } => vec![lo.as_ref(), hi.as_ref()],
                    count => vec![count],
                };
                for end in ends {
                    if let Some(problem) = self.constant_problem(end, None, Place::Index, &runtime)
                    {
                        let message =
                            format!("the length of an array must be constant, and this {problem}");
                        found.push((expr_span(end), message));
                    }
                }
            }
        });
        for (span, message) in found {
            self.report_not_constant(span, message);
        }
    }

    fn report_not_constant(&mut self, span: Span, message: String) {
        self.error_with_help(
            codes::NON_CONSTANT_INITIALIZER,
            span,
            message,
            "it is read when the design is built, before anything runs".to_string(),
        );
    }

    /// Report an expression of constants that has no value in the kernel's 64
    /// bits. One that reads the running design is its place's own matter.
    pub(super) fn check_folds(&mut self, value: &Expr, place: Use) {
        let environment = self.native_environment();
        let problem = match consteval::evaluate_value(value, &environment, None, 0) {
            Err(NotConstant { reason, span }) => match reason {
                _ if self.stands_elsewhere(value, span) => None,
                _ if reason.failure().is_some() => {
                    (!self.divides_by_known_zero(value, span)).then(|| reason.problem())
                }
                _ if matches!(place, Use::InitialWord) => None,
                Reason::Overflow | Reason::InvalidShift => Some(reason.problem()),
                // A running program may call as deep as its stack.
                Reason::RecursionLimit if !matches!(place, Use::Pattern | Use::Slice) => {
                    Some(reason.problem())
                }
                _ => None,
            },
            Ok(_) => None,
        };
        drop(environment);
        if let Some(problem) = problem {
            self.report_not_constant(
                expr_span(value),
                format!(
                    "{} must be constant, and this {problem}",
                    place.description()
                ),
            );
        }
    }

    fn type_constants(&self, ty: &Type, runtime: &HashSet<DefId>, found: &mut Vec<(Span, String)>) {
        // `declared` is the number the value is one of, where it has one.
        let mut check = |value: &Expr, declared: Option<&Type>, place: Place| {
            let ends = match value {
                Expr::Range { lo, hi, .. } => vec![lo.as_ref(), hi.as_ref()],
                value => vec![value],
            };
            for value in ends {
                if let Some(problem) = self.constant_problem(value, declared, place, runtime) {
                    let what = match place {
                        Place::Argument => "a generic argument",
                        _ => "a type's bound",
                    };
                    found.push((
                        expr_span(value),
                        format!("{what} must be constant, and this {problem}"),
                    ));
                }
            }
        };
        match ty {
            Type::Indexed {
                index: Some(index), ..
            } => check(index, None, Place::Index),
            Type::Generic { base, args, .. } => {
                let owner = match base.as_ref() {
                    Type::Path(path) => self.resolved.resolved(path.span),
                    _ => None,
                };
                let parameters = owner.and_then(|owner| self.declarations.layout_params(owner));
                for (position, argument) in args.iter().enumerate() {
                    let (value, parameter) = match argument {
                        GenericArg::Positional(value) => (
                            value,
                            parameters.and_then(|declared| declared.params.get(position)),
                        ),
                        GenericArg::Named { name, value } => (
                            value,
                            parameters.and_then(|declared| {
                                (declared.params.iter())
                                    .find(|parameter| parameter.name.text == name.text)
                            }),
                        ),
                        _ => continue,
                    };
                    match parameter {
                        Some(parameter) if parameter.is_value() => {
                            check(value, parameter.bound.as_ref(), Place::Argument)
                        }
                        None if matches!(value, Expr::Range { .. }) => {
                            check(value, Some(base), Place::Limit)
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// What keeps `value` from being the constant its place takes, as the end
    /// of a sentence. `None` where it is one, and where that depends on what
    /// an instance binds.
    fn constant_problem(
        &self,
        value: &Expr,
        declared: Option<&Type>,
        place: Place,
        runtime: &HashSet<DefId>,
    ) -> Option<std::borrow::Cow<'static, str>> {
        let environment = self.native_environment();
        let whole = declared.is_none_or(|ty| self.ast_ty(ty) == Ty::Integer);
        let evaluated = match declared {
            Some(ty) if place == Place::Argument => {
                consteval::evaluate_typed(value, ty, &environment, 0)
            }
            _ => Err(NotConstant {
                span: expr_span(value),
                reason: Reason::Unsupported,
            }),
        }
        .or_else(|_| consteval::evaluate_value(value, &environment, None, 0));
        match evaluated {
            Ok(Value::Real(_)) if whole => Some("is not an `integer`".into()),
            Ok(_) => None,
            Err(NotConstant { reason, span }) => match reason {
                Reason::Overflow | Reason::InvalidShift if place == Place::Limit => None,
                _ if self.stands_elsewhere(value, span) => None,
                _ if reason.failure().is_some() => {
                    (!self.divides_by_known_zero(value, span)).then(|| reason.problem())
                }
                Reason::Overflow | Reason::InvalidShift | Reason::RecursionLimit => {
                    Some(reason.problem())
                }
                _ => {
                    let exact = self.constant_environment();
                    let known = consteval::evaluate_value(value, &exact, None, 0).is_ok();
                    (!known && self.is_closed(value, runtime, &mut HashSet::new()))
                        .then(|| reason.problem())
                }
            },
        }
    }

    /// Whether the failure at `span` is of a division written in `value`
    /// itself, which is reported at its divisor.
    fn divides_by_known_zero(&self, value: &Expr, span: Span) -> bool {
        let whole = expr_span(value);
        whole.file == span.file && whole.start <= span.start && span.end <= whole.end
    }

    /// Whether `divisor` is a constant zero.
    pub(super) fn is_constant_zero(&self, divisor: &Expr) -> bool {
        if !self.packed_value(divisor) {
            return self.constant_value(divisor) == Some(0);
        }
        let value = consteval::evaluate_word(divisor, &self.native_environment());
        value.is_ok_and(|value| is_zero(&value)) || self.is_fixed_zero(divisor, 0)
    }

    /// Whether `value` is a fixed-point number written as zero, itself or in
    /// the constant it names: the evaluator has no fixed-point values.
    fn is_fixed_zero(&self, value: &Expr, depth: u32) -> bool {
        let fixed = |ty: Option<&Ty>| {
            matches!(ty, Some(Ty::Array { family: Some(family), .. })
                if super::numeric_rung(self.resolved, *family).is_some_and(|(rung, _)| rung == 2))
        };
        if depth > 64 || !fixed(self.expr_types.borrow().get(&expr_span(value))) {
            return false;
        }
        match value {
            Expr::Path(path) => (self.resolved.resolved(path.span))
                .and_then(|id| self.declarations.constant(id))
                .is_some_and(|constant| self.is_fixed_zero(&constant.value, depth + 1)),
            Expr::Call { args, .. } => {
                let [argument] = args.as_slice() else {
                    return false;
                };
                consteval::evaluate_value(argument, &self.native_environment(), None, 0)
                    .is_ok_and(|value| is_zero(&value))
            }
            _ => false,
        }
    }

    /// Check what `check` does as code that never runs where `condition` is
    /// known to be `skips`: `4 / Z` in `if Z == 0 { 0 } else { 4 / Z }` is
    /// never divided.
    pub(super) fn check_branch(
        &mut self,
        condition: &Expr,
        skips: bool,
        check: impl FnOnce(&mut Self),
    ) {
        let known =
            consteval::evaluate_condition(condition, &self.native_environment(), 0) == Ok(skips);
        self.check_unselected(known, check);
    }

    /// Check a constant's `value`, whose branches that are not selected do
    /// not divide.
    pub(super) fn check_constant_value(
        &mut self,
        constant: &ConstDecl,
        sym: &std::collections::HashMap<String, Ty>,
    ) {
        let known = consteval::evaluate_constant(constant, &self.native_environment(), 0).is_ok();
        self.check_unselected(known, |checker| checker.check_expr(&constant.value, sym));
    }

    fn check_unselected(&mut self, unselected: bool, check: impl FnOnce(&mut Self)) {
        let saved = self.unselected.get();
        self.unselected.set(saved || unselected);
        check(self);
        self.unselected.set(saved);
    }

    /// Whether another rule answers for `value` having no value at `span`: a
    /// number written there is typed by its place, not computed, and a
    /// constant that has none is reported where it is declared.
    fn stands_elsewhere(&self, value: &Expr, span: Span) -> bool {
        let mut found = false;
        crate::syntax::visit::read::expr(value, &mut |_| {}, &mut |part| match part {
            Expr::Int { span: at, .. } => found |= *at == span,
            Expr::Path(path) => {
                found |= self
                    .resolved
                    .resolved(path.span)
                    .and_then(|id| self.declarations.constant(id))
                    .is_some_and(|constant| {
                        consteval::evaluate_constant(constant, &self.native_environment(), 0)
                            .is_err_and(|error| error.reason != Reason::UnknownConstant)
                    });
            }
            _ => {}
        });
        found
    }

    /// Whether the value of `value` is the same in every instance: it reads
    /// constants, and names whose value only the running design has.
    fn is_closed(&self, value: &Expr, runtime: &HashSet<DefId>, seen: &mut HashSet<DefId>) -> bool {
        let mut closed = true;
        crate::syntax::visit::read::expr(value, &mut |_| {}, &mut |part| match part {
            Expr::SysAttr { .. } => closed = false,
            Expr::Path(path) => {
                let owned = path.segments.iter().rev().skip(1).any(|owner| {
                    owner.text == "Self"
                        || self
                            .resolved
                            .resolved(owner.span)
                            .and_then(|id| self.resolved.kind_of(id))
                            == Some(DefKind::Param)
                });
                closed &= !owned
                    && self.resolved.resolved(path.span).is_some_and(|id| {
                        match self.resolved.kind_of(id) {
                            Some(DefKind::EnumVariant | DefKind::Fn) => true,
                            Some(DefKind::Local) => runtime.contains(&id),
                            Some(DefKind::Const) => {
                                !seen.insert(id)
                                    || self.declarations.constant(id).is_some_and(|constant| {
                                        self.is_closed(&constant.value, runtime, seen)
                                    })
                            }
                            _ => false,
                        }
                    });
            }
            _ => {}
        });
        closed
    }

    /// Whether `value` is known when the design is built.
    pub(super) fn is_constant(&self, value: &Expr) -> bool {
        let environment = self.native_environment();
        consteval::evaluate_value(value, &environment, None, 0).is_ok()
            // One past the kernel's word, of an `unsigned<65>`.
            || consteval::evaluate_word(value, &environment).is_ok()
    }
}
