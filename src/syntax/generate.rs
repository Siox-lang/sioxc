//! Signals declared in a generate `for` or `if` (VHDL's signals in a
//! `generate` block): a `let` in a generate body that a process of the body
//! uses is a signal of that scope, not a temporary (a process wrote the
//! temporary to no effect). One the concurrent statements alone use stays
//! an immediate block local. Before scoped blocks are flattened, this pass
//! hoists each signal to the implementation, so every later stage sees an
//! ordinary signal:
//!
//! - in a generate `for`, one signal per iteration: `let r: T` becomes an
//!   array over the loop's range, `T[a..b]`, and `r` in the body reads
//!   `r[k]`; nested loops add a dimension each (`r[i][j]`);
//! - in a generate `if`, one signal, whichever branch declares it;
//! - a labelled generate names its signals through the label, as a labelled
//!   scoped block does: `stages: for k in 0..1 { let r .. }` declares
//!   `stages.r`, its element `stages.r[k]`.
//!
//! A generate's signals are private to it, as a process's locals are to the
//! process: naming one outside the generate is an error, and so is a second
//! signal of the same name in the implementation (an unlabelled generate
//! adds no level to its names, as with its instances). An instance
//! (`let s: Stage = ..`) is left to the generate's instance handling, and an
//! initializer in a loop is reported: each element would need its own
//! initial value.

use std::collections::{HashMap, HashSet};

use crate::diag::{codes, Diagnostic, DiagnosticSink, FileId, SourceMap, Span};
use crate::syntax::ast::*;

/// A signal hoisted out of a generate body.
struct Hoisted {
    name: String,
    ty: Type,
    value: Option<Expr>,
    span: Span,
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
        let span = Span {
            file,
            start: *next,
            end: *next + 1,
        };
        *next += 1;
        span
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
    let entities: HashSet<String> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            Item::Entity(entity) => Some(entity.name.text.clone()),
            _ => None,
        })
        .collect();
    for module in modules.iter_mut() {
        for item in &mut module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            if !implementation
                .items
                .iter()
                .any(|member| matches!(member, ImplItem::Stmt(Stmt::For { .. } | Stmt::If(_))))
            {
                continue;
            }
            let mut taken: HashMap<String, Span> = implementation
                .items
                .iter()
                .filter_map(|member| match member {
                    ImplItem::Let(declaration) => {
                        Some((declaration.name.text.clone(), declaration.name.span))
                    }
                    _ => None,
                })
                .collect();
            // Each hoisted signal, with the index in `out` of its generate.
            let mut owners: Vec<(String, Span, usize)> = Vec::new();
            let mut out = Vec::with_capacity(implementation.items.len());
            for mut member in std::mem::take(&mut implementation.items) {
                if let ImplItem::Stmt(statement) = &mut member {
                    for hoisted in generate(statement, "", &entities, &mut spans, sink) {
                        if let Some(first) = taken.get(&hoisted.name) {
                            sink.emit(
                                Diagnostic::error(format!(
                                    "two signals are both named `{}`",
                                    hoisted.name
                                ))
                                .with_code(codes::DUPLICATE_ITEM)
                                .at(hoisted.span)
                                .label(*first, "the first is here")
                                .help(
                                    "a signal in an unlabelled generate is named in the \
                                     implementation's namespace; rename one, or label the \
                                     generate (`stages: for …`) to give it a scope of its own",
                                ),
                            );
                            // Still its generate's own name, though not hoisted.
                            owners.push((hoisted.name.clone(), hoisted.span, usize::MAX));
                            continue;
                        }
                        taken.insert(hoisted.name.clone(), hoisted.span);
                        owners.push((hoisted.name.clone(), hoisted.span, usize::MAX));
                        let name = Ident {
                            text: hoisted.name,
                            span: hoisted.span,
                        };
                        out.push(ImplItem::Let(LetDecl {
                            attrs: Vec::new(),
                            name,
                            ty: Some(hoisted.ty),
                            value: hoisted.value,
                            is_static: false,
                            span: hoisted.span,
                        }));
                    }
                }
                // The hoisted lets precede their generate: it lands here.
                for owner in owners.iter_mut().filter(|owner| owner.2 == usize::MAX) {
                    owner.2 = out.len();
                }
                out.push(member);
            }
            private_reads(&mut out, &owners, sink);
            implementation.items = out;
        }
    }
}

