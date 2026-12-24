//! Infer exact generic parameters from a concrete array's declared bounds.

use super::*;
use crate::resolve::{DefId, ParameterKind};
use crate::types::consteval::Value;

#[derive(Default)]
struct Affine<'a> {
    constant: i128,
    terms: HashMap<DefId, (&'a ast::Path, i128)>,
}

impl<'a> Affine<'a> {
    fn scale(mut self, factor: i128) -> Option<Self> {
        self.constant = self.constant.checked_mul(factor)?;
        for (_, coefficient) in self.terms.values_mut() {
            *coefficient = coefficient.checked_mul(factor)?;
        }
        self.terms.retain(|_, (_, coefficient)| *coefficient != 0);
        Some(self)
    }

    fn add(mut self, other: Self) -> Option<Self> {
        self.constant = self.constant.checked_add(other.constant)?;
        for (id, (path, coefficient)) in other.terms {
            let term = self.terms.entry(id).or_insert((path, 0));
            term.1 = term.1.checked_add(coefficient)?;
        }
        self.terms.retain(|_, (_, coefficient)| *coefficient != 0);
        Some(self)
    }
}

fn affine<'a>(
    expr: &'a ast::Expr,
    parameters: &HashMap<DefId, &ast::Param>,
    context: &LoweringContext<'_>,
) -> Option<Affine<'a>> {
    match expr {
        ast::Expr::Path(path) => {
            if let Some(id) = context.resolved.resolved(path.span).filter(|id| {
                parameters.contains_key(id)
                    && context.resolved.parameter_kind(*id) == Some(ParameterKind::Value)
            }) {
                return Some(Affine {
                    constant: 0,
                    terms: [(id, (path, 1))].into(),
                });
            }
        }
        ast::Expr::Int { .. } => {}
        ast::Expr::Unary {
            op: ast::UnOp::Neg,
            rhs,
            ..
        } => {
            return affine(rhs, parameters, context)?.scale(-1);
        }
        ast::Expr::Binary { op, lhs, rhs, .. } => {
            let left = affine(lhs, parameters, context)?;
            let right = affine(rhs, parameters, context)?;
            return match op {
                ast::BinOp::Add => left.add(right),
                ast::BinOp::Sub => left.add(right.scale(-1)?),
                ast::BinOp::Mul if left.terms.is_empty() => right.scale(left.constant),
                ast::BinOp::Mul if right.terms.is_empty() => left.scale(right.constant),
                _ => None,
            };
        }
        _ => return None,
    }
    let constant = match process_declared_types(context).constant(expr, None)? {
        Value::Integer(value) => value,
        Value::Natural(value) => i128::from(value),
        _ => return None,
    };
    Some(Affine {
        constant,
        terms: HashMap::new(),
    })
}

