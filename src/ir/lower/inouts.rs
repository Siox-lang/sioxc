//! An `inout` port connected to a part of a signal: an element, a slice.
//!
//! One connected to a whole signal is that signal (`port_aliases`). A part is
//! no signal, so the port is what VHDL makes of it (IEEE 1076, 14.7): it reads
//! the part, and what its entity drives is a source of the part. The second is
//! a signal of its own, which the items that write the port write instead.

use super::*;

/// Such a port, or one leaf of it.
pub(super) struct PartPort {
    /// What is read as the port.
    port: SignalId,
    /// What is driven as the port.
    drive: SignalId,
    /// The first item after those of its instance: from there on what writes
    /// the port is its connection.
    read: usize,
}

/// A part of a test's vector on a port that drives it.
pub(super) struct TestPart {
    pub instance: String,
    pub path: String,
    pub port: String,
    pub leaves: Vec<(String, SignalId, Option<ast::Direction>)>,
    pub value: ast::Expr,
    pub span: crate::diag::Span,
}

impl TestPart {
    pub fn inout(&self) -> bool {
        (self.leaves.iter()).all(|(_, _, dir)| *dir == Some(ast::Direction::Inout))
    }
}

/// The ports a name of a test is bound to.
type Bindings = HashMap<String, Vec<test_drivers::TestPort>>;

impl<'a> Lowering<'a> {
    /// Whether `port` reads what it is a source of through another signal.
    pub(super) fn reads_part(&self, port: SignalId) -> bool {
        self.part_ports.iter().any(|part| part.port == port)
    }

    /// An `inout` port on a name of the test `test` is an input and an output.
    pub(super) fn split_test_inouts(&mut self, test: &str, bindings: &mut Bindings) {
        let read = self.out.procedural_items.len();
        let mut names: Vec<_> = bindings.iter_mut().collect();
        names.sort_by(|a, b| a.0.cmp(b.0));
        for (_, ports) in names {
            let mut split = Vec::new();
            for (port, direction, span) in ports.iter_mut() {
                if *direction != Some(ast::Direction::Inout) {
                    continue;
                }
                let path = self.out.signals[port.0 as usize].path.clone();
                let Some(layout) = self.out.place_layout(&path).cloned() else {
                    continue;
                };
                let Some(own) = path.strip_prefix(&format!("{test}.")) else {
                    continue;
                };
                let drive = self.test_signal(test, &format!("{own}$drive"), &layout, *span);
                self.start_as(drive, *port);
                self.part_ports.push(PartPort {
                    port: *port,
                    drive,
                    read,
                });
                *direction = Some(ast::Direction::In);
                split.push((drive, Some(ast::Direction::Out), *span));
            }
            ports.retain(|(_, direction, _)| *direction != Some(ast::Direction::Inout));
            ports.extend(split);
        }
    }

    /// Whether `name`, which is on an `inout` port at `span`, is written by the
    /// test too, which is an error where that has no driver of its own.
    pub(super) fn refuse_written_inout(
        &mut self,
        impls: &[&ast::ImplDecl],
        name: &str,
        span: crate::diag::Span,
    ) -> bool {
        let written = self.test_writes(impls, name);
        if written {
            self.sink.emit(
                crate::diag::Diagnostic::error(format!(
                    "`{name}` is on an `inout` port, and what this test assigns to it has no \
                     driver of its own"
                ))
                .with_code(crate::diag::codes::INVALID_METHOD_CALL)
                .at(span)
                .help(
                    "a process of a test drives a net where it assigns the whole of a name: \
                     assign that, or build the net inside an entity",
                ),
            );
        }
        written
    }

    /// Add the signals of `name`, laid out as a port of the instance `inst` at
    /// `path`, and no port of its source.
    pub(super) fn add_port_signal(
        &mut self,
        path: &str,
        inst: &str,
        name: &str,
        layout: &SourceLayout,
        span: crate::diag::Span,
    ) {
        self.add_layout_signal(path, name, layout, span);
        // Named as the ports of the instance are where it is built.
        let own = |known: &str| {
            (known.strip_prefix(name))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
        };
        let names: Vec<String> = (self.locals.keys())
            .filter(|known| own(known))
            .cloned()
            .collect();
        for known in names {
            if let Some(signal) = self.locals.remove(&known) {
                self.locals.insert(format!("{inst}.{known}"), signal);
            }
        }
    }

    /// Start `drive` as `port` starts.
    pub(super) fn start_as(&mut self, drive: SignalId, port: SignalId) {
        self.out.signals[drive.0 as usize].init = self.out.signals[port.0 as usize].init.clone();
        if let Some(codes) = self.start_codes.get(&port.0).cloned() {
            self.start_codes.insert(drive.0, codes);
        }
    }

    /// The labels, lowest and highest, of a part of a vector, where constant.
    fn part_labels(&self, value: &ast::Expr) -> Option<(i64, i64)> {
        let ast::Expr::Index { index, .. } = value else {
            return None;
        };
        let known = |bound: &ast::Expr| self.eval_const(bound, &self.cur_env);
        match index.as_ref() {
            ast::Expr::Range { lo, hi, .. } => {
                let (left, right) = (known(lo)?, known(hi)?);
                Some((left.min(right), left.max(right)))
            }
            single => known(single).map(|label| (label, label)),
        }
    }

