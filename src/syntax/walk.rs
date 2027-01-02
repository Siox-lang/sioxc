//! Mutable traversal of the syntax tree: visit every expression of an item,
//! block or statement, width expressions in types included. A pass that
//! rewrites expressions in place (attribute folding, read expansion, implicit
//! field names) walks with these rather than re-listing every node kind.

use crate::syntax::ast::*;

/// Mutable callbacks for expression and type nodes.
pub trait Visit {
    /// Return false to skip an expression's children.
    fn expr(&mut self, e: &mut Expr) -> bool;
    /// Observe or rewrite a type before visiting its contents.
    fn ty(&mut self, _ty: &mut Type) {}
    /// Observe a pattern before its parts.
    fn pattern(&mut self, _pattern: &mut Pattern) {}
    /// Observe a `use` that opens a block, before the block's statements.
    fn block_use(&mut self, _using: &Using) {}
}

impl<F: FnMut(&mut Expr) -> bool> Visit for F {
    fn expr(&mut self, e: &mut Expr) -> bool {
        self(e)
    }
}

/// Visit every expression of an item, types' width expressions included.
pub fn visit_item(item: &mut Item, f: &mut impl Visit) {
    match item {
        Item::Using(using) => {
            if let UsingKind::Alias { params, ty, .. } = &mut using.kind {
                visit_params(params, f);
                visit_type(ty, f);
            }
        }
        Item::Const(constant) => {
            visit_type(&mut constant.ty, f);
            visit_expr(&mut constant.value, f);
        }
        Item::Fn(function) => visit_fn(function, f),
        Item::ExternBlock { fns, .. } => {
            for function in fns {
                visit_fn(function, f);
            }
        }
        Item::Struct(structure) => {
            visit_params(&mut structure.params, f);
            if let Some(base) = &mut structure.base {
                visit_type(base, f);
            }
            for field in &mut structure.fields {
                visit_type(&mut field.ty, f);
            }
        }
        Item::Enum(enumeration) => {
            visit_params(&mut enumeration.params, f);
            if let Some(repr) = &mut enumeration.repr {
                visit_type(repr, f);
            }
            for variant in &mut enumeration.variants {
                if let Some(value) = &mut variant.value {
                    visit_expr(value, f);
                }
                match &mut variant.payload {
                    Some(VariantPayload::Tuple(types)) => {
                        for ty in types {
                            visit_type(ty, f);
                        }
                    }
                    Some(VariantPayload::Struct(fields)) => {
                        for (_, ty) in fields {
                            visit_type(ty, f);
                        }
                    }
                    None => {}
                }
            }
        }
        Item::View(view) => {
            visit_params(&mut view.params, f);
            visit_type(&mut view.target, f);
        }
        Item::Entity(entity) => {
            visit_params(&mut entity.params, f);
            visit_attrs(&mut entity.attrs, f);
            for port in &mut entity.ports {
                visit_attrs(&mut port.attrs, f);
                visit_type(&mut port.ty, f);
            }
        }
        Item::Impl(implementation) => {
            visit_params(&mut implementation.params, f);
            visit_type(&mut implementation.target, f);
            for argument in &mut implementation.trait_args {
                visit_generic_arg(argument, f);
            }
            visit_attrs(&mut implementation.attrs, f);
            for member in &mut implementation.items {
                visit_impl_item(member, f);
            }
        }
        Item::Trait(declaration) => {
            visit_params(&mut declaration.params, f);
            for function in &mut declaration.items {
                visit_fn(function, f);
            }
        }
        Item::AttrDecl(declaration) => visit_attribute(declaration, f),
        Item::AttrBinding(binding) => visit_expr(&mut binding.value, f),
        Item::Macro(_) | Item::MacroCall { .. } => {}
    }
}

