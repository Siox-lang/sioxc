//! An input port that a test drives more than once: where the instance is
//! built, by an assignment outside a process, by its processes.
//!
//! Each is a driver of the port, as in an entity (IEEE 1076, 14.7.2): they
//! resolve, or are E-P014 where the type has no `Resolve`. An entity's items
//! say what they write once they are lowered. A test is lowered after its
//! nets, so the source says it here: a place in a loop is each place that the
//! loop's values give, and one with an index that the run decides is every
//! place it may be.
//!
//! Only such a port is different. Each process and assignment drives a signal
//! of its own, connected to the port ([`TestDriver`]), and the connection of a
//! name is one from a net of that name (`x#`). One with a single source is
//! written itself.

use std::collections::BTreeMap;

use super::diagnostics::PlaceStep;
use super::test_drivers::{root, NamePlace, TestPort};
use super::*;
use crate::ir::{TestDriver, TestWriter};

/// The most places that the loops around an assignment are followed to.
const MOST_PLACES: usize = 4096;

/// What drives a port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    /// A process of the test, or its statements in order, by place in
    /// [`Writes::writers`].
    Process(usize),
    /// A connection of the test's own, by place in `Design::test_connections`.
    Connection(usize),
    /// An item of the design: a constant, or what another instance drives.
    Item(usize),
    /// A name of the test, where the instance is built.
    Name,
}

/// A source of one signal of a port, and the part that it drives.
struct Driven {
    source: Source,
    /// The instance and its port, and the part of the signal.
    instance: String,
    port: String,
    part: Vec<PlaceStep>,
    place: ast::Expr,
    span: crate::diag::Span,
}

/// What the processes of a test assign and hand to functions that assign it.
#[derive(Default)]
struct Writes {
    writers: Vec<TestWriter>,
    places: Vec<(usize, ast::Expr, crate::diag::Span)>,
    /// The names that are not the test's where the walk stands, and the loops
    /// around it, with their ranges.
    hidden: Vec<String>,
    loops: Vec<(String, ast::Expr)>,
    /// The names whose places are wanted: of the test's instances and arrays of
    /// them, or of what it declares, and whether the whole of one is.
    names: HashSet<String>,
    whole: bool,
}

/// The arguments and receivers of the calls in a statement, each with the
/// function and its place among the arguments.
struct Given(Vec<(ast::Expr, ast::Expr, Option<usize>)>);

impl crate::syntax::walk::Visit for Given {
    fn expr(&mut self, expression: &mut ast::Expr) -> bool {
        if let ast::Expr::Call { callee, args, .. } = expression {
            if let ast::Expr::Field { base, .. } = callee.as_ref() {
                (self.0).push((base.as_ref().clone(), callee.as_ref().clone(), None));
            }
            for (at, argument) in args.iter().enumerate() {
                (self.0).push((argument.clone(), callee.as_ref().clone(), Some(at)));
            }
        }
        true
    }
}

impl<'a> Lowering<'a> {
    /// Give each source of an input port that the test `test` drives more than
    /// once a signal for what it drives, and connect those to the port. Gives
    /// the ports that `bindings` are connected to as such.
    pub(super) fn drive_test_ports(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        env: &HashMap<String, i64>,
        bindings: &[(String, Vec<TestPort>)],
    ) -> HashSet<SignalId> {
        let outer = std::mem::replace(&mut self.cur_env, env.clone());
        let named = self.drive_ports(impls, test, bindings);
        self.cur_env = outer;
        named
    }

