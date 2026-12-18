//! Type attributes: `pub attr integers: integer = self::high + 1;` inside a
//! type's implementation makes `x::integers` answer for every value `x` of
//! that type, and `Self::integers` inside its implementation.
//!
//! A type attribute is a shape fact: its value reads only `self`'s
//! attributes (system ones such as `::high`, or other type attributes),
//! constants and arithmetic over them, so a read is a constant, as `x::high`
//! is. The checker validates each declaration ([`codes::INVALID_TYPE_ATTR`])
//! and records each read; after checking, [`expand_type_attrs`] replaces
//! every read with the declared value, `self` standing for the read's base,
//! so later stages only ever see system attributes (`x::high + 1`).

use super::*;
use crate::syntax::walk::{walk_expr, walk_item};

impl<'a> Checker<'a> {
    pub(super) fn type_attr_decl_owner(&self, ty: &Type) -> Option<DefId> {
        let normalized = self.declarations.normalize_type(ty)?;
        let mut head = normalized.as_ref();
        loop {
            match head {
                Type::Generic { base, .. } | Type::Indexed { base, .. } => head = base.as_ref(),
                Type::Path(path) | Type::View { view: path, .. } => {
                    let owner = self
                        .resolved
                        .resolved(path.span)
                        .or_else(|| self.resolved.declared(path.span))?;
                    return matches!(
                        self.resolved.kind_of(owner),
                        Some(
                            DefKind::Builtin
                                | DefKind::Struct
                                | DefKind::Enum
                                | DefKind::View
                                | DefKind::Entity
                        )
                    )
                    .then_some(owner);
                }
                Type::Tuple { .. } => return None,
            }
        }
    }

    fn type_attr_owner(&self, receiver: &Ty) -> Option<DefId> {
        match receiver {
            Ty::Named(owner, _) => Some(*owner),
            Ty::Array {
                family: Some(family),
                ..
            } => self.array_families.get(family).copied(),
            Ty::Integer => self.resolved.builtin("integer"),
            Ty::Natural => self.resolved.builtin("natural"),
            Ty::Real => self.resolved.builtin("real"),
            Ty::Char => self.resolved.builtin("Char"),
            _ => None,
        }
    }

    /// Borrow the original declaration whose impl matches the applied receiver.
    pub(super) fn select_type_attr(
        &self,
        receiver: &Ty,
        name: &str,
    ) -> Option<(DefId, &'a AttrDecl, Ty)> {
        let owner = self.type_attr_owner(receiver)?;
        let mut applicable = self
            .type_attrs
            .get(&(owner, name.to_owned()))?
            .iter()
            .filter_map(|contract| {
                self.with_impl_scope(receiver, contract.implementation, || {
                    self.ast_ty(&contract.declaration.ty)
                })
                .map(|ty| (owner, contract.declaration, ty))
            });
        let selected = applicable.next()?;
        applicable.next().is_none().then_some(selected)
    }

    /// A named type qualifier and a value receiver share the same selection.
    pub(super) fn type_attr(
        &self,
        base: &Expr,
        name: &str,
        sym: &HashMap<String, Ty>,
    ) -> Option<(DefId, &'a AttrDecl, Ty)> {
        self.select_type_attr(&self.type_attr_receiver(base, sym)?, name)
    }

    pub(super) fn type_attr_receiver(&self, base: &Expr, sym: &HashMap<String, Ty>) -> Option<Ty> {
        if let Some(written) = self.written_type_base(base) {
            return Some(self.ast_ty(&written));
        }
        Some(match base {
            Expr::Path(path) if matches!(path.segments.as_slice(), [s] if s.text == "Self") => {
                self.current_impl_target.borrow().clone()?
            }
            // `Packet::total_bytes`: a type named by its path declares it,
            // where read as a value the name had no type (#606).
            Expr::Path(path)
                if self
                    .type_attr_decl_owner(&Type::Path(path.clone()))
                    .is_some() =>
            {
                self.ast_ty(&Type::Path(path.clone()))
            }
            _ => self.type_of(base, sym),
        })
    }

    /// Record a read of a type attribute for expansion, after checking that
    /// a private one is read inside its own type's implementation.
    pub(super) fn check_type_attr_read(
        &mut self,
        owner: DefId,
        declaration: &AttrDecl,
        span: Span,
        receiver: Option<&Ty>,
    ) {
        let current = self
            .current_impl_target
            .borrow()
            .as_ref()
            .and_then(|ty| self.type_attr_owner(ty));
        if !declaration.is_pub && current != Some(owner) {
            self.error_with_help(
                codes::PRIVATE_MEMBER,
                span,
                format!(
                    "type attribute `::{}` is private to `{}`",
                    declaration.name.text,
                    self.resolved
                        .def(owner)
                        .map_or("<unknown>", |definition| definition.name.as_str())
                ),
                "declare it `pub attr` to read it outside the type's implementation".to_string(),
            );
        }
        if let Some(value) = &declaration.default {
            let mut value = value.clone();
            if let Some((receiver, contract)) = receiver.zip(
                self.type_attrs
                    .get(&(owner, declaration.name.text.clone()))
                    .and_then(|contracts| {
                        contracts
                            .iter()
                            .find(|contract| std::ptr::eq(contract.declaration, declaration))
                    }),
            ) {
                self.with_impl_scope(receiver, contract.implementation, || {
                    let bound = self.value_bindings.borrow();
                    walk_expr(&mut value, &mut |expression| {
                        if let Expr::Path(path) = expression {
                            if let Some(number) = self
                                .resolved
                                .resolved(path.span)
                                .and_then(|id| bound.get(&id))
                                .and_then(|value| value.0.integer())
                            {
                                *expression = integer_literal(number, path.span);
                            }
                        }
                        true
                    });
                });
            }
            self.type_attr_reads.insert(span, value);
        }
    }

