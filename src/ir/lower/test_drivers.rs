//! A test is a driver of what it declares, as a VHDL testbench is.
//!
//! Each process of a test that assigns a name of the test has a driver of
//! it, and an output of an instance connected to the name is a source too
//! (IEEE 1076, 14.7.2). Where a name has more than one, it becomes a net of
//! the design: each process drives a signal of its own, which starts with
//! what the name is declared with, and the net has what they and the outputs
//! resolve to, or is E-P014 where its type has no `Resolve`. A name with one
//! source stays the test's own storage.
//!
//! A process that assigns a part of a vector drives that part, and one that
//! assigns an element the run picks drives all. Where no part has two sources
//! the name stays the test's own storage too.
//!
//! The source says who writes. A name that is given to a call that may write
//! it, or named by a method of the test, is left as it was: what writes it is
//! not known here. So is a name of more than one signal (a struct, an array of them),
//! and one whose first value is no constant.

use std::collections::BTreeMap;

use super::diagnostics::PlaceStep;
use super::*;
use crate::ir::{TestDriver, TestWriter};
use crate::syntax::walk::Visit;

/// A port bound to a name of a test: its signal, its direction and where it
/// is connected.
pub(super) type TestPort = (SignalId, Option<ast::Direction>, crate::diag::Span);

/// What the source of a test, or of an entity, says its processes write.
#[derive(Default)]
pub(super) struct Written {
    /// The processes that assign the whole of a name, in the order met.
    whole: BTreeMap<String, Vec<TestWriter>>,
    /// The processes that assign a part of a name.
    parts: BTreeMap<String, Vec<TestWriter>>,
    /// A name handed to a call, with the callee and the place among its
    /// arguments: `None` for the receiver.
    passed: Vec<(String, ast::Expr, Option<usize>)>,
    /// Names written in a way that has no driver here, or that a process
    /// declares anew.
    apart: HashSet<String>,
    /// Names connected to a port where an instance is built.
    connected: HashSet<String>,
}

/// The name a place starts from.
pub(super) fn root(place: &ast::Expr) -> Option<&str> {
    match place {
        ast::Expr::Path(path) if path.segments.len() == 1 => Some(&path.segments[0].text),
        ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => root(base),
        _ => None,
    }
}

/// The calls and the names that patterns bind in what one process runs.
struct Calls<'w> {
    written: &'w mut Written,
}

impl Visit for Calls<'_> {
    fn expr(&mut self, expression: &mut ast::Expr) -> bool {
        if let ast::Expr::Call { callee, args, .. } = expression {
            let callee = callee.as_ref();
            if let ast::Expr::Field { base, .. } = callee {
                let receiver = root(base).map(|name| (name.to_string(), callee.clone(), None));
                self.written.passed.extend(receiver);
            }
            for (at, argument) in args.iter().enumerate() {
                let given = root(argument).map(|name| (name.to_string(), callee.clone(), Some(at)));
                self.written.passed.extend(given);
            }
        }
        if let ast::Expr::Construct { args, .. } = expression {
            let values = args.iter().filter_map(|argument| argument.value.as_ref());
            let names = values.filter_map(root).map(str::to_string);
            self.written.connected.extend(names);
        }
        true
    }

    fn pattern(&mut self, pattern: &mut ast::Pattern) {
        if let ast::Pattern::Path(path) = pattern {
            if let [name] = path.segments.as_slice() {
                self.written.apart.insert(name.text.clone());
            }
        }
    }
}

/// Note that `writer` assigns `name`.
fn note(known: &mut BTreeMap<String, Vec<TestWriter>>, name: &str, writer: TestWriter) {
    let writers = known.entry(name.to_string()).or_default();
    if !writers.contains(&writer) {
        writers.push(writer);
    }
}