    fn drive_ports(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        bindings: &[(String, Vec<TestPort>)],
    ) -> HashSet<SignalId> {
        let mut named = HashSet::new();
        let writes = self.test_port_writes(impls, test);
        let connections: Vec<_> = (self.out.test_connections.iter().enumerate())
            .filter(|(_, item)| item.path == test)
            .filter_map(|(at, item)| Some((at, connected_place(item)?.clone(), item.span)))
            .collect();
        if writes.places.is_empty() && connections.is_empty() {
            return named;
        }
        let sorted = self.out.by_path();
        let mut ports: BTreeMap<u32, Vec<Driven>> = BTreeMap::new();
        for (writer, place, span) in &writes.places {
            self.note_driven(&sorted, place, Source::Process(*writer), *span, &mut ports);
        }
        for (at, place, span) in &connections {
            self.note_driven(&sorted, place, Source::Connection(*at), *span, &mut ports);
        }
        if ports.is_empty() {
            return named;
        }
        for (at, item) in self.out.procedural_items.iter().enumerate() {
            let source = Source::Item(at);
            let place = connected_place(item).filter(|_| item.path == test);
            if let Some(place) = place {
                // Only what the test drives beside it is of interest.
                let mut found = BTreeMap::new();
                self.note_driven(&sorted, place, source, item.span, &mut found);
                for (port, driven) in found {
                    ports.entry(port).and_modify(|known| known.extend(driven));
                }
            } else if let ItemBody::Copy { to, .. } = item.body {
                (ports.entry(to.0)).and_modify(|known| known.push(whole(source, item.span)));
            }
        }
        for &(port, _, span) in bindings.iter().flat_map(|(_, ports)| ports) {
            (ports.entry(port.0)).and_modify(|known| known.push(whole(Source::Name, span)));
        }
        ports.retain(|_, driven| {
            driven.iter().enumerate().any(|(at, one)| {
                (driven[..at].iter()).any(|other| {
                    other.source != one.source
                        && (other.part.iter().zip(&one.part)).all(|steps| steps.0.shares(steps.1))
                })
            })
        });
        // Each source's own driver of each port, signals like the port's.
        type Port = (Source, String, String);
        let mut drivers: BTreeMap<Port, Vec<(SignalId, Vec<Driven>)>> = BTreeMap::new();
        for (port, driven) in ports {
            let mut by_port: BTreeMap<Port, Vec<Driven>> = BTreeMap::new();
            for one in driven {
                match one.source {
                    Source::Name => drop(named.insert(SignalId(port))),
                    Source::Item(_) => {}
                    source => {
                        let port = (source, one.instance.clone(), one.port.clone());
                        by_port.entry(port).or_default().push(one);
                    }
                }
            }
            for (of, driven) in by_port {
                (drivers.entry(of).or_default()).push((SignalId(port), driven));
            }
        }
        for (at, ((source, instance, port), leaves)) in drivers.into_iter().enumerate() {
            let writer = match source {
                Source::Process(writer) => writes.writers[writer],
                Source::Connection(at) => TestWriter::Connection(at),
                Source::Item(_) | Source::Name => continue,
            };
            let name = format!("{port}$source{at}");
            self.drive_port(test, (&instance, &port, &name), writer, leaves);
        }
        named
    }

