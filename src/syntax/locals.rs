//! The names of a body: which declaration each one means, and which of them
//! nothing reads.
//!
//! **Scopes.** A `let` is in scope after it, as in Rust: in `let x: T = x + 1;`
//! and above it, `x` is an outer one. Later passes know a block's names from
//! its start, so a `let` with such a mention gets a name of its own here
//! (`x#s1`, which no source can spell, as a macro's `x#1`). A `static let` is
//! known in its whole block, as Rust's `static`.
//!
//! **Signals** and instances are in scope after their `let` too, as in VHDL: in
//! the rest of the implementation, scoped block or generate body it stands in,
//! processes and nested bodies included. Above it, the name is unknown
//! (E-P001), for an attribute bound to it too. Where a process runs has no part in it, nor has a label.
//!
//! **The `unused_variable` lint** (W-P023), rustc's `unused_variables`: a `let`
//! of a function or process, a value parameter, a name a pattern binds or a
//! loop variable that nothing reads. The walk sees the expanded modules before
//! any pass rewrites them, so a pattern's names are still written in the
//! pattern and nothing the compiler generates is among them.
//!
//! - Any mention is a read, except being assigned as a whole (`x = 1;`), which
//!   gets rustc's other message: "assigned to, but never used".
//! - An assigned parameter is used, as it writes through to the argument.
//! - `_x` is meant to be unused. So is what another module's macro declares.
//! - Entity-level `let`s and generate loops are not variables: they are
//!   signals, instances and hierarchy, which have lints of their own.

use crate::diag::{
    codes, Applicability, Diagnostic, DiagnosticSink, FileId, SourceMap, Span, SuggestionEdit,
};
use crate::syntax::ast::*;
use crate::syntax::order::{self, Order, Role};
use crate::syntax::sum;
use crate::syntax::walk::{self, Visit};
use std::collections::{HashMap, HashSet};

/// Give each `let` that hides a name read above it a name of its own, report
/// signals used above theirs and [items](order) above their declaration, take
/// out forward declarations, and hold a warning for every unused variable; see
/// [`DiagnosticSink::hold`]. `sources` has the text that a fix moves.
pub(crate) fn resolve(modules: &mut [Module], sources: &SourceMap, sink: &mut DiagnosticSink) {
    for at in 0..modules.len() {
        if sink.is_silenced(modules[at].span.file) {
            continue;
        }
        let order = Order::of(modules, at);
        let module = &mut modules[at];
        let names = Names::of(module, order);
        let text = sources.get(module.span.file).map_or("", |it| &it.text);
        names.order.report(text, sink);
        names.report_above(text, sink);
        order::take_forward(module, sink);
        for warning in names.warnings(module.span.file) {
            sink.hold(warning);
        }
    }
}

/// Put the items of an expanded `module` above what uses them, as its source
/// has to have them: the passes add theirs at the end, and forward
/// declarations are gone.
pub(crate) fn in_order(module: &mut Module) {
    // ponytail: a walk for each change, for a dump; sort once if it is slow.
    for _ in 0..=module.items.len() * 2 {
        let order = Order::of(std::slice::from_ref(module), 0);
        let names = Names::of(&mut module.clone(), order);
        if !names.order.settle(module) {
            break;
        }
    }
}

/// One declared variable.
struct Variable {
    name: String,
    span: Span,
    /// `Write { addr }`: a name that is also the field it takes.
    is_field: bool,
    /// The same name in the other alternatives of a pattern: `A(x) | B(x)`.
    /// Whether each is a field, too.
    again: Vec<(Span, bool)>,
    is_parameter: bool,
    is_read: bool,
    /// The names where it is assigned as a whole.
    assigned: Vec<Span>,
    /// Its name in later passes, where an outer one of its name is mentioned
    /// in its block above it.
    renamed: Option<String>,
    /// A `let` outside processes: a signal or an instance.
    is_signal: bool,
    /// Where its `let` is, and whether that names nothing declared since its
    /// first use above it.
    declaration: Option<(Span, bool)>,
    /// Its uses above its `let` that no outer name answers to, each with the
    /// statement or member of the `let`'s own body that it is in.
    above: Vec<(Span, Span)>,
}