impl Written {
    /// What the statements, processes and declarations of `impls` write, as
    /// far as the source says, and the names their methods use.
    pub(super) fn of_entity(impls: &[&ast::ImplDecl]) -> (Self, String) {
        let mut written = Written::default();
        let mut methods = String::new();
        for item in impls
            .iter()
            .flat_map(|implementation| &implementation.items)
        {
            match item {
                ast::ImplItem::Process(process) => {
                    for statement in &process.body.stmts {
                        written.statement(statement, TestWriter::Process(process.span));
                    }
                }
                ast::ImplItem::Stmt(statement) => {
                    written.statement(statement, TestWriter::Statement(ast::stmt_span(statement)));
                }
                ast::ImplItem::Let(declaration) => {
                    let statement = ast::Stmt::Let(declaration.clone());
                    let mut calls = Calls {
                        written: &mut written,
                    };
                    crate::syntax::walk::visit_stmt(&mut statement.clone(), &mut calls);
                }
                ast::ImplItem::Fn(function) => {
                    let body = function.body.iter().flat_map(|body| &body.stmts);
                    let body: Vec<ast::Stmt> = body.cloned().collect();
                    methods.push_str(&crate::syntax::pretty::print_stmts(&body));
                }
                _ => {}
            }
        }
        (written, methods)
    }

    /// Whether the source assigns `name`, or a part of it.
    fn assigns(&self, name: &str) -> bool {
        self.whole.contains_key(name) || self.parts.contains_key(name) || self.apart.contains(name)
    }

    /// Whether the source may write `name`, or connects it to a port.
    pub(super) fn names(&self, name: &str) -> bool {
        self.assigns(name)
            || self.connected.contains(name)
            || self.passed.iter().any(|(passed, ..)| passed == name)
    }

    /// Note what `statement`, which `writer` runs, writes.
    fn statement(&mut self, statement: &ast::Stmt, writer: TestWriter) {
        let mut calls = Calls { written: self };
        crate::syntax::walk::visit_stmt(&mut statement.clone(), &mut calls);
        self.assignments(statement, writer);
    }

    fn block(&mut self, block: &ast::Block, writer: TestWriter) {
        for statement in &block.stmts {
            self.assignments(statement, writer);
        }
    }

    fn assignments(&mut self, statement: &ast::Stmt, writer: TestWriter) {
        match statement {
            ast::Stmt::Let(declaration) => {
                self.apart.insert(declaration.name.text.clone());
            }
            ast::Stmt::Assign { target, .. } => self.assigned(target, writer),
            ast::Stmt::If(chain) => {
                let mut link = Some(chain);
                while let Some(current) = link {
                    self.block(&current.then, writer);
                    link = match current.else_.as_deref() {
                        Some(ast::ElseBranch::If(next)) => Some(next),
                        Some(ast::ElseBranch::Block(block)) => {
                            self.block(block, writer);
                            None
                        }
                        None => None,
                    };
                }
            }
            ast::Stmt::Match(matched) => {
                for arm in &matched.arms {
                    self.block(&arm.body, writer);
                }
            }
            ast::Stmt::For { var, body, .. } => {
                self.apart.insert(var.text.clone());
                self.block(body, writer);
            }
            ast::Stmt::While { body, .. } => self.block(body, writer),
            // A process a generate builds is one for each of its rounds.
            ast::Stmt::Process(process) => self.unknown(&process.body),
            ast::Stmt::Use(_) | ast::Stmt::Expr(_) | ast::Stmt::Return { .. } => {}
        }
    }

    /// Note an assignment to `target`: of a whole name, or of what has no
    /// driver here.
    fn assigned(&mut self, target: &ast::Expr, writer: TestWriter) {
        match target {
            ast::Expr::Path(path) if path.segments.len() == 1 => {
                note(&mut self.whole, &path.segments[0].text, writer);
            }
            ast::Expr::Concat { parts, .. } | ast::Expr::Tuple { elems: parts, .. } => {
                for part in parts {
                    self.apart.extend(root(part).map(str::to_string));
                }
            }
            place => {
                if let Some(name) = root(place) {
                    note(&mut self.parts, name, writer);
                }
            }
        }
    }

    /// Every name that `block` assigns is written by what is not known.
    fn unknown(&mut self, block: &ast::Block) {
        let mut inner = Written::default();
        for statement in &block.stmts {
            inner.statement(statement, TestWriter::Legacy);
        }
        self.apart.extend(inner.whole.into_keys());
        self.apart.extend(inner.parts.into_keys());
        (self.apart).extend(inner.passed.into_iter().map(|(name, ..)| name));
        self.apart.extend(inner.apart);
        self.apart.extend(inner.connected);
    }
}

/// A place that a process of a test assigns of a name of the test.
pub(super) struct NamePlace {
    pub name: String,
    pub writer: TestWriter,
    pub place: ast::Expr,
    /// The steps from the name to it.
    pub steps: Vec<PlaceStep>,
    pub span: crate::diag::Span,
}