    /// Check one type attribute declaration: a free name, a value that is a
    /// shape fact, and a value of the declared type.
    pub(super) fn check_type_attr_decl(&mut self, declaration: &AttrDecl, in_trait_impl: bool) {
        let name = declaration.name.text.as_str();
        let taken = if SYS_ATTRS.contains(&name) || PHASE2_ATTRS.contains(&name) {
            Some("a system attribute")
        } else if self
            .resolved
            .resolved(declaration.name.span)
            .is_some_and(|id| self.attr_value_kinds.contains_key(&id))
        {
            Some("a declared metadata attribute")
        } else {
            None
        };
        if let Some(taken) = taken {
            self.error(
                codes::INVALID_TYPE_ATTR,
                declaration.name.span,
                format!("`::{name}` is already {taken}, so a type attribute cannot use it"),
            );
        }
        if in_trait_impl {
            self.error(
                codes::INVALID_TYPE_ATTR,
                declaration.span,
                "a type attribute belongs to the type's own implementation, not a trait's"
                    .to_string(),
            );
        }
        let Some(value) = &declaration.default else {
            self.error(
                codes::INVALID_TYPE_ATTR,
                declaration.span,
                format!("type attribute `::{name}` needs a value: `= self::high + 1`"),
            );
            return;
        };
        if let Some(span) = self.not_a_shape_fact(value) {
            self.error_with_help(
                codes::INVALID_TYPE_ATTR,
                span,
                format!("type attribute `::{name}` must be a shape fact"),
                "it may read `self`'s attributes (`self::high`), constants and arithmetic over \
                 them, never the value itself; a computation on the value is a method"
                    .to_string(),
            );
            return;
        }
        let mut sym = HashMap::new();
        if let Some(ty) = self.current_self_ty.borrow().clone() {
            sym.insert("self".to_string(), ty);
        }
        self.check_expr(value, &sym);
        let expected = self.ast_ty(&declaration.ty);
        if !self.assignable(&expected, value, &sym) {
            self.error(
                codes::TYPE_MISMATCH,
                crate::syntax::ast::expr_span(value),
                format!(
                    "type attribute `::{name}` is declared {} but its value is {}",
                    ty_name(&expected),
                    ty_name(&self.type_of(value, &sym))
                ),
            );
        }
    }

    /// The first part of a type attribute's value that is not a shape fact.
    fn not_a_shape_fact(&self, e: &Expr) -> Option<Span> {
        match e {
            Expr::Int { .. }
            | Expr::SuffixLit { .. }
            | Expr::CharLit { .. }
            | Expr::StrLit { .. }
            | Expr::BitStrLit { .. } => None,
            // A constant or the type's own generic parameter (`= W`, #893).
            Expr::Path(path) => (!matches!(
                self.resolved
                    .resolved(path.span)
                    .and_then(|id| self.resolved.kind_of(id)),
                Some(DefKind::Const | DefKind::Param)
            ))
            .then_some(path.span),
            Expr::SysAttr { base, attr, span } => {
                let on_self = matches!(base.as_ref(), Expr::Path(path)
                    if matches!(path.segments.as_slice(), [s] if s.text == "self" || s.text == "Self"));
                (!on_self || matches!(attr.text.as_str(), "event" | "old")).then_some(*span)
            }
            Expr::Unary { rhs, .. } => self.not_a_shape_fact(rhs),
            Expr::Binary { lhs, rhs, .. } => self
                .not_a_shape_fact(lhs)
                .or_else(|| self.not_a_shape_fact(rhs)),
            Expr::IfExpr {
                cond, then, els, ..
            } => self
                .not_a_shape_fact(cond)
                .or_else(|| self.not_a_shape_fact(then))
                .or_else(|| self.not_a_shape_fact(els)),
            // A free function of shape facts (`clog2(self::length)`).
            Expr::Call {
                callee,
                qualifier: None,
                args,
                bang: false,
                ..
            } if matches!(callee.as_ref(), Expr::Path(_)) => args
                .iter()
                .find_map(|argument| self.not_a_shape_fact(argument)),
            other => Some(crate::syntax::ast::expr_span(other)),
        }
    }
}