/// Visit an implementation member's expressions, a scoped block's members
/// included.
pub fn visit_impl_item(member: &mut ImplItem, f: &mut impl Visit) {
    match member {
        ImplItem::Type { ty, .. } => visit_type(ty, f),
        ImplItem::Const(constant) => {
            visit_type(&mut constant.ty, f);
            visit_expr(&mut constant.value, f);
        }
        ImplItem::Let(declaration) => visit_let(declaration, f),
        ImplItem::Fn(function) => visit_fn(function, f),
        ImplItem::Process(process) => visit_block(&mut process.body, f),
        ImplItem::Stmt(statement) => visit_stmt(statement, f),
        ImplItem::AttrBinding(binding) => visit_expr(&mut binding.value, f),
        ImplItem::Block(block) => {
            for item in &mut block.items {
                visit_impl_item(item, f);
            }
        }
        ImplItem::Attr(declaration) => visit_attribute(declaration, f),
        ImplItem::ModeField { .. } => {}
    }
}

/// Visit a function's parameter and return types and its body.
pub fn visit_fn(function: &mut FnDecl, f: &mut impl Visit) {
    visit_params(&mut function.generics, f);
    for parameter in &mut function.params {
        if let Some(ty) = &mut parameter.ty {
            visit_type(ty, f);
        }
    }
    if let Some(ty) = &mut function.ret {
        visit_type(ty, f);
    }
    if let Some(body) = &mut function.body {
        visit_block(body, f);
    }
}

/// Visit a `let`'s type and initializer.
pub fn visit_let(declaration: &mut LetDecl, f: &mut impl Visit) {
    visit_attrs(&mut declaration.attrs, f);
    if let Some(ty) = &mut declaration.ty {
        visit_type(ty, f);
    }
    if let Some(value) = &mut declaration.value {
        visit_expr(value, f);
    }
}

pub(crate) fn visit_params(params: &mut Params, f: &mut impl Visit) {
    for parameter in &mut params.params {
        if let Some(bound) = &mut parameter.bound {
            visit_type(bound, f);
        }
    }
}

fn visit_attrs(attrs: &mut [Attr], f: &mut impl Visit) {
    for attr in attrs {
        if let Some(value) = &mut attr.value {
            visit_expr(value, f);
        }
    }
}

fn visit_attribute(attr: &mut AttrDecl, f: &mut impl Visit) {
    visit_type(&mut attr.ty, f);
    if let Some(value) = &mut attr.default {
        visit_expr(value, f);
    }
}

/// Visit every statement of a block.
pub fn visit_block(block: &mut Block, f: &mut impl Visit) {
    for statement in &mut block.stmts {
        visit_stmt(statement, f);
    }
}

/// Visit an `if` chain's conditions and branches.
pub fn visit_if(statement: &mut IfStmt, f: &mut impl Visit) {
    visit_expr(&mut statement.cond, f);
    visit_block(&mut statement.then, f);
    match statement.else_.as_deref_mut() {
        Some(ElseBranch::Block(block)) => visit_block(block, f),
        Some(ElseBranch::If(nested)) => visit_if(nested, f),
        None => {}
    }
}

/// Visit a statement's expressions, nested blocks included.
pub fn visit_stmt(statement: &mut Stmt, f: &mut impl Visit) {
    match statement {
        Stmt::Let(declaration) => visit_let(declaration, f),
        Stmt::Use(using) => f.block_use(using),
        Stmt::Process(process) => visit_block(&mut process.body, f),
        Stmt::Assign {
            target,
            value,
            after,
            ..
        } => {
            visit_expr(target, f);
            visit_expr(value, f);
            if let Some(after) = after {
                visit_expr(after, f);
            }
        }
        Stmt::If(nested) => visit_if(nested, f),
        Stmt::Match(nested) => {
            visit_expr(&mut nested.scrutinee, f);
            for arm in &mut nested.arms {
                visit_pattern(&mut arm.pattern, f);
                visit_block(&mut arm.body, f);
            }
        }
        Stmt::For {
            range: cond, body, ..
        }
        | Stmt::While { cond, body, .. } => {
            visit_expr(cond, f);
            visit_block(body, f);
        }
        Stmt::Expr(e) => visit_expr(e, f),
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                visit_expr(value, f);
            }
        }
    }
}