/// Whether two of `sources` drive one part of a name, each given as the parts
/// that it drives.
fn contested(sources: &[Vec<Vec<PlaceStep>>]) -> bool {
    let shares = |one: &Vec<PlaceStep>, other: &Vec<PlaceStep>| {
        one.iter().zip(other).all(|(one, other)| one.shares(other))
    };
    sources.iter().enumerate().any(|(at, one)| {
        (sources[..at].iter())
            .any(|other| (one.iter()).any(|one| other.iter().any(|other| shares(one, other))))
    })
}

/// `place`, a part of a name of a test, as that part of `name`.
fn renamed(place: &ast::Expr, name: &str) -> Option<ast::Expr> {
    let mut renamed_place = place.clone();
    match &mut renamed_place {
        ast::Expr::Path(path) => {
            let [segment] = path.segments.as_mut_slice() else {
                return None;
            };
            // What is known of the name by its span is of the net.
            let span = crate::diag::Span::new(path.span.file, path.span.start..path.span.start);
            (segment.text, segment.span, path.span) = (name.to_string(), span, span);
        }
        ast::Expr::Field { base, span, .. } | ast::Expr::Index { base, span, .. } => {
            **base = renamed(base, name)?;
            *span = crate::diag::Span::new(span.file, span.start..span.start);
        }
        _ => return None,
    }
    Some(renamed_place)
}

impl<'a> Lowering<'a> {
    /// The names the test `test` declares that its processes drive, each
    /// with the processes that do: those every writer of which assigns the
    /// name, or a part of it, in a process the source shows.
    fn test_written(
        &self,
        impls: &[&ast::ImplDecl],
        test: &str,
    ) -> BTreeMap<String, Vec<TestWriter>> {
        let items = || {
            impls
                .iter()
                .flat_map(|implementation| &implementation.items)
        };
        let concurrent = self.bare_assignments(impls).is_some();
        let mut written = Written::default();
        let mut methods = String::new();
        let mut after_statement = false;
        for item in items() {
            match item {
                ast::ImplItem::Process(process) => {
                    let writer = TestWriter::Process(process.span);
                    for statement in &process.body.stmts {
                        written.statement(statement, writer);
                    }
                }
                ast::ImplItem::Stmt(statement)
                    if crate::testbench::is_clock_statement(statement) =>
                {
                    written.statement(statement, TestWriter::Statement(ast::stmt_span(statement)));
                }
                // Each is a connection of the test, found below.
                ast::ImplItem::Stmt(_) if concurrent => {}
                ast::ImplItem::Stmt(statement) => {
                    after_statement = true;
                    written.statement(statement, TestWriter::Legacy);
                }
                // One declared after a statement gets its value in order.
                ast::ImplItem::Let(declaration) if after_statement => {
                    written.apart.insert(declaration.name.text.clone());
                }
                ast::ImplItem::Fn(function) => {
                    let body = function.body.iter().flat_map(|body| &body.stmts);
                    let body: Vec<ast::Stmt> = body.cloned().collect();
                    methods.push_str(&crate::syntax::pretty::print_stmts(&body));
                }
                ast::ImplItem::Block(_) => return BTreeMap::new(),
                _ => {}
            }
        }
        // The assignments outside a process and the connections that are
        // assignments: each a process of its own.
        for (at, item) in self.out.test_connections.iter().enumerate() {
            let ItemBody::Connection { assignment, wiring } = &item.body else {
                continue;
            };
            let ast::Stmt::Assign { target, .. } = assignment.as_ref() else {
                continue;
            };
            if item.path != test {
                continue;
            }
            match wiring {
                // An association takes no delta cycle: not as a driver does.
                true => written.apart.extend(root(target).map(str::to_string)),
                false => {
                    let writer = TestWriter::Connection(at);
                    written.statement(assignment, writer);
                }
            }
        }
        let Written {
            mut whole,
            parts,
            passed,
            apart,
            ..
        } = written;
        for (name, writers) in parts {
            for writer in writers {
                note(&mut whole, &name, writer);
            }
        }
        whole.retain(|name, _| {
            let read = (passed.iter())
                .filter(|(passed, ..)| passed == name)
                .all(|(_, callee, at)| self.call_reads(callee, *at));
            read && !apart.contains(name)
                && !block_locals::mentions_name(&methods, name)
                && self
                    .out
                    .source_layouts
                    .contains_key(&format!("{test}.{name}"))
        });
        whole
    }