/// Replace every type attribute read the checker recorded with the declared
/// value, `self` (and `Self`) standing for the read's base: `x::integers`
/// becomes `x::high + 1`. A value that reads another type attribute expands
/// in turn.
pub fn expand_type_attrs(modules: &mut [Module], typed: &Typed) {
    if typed.type_attr_reads.is_empty() {
        return;
    }
    let mut expand = |e: &mut Expr| expand_read(e, &typed.type_attr_reads, 0);
    for module in modules {
        for item in &mut module.items {
            walk_item(item, &mut expand);
        }
    }
}

fn integer_literal(value: i128, span: Span) -> Expr {
    let magnitude = Expr::Int {
        text: value.unsigned_abs().to_string(),
        span,
    };
    if value < 0 {
        Expr::Unary {
            op: UnOp::Neg,
            rhs: Box::new(magnitude),
            span,
        }
    } else {
        magnitude
    }
}

/// Materialize checked metadata in both applied attributes and substituted reads.
pub fn fold_metadata_constants(modules: &mut [Module], typed: &Typed) {
    if typed.metadata_constants.is_empty() {
        return;
    }
    let mut fold = |e: &mut Expr| {
        let span = expr_span(e);
        let Some(&value) = typed.metadata_constants.get(&span) else {
            return true;
        };
        let literal = Expr::Int {
            text: value.unsigned_abs().to_string(),
            span,
        };
        *e = if value < 0 {
            Expr::Unary {
                op: UnOp::Neg,
                rhs: Box::new(literal),
                span,
            }
        } else {
            literal
        };
        false
    };
    for module in modules {
        for item in &mut module.items {
            walk_item(item, &mut fold);
        }
    }
}

/// Write each partial range index as the explicit range the checker
/// recorded for it (#496), so every lowering path reads one meaning.
pub fn expand_partial_ranges(modules: &mut [Module], typed: &Typed) {
    if typed.partial_ranges.is_empty() {
        return;
    }
    let int = |value: i64, span: Span| -> Expr {
        let magnitude = Expr::Int {
            text: value.unsigned_abs().to_string(),
            span,
        };
        if value < 0 {
            Expr::Unary {
                op: UnOp::Neg,
                rhs: Box::new(magnitude),
                span,
            }
        } else {
            magnitude
        }
    };
    let mut expand = |e: &mut Expr| {
        if let Expr::Index { index, .. } = e {
            if let Expr::PartialRange { span, .. } = index.as_ref() {
                if let Some(&(lo, hi)) = typed.partial_ranges.get(span) {
                    let span = *span;
                    **index = Expr::Range {
                        lo: Box::new(int(lo, span)),
                        hi: Box::new(int(hi, span)),
                        span,
                    };
                }
            }
        }
        true
    };
    for module in modules {
        for item in &mut module.items {
            walk_item(item, &mut expand);
        }
    }
}

/// Give each unsized family constructor its declared target's format:
/// `let f: ufixed<8, 4> = ufixed(x);` lowers as `ufixed<8, 4>(x)` (#532).
pub fn expand_constructor_formats(modules: &mut [Module], typed: &Typed) {
    if typed.constructor_formats.is_empty() {
        return;
    }
    let mut expand = |e: &mut Expr| {
        if let Expr::Call { callee, span, .. } = e {
            if let Some(index) = typed.constructor_formats.get(span) {
                if matches!(callee.as_ref(), Expr::Path(_)) {
                    let base = std::mem::replace(
                        callee.as_mut(),
                        Expr::Int {
                            text: String::new(),
                            span: *span,
                        },
                    );
                    let at = expr_span(&base);
                    **callee = Expr::Index {
                        base: Box::new(base),
                        index: Box::new(index.clone()),
                        span: at,
                    };
                }
            }
        }
        true
    };
    for module in modules {
        for item in &mut module.items {
            walk_item(item, &mut expand);
        }
    }
}