    /// Connect the `parts` of vectors of the test `test`. A vector that has
    /// more than one source for a part, or an `inout` port on it, is a net of
    /// the design. Any other stays the test's, which each output is copied to.
    pub(super) fn connect_test_parts(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        env: &HashMap<String, i64>,
        parts: Vec<TestPart>,
    ) {
        if parts.is_empty() {
            return;
        }
        let path = std::mem::replace(&mut self.cur_instance_path, test.into());
        let outer = std::mem::replace(&mut self.cur_env, env.clone());
        let mut by_name: std::collections::BTreeMap<String, Vec<TestPart>> = Default::default();
        for part in parts {
            let name = test_drivers::root(&part.value)
                .unwrap_or_default()
                .to_string();
            by_name.entry(name).or_default().push(part);
        }
        for (name, parts) in by_name {
            let inout = parts.iter().find(|part| part.inout()).map(|part| part.span);
            let mut labels: Vec<_> = parts
                .iter()
                .filter_map(|part| self.part_labels(&part.value))
                .collect();
            labels.sort_unstable();
            let shared = labels.windows(2).any(|pair| pair[1].0 <= pair[0].1);
            // What processes of the test drive beside them is a net by now.
            let mut net = (self.port_drivers.1.iter())
                .any(|driver| driver.test == test && driver.name == name);
            if !net && (inout.is_some() || shared) {
                match inout {
                    Some(span) if self.refuse_written_inout(impls, &name, span) => continue,
                    None if self.test_writes(impls, &name) => {}
                    _ => net = self.test_vector(impls, test, &name).is_some(),
                }
            }
            for part in parts {
                let place = body::port_place(&part.instance, &part.port, part.span);
                self.test_wiring = !net;
                match part.inout() {
                    true => self.connect_part_port(
                        &part.instance,
                        &part.path,
                        &part.port,
                        &part.leaves,
                        &part.value,
                        part.span,
                    ),
                    false => self.connect(part.value, place, part.span),
                }
                self.test_wiring = false;
            }
        }
        (self.cur_instance_path, self.cur_env) = (path, outer);
    }

    /// The vector `name` of `test` as a net of the design.
    fn test_vector(
        &mut self,
        impls: &[&ast::ImplDecl],
        test: &str,
        name: &str,
    ) -> Option<SignalId> {
        let path = format!("{test}.{name}");
        let layout = self.out.place_layout(&path)?.clone();
        let declaration =
            (impls.iter().flat_map(|part| &part.items)).find_map(|item| match item {
                ast::ImplItem::Let(declaration) if declaration.name.text == name => {
                    Some(declaration)
                }
                _ => None,
            })?;
        let net = self.test_signal(test, name, &layout, declaration.name.span);
        self.seed_test_signal(net, declaration);
        self.out.testbench_nets.insert(path, net);
        Some(net)
    }

    /// Connect the port `field` of the instance `inst`, at `path`, whose
    /// `leaves` they are, with `value` in both directions.
    pub(super) fn connect_part_port(
        &mut self,
        inst: &str,
        path: &str,
        field: &str,
        leaves: &[(String, SignalId, Option<ast::Direction>)],
        value: &ast::Expr,
        span: crate::diag::Span,
    ) {
        let read = self.out.procedural_items.len();
        self.connect(body::port_place(inst, field, span), value.clone(), span);
        // A test, or a generic that is not bound: nothing is connected here.
        if self.out.procedural_items.len() == read {
            return;
        }
        let Some(layout) = self
            .out
            .source_layouts
            .get(&format!("{path}.{field}"))
            .cloned()
        else {
            return;
        };
        let name = format!("{field}$drive");
        let before = self.out.signals.len();
        self.add_port_signal(path, inst, &name, &layout, span);
        for signal in before..self.out.signals.len() {
            let drive = SignalId(signal as u32);
            let suffix = &self.out.signals[signal].path[path.len() + 1 + name.len()..];
            let leaf = format!("{field}{suffix}");
            let Some(&(_, port, _)) = leaves.iter().find(|(known, ..)| *known == leaf) else {
                continue;
            };
            self.start_as(drive, port);
            self.part_ports.push(PartPort { port, drive, read });
        }
        self.connect(value.clone(), body::port_place(inst, &name, span), span);
    }

    /// Point what the items write as such a port at what the port drives.
    pub(super) fn drive_part_ports(&mut self) {
        let (signals, drivers) = std::mem::take(&mut self.port_drivers);
        self.out.metavalue_temps.extend(signals);
        self.out.test_drivers.extend(drivers);
        for PartPort { port, drive, read } in std::mem::take(&mut self.part_ports) {
            // Found by its name until now; it is no signal of the source.
            self.out.metavalue_temps.insert(drive.0);
            if self.out.meta_of.contains_key(&port.0) {
                self.driven_companion(drive);
            }
            for index in 0..self.out.procedural_items.len() {
                let item = &mut self.out.procedural_items[index];
                let writes = item.writes.contains(&port) || item.registers.contains(&port);
                if index >= read || !writes {
                    continue;
                }
                match &mut item.body {
                    ItemBody::Copy { to, .. } => *to = drive,
                    _ => item.contributions.push((port, drive)),
                }
                let parts = item.parts.iter_mut().map(|(signal, _)| signal);
                for signal in (item.writes.iter_mut())
                    .chain(&mut item.registers)
                    .chain(parts)
                    .filter(|signal| **signal == port)
                {
                    *signal = drive;
                }
                self.item_facts[index].redirect(port, drive);
            }
        }
    }
}
