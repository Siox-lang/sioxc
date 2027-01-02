//! Signals declared in a generate `for` or `if` (VHDL's signals in a
//! `generate` block). A `let` in a generate body that a process of the body
//! uses, or that a port of an instance of the body is connected to (in its
//! declaration or after it, `s.a = r; r = s.y;`), is a
//! signal of that scope, not a temporary (a process wrote the temporary to
//! no effect, and a port has no temporary to be); one the concurrent
//! statements alone use stays an immediate block local. Before scoped blocks are flattened, this pass
//! hoists each signal to the implementation, so every later stage sees an
//! ordinary signal, named the way the generate's instances are:
//!
//! - a labelled generate is a scope: its signals are the fields of a record
//!   (a generated struct `Entity#label`), and the label is a signal of that
//!   record, one per iteration for a loop: `stages: for k { let r .. }`
//!   declares `stages: Entity#stages[range]`, read as `stages[k].r`, named
//!   `stages[0].r` in the IR and waveforms, as an instance there is
//!   `stages[0].s`. Labelled generates nest: `rows[i].cols[j].cell`.
//! - an unlabelled loop opens no scope, so its index goes on the signal:
//!   `let r: T` becomes `r: [T; range]`, read as `r[k]`;
//! - an unlabelled generate `if` declares its signal as is.
//!
//! A signal that is itself an array keeps its own index after the scope's:
//! `stages[0].w[1]`. A generate's signals are private to it, as a process's
//! locals are: naming one outside the generate is an error, and so is a
//! second signal of the same name in the implementation. An instance
//! (`let s: Stage = ..`) is left to the generate's instance handling. Only
//! a signal declared as is (an unlabelled `if`'s) may have an initializer,
//! and no signal's type may depend on a loop variable: every element of the
//! array shares one type.
//!
//! First, a generate loop over a constant array (`for e in WIDTHS { .. }`)
//! becomes the loop over its indices, reading `WIDTHS[k]` for `e`: a generate
//! is built, and its parts named, by index.

use std::collections::{HashMap, HashSet};

use crate::diag::{codes, Diagnostic, DiagnosticSink, FileId, SourceMap, Span};
use crate::syntax::ast::*;
use crate::syntax::item_names::{module_name, type_name, ItemNames};

/// A signal hoisted out of a generate body: a root `let`, or a field of a
/// labelled generate's record.
struct Hoisted {
    name: String,
    ty: Type,
    value: Option<Expr>,
    span: Span,
}

/// One step of the access a hoisted signal is read through: `stages`, `[k]`,
/// `.r`.
#[derive(Clone)]
enum Step {
    Name(String),
    Index(String),
    /// A constant array, or an element of one: what an access starts from.
    Array(Expr),
}

/// Spans for the nodes this pass adds. Later stages key names and types by
/// span, so each must be distinct however deeply loops nest; and a use must
/// stay in its own file, which names its module. Each takes a byte past the
/// end of its file: no written node has one, and a diagnostic there is
/// clamped to the file's end.
struct Spans {
    next: HashMap<FileId, u32>,
    lengths: HashMap<FileId, u32>,
}

impl Spans {
    fn after(&mut self, file: FileId) -> Span {
        let end = self.lengths.get(&file).copied().unwrap_or(0);
        let next = self.next.entry(file).or_insert(end + 1);
        let span = Span::new(file, *next..*next + 1);
        *next += 1;
        span
    }

    /// Whether this pass made the node: a read it already rewrote.
    fn generated(&self, span: Span) -> bool {
        self.lengths
            .get(&span.file)
            .is_some_and(|&end| span.start > end)
    }

    /// The expression an access reads, every node with a span of its own.
    fn build(&mut self, access: &[Step], file: FileId) -> Expr {
        let mut steps = access.iter();
        let mut e = match steps.next() {
            Some(Step::Name(first)) => {
                let span = self.after(file);
                Expr::Path(Path {
                    segments: vec![Ident {
                        text: first.clone(),
                        span,
                    }],
                    span,
                })
            }
            Some(Step::Array(array)) => self.copy(array),
            _ => unreachable!("an access starts with a name"),
        };
        for step in steps {
            let span = self.after(file);
            e = match step {
                Step::Name(name) => Expr::Field {
                    base: Box::new(e),
                    field: Ident {
                        text: name.clone(),
                        span,
                    },
                    span,
                },
                Step::Index(var) => {
                    let index = self.after(file);
                    Expr::Index {
                        base: Box::new(e),
                        index: Box::new(Expr::Path(Path {
                            segments: vec![Ident {
                                text: var.clone(),
                                span: index,
                            }],
                            span: index,
                        })),
                        span,
                    }
                }
                Step::Array(_) => unreachable!("an access starts with its array"),
            };
        }
        e
    }

