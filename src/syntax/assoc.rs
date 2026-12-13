//! Associated types: a trait declares `type Item;`, each impl of it names one
//! (`type Item = integer;`), and `Self::Item` inside the impl reads it.
//!
//! Inside an impl every `Self::Name` type becomes the impl's own, so later
//! stages see concrete types and need no projection. An impl must name each
//! associated type its trait declares, and only those. `Self::Item` inside a
//! trait's own signatures stays as written: it stands for whichever type an
//! impl names. (A projection on a generic parameter, `I::Item`, is not
//! supported yet.)

use crate::diag::{codes, Diagnostic, DiagnosticSink};
use crate::syntax::ast::*;
use std::collections::HashMap;

/// Replace `Self::Name` in each impl with the type the impl names, check
/// the names against the trait, and drop the `type` items.
pub fn substitute(modules: &mut [Module], sink: &mut DiagnosticSink) {
    // Each trait's associated types, tracked per module so a local trait does
    // not collide with another module's trait of the same bare name (#844).
    let mut local_declared: HashMap<(usize, String), Vec<String>> = HashMap::new();
    let mut module_declared: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut pub_declared: HashMap<String, Vec<String>> = HashMap::new();
    for (module_index, module) in modules.iter().enumerate() {
        let mod_path = module
            .path
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        for item in &module.items {
            if let Item::Trait(declaration) = item {
                let assoc_names: Vec<String> = declaration
                    .types
                    .iter()
                    .map(|name| name.text.clone())
                    .collect();
                local_declared.insert(
                    (module_index, declaration.name.text.clone()),
                    assoc_names.clone(),
                );
                if !mod_path.is_empty() {
                    module_declared.insert(
                        (mod_path.clone(), declaration.name.text.clone()),
                        assoc_names.clone(),
                    );
                }
                if declaration.is_pub {
                    pub_declared
                        .entry(declaration.name.text.clone())
                        .or_default()
                        .extend(assoc_names);
                }
            }
        }
    }
    for (module_index, module) in modules.iter_mut().enumerate() {
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let mut named: HashMap<String, Type> = HashMap::new();
            implementation.items.retain(|member| match member {
                ImplItem::Type { name, ty, .. } => {
                    named.insert(name.text.clone(), ty.clone());
                    false
                }
                _ => true,
            });
            // Resolve sibling associated types (`type A = integer; type B = Self::A;`) (#844).
            if named.len() > 1 {
                for _ in 0..named.len() {
                    let snapshot = named.clone();
                    for (key, ty) in &mut named {
                        let is_self_cycle = matches!(
                            ty,
                            Type::Path(p) if matches!(p.segments.as_slice(), [first, name] if first.text == "Self" && name.text == *key)
                        );
                        if !is_self_cycle {
                            replace(ty, &snapshot);
                        }
                    }
                }
            }
            let trait_name = implementation
                .trait_
                .as_ref()
                .and_then(|path| path.segments.last())
                .map(|segment| segment.text.clone());
            let expected = implementation
                .trait_
                .as_ref()
                .and_then(|path| {
                    let last = path.segments.last()?.text.clone();
                    if path.segments.len() > 1 {
                        let prefix = path.segments[..path.segments.len() - 1]
                            .iter()
                            .map(|s| s.text.as_str())
                            .collect::<Vec<_>>()
                            .join("::");
                        if let Some(found) = module_declared.get(&(prefix, last.clone())) {
                            return Some(found.clone());
                        }
                    } else if let Some(found) = local_declared.get(&(module_index, last.clone())) {
                        return Some(found.clone());
                    }
                    pub_declared.get(&last).cloned()
                })
                .unwrap_or_default();
            for name in &expected {
                if !named.contains_key(name) {
                    sink.emit(
                        Diagnostic::error(format!(
                            "this impl does not name the associated type `{name}`"
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(implementation.span)
                        .help(format!("add `type {name} = ...;` to the impl")),
                    );
                }
            }
            for name in named.keys() {
                if !expected.contains(name) {
                    sink.emit(
                        Diagnostic::error(match &trait_name {
                            Some(trait_name) => {
                                format!("`{trait_name}` has no associated type `{name}`")
                            }
                            None => format!("an associated type `{name}` belongs to a trait impl"),
                        })
                        .with_code(codes::TYPE_MISMATCH)
                        .at(implementation.span),
                    );
                }
            }
            if named.is_empty() {
                continue;
            }
            for member in &mut implementation.items {
                match member {
                    ImplItem::Fn(function) => function_types(function, &named),
                    ImplItem::Let(declaration) => {
                        if let Some(ty) = &mut declaration.ty {
                            replace(ty, &named);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// `Self::Name` in a function's signature and body.
fn function_types(function: &mut FnDecl, named: &HashMap<String, Type>) {
    for parameter in &mut function.params {
        if let Some(ty) = &mut parameter.ty {
            replace(ty, named);
        }
    }
    if let Some(ty) = &mut function.ret {
        replace(ty, named);
    }
    if let Some(body) = &mut function.body {
        block_types(body, named);
    }
}

fn block_types(block: &mut Block, named: &HashMap<String, Type>) {
    for statement in &mut block.stmts {
        statement_types(statement, named);
    }
}

fn statement_types(statement: &mut Stmt, named: &HashMap<String, Type>) {
    match statement {
        Stmt::Let(declaration) => {
            if let Some(ty) = &mut declaration.ty {
                replace(ty, named);
            }
        }
        Stmt::If(statement) => if_types(statement, named),
        Stmt::Match(statement) => {
            for arm in &mut statement.arms {
                block_types(&mut arm.body, named);
            }
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } => block_types(body, named),
        _ => {}
    }
    // Type arguments and `Self::Name` type references written in expressions
    // (`Vec<Self::Item>::new()`, `Self::Out { ... }`, `Self::Target(x)`) (#844).
    crate::syntax::walk::walk_stmt(statement, &mut |e| {
        match e {
            Expr::Call {
                callee,
                type_args,
                qualifier,
                ..
            } => {
                let indexed_callee = if let Expr::Path(path) = callee.as_mut() {
                    if let Some(found) = projection(path, named) {
                        match found {
                            Type::Path(p) => {
                                *path = p.clone();
                                None
                            }
                            Type::Generic { base, args, .. } => {
                                if let Type::Path(p) = base.as_ref() {
                                    *path = p.clone();
                                    if type_args.is_empty() {
                                        *type_args = args.clone();
                                    }
                                }
                                None
                            }
                            Type::Indexed {
                                base,
                                index: Some(index),
                                span,
                                ..
                            } => {
                                if let Type::Path(p) = base.as_ref() {
                                    Some(Expr::Index {
                                        base: Box::new(Expr::Path(p.clone())),
                                        index: index.clone(),
                                        span: *span,
                                    })
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(new_callee) = indexed_callee {
                    **callee = new_callee;
                }
                for argument in type_args {
                    argument_types(argument, named);
                }
                if let Some(qualifier) = qualifier {
                    replace(qualifier, named);
                }
            }
            Expr::Construct { ty: Some(ty), .. } => {
                replace(ty, named);
            }
            _ => {}
        }
        true
    });
}

fn if_types(statement: &mut IfStmt, named: &HashMap<String, Type>) {
    block_types(&mut statement.then, named);
    match statement.else_.as_deref_mut() {
        Some(ElseBranch::Block(block)) => block_types(block, named),
        Some(ElseBranch::If(nested)) => if_types(nested, named),
        None => {}
    }
}

/// `Self::Name` as a whole path: the name, if it is one of the impl's.
fn projection<'n>(path: &Path, named: &'n HashMap<String, Type>) -> Option<&'n Type> {
    match path.segments.as_slice() {
        [first, name] if first.text == "Self" => named.get(&name.text),
        _ => None,
    }
}

fn replace(ty: &mut Type, named: &HashMap<String, Type>) {
    match ty {
        Type::Path(path) => {
            if let Some(found) = projection(path, named) {
                *ty = found.clone();
            }
        }
        Type::Indexed { base, .. } => replace(base, named),
        Type::Generic { base, args, .. } => {
            replace(base, named);
            for argument in args {
                argument_types(argument, named);
            }
        }
        Type::View { target, .. } => replace(target, named),
        Type::Tuple { elems, .. } => {
            for elem in elems {
                replace(elem, named);
            }
        }
    }
}

/// `Vec<Self::Item>`: a bare path argument parses as an expression.
fn argument_types(argument: &mut GenericArg, named: &HashMap<String, Type>) {
    match argument {
        GenericArg::Positional(Expr::Path(path)) => {
            if let Some(found) = projection(path, named) {
                *argument = GenericArg::PositionalType(found.clone());
            }
        }
        GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => replace(ty, named),
        _ => {}
    }
}
