//! Inlined values, aggregates, attributes, and element-wise expressions.

use super::*;

impl<'a> Lowering<'a> {
    /// The declared index range `(left, right)` in written order of a vector or
    /// array type — `[Logic; 7..0]` -> `(7, 0)`, a named `range` const keeps its
    /// direction. Bracket counts ascend; packed widths descend, with the
    /// left index at the MSB. Non-indexed types have no range.
    pub(super) fn declared_range(
        &self,
        ty: &ast::Type,
        env: &HashMap<String, i64>,
    ) -> Option<(i64, i64)> {
        let ast::Type::Indexed {
            index: Some(idx),
            vector,
            ..
        } = ty
        else {
            return None;
        };
        Some(match self.eval_index(idx, env)? {
            EvaluatedIndex::Range(left, right) => (left, right),
            EvaluatedIndex::Scalar(n) => crate::types::consteval::width_array_labels(n, *vector),
        })
    }

    pub(super) fn persisted_layout(&self, local_path: &str) -> Option<&SourceLayout> {
        self.out
            .source_layouts
            .get(&format!("{}.{}", self.cur_instance_path, local_path))
    }

    /// The declared value range retained for a local, when lowering kept one.
    pub(super) fn persisted_range(&self, local_path: &str) -> Option<(i64, i64)> {
        self.persisted_layout(local_path)
            .and_then(SourceLayout::index_range)
            .map(|range| (range.left, range.right))
    }
}