    /// The constant array `array` (`M`, `M[k]`) read once more.
    fn copy(&mut self, array: &Expr) -> Expr {
        let mut copy = array.clone();
        crate::syntax::walk::walk_expr(&mut copy, &mut |e| {
            match e {
                Expr::Path(path) => {
                    path.span = self.after(path.span.file);
                    for segment in &mut path.segments {
                        segment.span = self.after(segment.span.file);
                    }
                }
                Expr::Index { span, .. } | Expr::Int { span, .. } => *span = self.after(span.file),
                _ => {}
            }
            true
        });
        copy
    }

    /// `array::attr`.
    fn attribute(&mut self, array: &Expr, attr: &str) -> Box<Expr> {
        let base = Box::new(self.copy(array));
        let span = self.after(expr_span(array).file);
        let attr = Ident {
            text: attr.to_string(),
            span,
        };
        Box::new(Expr::SysAttr { base, attr, span })
    }
}

/// Hoist the signals of every generate `for`/`if` in every implementation.
pub fn hoist(modules: &mut [Module], sources: &SourceMap, sink: &mut DiagnosticSink) {
    let mut spans = Spans {
        next: HashMap::new(),
        lengths: modules
            .iter()
            .filter_map(|module| {
                let file = module.span.file;
                Some((file, u32::try_from(sources.get(file)?.text.len()).ok()?))
            })
            .collect(),
    };
    let generates = |item: &Item| matches!(item, Item::Impl(i) if has_generate(&i.items));
    if !(modules.iter().flat_map(|module| &module.items)).any(generates) {
        return;
    }
    let entities: HashSet<(String, String)> = modules
        .iter()
        .flat_map(|module| {
            let at = module_name(module);
            module.items.iter().filter_map(move |item| match item {
                Item::Entity(entity) => Some((at.clone(), entity.name.text.clone())),
                _ => None,
            })
        })
        .collect();
    let types = ItemNames::new(modules, type_name);
    let constants = ItemNames::new(modules, |item| match item {
        Item::Const(constant) => Some(&constant.name),
        _ => None,
    });
    let vectors: HashSet<(String, String)> = modules
        .iter()
        .flat_map(|module| module.items.iter().map(|item| (module_name(module), item)))
        .filter_map(|(at, item)| match item {
            Item::Struct(declaration) if declaration.vector => {
                Some((at, declaration.name.text.clone()))
            }
            _ => None,
        })
        .collect();
    // A constant's type in module `at`, a vector's (`unsigned<4>`) as the
    // array it is.
    let array_form = |at: &str, ty: &Type| match ty {
        Type::Generic { base, span, .. }
            if matches!(base.as_ref(), Type::Path(path)
                if types.resolve_path(at, &path.segments).is_some_and(|key| vectors.contains(&key))) =>
        {
            Type::Indexed {
                base: base.clone(),
                index: None,
                vector: true,
                span: *span,
            }
        }
        _ => ty.clone(),
    };
    let constant_types: HashMap<(String, String), Type> = modules
        .iter()
        .flat_map(|module| module.items.iter().map(|item| (module_name(module), item)))
        .filter_map(|(at, item)| match item {
            Item::Const(constant) => {
                let ty = array_form(&at, &constant.ty);
                Some(((at, constant.name.text.clone()), ty))
            }
            _ => None,
        })
        .collect();
    for module in modules.iter_mut() {
        // An instance's type is an entity where it is written: another
        // module's entity may share the name of this one's struct.
        let at = module_name(module);
        let is_entity = |path: &Path| {
            (types.resolve_path(&at, &path.segments)).is_some_and(|key| entities.contains(&key))
        };
        let mut structs = Vec::new();
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            if !has_generate(&implementation.items) {
                continue;
            }
            let entity = head(&implementation.target)
                .and_then(|path| path.segments.last())
                .map_or("impl", |segment| segment.text.as_str())
                .to_string();
            let own: HashMap<String, Type> = (implementation.items.iter())
                .filter_map(|member| match member {
                    ImplItem::Const(constant) => {
                        let ty = array_form(&at, &constant.ty);
                        Some((constant.name.text.clone(), ty))
                    }
                    _ => None,
                })
                .collect();
            let constant = |path: &Path| {
                let own = match path.segments.as_slice() {
                    [name] => own.get(&name.text),
                    _ => None,
                };
                own.or_else(|| constant_types.get(&constants.resolve_path(&at, &path.segments)?))
                    .cloned()
            };
            let mut pass = Hoist {
                is_entity: &is_entity,
                constant: &constant,
                params: implementation.params.clone(),
                spans: &mut spans,
                sink,
                structs: Vec::new(),
                instances: Vec::new(),
            };
            hoist_items(&mut implementation.items, &entity, &mut pass);
            structs.append(&mut pass.structs);
        }
        module.items.extend(structs.into_iter().map(Item::Struct));
    }
}

fn has_generate(items: &[ImplItem]) -> bool {
    items.iter().any(|member| match member {
        ImplItem::Stmt(Stmt::For { .. } | Stmt::If(_)) => true,
        ImplItem::Block(block) => has_generate(&block.items),
        _ => false,
    })
}

