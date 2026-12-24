//! Lexical source shapes and aggregate projections over canonical leaf values.

use super::*;

impl Lowering<'_> {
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
                arena.slice(value, hi, lo, span)
            })
            .reduce(|higher, next| self.join_elements(&higher, &next, part.field, span))
            .unwrap_or(Expr::Unknown)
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
        self.source_binary(BinOp::Or, &shifted, lower, span)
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