    /// Whether the test of `impls` may write `name`, or a part of it.
    pub(super) fn test_writes(&self, impls: &[&ast::ImplDecl], name: &str) -> bool {
        let (written, methods) = Written::of_entity(impls);
        written.assigns(name)
            || (written.passed.iter())
                .any(|(passed, callee, at)| passed == name && !self.call_reads(callee, *at))
            || block_locals::mentions_name(&methods, name)
    }

    /// Whether the call of `callee` only reads the argument at `at`, or its
    /// receiver: an operation of the compiler's own, which takes values, or
    /// a function found by its name, with no body or with one that neither
    /// assigns the parameter nor hands it on.
    fn call_reads(&self, callee: &ast::Expr, at: Option<usize>) -> bool {
        if let ast::Expr::Path(path) = callee {
            let own = self.resolved.resolved(path.span).is_none_or(|definition| {
                (self.resolved.def(definition))
                    .is_some_and(|definition| definition.kind == crate::resolve::DefKind::Builtin)
            });
            if own {
                return true;
            }
        }
        let Some(function) = self.free_fns.get(callee) else {
            return false;
        };
        let Some(body) = &function.body else {
            return true;
        };
        let named = function
            .params
            .iter()
            .filter(|parameter| !parameter.is_self);
        let parameter = match at {
            Some(at) => named
                .clone()
                .nth(at)
                .and_then(|parameter| parameter.name.as_ref()),
            None => return false,
        };
        let Some(parameter) = parameter else {
            return false;
        };
        let mut inner = Written::default();
        for statement in &body.stmts {
            inner.statement(statement, TestWriter::Legacy);
        }
        let name = parameter.text.as_str();
        !inner.assigns(name)
            && !inner.passed.iter().any(|(passed, ..)| passed == name)
    }

    /// Whether the call of `callee` is known to assign the argument at `at`,
    /// or its receiver.
    pub(super) fn call_writes(&self, callee: &ast::Expr, at: Option<usize>) -> bool {
        match at {
            Some(_) => self.free_fns.get(callee).is_some() && !self.call_reads(callee, at),
            None => (self
                .free_fns
                .get(callee)
                .and_then(|function| function.body.as_ref()))
            .is_some_and(|body| {
                let mut inner = Written::default();
                for statement in &body.stmts {
                    inner.statement(statement, TestWriter::Legacy);
                }
                inner.assigns("self")
            }),
        }
    }