/// A name of a scope, and whether its declaration was passed.
struct Binding {
    variable: usize,
    is_declared: bool,
}

/// The names of a body, in their order.
#[derive(Default)]
struct Scope {
    bindings: Vec<Binding>,
    /// The places in `bindings` of each name.
    named: HashMap<String, Vec<usize>>,
    /// Names that are no variables and hide the module's: type parameters,
    /// associated types and a block's imports.
    others: HashSet<String>,
    /// The statement or member that the walk is in.
    current: Option<Span>,
}

#[derive(Default)]
struct Names {
    variables: Vec<Variable>,
    /// Innermost last.
    scopes: Vec<Scope>,
    renames: usize,
    /// The variables mentioned so far.
    mentioned: Vec<usize>,
    /// The module's items, and what names them.
    order: Order,
}

impl Names {
    /// What `module` names, its renamed locals written into it.
    fn of(module: &mut Module, order: Order) -> Self {
        let mut names = Names {
            order,
            ..Names::default()
        };
        for (at, item) in module.items.iter_mut().enumerate() {
            names.order.place = (at, None);
            names.item(item);
        }
        names
    }

    fn item(&mut self, item: &mut Item) {
        let others = match item {
            Item::Struct(it) => params(&it.params),
            Item::View(it) => params(&it.params),
            Item::Enum(it) => params(&it.params),
            Item::Entity(it) => params(&it.params),
            Item::Trait(it) => params(&it.params),
            Item::Impl(it) => {
                let types = it.items.iter().filter_map(|member| match member {
                    ImplItem::Type { name, .. } => Some(name.text.clone()),
                    _ => None,
                });
                params(&it.params).into_iter().chain(types).collect()
            }
            Item::Using(Using {
                kind: UsingKind::Alias { params: it, .. },
                ..
            }) => params(it),
            _ => HashSet::new(),
        };
        self.scopes.push(Scope {
            others,
            ..Scope::default()
        });
        match item {
            Item::Fn(function) => self.function(function),
            Item::Trait(declaration) => {
                walk::visit_params(&mut declaration.params, self);
                for function in &mut declaration.items {
                    self.function(function);
                }
            }
            Item::Impl(implementation) => {
                walk::visit_params(&mut implementation.params, self);
                walk::visit_type(&mut implementation.target, self);
                if let Some(path) = &implementation.trait_ {
                    self.order.path(path, Role::Type);
                }
                for argument in &mut implementation.trait_args {
                    walk::visit_generic_arg(argument, self);
                }
                self.members(&mut implementation.items);
            }
            Item::Using(Using {
                kind: UsingKind::Import { base, .. },
                ..
            }) => self.order.path(base, Role::Type),
            Item::AttrBinding(binding) => {
                self.order.attribute(&binding.name.segments[0]);
                if let Some(object) = &binding.object {
                    let segments = vec![object.clone()];
                    let span = object.span;
                    self.order.path(&Path { segments, span }, Role::Type);
                }
                walk::visit_expr(&mut binding.value, self);
            }
            _ => walk::visit_item(item, self),
        }
        self.scopes.pop();
    }

    /// An implementation's members or a scoped block's.
    fn members(&mut self, members: &mut [ImplItem]) {
        self.scopes.push(Scope::default());
        for member in members.iter() {
            if let ImplItem::Let(declaration) = member {
                self.declare_signal(&declaration.name);
            }
        }
        let mut next = 0;
        let is_root = self.order.place.1.is_none();
        for (at, member) in members.iter_mut().enumerate() {
            if is_root {
                self.order.place.1 = Some(at);
            }
            let mentioned = self.mentioned.len();
            self.enter_statement(crate::syntax::pretty::impl_item_span(member));
            self.member(member);
            if let ImplItem::Let(declaration) = member {
                self.declared(next, declaration, mentioned);
                next += 1;
            }
        }
        if is_root {
            self.order.place.1 = None;
        }
        self.scopes.pop();
    }

