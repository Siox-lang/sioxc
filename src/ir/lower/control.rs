//! The assignment a connection to a place is lowered as, and the match of a
//! value. A process or a statement of an entity is not lowered here: it is an
//! item of the process lowering (`source_processes`).

use super::*;

impl<'a> Lowering<'a> {
    /// Record the signals an untaken generate-`if` branch names, and every
    /// leaf of them, as unbuilt.
    pub(super) fn mark_unbuilt(&mut self, block: &ast::Block) {
        let mut paths = Vec::new();
        crate::syntax::walk::walk_block(&mut block.clone(), &mut |e| {
            if let Some(path) = expr_path(e) {
                paths.push(path);
            }
            true
        });
        for path in paths {
            let (dot, index) = (format!("{path}."), format!("{path}["));
            for (name, id) in &self.locals {
                if *name == path || name.starts_with(&dot) || name.starts_with(&index) {
                    self.unbuilt.insert(id.0);
                }
            }
        }
    }
}

/// `(x, _) = (a, b)` as one assignment per named position, `_` skipped;
/// `None` unless both sides are tuples of one arity.
pub(super) fn tuple_literal_parts(target: &ast::Expr, value: &ast::Expr) -> Option<Vec<ast::Stmt>> {
    let ast::Expr::Tuple { elems: targets, .. } = target else {
        return None;
    };
    // After tuple lowering the value is a positional construct of the tuple
    // struct; the target stays a tuple.
    let (values, span): (Vec<ast::Expr>, _) = match value {
        ast::Expr::Tuple { elems, span } => (elems.clone(), span),
        // `{ .0 = a, .1 = b }`: positions by their numeric field names.
        ast::Expr::Construct { args, span, .. } => {
            let mut positioned = args
                .iter()
                .enumerate()
                .map(|(order, arg)| {
                    let position = match &arg.field {
                        Some(name) => name.text.parse::<usize>().ok()?,
                        None => order,
                    };
                    Some((position, arg.value.clone()?))
                })
                .collect::<Option<Vec<_>>>()?;
            positioned.sort_by_key(|(position, _)| *position);
            (
                positioned.into_iter().map(|(_, value)| value).collect(),
                span,
            )
        }
        _ => return None,
    };
    if targets.len() != values.len() {
        return None;
    }
    let wildcard = |e: &ast::Expr| matches!(e, ast::Expr::Path(path) if matches!(path.segments.as_slice(), [only] if only.text == "_"));
    Some(
        targets
            .iter()
            .zip(&values)
            .filter(|(target, _)| !wildcard(target))
            .map(|(target, value)| ast::Stmt::Assign {
                label: None,
                target: target.clone(),
                value: value.clone(),
                after: None,
                span: *span,
            })
            .collect(),
    )
}

impl Lowering<'_> {}