    /// Make each name of the test `test` that its processes drive beside
    /// other sources a net, with a signal for what each process drives, and
    /// connect the ports in `bindings` that are bound to it. Gives the names
    /// in `bindings` that are connected now. `parts` are the ports on a part
    /// of a name, connected later.
    pub(super) fn drive_test_names(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        env: &HashMap<String, i64>,
        bindings: &[(String, Vec<TestPort>)],
        parts: &[inouts::TestPart],
    ) -> HashSet<String> {
        let mut connected = HashSet::new();
        let outer = std::mem::replace(&mut self.cur_env, env.clone());
        let written = self.test_written(impls, test);
        let names = written.keys().cloned().collect();
        let mut places: HashMap<(String, TestWriter), Vec<NamePlace>> = HashMap::new();
        for place in self.test_name_writes(impls, test, names) {
            let by = (place.name.clone(), place.writer);
            places.entry(by).or_default().push(place);
        }
        for (name, writers) in written {
            let within = |bound: &str| {
                (bound.strip_prefix(name.as_str()))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
            };
            let bound: Vec<&(String, Vec<TestPort>)> =
                (bindings.iter().filter(|(bound, _)| within(bound))).collect();
            let ports = || bound.iter().flat_map(|(_, ports)| ports);
            let direction = |wanted| move |port: &&TestPort| port.1 == Some(wanted);
            let outputs = ports().filter(direction(ast::Direction::Out)).count();
            let inputs = ports().filter(direction(ast::Direction::In)).count();
            // What each process drives of it, and what the ports on a part do.
            let driven: Vec<Vec<NamePlace>> = (writers.iter())
                .map(|writer| places.remove(&(name.clone(), *writer)).unwrap_or_default())
                .collect();
            let on_part = || (parts.iter()).filter(|part| root(&part.value) == Some(name.as_str()));
            let both_ways = on_part().any(inouts::TestPart::inout);
            let mut sources: Vec<Vec<Vec<PlaceStep>>> = (driven.iter())
                .map(|places| match places.is_empty() {
                    true => vec![Vec::new()],
                    false => places.iter().map(|place| place.steps.clone()).collect(),
                })
                .collect();
            sources.extend(std::iter::repeat_n(vec![Vec::new()], outputs));
            sources.extend(on_part().map(|part| {
                let steps = self.place_steps(&part.value);
                vec![steps.map_or_else(Vec::new, |(_, steps)| steps)]
            }));
            // A part of the name bound to a port as storage, an `inout` port,
            // and a port of another range, are connected as they were.
            if !(both_ways || contested(&sources))
                || bound.iter().any(|(bound, _)| *bound != name)
                || inputs + outputs != ports().count()
                || bound
                    .iter()
                    .any(|(bound, ports)| self.converts(test, bound, ports))
            {
                continue;
            }
            let layout = self.out.place_layout(&format!("{test}.{name}")).cloned();
            let single = |layout: &SourceLayout| {
                matches!(
                    layout.kind,
                    LayoutKind::Packed { .. } | LayoutKind::Scalar { .. }
                )
            };
            let Some(layout) = layout.filter(single) else {
                continue;
            };
            let declaration = (impls
                .iter()
                .flat_map(|implementation| &implementation.items))
            .find_map(|item| match item {
                ast::ImplItem::Let(declaration) if declaration.name.text == name => {
                    Some(declaration)
                }
                _ => None,
            });
            let Some(declaration) = declaration else {
                continue;
            };
            let declared = declaration.name.span;
            // Each driver starts with what the name is declared with, which
            // the first of them tells to be a constant or not.
            let driver = |at: usize| format!("{name}$driver{at}");
            let first = self.test_signal(test, &driver(0), &layout, declared);
            if !self.seed_test_signal(first, declaration) {
                self.discard_test_signal(first, &format!("{test}.{}", driver(0)));
                continue;
            }
            let net = self.test_signal(test, &name, &layout, declared);
            self.seed_test_signal(net, declaration);
            (self.out.testbench_nets).insert(format!("{test}.{name}"), net);
            for (at, writer) in writers.into_iter().enumerate() {
                let signal = match at {
                    0 => first,
                    _ => {
                        let signal = self.test_signal(test, &driver(at), &layout, declared);
                        self.seed_test_signal(signal, declaration);
                        signal
                    }
                };
                let site = match writer {
                    TestWriter::Process(span) | TestWriter::Statement(span) => span,
                    TestWriter::Connection(at) => self.out.test_connections[at].span,
                    TestWriter::Legacy => declared,
                };
                self.next_ctx_at(site);
                self.connect_driven(net, signal, &driver(at), &driven[at]);
                // The storage that drives it may hold any code.
                if self.carries_metavalues(signal) {
                    self.driven_companion(signal);
                }
                // Hidden once the connections, which name it, are lowered.
                self.port_drivers.1.push(TestDriver {
                    test: test.to_string(),
                    name: name.clone(),
                    writer,
                    net,
                    signal,
                });
            }
            for &(port, direction, span) in ports() {
                self.check_kernels(port, &format!("{test}.{name}"), &name, span);
                self.next_ctx_at(span);
                match direction {
                    Some(ast::Direction::Out) => self.connect_whole(net, port),
                    _ => {
                        self.connect_whole(port, net);
                        self.out.testbench_drives.insert(port.0, None);
                    }
                }
            }
            connected.insert(name);
        }
        self.cur_env = outer;
        connected
    }