    fn declare_signal(&mut self, name: &Ident) {
        let variable = self.declare(name);
        self.variables[variable].is_signal = true;
        self.bind_in_scope(variable, false);
    }

    /// Bind `variable` in the innermost scope.
    fn bind_in_scope(&mut self, variable: usize, is_declared: bool) {
        let scope = self.scopes.last_mut().expect("the body's own");
        let name = self.variables[variable].name.clone();
        (scope.named.entry(name).or_default()).push(scope.bindings.len());
        scope.bindings.push(Binding {
            variable,
            is_declared,
        });
    }

    fn enter_statement(&mut self, span: Span) {
        self.scopes.last_mut().expect("the body's own").current = Some(span);
    }

    /// The walk passed `declaration`, the `let` at place `next` of its scope,
    /// before which `mentioned` variables were mentioned.
    fn declared(&mut self, next: usize, declaration: &LetDecl, mentioned: usize) {
        let binding = &mut self.scopes.last_mut().expect("the body's own").bindings[next];
        binding.is_declared = true;
        let variable = binding.variable;
        let above = self.variables[variable].above.first();
        let since = above.map_or(u32::MAX, |(_, user)| user.start);
        let movable =
            (self.mentioned[mentioned..].iter()).all(|&it| self.variables[it].span.start < since);
        self.variables[variable].declaration = Some((declaration.span, movable));
    }

    fn member(&mut self, member: &mut ImplItem) {
        match member {
            ImplItem::Fn(function) => self.function(function),
            ImplItem::Process(process) => self.block(&mut process.body),
            ImplItem::Stmt(statement) => self.structural(statement),
            ImplItem::Block(block) => self.members(&mut block.items),
            ImplItem::AttrBinding(binding) => {
                // What it is on is named as in any other use.
                if let Some(object) = &binding.object {
                    self.lookup(&mut object.clone());
                }
                self.order.attribute(&binding.name.segments[0]);
                walk::visit_impl_item(member, self);
            }
            _ => walk::visit_impl_item(member, self),
        }
    }

    /// A statement of an entity's body: only what is inside its processes and
    /// expressions has variables.
    fn structural(&mut self, statement: &mut Stmt) {
        match statement {
            Stmt::Process(process) => self.block(&mut process.body),
            Stmt::For {
                var, range, body, ..
            } => {
                walk::visit_expr(range, self);
                let variable = self.declare(var);
                self.variables[variable].is_signal = true;
                self.scopes.push(Scope::default());
                self.bind_in_scope(variable, true);
                self.structural_block(body);
                self.scopes.pop();
            }
            Stmt::If(chain) => self.structural_if(chain),
            Stmt::Let(_) | Stmt::Assign { .. } | Stmt::Expr(_) => walk::visit_stmt(statement, self),
            _ => self.statement(statement),
        }
    }

    fn structural_block(&mut self, block: &mut Block) {
        self.scopes.push(Scope::default());
        for statement in &block.stmts {
            if let Stmt::Let(declaration) = statement {
                self.declare_signal(&declaration.name);
            }
        }
        let mut next = 0;
        for statement in &mut block.stmts {
            let mentioned = self.mentioned.len();
            self.enter_statement(stmt_span(statement));
            self.structural(statement);
            if let Stmt::Let(declaration) = statement {
                self.declared(next, declaration, mentioned);
                next += 1;
            }
        }
        self.scopes.pop();
    }

    fn structural_if(&mut self, chain: &mut IfStmt) {
        walk::visit_expr(&mut chain.cond, self);
        self.structural_block(&mut chain.then);
        match chain.else_.as_deref_mut() {
            Some(ElseBranch::Block(block)) => self.structural_block(block),
            Some(ElseBranch::If(next)) => self.structural_if(next),
            None => {}
        }
    }

