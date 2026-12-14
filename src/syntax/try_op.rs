//! `e?`: pass a `None` or an `Err` up to the caller (owner, 2026-12-02:
//! siox has no try/catch; errors are values).
//!
//! The parser marks `e?` as a call of the callee `?`, a name no source can
//! write; this pass replaces every one before resolution. In a function
//! written to return an `Option` or a `Result`, each `e?` is read once into
//! a hidden local ahead of its statement, an early return follows, and the
//! expression becomes the value inside:
//!
//! ```text
//! let x: integer = m.get(k)?;      // in `fn f(..) -> Option<integer>`
//! // becomes
//! let try__value_1 = m.get(k);
//! if try__value_1.is_none() { return None; }
//! let x: integer = try__value_1.Some.v0;
//! ```
//!
//! The payload is read as `syntax::sum` lays it out, not through `unwrap`,
//! whose `error!` would keep the function out of hardware. A `Result`
//! returns `Err(local.Err.v0)`; its error converts to the
//! function's through an `Into` implicitly, as any value stored as a call
//! argument does. A `?` that would run only sometimes (an `else if`
//! condition, a `while` condition, an `if`/`match` expression's branch, the
//! right of `and`/`or`) is an error: lifting it ahead would run it always.

use std::collections::HashMap;

use crate::diag::{codes, Diagnostic, DiagnosticSink, Span};
use crate::syntax::ast::*;
use crate::syntax::walk;

/// Which family a function returns, and so which early return a `?` makes.
#[derive(Clone, Copy)]
enum Family {
    Option,
    Result,
}

/// Resolve a function return type through `type` aliases to `Option` or `Result` (#841).
fn resolve_family(ty: &Type, aliases: &HashMap<String, Type>, depth: usize) -> Option<Family> {
    if depth > 16 {
        return None;
    }
    match ty {
        Type::Generic { base, .. } => match base.as_ref() {
            Type::Path(path) => match path.segments.last().map(|s| s.text.as_str()) {
                Some("Option") => Some(Family::Option),
                Some("Result") => Some(Family::Result),
                Some(name) => aliases
                    .get(name)
                    .and_then(|target| resolve_family(target, aliases, depth + 1)),
                None => None,
            },
            _ => None,
        },
        Type::Path(path) => path
            .segments
            .last()
            .and_then(|s| aliases.get(s.text.as_str()))
            .and_then(|target| resolve_family(target, aliases, depth + 1)),
        _ => None,
    }
}

/// Lower every `e?` in `modules`.
pub fn lower(modules: &mut [Module], sink: &mut DiagnosticSink) {
    // Each module's own aliases, and another module's where its name is
    // unique: a dependency's `type Out = integer;` overrode the module's own
    // `type Out = Option<integer>;` in one flat table (#913).
    let own: Vec<HashMap<String, Type>> = modules
        .iter()
        .map(|module| {
            module
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Using(Using {
                        kind: UsingKind::Alias { name, ty, .. },
                        ..
                    }) => Some((name.text.clone(), ty.clone())),
                    _ => None,
                })
                .collect()
        })
        .collect();
    let mut shared: HashMap<String, Option<Type>> = HashMap::new();
    for (name, ty) in own.iter().flatten() {
        shared
            .entry(name.clone())
            .and_modify(|seen| *seen = None)
            .or_insert_with(|| Some(ty.clone()));
    }
    let mut lowering = Lowering {
        sink,
        aliases: HashMap::new(),
        next: 0,
    };
    for (module, own) in modules.iter_mut().zip(own) {
        lowering.aliases = shared
            .iter()
            .filter_map(|(name, ty)| Some((name.clone(), ty.clone()?)))
            .chain(own)
            .collect();
        for item in &mut module.items {
            match item {
                Item::Fn(function) => lowering.function(function),
                Item::Impl(implementation) => {
                    for member in &mut implementation.items {
                        if let ImplItem::Fn(function) = member {
                            lowering.function(function);
                        }
                    }
                }
                Item::Trait(declaration) => {
                    for function in &mut declaration.items {
                        lowering.function(function);
                    }
                }
                _ => {}
            }
        }
        // Whatever is left was outside such a function.
        for item in &mut module.items {
            walk::walk_item(item, &mut |e| {
                if let Some((at, operand)) = take_marker(e) {
                    lowering.sink.emit(
                        Diagnostic::error(
                            "`?` returns early, so it needs a function that returns an `Option` or a `Result`",
                        )
                        .with_code(codes::TYPE_MISMATCH)
                        .at(at)
                        .help("handle the value here with `match`, `unwrap_or` or `unwrap`"),
                    );
                    *e = unwrapped(operand, at);
                }
                // Into the operand too: it may hold more.
                true
            });
        }
    }
}