    /// Connect to the vector `net` of a test what a process of the test
    /// assigns of it, at `places`, as it is in `driver`, the signal called
    /// `name`.
    fn connect_driven(
        &mut self,
        net: SignalId,
        driver: SignalId,
        name: &str,
        places: &[NamePlace],
    ) {
        // An element that the run picks may be any: a driver of all.
        let part = |place: &&NamePlace| {
            !place.steps.is_empty()
                && !(place.steps.iter()).any(|step| matches!(step, PlaceStep::At(None)))
        };
        let steps = || places.iter().map(|place| place.steps.as_slice());
        let whole = places.is_empty() || places.iter().filter(part).count() < places.len();
        if whole || self.covers(net, steps()) {
            self.connect_whole(net, driver);
            return;
        }
        // One of each, and none within another.
        let mut places: Vec<&NamePlace> = places.iter().collect();
        places.sort_by_key(|place| std::cmp::Reverse(place.steps.last().map(PlaceStep::labels)));
        let mut known: Vec<&NamePlace> = Vec::new();
        for place in places {
            if !(known.iter()).any(|known| test_ports::within(&place.steps, &known.steps)) {
                known.push(place);
            }
        }
        for NamePlace { place, span, .. } in known {
            let Some(value) = renamed(place, name) else {
                continue;
            };
            let assignment = Box::new(ast::Stmt::Assign {
                label: None,
                target: place.clone(),
                value,
                after: None,
                span: *span,
            });
            let body = ItemBody::Connection {
                assignment,
                wiring: true,
            };
            self.push_item(*span, body, None, Vec::new(), Vec::new());
        }
    }

    /// Whether a port of `ports`, bound to the name `bound` of `test`, holds
    /// numbers of another range than the name, or bits of another kind: its
    /// connection converts.
    fn converts(&self, test: &str, bound: &str, ports: &[TestPort]) -> bool {
        let own = self.out.place_layout(&format!("{test}.{bound}"));
        let Some(own) = own else {
            return false;
        };
        ports.iter().any(|(port, ..)| {
            let port = &self.out.signals[port.0 as usize].path;
            (self.out.source_layouts.get(port))
                .is_some_and(|port| source_processes::converts(own, port))
        })
    }

    /// Give `signal` the value that `declaration`, of the name it stands for,
    /// starts with. `false` where that is no constant.
    pub(super) fn seed_test_signal(
        &mut self,
        signal: SignalId,
        declaration: &ast::LetDecl,
    ) -> bool {
        let Some(value) = &declaration.value else {
            return true;
        };
        let Some(ty) = &declaration.ty else {
            return false;
        };
        let name = &declaration.name.text;
        let known = self.locals.insert(name.clone(), signal);
        let seeded = self.seed_initializer(name, value, ty);
        self.locals.remove(name);
        self.locals.extend(known.map(|known| (name.clone(), known)));
        seeded
    }

    /// Take back `signal`, the last one made, at `path`: nothing names it.
    fn discard_test_signal(&mut self, signal: SignalId, path: &str) {
        self.out.signals.truncate(signal.0 as usize);
        self.out.source_layouts.remove(path);
        self.sig_type.remove(&signal.0);
        self.composite_elements.remove(&signal.0);
        self.code_elements.remove(&signal.0);
        self.out.array_element_enums.remove(&signal.0);
    }

    /// Let each `inout` port of the instance at `path` that the source of its
    /// entity never assigns nor connects drive the net it shares with what
    /// the port starts with: a port of mode inout is a source of the signal
    /// connected to it whether or not its entity assigns it (IEEE 1076-2008,
    /// 6.4.2.3), and its own signal, which nothing writes, holds that value.
    pub(super) fn drive_unassigned_inouts(&mut self, path: &str, impls: &[&ast::ImplDecl]) {
        let Some(shared) = self.port_aliases.get(path).cloned() else {
            return;
        };
        let (written, methods) = Written::of_entity(impls);
        let own = format!("{path}.");
        for (port, net) in shared {
            let signal = &self.out.signals[port.0 as usize];
            let Some(name) = signal.path.strip_prefix(&own) else {
                continue;
            };
            let name = name.split(['.', '[']).next().unwrap_or(name);
            if written.names(name) || block_locals::mentions_name(&methods, name) {
                continue;
            }
            self.next_ctx_at(signal.declaration_span);
            self.connect_whole(net, port);
        }
    }

    /// A signal `name` of `test`, laid out as a name of the test is declared
    /// that is one signal.
    pub(super) fn test_signal(
        &mut self,
        test: &str,
        name: &str,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) -> SignalId {
        let signal = SignalId(self.out.signals.len() as u32);
        // Only the signal is wanted: the name stays what it was.
        let known = self.locals.remove(name);
        self.add_layout_signal(test, name, layout, span);
        self.locals.remove(name);
        self.locals
            .extend(known.map(|known| (name.to_string(), known)));
        signal
    }
}