/// `[10, 20, 30]::length` and `arr[0..2]::length`: the length of a value that
/// is not a name, from its checked type. Lowering read the attribute of a
/// declaration only, and these did not lower or read the element's width
/// (#203). A runtime array's length stays a run-time read.
pub fn fold_value_lengths(modules: &mut [Module], resolved: &Resolved, typed: &Typed) {
    // Borrow original constants for evaluation; only rewritten reads are owned.
    let replacements = {
        let declarations = DeclarationIndex::collect(resolved, modules);
        let source = consteval::Source::new(&declarations).with_enums(&typed.enum_values);
        let mut replacements = HashMap::new();
        crate::syntax::visit::read::modules(modules, &mut |_| {}, &mut |expression| {
            let Expr::SysAttr { base, attr, span } = expression else {
                return;
            };
            let attribute = attr.text.as_str();
            if !matches!(
                attribute,
                "length" | "left" | "right" | "high" | "low" | "ascending"
            ) || matches!(base.as_ref(), Expr::Path(_))
            {
                return;
            }
            let labels_for = |index: &Expr| match index {
                Expr::Range { lo, hi, .. } => consteval::evaluate(lo, &source, 0)
                    .ok()
                    .zip(consteval::evaluate(hi, &source, 0).ok()),
                _ => None,
            };
            // A slice or constructor keeps its written labels, not just its width.
            let labels = match base.as_ref() {
                Expr::Array { elems, .. } if !elems.is_empty() => {
                    Some((0, elems.len() as i128 - 1))
                }
                Expr::StrLit { text, .. } if !text.is_empty() => {
                    Some((0, text.chars().count() as i128 - 1))
                }
                Expr::Index { index, .. } => labels_for(index),
                Expr::Call { callee, .. } => match callee.as_ref() {
                    Expr::Index { index, .. } => labels_for(index),
                    _ => None,
                },
                _ => None,
            };
            let replacement = if let ("ascending", Some((left, right))) = (attribute, labels) {
                Some(Expr::Binary {
                    op: BinOp::Le,
                    lhs: Box::new(integer_literal(left, *span)),
                    rhs: Box::new(integer_literal(right, *span)),
                    span: *span,
                })
            } else {
                let value = match (attribute, typed.expr_type(expr_span(base)), labels) {
                    ("length", Some(Ty::Array { len, .. }), _) if *len > 0 => {
                        Some(i128::from(*len))
                    }
                    (_, _, Some((left, right))) => match attribute {
                        "left" => Some(left),
                        "right" => Some(right),
                        "high" => Some(left.max(right)),
                        "low" => Some(left.min(right)),
                        "length" => left
                            .abs_diff(right)
                            .checked_add(1)
                            .and_then(|length| i128::try_from(length).ok()),
                        _ => None,
                    },
                    _ => None,
                };
                value.map(|value| integer_literal(value, *span))
            };
            if let Some(replacement) = replacement {
                replacements.insert(*span, replacement);
            }
        });
        replacements
    };
    crate::syntax::visit::write::modules(modules, &mut |_| {}, &mut |expression| {
        if let Some(replacement) = replacements.get(&expr_span(expression)) {
            *expression = replacement.clone();
        }
    });
}

/// `arr[1..3][0]` is `arr[1]` and `arr[1..3][0..1]` is `arr[1..2]`: an
/// index into a slice counts positions from the slice's left end, as the
/// slice's checked type does. Chained, neither had a hardware form, and a
/// write through one did not lower (#262). Constant bounds only.
pub fn flatten_slice_chains(
    modules: &mut [Module],
    typed: &Typed,
    sink: &mut crate::diag::DiagnosticSink,
) {
    let mut outside: Vec<(Span, String)> = Vec::new();
    // Until nothing changes: `arr[0..5][1..3][0]` becomes `arr[0..5][1]`,
    // itself a chain, which one pass left (#655).
    let mut flatten = |e: &mut Expr| {
        while flatten_once(e, typed, &mut outside) {}
        true
    };
    for module in modules {
        for item in &mut module.items {
            walk_item(item, &mut flatten);
        }
    }
    for (span, message) in outside {
        sink.emit(
            crate::diag::Diagnostic::error(message)
                .with_code(crate::diag::codes::TYPE_MISMATCH)
                .at(span),
        );
    }
}