fn hoist_items(items: &mut Vec<ImplItem>, entity: &str, pass: &mut Hoist<'_>) {
    let mut taken: HashMap<String, Span> = items
        .iter()
        .filter_map(|member| match member {
            ImplItem::Let(declaration) => {
                Some((declaration.name.text.clone(), declaration.name.span))
            }
            _ => None,
        })
        .collect();
    // Each hoisted name, with the index in `out` of its generate.
    let mut owners: Vec<(String, Span, usize)> = Vec::new();
    let mut out = Vec::with_capacity(items.len());
    for mut member in std::mem::take(items) {
        if let ImplItem::Block(block) = &mut member {
            if has_generate(&block.items) {
                let scope_name = match &block.label {
                    Some(label) => format!("{entity}#{}", label.text),
                    None => entity.to_string(),
                };
                hoist_items(&mut block.items, &scope_name, pass);
            }
        } else if let ImplItem::Stmt(statement @ (Stmt::For { .. } | Stmt::If(_))) = &mut member {
            pass.index_arrays(statement);
            let mut block = Block {
                span: stmt_span(statement),
                stmts: vec![statement.clone()],
            };
            let mut hoisted = Vec::new();
            pass.body(&mut block, &[], &[], &HashSet::new(), entity, &mut hoisted);
            *statement = block.stmts.pop().expect("the generate itself");
            for signal in hoisted {
                if let Some(first) = taken.get(&signal.name) {
                    pass.sink.emit(
                        Diagnostic::error(format!("two signals are both named `{}`", signal.name))
                            .with_code(codes::DUPLICATE_ITEM)
                            .at(signal.span)
                            .label(*first, "the first is here")
                            .help(
                                "a signal in an unlabelled generate is named in the \
                                 implementation's namespace; rename one, or label the \
                                 generate (`stages: for …`) to give it a scope of its own",
                            ),
                    );
                    // Still its generate's own name, though not hoisted.
                    owners.push((signal.name, signal.span, usize::MAX));
                    continue;
                }
                taken.insert(signal.name.clone(), signal.span);
                owners.push((signal.name.clone(), signal.span, usize::MAX));
                out.push(ImplItem::Let(LetDecl {
                    attrs: Vec::new(),
                    name: Ident {
                        text: signal.name,
                        span: signal.span,
                    },
                    ty: Some(signal.ty),
                    value: signal.value,
                    is_static: false,
                    span: signal.span,
                }));
            }
        }
        // The hoisted lets precede their generate: it lands here.
        for owner in owners.iter_mut().filter(|owner| owner.2 == usize::MAX) {
            owner.2 = out.len();
        }
        out.push(member);
    }
    private_reads(&mut out, &owners, pass.spans, pass.sink);
    *items = out;
}

struct Hoist<'a> {
    is_entity: &'a dyn Fn(&Path) -> bool,
    /// The type of the constant a path names.
    constant: &'a dyn Fn(&Path) -> Option<Type>,
    /// The implementation's generic parameters, which a record takes too:
    /// its fields' types may name them.
    params: Params,
    spans: &'a mut Spans,
    sink: &'a mut DiagnosticSink,
    /// The records of labelled generates.
    structs: Vec<StructDecl>,
    /// The instances of the generates around the body at hand.
    instances: Vec<String>,
}

