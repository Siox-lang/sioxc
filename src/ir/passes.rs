//! The source spelling of a called function.

use super::*;

/// The source spelling of a free or associated function path: a bare name
/// (`clog2`), a fully qualified module function (`math::bits::clog2`), or
/// `Type::name` for a static associated function (`Unicode::code`). Semantic
/// lookup of free functions uses [`FunctionIndex`] and never this string.
/// `None` only for an empty or non-path callee.
pub fn call_fn_key(callee: &ast::Expr) -> Option<String> {
    let ast::Expr::Path(p) = callee else {
        return None;
    };
    (!p.segments.is_empty()).then(|| {
        p.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("::")
    })
}