fn visit_pattern(pattern: &mut Pattern, f: &mut impl Visit) {
    f.pattern(pattern);
    match pattern {
        Pattern::Variant { fields, .. } => match fields {
            VariantPatterns::Tuple(elems) => {
                for elem in elems {
                    visit_pattern(elem, f);
                }
            }
            VariantPatterns::Struct { fields, .. } => {
                for (_, field) in fields {
                    visit_pattern(field, f);
                }
            }
        },
        Pattern::Bounds { lo, hi, .. } => {
            for bound in [lo, hi].into_iter().flatten() {
                visit_expr(bound, f);
            }
        }
        Pattern::Or { alts, .. } | Pattern::Tuple { elems: alts, .. } => {
            for alternative in alts {
                visit_pattern(alternative, f);
            }
        }
        _ => {}
    }
}

/// Visit the expressions inside a type (widths, generic values).
pub fn visit_type(ty: &mut Type, f: &mut impl Visit) {
    f.ty(ty);
    match ty {
        Type::Path(_) => {}
        Type::Indexed { base, index, .. } => {
            visit_type(base, f);
            if let Some(index) = index {
                visit_expr(index, f);
            }
        }
        Type::Generic { base, args, .. } => {
            visit_type(base, f);
            for argument in args {
                visit_generic_arg(argument, f);
            }
        }
        Type::View { target, .. } => visit_type(target, f),
        Type::Tuple { elems, .. } => {
            for elem in elems {
                visit_type(elem, f);
            }
        }
    }
}

/// Visit a generic argument's expression or type.
pub fn visit_generic_arg(argument: &mut GenericArg, f: &mut impl Visit) {
    match argument {
        GenericArg::Positional(e) | GenericArg::Named { value: e, .. } => visit_expr(e, f),
        GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => visit_type(ty, f),
    }
}

/// Visit `e` and, while `f` says so, its subexpressions, before-order.
pub fn visit_expr(e: &mut Expr, f: &mut impl Visit) {
    if !f.expr(e) {
        return;
    }
    match e {
        Expr::Int { .. }
        | Expr::SuffixLit { .. }
        | Expr::BitStrLit { .. }
        | Expr::CharLit { .. }
        | Expr::StrLit { .. }
        | Expr::Path(_) => {}
        Expr::Field { base, .. } | Expr::SysAttr { base, .. } => visit_expr(base, f),
        Expr::Index { base, index, .. } => {
            visit_expr(base, f);
            visit_expr(index, f);
        }
        Expr::Range { lo, hi, .. } => {
            visit_expr(lo, f);
            visit_expr(hi, f);
        }
        Expr::PartialRange { lo, hi, .. } => {
            for bound in [lo, hi].into_iter().flatten() {
                visit_expr(bound, f);
            }
        }
        Expr::Unary { rhs, .. } => visit_expr(rhs, f),
        Expr::Binary { lhs, rhs, .. } => {
            visit_expr(lhs, f);
            visit_expr(rhs, f);
        }
        Expr::IfExpr {
            cond, then, els, ..
        } => {
            visit_expr(cond, f);
            visit_expr(then, f);
            visit_expr(els, f);
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            visit_expr(scrutinee, f);
            for arm in arms {
                visit_pattern(&mut arm.pattern, f);
                visit_block(&mut arm.body, f);
            }
        }
        Expr::Call {
            callee,
            type_args,
            qualifier,
            args,
            ..
        } => {
            visit_expr(callee, f);
            for argument in type_args {
                visit_generic_arg(argument, f);
            }
            if let Some(qualifier) = qualifier {
                visit_type(qualifier, f);
            }
            for argument in args {
                visit_expr(argument, f);
            }
        }
        Expr::Construct {
            ty, args, spread, ..
        } => {
            if let Some(ty) = ty {
                visit_type(ty, f);
            }
            for argument in args {
                if let Some(value) = &mut argument.value {
                    visit_expr(value, f);
                }
            }
            if let Some(spread) = spread {
                visit_expr(spread, f);
            }
        }
        Expr::Repeat { value, count, .. } => {
            visit_expr(value, f);
            visit_expr(count, f);
        }
        Expr::Concat { parts: items, .. }
        | Expr::Array { elems: items, .. }
        | Expr::Tuple { elems: items, .. } => {
            for item in items {
                visit_expr(item, f);
            }
        }
    }
}