/// `e?` as the parser marks it: the `?` and the operand.
fn is_marker(e: &Expr) -> bool {
    matches!(e, Expr::Call { callee, args, .. }
        if args.len() == 1
            && matches!(callee.as_ref(), Expr::Path(path)
                if path.segments.len() == 1 && path.segments[0].text == "?"))
}

/// Take a marker apart: the `?`'s span and the operand.
fn take_marker(e: &mut Expr) -> Option<(Span, Expr)> {
    if !is_marker(e) {
        return None;
    }
    let Expr::Call { callee, args, .. } = e else {
        return None;
    };
    Some((
        crate::syntax::ast::expr_span(callee),
        args.pop().expect("a marker has its operand"),
    ))
}

struct Lowering<'a> {
    sink: &'a mut DiagnosticSink,
    aliases: HashMap<String, Type>,
    next: usize,
}

/// A span of its own for the `k`th node synthesized at a `?`: starting at
/// the `?`, where no other expression starts. Later stages key types by
/// span, so each read needs a distinct one.
fn at(question: Span, k: u32) -> Span {
    Span {
        start: question.start,
        end: question.start + k,
        ..question
    }
}

fn name(text: &str, span: Span) -> Expr {
    Expr::Path(Path {
        segments: vec![Ident {
            text: text.to_string(),
            span,
        }],
        span,
    })
}

/// `base.Variant.member`: a payload field `syntax::sum` generates, read
/// directly. `unwrap` would do, but its `error!` keeps a function out of
/// hardware, and the variant was just tested.
fn payload(base: Expr, variant: &str, member: &str, inner: Span, span: Span) -> Expr {
    Expr::Field {
        base: Box::new(Expr::Field {
            base: Box::new(base),
            field: Ident {
                text: variant.to_string(),
                span: inner,
            },
            span: inner,
        }),
        field: Ident {
            text: member.to_string(),
            span,
        },
        span,
    }
}

/// `operand.unwrap()` in place of a `?` that was reported, so the types
/// around it still line up and report nothing more.
fn unwrapped(operand: Expr, question: Span) -> Expr {
    method(operand, "unwrap", question, at(question, 2))
}

fn method(base: Expr, method: &str, field: Span, span: Span) -> Expr {
    Expr::Call {
        callee: Box::new(Expr::Field {
            base: Box::new(base),
            field: Ident {
                text: method.to_string(),
                span: field,
            },
            span: field,
        }),
        type_args: Vec::new(),
        qualifier: None,
        args: Vec::new(),
        bang: false,
        span,
    }
}