impl Hoist<'_> {
    /// `for e in WIDTHS { .. }` over a constant array as the loop over its
    /// indices, `for e# in WIDTHS::left..WIDTHS::right`, that reads
    /// `WIDTHS[e#]` for `e`, in a generate and those inside it. A process has
    /// loops of its own.
    fn index_arrays(&mut self, statement: &mut Stmt) {
        match statement {
            Stmt::For { .. } => {
                let bound = crate::syntax::blocks::bound_names(&ImplItem::Stmt(statement.clone()));
                let Stmt::For {
                    var, range, body, ..
                } = statement
                else {
                    unreachable!("matched above");
                };
                // A name of the body that hides the array would be read for it.
                let hidden = matches!(array_root(range), Some(path)
                    if path.segments.first().is_some_and(|name| bound.contains(&name.text)));
                if !hidden && matches!(self.array_type(range), Some(Type::Indexed { .. })) {
                    let index = format!("{}#", var.text);
                    let access = vec![Step::Array(range.clone()), Step::Index(index.clone())];
                    let renames = HashMap::from([(var.text.clone(), access)]);
                    rewrite_block_scoped(body, &renames, &HashSet::new(), self.spans);
                    var.text = index;
                    *range = Expr::Range {
                        lo: self.spans.attribute(range, "left"),
                        hi: self.spans.attribute(range, "right"),
                        span: expr_span(range),
                    };
                }
                for statement in &mut body.stmts {
                    self.index_arrays(statement);
                }
            }
            Stmt::If(chain) => {
                let mut link = Some(chain);
                while let Some(branch) = link {
                    let mut last = None;
                    link = match branch.else_.as_deref_mut() {
                        Some(ElseBranch::If(next)) => Some(next),
                        Some(ElseBranch::Block(block)) => {
                            last = Some(block);
                            None
                        }
                        None => None,
                    };
                    for block in [Some(&mut branch.then), last].into_iter().flatten() {
                        for statement in &mut block.stmts {
                            self.index_arrays(statement);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The type of a constant, or of an element of a constant array.
    fn array_type(&self, e: &Expr) -> Option<Type> {
        match e {
            Expr::Path(path) => (self.constant)(path),
            Expr::Index { base, index, .. } if !matches!(**index, Expr::Range { .. }) => {
                match self.array_type(base)? {
                    Type::Indexed { base, .. } => Some(*base),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Take the signals out of one generate body into `fields`: the
    /// implementation's when `base` is empty, else a labelled generate's
    /// record, read through `base`. `pending` are the unlabelled loops since
    /// that scope, outermost first: each adds a dimension to a signal and an
    /// index to its reads. `vars` are every enclosing loop variable.
    fn body(
        &mut self,
        block: &mut Block,
        base: &[Step],
        pending: &[(Ident, Expr)],
        vars: &HashSet<String>,
        record: &str,
        fields: &mut Vec<Hoisted>,
    ) {
        // Only a `let` that a process of this generate uses, or that a port
        // of an instance of it is connected to, is a signal of the scope:
        // one the concurrent statements alone use stays the immediate block
        // local it was (it may even shadow a port), computed where it stands.
        let mut in_processes = HashSet::new();
        signal_names(
            &mut block.clone(),
            self.is_entity,
            &self.instances,
            &mut in_processes,
        );
        self.reject_instance_arrays(block);
        let around = self.instances.len();
        (self.instances).extend(instance_names(block, self.is_entity));
        let mut renames: HashMap<String, Vec<Step>> = HashMap::new();
        let mut kept = Vec::with_capacity(block.stmts.len());
        for mut statement in std::mem::take(&mut block.stmts) {
            match &mut statement {
                Stmt::Let(declaration)
                    if is_signal(declaration, self.is_entity)
                        && in_processes.contains(&declaration.name.text) =>
                {
                    let declared = declaration.ty.clone().expect("checked by is_signal");
                    let ty = self.wrap(declared, pending, vars, declaration.span);
                    let as_is = base.is_empty() && pending.is_empty();
                    if declaration.value.is_some() && !as_is {
                        self.sink.emit(
                            Diagnostic::error(
                                "a signal in a generate `for` or a labelled generate cannot \
                                 have an initializer yet: it is one of many",
                            )
                            .with_code(codes::UNSUPPORTED_EXPR)
                            .at(declaration.span)
                            .help("declare it without one and drive it in the generate"),
                        );
                    }
                    let mut access = base.to_vec();
                    access.push(Step::Name(declaration.name.text.clone()));
                    access.extend(pending.iter().map(|(var, _)| Step::Index(var.text.clone())));
                    renames.insert(declaration.name.text.clone(), access);
                    fields.push(Hoisted {
                        name: declaration.name.text.clone(),
                        ty,
                        value: if as_is {
                            declaration.value.take()
                        } else {
                            None
                        },
                        span: declaration.span,
                    });
                    continue;
                }
                Stmt::For {
                    label,
                    var,
                    range,
                    body,
                    ..
                } => {
                    let mut inner_vars = vars.clone();
                    inner_vars.insert(var.text.clone());
                    match label {
                        None => {
                            let mut inner = pending.to_vec();
                            inner.push((var.clone(), range.clone()));
                            self.body(body, base, &inner, &inner_vars, record, fields);
                        }
                        Some(label) => {
                            let each = Some((var.clone(), range.clone()));
                            let label = label.clone();
                            let scope = Scope {
                                base,
                                pending,
                                vars,
                                record,
                            };
                            self.record(vec![body], &label, each, &inner_vars, scope, fields);
                        }
                    }
                }
                Stmt::If(chain) => {
                    let label = chain.label.clone();
                    let mut blocks = vec![&mut chain.then];
                    let mut link = chain.else_.as_deref_mut();
                    while let Some(branch) = link {
                        match branch {
                            ElseBranch::Block(block) => {
                                blocks.push(block);
                                link = None;
                            }
                            ElseBranch::If(next) => {
                                blocks.push(&mut next.then);
                                link = next.else_.as_deref_mut();
                            }
                        }
                    }
                    match label {
                        None => {
                            let mut merged = Vec::new();
                            for block in blocks {
                                let mut found = Vec::new();
                                self.body(block, base, pending, vars, record, &mut found);
                                self.merge(&mut merged, found);
                            }
                            fields.append(&mut merged);
                        }
                        Some(label) => {
                            let scope = Scope {
                                base,
                                pending,
                                vars,
                                record,
                            };
                            self.record(blocks, &label, None, vars, scope, fields);
                        }
                    }
                }
                _ => {}
            }
            kept.push(statement);
        }
        block.stmts = kept;
        self.instances.truncate(around);
        if renames.is_empty() {
            return;
        }
        let spans = &mut *self.spans;
        let mut shadowed = HashSet::new();
        for statement in &mut block.stmts {
            rewrite_stmt_scoped(statement, &renames, &mut shadowed, spans);
        }
    }

    /// Report the arrays of instances that the generate body `block` declares
    /// and uses: only an implementation has those.
    fn reject_instance_arrays(&mut self, block: &Block) {
        for statement in &block.stmts {
            let Stmt::Let(declaration) = statement else {
                continue;
            };
            let Some(ty @ Type::Indexed { .. }) = &declaration.ty else {
                continue;
            };
            let name = &declaration.name.text;
            let uses = |statement: &Stmt| {
                let mut names = HashSet::new();
                collect_free_stmt(&mut statement.clone(), &mut HashSet::new(), &mut names);
                names.contains(name)
            };
            if head(ty).is_some_and(self.is_entity) && block.stmts.iter().any(uses) {
                self.sink.emit(
                    Diagnostic::error(format!(
                        "`{name}` is an array of instances in a generate, which is not \
                         supported yet"
                    ))
                    .with_code(codes::UNSUPPORTED_EXPR)
                    .at(declaration.span)
                    .help(
                        "declare the array outside the generate, or one instance in a \
                         `for` of the generate",
                    ),
                );
            }
        }
    }

    /// A labelled generate: its signals become the fields of a record, and
    /// the label a signal of that record in `scope` (one per iteration when
    /// `each` names the loop).
    fn record(
        &mut self,
        blocks: Vec<&mut Block>,
        label: &Ident,
        each: Option<(Ident, Expr)>,
        inner_vars: &HashSet<String>,
        scope: Scope<'_>,
        fields: &mut Vec<Hoisted>,
    ) {
        let name = format!("{}#{}", scope.record, label.text);
        let mut access = scope.base.to_vec();
        access.push(Step::Name(label.text.clone()));
        access.extend(
            scope
                .pending
                .iter()
                .map(|(var, _)| Step::Index(var.text.clone())),
        );
        if let Some((var, _)) = &each {
            access.push(Step::Index(var.text.clone()));
        }
        let mut members: Vec<Hoisted> = Vec::new();
        for block in blocks {
            let mut found = Vec::new();
            self.body(block, &access, &[], inner_vars, &name, &mut found);
            self.merge(&mut members, found);
        }
        if members.is_empty() {
            return;
        }
        let file = label.span.file;
        let span = self.spans.after(file);
        self.structs.push(StructDecl {
            is_pub: false,
            name: Ident {
                text: name.clone(),
                span,
            },
            params: self.params.clone(),
            base: None,
            vector: false,
            fields: members
                .into_iter()
                .map(|member| Field {
                    is_pub: true,
                    name: Ident {
                        text: member.name,
                        span: member.span,
                    },
                    ty: member.ty,
                    span: member.span,
                })
                .collect(),
            derives: Vec::new(),
            span,
        });
        let mut ty = self.record_type(&name, file);
        if let Some((_, range)) = each {
            ty = Type::Indexed {
                base: Box::new(ty),
                index: Some(Box::new(range)),
                vector: false,
                span: self.spans.after(file),
            };
        }
        let ty = self.wrap(ty, scope.pending, scope.vars, label.span);
        fields.push(Hoisted {
            name: label.text.clone(),
            ty,
            value: None,
            span: label.span,
        });
    }

    /// Add one branch's (or body's) signals to a scope's. The branches of a
    /// generate `if` may each declare the same signal, alike: only one is
    /// built. Anything else declaring a name twice is an error.
    fn merge(&mut self, into: &mut Vec<Hoisted>, found: Vec<Hoisted>) {
        let start = into.len();
        for signal in found {
            let Some(first) = into.iter().find(|other| other.name == signal.name) else {
                into.push(signal);
                continue;
            };
            let alike = crate::syntax::pretty::type_str(&first.ty)
                == crate::syntax::pretty::type_str(&signal.ty)
                && signal.value.is_none()
                && first.value.is_none();
            // A repeat within this branch is no other branch's declaration.
            let same_branch = into[start..].iter().any(|other| other.name == signal.name);
            if alike && !same_branch {
                continue;
            }
            self.sink.emit(
                Diagnostic::error(format!("two signals are both named `{}`", signal.name))
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(signal.span)
                    .label(first.span, "the first is here")
                    .help(
                        "the branches of a generate `if` may each declare a signal of one \
                         name only with one type and no initializer; rename one",
                    ),
            );
        }
    }

    /// A record's type, applied to the implementation's parameters.
    fn record_type(&mut self, name: &str, file: FileId) -> Type {
        let span = self.spans.after(file);
        let path = Type::Path(Path {
            segments: vec![Ident {
                text: name.to_string(),
                span,
            }],
            span,
        });
        if self.params.params.is_empty() {
            return path;
        }
        let args = self
            .params
            .params
            .clone()
            .into_iter()
            .map(|param| {
                let span = self.spans.after(file);
                GenericArg::Positional(Expr::Path(Path {
                    segments: vec![Ident {
                        text: param.name.text,
                        span,
                    }],
                    span,
                }))
            })
            .collect();
        Type::Generic {
            base: Box::new(path),
            args,
            span: self.spans.after(file),
        }
    }

    /// `ty` with one dimension per unlabelled loop, outermost last (`[[T; 2]; 3]`
    /// is 3 of `[T; 2]`, read `x[i][j]`). Every element shares the type, so it
    /// may not name a loop variable.
    fn wrap(
        &mut self,
        mut ty: Type,
        pending: &[(Ident, Expr)],
        vars: &HashSet<String>,
        at: Span,
    ) -> Type {
        for (_, range) in pending.iter().rev() {
            ty = Type::Indexed {
                base: Box::new(ty),
                index: Some(Box::new(range.clone())),
                vector: false,
                span: at,
            };
        }
        // Reported once; each use becomes `0`, so the hoisted type does not
        // name a variable out of its scope.
        let mut named = None;
        crate::syntax::walk::walk_type(&mut ty, &mut |e| {
            if let Expr::Path(path) = e {
                if let [only] = path.segments.as_slice() {
                    if vars.contains(&only.text) {
                        named = Some(only.text.trim_end_matches('#').to_string());
                        let span = path.span;
                        *e = Expr::Int {
                            text: "0".to_string(),
                            span,
                        };
                        return false;
                    }
                }
            }
            true
        });
        if let Some(var) = named {
            self.sink.emit(
                Diagnostic::error(format!(
                    "a generate signal's type cannot depend on the loop variable `{var}`"
                ))
                .with_code(codes::UNSUPPORTED_EXPR)
                .at(at)
                .help(
                    "every iteration's signal shares one type; declare the widest and use \
                     part of it",
                ),
            );
        }
        ty
    }
}

/// Where a labelled generate sits: the scope its record signal joins.
struct Scope<'s> {
    base: &'s [Step],
    pending: &'s [(Ident, Expr)],
    vars: &'s HashSet<String>,
    record: &'s str,
}

/// Report a generate's signal or record named from outside the generate.
fn private_reads(
    items: &mut [ImplItem],
    owners: &[(String, Span, usize)],
    spans: &Spans,
    sink: &mut DiagnosticSink,
) {
    if owners.is_empty() {
        return;
    }
    for (index, member) in items.iter_mut().enumerate() {
        if matches!(member, ImplItem::Let(declaration) if owners.iter().any(|o| o.0 == declaration.name.text))
        {
            continue;
        }
        let bound = crate::syntax::blocks::bound_names(member);
        let foreign: Vec<&(String, Span, usize)> = owners
            .iter()
            .filter(|owner| {
                !bound.contains(&owner.0)
                    && !owners.iter().any(|own| own.0 == owner.0 && own.2 == index)
            })
            .collect();
        if foreign.is_empty() {
            continue;
        }
        crate::syntax::walk::walk_impl_item(member, &mut |e| {
            // The whole access (`stages[0].r`, `r[1]`), seen from its
            // outermost node: the walk is pre-order.
            let mut root = &*e;
            while let Expr::Field { base, .. } | Expr::Index { base, .. } = root {
                root = base;
            }
            let Expr::Path(path) = root else {
                return true;
            };
            let [only] = path.segments.as_slice() else {
                return true;
            };
            if spans.generated(path.span) {
                return true;
            }
            let Some(owner) = foreign.iter().find(|owner| owner.0 == only.text) else {
                return true;
            };
            sink.emit(
                Diagnostic::error(format!("`{}` is private to its generate", only.text))
                    .with_code(codes::PRIVATE_MEMBER)
                    .at(path.span)
                    .label(owner.1, "declared here")
                    .help(
                        "a generate's signals are private to it; declare the signal outside \
                         the generate and drive it from inside",
                    ),
            );
            // Reported here: a placeholder, so the access does not draw
            // errors about the record behind it.
            let span = path.span;
            *e = Expr::Int {
                text: "0".to_string(),
                span,
            };
            false
        });
    }
}

/// The array an element is of: `M` of `M[k][0]`.
fn array_root(e: &Expr) -> Option<&Path> {
    match e {
        Expr::Path(path) => Some(path),
        Expr::Index { base, .. } => array_root(base),
        _ => None,
    }
}

/// Every plain name read or written free inside a process of a generate body,
/// nested generate bodies included, respecting process-local `let`/`for`
/// shadowing (#846); and every name a connection of an instance of the body
/// reads (`let s: Sub = { .a = a, .y = m };`), which a port is connected to,
/// as it is where the connection stands after it (`s.a = a; m = s.y;`).
/// `instances` are those of the generates around the block.
fn signal_names(
    block: &mut Block,
    is_entity: &dyn Fn(&Path) -> bool,
    instances: &[String],
    names: &mut HashSet<String>,
) {
    let instance = |ty: &Type| head(ty).is_some_and(is_entity);
    let mut instances = instances.to_vec();
    instances.extend(instance_names(block, is_entity));
    let instances = instances.as_slice();
    for statement in &mut block.stmts {
        match statement {
            Stmt::Process(process) => {
                let mut shadowed = HashSet::new();
                collect_free_block(&mut process.body, &mut shadowed, names);
            }
            Stmt::Let(declaration) if declaration.ty.as_ref().is_some_and(instance) => {
                if let Some(value) = &mut declaration.value {
                    collect_free_expr(value, &HashSet::new(), names);
                }
            }
            Stmt::Assign {
                value: value @ Expr::Construct { ty: Some(_), .. },
                ..
            } => {
                let Expr::Construct { ty: Some(ty), .. } = &*value else {
                    continue;
                };
                if instance(ty) {
                    collect_free_expr(value, &HashSet::new(), names);
                }
            }
            Stmt::Assign {
                target,
                value,
                after: None,
                ..
            } => {
                let other = match (is_port(target, instances), is_port(value, instances)) {
                    (true, _) => value,
                    (false, true) => target,
                    (false, false) => continue,
                };
                collect_free_expr(other, &HashSet::new(), names);
            }
            Stmt::For { body, .. } => signal_names(body, is_entity, instances, names),
            Stmt::If(chain) => {
                signal_names(&mut chain.then, is_entity, instances, names);
                let mut link = chain.else_.as_deref_mut();
                while let Some(branch) = link {
                    match branch {
                        ElseBranch::Block(block) => {
                            signal_names(block, is_entity, instances, names);
                            link = None;
                        }
                        ElseBranch::If(next) => {
                            signal_names(&mut next.then, is_entity, instances, names);
                            link = next.else_.as_deref_mut();
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The instances, and the arrays of them, that `block` declares.
fn instance_names(block: &Block, is_entity: &dyn Fn(&Path) -> bool) -> Vec<String> {
    let names = block.stmts.iter().filter_map(|statement| match statement {
        Stmt::Let(declaration) => (declaration.ty.as_ref().and_then(head))
            .is_some_and(is_entity)
            .then(|| declaration.name.text.clone()),
        _ => None,
    });
    names.collect()
}

/// Whether `place` is a port of one of `instances` or a part of one, as it is
/// or converted.
fn is_port(place: &Expr, instances: &[String]) -> bool {
    let (mut at, mut field) = (place, false);
    loop {
        at = match at {
            Expr::Field { base, .. } => {
                field = true;
                base
            }
            Expr::Index { base, .. } => base,
            Expr::Call { args, .. } if !field => match args.as_slice() {
                [argument] => argument,
                _ => return false,
            },
            Expr::Path(path) => {
                return field
                    && matches!(path.segments.as_slice(), [name] if instances.contains(&name.text))
            }
            _ => return false,
        }
    }
}

fn collect_free_block(
    block: &mut Block,
    shadowed: &mut HashSet<String>,
    names: &mut HashSet<String>,
) {
    let mut local_shadowed = shadowed.clone();
    for statement in &mut block.stmts {
        collect_free_stmt(statement, &mut local_shadowed, names);
    }
}

fn collect_free_expr(expr: &mut Expr, shadowed: &HashSet<String>, names: &mut HashSet<String>) {
    crate::syntax::walk::walk_expr(expr, &mut |e| {
        if let Expr::Path(path) = e {
            if let [only] = path.segments.as_slice() {
                if !shadowed.contains(&only.text) {
                    names.insert(only.text.clone());
                }
            }
        }
        true
    });
}

fn collect_free_stmt(
    statement: &mut Stmt,
    shadowed: &mut HashSet<String>,
    names: &mut HashSet<String>,
) {
    match statement {
        Stmt::Let(declaration) => {
            if let Some(value) = &mut declaration.value {
                collect_free_expr(value, shadowed, names);
            }
            shadowed.insert(declaration.name.text.clone());
        }
        Stmt::For {
            var, range, body, ..
        } => {
            collect_free_expr(range, shadowed, names);
            let mut inner = shadowed.clone();
            inner.insert(var.text.clone());
            collect_free_block(body, &mut inner, names);
        }
        Stmt::While { cond, body, .. } => {
            collect_free_expr(cond, shadowed, names);
            collect_free_block(body, shadowed, names);
        }
        Stmt::If(chain) => {
            collect_free_expr(&mut chain.cond, shadowed, names);
            collect_free_block(&mut chain.then, shadowed, names);
            match chain.else_.as_deref_mut() {
                Some(ElseBranch::Block(block)) => collect_free_block(block, shadowed, names),
                Some(ElseBranch::If(next)) => {
                    let mut wrapped = Stmt::If(next.clone());
                    collect_free_stmt(&mut wrapped, shadowed, names);
                }
                None => {}
            }
        }
        Stmt::Match(m) => {
            collect_free_expr(&mut m.scrutinee, shadowed, names);
            for arm in &mut m.arms {
                collect_free_block(&mut arm.body, shadowed, names);
            }
        }
        Stmt::Process(process) => collect_free_block(&mut process.body, shadowed, names),
        other => {
            crate::syntax::walk::walk_stmt(other, &mut |e| {
                if let Expr::Path(path) = e {
                    if let [only] = path.segments.as_slice() {
                        if !shadowed.contains(&only.text) {
                            names.insert(only.text.clone());
                        }
                    }
                }
                true
            });
        }
    }
}

fn rewrite_block_scoped(
    block: &mut Block,
    renames: &HashMap<String, Vec<Step>>,
    shadowed: &HashSet<String>,
    spans: &mut Spans,
) {
    let mut local_shadowed = shadowed.clone();
    for statement in &mut block.stmts {
        rewrite_stmt_scoped(statement, renames, &mut local_shadowed, spans);
    }
}

fn rewrite_expr_scoped(
    expr: &mut Expr,
    renames: &HashMap<String, Vec<Step>>,
    shadowed: &HashSet<String>,
    spans: &mut Spans,
) {
    crate::syntax::walk::walk_expr(expr, &mut |e| rewrite_member(e, renames, shadowed, spans));
}

/// A member's name as its access into the hoisted array, and `sig::event`,
/// `arr::length`, still two-segment paths here, as the attribute of that
/// access (#914).
fn rewrite_member(
    e: &mut Expr,
    renames: &HashMap<String, Vec<Step>>,
    shadowed: &HashSet<String>,
    spans: &mut Spans,
) -> bool {
    let Expr::Path(path) = e else {
        return true;
    };
    let (name, attr) = match path.segments.as_slice() {
        [only] => (only, None),
        [name, attr] => (name, Some(attr.clone())),
        _ => return true,
    };
    if spans.generated(path.span) || shadowed.contains(&name.text) {
        return true;
    }
    let Some(access) = renames.get(&name.text) else {
        return true;
    };
    let span = path.span;
    let mut access = spans.build(access, span.file);
    *e = match attr {
        Some(attr) => Expr::SysAttr {
            base: Box::new(access),
            attr,
            span,
        },
        // An element reports its errors where its name is written.
        None => {
            if let Expr::Index { span: at, .. } = &mut access {
                *at = span;
            }
            access
        }
    };
    false
}

fn rewrite_stmt_scoped(
    statement: &mut Stmt,
    renames: &HashMap<String, Vec<Step>>,
    shadowed: &mut HashSet<String>,
    spans: &mut Spans,
) {
    match statement {
        Stmt::Let(declaration) => {
            if let Some(ty) = &mut declaration.ty {
                crate::syntax::walk::walk_type(ty, &mut |e| {
                    rewrite_member(e, renames, shadowed, spans)
                });
            }
            if let Some(value) = &mut declaration.value {
                rewrite_expr_scoped(value, renames, shadowed, spans);
            }
            shadowed.insert(declaration.name.text.clone());
        }
        Stmt::For {
            var, range, body, ..
        } => {
            rewrite_expr_scoped(range, renames, shadowed, spans);
            let mut inner = shadowed.clone();
            inner.insert(var.text.clone());
            rewrite_block_scoped(body, renames, &inner, spans);
        }
        Stmt::While { cond, body, .. } => {
            rewrite_expr_scoped(cond, renames, shadowed, spans);
            rewrite_block_scoped(body, renames, shadowed, spans);
        }
        Stmt::If(chain) => {
            rewrite_expr_scoped(&mut chain.cond, renames, shadowed, spans);
            rewrite_block_scoped(&mut chain.then, renames, shadowed, spans);
            match chain.else_.as_deref_mut() {
                Some(ElseBranch::Block(block)) => {
                    rewrite_block_scoped(block, renames, shadowed, spans);
                }
                Some(ElseBranch::If(next)) => {
                    let mut wrapped = Stmt::If(next.clone());
                    rewrite_stmt_scoped(&mut wrapped, renames, shadowed, spans);
                    if let Stmt::If(updated) = wrapped {
                        *next = updated;
                    }
                }
                None => {}
            }
        }
        Stmt::Match(m) => {
            rewrite_expr_scoped(&mut m.scrutinee, renames, shadowed, spans);
            for arm in &mut m.arms {
                rewrite_block_scoped(&mut arm.body, renames, shadowed, spans);
            }
        }
        Stmt::Process(process) => rewrite_block_scoped(&mut process.body, renames, shadowed, spans),
        other => {
            crate::syntax::walk::walk_stmt(other, &mut |e| {
                rewrite_member(e, renames, shadowed, spans)
            });
        }
    }
}

/// A `let` of a signal: typed, not an instance or an array of them, and not
/// a `static`.
fn is_signal(declaration: &LetDecl, is_entity: &dyn Fn(&Path) -> bool) -> bool {
    let Some(ty) = &declaration.ty else {
        return false;
    };
    !declaration.is_static && head(ty).is_none_or(|path| !is_entity(path))
}

/// The named type at the head of a type, through arrays and arguments.
fn head(ty: &Type) -> Option<&Path> {
    match ty {
        Type::Path(path) => Some(path),
        Type::Indexed { base, .. } | Type::Generic { base, .. } => head(base),
        Type::View { target, .. } => head(target),
        Type::Tuple { .. } => None,
    }
}