    /// Let `writer` of `test` drive what `leaves` says of the signals of a
    /// port through signals of its own: the port is given as its instance, its
    /// name, and that of its driver.
    fn drive_port(
        &mut self,
        test: &str,
        (instance, port, name): (&str, &str, &str),
        writer: TestWriter,
        leaves: Vec<(SignalId, Vec<Driven>)>,
    ) {
        let layout = (self.out.source_layouts.get(&format!("{instance}.{port}"))).cloned();
        let (Some(layout), Some(own)) = (layout, instance.strip_prefix(&format!("{test}."))) else {
            return;
        };
        let before = self.out.signals.len();
        self.add_port_signal(instance, own, name, &layout, leaves[0].1[0].span);
        let all = before as u32..self.out.signals.len() as u32;
        self.port_drivers.0.extend(all.clone());
        for (signal, mut driven) in leaves {
            let suffix =
                &self.out.signals[signal.0 as usize].path[instance.len() + 1 + port.len()..];
            let path = format!("{instance}.{name}{suffix}");
            let named = |at: &u32| self.out.signals[*at as usize].path == path;
            let Some(driver) = all.clone().find(named).map(SignalId) else {
                continue;
            };
            self.start_as(driver, signal);
            // What a test drives may hold any code.
            for signal in [signal, driver] {
                if self.carries_metavalues(signal) && !self.start_codes.contains_key(&signal.0) {
                    self.driven_companion(signal);
                }
            }
            let context = self.next_ctx_at(driven[0].span);
            if matches!(writer, TestWriter::Process(_) | TestWriter::Legacy) {
                self.process_contexts.insert(context);
            }
            self.port_drivers.1.push(TestDriver {
                test: test.to_string(),
                name: format!("{own}.{port}"),
                writer,
                net: signal,
                signal: driver,
            });
            // A part that an index of the run picks is a driver of all.
            let apart = |driven: &Driven| {
                !driven.part.is_empty()
                    && (driven.part.iter()).all(|step| !matches!(step, PlaceStep::At(None)))
            };
            let steps = driven.iter().map(|one| one.part.as_slice());
            if !driven.iter().all(apart) || self.covers(signal, steps) {
                self.connect_whole(signal, driver);
                continue;
            }
            // One of each, and none within another.
            let mut parts: Vec<Driven> = Vec::new();
            driven.sort_by_key(|one| std::cmp::Reverse(one.part.last().map(PlaceStep::labels)));
            for one in driven {
                if !parts.iter().any(|known| within(&one.part, &known.part)) {
                    parts.push(one);
                }
            }
            for Driven { place, span, .. } in parts {
                let Some(value) = self.in_driver(&place, own, name) else {
                    continue;
                };
                let assignment = Box::new(ast::Stmt::Assign {
                    label: None,
                    target: place,
                    value,
                    after: None,
                    span,
                });
                let body = ItemBody::Connection {
                    assignment,
                    wiring: true,
                };
                self.push_item(span, body, None, Vec::new(), Vec::new());
            }
        }
    }