    fn function(&mut self, function: &mut FnDecl) {
        self.scopes.push(Scope {
            others: params(&function.generics),
            ..Scope::default()
        });
        let signature = std::mem::replace(&mut self.order.in_signature, true);
        walk::visit_params(&mut function.generics, self);
        let Some(body) = &mut function.body else {
            let names = function.params.iter().filter_map(|it| it.name.as_ref());
            let scope = self.scopes.last_mut().expect("the function's own");
            scope.others.extend(names.map(|it| it.text.clone()));
            let types = function.params.iter_mut().filter_map(|it| it.ty.as_mut());
            for ty in types.chain(&mut function.ret) {
                walk::visit_type(ty, self);
            }
            self.order.in_signature = signature;
            self.scopes.pop();
            return;
        };
        for name in function.params.iter().filter_map(|p| p.name.as_ref()) {
            let variable = self.declare(name);
            self.variables[variable].is_parameter = true;
            self.bind_in_scope(variable, true);
        }
        if let Some(result) = &mut function.ret {
            walk::visit_type(result, self);
        }
        for ty in function.params.iter_mut().filter_map(|p| p.ty.as_mut()) {
            walk::visit_type(ty, self);
        }
        self.order.in_signature = signature;
        self.block(body);
        self.scopes.pop();
    }

    fn block(&mut self, block: &mut Block) {
        self.scopes.push(Scope::default());
        for statement in &block.stmts {
            if let Stmt::Let(declaration) = statement {
                let variable = self.declare(&declaration.name);
                self.bind_in_scope(variable, declaration.is_static);
            }
            if let Stmt::Use(Using {
                kind: UsingKind::Import { base, names },
                ..
            }) = statement
            {
                self.order.path(base, Role::Type);
                let scope = self.scopes.last_mut().expect("the block's own");
                let names = names.iter().map(|it| it.binding().text.clone());
                scope.others.extend(names);
            }
        }
        let mut next = 0;
        for statement in &mut block.stmts {
            let mentioned = self.mentioned.len();
            self.enter_statement(stmt_span(statement));
            self.statement(statement);
            if let Stmt::Let(declaration) = statement {
                self.declared(next, declaration, mentioned);
                let scope = self.scopes.last().expect("the block's own");
                let variable = scope.bindings[next].variable;
                if let Some(name) = &self.variables[variable].renamed {
                    declaration.name.text.clone_from(name);
                }
                next += 1;
            }
        }
        self.scopes.pop();
        // Known in the whole block, and so declared at its start.
        let is_static = |it: &Stmt| matches!(it, Stmt::Let(it) if it.is_static);
        block.stmts.sort_by_key(|statement| !is_static(statement));
    }

    fn statement(&mut self, statement: &mut Stmt) {
        match statement {
            Stmt::Assign {
                target,
                value,
                after,
                ..
            } => {
                self.assigned(target);
                walk::visit_expr(value, self);
                if let Some(after) = after {
                    walk::visit_expr(after, self);
                }
            }
            Stmt::If(chain) => self.if_chain(chain),
            Stmt::Match(selection) => {
                walk::visit_expr(&mut selection.scrutinee, self);
                self.arms(&mut selection.arms);
            }
            Stmt::For {
                var, range, body, ..
            } => {
                walk::visit_expr(range, self);
                let variable = self.declare(var);
                self.scopes.push(Scope::default());
                self.bind_in_scope(variable, true);
                self.block(body);
                self.scopes.pop();
            }
            Stmt::While { cond, body, .. } => {
                walk::visit_expr(cond, self);
                self.block(body);
            }
            Stmt::Process(process) => self.block(&mut process.body),
            Stmt::Let(_) | Stmt::Use(_) | Stmt::Expr(_) | Stmt::Return { .. } => {
                walk::visit_stmt(statement, self);
            }
        }
    }

    fn if_chain(&mut self, chain: &mut IfStmt) {
        walk::visit_expr(&mut chain.cond, self);
        self.block(&mut chain.then);
        match chain.else_.as_deref_mut() {
            Some(ElseBranch::Block(block)) => self.block(block),
            Some(ElseBranch::If(next)) => self.if_chain(next),
            None => {}
        }
    }

    fn arms(&mut self, arms: &mut [MatchArm]) {
        for arm in arms {
            self.scopes.push(Scope::default());
            self.pattern(&mut arm.pattern, false);
            self.block(&mut arm.body);
            self.scopes.pop();
        }
    }