impl Lowering<'_> {
    fn function(&mut self, function: &mut FnDecl) {
        let family = function
            .ret
            .as_ref()
            .and_then(|ret| resolve_family(ret, &self.aliases, 0));
        let (Some(family), Some(body)) = (family, &mut function.body) else {
            return;
        };
        self.block(body, family);
    }

    fn block(&mut self, block: &mut Block, family: Family) {
        for mut statement in std::mem::take(&mut block.stmts) {
            let mut before = Vec::new();
            self.statement(&mut statement, family, &mut before);
            block.stmts.extend(before);
            block.stmts.push(statement);
        }
    }

    fn statement(&mut self, statement: &mut Stmt, family: Family, before: &mut Vec<Stmt>) {
        match statement {
            Stmt::Let(declaration) => {
                if let Some(value) = &mut declaration.value {
                    self.lift(value, family, before);
                }
            }
            Stmt::Assign {
                target,
                value,
                after,
                ..
            } => {
                self.lift(target, family, before);
                self.lift(value, family, before);
                if let Some(after) = after {
                    self.lift(after, family, before);
                }
            }
            Stmt::If(nested) => {
                self.lift(&mut nested.cond, family, before);
                self.branches(nested, family);
            }
            Stmt::Match(nested) => {
                self.lift(&mut nested.scrutinee, family, before);
                for arm in &mut nested.arms {
                    self.block(&mut arm.body, family);
                }
            }
            Stmt::For { range, body, .. } => {
                self.lift(range, family, before);
                self.block(body, family);
            }
            Stmt::While { cond, body, .. } => {
                self.forbid(cond, "a `while` condition, which runs before every pass");
                self.block(body, family);
            }
            Stmt::Expr(e) => self.lift(e, family, before),
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.lift(value, family, before);
                }
            }
            Stmt::Use(_) | Stmt::Process(_) => {}
        }
    }

    /// An `if`'s blocks; an `else if` condition runs only when the ones
    /// before it fail.
    fn branches(&mut self, statement: &mut IfStmt, family: Family) {
        self.block(&mut statement.then, family);
        match statement.else_.as_deref_mut() {
            Some(ElseBranch::Block(block)) => self.block(block, family),
            Some(ElseBranch::If(nested)) => {
                self.forbid(&mut nested.cond, "an `else if` condition");
                self.branches(nested, family);
            }
            None => {}
        }
    }

    /// Lift every `?` in `e`, in evaluation order, into `before`.
    fn lift(&mut self, e: &mut Expr, family: Family, before: &mut Vec<Stmt>) {
        walk::walk_expr(e, &mut |e| self.visit(e, family, before));
    }

    fn visit(&mut self, e: &mut Expr, family: Family, before: &mut Vec<Stmt>) -> bool {
        if is_marker(e) {
            if let Expr::Call { args, .. } = e {
                self.lift(&mut args[0], family, before);
            }
            let (question, operand) = take_marker(e).expect("checked");
            *e = self.check(question, operand, family, before);
            return false;
        }
        match e {
            Expr::IfExpr {
                cond, then, els, ..
            } => {
                self.lift(cond, family, before);
                self.forbid(then, "an `if` expression's branch");
                self.forbid(els, "an `if` expression's branch");
                false
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.lift(scrutinee, family, before);
                for arm in arms {
                    walk::walk_block(&mut arm.body, &mut |e| {
                        self.forbid_one(e, "a `match` expression's arm")
                    });
                }
                false
            }
            Expr::Binary {
                op: BinOp::And | BinOp::Or,
                lhs,
                rhs,
                ..
            } => {
                self.lift(lhs, family, before);
                self.forbid(rhs, "the right of `and`/`or`");
                false
            }
            // Descend: `walk_expr` visits the children on `true`.
            _ => true,
        }
    }

    /// `operand?`: read it once, return early on `None`/`Err`, and give the
    /// value inside.
    fn check(
        &mut self,
        question: Span,
        operand: Expr,
        family: Family,
        before: &mut Vec<Stmt>,
    ) -> Expr {
        self.next += 1;
        let local = format!("try__value_{}", self.next);
        // Declared in the operand's own place (a declaration is no
        // expression, so it keys no type); only reads are fresh.
        let declared = crate::syntax::ast::expr_span(&operand);
        // A macro body's `$x?`: the `?` is the body's, one span for every
        // expansion, while `$x` is the caller's. The reads start where the
        // operand ends, where no expression starts either, so each
        // expansion's are its own (#913).
        let question = if declared.file == question.file && declared.end <= question.start {
            question
        } else {
            Span {
                start: declared.end,
                end: declared.end,
                ..declared
            }
        };
        before.push(Stmt::Let(LetDecl {
            attrs: Vec::new(),
            name: Ident {
                text: local.clone(),
                span: declared,
            },
            ty: None,
            value: Some(operand),
            span: declared,
            is_static: false,
        }));
        let (test, residual) = match family {
            Family::Option => ("is_none", name("None", at(question, 4))),
            Family::Result => (
                "is_err",
                Expr::Call {
                    callee: Box::new(name("Err", at(question, 4))),
                    type_args: Vec::new(),
                    qualifier: None,
                    args: vec![payload(
                        name(&local, at(question, 5)),
                        "Err",
                        "v0",
                        at(question, 6),
                        at(question, 7),
                    )],
                    bang: false,
                    span: at(question, 8),
                },
            ),
        };
        before.push(Stmt::If(IfStmt {
            label: None,
            cond: method(
                name(&local, at(question, 1)),
                test,
                at(question, 2),
                at(question, 3),
            ),
            then: Block {
                stmts: vec![Stmt::Return {
                    value: Some(residual),
                    span: question,
                }],
                span: question,
            },
            else_: None,
            span: question,
        }));
        let value = match family {
            Family::Option => "Some",
            Family::Result => "Ok",
        };
        payload(
            name(&local, at(question, 9)),
            value,
            "v0",
            at(question, 10),
            at(question, 11),
        )
    }

    /// Report every `?` in `e`, which would run only sometimes.
    fn forbid(&mut self, e: &mut Expr, place: &str) {
        walk::walk_expr(e, &mut |e| self.forbid_one(e, place));
    }

    fn forbid_one(&mut self, e: &mut Expr, place: &str) -> bool {
        let Some((question, operand)) = take_marker(e) else {
            return true;
        };
        self.sink.emit(
            Diagnostic::error(format!("`?` is not supported in {place}"))
                .with_code(codes::UNSUPPORTED_EXPR)
                .at(question)
                .help("bind the value with `let` before it, and use `?` there"),
        );
        *e = unwrapped(operand, question);
        // The operand may hold more.
        self.forbid(e, place);
        false
    }
}