/// One step of [`flatten_slice_chains`]: true when `e` was rewritten.
fn flatten_once(e: &mut Expr, typed: &Typed, outside: &mut Vec<(Span, String)>) -> bool {
    fn written(e: &Expr) -> Option<i64> {
        match e {
            Expr::Int { text, .. } => text.replace('_', "").parse().ok(),
            // `arr[1..3][-1]` is a constant too, before the slice.
            Expr::Unary {
                op: UnOp::Neg, rhs, ..
            } => written(rhs)?.checked_neg(),
            _ => None,
        }
    }
    // A named or folded constant (`arr[LO..HI][OOB]`) is one too, as the
    // checker found it: unfolded, the chain had no hardware form and an
    // index past the slice was read as a run-time one, unchecked (#695).
    let literal = |e: &Expr| {
        written(e).or_else(|| {
            typed
                .slice_constants
                .get(&crate::syntax::ast::expr_span(e))
                .copied()
        })
    };
    let Expr::Index { base, index, span } = e else {
        return false;
    };
    // The inner slices first: `arr[1..3][0..99][0]` checks `0..99`
    // against `arr[1..3]` before the outer index replaces it (#695).
    while flatten_once(base, typed, outside) {}
    let Expr::Index {
        base: inner,
        index: range,
        ..
    } = base.as_ref()
    else {
        return false;
    };
    let Expr::Range {
        lo,
        hi,
        span: range_span,
    } = range.as_ref()
    else {
        return false;
    };
    let (Some(left), Some(right)) = (literal(lo), literal(hi)) else {
        return false;
    };
    let len = left.abs_diff(right) + 1;
    // An array's slice counts from its left end; a packed vector's from
    // its right, its least significant element, as `let sub = v[5..2];
    // sub[0]` reads `v[2]` (#714).
    let (origin, step) = if typed.packed_slices.contains(range_span) {
        (right, if left >= right { 1 } else { -1 })
    } else {
        (left, if left <= right { 1 } else { -1 })
    };
    // A position past the slice read past it into the array, or out of
    // it altogether (#626).
    let inside = |position: i64| u64::try_from(position).is_ok_and(|p| p < len);
    let at = |position: i64| {
        let value = origin + step * position;
        let magnitude = Expr::Int {
            text: value.unsigned_abs().to_string(),
            span: *span,
        };
        if value < 0 {
            Expr::Unary {
                op: UnOp::Neg,
                rhs: Box::new(magnitude),
                span: *span,
            }
        } else {
            magnitude
        }
    };
    let mapped = match index.as_ref() {
        Expr::Range {
            lo,
            hi,
            span: range_span,
        } => match (literal(lo), literal(hi)) {
            (Some(a), Some(b)) => {
                if !(inside(a) && inside(b)) {
                    outside.push((
                        *range_span,
                        format!(
                            "`{a}..{b}` is outside this {len}-element slice (`0..{}`)",
                            len - 1
                        ),
                    ));
                    return false;
                }
                Expr::Range {
                    lo: Box::new(at(a)),
                    hi: Box::new(at(b)),
                    span: *range_span,
                }
            }
            _ => return false,
        },
        // A runtime index counts the same way: `arr[1..3][i]` is
        // `arr[1 + i]` (#315). ponytail: checked against the array's
        // bounds, not the slice's.
        single => match literal(single) {
            Some(position) => {
                if !inside(position) {
                    outside.push((
                        crate::syntax::ast::expr_span(single),
                        format!(
                            "index {position} is outside this {len}-element slice (`0..{}`)",
                            len - 1
                        ),
                    ));
                    return false;
                }
                at(position)
            }
            None => Expr::Binary {
                op: if step > 0 { BinOp::Add } else { BinOp::Sub },
                lhs: Box::new(at(0)),
                rhs: Box::new(single.clone()),
                span: *span,
            },
        },
    };
    *e = Expr::Index {
        base: inner.clone(),
        index: Box::new(mapped),
        span: *span,
    };
    true
}

/// Expand `e` when it is a recorded read; true when the walk should still
/// descend into it.
fn expand_read(e: &mut Expr, reads: &HashMap<Span, Expr>, depth: usize) -> bool {
    let Expr::SysAttr { base, span, .. } = e else {
        return true;
    };
    // A value defined through itself was reported; stop rather than loop.
    let Some(value) = reads.get(span).filter(|_| depth < 32) else {
        return true;
    };
    let mut replacement = value.clone();
    let base = base.as_ref().clone();
    walk_expr(&mut replacement, &mut |inner: &mut Expr| match inner {
        Expr::Path(path) if matches!(path.segments.as_slice(), [s] if s.text == "self" || s.text == "Self") =>
        {
            *inner = base.clone();
            false
        }
        _ => true,
    });
    walk_expr(&mut replacement, &mut |inner: &mut Expr| {
        expand_read(inner, reads, depth + 1)
    });
    *e = replacement;
    false
}