    /// The names a pattern binds and reads. A bare name binds as the field of
    /// a variant, alone or in a tuple; elsewhere it is none.
    fn pattern(&mut self, pattern: &mut Pattern, is_field: bool) {
        if let (true, Some(name)) = (is_field, sum::bound_name(pattern)) {
            return self.bind(name, false);
        }
        match pattern {
            Pattern::Path(path) => self.path(path),
            Pattern::Or { alts, .. } => {
                for alternative in alts {
                    self.pattern(alternative, is_field);
                }
            }
            Pattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern(elem, is_field);
                }
            }
            Pattern::Variant { path, fields, .. } => {
                self.path(path);
                match fields {
                    VariantPatterns::Tuple(elems) => {
                        for elem in elems {
                            self.pattern(elem, true);
                        }
                    }
                    VariantPatterns::Struct { fields, .. } => {
                        for (field, pattern) in fields {
                            match pattern {
                                Pattern::Path(path) if path.span == field.span => {
                                    self.bind(field, true);
                                }
                                _ => self.pattern(pattern, true),
                            }
                        }
                    }
                }
            }
            Pattern::Bounds { lo, hi, .. } => {
                for bound in [lo, hi].into_iter().flatten() {
                    walk::visit_expr(bound, self);
                }
            }
            Pattern::Wildcard
            | Pattern::BitPattern { .. }
            | Pattern::Range { .. }
            | Pattern::CharLit { .. } => {}
        }
    }

    /// Bind a pattern's name in the arm's scope, once for `A(x) | B(x)`.
    fn bind(&mut self, name: &Ident, is_field: bool) {
        for binding in &self.scopes.last().expect("the arm's own").bindings {
            let variable = &mut self.variables[binding.variable];
            if variable.name == name.text {
                variable.again.push((name.span, is_field));
                return;
            }
        }
        let variable = self.declare(name);
        self.variables[variable].is_field = is_field;
        self.bind_in_scope(variable, true);
    }

    fn declare(&mut self, name: &Ident) -> usize {
        self.variables.push(Variable {
            name: name.text.clone(),
            span: name.span,
            is_field: false,
            again: Vec::new(),
            is_parameter: false,
            is_read: false,
            assigned: Vec::new(),
            renamed: None,
            is_signal: false,
            declaration: None,
            above: Vec::new(),
        });
        self.variables.len() - 1
    }

    /// The declaration `name` means: the nearest one above it. A `let` below
    /// it in a block on the way gets another name.
    fn lookup(&mut self, name: &mut Ident) -> Option<&mut Variable> {
        // The nearest `let` below the mention, and what is in between.
        let mut below = None;
        for (scope, binding) in (self.scopes.iter().rev()).flat_map(|scope| {
            (scope.named.get(&name.text).into_iter().flatten().rev())
                .map(move |&at| (scope, &scope.bindings[at]))
        }) {
            let variable = &mut self.variables[binding.variable];
            if binding.is_declared {
                self.mentioned.push(binding.variable);
                if let Some(renamed) = &variable.renamed {
                    name.text.clone_from(renamed);
                }
                return Some(&mut self.variables[binding.variable]);
            }
            if below.is_none() {
                below = scope.current.map(|user| (binding.variable, user));
            }
            if variable.renamed.is_none() && !variable.is_signal {
                self.renames += 1;
                variable.renamed = Some(format!("{}#s{}", name.text, self.renames));
            }
        }
        if let Some((variable, user)) = below {
            self.mentioned.push(variable);
            self.variables[variable].above.push((name.span, user));
        }
        None
    }

    fn path(&mut self, path: &mut Path) {
        let Some(name) = path.segments.first_mut() else {
            return;
        };
        if let Some(variable) = self.lookup(name) {
            variable.is_read = true;
            return;
        }
        self.item_path(path, Role::Value);
    }

    /// A path that no variable answers to.
    fn item_path(&mut self, path: &Path, role: Role) {
        let first = path.segments.first().map(|it| &it.text);
        let is_other = |name| self.scopes.iter().any(|it| it.others.contains(name));
        if !first.is_some_and(is_other) {
            self.order.path(path, role);
        }
    }

    /// An assignment's target: a whole name is not read, a part of one is.
    fn assigned(&mut self, target: &mut Expr) {
        match target {
            Expr::Path(path) if path.segments.len() == 1 => {
                let span = path.span;
                // `let (a, b) = v;` is its declarations and an assignment at
                // their names.
                if let Some(variable) = self.lookup(&mut path.segments[0]) {
                    if variable.span != span {
                        variable.assigned.push(span);
                    }
                }
            }
            Expr::Tuple { elems: parts, .. } | Expr::Concat { parts, .. } => {
                for part in parts {
                    self.assigned(part);
                }
            }
            _ => walk::visit_expr(target, self),
        }
    }

    /// Report each signal that is used above its `let`, at its first use, and
    /// say where the `let` is of a local, which is unknown there if nothing
    /// outside the body has its name. `text` is the module's.
    fn report_above(&self, text: &str, sink: &mut DiagnosticSink) {
        let mut reports = Vec::new();
        for variable in &self.variables {
            let Some((declaration, movable)) = variable.declaration else {
                continue;
            };
            for (at, &(name, user)) in variable.above.iter().enumerate() {
                let fix = (at == 0 && movable).then(|| moved(text, user, declaration));
                let say = |error: Diagnostic| {
                    if declaration.start <= name.start && name.end <= declaration.end {
                        return error.help("a `let` is in scope after it, not in its own value");
                    }
                    error
                        .label(variable.span, "declared here, below its use")
                        .help("declare it above: a `let` is in scope after it")
                        .suggest_edits(
                            fix.flatten().unwrap_or_default(),
                            Applicability::MachineApplicable,
                        )
                };
                if !variable.is_signal {
                    sink.expect_unknown(name, say(Diagnostic::error("")));
                } else if at == 0 {
                    let message = format!("unknown value `{}`", variable.name);
                    let error = Diagnostic::error(message).with_code(codes::UNKNOWN_NAME);
                    reports.push(say(error.at(name)));
                }
            }
        }
        reports.sort_by_key(|it| it.primary.map(|at| (at.file.0, at.start, at.expansion)));
        for report in reports {
            sink.emit(report);
        }
    }

    /// What to say of the module in `file`. Code a macro repeats is one
    /// variable, read if one of its expansions reads it.
    fn warnings(self, file: FileId) -> Vec<Diagnostic> {
        let mut first: HashMap<(u32, u32), usize> = HashMap::new();
        let mut merged: Vec<Variable> = Vec::new();
        for variable in self.variables {
            let is_lint = !variable.is_signal && !variable.name.starts_with('_');
            if variable.span.file != file || !is_lint {
                continue;
            }
            let place = (variable.span.start, variable.span.end);
            let index = *first.entry(place).or_insert(merged.len());
            match merged.get_mut(index) {
                Some(known) => {
                    known.is_read |= variable.is_read;
                    known.assigned.extend(variable.assigned);
                }
                None => merged.push(variable),
            }
        }
        (merged.into_iter())
            .filter(|v| !v.is_read && (v.assigned.is_empty() || !v.is_parameter))
            .map(|v| v.warning())
            .collect()
    }
}