/// The value of `expr` with the parameter `unknown` at `value`; `None` where
/// it has none, or reads another parameter.
fn at(
    expr: &ast::Expr,
    unknown: DefId,
    value: i128,
    context: &LoweringContext<'_>,
) -> Option<i128> {
    match expr {
        ast::Expr::Path(path) if context.resolved.resolved(path.span) == Some(unknown) => {
            Some(value)
        }
        ast::Expr::Unary {
            op: ast::UnOp::Neg,
            rhs,
            ..
        } => at(rhs, unknown, value, context)?.checked_neg(),
        ast::Expr::Binary { op, lhs, rhs, .. } => {
            let left = at(lhs, unknown, value, context)?;
            let right = at(rhs, unknown, value, context)?;
            let count = || u32::try_from(right).ok().filter(|count| *count < 64);
            match op {
                ast::BinOp::Add => left.checked_add(right),
                ast::BinOp::Sub => left.checked_sub(right),
                ast::BinOp::Mul => left.checked_mul(right),
                ast::BinOp::Div => left.checked_div(right),
                ast::BinOp::Shl => left.checked_mul(1i128 << count()?),
                ast::BinOp::Shr => Some(left >> count()?),
                _ => None,
            }
        }
        ast::Expr::Path(_) | ast::Expr::Int { .. } => {
            match process_declared_types(context).constant(expr, None)? {
                Value::Integer(value) => Some(value),
                Value::Natural(value) => Some(i128::from(value)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `unsigned<K * K>` or `unsigned<1 << K>` called with a width: no line, so
/// each `K` from 0 is tried, and the only one that gives it is the argument
/// (#971). Two (`K / 2`) leave it open, as none does.
/// ponytail: one unknown, from 0 to 4096 or the width; a second value past
/// that is not seen, and two unknowns need the other arguments' equations.
fn search<'a>(
    width: &'a ast::Expr,
    target: i128,
    parameters: &HashMap<DefId, &ast::Param>,
    context: &LoweringContext<'_>,
) -> Option<(DefId, &'a ast::Path, i128)> {
    fn parameter<'a>(
        expr: &'a ast::Expr,
        is_parameter: &impl Fn(&ast::Path) -> Option<DefId>,
        found: &mut Vec<(DefId, &'a ast::Path)>,
    ) {
        match expr {
            ast::Expr::Path(path) => found.extend(is_parameter(path).map(|id| (id, path))),
            ast::Expr::Unary { rhs, .. } => parameter(rhs, is_parameter, found),
            ast::Expr::Binary { lhs, rhs, .. } => {
                parameter(lhs, is_parameter, found);
                parameter(rhs, is_parameter, found);
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    let is_parameter = |path: &ast::Path| {
        context.resolved.resolved(path.span).filter(|id| {
            parameters.contains_key(id)
                && context.resolved.parameter_kind(*id) == Some(ParameterKind::Value)
        })
    };
    parameter(width, &is_parameter, &mut found);
    let (id, path) = *found.first()?;
    if found.iter().any(|(other, _)| *other != id) {
        return None;
    }
    let mut fits =
        (0..=target.max(4096)).filter(|value| at(width, id, *value, context) == Some(target));
    let value = fits.next()?;
    fits.next().is_none().then_some((id, path, value))
}

pub(super) fn infer<'a>(
    index: &'a ast::Expr,
    layout: crate::ir::LayoutRange,
    parameters: &HashMap<DefId, &ast::Param>,
    context: &LoweringContext<'_>,
) -> Option<Vec<(DefId, &'a ast::Path, i128)>> {
    let equations = match index {
        ast::Expr::Range { lo, hi, .. } => vec![
            (affine(lo, parameters, context)?, i128::from(layout.left)),
            (affine(hi, parameters, context)?, i128::from(layout.right)),
        ],
        width => {
            let target = i128::from(layout.len()?);
            match affine(width, parameters, context) {
                Some(equation) => vec![(equation, target)],
                None => return Some(vec![search(width, target, parameters, context)?]),
            }
        }
    };
    let mut solved = HashMap::new();
    loop {
        let before = solved.len();
        for (equation, target) in &equations {
            let mut residual = target.checked_sub(equation.constant)?;
            let mut open = equation
                .terms
                .iter()
                .filter(|(id, _)| !solved.contains_key(*id));
            let unknown = open.next();
            if open.next().is_some() {
                continue;
            }
            for (id, (_, coefficient)) in &equation.terms {
                if let Some((_, value)) = solved.get(id) {
                    residual = residual.checked_sub(coefficient.checked_mul(*value)?)?;
                }
            }
            match unknown {
                Some((&id, &(path, coefficient))) => {
                    if residual.checked_rem(coefficient)? != 0 {
                        return None;
                    }
                    solved.insert(id, (path, residual.checked_div(coefficient)?));
                }
                None if residual != 0 => return None,
                None => {}
            }
        }
        if solved.len() == before {
            let mut bindings = solved
                .into_iter()
                .map(|(id, (path, value))| (id, path, value))
                .collect::<Vec<_>>();
            bindings.sort_unstable_by_key(|(id, _, _)| id.0);
            return Some(bindings);
        }
    }
}