/// Report a generate's signal named from outside the generate: bare
/// (`r`, an unlabelled generate's) or through its label (`stages.r`).
fn private_reads(
    items: &mut [ImplItem],
    owners: &[(String, Span, usize)],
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
            let (named, span) = match e {
                Expr::Path(path) => match path.segments.as_slice() {
                    [only] => (only.text.clone(), path.span),
                    _ => return true,
                },
                Expr::Field { base, field, span } => match base.as_ref() {
                    Expr::Path(path) => match path.segments.as_slice() {
                        [label] => (format!("{}.{}", label.text, field.text), *span),
                        _ => return true,
                    },
                    _ => return true,
                },
                _ => return true,
            };
            let Some(owner) = foreign.iter().find(|owner| owner.0 == named) else {
                return true;
            };
            sink.emit(
                Diagnostic::error(format!("`{named}` is private to its generate"))
                    .with_code(codes::PRIVATE_MEMBER)
                    .at(span)
                    .label(owner.1, "declared here")
                    .help(
                        "a generate's signals are private to it; declare the signal outside \
                         the generate and drive it from inside",
                    ),
            );
            // Reported here; name the signal so resolution does not report
            // the label again.
            *e = Expr::Path(Path {
                segments: vec![Ident { text: named, span }],
                span,
            });
            false
        });
    }
}

/// The signals a generate statement declares, hoisted out with their final
/// names and types; its body is rewritten to read them.
fn generate(
    statement: &mut Stmt,
    prefix: &str,
    entities: &HashSet<String>,
    spans: &mut Spans,
    sink: &mut DiagnosticSink,
) -> Vec<Hoisted> {
    match statement {
        Stmt::For {
            label,
            var,
            range,
            body,
            ..
        } => {
            let prefix = scope(prefix, label.as_ref());
            let mut hoisted = body_signals(body, &prefix, true, entities, spans, sink);
            // One element per iteration: `T[a..b]`, read as `name[k]`.
            for signal in &mut hoisted {
                signal.ty = Type::Indexed {
                    base: Box::new(signal.ty.clone()),
                    index: Some(Box::new(range.clone())),
                    span: signal.span,
                };
            }
            let names: HashSet<String> = hoisted.iter().map(|signal| signal.name.clone()).collect();
            index_reads(body, &names, var, spans);
            hoisted
        }
        Stmt::If(chain) => {
            let prefix = scope(prefix, chain.label.as_ref());
            let mut hoisted = body_signals(&mut chain.then, &prefix, false, entities, spans, sink);
            let mut link = chain.else_.as_deref_mut();
            while let Some(branch) = link {
                match branch {
                    ElseBranch::Block(block) => {
                        hoisted.extend(body_signals(block, &prefix, false, entities, spans, sink));
                        link = None;
                    }
                    ElseBranch::If(next) => {
                        hoisted.extend(body_signals(
                            &mut next.then,
                            &prefix,
                            false,
                            entities,
                            spans,
                            sink,
                        ));
                        link = next.else_.as_deref_mut();
                    }
                }
            }
            hoisted
        }
        _ => Vec::new(),
    }
}

/// A label adds a level to the names inside, as a scoped block's does.
fn scope(prefix: &str, label: Option<&Ident>) -> String {
    match label {
        Some(label) => format!("{prefix}{}.", label.text),
        None => prefix.to_string(),
    }
}