/// `for i in R` where `R` is a constant range: the range itself. A generate
/// loop unrolled only a written `lo..hi`, so a named range dropped the body's
/// drivers and instances, and a testbench loop over it did not lower (#207).
/// Runs after resolution, so the inlined bounds keep their resolved spans.
pub fn inline_loop_ranges(modules: &mut [Module], resolved: &Resolved) {
    let mut ranges: HashMap<DefId, Expr> = HashMap::new();
    for module in modules.iter() {
        for item in &module.items {
            let constants: Vec<&ConstDecl> = match item {
                Item::Const(constant) => vec![constant],
                Item::Impl(implementation) => implementation
                    .items
                    .iter()
                    .filter_map(|member| match member {
                        ImplItem::Const(constant) => Some(constant),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            for constant in constants {
                if let (Expr::Range { .. }, Some(id)) =
                    (&constant.value, resolved.declared(constant.name.span))
                {
                    ranges.insert(id, constant.value.clone());
                }
            }
        }
    }
    if ranges.is_empty() {
        return;
    }
    fn block(block: &mut Block, ranges: &HashMap<DefId, Expr>, resolved: &Resolved) {
        for statement in &mut block.stmts {
            stmt(statement, ranges, resolved);
        }
    }
    fn stmt(statement: &mut Stmt, ranges: &HashMap<DefId, Expr>, resolved: &Resolved) {
        match statement {
            Stmt::For {
                range, body: inner, ..
            } => {
                if let Expr::Path(path) = range {
                    if let Some(value) = resolved.resolved(path.span).and_then(|id| ranges.get(&id))
                    {
                        *range = value.clone();
                    }
                }
                block(inner, ranges, resolved);
            }
            Stmt::While { body: inner, .. } => block(inner, ranges, resolved),
            Stmt::Process(process) => block(&mut process.body, ranges, resolved),
            Stmt::If(nested) => if_stmt(nested, ranges, resolved),
            Stmt::Match(nested) => {
                for arm in &mut nested.arms {
                    block(&mut arm.body, ranges, resolved);
                }
            }
            _ => {}
        }
    }
    fn if_stmt(statement: &mut IfStmt, ranges: &HashMap<DefId, Expr>, resolved: &Resolved) {
        block(&mut statement.then, ranges, resolved);
        match statement.else_.as_deref_mut() {
            Some(ElseBranch::Block(inner)) => block(inner, ranges, resolved),
            Some(ElseBranch::If(nested)) => if_stmt(nested, ranges, resolved),
            None => {}
        }
    }
    for module in modules.iter_mut() {
        for item in &mut module.items {
            match item {
                Item::Fn(function) => {
                    if let Some(body) = &mut function.body {
                        block(body, &ranges, resolved);
                    }
                }
                Item::Impl(implementation) => {
                    for member in &mut implementation.items {
                        match member {
                            ImplItem::Fn(function) => {
                                if let Some(body) = &mut function.body {
                                    block(body, &ranges, resolved);
                                }
                            }
                            ImplItem::Process(process) => {
                                block(&mut process.body, &ranges, resolved)
                            }
                            ImplItem::Stmt(statement) => stmt(statement, &ranges, resolved),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // `v[R]`: a slice by the named range is the written one (#280). The
    // checker and lowering read a slice from its `lo..hi`, so `v[R]` typed
    // as one element.
    let mut slice = |e: &mut Expr| {
        if let Expr::Index { index, .. } = e {
            if let Expr::Path(path) = index.as_ref() {
                if let Some(value) = resolved.resolved(path.span).and_then(|id| ranges.get(&id)) {
                    **index = value.clone();
                }
            }
        }
        true
    };
    for module in modules {
        for item in &mut module.items {
            walk_item(item, &mut slice);
        }
    }
}

/// `stage[i] = { .din = x }` (or `= {}`) on an instance array: the element's
/// entity, `stage[i] = Cell { .din = x }`, as the declaration names it. A
/// slot already exists from its declaration; this only rebuilds it with the
/// connections written (#290).
pub fn type_instance_slots(modules: &mut [Module], resolved: &Resolved) {
    fn stmt(statement: &mut Stmt, arrays: &HashMap<String, (Type, usize)>) {
        match statement {
            Stmt::Assign { target, value, .. } => {
                // A whole slot: as many indices as the array has levels.
                let mut root = &*target;
                let mut depth = 0;
                while let Expr::Index { base, .. } = root {
                    root = base;
                    depth += 1;
                }
                let Expr::Path(path) = root else { return };
                let [name] = path.segments.as_slice() else {
                    return;
                };
                let Some((entity, levels)) = arrays.get(&name.text) else {
                    return;
                };
                if depth != *levels {
                    return;
                }
                match value {
                    Expr::Construct { ty: ty @ None, .. } => *ty = Some(entity.clone()),
                    Expr::Concat { parts, span } if parts.is_empty() => {
                        *value = Expr::Construct {
                            ty: Some(entity.clone()),
                            args: Vec::new(),
                            spread: None,
                            span: *span,
                        };
                    }
                    _ => {}
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => {
                for inner in &mut body.stmts {
                    stmt(inner, arrays);
                }
            }
            Stmt::If(nested) => if_stmt(nested, arrays),
            _ => {}
        }
    }
    fn if_stmt(statement: &mut IfStmt, arrays: &HashMap<String, (Type, usize)>) {
        for inner in &mut statement.then.stmts {
            stmt(inner, arrays);
        }
        match statement.else_.as_deref_mut() {
            Some(ElseBranch::Block(block)) => {
                for inner in &mut block.stmts {
                    stmt(inner, arrays);
                }
            }
            Some(ElseBranch::If(nested)) => if_stmt(nested, arrays),
            None => {}
        }
    }
    for module in modules {
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let arrays: HashMap<String, (Type, usize)> = implementation
                .items
                .iter()
                .filter_map(|member| match member {
                    ImplItem::Let(LetDecl {
                        name,
                        ty: Some(ty @ Type::Indexed { .. }),
                        value: None,
                        ..
                    }) => {
                        // `[[Cell; R]; C]`: the element under every level (#300).
                        let mut base = ty;
                        let mut levels = 0;
                        while let Type::Indexed { base: inner, .. } = base {
                            base = inner;
                            levels += 1;
                        }
                        let head = match base {
                            Type::Generic { base, .. } => base.as_ref(),
                            head => head,
                        };
                        let Type::Path(path) = head else {
                            return None;
                        };
                        let id = resolved.resolved(path.span)?;
                        (resolved.kind_of(id) == Some(DefKind::Entity))
                            .then(|| (name.text.clone(), (base.clone(), levels)))
                    }
                    _ => None,
                })
                .collect();
            if arrays.is_empty() {
                continue;
            }
            for member in &mut implementation.items {
                if let ImplItem::Stmt(statement) = member {
                    stmt(statement, &arrays);
                }
            }
        }
    }
}

/// `y: unsigned<x::length> out`: an attribute of a port or signal in a
/// declared type is read from that declaration's own type, so `x:
/// unsigned<W>` gives `W` per instance. Widths are evaluated before any
/// signal exists, and the name was read as a value there, which had none
/// (#295). `'length`, `'low` and `'high` of a width (`[8]` is `0..7` by
/// position) or of a literal range.
pub fn fold_type_attributes(
    modules: &mut [Module],
    resolved: &Resolved,
    sink: &mut DiagnosticSink,
) {
    let mut unknown = Vec::new();
    let replacements = {
        let declarations =
            crate::resolve::declarations::DeclarationIndex::collect(resolved, modules);
        let enums = enum_values::EnumValues::collect(&declarations);
        let source = consteval::Source::new(&declarations).with_enums(&enums);
        let mut replacements = HashMap::new();
        for item in modules.iter().flat_map(|module| &module.items) {
            let owner = match item {
                Item::Entity(entity) => resolved.declared(entity.name.span),
                Item::Impl(implementation) => declarations.entity_type_id(&implementation.target),
                _ => None,
            };
            let Some(owner) = owner else { continue };
            let mut read = |expression: &Expr| {
                let Expr::SysAttr { base, attr, span } = expression else {
                    return;
                };
                let Expr::Path(path) = base.as_ref() else {
                    return;
                };
                let [name] = path.segments.as_slice() else {
                    return;
                };
                // Names in width expressions may be unresolved. Limit this
                // lexical lookup to the selected declaration's own interface.
                let declared = resolved
                    .resolved(path.span)
                    .and_then(|id| declarations.value_type(id))
                    .or_else(|| {
                        declarations
                            .entity(owner)
                            .and_then(|entity| {
                                entity.ports.iter().find(|port| port.name.text == name.text)
                            })
                            .map(|port| &port.ty)
                    })
                    .or_else(|| {
                        declarations
                            .implementations_for(owner)
                            .find_map(|implementation| {
                                implementation.items.iter().find_map(|member| match member {
                                    ImplItem::Let(declaration)
                                        if declaration.name.text == name.text =>
                                    {
                                        declaration.ty.as_ref()
                                    }
                                    _ => None,
                                })
                            })
                    });
                if declared.is_none() && resolved.resolved(path.span).is_none() {
                    unknown.push((path.span, name.text.clone()));
                    return;
                }
                let Some(ty) = declared.and_then(|ty| declarations.normalize_type(ty)) else {
                    return;
                };
                let literal = |value| integer_literal(value, *span);
                // An enum scalar is one element regardless of its name or encoding.
                if declarations
                    .scalar_type_id(&ty)
                    .is_some_and(|id| declarations.enumeration(id).is_some())
                {
                    let value = match attr.text.as_str() {
                        "length" => 1,
                        "low" | "high" | "left" | "right" => 0,
                        _ => return,
                    };
                    replacements.insert(*span, literal(value));
                    return;
                }
                let Type::Indexed {
                    index: Some(index), ..
                } = ty.as_ref()
                else {
                    return;
                };
                let replacement = match (index.as_ref(), attr.text.as_str()) {
                    (Expr::Range { lo, hi, .. }, attribute) => {
                        let (Ok(left), Ok(right)) = (
                            consteval::evaluate(lo, &source, 0),
                            consteval::evaluate(hi, &source, 0),
                        ) else {
                            return;
                        };
                        let value = match attribute {
                            "length" => left
                                .abs_diff(right)
                                .checked_add(1)
                                .and_then(|length| i128::try_from(length).ok()),
                            "low" => Some(left.min(right)),
                            "high" => Some(left.max(right)),
                            "left" => Some(left),
                            "right" => Some(right),
                            _ => None,
                        };
                        let Some(value) = value else { return };
                        literal(value)
                    }
                    (Expr::PartialRange { .. }, _) => return,
                    (width, "length") => width.clone(),
                    (_, "low" | "left") => literal(0),
                    (width, "high" | "right") => Expr::Binary {
                        op: BinOp::Sub,
                        lhs: Box::new(width.clone()),
                        rhs: Box::new(literal(1)),
                        span: *span,
                    },
                    _ => return,
                };
                replacements.insert(*span, replacement);
            };
            match item {
                Item::Entity(entity) => {
                    for port in &entity.ports {
                        crate::syntax::visit::read_roots::ty(&port.ty, &mut |_| {}, &mut read);
                    }
                }
                Item::Impl(implementation) => {
                    for member in &implementation.items {
                        if let ImplItem::Let(LetDecl { ty: Some(ty), .. }) = member {
                            crate::syntax::visit::read_roots::ty(ty, &mut |_| {}, &mut read);
                        }
                    }
                }
                _ => {}
            }
        }
        replacements
    };
    crate::syntax::visit::write::modules(modules, &mut |_| {}, &mut |expression| {
        if let Some(replacement) = replacements.get(&expr_span(expression)) {
            *expression = replacement.clone();
        }
    });
    for (span, name) in unknown {
        sink.emit(
            Diagnostic::error(format!("cannot find value `{name}` in this scope"))
                .with_code(codes::UNKNOWN_NAME)
                .at(span),
        );
    }
}

/// A specialized impl's methods under names of their own (`cross` of `impl<T>
/// Vector<T, 3>` is `cross$_3`), and each call on a receiver or qualifier
/// whose arguments select that impl renamed to match.
// stage-2 seam: removed by the lowering slice. Main's lowering finds a
// specialized impl's method by its own name; the checker records the exact
// method per call (`Typed::specialized_calls`), which lowering reads next.
pub fn rename_specialized_methods(modules: &mut [Module], resolved: &Resolved, typed: &Typed) {
    /// (head, constant arguments by position, methods, suffix)
    type Specialized = (DefId, Vec<Option<u64>>, Vec<String>, String);
    let mut impls: Vec<Specialized> = Vec::new();
    for item in modules.iter_mut().flat_map(|module| &mut module.items) {
        let Item::Impl(implementation) = item else {
            continue;
        };
        if implementation.trait_.is_some() {
            continue;
        }
        let Type::Generic { base, args, .. } = &implementation.target else {
            continue;
        };
        let Type::Path(path) = base.as_ref() else {
            continue;
        };
        let Some(head) = resolved.resolved(path.span) else {
            continue;
        };
        let pattern: Vec<Option<u64>> = args
            .iter()
            .map(|argument| match argument {
                GenericArg::Positional(Expr::Int { text, .. }) => unsigned_lit_text(text),
                _ => None,
            })
            .collect();
        if pattern.iter().all(Option::is_none) {
            continue;
        }
        let suffix = pattern
            .iter()
            .map(|value| value.map_or_else(|| "_".to_string(), |value| value.to_string()))
            .collect::<Vec<_>>()
            .join("_");
        let mut methods = Vec::new();
        for member in &mut implementation.items {
            if let ImplItem::Fn(function) = member {
                methods.push(function.name.text.clone());
                function.name.text = format!("{}${suffix}", function.name.text);
            }
        }
        impls.push((head, pattern, methods, suffix));
    }
    if impls.is_empty() {
        return;
    }
    let renamed = |head: DefId, values: &[Option<u64>], name: &str| {
        let mut matches = impls.iter().filter(|(own, pattern, methods, _)| {
            *own == head
                && pattern.len() == values.len()
                && pattern
                    .iter()
                    .zip(values)
                    .all(|(want, have)| want.is_none() || want == have)
                && methods.iter().any(|method| method == name)
        });
        let (.., suffix) = matches.next()?;
        matches.next().is_none().then(|| format!("{name}${suffix}"))
    };
    let mut rename = |e: &mut Expr| {
        match e {
            // `a.cross(b)`: the receiver's checked arguments select the impl.
            Expr::Field { base, field, .. } => {
                if let Some(Ty::Named(head, Some(arguments))) = typed.expr_type(expr_span(base)) {
                    let values: Vec<Option<u64>> = arguments
                        .iter()
                        .map(|(_, argument)| match argument {
                            TypeArgument::Value(Some(value)) => match value.value() {
                                consteval::Value::Integer(value) => u64::try_from(*value).ok(),
                                consteval::Value::Natural(value) => Some(*value),
                                _ => None,
                            },
                            _ => None,
                        })
                        .collect();
                    if let Some(name) = renamed(*head, &values, &field.text) {
                        field.text = name;
                    }
                }
            }
            // `Tag<integer, 3>::make(7)`: the qualifier's written arguments.
            Expr::Call {
                callee,
                qualifier: Some(qualifier),
                ..
            } => {
                if let (Type::Generic { base, args, .. }, Expr::Path(path)) =
                    (qualifier.as_ref(), callee.as_mut())
                {
                    let head = match base.as_ref() {
                        Type::Path(head) => resolved.resolved(head.span),
                        _ => None,
                    };
                    let values: Vec<Option<u64>> = args
                        .iter()
                        .map(|argument| match argument {
                            GenericArg::Positional(Expr::Int { text, .. }) => {
                                unsigned_lit_text(text)
                            }
                            _ => None,
                        })
                        .collect();
                    if let (Some(head), Some(last)) = (head, path.segments.last_mut()) {
                        if let Some(name) = renamed(head, &values, &last.text) {
                            last.text = name;
                        }
                    }
                }
            }
            _ => {}
        }
        true
    };
    for item in modules.iter_mut().flat_map(|module| &mut module.items) {
        walk_item(item, &mut rename);
    }
}
