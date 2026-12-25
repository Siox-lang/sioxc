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
use std::collections::{BTreeMap, HashMap};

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
    let mut impls: HashMap<(usize, usize), BTreeMap<String, Type>> = HashMap::new();
    let mut owned: Vec<Owned> = Vec::new();
    for (m, module) in modules.iter_mut().enumerate() {
        let at = module_name(module);
        for (i, item) in module.items.iter_mut().enumerate() {
            let Item::Impl(implementation) = item else {
                continue;
            };
            let mut named: BTreeMap<String, Type> = BTreeMap::new();
            let mut names: BTreeMap<String, Ident> = BTreeMap::new();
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
            implementation.associated = (names.iter())
                .filter_map(|(name, ident)| Some((ident.clone(), named.get(name)?.clone())))
                .collect();
            if let (Some(path), Type::Path(target)) =
                (&implementation.trait_, &implementation.target)
            {
                let of = traits.resolve_path(&at, &path.segments);
                // A kernel type (`impl FromStr for integer`) has no module.
                let kernel = || match target.segments.as_slice() {
                    [only]
                        if matches!(
                            only.text.as_str(),
                            "integer" | "natural" | "real" | "Char"
                        ) =>
                    {
                        Some((String::new(), only.text.clone()))
                    }
                    _ => None,
                };
                let key = types.resolve_path(&at, &target.segments).or_else(kernel);
                if let (Some(key), Some(of)) = (key, of) {
                    for (name, ty) in &named {
                        let Some(ident) = names.get(name) else {
                            continue;
                        };
                        owned.push(Owned {
                            target: key.clone(),
                            of: of.clone(),
                            at: at.clone(),
                            name: ident.clone(),
                            ty: ty.clone(),
                        });
                    }
                }
            }
            impls.insert((m, i), named);
        }
    }
    // `Option<Self::Item>` in a trait's own signatures.
    for item in modules.iter_mut().flat_map(|module| &mut module.items) {
        let Item::Trait(declaration) = item else {
            continue;
        };
        let names: Vec<String> = (declaration.types.iter())
            .map(|name| name.text.clone())
            .collect();
        if names.is_empty() {
            continue;
        }
        for function in &mut declaration.items {
            crate::syntax::walk::visit_fn(function, &mut OwnProjections(&names));
        }
    }
    // `S::Nope` of `fn f<S: Source>`: `Source` declares no `Nope` (#901).
    // The same for a method and for its impl's parameters.
    for (m, module) in modules.iter_mut().enumerate() {
        let at = module_name(module);
        let bounds_of = |params: &Params| -> HashMap<String, Bound> {
            (params.params.iter())
                .filter_map(|param| {
                    let bound = match &param.bound {
                        Some(Type::Generic { base, .. }) => base.as_ref(),
                        other => other.as_ref()?,
                    };
                    let Type::Path(bound) = bound else {
                        return None;
                    };
                    let key = traits.resolve_path(&at, &bound.segments)?;
                    let names = declared.get(&key)?.clone();
                    Some((param.name.text.clone(), (key, names)))
                })
                .collect()
        };
        for (i, item) in module.items.iter_mut().enumerate() {
            match item {
                Item::Fn(function) => {
                    let bounds = bounds_of(&function.generics);
                    parameter_projections(function, &bounds, sink);
                }
                Item::Impl(implementation) => {
                    let outer = bounds_of(&implementation.params);
                    for named in impls
                        .get_mut(&(m, i))
                        .into_iter()
                        .flat_map(BTreeMap::values_mut)
                    {
                        let mut check = UndeclaredProjections {
                            bounds: &outer,
                            sink: &mut *sink,
                        };
                        crate::syntax::walk::visit_type(named, &mut check);
                    }
                    for member in &mut implementation.items {
                        if let ImplItem::Fn(function) = member {
                            let mut bounds = outer.clone();
                            bounds.extend(bounds_of(&function.generics));
                            parameter_projections(function, &bounds, sink);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Each concrete impl's types also stay as hidden aliases, which the
    // checker reads for `S::Item` once a generic `S` is bound to `IntSrc`
    // (#901). Named for the type, the trait and the item, as one type may
    // implement two traits that each have an `Item`, and declared beside the
    // impl, where the type it names is in scope (#947).
    let mut hidden: HashMap<(String, String), String> = HashMap::new();
    for found in &owned {
        let text = format!(
            "{}${}",
            hidden_name(&found.target),
            associated_name(&found.of, &found.name.text)
        );
        // Two impls of one generic trait: the first of equal types stands
        // for both, and different ones leave the projection to neither.
        let written = crate::syntax::pretty::type_str(&found.ty);
        if let Some(earlier) = hidden.insert((found.at.clone(), text.clone()), written.clone()) {
            if earlier != written {
                if let Some(module) = modules.iter_mut().find(|m| module_name(m) == found.at) {
                    module.items.retain(|item| {
                        !matches!(item, Item::Using(Using { kind: UsingKind::Alias { name, .. }, .. })
                            if name.text == text)
                    });
                }
            }
            continue;
        }
        let Some(module) = modules.iter_mut().find(|m| module_name(m) == found.at) else {
            continue;
        };
        let span = found.name.span;
        module.items.push(Item::Using(Using {
            is_pub: true,
            kind: UsingKind::Alias {
                name: Ident { text, span },
                params: Params { params: Vec::new() },
                ty: found.ty.clone(),
            },
            span,
        }));
    }
    for (m, module) in modules.iter_mut().enumerate() {
        let at = module_name(module);
        // `IntSrc::Item` where `IntSrc` means the impl's type.
        // Two traits' `Item`s of different types leave it ambiguous, as in
        // Rust: neither is meant.
        let mut projected: HashMap<String, Type> = HashMap::new();
        let mut ambiguous: Vec<String> = Vec::new();
        for found in &owned {
            let meant = types.resolve(&at, &found.target.1);
            if meant.as_ref().is_some_and(|meant| *meant != found.target)
                || meant.is_none() && !found.target.0.is_empty()
            {
                continue;
            }
            let name = format!("{}::{}", found.target.1, found.name.text);
            let same = |ty: &Type| {
                crate::syntax::pretty::type_str(ty) == crate::syntax::pretty::type_str(&found.ty)
            };
            if projected.get(&name).is_some_and(|earlier| !same(earlier)) {
                ambiguous.push(name.clone());
            }
            projected.insert(name, found.ty.clone());
        }
        projected.retain(|name, _| !ambiguous.contains(name));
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

/// An impl's own constant by its type: `Self::K`, `S::K`, and `Box1<W>::K`
/// in `impl<W: integer> Box1<W>`, where the parser reads a name after an
/// applied type as an attribute (#946). Each is the bare `K` later stages
/// know, unless the function has a local of that name, which bare would
/// mean. ponytail: another application's constant (`Box1<4>::K`) stays
/// unknown; the impl would have to be instantiated for it.
pub fn own_constants(modules: &mut [Module]) {
    let written = crate::syntax::pretty::type_str;
    for item in modules.iter_mut().flat_map(|module| &mut module.items) {
        let Item::Impl(implementation) = item else {
            continue;
        };
        let constants: Vec<String> = (implementation.items.iter())
            .filter_map(|member| match member {
                ImplItem::Const(constant) => Some(constant.name.text.clone()),
                _ => None,
            })
            .collect();
        if constants.is_empty() {
            continue;
        }
        let own = written(&implementation.target);
        for member in &mut implementation.items {
            let ImplItem::Fn(function) = member else {
                continue;
            };
            let mut locals: Vec<String> = (function.params.iter())
                .filter_map(|parameter| Some(parameter.name.as_ref()?.text.clone()))
                .collect();
            if let Some(body) = &function.body {
                block_locals(body, &mut locals);
            }
            let mut to_bare = |e: &mut Expr| {
                let (head, name, span) = match &*e {
                    Expr::Path(path) => {
                        let Some((name, head)) = path.segments.split_last() else {
                            return true;
                        };
                        let head: Vec<&str> = head.iter().map(|s| s.text.as_str()).collect();
                        (head.join("::"), name.clone(), path.span)
                    }
                    Expr::SysAttr { base, attr, span } => match base.as_ref() {
                        Expr::Call {
                            callee,
                            type_args,
                            args,
                            ..
                        } if args.is_empty() => {
                            let Expr::Path(head) = callee.as_ref() else {
                                return true;
                            };
                            let applied = Type::Generic {
                                base: Box::new(Type::Path(head.clone())),
                                args: type_args.clone(),
                                span: head.span,
                            };
                            (written(&applied), attr.clone(), *span)
                        }
                        _ => return true,
                    },
                    _ => return true,
                };
                let ours = head == "Self" || head == own;
                if !ours || !constants.contains(&name.text) || locals.contains(&name.text) {
                    return true;
                }
                *e = Expr::Path(Path {
                    segments: vec![name],
                    span,
                });
                false
            };
            crate::syntax::walk::visit_fn(function, &mut to_bare);
        }
    }
}

/// Every name a block's statements bind, at any depth.
fn block_locals(block: &Block, names: &mut Vec<String>) {
    for statement in &block.stmts {
        match statement {
            Stmt::Let(declaration) => names.push(declaration.name.text.clone()),
            Stmt::For { var, body, .. } => {
                names.push(var.text.clone());
                block_locals(body, names);
            }
            Stmt::While { body, .. } => block_locals(body, names),
            Stmt::If(statement) => if_locals(statement, names),
            Stmt::Match(statement) => {
                for arm in &statement.arms {
                    block_locals(&arm.body, names);
                }
            }
            _ => {}
        }
    }
}

fn if_locals(statement: &IfStmt, names: &mut Vec<String>) {
    block_locals(&statement.then, names);
    match statement.else_.as_deref() {
        Some(ElseBranch::Block(block)) => block_locals(block, names),
        Some(ElseBranch::If(nested)) => if_locals(nested, names),
        None => {}
    }
}

/// One associated type a concrete trait impl names.
struct Owned {
    /// The implementing type, by module and name.
    target: (String, String),
    /// The trait.
    of: (String, String),
    /// The impl's module.
    at: String,
    name: Ident,
    ty: Type,
}

/// A bounded parameter's trait and the associated types it declares.
type Bound = ((String, String), Vec<String>);

/// A declaration's qualified name inside a hidden alias's.
pub(crate) fn hidden_name((module, name): &(String, String)) -> String {
    match module.as_str() {
        "" => name.clone(),
        module => format!("{module}::{name}").replace("::", "."),
    }
}

/// `S::Item` with `S: Source` as the checker looks it up: the trait's `Item`.
fn associated_name(of: &(String, String), item: &str) -> String {
    format!("{}${item}", hidden_name(of))
}

/// An impl's own types as `Self::Name`.
fn own(named: &BTreeMap<String, Type>) -> HashMap<String, Type> {
    named
        .iter()
        .map(|(name, ty)| (format!("Self::{name}"), ty.clone()))
        .collect()
}

/// `ty` of a trait's signature with the types `implementation` names for
/// `Self::Item`.
pub(crate) fn implemented(ty: &Type, implementation: &ImplDecl) -> Type {
    let named = (implementation.associated.iter())
        .map(|(name, ty)| (format!("Self::{}", name.text), ty.clone()))
        .collect();
    let mut ty = ty.clone();
    replace(&mut ty, &named);
    ty
}

/// The projections on `function`'s bounded parameters, wherever it names a
/// type, and an error for one its bound does not declare.
fn parameter_projections(
    function: &mut FnDecl,
    bounds: &HashMap<String, Bound>,
    sink: &mut DiagnosticSink,
) {
    if !bounds.is_empty() {
        crate::syntax::walk::visit_fn(function, &mut UndeclaredProjections { bounds, sink });
    }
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

/// Makes each argument that `projects` an associated type (`Option<S::Item>`)
/// a type: the parser reads a path there as an expression.
fn projected_arguments(ty: &mut Type, projects: impl Fn(&str, &str) -> bool) {
    let Type::Generic { args, .. } = ty else {
        return;
    };
    for argument in args {
        let path = match argument {
            GenericArg::Positional(Expr::Path(path)) => path,
            GenericArg::Named {
                value: Expr::Path(path),
                ..
            } => path,
            _ => continue,
        };
        let [head, name] = path.segments.as_slice() else {
            continue;
        };
        if projects(&head.text, &name.text) {
            let ty = Type::Path(path.clone());
            *argument = match argument {
                GenericArg::Named { name, .. } => GenericArg::NamedType {
                    name: name.clone(),
                    ty,
                },
                _ => GenericArg::PositionalType(ty),
            };
        }
    }
}

/// [`projected_arguments`] of `Self`, in a trait that declares these names.
struct OwnProjections<'a>(&'a [String]);

impl crate::syntax::walk::Visit for OwnProjections<'_> {
    fn expr(&mut self, _: &mut Expr) -> bool {
        true
    }

    fn ty(&mut self, ty: &mut Type) {
        projected_arguments(ty, |head, name| {
            head == "Self" && self.0.iter().any(|declared| declared == name)
        });
    }
}

/// Reports `S::Nope` where `S`'s trait bound declares no `Nope` (#901).
struct UndeclaredProjections<'a> {
    /// Each bounded parameter's trait and associated types.
    bounds: &'a HashMap<String, Bound>,
    sink: &'a mut DiagnosticSink,
}

impl crate::syntax::walk::Visit for UndeclaredProjections<'_> {
    fn expr(&mut self, _: &mut Expr) -> bool {
        true
    }

    fn ty(&mut self, ty: &mut Type) {
        projected_arguments(ty, |head, name| {
            let bound = self.bounds.get(head);
            bound.is_some_and(|(_, names)| names.iter().any(|declared| declared == name))
        });
        let Type::Path(path) = ty else {
            return;
        };
        let [param, name] = path.segments.as_mut_slice() else {
            return;
        };
        if let Some((bound, names)) = self.bounds.get(&param.text) {
            if names.contains(&name.text) {
                name.text = associated_name(bound, &name.text);
            } else if !name.text.contains('$') {
                let bound = &bound.1;
                self.sink.emit(
                    Diagnostic::error(format!("`{bound}` has no associated type `{}`", name.text))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(path.span),
                );
            }
        }
    }
}