/// The edits that move the `let` at `declaration` above `user`, both of a
/// module's `text`. `None` where a directive or comment in front of either
/// would end up elsewhere, or a macro made one.
fn moved(text: &str, user: Span, declaration: Span) -> Option<Vec<SuggestionEdit>> {
    if user.expansion != 0 || declaration.expansion != 0 || user.file != declaration.file {
        return None;
    }
    let alone = |at: u32| {
        let before = text.get(..at as usize)?.trim_end();
        before.ends_with([';', '{', '}']).then_some(before.len())
    };
    alone(user.start)?;
    let start = alone(declaration.start)?;
    let rest = text.get(declaration.end as usize..)?.lines().next()?;
    let comment = rest.trim_start().starts_with("//");
    let end = declaration.end as usize + if comment { rest.len() } else { 0 };
    let source = text.get(declaration.start as usize..end)?;
    if !source.starts_with("let") {
        return None;
    }
    let line = text[..user.start as usize].rsplit('\n').next()?;
    let gap = match line.trim().is_empty() {
        true => format!("\n{line}"),
        false if comment => return None,
        false => " ".to_string(),
    };
    let edit = |start: u32, end: u32, replacement| SuggestionEdit {
        span: Span::new(user.file, start..end),
        replacement,
    };
    Some(vec![
        edit(user.start, user.start, format!("{source}{gap}")),
        edit(start as u32, end as u32, String::new()),
    ])
}

