//! Sum types (payload-enums proposal): an enum whose variants carry data,
//! `enum Option<T> { None, Some(T) }`, becomes what later stages already
//! have, before resolution:
//!
//! - a value enum of its variants, the tag: `enum Option__Tag { None, Some }`;
//! - a generic struct holding the tag and every variant's fields:
//!   `struct Option<T> { tag: Option__Tag, Some_0: T }`;
//! - a static constructor per variant (`Option::Some(3)`, `Option::None`),
//!   which sets the tag and that variant's fields;
//!
//! Lowering prints one as its variant (`Some(3)`), chosen by the tag.
//!
//! A `match` over one matches its tag, and a variant pattern's names read
//! the variant's fields: `Option::Some(x) => body` is `Option__Tag::Some =>`
//! with `x` standing for `scrutinee.Some_0` in `body`. A scrutinee that is
//! not a name is evaluated once, into a local before the statement.
//!
//! Each variant's fields have their own place in the struct; overlaying them
//! in one region, as the proposal lays a sum type out in hardware, is later
//! work.

use crate::diag::{codes, Diagnostic, DiagnosticSink, SourceMap};
use crate::syntax::ast::*;
use crate::syntax::item_names::{module_name, ItemNames};
use crate::syntax::lang_names::LangNames;
use crate::syntax::pretty::type_str;
use crate::syntax::walk;
use std::collections::{HashMap, HashSet};

/// A sum type's variants: each one's name and its fields (struct-field
/// names, or `0`, `1`, .. by position), with their types.
/// A variant: its name, its fields with their types, and whether they are
/// named (`Write { addr: .. }`) rather than positional.
type Variant = (String, Vec<(String, Type)>, bool);

#[derive(Clone)]
struct Sum {
    variants: Vec<Variant>,
    /// Its type parameters.
    params: Vec<String>,
    /// The declaring module, whose tag enum another module's `match`
    /// imports.
    module: String,
}

impl Asked {
    fn clone_names(&self) -> Asked {
        Asked {
            tests: Vec::new(),
            reads: self.reads.clone(),
            types: self.types.clone(),
        }
    }
}

impl Sum {
    fn variant(&self, name: &str) -> Option<&Variant> {
        self.variants.iter().find(|(variant, ..)| variant == name)
    }
}

/// What one pattern asks of a value.
#[derive(Default)]
struct Asked {
    /// Each test: its place, the read, and the pattern there.
    tests: Vec<(String, Expr, Pattern)>,
    /// What each name reads.
    reads: HashMap<String, Expr>,
    /// The written type of what each name reads, `None` where it depends on
    /// the type's arguments.
    types: HashMap<String, Option<String>>,
}

/// The variants written bare, as Rust's prelude has them: `Some(x)`,
/// `None`, `Ok(v)`, `Err(e)`, and the lang item each belongs to.
const BARE: &[(&str, &str)] = &[
    ("Some", "option"),
    ("None", "option"),
    ("Ok", "result"),
    ("Err", "result"),
];

/// The name of a sum type's tag enum.
pub fn tag_name(sum: &str) -> String {
    format!("{sum}__Tag")
}

/// The member holding a variant's field: a name as written, a position as
/// `v0`, `v1`, ...
fn member_name(field: &str) -> String {
    if field.parse::<usize>().is_ok() {
        format!("v{field}")
    } else {
        field.to_string()
    }
}

/// The struct holding one variant's fields: `Command__Write`.
fn variant_struct(sum: &str, variant: &str) -> String {
    format!("{sum}__{variant}")
}

/// `base.Variant.member`: one of a variant's fields, read at `span`; the
/// inner `base.Variant` at `inner`, as later stages key types by span.
fn field_read(
    base: &Expr,
    variant: &str,
    field: &str,
    span: crate::diag::Span,
    inner: crate::diag::Span,
) -> Expr {
    Expr::Field {
        base: Box::new(Expr::Field {
            base: Box::new(base.clone()),
            field: Ident {
                text: variant.to_string(),
                span: inner,
            },
            span: inner,
        }),
        field: Ident {
            text: member_name(field),
            span,
        },
        span,
    }
}

/// Lower every sum type in `modules`; see the module documentation.
pub fn lower(modules: &mut Vec<Module>, sources: &mut SourceMap, sink: &mut DiagnosticSink) {
    // By module and name: another module's enum of the same name, plain
    // or a sum type, is its own (#912).
    let mut sums: HashMap<(String, String), Sum> = HashMap::new();
    // An enum name, plain or a sum, means the module's own, else its
    // import; read before the sum types' enums are replaced below.
    let names = ItemNames::new(modules, |item| match item {
        Item::Enum(declaration) => Some(&declaration.name),
        _ => None,
    });
    let lang = LangNames::new(modules);
    for module in modules.iter() {
        for item in &module.items {
            let Item::Enum(declaration) = item else {
                continue;
            };
            if declaration
                .variants
                .iter()
                .all(|variant| variant.payload.is_none())
                && declaration.params.params.is_empty()
            {
                continue;
            }
            if !valid(declaration, sink) {
                continue;
            }
            let variants = declaration
                .variants
                .iter()
                .map(|variant| {
                    let (fields, named) = match &variant.payload {
                        None => (Vec::new(), false),
                        Some(VariantPayload::Tuple(types)) => (
                            types
                                .iter()
                                .enumerate()
                                .map(|(k, ty)| (k.to_string(), ty.clone()))
                                .collect(),
                            false,
                        ),
                        Some(VariantPayload::Struct(fields)) => (
                            fields
                                .iter()
                                .map(|(name, ty)| (name.text.clone(), ty.clone()))
                                .collect(),
                            true,
                        ),
                    };
                    (variant.name.text.clone(), fields, named)
                })
                .collect();
            sums.insert(
                (module_name(module), declaration.name.text.clone()),
                Sum {
                    variants,
                    params: (declaration.params.params.iter())
                        .map(|param| param.name.text.clone())
                        .collect(),
                    module: module_name(module),
                },
            );
        }
    }
    if sums.is_empty() {
        return;
    }
    let mut added = Vec::new();
    for module in modules.iter_mut() {
        let own = |name: &Ident| (module_name(module), name.text.clone());
        let declarations: Vec<EnumDecl> = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Enum(declaration) if sums.contains_key(&own(&declaration.name)) => {
                    Some(declaration.clone())
                }
                _ => None,
            })
            .collect();
        if declarations.is_empty() {
            continue;
        }
        // The module's own header: the generated items belong to it, as
        // its privacy and imports do.
        let header = format!(
            "module {};\n#![allow(incomplete_struct_literal)]\n",
            module_name(module)
        );
        let text: String = header
            + &declarations
                .iter()
                .map(|declaration| source(declaration, &sums[&own(&declaration.name)]))
                .collect::<String>();
        let file = sources.add(
            format!("<sum types of {}>", module_name(module)),
            text.clone(),
        );
        let mut generated = crate::syntax::parse_module(file, &text, sink);
        for item in &mut generated.items {
            if let Item::Enum(tag) = item {
                tag.sum_tag = declarations
                    .iter()
                    .any(|declaration| tag.name.text == tag_name(&declaration.name.text));
            }
        }
        added.push(generated);
        let name = module_name(module);
        module.items.retain(|item| {
            !matches!(item, Item::Enum(declaration)
                if sums.contains_key(&(name.clone(), declaration.name.text.clone())))
        });
    }
    // The generated items are a second file of each module, so they are its
    // own for privacy and imports.
    modules.extend(added);
    let mut lowering = Lowering {
        sums: &sums,
        names,
        lang,
        sink,
        next: 0,
        module: String::new(),
        imports: Vec::new(),
        callee: None,
    };
    for module in modules.iter_mut() {
        lowering.module = module_name(module);
        for item in &mut module.items {
            lowering.item(item);
        }
    }
    // A `match` on another module's sum type names its tag enum, which only
    // the sum type's module declares: import it where it is matched. (Core's
    // `Option__Tag` and `Result__Tag` are in the prelude.)
    let mut imports = lowering.imports;
    imports.sort();
    imports.dedup();
    for (at, from, tag) in imports {
        let Some(module) = modules.iter_mut().find(|module| module_name(module) == at) else {
            continue;
        };
        let span = module.path.span;
        let ident = |text: &str| Ident {
            text: text.to_string(),
            span,
        };
        module.items.push(Item::Using(Using {
            is_pub: false,
            kind: UsingKind::Import {
                base: Path {
                    segments: from.split("::").map(ident).collect(),
                    span,
                },
                names: vec![ImportName {
                    via: Vec::new(),
                    name: ident(&tag),
                    local: None,
                    glob: false,
                    expanded: true,
                }],
            },
            span,
        }));
    }
}