/// Take the signals out of one generate body, and those of the generates
/// nested in it, renaming their reads in the body to the hoisted names.
fn body_signals(
    block: &mut Block,
    prefix: &str,
    per_iteration: bool,
    entities: &HashSet<String>,
    spans: &mut Spans,
    sink: &mut DiagnosticSink,
) -> Vec<Hoisted> {
    let mut hoisted = Vec::new();
    let mut renames: HashMap<String, String> = HashMap::new();
    let mut kept = Vec::with_capacity(block.stmts.len());
    // Only a `let` a process of this generate uses is state of the scope:
    // one the concurrent statements alone use stays the immediate block
    // local it was (it may even shadow a port), computed where it stands.
    let mut in_processes = HashSet::new();
    process_names(&mut block.clone(), &mut in_processes);
    for mut statement in std::mem::take(&mut block.stmts) {
        match &mut statement {
            Stmt::Let(declaration)
                if is_signal(declaration, entities)
                    && in_processes.contains(&declaration.name.text) =>
            {
                if per_iteration && declaration.value.is_some() {
                    sink.emit(
                        Diagnostic::error(
                            "a signal in a generate `for` cannot have an initializer yet: each \
                             iteration would need its own initial value",
                        )
                        .with_code(codes::UNSUPPORTED_EXPR)
                        .at(declaration.span)
                        .help("declare it without one and drive it in the loop"),
                    );
                }
                let name = format!("{prefix}{}", declaration.name.text);
                renames.insert(declaration.name.text.clone(), name.clone());
                hoisted.push(Hoisted {
                    name,
                    ty: declaration.ty.clone().expect("checked by is_signal"),
                    value: if per_iteration {
                        None
                    } else {
                        declaration.value.take()
                    },
                    span: declaration.span,
                });
                continue;
            }
            Stmt::For { .. } | Stmt::If(_) => {
                hoisted.extend(generate(&mut statement, prefix, entities, spans, sink));
            }
            _ => {}
        }
        kept.push(statement);
    }
    block.stmts = kept;
    if renames.iter().any(|(old, new)| old != new) {
        for statement in &mut block.stmts {
            crate::syntax::walk::walk_stmt(statement, &mut |e| {
                if let Expr::Path(path) = e {
                    if let [only] = path.segments.as_mut_slice() {
                        if let Some(new) = renames.get(&only.text) {
                            only.text = new.clone();
                        }
                    }
                }
                true
            });
        }
    }
    hoisted
}

/// Every plain name read or written inside a process of a generate body,
/// nested generate bodies included.
fn process_names(block: &mut Block, names: &mut HashSet<String>) {
    for statement in &mut block.stmts {
        match statement {
            Stmt::Process(process) => {
                crate::syntax::walk::walk_block(&mut process.body, &mut |e| {
                    if let Expr::Path(path) = e {
                        if let [only] = path.segments.as_slice() {
                            names.insert(only.text.clone());
                        }
                    }
                    true
                });
            }
            Stmt::For { body, .. } => process_names(body, names),
            Stmt::If(chain) => {
                process_names(&mut chain.then, names);
                let mut link = chain.else_.as_deref_mut();
                while let Some(branch) = link {
                    match branch {
                        ElseBranch::Block(block) => {
                            process_names(block, names);
                            link = None;
                        }
                        ElseBranch::If(next) => {
                            process_names(&mut next.then, names);
                            link = next.else_.as_deref_mut();
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// `name` → `name[var]` for each hoisted signal read in a loop body. A read
/// a nested loop already indexed (`name[j]`) gains this loop's index first:
/// `name[i][j]`.
fn index_reads(body: &mut Block, names: &HashSet<String>, var: &Ident, spans: &mut Spans) {
    if names.is_empty() {
        return;
    }
    for statement in &mut body.stmts {
        crate::syntax::walk::walk_stmt(statement, &mut |e| {
            let Expr::Path(path) = e else {
                return true;
            };
            let [only] = path.segments.as_slice() else {
                return true;
            };
            if !names.contains(&only.text) {
                return true;
            }
            // Later stages key names and types by span: the index and the
            // indexing each take a span of their own.
            let index_span = spans.after(path.span.file);
            let span = spans.after(path.span.file);
            let base = Expr::Path(path.clone());
            *e = Expr::Index {
                base: Box::new(base),
                index: Box::new(Expr::Path(Path {
                    segments: vec![Ident {
                        text: var.text.clone(),
                        span: index_span,
                    }],
                    span: index_span,
                })),
                span,
            };
            false
        });
    }
}

/// A `let` of a signal: typed, not an instance or an array of them, and not
/// a `static`.
fn is_signal(declaration: &LetDecl, entities: &HashSet<String>) -> bool {
    let Some(ty) = &declaration.ty else {
        return false;
    };
    !declaration.is_static && head(ty).is_none_or(|name| !entities.contains(name))
}

/// The named type at the head of a type, through arrays and arguments.
fn head(ty: &Type) -> Option<&str> {
    match ty {
        Type::Path(path) => path.segments.last().map(|segment| segment.text.as_str()),
        Type::Indexed { base, .. } | Type::Generic { base, .. } => head(base),
        Type::View { target, .. } => head(target),
        Type::Tuple { .. } => None,
    }
}
