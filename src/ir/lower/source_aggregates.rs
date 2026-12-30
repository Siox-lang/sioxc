//! Contextual aggregate construction and canonical whole-value writes.

use super::*;

impl Lowering<'_> {
    /// One concatenation part's scalar elements in order: a slice of an
    /// element-wise array as written, a whole one from `'left`, or one bit.
    /// `arr[2..]` on an unpacked array as the written slice `arr[2..3]`,
    /// its open bound taken from the declaration (#296).
    pub(super) fn full_range_slice(&self, expression: &ast::Expr) -> Option<ast::Expr> {
        let ast::Expr::Index { base, index, span } = expression else {
            return None;
        };
        let ast::Expr::PartialRange {
            lo,
            hi,
            span: range_span,
        } = index.as_ref()
        else {
            return None;
        };
        let path = self.folded_elem_path(base).or_else(|| expr_path(base))?;
        // A local's labels, or a port's declared range: `a[..1]` of a port
        // had neither end to fill (#353).
        let (first, last) = match self.local_array.get(&path) {
            Some(labels) => (*labels.first()?, *labels.last()?),
            None => match &self.persisted_layout(&path)?.kind {
                LayoutKind::Array {
                    range: Some(range), ..
                } => (range.left, range.right),
                _ => return None,
            },
        };
        let bound = |given: &Option<Box<ast::Expr>>, open: i64| match given {
            Some(given) => self.eval_const(given, &self.cur_env),
            None => Some(open),
        };
        let left = bound(lo, first)?;
        let right = bound(hi, last)?;
        let bound = |value: i64| {
            Box::new(ast::Expr::Int {
                text: value.to_string(),
                span: *range_span,
            })
        };
        Some(ast::Expr::Index {
            base: base.clone(),
            index: Box::new(ast::Expr::Range {
                lo: bound(left),
                hi: bound(right),
                span: *range_span,
            }),
            span: *span,
        })
    }

    /// A value wrapped into a newtype port (`a: Vector<integer, 3>`), by
    /// the implicit `Assign` (`.a = arr`) or the newtype's constructor
    /// (`.a = Vector<integer, 3>(arr)`): the wrapped value. It is the
    /// newtype's field `0`, so the port's leaf `a.0[i]` reads its `[i]`.
    pub(super) fn newtype_connection<'a>(&self, value: &'a ast::Expr) -> Option<&'a ast::Expr> {
        if self.conversions.contains_key(&ast::expr_span(value)) {
            return Some(value);
        }
        let ast::Expr::Call { callee, args, .. } = value else {
            return None;
        };
        let ast::Expr::Path(path) = callee.as_ref() else {
            return None;
        };
        let constructor = self
            .resolved
            .resolved(path.span)
            .and_then(|id| self.resolved.kind_of(id))
            == Some(crate::resolve::DefKind::Struct);
        match args.as_slice() {
            [inner] if constructor => Some(inner),
            _ => None,
        }
    }

    /// A port connected to a constant slice of an array signal (`.inp =
    /// arr[1..2]`, `arr[2..]`): the array's path, and each of the port's
    /// labels mapped to the array label it reads, by position.
    pub(super) fn slice_connection(
        &self,
        value: &ast::Expr,
        leaves: &[(String, SignalId, Option<ast::Direction>)],
        port: &str,
    ) -> Option<(String, HashMap<i64, i64>)> {
        let full = self.full_range_slice(value);
        let ast::Expr::Index { base, index, .. } = full.as_ref().unwrap_or(value) else {
            return None;
        };
        if !matches!(index.as_ref(), ast::Expr::Range { .. }) {
            return None;
        }
        let path = self.folded_elem_path(base).or_else(|| expr_path(base))?;
        let array = self.persisted_layout(&path)?;
        if !matches!(array.kind, LayoutKind::Array { .. }) {
            return None;
        }
        let selected = self.slice_labels(array, index)?;
        let own = self.port_labels(leaves, port)?;
        (own.len() == selected.len()).then(|| (path, own.into_iter().zip(selected).collect()))
    }

    /// A composite port's own labels in declared order, read off one of its
    /// leaves' signals: the port's layout is kept under its full path.
    fn port_labels(
        &self,
        leaves: &[(String, SignalId, Option<ast::Direction>)],
        port: &str,
    ) -> Option<Vec<i64>> {
        let (name, signal, _) = leaves.first()?;
        let full_name = &self.out.signals.get(signal.0 as usize)?.path;
        let root = full_name.strip_suffix(name.strip_prefix(port)?)?;
        let range = self.out.source_layouts.get(root)?.index_range()?;
        Some(loop_range(range.left, range.right))
    }
}