/// A sum type's variants are names: a character variant or an explicit
/// discriminant makes it a value enum, which carries no data.
fn valid(declaration: &EnumDecl, sink: &mut DiagnosticSink) -> bool {
    let mut ok = true;
    for variant in &declaration.variants {
        if variant.value.is_some() || variant.name.text.starts_with('\'') {
            sink.emit(
                Diagnostic::error(format!(
                    "`{}` carries data, so its variants are names without discriminants",
                    declaration.name.text
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(variant.span)
                .help(
                    "a character variant or an explicit `= value` belongs to a value enum, \
                     which carries no payload",
                ),
            );
            ok = false;
        }
    }
    if declaration.repr.is_some() {
        sink.emit(
            Diagnostic::error(format!(
                "`{}` carries data, so it has no base or representation type",
                declaration.name.text
            ))
            .with_code(codes::TYPE_MISMATCH)
            .at(declaration.name.span),
        );
        ok = false;
    }
    ok
}

/// The items a sum type becomes, as source.
fn source(declaration: &EnumDecl, sum: &Sum) -> String {
    let name = &declaration.name.text;
    let tag = tag_name(name);
    let visibility = if declaration.is_pub { "pub " } else { "" };
    let params = &declaration.params.params;
    let binder = if params.is_empty() {
        String::new()
    } else {
        format!(
            "<{}>",
            params
                .iter()
                .map(|param| match &param.bound {
                    Some(bound) => format!("{}: {}", param.name.text, type_str(bound)),
                    None => param.name.text.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let applied = if params.is_empty() {
        name.clone()
    } else {
        format!(
            "{name}<{}>",
            params
                .iter()
                .map(|param| param.name.text.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut out = String::new();
    let variant_names: Vec<&str> = sum
        .variants
        .iter()
        .map(|(variant, ..)| variant.as_str())
        .collect();
    out += &format!(
        "{visibility}enum {tag} {{ {} }}\n",
        variant_names.join(", ")
    );
    // Each variant with fields is a struct of them, over the parameters
    // its fields name: the sum type holds the tag and one of these per
    // variant, which lowering overlays (one region, the widest variant's).
    let mentions = |ty: &Type, param: &str| {
        type_str(ty)
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| word == param)
    };
    let mut fields = vec![format!("pub tag: {tag}")];
    let mut built = Vec::new();
    for (variant, variant_fields, _) in &sum.variants {
        if variant_fields.is_empty() {
            built.push(None);
            continue;
        }
        let own: Vec<&str> = params
            .iter()
            .map(|param| param.name.text.as_str())
            .filter(|param| variant_fields.iter().any(|(_, ty)| mentions(ty, param)))
            .collect();
        let own_binder = params
            .iter()
            .filter(|param| own.contains(&param.name.text.as_str()))
            .map(|param| match &param.bound {
                Some(bound) => format!("{}: {}", param.name.text, type_str(bound)),
                None => param.name.text.clone(),
            })
            .collect::<Vec<_>>();
        let struct_name = variant_struct(name, variant);
        let (binder_text, applied_text) = if own.is_empty() {
            (String::new(), struct_name.clone())
        } else {
            (
                format!("<{}>", own_binder.join(", ")),
                format!("{struct_name}<{}>", own.join(", ")),
            )
        };
        let members: Vec<String> = variant_fields
            .iter()
            .map(|(field, ty)| format!("pub {}: {}", member_name(field), type_str(ty)))
            .collect();
        out += &format!(
            "{visibility}struct {struct_name}{binder_text} {{ {} }}\n",
            members.join(", ")
        );
        fields.push(format!("pub {variant}: {applied_text}"));
        built.push(Some(applied_text));
    }
    out += &format!(
        "{visibility}struct {name}{binder} {{ {} }}\n",
        fields.join(", ")
    );
    out += &format!("impl{binder} {applied} {{\n");
    for ((variant, variant_fields, _), held) in sum.variants.iter().zip(&built) {
        let parameters: Vec<String> = variant_fields
            .iter()
            .enumerate()
            .map(|(k, (_, ty))| format!("v{k}: {}", type_str(ty)))
            .collect();
        let mut sets = vec![format!(".tag = {tag}::{variant}")];
        if let Some(held) = held {
            let members: Vec<String> = variant_fields
                .iter()
                .enumerate()
                .map(|(k, (field, _))| format!(".{} = v{k}", member_name(field)))
                .collect();
            sets.push(format!(".{variant} = {held} {{ {} }}", members.join(", ")));
        }
        out += &format!(
            "    pub static fn {variant}({}) -> {applied} {{ return {applied} {{ {} }}; }}\n",
            parameters.join(", "),
            sets.join(", ")
        );
    }
    out += "}\n";
    out
}

struct Lowering<'a> {
    sums: &'a HashMap<(String, String), Sum>,
    names: ItemNames,
    lang: LangNames,
    sink: &'a mut DiagnosticSink,
    next: usize,
    /// The module being lowered.
    module: String,
    /// Tag imports a `match` needs: (where, from module, tag enum).
    imports: Vec<(String, String, String)>,
    /// The name of the call being walked, which is no value of its own.
    callee: Option<crate::diag::Span>,
}

/// A span of its own for a node synthesized at a `match`: inside its
/// `match` keyword, where no other expression starts. Later stages key types
/// by span, and the scrutinee, its local and its `.tag` read sharing one
/// collided. Kept in the user's file, as privacy reads a span's module.
fn within_keyword(at: crate::diag::Span, length: u32) -> crate::diag::Span {
    crate::diag::Span {
        end: at.start + length,
        ..at
    }
}

impl Lowering<'_> {
    fn item(&mut self, item: &mut Item) {
        match item {
            Item::Fn(function) => {
                if let Some(body) = &mut function.body {
                    self.block(body);
                }
            }
            Item::Impl(implementation) => {
                self.impl_items(&mut implementation.items);
            }
            Item::Const(constant) => self.constant(&mut constant.value),
            _ => {}
        }
        let target = match &*item {
            Item::Impl(implementation) => {
                let mut ty = &implementation.target;
                while let Type::Generic { base, .. } | Type::Indexed { base, .. } = ty {
                    ty = base;
                }
                match ty {
                    Type::Path(path) => Some(path),
                    _ => None,
                }
            }
            _ => None,
        }
        .cloned();
        // Sum constructors lower before resolution; leave other Self reads
        // untouched so their instantiated shape is preserved.
        walk::walk_item(item, &mut |e| {
            if let (Some(target), Expr::Path(path)) = (&target, &mut *e) {
                if path.segments.len() == 2
                    && path.segments[0].text == "Self"
                    && self
                        .find(&target.segments)
                        .is_some_and(|sum| sum.variant(&path.segments[1].text).is_some())
                {
                    let at = path.segments[0].span;
                    path.segments.splice(
                        ..1,
                        target.segments.iter().cloned().map(|mut name| {
                            name.span = at;
                            name
                        }),
                    );
                }
            }
            !self.construct(e)
        });
    }

    fn impl_items(&mut self, items: &mut Vec<ImplItem>) {
        let mut out = Vec::with_capacity(items.len());
        for mut member in items.drain(..) {
            match &mut member {
                ImplItem::Fn(function) => {
                    if let Some(body) = &mut function.body {
                        self.block(body);
                    }
                    out.push(member);
                }
                ImplItem::Process(process) => {
                    self.block(&mut process.body);
                    out.push(member);
                }
                ImplItem::Stmt(statement) => {
                    let span = crate::syntax::ast::stmt_span(statement);
                    let mut stmts = vec![statement.clone()];
                    self.statements(&mut stmts);
                    if stmts.len() == 1 {
                        out.push(ImplItem::Stmt(stmts.remove(0)));
                    } else {
                        out.push(ImplItem::Process(ProcessDecl {
                            label: None,
                            body: Block { stmts, span },
                            span,
                        }));
                    }
                }
                ImplItem::Block(block) => {
                    self.impl_items(&mut block.items);
                    out.push(member);
                }
                ImplItem::Const(constant) => {
                    self.constant(&mut constant.value);
                    out.push(member);
                }
                _ => out.push(member),
            }
        }
        *items = out;
    }

    /// The matches in a constant's value, each over a name or a field: a
    /// constant has no place before it for the local another one needs.
    fn constant(&mut self, value: &mut Expr) {
        walk::walk_expr(value, &mut |e| {
            if let Expr::Match {
                scrutinee,
                arms,
                span,
            } = e
            {
                if matches!(scrutinee.as_ref(), Expr::Path(_) | Expr::Field { .. }) {
                    self.lower_match(*span, scrutinee, arms, &mut Vec::new(), false);
                }
            }
            true
        });
    }

    fn block(&mut self, block: &mut Block) {
        self.statements(&mut block.stmts);
    }

    /// Each statement's nested blocks first, then its matches over sum
    /// types, with any scrutinee local inserted before it.
    fn statements(&mut self, stmts: &mut Vec<Stmt>) {
        let mut out = Vec::with_capacity(stmts.len());
        for mut statement in stmts.drain(..) {
            match &mut statement {
                Stmt::If(statement) => self.if_stmt(statement),
                Stmt::Match(statement) => {
                    for arm in &mut statement.arms {
                        self.block(&mut arm.body);
                    }
                }
                Stmt::For { body, .. } | Stmt::While { body, .. } => self.block(body),
                Stmt::Process(process) => self.block(&mut process.body),
                _ => {}
            }
            let mut before = Vec::new();
            if let Stmt::Match(statement) = &mut statement {
                self.check_bindings(&statement.arms);
                self.lower_match(
                    statement.span,
                    &mut statement.scrutinee,
                    &mut statement.arms,
                    &mut before,
                    true,
                );
            }
            // Match expressions inside the statement.
            let mut pending: Vec<Stmt> = Vec::new();
            {
                let lowering = &mut *self;
                walk::walk_stmt(&mut statement, &mut |e| {
                    if let Expr::Match {
                        scrutinee,
                        arms,
                        span,
                    } = e
                    {
                        lowering.check_bindings(arms);
                        lowering.lower_match(*span, scrutinee, arms, &mut pending, false);
                    }
                    true
                });
            }
            before.extend(pending);
            out.extend(before);
            out.push(statement);
        }
        *stmts = out;
    }

    fn if_stmt(&mut self, statement: &mut IfStmt) {
        self.block(&mut statement.then);
        match statement.else_.as_deref_mut() {
            Some(ElseBranch::Block(block)) => self.block(block),
            Some(ElseBranch::If(nested)) => self.if_stmt(nested),
            None => {}
        }
    }

    /// The sum type a module's `ty` names: one its path prefix names, else
    /// the enum the name means there ([`ItemNames`]), if a sum type.
    fn find(&self, ty: &[Ident]) -> Option<&Sum> {
        self.sums.get(&self.names.resolve_path(&self.module, ty)?)
    }

    /// The sum type a path's variant belongs to: `Option::Some`, with any
    /// module prefix before the type.
    fn sum_of<'p>(&self, path: &'p Path) -> Option<(&Sum, String, &'p str)> {
        let variant = path.segments.last()?.text.as_str();
        let path = self.qualified(path);
        let (_, ty) = path.segments.split_last()?;
        let sum = self.find(ty)?;
        sum.variant(variant)?;
        Some((sum, ty.last()?.text.clone(), variant))
    }

    /// `path`, with a bare prelude variant qualified by its type (`Some` is
    /// `Option::Some`).
    fn qualified(&self, path: &Path) -> Path {
        let [variant] = path.segments.as_slice() else {
            return path.clone();
        };
        let Some(ty) = (BARE.iter())
            .find(|(name, _)| *name == variant.text)
            .and_then(|(_, role)| self.lang.path(&self.module, role))
        else {
            return path.clone();
        };
        // The inserted type takes an empty span before the variant: resolution
        // is recorded by span, and sharing the variant's made `Some` resolve
        // as the type.
        let span = crate::diag::Span {
            end: variant.span.start,
            ..variant.span
        };
        Path {
            segments: (ty.into_iter())
                .map(|text| Ident { text, span })
                .chain([variant.clone()])
                .collect(),
            span: path.span,
        }
    }

    /// `Option::Some` (or a bare `Some`) as the tag's `Option__Tag::Some`. A
    /// pattern names its enum by type, so the tag must be in scope: core's
    /// prelude has `Option__Tag` and `Result__Tag`.
    fn tag_path(&self, path: &Path) -> Path {
        let mut path = self.qualified(path);
        let at = path.segments.len() - 2;
        path.segments[at].text = tag_name(&path.segments[at].text);
        path
    }

    /// `Option::None` is `Option::None()`; `Command::Write { .addr = a,
    /// .data = d }` is `Command::Write(a, d)`. Whether `e` was rewritten:
    /// the walk does not descend into the call it became.
    fn construct(&mut self, e: &mut Expr) -> bool {
        match e {
            // `Some(3)`: the type's constructor, `Option::Some(3)`.
            Expr::Call { callee, args, .. } => {
                let Expr::Path(path) = callee.as_mut() else {
                    return false;
                };
                if path.segments.len() == 1 && self.sum_of(path).is_some() {
                    *path = self.qualified(path);
                }
                self.callee = Some(path.span);
                // `S::B(3)` of a variant that carries nothing.
                let unit = self.sum_of(path).is_some_and(|(sum, _, variant)| {
                    (sum.variant(variant)).is_some_and(|(_, fields, _)| fields.is_empty())
                });
                if unit && !args.is_empty() {
                    self.sink.emit(
                        Diagnostic::error(format!(
                            "`{}` carries no value",
                            path.segments.last().map_or("", |name| &name.text)
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(path.span)
                        .help("write the variant alone"),
                    );
                    args.clear();
                }
                false
            }
            // `Option<integer>::None`: the parser reads a name after an
            // applied type as an attribute, and here it is a variant (#946).
            Expr::SysAttr { base, attr, span } => {
                let Expr::Call {
                    callee,
                    type_args,
                    qualifier: None,
                    args,
                    bang: false,
                    ..
                } = base.as_ref()
                else {
                    return false;
                };
                let (Expr::Path(of), true, false) =
                    (callee.as_ref(), args.is_empty(), type_args.is_empty())
                else {
                    return false;
                };
                let mut path = of.clone();
                path.segments.push(attr.clone());
                path.span = *span;
                let unit = self.sum_of(&path).is_some_and(|(sum, _, variant)| {
                    (sum.variant(variant)).is_some_and(|(_, fields, _)| fields.is_empty())
                });
                if !unit {
                    return false;
                }
                let applied = Type::Generic {
                    base: Box::new(Type::Path(of.clone())),
                    args: type_args.clone(),
                    span: of.span,
                };
                *e = Expr::Call {
                    callee: Box::new(Expr::Path(path)),
                    type_args: Vec::new(),
                    qualifier: Some(Box::new(applied)),
                    args: Vec::new(),
                    bang: false,
                    span: *span,
                };
                true
            }
            // One that carries data too: its constructor says what it takes.
            Expr::Path(path) if self.callee != Some(path.span) && self.sum_of(path).is_some() => {
                let span = path.span;
                *e = Expr::Call {
                    callee: Box::new(Expr::Path(self.qualified(path))),
                    type_args: Vec::new(),
                    qualifier: None,
                    args: Vec::new(),
                    bang: false,
                    span,
                };
                true
            }
            Expr::Construct {
                ty: Some(Type::Path(path)),
                args,
                spread: None,
                span,
            } => {
                let Some((sum, _, variant)) = self.sum_of(path) else {
                    return false;
                };
                let Some((_, fields, true)) = sum.variant(variant).cloned() else {
                    return false;
                };
                for arg in args.iter() {
                    if let Some(name) = &arg.field {
                        if !fields.iter().any(|(field, _)| field == &name.text) {
                            self.sink.emit(
                                Diagnostic::error(format!(
                                    "`{variant}` has no field `{}`",
                                    name.text
                                ))
                                .with_code(codes::TYPE_MISMATCH)
                                .at(arg.span),
                            );
                            return true;
                        }
                    }
                }
                let mut values = Vec::new();
                for (field, _) in &fields {
                    match args
                        .iter()
                        .find(|arg| arg.field.as_ref().is_some_and(|name| &name.text == field))
                    {
                        Some(arg) => values.extend(arg.value.clone()),
                        None => {
                            self.sink.emit(
                                Diagnostic::error(format!(
                                    "`{}` needs its field `{field}`",
                                    variant
                                ))
                                .with_code(codes::TYPE_MISMATCH)
                                .at(*span),
                            );
                            return true;
                        }
                    }
                }
                let span = *span;
                self.callee = Some(path.span);
                *e = Expr::Call {
                    callee: Box::new(Expr::Path(path.clone())),
                    type_args: Vec::new(),
                    qualifier: None,
                    args: values,
                    bang: false,
                    span,
                };
                // Its values may be constructors too.
                false
            }
            _ => false,
        }
    }

    /// A `match` whose arms name a sum type's variants: match the tag, and
    /// let each variant pattern's names read its fields.
    fn lower_match(
        &mut self,
        at: crate::diag::Span,
        scrutinee: &mut Expr,
        arms: &mut Vec<MatchArm>,
        before: &mut Vec<Stmt>,
        statement: bool,
    ) {
        let in_tuple = |arm: &MatchArm| match &arm.pattern {
            Pattern::Or { alts, .. } => alts.iter().any(|alt| self.is_tuple_of_variants(alt)),
            pattern => self.is_tuple_of_variants(pattern),
        };
        if arms.iter().any(in_tuple) {
            self.lower_tuple_match(at, scrutinee, arms, before, statement);
            return;
        }
        let over_sum = arms.iter().any(|arm| self.names_variant(&arm.pattern));
        if !over_sum {
            return;
        }
        let base = self.read_once(scrutinee, within_keyword(at, 1), before);
        let tag = within_keyword(at, 2);
        *scrutinee = Expr::Field {
            base: Box::new(base.clone()),
            field: Ident {
                text: "tag".to_string(),
                span: tag,
            },
            span: tag,
        };
        // `A(x) | B(x)`: each reads its own field, so each is an arm.
        let binding = |arm: &MatchArm| {
            matches!(&arm.pattern, Pattern::Or { alts, .. }
                if alts.iter().any(|alt| !bound_names(alt).is_empty()))
        };
        if arms.iter().any(binding) {
            let errors = self.sink.error_count();
            let mut spans = 2;
            let mut fresh = || {
                spans += 1;
                within_keyword(at, spans)
            };
            for arm in arms.iter().filter(|arm| binding(arm)) {
                let mut first = None;
                for pattern in self.alternatives(&arm.pattern) {
                    let mut asked = Asked::default();
                    self.tests(
                        &pattern,
                        &base,
                        String::new(),
                        false,
                        &mut fresh,
                        &mut asked,
                    );
                    if self.sink.error_count() != errors {
                        return;
                    }
                    self.same_types(
                        &asked,
                        first.get_or_insert_with(|| asked.clone_names()),
                        before,
                    );
                }
            }
        }
        if (arms.iter()).any(|arm| nests(&arm.pattern) || binding(arm)) {
            *arms = self.nested_arms(at, &base, std::mem::take(arms), statement);
            return;
        }
        for arm in arms {
            let mut bindings: HashMap<String, Expr> = HashMap::new();
            arm.pattern = self.tag_pattern(&arm.pattern, &base, &mut bindings);
            if !bindings.is_empty() {
                self.bind_and_substitute(&mut arm.body, bindings, statement);
            }
        }
    }

    /// `scrutinee` as a place to read more than once: a name or field is one
    /// where it is; anything else is evaluated before, into a local read at
    /// `read`.
    fn read_once(
        &mut self,
        scrutinee: &Expr,
        read: crate::diag::Span,
        before: &mut Vec<Stmt>,
    ) -> Expr {
        if matches!(scrutinee, Expr::Path(_) | Expr::Field { .. }) {
            return scrutinee.clone();
        }
        // Declared in the scrutinee's own file and place (a declaration is no
        // expression, so it keys no type); only reads are fresh.
        let declared = crate::syntax::ast::expr_span(scrutinee);
        self.next += 1;
        let name = Ident {
            text: format!("payload__match_{}", self.next),
            span: declared,
        };
        before.push(Stmt::Let(LetDecl {
            attrs: Vec::new(),
            name: name.clone(),
            ty: None,
            value: Some(scrutinee.clone()),
            span: declared,
            is_static: false,
        }));
        Expr::Path(Path {
            segments: vec![Ident {
                text: name.text,
                span: read,
            }],
            span: read,
        })
    }

    fn is_tuple_of_variants(&self, pattern: &Pattern) -> bool {
        matches!(pattern, Pattern::Tuple { elems, .. }
            if elems.iter().any(|elem| self.holds_variant(elem)))
    }

    /// Whether a variant of a sum type is anywhere in `pattern`.
    fn holds_variant(&self, pattern: &Pattern) -> bool {
        match pattern {
            Pattern::Tuple { elems, .. } => elems.iter().any(|elem| self.holds_variant(elem)),
            Pattern::Or { alts, .. } => alts.iter().any(|alt| self.holds_variant(alt)),
            pattern => self.names_variant(pattern),
        }
    }

    /// `match (a, b) { (Some(x), None) => .. }`: a tuple of what the arms
    /// test, each variant's tag and the fields under it, with `_` where an arm
    /// tests nothing. A field of a variant that is not there is read and its
    /// answer not used: the tag beside it does not match.
    fn lower_tuple_match(
        &mut self,
        at: crate::diag::Span,
        scrutinee: &mut Expr,
        arms: &mut Vec<MatchArm>,
        before: &mut Vec<Stmt>,
        statement: bool,
    ) {
        let mut spans = 1;
        let mut fresh = || {
            spans += 1;
            within_keyword(at, spans)
        };
        // The values matched, each evaluated once and in order.
        let positions: Vec<Expr> = match &*scrutinee {
            Expr::Tuple { elems, .. } => (elems.iter())
                .map(|elem| self.read_once(elem, fresh(), before))
                .collect(),
            whole => {
                let whole = self.read_once(whole, fresh(), before);
                let count = (arms.iter()).find_map(|arm| match &arm.pattern {
                    Pattern::Tuple { elems, .. } => Some(elems.len()),
                    Pattern::Or { alts, .. } => alts.iter().find_map(|alt| match alt {
                        Pattern::Tuple { elems, .. } => Some(elems.len()),
                        _ => None,
                    }),
                    _ => None,
                });
                (0..count.unwrap_or_default())
                    .map(|position| position_read(&whole, position, fresh()))
                    .collect()
            }
        };
        let mut columns: Vec<(String, Expr)> = Vec::new();
        let mut rows = Vec::new();
        for arm in std::mem::take(arms) {
            let mut first = None;
            for pattern in self.alternatives(&arm.pattern) {
                let mut asked = Asked::default();
                match &pattern {
                    Pattern::Wildcard => {}
                    Pattern::Tuple { elems, .. } if elems.len() == positions.len() => {
                        for (position, (elem, read)) in elems.iter().zip(&positions).enumerate() {
                            let key = position.to_string();
                            self.tests(elem, read, key, false, &mut fresh, &mut asked);
                        }
                    }
                    other => {
                        let (found, span) = match other {
                            Pattern::Tuple { elems, span } => {
                                (format!("{} positions", elems.len()), *span)
                            }
                            other => ("one value".to_string(), pattern_span(other).unwrap_or(at)),
                        };
                        self.sink.emit(
                            Diagnostic::error(format!(
                                "this pattern has {found}, but the matched tuple has {}",
                                positions.len()
                            ))
                            .with_code(codes::TYPE_MISMATCH)
                            .at(span),
                        );
                        continue;
                    }
                }
                self.same_types(
                    &asked,
                    first.get_or_insert_with(|| asked.clone_names()),
                    before,
                );
                let Asked { tests, reads, .. } = asked;
                for (key, read, _) in &tests {
                    if !columns.iter().any(|(column, _)| column == key) {
                        columns.push((key.clone(), read.clone()));
                    }
                }
                let mut body = arm.body.clone();
                if !reads.is_empty() {
                    self.bind_and_substitute(&mut body, reads, statement);
                }
                rows.push((tests, body, arm.span));
            }
        }
        *arms = (rows.into_iter())
            .map(|(tests, body, span)| {
                let mut elems: Vec<Pattern> = (columns.iter())
                    .map(|(column, _)| {
                        let test = tests.iter().find(|(key, ..)| key == column);
                        test.map_or(Pattern::Wildcard, |(_, _, pattern)| pattern.clone())
                    })
                    .collect();
                MatchArm {
                    pattern: match elems.len() {
                        _ if tests.is_empty() => Pattern::Wildcard,
                        1 => elems.remove(0),
                        _ => Pattern::Tuple { elems, span },
                    },
                    body,
                    span,
                }
            })
            .collect();
        let mut reads: Vec<Expr> = columns.into_iter().map(|(_, read)| read).collect();
        *scrutinee = match reads.len() {
            1 => reads.remove(0),
            _ => Expr::Tuple {
                elems: reads,
                span: fresh(),
            },
        };
    }

    /// A name that two alternatives bind has one type. Where the written types
    /// do not tell (`(Some(x), None) | (None, Some(x))`), an unused `if` of
    /// the two reads has the checker compare them.
    fn same_types(&mut self, asked: &Asked, first: &Asked, before: &mut Vec<Stmt>) {
        let mut names: Vec<&String> = asked.reads.keys().collect();
        names.sort();
        for name in names {
            let (Some(read), Some(other)) = (asked.reads.get(name), first.reads.get(name)) else {
                continue;
            };
            let at = expr_span(read);
            if at == expr_span(other) {
                continue;
            }
            let written = [asked, first].map(|it| it.types.get(name).cloned().flatten());
            if let [Some(this), Some(that)] = &written {
                if this != that {
                    self.sink.emit(
                        Diagnostic::error(format!(
                            "`{name}` is `{this}` in this alternative and `{that}` in another"
                        ))
                        .with_code(codes::TYPE_MISMATCH)
                        .at(at)
                        .label(expr_span(other), format!("`{that}` here"))
                        .help("write an arm for each"),
                    );
                }
                continue;
            }
            self.next += 1;
            before.push(Stmt::Let(LetDecl {
                attrs: Vec::new(),
                name: Ident {
                    text: format!("payload__match_{}", self.next),
                    span: at,
                },
                ty: None,
                value: Some(Expr::IfExpr {
                    cond: Box::new(Expr::Path(Path::boolean_literal("true".to_string(), at))),
                    then: Box::new(other.clone()),
                    els: Box::new(read.clone()),
                    span: at,
                }),
                span: at,
                is_static: false,
            }));
        }
    }

    /// What `pattern` tests of the value at `read`, as `(place, read, test)`,
    /// and what its names read. A name binds only inside a variant.
    fn tests(
        &mut self,
        pattern: &Pattern,
        read: &Expr,
        key: String,
        inside: bool,
        fresh: &mut dyn FnMut() -> crate::diag::Span,
        found: &mut Asked,
    ) {
        match pattern {
            Pattern::Wildcard => {}
            Pattern::Variant { path, .. } | Pattern::Path(path) if self.sum_of(path).is_some() => {
                let tag = fresh();
                let tag = Expr::Field {
                    base: Box::new(read.clone()),
                    field: Ident {
                        text: "tag".to_string(),
                        span: tag,
                    },
                    span: tag,
                };
                self.import_tag(path);
                let test = Pattern::Path(self.tag_path(path));
                found.tests.push((format!("{key}.tag"), tag, test));
                let Pattern::Variant { fields, span, .. } = pattern else {
                    return;
                };
                let Some((sum, _, variant)) = self.sum_of(path) else {
                    return;
                };
                let variant = variant.to_string();
                let params = sum.params.clone();
                let declared = (sum.variant(&variant).cloned())
                    .map(|(_, fields, _)| fields)
                    .unwrap_or_default();
                for (field, pattern) in self.given_fields(&variant, &declared, fields, *span) {
                    let Some(field) = field else {
                        if let Some(name) = bound_name(pattern) {
                            found.reads.insert(name.text.clone(), read.clone());
                        }
                        continue;
                    };
                    let at = match bound_name(pattern) {
                        Some(name) => name.span,
                        None => fresh(),
                    };
                    if let Some(name) = bound_name(pattern) {
                        let ty = declared.iter().find(|(declared, _)| *declared == field);
                        let written = ty.map(|(_, ty)| type_str(ty)).filter(|written| {
                            !(written.split(|c: char| !c.is_alphanumeric() && c != '_'))
                                .any(|word| params.iter().any(|param| param == word))
                        });
                        found.types.insert(name.text.clone(), written);
                    }
                    let value = field_read(read, &variant, &field, at, fresh());
                    let key = format!("{key}.{variant}.{field}");
                    self.tests(pattern, &value, key, true, fresh, found);
                }
            }
            pattern if inside && bound_name(pattern).is_some() => {
                let name = bound_name(pattern).map(|name| name.text.clone());
                found.reads.insert(name.unwrap_or_default(), read.clone());
            }
            Pattern::Tuple { elems, .. } if inside || self.holds_variant(pattern) => {
                for (position, elem) in elems.iter().enumerate() {
                    let at = match bound_name(elem) {
                        Some(name) => name.span,
                        None => fresh(),
                    };
                    let value = position_read(read, position, at);
                    self.tests(
                        elem,
                        &value,
                        format!("{key}.{position}"),
                        inside,
                        fresh,
                        found,
                    );
                }
            }
            pattern => found.tests.push((key, read.clone(), pattern.clone())),
        }
    }

    /// `pattern` without an `|` around a variant or a name: one pattern for
    /// each way through them.
    fn alternatives(&self, pattern: &Pattern) -> Vec<Pattern> {
        let product = |elems: &[Pattern]| {
            let mut rows: Vec<Vec<Pattern>> = vec![Vec::new()];
            for elem in elems {
                let ways = self.alternatives(elem);
                rows = (rows.iter())
                    .flat_map(|row| {
                        (ways.iter()).map(|way| {
                            let mut row = row.clone();
                            row.push(way.clone());
                            row
                        })
                    })
                    .collect();
            }
            rows
        };
        match pattern {
            Pattern::Or { alts, .. } if self.holds_variant(pattern) => {
                alts.iter().flat_map(|alt| self.alternatives(alt)).collect()
            }
            Pattern::Or { alts, .. } if alts.iter().any(|alt| !bound_names(alt).is_empty()) => {
                alts.iter().flat_map(|alt| self.alternatives(alt)).collect()
            }
            Pattern::Tuple { elems, span } => (product(elems).into_iter())
                .map(|elems| Pattern::Tuple { elems, span: *span })
                .collect(),
            Pattern::Variant { path, fields, span } => {
                let (names, elems): (Vec<_>, Vec<_>) = match fields {
                    VariantPatterns::Tuple(elems) => (Vec::new(), elems.clone()),
                    VariantPatterns::Struct { fields, .. } => fields.iter().cloned().unzip(),
                };
                (product(&elems).into_iter())
                    .map(|elems| Pattern::Variant {
                        path: path.clone(),
                        fields: match fields {
                            VariantPatterns::Tuple(_) => VariantPatterns::Tuple(elems),
                            VariantPatterns::Struct { rest, .. } => VariantPatterns::Struct {
                                fields: names.iter().cloned().zip(elems).collect(),
                                rest: *rest,
                            },
                        },
                        span: *span,
                    })
                    .collect()
            }
            pattern => vec![pattern.clone()],
        }
    }

    /// Each pattern a variant pattern gives with the field it is for, `None`
    /// for one too many, reported with the other mistakes of the list.
    fn given_fields<'p>(
        &mut self,
        variant: &str,
        declared: &[(String, Type)],
        fields: &'p VariantPatterns,
        span: crate::diag::Span,
    ) -> Vec<(Option<String>, &'p Pattern)> {
        let mut report = |code, message: String, help: Option<String>| {
            let mut error = Diagnostic::error(message).with_code(code).at(span);
            if let Some(help) = help {
                error = error.help(help);
            }
            self.sink.emit(error);
        };
        match fields {
            VariantPatterns::Tuple(elems) => {
                if elems.len() != declared.len() {
                    let message = format!(
                        "`{variant}` carries {} value(s), not {}",
                        declared.len(),
                        elems.len()
                    );
                    report(codes::TYPE_MISMATCH, message, None);
                }
                (elems.iter().enumerate())
                    .map(|(at, elem)| (declared.get(at).map(|(field, _)| field.clone()), elem))
                    .collect()
            }
            VariantPatterns::Struct { fields, rest } => {
                let missing: Vec<String> = (declared.iter())
                    .filter(|(field, _)| !fields.iter().any(|(name, _)| &name.text == field))
                    .map(|(field, _)| format!("`{field}`"))
                    .collect();
                if !rest && !missing.is_empty() {
                    let message = format!(
                        "this pattern of `{variant}` leaves out {}",
                        missing.join(", ")
                    );
                    let help = "name every field, or end the pattern with `..`".to_string();
                    report(codes::TYPE_MISMATCH, message, Some(help));
                }
                (fields.iter())
                    .map(|(name, elem)| {
                        let known = declared.iter().any(|(field, _)| field == &name.text);
                        if !known {
                            let message = format!("`{variant}` has no field `{}`", name.text);
                            report(codes::UNKNOWN_NAME, message, None);
                        }
                        (known.then(|| name.text.clone()), elem)
                    })
                    .collect()
            }
        }
    }

    /// The names of each arm: one twice, or not in every alternative of an
    /// `|`, has no one value.
    fn check_bindings(&mut self, arms: &[MatchArm]) {
        for arm in arms {
            self.check_alternatives(&arm.pattern);
            let mut seen: HashMap<&str, crate::diag::Span> = HashMap::new();
            for name in bound_names(&arm.pattern) {
                let Some(first) = seen.insert(&name.text, name.span) else {
                    continue;
                };
                self.sink.emit(
                    Diagnostic::error(format!("`{}` is bound twice in this pattern", name.text))
                        .with_code(codes::DUPLICATE_ITEM)
                        .at(name.span)
                        .label(first, "bound here already")
                        .help("give one of them another name, or `_`"),
                );
            }
        }
    }

    fn check_alternatives(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Or { alts, .. } => {
                let names: Vec<Vec<&Ident>> = alts.iter().map(bound_names).collect();
                let mut said: HashSet<&str> = HashSet::new();
                for name in names.iter().flatten() {
                    let everywhere =
                        (names.iter()).all(|names| names.iter().any(|it| it.text == name.text));
                    if everywhere || !said.insert(&name.text) {
                        continue;
                    }
                    self.sink.emit(
                        Diagnostic::error(format!(
                            "`{}` is not bound in every alternative of this pattern",
                            name.text
                        ))
                        .with_code(codes::INVALID_PATTERN)
                        .at(name.span)
                        .help("bind it in each, or write an arm for each"),
                    );
                }
                alts.iter().for_each(|alt| self.check_alternatives(alt));
            }
            Pattern::Tuple { elems, .. } => {
                elems.iter().for_each(|elem| self.check_alternatives(elem));
            }
            Pattern::Variant { fields, .. } => {
                (field_patterns(fields).into_iter()).for_each(|it| self.check_alternatives(it));
            }
            _ => {}
        }
    }

    /// Arms with nested field patterns: one tag arm per variant, holding a
    /// `match` on that variant's fields whose arms are, in order, every arm
    /// that can match the variant (its own, and `_`). A name in a field
    /// binds it, as in a plain arm. `_` also covers the variants no arm
    /// names.
    fn nested_arms(
        &mut self,
        at: crate::diag::Span,
        base: &Expr,
        arms: Vec<MatchArm>,
        statement: bool,
    ) -> Vec<MatchArm> {
        // Expand `A | B => body` into separate arms so each alternative is
        // routed to its variant's inner match (#840).
        let mut expanded: Vec<MatchArm> = Vec::with_capacity(arms.len());
        for arm in arms {
            push_expanded_arm(arm, &mut expanded);
        }
        let arms = expanded;
        // Each variant an arm names, in order.
        let mut named: Vec<(Path, String)> = Vec::new();
        for arm in &arms {
            if let Pattern::Variant { path, .. } | Pattern::Path(path) = &arm.pattern {
                if let Some((_, _, variant)) = self.sum_of(path) {
                    if !named.iter().any(|(_, seen)| seen == variant) {
                        named.push((path.clone(), variant.to_string()));
                    }
                }
            }
        }
        let mut lowered = Vec::new();
        for (path, variant) in &named {
            let Some((sum, ..)) = self.sum_of(path) else {
                continue;
            };
            let fields_of = (sum.variant(variant).cloned())
                .map(|(_, fields, _)| fields)
                .unwrap_or_default();
            let declared: Vec<String> = fields_of.iter().map(|(field, _)| field.clone()).collect();
            self.import_tag(path);
            let candidates: Vec<&MatchArm> = arms
                .iter()
                .filter(|arm| match &arm.pattern {
                    Pattern::Wildcard => true,
                    Pattern::Variant { path, .. } | Pattern::Path(path) => self
                        .sum_of(path)
                        .is_some_and(|(_, _, other)| other == variant),
                    _ => false,
                })
                .collect();
            // Unit variants have no payload fields: emit the matching arm body
            // directly instead of an invalid `match () { _ => ... }` (#840).
            if declared.is_empty() {
                if let Some(first) = candidates.first() {
                    lowered.push(MatchArm {
                        pattern: Pattern::Path(self.tag_path(path)),
                        body: first.body.clone(),
                        span: first.span,
                    });
                }
                continue;
            }
            // The fields' reads, one span each (inside the keyword, past the
            // tag's).
            let reads: Vec<Expr> = declared
                .iter()
                .enumerate()
                .map(|(k, field)| {
                    let k = u32::try_from(k).unwrap_or(0);
                    // Inside the keyword, where no other expression starts.
                    let inner = crate::diag::Span {
                        start: at.start + 1,
                        end: at.start + 2 + k,
                        ..at
                    };
                    field_read(base, variant, field, within_keyword(at, 3 + k), inner)
                })
                .collect();
            let mut inner_arms = Vec::new();
            for arm in candidates {
                // An arm that takes every value of the fields (names and
                // `_`) ends the variant's arms: later ones cannot be reached
                // for it, and the inner `match` would say so of the user's.
                let covered = inner_arms
                    .iter()
                    .any(|arm: &MatchArm| irrefutable(&arm.pattern));
                if covered {
                    break;
                }
                let mut bindings: HashMap<String, Expr> = HashMap::new();
                let mut positions: Vec<Pattern> = vec![Pattern::Wildcard; declared.len()];
                if let Pattern::Variant { fields, span, .. } = &arm.pattern {
                    for (field, pattern) in self.given_fields(variant, &fields_of, fields, *span) {
                        let index = field.and_then(|field| {
                            declared.iter().position(|declared| *declared == field)
                        });
                        let Some(index) = index else {
                            if let Some(name) = bound_name(pattern) {
                                bindings.insert(name.text.clone(), base.clone());
                            }
                            continue;
                        };
                        let Some(read) = reads.get(index) else {
                            continue;
                        };
                        positions[index] = match (bound_name(pattern), pattern) {
                            (Some(name), _) => {
                                bindings.insert(name.text.clone(), read.clone());
                                Pattern::Wildcard
                            }
                            // `Some((a, b))`: names in a tuple bind its
                            // fields; as an inner pattern they were none
                            // (#912).
                            (None, Pattern::Tuple { .. }) => {
                                bind_tuple(pattern, read, &mut bindings)
                            }
                            (None, other) => other.clone(),
                        };
                    }
                }
                let mut body = arm.body.clone();
                if !bindings.is_empty() {
                    self.bind_and_substitute(&mut body, bindings, statement);
                }
                let pattern = match positions.len() {
                    0 => Pattern::Wildcard,
                    1 => positions.remove(0),
                    _ => Pattern::Tuple {
                        elems: positions,
                        span: arm.span,
                    },
                };
                inner_arms.push(MatchArm {
                    pattern,
                    body,
                    span: arm.span,
                });
            }
            // If every candidate for this variant collapsed to a single
            // irrefutable arm (e.g. `Msg::Pair(_, _) => 99`), emit its body
            // directly instead of a redundant `match (a, b) { (_, _) => ... }` (#840).
            if inner_arms.len() == 1 && irrefutable(&inner_arms[0].pattern) {
                let only = inner_arms.remove(0);
                lowered.push(MatchArm {
                    pattern: Pattern::Path(self.tag_path(path)),
                    body: only.body,
                    span: only.span,
                });
                continue;
            }
            let mut inner_scrutinee = match reads.len() {
                1 => reads[0].clone(),
                _ => Expr::Tuple {
                    elems: reads.clone(),
                    span: within_keyword(at, 3 + u32::try_from(reads.len()).unwrap_or(0)),
                },
            };
            let span = inner_arms.first().map_or(at, |arm| arm.span);
            let inner_at = span;
            let mut inner_before = Vec::new();
            self.lower_match(
                inner_at,
                &mut inner_scrutinee,
                &mut inner_arms,
                &mut inner_before,
                statement,
            );
            let inner = if statement {
                Stmt::Match(MatchStmt {
                    scrutinee: inner_scrutinee,
                    arms: inner_arms,
                    span: inner_at,
                })
            } else {
                Stmt::Expr(Expr::Match {
                    scrutinee: Box::new(inner_scrutinee),
                    arms: inner_arms,
                    span: inner_at,
                })
            };
            inner_before.push(inner);
            lowered.push(MatchArm {
                pattern: Pattern::Path(self.tag_path(path)),
                body: Block {
                    stmts: inner_before,
                    span,
                },
                span,
            });
        }
        // `_` for the variants no arm names.
        if let Some(rest) = arms
            .iter()
            .find(|arm| matches!(arm.pattern, Pattern::Wildcard))
        {
            lowered.push(rest.clone());
        }
        lowered
    }

    /// Note that this module needs `path`'s tag enum imported, when the sum
    /// type is another module's (and not core's, which the prelude has).
    fn import_tag(&mut self, path: &Path) {
        let Some((sum, ty, _)) = self.sum_of(path) else {
            return;
        };
        if sum.module != self.module && !sum.module.starts_with("core::") {
            let entry = (self.module.clone(), sum.module.clone(), tag_name(&ty));
            self.imports.push(entry);
        }
    }

    fn names_variant(&self, pattern: &Pattern) -> bool {
        match pattern {
            Pattern::Variant { path, .. } | Pattern::Path(path) => self.sum_of(path).is_some(),
            Pattern::Or { alts, .. } => alts.iter().any(|alt| self.names_variant(alt)),
            _ => false,
        }
    }

    /// The tag pattern for `pattern`, recording what each bound name reads.
    fn tag_pattern(
        &mut self,
        pattern: &Pattern,
        base: &Expr,
        bindings: &mut HashMap<String, Expr>,
    ) -> Pattern {
        match pattern {
            Pattern::Path(path) => match self.sum_of(path) {
                Some(_) => {
                    self.import_tag(path);
                    Pattern::Path(self.tag_path(path))
                }
                None => pattern.clone(),
            },
            Pattern::Or { alts, span } => Pattern::Or {
                alts: alts
                    .iter()
                    .map(|alt| self.tag_pattern(alt, base, bindings))
                    .collect(),
                span: *span,
            },
            Pattern::Variant { path, fields, span } => {
                let Some((sum, _, variant)) = self.sum_of(path) else {
                    self.sink.emit(
                        Diagnostic::error("this names no variant of a type that carries data")
                            .with_code(codes::UNKNOWN_NAME)
                            .at(*span),
                    );
                    return Pattern::Wildcard;
                };
                let declared = sum
                    .variant(variant)
                    .cloned()
                    .map(|(_, fields, _)| fields)
                    .unwrap_or_default();
                let variant = variant.to_string();
                for (field, elem) in self.given_fields(&variant, &declared, fields, *span) {
                    let Some(field) = field else {
                        if let Some(name) = bound_name(elem) {
                            bindings.insert(name.text.clone(), base.clone());
                        }
                        continue;
                    };
                    // At the name it binds: two names of one arm share no span.
                    let at = match elem {
                        Pattern::Path(path) => path.span,
                        _ => *span,
                    };
                    let read = field_read(base, &variant, &field, at, *span);
                    match elem {
                        Pattern::Wildcard => {}
                        Pattern::Path(Path { segments, .. }) if segments.len() == 1 => {
                            bindings.insert(segments[0].text.clone(), read);
                        }
                        _ => {
                            self.sink.emit(
                                Diagnostic::error(
                                    "a variant's field takes a name or `_` here; \
                                     a nested pattern is not supported yet",
                                )
                                .with_code(codes::TYPE_MISMATCH)
                                .at(pattern_span(elem).unwrap_or(*span)),
                            );
                        }
                    }
                }
                self.import_tag(path);
                Pattern::Path(self.tag_path(path))
            }
            _ => pattern.clone(),
        }
    }
}

/// `read.0`, a position of a tuple, at `span`.
fn position_read(read: &Expr, position: usize, span: crate::diag::Span) -> Expr {
    Expr::Field {
        base: Box::new(read.clone()),
        field: Ident {
            text: position.to_string(),
            span,
        },
        span,
    }
}

fn field_patterns(fields: &VariantPatterns) -> Vec<&Pattern> {
    match fields {
        VariantPatterns::Tuple(elems) => elems.iter().collect(),
        VariantPatterns::Struct { fields, .. } => {
            fields.iter().map(|(_, pattern)| pattern).collect()
        }
    }
}

/// The names the variants in `pattern` bind; of an `|`, those of its first
/// alternative ([`Lowering::check_alternatives`] compares them).
fn bound_names(pattern: &Pattern) -> Vec<&Ident> {
    fn collect<'p>(pattern: &'p Pattern, inside: bool, out: &mut Vec<&'p Ident>) {
        match pattern {
            Pattern::Or { alts, .. } => {
                if let Some(first) = alts.first() {
                    collect(first, inside, out);
                }
            }
            Pattern::Tuple { elems, .. } => {
                elems.iter().for_each(|elem| collect(elem, inside, out))
            }
            Pattern::Variant { fields, .. } => {
                (field_patterns(fields).into_iter()).for_each(|elem| collect(elem, true, out));
            }
            pattern if inside => out.extend(bound_name(pattern)),
            _ => {}
        }
    }
    let mut names = Vec::new();
    collect(pattern, false, &mut names);
    names
}

/// Whether a variant pattern holds a pattern other than a name or `_` in
/// one of its fields (`Some(0..15)`).
fn nests(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Or { alts, .. } => alts.iter().any(nests),
        Pattern::Variant { fields, .. } => (field_patterns(fields).into_iter())
            .any(|pattern| !matches!(pattern, Pattern::Wildcard) && bound_name(pattern).is_none()),
        _ => false,
    }
}

fn push_expanded_arm(arm: MatchArm, out: &mut Vec<MatchArm>) {
    if let Pattern::Or { alts, .. } = arm.pattern {
        for alt in alts {
            push_expanded_arm(
                MatchArm {
                    pattern: alt,
                    body: arm.body.clone(),
                    span: arm.span,
                },
                out,
            );
        }
    } else {
        out.push(arm);
    }
}

/// Whether `name` alone always means one of core's variants.
pub(crate) fn is_bare_variant(name: &str) -> bool {
    BARE.iter().any(|(bare, _)| *bare == name)
}

/// The name a variant's field binds with `pattern`. A variant that is written
/// bare is none: `Some(None)` takes only an empty option.
pub(crate) fn bound_name(pattern: &Pattern) -> Option<&Ident> {
    match pattern {
        Pattern::Path(path) => match path.segments.as_slice() {
            [name] if !is_bare_variant(&name.text) => Some(name),
            _ => None,
        },
        _ => None,
    }
}

/// Bind each name in a tuple to its field of `read` (`read.0`, `read.1.0`),
/// spanned at the name, where no expression starts. What the tuple still tests
/// is returned: `(3, x)` tests `(3, _)`, and names alone test nothing.
fn bind_tuple(pattern: &Pattern, read: &Expr, bindings: &mut HashMap<String, Expr>) -> Pattern {
    if let Some(name) = bound_name(pattern) {
        bindings.insert(name.text.clone(), read.clone());
        return Pattern::Wildcard;
    }
    let Pattern::Tuple { elems, span } = pattern else {
        return pattern.clone();
    };
    let mut tests = Vec::with_capacity(elems.len());
    for (k, elem) in elems.iter().enumerate() {
        let at = pattern_span(elem).unwrap_or(*span);
        let field = Expr::Field {
            base: Box::new(read.clone()),
            field: Ident {
                text: k.to_string(),
                span: at,
            },
            span: at,
        };
        tests.push(bind_tuple(elem, &field, bindings));
    }
    if tests.iter().all(irrefutable) {
        return Pattern::Wildcard;
    }
    Pattern::Tuple {
        elems: tests,
        span: *span,
    }
}

/// Whether an inner pattern takes every value: `_`, or a tuple of them.
fn irrefutable(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Wildcard => true,
        Pattern::Tuple { elems, .. } => elems.iter().all(irrefutable),
        _ => false,
    }
}

/// Each bound name in `body` reads the field it stands for, at the name's
/// own span: later stages key types by span, and two fields read at one
/// span (`Write { addr, data }`) collided. Respects inner `let`/`for`
/// shadowing (#839).
impl Lowering<'_> {
    fn bind_and_substitute(
        &mut self,
        body: &mut Block,
        mut bindings: HashMap<String, Expr>,
        statement: bool,
    ) {
        if statement {
            let mut mutated = HashSet::new();
            let mut shadowed = HashSet::new();
            collect_assigned_roots_block(body, &mut shadowed, &mut mutated);
            let mut locals = Vec::new();
            let mut names: Vec<String> = bindings.keys().cloned().collect();
            names.sort();
            for name in names {
                if !mutated.contains(&name) {
                    continue;
                }
                let Some(read) = bindings.get(&name).cloned() else {
                    continue;
                };
                self.next += 1;
                // Its own span: two names of an arm at one had one type and one
                // definition between them.
                let at = expr_span(&read);
                let local_name = format!("payload__match_{}", self.next);
                locals.push(Stmt::Let(LetDecl {
                    attrs: Vec::new(),
                    name: Ident {
                        text: local_name.clone(),
                        span: at,
                    },
                    ty: None,
                    value: Some(read),
                    span: at,
                    is_static: false,
                }));
                bindings.insert(
                    name,
                    Expr::Path(Path {
                        segments: vec![Ident {
                            text: local_name,
                            span: at,
                        }],
                        span: at,
                    }),
                );
            }
            if !locals.is_empty() {
                substitute(body, &bindings);
                locals.append(&mut body.stmts);
                body.stmts = locals;
                return;
            }
        }
        substitute(body, &bindings);
    }
}

fn root_ident(expr: &Expr) -> Option<&str> {
    let mut current = expr;
    while let Expr::Field { base, .. } | Expr::Index { base, .. } = current {
        current = base;
    }
    match current {
        Expr::Path(path) if path.segments.len() == 1 => Some(path.segments[0].text.as_str()),
        _ => None,
    }
}

fn collect_assigned_roots_block(
    block: &Block,
    shadowed: &mut HashSet<String>,
    mutated: &mut HashSet<String>,
) {
    let mut local_shadowed = shadowed.clone();
    for stmt in &block.stmts {
        collect_assigned_roots_stmt(stmt, &mut local_shadowed, mutated);
    }
}

fn collect_assigned_roots_stmt(
    stmt: &Stmt,
    shadowed: &mut HashSet<String>,
    mutated: &mut HashSet<String>,
) {
    match stmt {
        Stmt::Let(decl) => {
            shadowed.insert(decl.name.text.clone());
        }
        Stmt::Assign { target, .. } => {
            if let Some(name) = root_ident(target) {
                if !shadowed.contains(name) {
                    mutated.insert(name.to_string());
                }
            }
        }
        Stmt::Expr(call) => {
            if let Some(name) = write_target(call).and_then(root_ident) {
                if !shadowed.contains(name) {
                    mutated.insert(name.to_string());
                }
            }
        }
        Stmt::For { var, body, .. } => {
            let mut inner = shadowed.clone();
            inner.insert(var.text.clone());
            collect_assigned_roots_block(body, &mut inner, mutated);
        }
        Stmt::While { body, .. } => collect_assigned_roots_block(body, shadowed, mutated),
        Stmt::If(chain) => {
            collect_assigned_roots_block(&chain.then, shadowed, mutated);
            let mut link = chain.else_.as_deref();
            while let Some(branch) = link {
                match branch {
                    ElseBranch::Block(block) => {
                        collect_assigned_roots_block(block, shadowed, mutated);
                        link = None;
                    }
                    ElseBranch::If(next) => {
                        collect_assigned_roots_block(&next.then, shadowed, mutated);
                        link = next.else_.as_deref();
                    }
                }
            }
        }
        Stmt::Match(m) => {
            for arm in &m.arms {
                collect_assigned_roots_block(&arm.body, shadowed, mutated);
            }
        }
        Stmt::Process(process) => collect_assigned_roots_block(&process.body, shadowed, mutated),
        _ => {}
    }
}

fn substitute(body: &mut Block, bindings: &HashMap<String, Expr>) {
    let shadowed = HashSet::new();
    substitute_block(body, bindings, &shadowed);
}

fn substitute_block(
    block: &mut Block,
    bindings: &HashMap<String, Expr>,
    shadowed: &HashSet<String>,
) {
    let mut local_shadowed = shadowed.clone();
    for stmt in &mut block.stmts {
        substitute_stmt(stmt, bindings, &mut local_shadowed);
    }
}

fn substitute_expr(expr: &mut Expr, bindings: &HashMap<String, Expr>, shadowed: &HashSet<String>) {
    walk::walk_expr(expr, &mut |e| {
        if let Expr::Path(path) = e {
            if let [name] = path.segments.as_slice() {
                if !shadowed.contains(&name.text) {
                    if let Some(read) = bindings.get(&name.text) {
                        let at = path.span;
                        let mut read = read.clone();
                        retarget_span(&mut read, at);
                        *e = read;
                        return false;
                    }
                }
            }
        }
        true
    });
}

fn retarget_span(expr: &mut Expr, at: crate::diag::Span) {
    match expr {
        Expr::Field { base, field, span } => {
            *span = at;
            field.span = at;
            if let Expr::Path(base) = base.as_mut() {
                base.span = at;
                for segment in &mut base.segments {
                    segment.span = at;
                }
            }
        }
        Expr::Path(path) => {
            path.span = at;
            for segment in &mut path.segments {
                segment.span = at;
            }
        }
        _ => {}
    }
}

fn substitute_stmt(
    stmt: &mut Stmt,
    bindings: &HashMap<String, Expr>,
    shadowed: &mut HashSet<String>,
) {
    match stmt {
        Stmt::Let(decl) => {
            if let Some(value) = &mut decl.value {
                substitute_expr(value, bindings, shadowed);
            }
            shadowed.insert(decl.name.text.clone());
        }
        Stmt::For {
            var, range, body, ..
        } => {
            substitute_expr(range, bindings, shadowed);
            let mut inner = shadowed.clone();
            inner.insert(var.text.clone());
            substitute_block(body, bindings, &inner);
        }
        Stmt::While { cond, body, .. } => {
            substitute_expr(cond, bindings, shadowed);
            substitute_block(body, bindings, shadowed);
        }
        Stmt::If(chain) => {
            substitute_expr(&mut chain.cond, bindings, shadowed);
            substitute_block(&mut chain.then, bindings, shadowed);
            match chain.else_.as_deref_mut() {
                Some(ElseBranch::Block(block)) => substitute_block(block, bindings, shadowed),
                Some(ElseBranch::If(next)) => {
                    let mut wrapped = Stmt::If(next.clone());
                    substitute_stmt(&mut wrapped, bindings, shadowed);
                    if let Stmt::If(updated) = wrapped {
                        *next = updated;
                    }
                }
                None => {}
            }
        }
        Stmt::Match(m) => {
            substitute_expr(&mut m.scrutinee, bindings, shadowed);
            for arm in &mut m.arms {
                substitute_block(&mut arm.body, bindings, shadowed);
            }
        }
        Stmt::Process(process) => substitute_block(&mut process.body, bindings, shadowed),
        other => {
            walk::walk_stmt(other, &mut |e| {
                if let Expr::Path(path) = e {
                    if let [name] = path.segments.as_slice() {
                        if !shadowed.contains(&name.text) {
                            if let Some(read) = bindings.get(&name.text) {
                                let at = path.span;
                                let mut read = read.clone();
                                retarget_span(&mut read, at);
                                *e = read;
                                return false;
                            }
                        }
                    }
                }
                true
            });
        }
    }
}