    /// Whether `parts` are all elements of the vector `signal`, as a loop
    /// assigns them: one connection in place of one for each.
    pub(super) fn covers<'s>(
        &self,
        signal: SignalId,
        parts: impl Iterator<Item = &'s [PlaceStep]>,
    ) -> bool {
        let path = &self.out.signals[signal.0 as usize].path;
        let range = self.out.source_layouts.get(path);
        let Some(range) = range.and_then(SourceLayout::index_range) else {
            return false;
        };
        let element = |part: &[PlaceStep]| match part {
            [PlaceStep::At(Some((low, high)))] if low == high => Some(*low),
            _ => None,
        };
        let elements: HashSet<i64> = parts.filter_map(element).collect();
        (range.left.min(range.right)..=range.left.max(range.right))
            .all(|label| elements.contains(&label))
    }

    /// `place`, a part of a port of `instance`, as that part of the driver
    /// `name` of the port.
    fn in_driver(&self, place: &ast::Expr, instance: &str, name: &str) -> Option<ast::Expr> {
        let mut driven = place.clone();
        match &mut driven {
            ast::Expr::Field { base, .. }
                if self.folded_elem_path(base).as_deref() == Some(instance) =>
            {
                return Some(body::port_place(instance, name, ast::expr_span(place)));
            }
            ast::Expr::Field { base, span, .. } | ast::Expr::Index { base, span, .. } => {
                **base = self.in_driver(base, instance, name)?;
                // What is known of the place by its span is of the port.
                *span = crate::diag::Span::new(span.file, span.start..span.start);
            }
            _ => return None,
        }
        Some(driven)
    }

    /// Add `source`, which assigns `place` at `span`, to the signals of the
    /// input port that it assigns, if it does.
    fn note_driven(
        &self,
        sorted: &[u32],
        place: &ast::Expr,
        source: Source,
        span: crate::diag::Span,
        ports: &mut BTreeMap<u32, Vec<Driven>>,
    ) {
        let Some((name, steps)) = self.place_steps(place) else {
            return;
        };
        // The steps to the instance are indices, those of its array.
        let Some(depth) = (steps.iter()).position(|step| matches!(step, PlaceStep::Field(_)))
        else {
            return;
        };
        let (slot, rest) = steps.split_at(depth);
        let (PlaceStep::Field(port), part) = (&rest[0], &rest[1..]) else {
            return;
        };
        let root = format!("{}.{name}", self.cur_instance_path);
        for instance in self.slots(root, slot) {
            let directions = self.instance_ports.get(&instance);
            let direction = directions.and_then(|ports| ports.get(port));
            if direction != Some(&Some(ast::Direction::In)) {
                continue;
            }
            let mut leaves = Vec::new();
            self.leaves(sorted, format!("{instance}.{port}"), part, &mut leaves);
            for (leaf, part) in leaves {
                ports.entry(leaf.0).or_default().push(Driven {
                    source,
                    instance: instance.clone(),
                    port: port.clone(),
                    part: part.to_vec(),
                    place: place.clone(),
                    span,
                });
            }
        }
    }

    /// The instances that `slot` may be of the array at `path`, or that one.
    fn slots(&self, path: String, slot: &[PlaceStep]) -> Vec<String> {
        let Some((PlaceStep::At(labels), rest)) = slot.split_first() else {
            return vec![path];
        };
        if let Some((one, other)) = labels {
            if one == other {
                return self.slots(format!("{path}[{one}]"), rest);
            }
        }
        let known = self.instance_ports.keys().filter_map(|instance| {
            let (label, _) = instance
                .strip_prefix(&path)?
                .strip_prefix('[')?
                .split_once(']')?;
            let label: i64 = label.parse().ok()?;
            (labels.is_none_or(|(low, high)| (low..=high).contains(&label))).then_some(label)
        });
        let known: std::collections::BTreeSet<i64> = known.collect();
        (known.into_iter())
            .flat_map(|label| self.slots(format!("{path}[{label}]"), rest))
            .collect()
    }

    /// The signals that the part `part` of what is at `path` is or is in,
    /// each with what is left of the steps to it.
    fn leaves<'s>(
        &self,
        sorted: &[u32],
        path: String,
        part: &'s [PlaceStep],
        found: &mut Vec<(SignalId, &'s [PlaceStep])>,
    ) {
        let below = self.out.signals_below(sorted, &path);
        if let Some(&own) =
            (below.iter()).find(|signal| self.out.signals[signal.0 as usize].path == path)
        {
            found.push((own, part));
            return;
        }
        let Some((step, rest)) = part.split_first() else {
            found.extend(below.into_iter().map(|signal| (signal, part)));
            return;
        };
        match step {
            PlaceStep::Field(field) => self.leaves(sorted, format!("{path}.{field}"), rest, found),
            PlaceStep::At(labels) => {
                let label = |signal: &SignalId| {
                    let rest = self.out.signals[signal.0 as usize]
                        .path
                        .strip_prefix(&path)?;
                    rest.strip_prefix('[')?.split_once(']')?.0.parse().ok()
                };
                let known: std::collections::BTreeSet<i64> =
                    below.iter().filter_map(label).collect();
                for label in known {
                    if labels.is_none_or(|(low, high)| (low..=high).contains(&label)) {
                        self.leaves(sorted, format!("{path}[{label}]"), rest, found);
                    }
                }
            }
        }
    }

    /// The places that the processes of the test assign, and its statements
    /// where they run in order.
    fn test_port_writes(&self, impls: &[&ast::ImplDecl], test: &str) -> Writes {
        let own = format!("{test}.");
        let instances = (self.instance_ports.keys())
            .filter_map(|path| path.strip_prefix(&own)?.split(['.', '[']).next())
            .map(str::to_string);
        let writes = Writes {
            names: instances.collect(),
            ..Writes::default()
        };
        self.test_places(impls, writes)
    }

    /// The places that the processes of the test `test`, its statements in
    /// order and its assignments outside a process assign of `names`, which the
    /// test declares.
    pub(super) fn test_name_writes(
        &self,
        impls: &[&ast::ImplDecl],
        test: &str,
        names: HashSet<String>,
    ) -> Vec<NamePlace> {
        let writes = Writes {
            names,
            whole: true,
            ..Writes::default()
        };
        let Writes {
            writers,
            mut places,
            names,
            ..
        } = self.test_places(impls, writes);
        let written = places.drain(..);
        let mut written: Vec<_> = written
            .map(|(writer, place, span)| (writers[writer], place, span))
            .collect();
        for (at, item) in self.out.test_connections.iter().enumerate() {
            let place = connected_place(item).filter(|_| item.path == test);
            written
                .extend(place.map(|place| (TestWriter::Connection(at), place.clone(), item.span)));
        }
        let place = |(writer, place, span): (TestWriter, ast::Expr, crate::diag::Span)| {
            let name = root(&place).filter(|name| names.contains(*name))?;
            let (_, mut steps) = self.place_steps(&place)?;
            let name = name.to_string();
            // An element that the run picks may be any: what it is one of.
            let known = |step: &PlaceStep| !matches!(step, PlaceStep::At(None));
            let fixed = steps.iter().take_while(|step| known(step)).count();
            let mut place = place;
            for _ in fixed..steps.len() {
                let (ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. }) = place else {
                    return None;
                };
                place = *base;
            }
            steps.truncate(fixed);
            Some(NamePlace {
                name,
                writer,
                place,
                steps,
                span,
            })
        };
        written.into_iter().filter_map(place).collect()
    }

    fn test_places(&self, impls: &[&ast::ImplDecl], mut writes: Writes) -> Writes {
        for item in impls.iter().flat_map(|part| &part.items) {
            let (writer, statements) = match item {
                ast::ImplItem::Process(process) => (
                    TestWriter::Process(process.span),
                    process.body.stmts.as_slice(),
                ),
                ast::ImplItem::Stmt(statement) => {
                    let span = ast::stmt_span(statement);
                    let own = std::slice::from_ref(statement);
                    match crate::testbench::is_clock_statement(statement) {
                        true => (TestWriter::Statement(span), own),
                        // A connection of the test, which has an item.
                        false if self.out.test_connected.contains(&span) => continue,
                        false => {
                            let built = self.out.test_generates.get(&span);
                            (TestWriter::Legacy, built.map_or(own, Vec::as_slice))
                        }
                    }
                }
                _ => continue,
            };
            let at = (writes.writers.iter()).position(|known| *known == writer);
            let at = at.unwrap_or_else(|| {
                writes.writers.push(writer);
                writes.writers.len() - 1
            });
            self.assigned_places(statements, at, &mut writes);
        }
        writes
    }

    fn assigned_places(&self, statements: &[ast::Stmt], writer: usize, writes: &mut Writes) {
        let scope = writes.hidden.len();
        for statement in statements {
            let mut given = Given(Vec::new());
            match statement {
                ast::Stmt::Let(declaration) => {
                    if let Some(value) = &declaration.value {
                        crate::syntax::walk::visit_expr(&mut value.clone(), &mut given);
                    }
                    writes.hidden.push(declaration.name.text.clone());
                }
                ast::Stmt::Assign {
                    target,
                    value,
                    span,
                    ..
                } => {
                    crate::syntax::walk::visit_expr(&mut value.clone(), &mut given);
                    self.assigned_place(target, *span, writer, writes);
                }
                ast::Stmt::Expr(expression) => {
                    crate::syntax::walk::visit_expr(&mut expression.clone(), &mut given);
                }
                ast::Stmt::If(chain) => {
                    let mut link = Some(chain);
                    while let Some(current) = link {
                        self.assigned_places(&current.then.stmts, writer, writes);
                        link = match current.else_.as_deref() {
                            Some(ast::ElseBranch::If(next)) => Some(next),
                            Some(ast::ElseBranch::Block(block)) => {
                                self.assigned_places(&block.stmts, writer, writes);
                                None
                            }
                            None => None,
                        };
                    }
                }
                ast::Stmt::Match(matched) => {
                    for arm in &matched.arms {
                        self.assigned_places(&arm.body.stmts, writer, writes);
                    }
                }
                ast::Stmt::For {
                    var, range, body, ..
                } => {
                    writes.hidden.push(var.text.clone());
                    writes.loops.push((var.text.clone(), range.clone()));
                    self.assigned_places(&body.stmts, writer, writes);
                    writes.loops.pop();
                    writes.hidden.pop();
                }
                ast::Stmt::While { body, .. } => {
                    self.assigned_places(&body.stmts, writer, writes);
                }
                ast::Stmt::Process(_) | ast::Stmt::Use(_) | ast::Stmt::Return { .. } => {}
            }
            for (place, callee, at) in given.0 {
                if root(&place).is_some() && self.call_writes(&callee, at) {
                    self.assigned_place(&place, ast::stmt_span(statement), writer, writes);
                }
            }
        }
        writes.hidden.truncate(scope);
    }

    /// Note an assignment to `target`, if it is of one of the names, for each value of the loops that it names.
    fn assigned_place(
        &self,
        target: &ast::Expr,
        span: crate::diag::Span,
        writer: usize,
        writes: &mut Writes,
    ) {
        if let ast::Expr::Concat { parts, .. } | ast::Expr::Tuple { elems: parts, .. } = target {
            for part in parts {
                self.assigned_place(part, span, writer, writes);
            }
            return;
        }
        let wanted = writes.whole || !matches!(target, ast::Expr::Path(_));
        let Some(name) = root(target).filter(|_| wanted) else {
            return;
        };
        if writes.hidden.iter().any(|hidden| hidden == name) || !writes.names.contains(name) {
            return;
        }
        let mut places = vec![target.clone()];
        for (var, range) in &writes.loops {
            let text = crate::syntax::pretty::expr_string(target);
            let ast::Expr::Range { lo, hi, .. } = range else {
                continue;
            };
            let bounds = self.eval_const(lo, &self.cur_env);
            let bounds = bounds.zip(self.eval_const(hi, &self.cur_env));
            let Some((left, right)) = bounds.filter(|(left, right)| {
                block_locals::mentions_name(&text, var)
                    && (left.abs_diff(*right) as usize) < MOST_PLACES / places.len()
            }) else {
                continue;
            };
            places = (places.iter())
                .flat_map(|place| {
                    (loop_range(left, right).into_iter())
                        .map(|value| crate::ir::lower_helpers::subst_expr(place, var, value))
                })
                .collect();
        }
        (writes.places).extend(places.into_iter().map(|place| (writer, place, span)));
    }
}

/// A source of all of a signal.
fn whole(source: Source, span: crate::diag::Span) -> Driven {
    let text = String::new();
    Driven {
        source,
        instance: String::new(),
        port: String::new(),
        part: Vec::new(),
        place: ast::Expr::Path(ast::Path {
            segments: vec![ast::Ident { text, span }],
            span,
        }),
        span,
    }
}

/// What the connection `item` assigns.
fn connected_place(item: &crate::ir::ProceduralItem) -> Option<&ast::Expr> {
    match &item.body {
        ItemBody::Connection { assignment, .. } => match assignment.as_ref() {
            ast::Stmt::Assign { target, .. } => Some(target),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the part `one` of a signal is in the part `other`.
pub(super) fn within(one: &[PlaceStep], other: &[PlaceStep]) -> bool {
    one.len() >= other.len()
        && one.iter().zip(other).all(|steps| match steps {
            (PlaceStep::At(Some(one)), PlaceStep::At(Some(other))) => {
                other.0 <= one.0 && one.1 <= other.1
            }
            (PlaceStep::Field(one), PlaceStep::Field(other)) => one == other,
            _ => false,
        })
}