/// [`visit_item`] with a closure over expressions.
pub fn walk_item(item: &mut Item, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_item(item, f);
}

/// [`visit_impl_item`] with a closure over expressions.
pub fn walk_impl_item(member: &mut ImplItem, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_impl_item(member, f);
}

/// [`visit_fn`] with a closure over expressions.
pub fn walk_fn(function: &mut FnDecl, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_fn(function, f);
}

/// [`visit_let`] with a closure over expressions.
pub fn walk_let(declaration: &mut LetDecl, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_let(declaration, f);
}

/// [`visit_block`] with a closure over expressions.
pub fn walk_block(block: &mut Block, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_block(block, f);
}

/// [`visit_if`] with a closure over expressions.
pub fn walk_if(statement: &mut IfStmt, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_if(statement, f);
}

/// [`visit_stmt`] with a closure over expressions.
pub fn walk_stmt(statement: &mut Stmt, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_stmt(statement, f);
}

/// [`visit_type`] with a closure over expressions.
pub fn walk_type(ty: &mut Type, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_type(ty, f);
}

/// [`visit_generic_arg`] with a closure over expressions.
pub fn walk_generic_arg(argument: &mut GenericArg, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_generic_arg(argument, f);
}

/// [`visit_expr`] with a closure over expressions.
pub fn walk_expr(e: &mut Expr, f: &mut impl FnMut(&mut Expr) -> bool) {
    visit_expr(e, f);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutable_walk_covers_the_same_expression_sites_as_the_read_visitor() {
        let mut sink = crate::diag::DiagnosticSink::new();
        let mut module = crate::syntax::parse_module(
            crate::diag::FileId(0),
            r#"module walk_test;
             type Alias = [integer; 2];
             struct Data { value: [integer; 3] }
             enum Code { One = 4 }
             enum Packet<T: Shape<[integer; 28]>> { Plain(T), Words([integer; 29]), Named { count: [integer; 30] } }
             attr size: integer for entity, let, port = 5;
             extern "C" { fn external(x: [integer; 6]) -> [integer; 7]; }
             attr size for Device = 8;
             entity Device { value: [integer; 9] out }
             impl Device {
                 attr size = 10;
                 attr local_size: integer = 11;
                 let stored: [integer; 13] = 14;
                 attr size for stored = 12;
                 type Element = [integer; 23];
                 nested: {
                     let item: [integer; 24] = 25;
                     deeper: { let value: [integer; 26] = 27; }
                 }
                 for i in 15..16 {
                     process {
                         while i < 17 {
                             let temp: [integer; 18] = 19;
                             match temp { 20..21 => { value = 22; }, _ => {} }
                         }
                     }
                 }
             }"#,
            &mut sink,
        );
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut read = Vec::new();
        let mut integers = Vec::new();
        crate::syntax::visit::read::modules(
            std::slice::from_ref(&module),
            &mut |_| {},
            &mut |expression| {
                read.push(expr_span(expression));
                if let Expr::Int { text, .. } = expression {
                    integers.push(text.clone());
                }
            },
        );
        let mut written = Vec::new();
        for item in &mut module.items {
            walk_item(item, &mut |expression| {
                written.push(expr_span(expression));
                true
            });
        }
        read.sort_by_key(|span| (span.start, span.end));
        written.sort_by_key(|span| (span.start, span.end));
        assert!(!read.is_empty());
        assert_eq!(read, written);
        for value in ["23", "24", "25", "26", "27", "28", "29", "30"] {
            assert!(
                integers.iter().any(|integer| integer == value),
                "{integers:?}"
            );
        }
    }
}
