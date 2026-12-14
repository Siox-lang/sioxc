//! Associated types: a trait declares `type Item;`, each impl of it names one
//! (`type Item = integer;`), and `Self::Item` inside the impl reads it.
//!
//! Inside an impl every `Self::Name` type becomes the impl's own, so later
//! stages see concrete types and need no projection. An impl must name each
//! associated type its trait declares, and only those. `Self::Item` inside a
//! trait's own signatures stays as written: it stands for whichever type an
//! impl names. A concrete type's projection, `IntSrc::Item`, reads its trait
//! impl's anywhere the type's name means it (#901). (A projection on a
//! generic parameter, `I::Item`, is not supported yet.)

use crate::diag::{codes, Diagnostic, DiagnosticSink};
use crate::syntax::ast::*;
use crate::syntax::item_names::{module_name, ItemNames};
use std::collections::HashMap;

/// Replace `Self::Name` in each impl with the type the impl names, check
/// the names against the trait, and drop the `type` items.
pub fn substitute(modules: &mut [Module], sink: &mut DiagnosticSink) {
    // Each trait's associated types by module and name; the impl's trait
    // name means the module's own trait, else the one it imports (#844,
    // #915: two `pub trait Codec`s had their names pooled).
    let declared: HashMap<(String, String), Vec<String>> = modules
        .iter()
        .flat_map(|module| {
            let at = module_name(module);
            module.items.iter().filter_map(move |item| match item {
                Item::Trait(declaration) => Some((
                    (at.clone(), declaration.name.text.clone()),
                    declaration
                        .types
                        .iter()
                        .map(|name| name.text.clone())
                        .collect(),
                )),
                _ => None,
            })
        })
        .collect();
    let traits = ItemNames::new(modules, |item| match item {
        Item::Trait(declaration) => Some(&declaration.name),
        _ => None,
    });
    let types = ItemNames::new(modules, |item| match item {
        Item::Struct(declaration) => Some(&declaration.name),
        Item::Enum(declaration) => Some(&declaration.name),
        _ => None,
    });
    // Each impl's types by its position, and each concrete trait impl's by
    // its type (module, name) for `IntSrc::Item`.
    let mut impls: HashMap<(usize, usize), HashMap<String, Type>> = HashMap::new();
    let mut owned: Vec<((String, String), Ident, Type)> = Vec::new();
    for (m, module) in modules.iter_mut().enumerate() {
        let at = module_name(module);
        for (i, item) in module.items.iter_mut().enumerate() {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let mut named: HashMap<String, Type> = HashMap::new();
            let mut names: HashMap<String, Ident> = HashMap::new();
            implementation.items.retain(|member| match member {
                ImplItem::Type { name, ty, .. } => {
                    names.insert(name.text.clone(), name.clone());
                    if named.insert(name.text.clone(), ty.clone()).is_some() {
                        sink.emit(
                            Diagnostic::error(format!(
                                "the associated type `{}` is named twice",
                                name.text
                            ))
                            .with_code(codes::TYPE_MISMATCH)
                            .at(name.span),
                        );
                    }
                    false
                }
                _ => true,
            });
            // Resolve sibling associated types (`type A = integer; type B = Self::A;`) (#844).
            if named.len() > 1 {
                for _ in 0..named.len() {
                    let snapshot = own(&named);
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
                .and_then(|path| traits.resolve_path(&at, &path.segments))
                .and_then(|key| declared.get(&key).cloned())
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
            if let (Some(_), Type::Path(target)) = (&implementation.trait_, &implementation.target)
            {
                if let Some(key) = types.resolve_path(&at, &target.segments) {
                    for (name, ty) in &named {
                        let Some(ident) = names.get(name) else {
                            continue;
                        };
                        owned.push((key.clone(), ident.clone(), ty.clone()));
                    }
                }
            }
            impls.insert((m, i), named);
        }
    }
    // `S::Nope` of `fn f<S: Source>`: `Source` declares no `Nope` (#901).
    for module in modules.iter_mut() {
        let at = module_name(module);
        for item in &mut module.items {
            let Item::Fn(function) = item else {
                continue;
            };
            let bounds: HashMap<String, (String, Vec<String>)> = function
                .generics
                .params
                .iter()
                .filter_map(|param| {
                    let Some(Type::Path(bound)) = &param.bound else {
                        return None;
                    };
                    let key = traits.resolve_path(&at, &bound.segments)?;
                    let names = declared.get(&key)?.clone();
                    Some((param.name.text.clone(), (key.1, names)))
                })
                .collect();
            if bounds.is_empty() {
                continue;
            }
            let mut check = UndeclaredProjections {
                bounds: &bounds,
                sink: &mut *sink,
            };
            crate::syntax::walk::visit_fn(function, &mut check);
        }
    }
    // Each concrete impl's types also stay as hidden aliases beside its type,
    // `type IntSrc$Item = integer;`, which the checker reads for `S::Item`
    // once a generic `S` is bound to `IntSrc` (#901).
    for ((at, target), name, ty) in &owned {
        let Some(module) = modules.iter_mut().find(|module| module_name(module) == *at) else {
            continue;
        };
        let span = name.span;
        module.items.push(Item::Using(Using {
            is_pub: true,
            kind: UsingKind::Alias {
                name: Ident {
                    text: format!("{target}${}", name.text),
                    span,
                },
                params: Params { params: Vec::new() },
                ty: ty.clone(),
            },
            span,
        }));
    }
    for (m, module) in modules.iter_mut().enumerate() {
        let at = module_name(module);
        // `IntSrc::Item` where `IntSrc` means the impl's type.
        let projected: HashMap<String, Type> = owned
            .iter()
            .filter(|(key, _, _)| types.resolve(&at, &key.1).as_ref() == Some(key))
            .map(|((_, target), name, ty)| (format!("{target}::{}", name.text), ty.clone()))
            .collect();
        for (i, item) in module.items.iter_mut().enumerate() {
            let mut named = projected.clone();
            if let Some(own_types) = impls.get(&(m, i)) {
                named.extend(own(own_types));
            }
            if named.is_empty() {
                continue;
            }
            item_types(item, &named);
        }
    }
}

/// An impl's own types as `Self::Name`.
fn own(named: &HashMap<String, Type>) -> HashMap<String, Type> {
    named
        .iter()
        .map(|(name, ty)| (format!("Self::{name}"), ty.clone()))
        .collect()
}

/// The projections in `named` throughout an item.
fn item_types(item: &mut Item, named: &HashMap<String, Type>) {
    match item {
        Item::Fn(function) => function_types(function, named),
        Item::Const(constant) => replace(&mut constant.ty, named),
        Item::Struct(declaration) => {
            for field in &mut declaration.fields {
                replace(&mut field.ty, named);
            }
        }
        Item::Entity(declaration) => {
            for port in &mut declaration.ports {
                replace(&mut port.ty, named);
            }
        }
        Item::Impl(implementation) => {
            for member in &mut implementation.items {
                match member {
                    ImplItem::Fn(function) => function_types(function, named),
                    ImplItem::Let(declaration) => {
                        if let Some(ty) = &mut declaration.ty {
                            replace(ty, named);
                        }
                    }
                    // `const Z: Self::Item = 0;` (#915).
                    ImplItem::Const(constant) => replace(&mut constant.ty, named),
                    ImplItem::Process(process) => block_types(&mut process.body, named),
                    ImplItem::Stmt(statement) => statement_types(statement, named),
                    _ => {}
                }
            }
        }
        _ => {}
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

/// `Self::Name` or `IntSrc::Name` as a whole path: its type, if `named`
/// has one.
fn projection<'n>(path: &Path, named: &'n HashMap<String, Type>) -> Option<&'n Type> {
    match path.segments.as_slice() {
        [first, name] => named.get(&format!("{}::{}", first.text, name.text)),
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

/// Reports `S::Nope` where `S`'s trait bound declares no `Nope` (#901).
struct UndeclaredProjections<'a> {
    /// Each bounded parameter's trait name and associated types.
    bounds: &'a HashMap<String, (String, Vec<String>)>,
    sink: &'a mut DiagnosticSink,
}

impl crate::syntax::walk::Visit for UndeclaredProjections<'_> {
    fn expr(&mut self, _: &mut Expr) -> bool {
        true
    }

    fn ty(&mut self, ty: &mut Type) {
        let Type::Path(path) = ty else {
            return;
        };
        let [param, name] = path.segments.as_slice() else {
            return;
        };
        if let Some((bound, names)) = self.bounds.get(&param.text) {
            if !names.contains(&name.text) {
                self.sink.emit(
                    Diagnostic::error(format!("`{bound}` has no associated type `{}`", name.text))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(path.span),
                );
            }
        }
    }
}
