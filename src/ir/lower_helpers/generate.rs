//! Aggregate literal inspection and generate expansion.

use super::*;
use crate::elab::GenPath;

/// Flatten a struct literal into `suffix -> value` (".valid", ".inner.x"),
/// named the way a composite port's leaves are.
pub(in crate::ir) fn literal_leaves<'a>(
    args: &'a [ast::ConnectArg],
    prefix: &str,
    out: &mut HashMap<String, &'a ast::Expr>,
) {
    for a in args {
        let (Some(name), Some(value)) = (a.field.as_ref(), a.value.as_ref()) else {
            continue;
        };
        let key = format!("{prefix}.{}", name.text);
        match value {
            ast::Expr::Construct { args: inner, .. } => literal_leaves(inner, &key, out),
            _ => {
                out.insert(key, value);
            }
        }
    }
}

/// The instance type + connections a `let` declares, in either form:
/// - `let x: Entity = { .. }` (type on the construct),
/// - `let x: Entity = { .. }` (type from the annotation, name-less construct),
/// - `let x: Entity;` (type from the annotation, no connections).
///
/// The shared declaration index decides whether an annotation names an entity.
pub(in crate::ir) fn instance_let_parts(
    l: &ast::LetDecl,
    fns: &FunctionIndex<'_>,
) -> Option<(ast::Type, Vec<ast::ConnectArg>)> {
    // A *named* construction is a sub-instance only when the name is an
    // entity's. Every other branch below checks that; this one did not, so
    // `let p: Pair = Pair { .a = 1 }` — naming the struct, the way one
    // ordinarily writes a struct literal — was filed as an instance. No field
    // signals were ever created, and reading `p.a` came back as E-P017 "has no
    // hardware form", which describes a runtime-index problem the source does
    // not have. The same literal written `{ .a = 1 }` worked.
    if let Some(ast::Expr::Construct {
        ty: Some(cty),
        args,
        ..
    }) = &l.value
    {
        if fns.entity_type_id(cty).is_some() {
            return Some((fns.normalize_type(cty)?.into_owned(), args.clone()));
        }
    }
    let normalized = fns.normalize_type(l.ty.as_ref()?)?;
    let ann = normalized.as_ref();
    // An entity *array* (`let stage: [Inc; N]`) is built element-wise, not a
    // single instance.
    if matches!(ann, ast::Type::Indexed { .. }) {
        return None;
    }
    fns.entity_type_id(ann)?;
    match &l.value {
        // Dotted name-less construct `{ .a = a }`.
        Some(ast::Expr::Construct { ty: None, args, .. }) => Some((ann.clone(), args.clone())),
        // Positional/empty `{ a, b }` / `{}` lexes as a concat; its parts are
        // positional connections.
        Some(ast::Expr::Concat { parts, span }) => {
            let args = parts
                .iter()
                .map(|p| ast::ConnectArg {
                    field: None,
                    value: Some(p.clone()),
                    span: *span,
                })
                .collect();
            Some((ann.clone(), args))
        }
        None => Some((ann.clone(), Vec::new())),
        _ => None,
    }
}

/// Unroll a generate `for i in a..b { let s: Sub = {..} }` into concrete
/// sub-instances, substituting the loop index into each instance's name, type
/// arguments, and connection expressions. Plain `let` instances inside the
/// loop body are handled too; nested loops recurse. Non-instance statements
/// are left for the behavioural pass.
pub(in crate::ir) fn gather_generate(
    s: &ast::Stmt,
    env: &HashMap<String, i64>,
    at: &GenPath,
    fns: &FunctionIndex<'_>,
    out: &mut Vec<(String, ast::Type, Vec<ast::ConnectArg>)>,
) {
    match s {
        ast::Stmt::Let(l) => {
            if let Some((cty, args)) = instance_let_parts(l, fns) {
                // Named by the elaborator's own rule (`s_0`, `stages[0].s`).
                out.push((at.name(&l.name.text), cty, args));
            }
        }
        // Instance-array element: `stage[i] = Sub { .. }` (index already
        // substituted). The rendered target (`stage[1]`) is the instance name,
        // matching the elaborator so `stage[i].port` reads line up.
        ast::Stmt::Assign {
            target,
            value:
                ast::Expr::Construct {
                    ty: Some(cty),
                    args,
                    ..
                },
            ..
        } => {
            if let Some(name) = expr_path(target) {
                if let Some(ty) = fns.normalize_type(cty) {
                    out.push((name, ty.into_owned(), args.clone()));
                }
            }
        }
        ast::Stmt::For {
            label,
            var,
            range: ast::Expr::Range { lo, hi, .. },
            body,
            ..
        } => {
            if let (Some(a), Some(b)) = (
                eval_const_fns(lo, env, fns, 0),
                eval_const_fns(hi, env, fns, 0),
            ) {
                for i in loop_range(a, b) {
                    let mut e = env.clone();
                    e.insert(var.text.clone(), i);
                    let at = at.iteration(label.as_ref(), i128::from(i));
                    for st in &body.stmts {
                        // Substitute the loop index throughout the statement so
                        // `Sub<W=i>` and `wires[i]` become concrete before the
                        // instance is recorded.
                        let st = subst_stmt(st, &var.text, i);
                        gather_generate(&st, &e, &at, fns, out);
                    }
                }
            }
        }
        // `if <const> { .. } else { .. }`: a generate-if — the condition is
        // constant-folded and only the taken branch's instances are gathered.
        // A non-constant condition is behavioral, not a generate-if.
        ast::Stmt::If(iff) => {
            let at = &at.branch(iff.label.as_ref());
            if let Some(c) = eval_condition_fns(&iff.cond, env, fns, 0) {
                if c {
                    for st in &iff.then.stmts {
                        gather_generate(st, env, at, fns, out);
                    }
                } else {
                    match iff.else_.as_deref() {
                        Some(ast::ElseBranch::Block(b)) => {
                            for st in &b.stmts {
                                gather_generate(st, env, at, fns, out);
                            }
                        }
                        Some(ast::ElseBranch::If(inner)) => {
                            gather_generate(&ast::Stmt::If(inner.clone()), env, at, fns, out);
                        }
                        None => {}
                    }
                }
            } else {
                // A condition lowering cannot fold (an unsigned constant past
                // `i64`, #624) was still decided by elaboration, which owns
                // generate results: both branches' instances are candidates,
                // and the caller keeps the ones elaboration built.
                for st in iff.then.stmts.iter().chain(match iff.else_.as_deref() {
                    Some(ast::ElseBranch::Block(b)) => b.stmts.iter(),
                    _ => [].iter(),
                }) {
                    gather_generate(st, env, at, fns, out);
                }
                if let Some(ast::ElseBranch::If(inner)) = iff.else_.as_deref() {
                    gather_generate(&ast::Stmt::If(inner.clone()), env, at, fns, out);
                }
            }
        }
        _ => {}
    }
}
