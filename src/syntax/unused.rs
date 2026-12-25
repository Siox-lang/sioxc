//! The `unused_variable` lint (W-P023), rustc's `unused_variables`: a `let` of
//! a function or process, a value parameter, a name a pattern binds or a loop
//! variable that nothing reads.
//!
//! It walks the expanded modules before any pass rewrites them, so a pattern's
//! names are still written in the pattern and nothing the compiler generates
//! is among them. Names are lexical, so a scope stack is all it needs.
//!
//! - Any mention is a read, except being assigned as a whole (`x = 1;`), which
//!   gets rustc's other message: "assigned to, but never used".
//! - A read counts wherever it stands: a process repeats, so a register read
//!   only above its assignment is read.
//! - An assigned parameter is used, as it writes through to the argument.
//! - `_x` is meant to be unused. So is what another module's macro declares.
//! - Entity-level `let`s and generate loops are not variables: they are
//!   signals, instances and hierarchy, which have lints of their own.

use crate::diag::{codes, Applicability, Diagnostic, DiagnosticSink, FileId, Span, SuggestionEdit};
use crate::syntax::ast::*;
use crate::syntax::sum;
use crate::syntax::walk::{self, Visit};
use std::collections::HashMap;

/// Hold a warning for every unused variable in `modules`; see
/// [`DiagnosticSink::hold`].
pub(crate) fn lint(modules: &mut [Module], sink: &mut DiagnosticSink) {
    for module in modules {
        if sink.is_silenced(module.span.file) {
            continue;
        }
        let mut names = Names::default();
        for item in &mut module.items {
            names.item(item);
        }
        for warning in names.warnings(module.span.file) {
            sink.hold(warning);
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
}

/// A name of a scope, and whether its declaration was passed.
struct Binding {
    variable: usize,
    is_declared: bool,
}

#[derive(Default)]
struct Names {
    variables: Vec<Variable>,
    /// Innermost last.
    scopes: Vec<Vec<Binding>>,
}

impl Names {
    fn item(&mut self, item: &mut Item) {
        match item {
            Item::Fn(function) => self.function(function),
            Item::Const(constant) => walk::visit_expr(&mut constant.value, self),
            Item::Trait(declaration) => {
                for function in &mut declaration.items {
                    self.function(function);
                }
            }
            Item::Impl(implementation) => {
                for member in &mut implementation.items {
                    self.member(member);
                }
            }
            _ => {}
        }
    }

    fn member(&mut self, member: &mut ImplItem) {
        match member {
            ImplItem::Fn(function) => self.function(function),
            ImplItem::Process(process) => self.block(&mut process.body),
            ImplItem::Stmt(statement) => self.structural(statement),
            ImplItem::Block(block) => {
                for member in &mut block.items {
                    self.member(member);
                }
            }
            _ => walk::visit_impl_item(member, self),
        }
    }

    /// A statement of an entity's body: only what is inside its processes and
    /// expressions has variables.
    fn structural(&mut self, statement: &mut Stmt) {
        match statement {
            Stmt::Process(process) => self.block(&mut process.body),
            Stmt::For { range, body, .. } => {
                walk::visit_expr(range, self);
                self.structural_block(body);
            }
            Stmt::If(chain) => self.structural_if(chain),
            Stmt::Let(_) | Stmt::Assign { .. } | Stmt::Expr(_) => walk::visit_stmt(statement, self),
            _ => self.statement(statement),
        }
    }

    fn structural_block(&mut self, block: &mut Block) {
        for statement in &mut block.stmts {
            self.structural(statement);
        }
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
        let Some(body) = &mut function.body else {
            return;
        };
        let mut scope = Vec::new();
        for name in function.params.iter().filter_map(|p| p.name.as_ref()) {
            let variable = self.declare(name);
            self.variables[variable].is_parameter = true;
            scope.push(Binding {
                variable,
                is_declared: true,
            });
        }
        self.scopes.push(scope);
        if let Some(result) = &mut function.ret {
            walk::visit_type(result, self);
        }
        for ty in function.params.iter_mut().filter_map(|p| p.ty.as_mut()) {
            walk::visit_type(ty, self);
        }
        self.block(body);
        self.scopes.pop();
    }

    fn block(&mut self, block: &mut Block) {
        let mut scope = Vec::new();
        for statement in &block.stmts {
            if let Stmt::Let(declaration) = statement {
                scope.push(Binding {
                    variable: self.declare(&declaration.name),
                    is_declared: false,
                });
            }
        }
        self.scopes.push(scope);
        let mut next = 0;
        for statement in &mut block.stmts {
            self.statement(statement);
            if matches!(statement, Stmt::Let(_)) {
                self.scopes.last_mut().expect("the block's own")[next].is_declared = true;
                next += 1;
            }
        }
        self.scopes.pop();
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
                self.scopes.push(vec![Binding {
                    variable,
                    is_declared: true,
                }]);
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
            self.scopes.push(Vec::new());
            self.pattern(&mut arm.pattern, false);
            self.block(&mut arm.body);
            self.scopes.pop();
        }
    }

    /// The names a pattern binds and reads. A bare name binds as the field of
    /// a variant, alone or in a tuple of names; elsewhere it is a constant.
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
                let binds = is_field && elems.iter().all(sum::destructures);
                for elem in elems {
                    self.pattern(elem, binds);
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
        for binding in self.scopes.last().expect("the arm's own") {
            let variable = &mut self.variables[binding.variable];
            if variable.name == name.text {
                variable.again.push((name.span, is_field));
                return;
            }
        }
        let variable = self.declare(name);
        self.variables[variable].is_field = is_field;
        self.scopes
            .last_mut()
            .expect("the arm's own")
            .push(Binding {
                variable,
                is_declared: true,
            });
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
        });
        self.variables.len() - 1
    }

    /// What `name` may mean: the nearest declaration above, and each one
    /// below in the scopes up to it, as a block's names are its own from its
    /// start.
    fn lookup(&mut self, name: &str, mut found: impl FnMut(&mut Variable)) {
        for scope in self.scopes.iter().rev() {
            for binding in scope.iter().rev() {
                let variable = &mut self.variables[binding.variable];
                if variable.name == name {
                    found(variable);
                    if binding.is_declared {
                        return;
                    }
                }
            }
        }
    }

    fn path(&mut self, path: &Path) {
        if let Some(name) = path.segments.first() {
            self.lookup(&name.text, |variable| variable.is_read = true);
        }
    }

    /// An assignment's target: a whole name is not read, a part of one is.
    fn assigned(&mut self, target: &mut Expr) {
        match target {
            Expr::Path(path) if path.segments.len() == 1 => {
                let span = path.span;
                self.lookup(&path.segments[0].text, |variable| {
                    // `let (a, b) = v;` is its declarations and an assignment
                    // at their names.
                    if variable.span != span {
                        variable.assigned.push(span);
                    }
                });
            }
            Expr::Tuple { elems: parts, .. } | Expr::Concat { parts, .. } => {
                for part in parts {
                    self.assigned(part);
                }
            }
            _ => walk::visit_expr(target, self),
        }
    }

    /// What to say of the module in `file`. Code a macro repeats is one
    /// variable, read if one of its expansions reads it.
    fn warnings(self, file: FileId) -> Vec<Diagnostic> {
        let mut first: HashMap<(u32, u32), usize> = HashMap::new();
        let mut merged: Vec<Variable> = Vec::new();
        for variable in self.variables {
            if variable.span.file != file || variable.name.starts_with('_') {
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
            _ => {}
        }
        true
    }

    fn ty(&mut self, ty: &mut Type) {
        if let Type::Path(path) = ty {
            self.path(path);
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