fn params(params: &Params) -> HashSet<String> {
    (params.params.iter().map(|it| it.name.text.clone())).collect()
}

/// Every name an expression or type mentions; a `match` in an expression has
/// scopes of its own.
impl Visit for Names {
    fn expr(&mut self, expression: &mut Expr) -> bool {
        match expression {
            Expr::Path(path) => self.path(path),
            Expr::Match {
                scrutinee, arms, ..
            } => {
                walk::visit_expr(scrutinee, self);
                self.arms(arms);
                return false;
            }
            // A call names a function, whatever local has its name:
            // `let max: integer = max(a, b);`.
            Expr::Call {
                callee,
                type_args,
                qualifier,
                args,
                bang,
                ..
            } if matches!(callee.as_ref(), Expr::Path(_)) => {
                // `print!` is built in by now, whatever `print` is.
                if let (Expr::Path(path), false) = (callee.as_ref(), *bang) {
                    self.item_path(path, Role::Call);
                }
                for argument in type_args {
                    walk::visit_generic_arg(argument, self);
                }
                if let Some(qualifier) = qualifier {
                    walk::visit_type(qualifier, self);
                }
                for argument in args {
                    walk::visit_expr(argument, self);
                }
                return false;
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field, .. } = callee.as_ref() {
                    if matches!(base.as_ref(), Expr::Path(path) if path.is_name("self")) {
                        self.order.member(field);
                    }
                }
            }
            Expr::SysAttr { attr, .. } => self.order.attribute(attr),
            _ => {}
        }
        true
    }

    /// An argument of a type may read a value (`Word<x::length>`, `Word<N>`).
    /// A name alone may be a type's as well, whatever local has it.
    fn ty(&mut self, ty: &mut Type) {
        let path = match ty {
            Type::Path(path) => path,
            Type::View { view, .. } => return self.item_path(view, Role::Type),
            _ => return,
        };
        match path.segments.as_slice() {
            [name] => {
                let nearest = self.scopes.iter().rev().find_map(|scope| {
                    let &at = scope.named.get(&name.text)?.first()?;
                    Some(scope.bindings[at].variable)
                });
                if let Some(variable) = nearest {
                    self.variables[variable].is_read = true;
                    self.mentioned.push(variable);
                } else {
                    self.item_path(path, Role::Type);
                }
            }
            _ => self.path(path),
        }
    }
}

impl Variable {
    fn warning(self) -> Diagnostic {
        // A macro's own names carry the number of the expansion.
        let name = self.name.split('#').next().unwrap_or_default();
        let message = if self.assigned.is_empty() {
            format!("unused variable: `{name}`")
        } else {
            format!("variable `{name}` is assigned to, but never used")
        };
        let warning = Diagnostic::warning(message)
            .with_code(codes::UNUSED_VARIABLE)
            .at(self.span);
        if !self.assigned.is_empty() {
            return warning.help(format!(
                "remove it, or name it `_{name}` if this is intentional"
            ));
        }
        let rename = |is_field: bool| match is_field {
            true => format!("{name}: _"),
            false => format!("_{name}"),
        };
        let help = match self.is_field {
            true => "ignore the field",
            false => "if this is intentional, prefix it with an underscore",
        };
        let edits = std::iter::once((self.span, self.is_field))
            .chain(self.again)
            .map(|(span, is_field)| SuggestionEdit {
                span,
                replacement: rename(is_field),
            })
            .collect();
        warning
            .help(format!("{help}: `{}`", rename(self.is_field)))
            .suggest_edits(edits, Applicability::MachineApplicable)
    }
}
