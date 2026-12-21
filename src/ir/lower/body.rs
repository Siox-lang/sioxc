//! Entity implementation-body lowering and instance specialization.

use super::*;

impl<'a> Lowering<'a> {
    /// Fold constants owned by one entity implementation into the active
    /// instance environment. Callers snapshot the constant tables around this
    /// operation because equal leaf names in different impls are independent.
    pub(super) fn fold_impl_constants(&mut self, entity_id: DefId, env: &mut HashMap<String, i64>) {
        let body_consts: Vec<&ast::ConstDecl> = self
            .impls
            .get(&entity_id)
            .map(|impls| {
                impls
                    .iter()
                    .flat_map(|im| &im.items)
                    .filter_map(|item| match item {
                        ast::ImplItem::Const(constant) => Some(constant),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for constant in &body_consts {
            let name = &constant.name.text;
            self.consts.remove(name);
            self.const_values.remove(name);
            self.const_arrays.remove(name);
            self.consts_real.remove(name);
            self.const_ranges.remove(name);
            let member = |key: &String| {
                key.strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
            };
            self.const_values.retain(|key, _| !member(key));
            self.const_arrays.retain(|key, _| !member(key));
            self.consts.retain(|key, _| !member(key));
        }
        for _ in 0..=body_consts.len() {
            let mut progressed = false;
            for constant in &body_consts {
                let mut scope = self.consts.clone();
                scope.extend(env.iter().map(|(name, value)| (name.clone(), *value)));
                if self.fold_const(&constant.name.text, constant, &scope) {
                    progressed = true;
                    if let Some(&value) = self.consts.get(&constant.name.text) {
                        env.insert(constant.name.text.clone(), value);
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        for constant in &body_consts {
            self.report_unfolded_constant(&constant.name.text, constant);
        }
    }

    /// Lower an entity's impl body: declarations, processes and concurrent
    /// statements.
    pub(super) fn lower_body(
        &mut self,
        entity_id: DefId,
        path: &str,
        env: &HashMap<String, i64>,
        type_env: &HashMap<String, ast::Type>,
        aliases: &HashMap<String, SignalId>,
        is_root: bool,
    ) -> HashMap<String, (SignalId, Option<ast::Direction>)> {
        let Some(edecl) = self.entities.get(&entity_id).copied() else {
            return HashMap::new();
        };

        // Save the caller's scope; give this body a fresh one.
        let saved_instance_path = std::mem::replace(&mut self.cur_instance_path, path.to_string());
        let saved_locals = std::mem::take(&mut self.locals);
        let saved_enum = std::mem::take(&mut self.local_enum);
        let saved_struct = std::mem::take(&mut self.local_struct);
        let saved_struct_repr = std::mem::take(&mut self.local_struct_repr);
        let saved_char = std::mem::take(&mut self.local_char);
        let saved_array = std::mem::take(&mut self.local_array);
        let saved_numeric = std::mem::take(&mut self.local_numeric);
        let saved_instance_arrays = std::mem::take(&mut self.instance_arrays);
        // A Rust-style binder may rename: `impl<M: integer> Counter<M>` calls
        // the entity's first parameter `M` inside its own body. Every lookup
        // below — signal widths as much as expressions — goes through `env`,
        // which is keyed by the entity's declared names, so extend it with
        // each impl's names bound by position, as Rust binds them.
        let mut renamed = env.clone();
        let mut renamed_types = type_env.clone();
        {
            let bodies: Vec<&ast::ImplDecl> =
                self.impls.get(&entity_id).cloned().unwrap_or_default();
            for im in bodies {
                let ast::Type::Generic { args, .. } = &im.target else {
                    continue;
                };
                for (i, arg) in args.iter().enumerate() {
                    let ast::GenericArg::Positional(ast::Expr::Path(path)) = arg else {
                        continue;
                    };
                    let ([seg], Some(param)) =
                        (path.segments.as_slice(), edecl.params.params.get(i))
                    else {
                        continue;
                    };
                    if seg.text == param.name.text {
                        continue;
                    }
                    if let Some(&value) = env.get(&param.name.text) {
                        renamed.insert(seg.text.clone(), value);
                    }
                    if let Some(ty) = type_env.get(&param.name.text) {
                        renamed_types.insert(seg.text.clone(), ty.clone());
                    }
                }
            }
        }
        // Constants declared *inside* an implementation (spec 3.3) were never
        // collected — only module-level ones were — so `const MAX: unsigned<W>
        // = (1 << W) - 1;` compiled and then every read reported the name as
        // unknown. They fold here rather than globally because the spec's own
        // example depends on the entity's parameters, so one declaration is a
        // different number per instance. They go into the *env* as well as the
        // constant tables: array sizes and slice bounds resolve through the
        // env, so a constant missing from it left `let regs: [unsigned<8>; K]`
        // with no elements at all.
        let saved_consts = self.consts.clone();
        let saved_const_values = self.const_values.clone();
        let saved_const_arrays = self.const_arrays.clone();
        let saved_consts_real = self.consts_real.clone();
        let saved_const_ranges = self.const_ranges.clone();
        self.fold_impl_constants(entity_id, &mut renamed);
        let env = &renamed;
        let type_env = &renamed_types;
        let saved_env = std::mem::replace(&mut self.cur_env, env.clone());
        let saved_type_env = std::mem::replace(&mut self.cur_type_env, type_env.clone());
        self.lower_stack.push(entity_id);
        // Ports (struct/array-typed ones flatten to leaves), then the port map.
        // An `inout` port aliased to a parent net reuses that net's signal
        // instead of allocating its own: the body's `pin = expr` then drives the
        // shared net (resolving across instances) and reads of `pin` read the
        // resolved value — Verilog's bidirectional-port model.
        for p in &edecl.ports {
            self.add_typed_signal(path, &p.name.text, &p.ty, env, p.span);
        }
        // An aliased `inout` port repoints its (leaf) name at the shared parent
        // net (keeping the type metadata just registered), so the body drives and
        // reads that net directly. The port's own allocated signal is left
        // unused. A scalar port aliases one name (`s`); a struct/array `inout`
        // port aliases each flattened leaf (`s.valid`, `s.data`).
        for (name, &net) in aliases {
            if self.locals.contains_key(name) {
                if let Some(own) = self.locals.insert(name.clone(), net) {
                    (self.port_aliases.entry(path.to_string()).or_default()).push((own, net));
                }
            }
        }
        // The port map. A scalar port is one entry (`s`); a struct/array port
        // flattens to one entry per leaf (`s.valid`, `s.data`, `bus[0]`), each
        // tagged with the port's direction, so a parent can wire every leaf.
        // (Only port signals exist in `locals` at this point — `let` state
        // signals are added below — so the prefix scan can't catch a non-port.)
        let mut ports: HashMap<String, (SignalId, Option<ast::Direction>)> = HashMap::new();
        let mut new_out_ports: Vec<SignalId> = Vec::new();
        for p in &edecl.ports {
            let dot = format!("{}.", p.name.text);
            let idx = format!("{}[", p.name.text);
            // An applied-view port (`bus: Source Stream`) gives each leaf its
            // direction from the view (`out valid; in ready;`); a plain port
            // applies its single direction to every leaf.
            // An array of views (`down: [Bus; 4] Source`) applies the view to
            // each element, so `down[2].valid` takes `valid`'s direction.
            let mut element = &p.ty;
            while let ast::Type::Indexed { base, .. } = element {
                element = base;
            }
            let view = self.view_of(element).and_then(|k| self.view_dirs.get(&k));
            for (k, &id) in &self.locals {
                if *k == p.name.text || k.starts_with(&dot) || k.starts_with(&idx) {
                    let dir = match view {
                        Some(m) => view_leaf(&k[p.name.text.len()..])
                            .and_then(|field| m.get(field).copied())
                            .or(p.dir),
                        None => p.dir,
                    };
                    // A plain (non-bus-mode) `out` port must be driven inside the
                    // entity; record it for the undriven check. Bus-mode leaves
                    // and `inout` are excluded (their drive model differs).
                    if !edecl.is_extern && view.is_none() && dir == Some(ast::Direction::Out) {
                        new_out_ports.push(id);
                    }
                    ports.insert(k.clone(), (id, dir));
                }
            }
        }
        self.plain_out_ports.extend(new_out_ports);

        // `let` items: instance bindings are collected for recursion; the rest
        // become state signals.
        let impls: Vec<&ast::ImplDecl> = self.impls.get(&entity_id).cloned().unwrap_or_default();
        let mut subinsts: Vec<(String, ast::Type, Vec<ast::ConnectArg>)> = Vec::new();
        // Generate loops (`for i in 0..n { let s: Sub = { .. } }`) unroll here,
        // substituting the loop index into each instance's type args and
        // connections so the flattened element signals (`wires[i]`) resolve.
        for im in &impls {
            for item in &im.items {
                if let ast::ImplItem::Stmt(s) = item {
                    gather_generate(
                        s,
                        env,
                        &crate::elab::GenPath::default(),
                        &self.entities,
                        self.resolved,
                        &self.free_fns,
                        &mut subinsts,
                    );
                }
            }
        }
        // Generated instances are the ones elaboration built: a generate
        // `if` lowering could not fold gathered both branches (#624).
        if let Some(built) = self.built_children.get(path) {
            subinsts.retain(|(name, _, _)| built.contains(name));
        }
        for im in &impls {
            for item in &im.items {
                if let ast::ImplItem::Let(l) = item {
                    // `let s: Sub = { .. }` / `let s: Sub [= { .. }]`: a
                    // sub-instance, not a signal. A `let s: T` whose `T` is
                    // *this* entity's type parameter (bound to a concrete type,
                    // e.g. `unsigned<8>`) is a signal even when some entity is also
                    // named `T` — let it fall through to the signal path, where
                    // `add_typed_signal` substitutes `T` via `cur_type_env`.
                    if let Some((cty, args)) = instance_let_parts(l, &self.entities, self.resolved)
                    {
                        let is_type_param =
                            type_head_name(&cty).is_some_and(|h| self.cur_type_env.contains_key(h));
                        if !is_type_param {
                            subinsts.push((l.name.text.clone(), cty, args));
                            continue;
                        }
                    }
                    // `let stage: [Cell; N];`: N instances, not signals, every
                    // one built; `stage[i] = Cell { .. }` and later port
                    // writes wire them (#290).
                    // `[[Cell; R]; C]` nests (#300).
                    let slots =
                        l.ty.as_ref()
                            .filter(|_| l.value.is_none())
                            .and_then(|ty| crate::elab::instance_array_slots(ty, env));
                    if let Some((base, slots)) = slots {
                        let entity = type_def_id(base, self.resolved)
                            .is_some_and(|id| self.entities.contains_key(&id))
                            && !type_head_name(base)
                                .is_some_and(|head| self.cur_type_env.contains_key(head));
                        if entity {
                            self.instance_arrays.insert(l.name.text.clone());
                            // Simulated as processes, a runtime index into
                            // it (`cells[k].load(v)`) writes through its
                            // labels, as a testbench's does (#309).
                            if let Some(ty) = l.ty.as_ref() {
                                let layout = self.source_layout(ty, env);
                                (self.out.source_layouts)
                                    .insert(format!("{path}.{}", l.name.text), layout);
                            }
                            // Each level's labels, for bounds checks; no signals.
                            for slot in &slots {
                                let mut prefix = l.name.text.clone();
                                for label in slot
                                    .trim_start_matches('[')
                                    .trim_end_matches(']')
                                    .split("][")
                                {
                                    let Ok(label) = label.parse::<i64>() else {
                                        break;
                                    };
                                    let labels =
                                        self.local_array.entry(prefix.clone()).or_default();
                                    if !labels.contains(&label) {
                                        labels.push(label);
                                    }
                                    prefix = format!("{prefix}[{label}]");
                                }
                            }
                            // Every slot exists; a construction only wires
                            // the one it names.
                            for slot in slots {
                                let name = format!("{}{slot}", l.name.text);
                                if !subinsts.iter().any(|(built, _, _)| *built == name) {
                                    subinsts.push((name, base.clone(), Vec::new()));
                                }
                            }
                            continue;
                        }
                    }
                    // `let s: string = "hello";`: the literal sets the range.
                    let unconstrained = match &l.ty {
                        None => true,
                        Some(t) => matches!(
                            self.resolve_alias(t),
                            ast::Type::Indexed { index: None, .. }
                        ),
                    };
                    if unconstrained {
                        if let Some(ast::Expr::StrLit { text, .. }) = &l.value {
                            self.add_char_array(path, &l.name.text, text.chars().count(), l.span);
                            continue;
                        }
                        // `let s: [Char] = read<[Char]>("f.txt");` — the
                        // compiler reads UTF-8; its code-point length sets the
                        // otherwise unconstrained range.
                        if let Some((requested, fpath)) =
                            l.value.as_ref().and_then(Self::fs_read_call)
                        {
                            if matches!(requested, ast::Type::Indexed { base, .. }
                                if self.type_resolves_to(base, "Char"))
                            {
                                match std::fs::read_to_string(self.base_dir.join(fpath)) {
                                    Ok(text) => {
                                        let chars: Vec<char> = text.chars().collect();
                                        self.add_char_array(
                                            path,
                                            &l.name.text,
                                            chars.len(),
                                            l.span,
                                        );
                                        for (i, c) in chars.iter().enumerate() {
                                            if let Some(&id) =
                                                self.locals.get(&format!("{}[{i}]", l.name.text))
                                            {
                                                self.out.signals[id.0 as usize].init =
                                                    vec![*c as u32 as u64];
                                            }
                                        }
                                    }
                                    Err(e) => self.sink.emit(
                                        crate::diag::Diagnostic::error(format!(
                                            "read<[Char; N]>(\"{fpath}\"): {e}"
                                        ))
                                        .with_code(crate::diag::codes::COMPILE_TIME_IO)
                                        .at(l.span),
                                    ),
                                }
                                continue;
                            }
                        }
                    }
                    if let Some(ty) = &l.ty {
                        self.add_typed_signal(path, &l.name.text, ty, env, l.span);
                    } else {
                        self.add_signal(path, &l.name.text, 0, l.span);
                    }
                    // A string initializer on a flattened array
                    // (`let arr: [Color; 3] = "rgb"`) seeds each element: a
                    // char-enum variant, or a `Char` code point.
                    if let Some(ast::Expr::StrLit { text, .. }) = &l.value {
                        if let Some(indices) = self.local_array.get(&l.name.text).cloned() {
                            for (c, i) in text.chars().zip(&indices) {
                                if let Some(&id) = self.locals.get(&format!("{}[{i}]", l.name.text))
                                {
                                    let en = self.out.signals[id.0 as usize].enum_type.clone();
                                    let v = en
                                        .and_then(|e| self.char_disc(c, &e))
                                        .unwrap_or(c as u32 as u64);
                                    self.out.signals[id.0 as usize].init = vec![v];
                                }
                            }
                        }
                    }
                    // A struct-literal initializer (`let p: P = { .a = 1 }`)
                    // seeds each field signal. The testbench interpreter has
                    // always honoured this; hardware lowering did not, so an
                    // entity-level struct local silently powered on at 0.
                    if let Some(ast::Expr::Construct { args, spread, .. }) = &l.value {
                        let head = l.ty.as_ref().and_then(type_head_name).map(str::to_string);
                        self.seed_struct_literal(
                            &l.name.text,
                            head.as_deref(),
                            args,
                            spread.as_deref(),
                            l.span,
                        );
                    } else if self.local_struct.contains_key(&l.name.text) {
                        // A struct local initialized by anything else. The
                        // scalar fold below never sees these: it is reached
                        // through `locals[name]`, and a struct has signals only
                        // under `name.field`. So `let p: Pair = make(6)` seeded
                        // nothing and every field powered on at zero, silently.
                        if let Some(value) = &l.value {
                            let head = l.ty.as_ref().and_then(type_head_name).map(str::to_string);
                            // A newtype over an array (`Matrix<T, R, C>([[T; C]; R])`)
                            // of an array literal, written as one or by its
                            // conversion: its position `.0` is that literal.
                            let newtype = head
                                .as_deref()
                                .and_then(|h| self.newtype_array_args(h, value));
                            match newtype
                                .map(|args| (args, None))
                                .or_else(|| self.struct_literal_from_call(value))
                            {
                                Some((fields, spread)) => self.seed_struct_literal(
                                    &l.name.text,
                                    head.as_deref(),
                                    &fields,
                                    spread.as_ref(),
                                    l.span,
                                ),
                                // A default construction (`Pair::new()`,
                                // `Pair()`) names no declared function, and its
                                // structural zeros are the right answer — the
                                // one shape here that must stay silent.
                                None if Self::is_default_construction(value)
                                    && !self.resolves_to_declared_fn(value) => {}
                                // Everything else has no power-on value this
                                // can fold: a body that is not one returned
                                // literal, or a read of another signal. Say so
                                // rather than powering on at zero — the help
                                // names the spelling that works. This matches
                                // the scalar rule exactly, where even a copy
                                // from a constant-initialized local
                                // (`let b: unsigned<8> = a`) is E-P021: an
                                // initializer folds constants, and reading a
                                // signal is not folding.
                                // A whole struct constant (`let p: Pair = K`)
                                // *is* a constant, and the scalar spelling of
                                // it folds, so this seeds rather than reports.
                                None if self.seed_from_struct_const(&l.name.text, value) => {}
                                // A positional literal (`let p: Pair = { 6, 7 }`)
                                // is the named form without the field names.
                                None if head
                                    .as_deref()
                                    .and_then(|h| self.positional_struct_args(h, value))
                                    .is_some() =>
                                {
                                    let args = head
                                        .as_deref()
                                        .and_then(|h| self.positional_struct_args(h, value))
                                        .unwrap_or_default();
                                    self.seed_struct_literal(
                                        &l.name.text,
                                        head.as_deref(),
                                        &args,
                                        None,
                                        l.span,
                                    );
                                }
                                None => {
                                    self.report_non_constant_init(&l.name.text, l.span);
                                }
                            }
                        }
                    }
                    // An array-literal initializer (`let rom: [unsigned<8>; 4] =
                    // [1, 2, 3, 4]`) seeds each element, as the string and
                    // struct-literal forms above do. Without it a lookup table
                    // written this way powered on at 0 in every element and
                    // read back as zeros with no diagnostic.
                    // This used to walk the elements itself, with `enumerate`
                    // for the index and no case for an element that is a
                    // struct. `seed_elements` is the same walk done once: it
                    // takes the indices from the declared range (so a
                    // non-zero-based array seeds the right elements) and seeds
                    // an aggregate element through the struct path.
                    let plain_packed = |this: &Self| {
                        this.persisted_layout(&l.name.text)
                            .is_some_and(SourceLayout::is_packed_array)
                    };
                    if let Some(ast::Expr::Array { elems, .. }) = &l.value {
                        let name = l.name.text.clone();
                        self.seed_elements(&name, elems.iter().collect(), l.span);
                    } else if let Some(value) = l.value.as_ref().filter(|value| {
                        (self.local_array.contains_key(&l.name.text) || plain_packed(self))
                            && !self.local_struct.contains_key(&l.name.text)
                            && !matches!(value, ast::Expr::StrLit { .. })
                            && Self::fs_read_call(value).is_none()
                    }) {
                        let name = l.name.text.clone();
                        self.seed_array_from(&name, value, l.span);
                    }
                    // A value-less internal `let` in a component entity must be
                    // driven; record its leaves for the undriven check. Root
                    // Root entities are excluded: their wires are stimulus fed
                    // externally, so they are not forgotten internal drives.
                    // An instance array (`let stage: [Inc; N]`, Inc an entity) is
                    // built element-wise, not driven — never a signal to check.
                    let is_instance_array = l.ty.as_ref().is_some_and(|ty| {
                        type_def_id(ty, self.resolved)
                            .is_some_and(|id| self.entities.contains_key(&id))
                            && !type_head_name(ty)
                                .is_some_and(|head| self.cur_type_env.contains_key(head))
                    });
                    if is_instance_array {
                        self.instance_arrays.insert(l.name.text.clone());
                    }
                    // A default the syntax pass wrote (spanning the `let`)
                    // is no assignment: never driven, it is still reported,
                    // as an enum's default is (#708).
                    let generated_default = l
                        .value
                        .as_ref()
                        .is_some_and(|value| ast::expr_span(value) == l.span);
                    if (l.value.is_none() || generated_default) && !is_instance_array && !is_root {
                        let dot = format!("{}.", l.name.text);
                        let idx = format!("{}[", l.name.text);
                        let mut leaves: Vec<SignalId> = self
                            .locals
                            .iter()
                            .filter(|(k, _)| {
                                **k == l.name.text || k.starts_with(&dot) || k.starts_with(&idx)
                            })
                            .map(|(_, &id)| id)
                            .collect();
                        // `locals` is a `HashMap`; declaration order keeps the
                        // warnings these lists feed in one order every build.
                        leaves.sort_unstable_by_key(|id| id.0);
                        self.undriven_lets.extend(leaves);
                    }
                    if !is_instance_array && !is_root {
                        let dot = format!("{}.", l.name.text);
                        let idx = format!("{}[", l.name.text);
                        let mut leaves: Vec<SignalId> = self
                            .locals
                            .iter()
                            .filter(|(k, _)| {
                                **k == l.name.text || k.starts_with(&dot) || k.starts_with(&idx)
                            })
                            .map(|(_, &id)| id)
                            .collect();
                        leaves.sort_unstable_by_key(|id| id.0);
                        self.unused_lets.extend(leaves);
                    }
                    // A typed file constructor is owned by elaboration here:
                    // text decodes UTF-8 into Char leaves, while binary packs
                    // little-endian integers and then stores them through the
                    // requested destination representation.
                    if let Some((requested, fpath)) = l.value.as_ref().and_then(Self::fs_read_call)
                    {
                        if matches!(requested, ast::Type::Indexed { base, .. }
                                if self.type_resolves_to(base, "Char"))
                        {
                            if let Some(indices) = self.local_array.get(&l.name.text).cloned() {
                                match std::fs::read_to_string(self.base_dir.join(fpath)) {
                                    Ok(text) => {
                                        let chars = text.chars().collect::<Vec<_>>();
                                        if chars.len() > indices.len() {
                                            self.sink.emit(
                                                crate::diag::Diagnostic::error(format!(
                                                    "read<[Char; N]>(\"{fpath}\"): {} characters do not fit `{}` ({} elements)",
                                                    chars.len(),
                                                    l.name.text,
                                                    indices.len()
                                                ))
                                                .with_code(crate::diag::codes::COMPILE_TIME_IO)
                                                .at(l.span),
                                            );
                                        }
                                        for (position, index) in indices.iter().enumerate() {
                                            if let Some(&id) = self
                                                .locals
                                                .get(&format!("{}[{index}]", l.name.text))
                                            {
                                                self.out.signals[id.0 as usize].init = vec![chars
                                                    .get(position)
                                                    .copied()
                                                    .map(|character| character as u32 as u64)
                                                    .unwrap_or(0)];
                                            }
                                        }
                                    }
                                    Err(error) => self.sink.emit(
                                        crate::diag::Diagnostic::error(format!(
                                            "read<[Char; N]>(\"{fpath}\"): {error}"
                                        ))
                                        .with_code(crate::diag::codes::COMPILE_TIME_IO)
                                        .at(l.span),
                                    ),
                                }
                            }
                            continue;
                        }

                        let targets = self
                            .local_array
                            .get(&l.name.text)
                            .map(|indices| {
                                indices
                                    .iter()
                                    .filter_map(|index| {
                                        self.locals
                                            .get(&format!("{}[{index}]", l.name.text))
                                            .copied()
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .or_else(|| self.locals.get(&l.name.text).copied().map(|id| vec![id]))
                            .unwrap_or_default();
                        match std::fs::read(self.base_dir.join(fpath)) {
                            Ok(bytes) if !targets.is_empty() => {
                                // A file holds each element in bytes of its own.
                                let width = self.out.signals[targets[0].0 as usize].width.max(1);
                                let vector = self.composite_vector_bits(targets[0]);
                                let (count, element_width) = if let Some(bits) = vector {
                                    ((width / self.signal_field(targets[0])) as usize, bits)
                                } else if plain_packed(self) {
                                    let field = self.signal_field(targets[0]);
                                    ((width / field) as usize, field)
                                } else {
                                    (targets.len(), width)
                                };
                                let element_bytes = element_width.div_ceil(8) as usize;
                                let capacity = element_bytes.saturating_mul(count);
                                if bytes.len() > capacity {
                                    self.sink.emit(
                                        crate::diag::Diagnostic::error(format!(
                                            "read<{}>(\"{fpath}\"): {} bytes do not fit `{}` ({} elements x {element_bytes} bytes)",
                                            crate::syntax::pretty::type_str(requested),
                                            bytes.len(),
                                            l.name.text,
                                            count
                                        ))
                                        .with_code(crate::diag::codes::COMPILE_TIME_IO)
                                        .at(l.span),
                                    );
                                }
                                if let (Some(_), [id]) = (vector, targets.as_slice()) {
                                    let planes: Vec<(u32, Vec<u64>)> = (0..count)
                                        .map(|k| {
                                            let position = (count - 1 - k) as u32;
                                            let at = k.saturating_mul(element_bytes);
                                            let plane = file_integer_words(
                                                &bytes,
                                                at,
                                                element_bytes,
                                                element_width,
                                            );
                                            (position, plane)
                                        })
                                        .collect();
                                    self.seed_composite_planes(*id, &planes);
                                    continue;
                                }
                                if let (true, [id]) = (plain_packed(self), targets.as_slice()) {
                                    let code = |bytes: &[u8]| {
                                        let length = bytes.len();
                                        file_integer_words(bytes, 0, length, element_width)[0]
                                    };
                                    let elements: Vec<u64> =
                                        bytes.chunks(element_bytes).map(code).collect();
                                    self.seed_element_words(*id, &elements);
                                    continue;
                                }
                                for (position, id) in targets.into_iter().enumerate() {
                                    self.out.signals[id.0 as usize].init = file_integer_words(
                                        &bytes,
                                        position.saturating_mul(element_bytes),
                                        element_bytes,
                                        element_width,
                                    );
                                }
                            }
                            Ok(_) => {}
                            Err(error) => self.sink.emit(
                                crate::diag::Diagnostic::error(format!(
                                    "read<{}>(\"{fpath}\"): {error}",
                                    crate::syntax::pretty::type_str(requested)
                                ))
                                .with_code(crate::diag::codes::COMPILE_TIME_IO)
                                .at(l.span),
                            ),
                        }
                        continue;
                    }
                    // A constant initializer is the signal's reset value.
                    if let (Some(v), Some(&id)) = (&l.value, self.locals.get(&l.name.text)) {
                        let seeded = match self.family_literal(v).map(<[ast::Expr]>::to_vec) {
                            Some(elements) => self.seed_family_literal(id, &l.name.text, &elements),
                            // Seeded with the arrays above.
                            None if plain_packed(self)
                                && !matches!(v, ast::Expr::StrLit { .. }) =>
                            {
                                true
                            }
                            None => self.seed_constant_leaf(id, v),
                        };
                        if !seeded {
                            self.report_non_constant_init(&l.name.text, l.span);
                        }
                    }
                }
            }
        }

        // Sub-instances: lower each under `path.inst`, then wire its ports. An
        // `in` port is driven from the parent's signal; an `out` port drives the
        // parent's. The recursion saves/restores this body's scope, so the
        // parent's names resolve again here.
        for (inst, cty, conns) in &subinsts {
            let Some(sub_id) = type_def_id(cty, self.resolved) else {
                continue;
            };
            // Cyclic instantiation (already diagnosed by the elaborator): don't
            // recurse back into an entity that is still being lowered.
            if self.lower_stack.contains(&sub_id) {
                continue;
            }
            let sub_path = format!("{path}.{inst}");
            let mut sub_env = self.consts.clone();
            sub_env.extend(self.construct_params(cty, sub_id, env));
            let sub_type_env = self.construct_type_params(cty, sub_id);

            // Resolve `inout` connections to the parent net they share *before*
            // lowering the child, so its port aliases to that net. A scalar
            // inout whose parent side isn't a plain signal is left un-aliased
            // (falls back to the in/out wiring below).
            // Normalized `(port, value)` connections (positional bound to port
            // order), used both for inout aliasing and the wiring below.
            let norm = self.norm_conns(conns, sub_id);
            let mut aliases: HashMap<String, SignalId> = HashMap::new();
            if let Some(decl) = self.entities.get(&sub_id).copied() {
                // `child.io = io;` after the instance drives the port one way:
                // the child's own drivers never reached the parent net (#191).
                // An inout shares its net only through the construction.
                for item in impls.iter().flat_map(|im| &im.items) {
                    let ast::ImplItem::Stmt(ast::Stmt::Assign { target, span, .. }) = item else {
                        continue;
                    };
                    let ast::Expr::Field { base, field, .. } = target else {
                        continue;
                    };
                    let inout = decl
                        .ports
                        .iter()
                        .any(|p| p.dir == Some(ast::Direction::Inout) && p.name.text == field.text);
                    if inout && expr_path(base).as_deref() == Some(inst.as_str()) {
                        self.sink.emit(
                            crate::diag::Diagnostic::error(format!(
                                "inout port `{inst}.{}` is connected by assignment",
                                field.text
                            ))
                            .with_code(crate::diag::codes::TYPE_MISMATCH)
                            .at(*span)
                            .help(format!(
                                "an inout port shares its net only where the instance is built: \
                                 `let {inst}: {} = {{ .{} = net }};`",
                                crate::syntax::pretty::type_str(cty),
                                field.text
                            )),
                        );
                    }
                }
                for p in &decl.ports {
                    if p.dir != Some(ast::Direction::Inout) {
                        continue;
                    }
                    let value = norm
                        .iter()
                        .find(|(port, _)| *port == p.name.text)
                        .map(|(_, v)| v.clone());
                    let Some(value) = value else { continue };
                    // Scalar inout: the whole port shares the parent net.
                    if let Some(net) = self.target_signal(&value) {
                        aliases.insert(p.name.text.clone(), net);
                    }
                    // Struct/array inout: alias each leaf of the connected net
                    // (`link.valid`, `bus[0]`) onto the matching port leaf
                    // (`s.valid`, `pin[0]`), so every leaf resolves across the
                    // instances through the shared net.
                    if let Some(net_path) = expr_path(&value) {
                        let dot = format!("{net_path}.");
                        let idx = format!("{net_path}[");
                        for (k, &id) in &self.locals {
                            if let Some(rest) = k.strip_prefix(&dot) {
                                aliases.insert(format!("{}.{}", p.name.text, rest), id);
                            } else if let Some(rest) = k.strip_prefix(&idx) {
                                aliases.insert(format!("{}[{}", p.name.text, rest), id);
                            }
                        }
                    }
                }
            }

            let sub_ports =
                self.lower_body(sub_id, &sub_path, &sub_env, &sub_type_env, &aliases, false);
            // Expose the sub-instance's ports in this scope so `inst.port`
            // (and `stage[i].port`) reads resolve to the child's signal —
            // an output need not be wired to a local to be read.
            for (port, &(sig, _)) in &sub_ports {
                self.locals.entry(format!("{inst}.{port}")).or_insert(sig);
                // Each array a port path passes through (`data` of
                // `data[2]`, `buses` and `buses[1].x` of `buses[1].x[0]`)
                // gets its labels, so a runtime index can select among the
                // child's elements, as among a local array's (#306).
                let mut rest = port.as_str();
                let mut consumed = 0;
                while let Some(open) = rest.find('[') {
                    let Some(close) = rest[open..].find(']').map(|close| open + close) else {
                        break;
                    };
                    if let Ok(label) = rest[open + 1..close].parse::<i64>() {
                        let array = format!("{inst}.{}", &port[..consumed + open]);
                        let labels = self.local_array.entry(array).or_default();
                        if !labels.contains(&label) {
                            labels.push(label);
                            labels.sort_unstable();
                        }
                    }
                    consumed += close + 1;
                    rest = &port[consumed..];
                }
            }
            for (field, value) in &norm {
                let field = field.as_str();
                // The child port's leaves: the port itself (`s`) plus any
                // flattened struct/array members (`s.valid`, `bus[0]`).
                let dot = format!("{field}.");
                let idx = format!("{field}[");
                let mut leaves: Vec<(String, SignalId, Option<ast::Direction>)> = sub_ports
                    .iter()
                    .filter(|(k, _)| **k == *field || k.starts_with(&dot) || k.starts_with(&idx))
                    .map(|(k, &(id, d))| (k.clone(), id, d))
                    .collect();
                // `sub_ports` is a `HashMap`. Sort once here so every path below
                // emits its drivers in one order; the struct-literal path used
                // the hash order, so the same connection compiled differently
                // from build to build.
                leaves.sort_by(|a, b| a.0.cmp(&b.0));
                if leaves.is_empty() {
                    continue;
                }
                // A newtype port (`a.0[i]` leaves) wired to the value it wraps.
                let wrapped = leaves.iter().all(|(k, _, _)| {
                    k[field.len()..].starts_with(".0.") || k[field.len()..].starts_with(".0[")
                });
                let inner = wrapped.then(|| self.newtype_connection(value)).flatten();
                let value = inner.unwrap_or(value);

                // A scalar port (one leaf named exactly `field`): the connection
                // value may be any expression (`.en = ea`, `.val = 5`).
                if leaves.len() == 1 && leaves[0].0 == *field {
                    let (_, child_id, dir) = leaves[0];
                    // An aliased inout is already wired to the shared net.
                    if dir == Some(ast::Direction::Inout) && aliases.contains_key(field) {
                        continue;
                    }
                    if dir == Some(ast::Direction::Out) {
                        if let Some(target) = self.target_signal(value) {
                            let ctx = self.next_ctx_at(ast::expr_span(value));
                            self.hardware.drivers.push(Driver {
                                span: self.cur_span,
                                target,
                                cond: None,
                                expr: Expr::Current(child_id),
                                ctx,
                                part: Vec::new(),
                            });
                        } else if matches!(value, ast::Expr::Index { .. }) {
                            // `.y = y[3..0]` or `.y = y[3]`: the output drives
                            // that part of a packed vector, in its own context,
                            // as `y[3..0] = c.y;` would. Without a signal to
                            // name, the connection was dropped and `y` reported
                            // as never driven.
                            self.connect_output_place(value, child_id);
                        }
                    } else {
                        let expr = self.lower_for_signal(value, child_id);
                        let ctx = self.next_ctx_at(ast::expr_span(value));
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: child_id,
                            cond: None,
                            expr,
                            ctx,
                            part: Vec::new(),
                        });
                    }
                    continue;
                }

                // A composite (struct/array) port connected to a *literal*
                // has no parent signal to wire leaf-by-leaf, so drive each
                // leaf from the matching field. Without this the whole
                // connection was dropped in silence and the port kept its
                // default — a scalar port has always accepted a value here.
                if expr_path(value).is_none()
                    && self.slice_connection(value, &leaves, field).is_none()
                {
                    // Read through the port's own layout, any nesting of
                    // arrays and structs drives its leaves (#355).
                    if let Some(values) = self.port_literal_leaves(value, &leaves, field) {
                        for (k, child_id, dir) in &leaves {
                            if *dir == Some(ast::Direction::Out) {
                                continue;
                            }
                            let Some(expr) = values.get(&k[field.len()..]) else {
                                continue;
                            };
                            let ctx = self.next_ctx_at(ast::expr_span(value));
                            self.hardware.drivers.push(Driver {
                                span: self.cur_span,
                                target: *child_id,
                                cond: None,
                                expr: expr.clone(),
                                ctx,
                                part: Vec::new(),
                            });
                        }
                        continue;
                    }
                    if let ast::Expr::Construct { args, .. } = value {
                        let mut fields: HashMap<String, &ast::Expr> = HashMap::new();
                        literal_leaves(args, "", &mut fields);
                        for (k, child_id, dir) in &leaves {
                            if *dir == Some(ast::Direction::Out) {
                                continue;
                            }
                            let Some(field_value) = fields.get(&k[field.len()..]) else {
                                continue;
                            };
                            let expr = self.lower_expr(field_value);
                            let ctx = self.next_ctx_at(ast::expr_span(field_value));
                            self.hardware.drivers.push(Driver {
                                span: self.cur_span,
                                target: *child_id,
                                cond: None,
                                expr,
                                ctx,
                                part: Vec::new(),
                            });
                        }
                    }
                    // An *array* literal on a composite port (`.v = [1, 9]`)
                    // drives one leaf per element. Only the struct form was
                    // handled, so this connection was dropped in silence and
                    // the child read its default — a scalar port has always
                    // accepted a literal here.
                    if let ast::Expr::Array { elems, .. } = value {
                        // Declared index order, numerically: `v[10]` must not
                        // sort before `v[2]`.
                        let mut elements: Vec<(i64, SignalId, Option<ast::Direction>)> = leaves
                            .iter()
                            .filter_map(|(k, id, dir)| {
                                let rest = k.strip_prefix(&idx)?;
                                let index = rest.strip_suffix(']')?.parse::<i64>().ok()?;
                                Some((index, *id, *dir))
                            })
                            .collect();
                        elements.sort_by_key(|(index, _, _)| *index);
                        for ((_, child_id, dir), elem) in elements.iter().zip(elems) {
                            if *dir == Some(ast::Direction::Out) {
                                continue;
                            }
                            let expr = self.lower_expr(elem);
                            let ctx = self.next_ctx_at(ast::expr_span(elem));
                            self.hardware.drivers.push(Driver {
                                span: self.cur_span,
                                target: *child_id,
                                cond: None,
                                expr,
                                ctx,
                                part: Vec::new(),
                            });
                        }
                    }
                    continue;
                }
                // A composite (struct/array) port: wire each leaf to the matching
                // leaf of the parent signal (`.s = link` -> `s.valid`<->`link.valid`).
                // The parent side must be a signal path.
                // `.inp = arr[1..2]`: a slice of an array signal, whose port
                // position `p` is the array's `p`-th selected label. The
                // connection was dropped in silence (#358).
                let (base, relabel) = match expr_path(value) {
                    Some(base) => (base, None),
                    None => match self.slice_connection(value, &leaves, field) {
                        Some((base, relabel)) => (base, Some(relabel)),
                        None => continue,
                    },
                };
                leaves.sort_by(|a, b| a.0.cmp(&b.0));
                for (k, child_id, dir) in leaves {
                    let mut suffix = &k[field.len()..]; // ".valid", "[0]"
                    if inner.is_some() {
                        suffix = &suffix[2..];
                    }
                    let suffix = match &relabel {
                        Some(relabel) => {
                            let Some((label, rest)) = suffix
                                .strip_prefix('[')
                                .and_then(|inner| inner.split_once(']'))
                            else {
                                continue;
                            };
                            let Some(parent) =
                                label.parse().ok().and_then(|l: i64| relabel.get(&l))
                            else {
                                continue;
                            };
                            format!("[{parent}]{rest}")
                        }
                        None => suffix.to_string(),
                    };
                    let Some(&parent_id) = self.locals.get(&format!("{base}{suffix}")) else {
                        // A leaf of an element of an array of structs in one
                        // signal has no signal of its own: the connection
                        // reads or writes it in place, as `wires[0].sel`.
                        let place = (relabel.is_none())
                            .then(|| self.composite_place(value, &suffix))
                            .flatten();
                        match place {
                            Some(place) if dir == Some(ast::Direction::Out) => {
                                self.connect_output_place(&place, child_id);
                            }
                            Some(place) => {
                                let expr = self.lower_for_signal(&place, child_id);
                                let ctx = self.next_ctx_at(ast::expr_span(value));
                                self.hardware.drivers.push(Driver {
                                    span: self.cur_span,
                                    target: child_id,
                                    cond: None,
                                    expr,
                                    ctx,
                                    part: Vec::new(),
                                });
                            }
                            None => {}
                        }
                        continue;
                    };
                    // An `inout` leaf is already aliased to this parent net (same
                    // signal), so its drivers fold through `Resolve` directly —
                    // wiring it again would make a self-driver.
                    if parent_id == child_id {
                        continue;
                    }
                    let ctx = self.next_ctx_at(ast::expr_span(value));
                    if dir == Some(ast::Direction::Out) {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: parent_id,
                            cond: None,
                            expr: Expr::Current(child_id),
                            ctx,
                            part: Vec::new(),
                        });
                    } else {
                        self.hardware.drivers.push(Driver {
                            span: self.cur_span,
                            target: child_id,
                            cond: None,
                            expr: Expr::Current(parent_id),
                            ctx,
                            part: Vec::new(),
                        });
                    }
                }
            }
        }

        // Behaviour: statements in one explicit process share a driver
        // context (source-order override); processes and bare concurrent
        // statements receive separate contexts (parallel-driver resolution).
        for im in &impls {
            for item in &im.items {
                // With hardware simulated as processes, a generate that
                // builds no instance is elaborated here, as the evaluator
                // unrolls it: each statement it builds, its loop values
                // written in, is an item of its own (VHDL's `for … generate`).
                let leaves = match item {
                    ast::ImplItem::Stmt(statement) => self.generate_leaves(statement),
                    _ => None,
                };
                match leaves {
                    Some(leaves) => {
                        for block in &leaves.untaken {
                            self.mark_unbuilt(block);
                        }
                        for placed in &leaves.placed {
                            self.check_indices(placed);
                        }
                        for leaf in leaves.built {
                            let item = match leaf.statement {
                                ast::Stmt::Process(process) => ast::ImplItem::Process(process),
                                statement => ast::ImplItem::Stmt(statement),
                            };
                            self.lower_impl_item(&item, leaf.bindings, leaf.instances);
                        }
                    }
                    None => {
                        if let ast::ImplItem::Stmt(statement) = item {
                            self.reject_renamed_instance_reads(statement, false);
                        }
                        self.lower_impl_item(item, Vec::new(), Vec::new());
                    }
                }
            }
        }

        // Restore the caller's scope.
        self.lower_stack.pop();
        self.locals = saved_locals;
        self.local_enum = saved_enum;
        self.local_struct = saved_struct;
        self.local_struct_repr = saved_struct_repr;
        self.local_char = saved_char;
        self.local_array = saved_array;
        self.local_numeric = saved_numeric;
        self.instance_arrays = saved_instance_arrays;
        self.cur_env = saved_env;
        self.cur_type_env = saved_type_env;
        self.consts = saved_consts;
        self.const_values = saved_const_values;
        self.const_arrays = saved_const_arrays;
        self.consts_real = saved_consts_real;
        self.const_ranges = saved_const_ranges;
        self.cur_instance_path = saved_instance_path;
        ports
    }

    /// Lower one item of an implementation, a generate's elaborated
    /// statement among them (`bindings`, its loop values). A process or a
    /// statement is handed to Process lowering, which simulates it; a
    /// generate that builds instances is wiring, lowered here.
    fn lower_impl_item(
        &mut self,
        item: &ast::ImplItem,
        bindings: Vec<(String, i64)>,
        instances: Vec<(String, String)>,
    ) {
        match item {
            ast::ImplItem::Process(process) => {
                self.lint_generated_dead_assignments(process.body.stmts.iter());
                self.next_ctx();
                // A conflicting-driver error points at the process.
                self.ctx_span.insert(self.cur_ctx, process.span);
                if let Some(label) = &process.label {
                    self.out.process_labels.insert(
                        self.cur_ctx,
                        format!("{}::{}", self.cur_instance_path, label.text),
                    );
                }
            }
            ast::ImplItem::Stmt(statement) => {
                self.next_ctx();
                self.ctx_span
                    .insert(self.cur_ctx, ast::stmt_span(statement));
                // A labelled concurrent assignment is its own driver
                // context, so its label names that context as a
                // process label does.
                if let ast::Stmt::Assign {
                    label: Some(label), ..
                } = statement
                {
                    self.out.process_labels.insert(
                        self.cur_ctx,
                        format!("{}::{}", self.cur_instance_path, label.text),
                    );
                }
                // An instance placed in its array, `stage[1] = Sub { .. };`,
                // is structure that elaboration built.
                if self.places_instance(statement) {
                    self.check_indices(statement);
                    return;
                }
            }
            _ => return,
        }
        // A process or a statement is simulated as a process, and what it
        // writes is found from that process (`read_item_facts`). One of an
        // unbound generic parameter is analysed once it is instantiated.
        if !self.has_unbound_parameters() {
            self.defer_procedural_item(item, bindings, instances);
        }
    }

    /// Report the indices of `statement` that are outside what they index,
    /// constant as a generate's loop values have made them.
    fn check_indices(&mut self, statement: &ast::Stmt) {
        let mut outside = Vec::new();
        self.collect_stmt_bad_indices(statement, &mut outside);
        self.report_bad_indices(outside);
    }

    /// The statements a generate `statement` builds, elaborated: a `for`
    /// over a constant range unrolled with its value written in, the taken
    /// branch of an `if` on a constant, nested generates likewise, each
    /// with the loop values it was built with. Its instances are structure
    /// that elaboration built. `None` for a statement that is not such a
    /// generate.
    fn generate_leaves(&self, statement: &ast::Stmt) -> Option<GenerateLeaves> {
        let mut leaves = GenerateLeaves::default();
        let mut place = GeneratePlace {
            env: self.cur_env.clone(),
            bindings: Vec::new(),
            instances: Vec::new(),
        };
        let at = crate::elab::GenPath::default();
        self.elaborate_generate(statement, &mut place, &at, &mut leaves)
            .then_some(leaves)
    }

    /// Report what in `statement`, a generate lowered as one item for the
    /// block locals it writes, reads an instance it declares where
    /// elaboration names that by its place: in a loop (`s_0`) or under a
    /// label (`tap.t`), `renamed` saying a generate around it does. One item
    /// has one name for it, and each iteration's instance has its own.
    fn reject_renamed_instance_reads(&self, statement: &ast::Stmt, renamed: bool) {
        let mut blocks = Vec::new();
        match statement {
            ast::Stmt::For { body, .. } => blocks.push((body, true)),
            ast::Stmt::If(conditional) => {
                let renamed = renamed || conditional.label.is_some();
                blocks.push((&conditional.then, renamed));
                let mut otherwise = conditional.else_.as_deref();
                while let Some(branch) = otherwise {
                    otherwise = match branch {
                        ast::ElseBranch::Block(block) => {
                            blocks.push((block, renamed));
                            None
                        }
                        ast::ElseBranch::If(nested) => {
                            blocks.push((&nested.then, renamed));
                            nested.else_.as_deref()
                        }
                    };
                }
            }
            _ => return,
        }
        fn head(place: &ast::Expr) -> Option<&ast::Ident> {
            match place {
                ast::Expr::Path(path) => path.segments.first(),
                ast::Expr::Field { base, .. } | ast::Expr::Index { base, .. } => head(base),
                _ => None,
            }
        }
        for (block, renamed) in blocks {
            for (at, nested) in block.stmts.iter().enumerate() {
                let ast::Stmt::Let(declaration) = nested else {
                    self.reject_renamed_instance_reads(nested, renamed);
                    continue;
                };
                if !renamed
                    || instance_let_parts(declaration, &self.entities, self.resolved).is_none()
                {
                    continue;
                }
                for later in &block.stmts[at + 1..] {
                    crate::syntax::walk::walk_stmt(&mut later.clone(), &mut |expression| {
                        let reads =
                            head(expression).is_some_and(|name| name.text == declaration.name.text);
                        if reads {
                            self.unsupported_exprs.borrow_mut().push((
                                crate::syntax::pretty::expr_string(expression),
                                ast::expr_span(expression),
                            ));
                        }
                        !reads
                    });
                }
            }
        }
    }

    /// Whether `statement` places an instance in its array:
    /// `stage[1] = Sub { .. };` with `Sub` an entity.
    fn places_instance(&self, statement: &ast::Stmt) -> bool {
        let ast::Stmt::Assign {
            value: ast::Expr::Construct { ty: Some(ty), .. },
            ..
        } = statement
        else {
            return false;
        };
        type_def_id(ty, self.resolved).is_some_and(|id| self.entities.contains_key(&id))
    }

    /// Push what `statement` builds at `at` onto `leaves`, if it is a
    /// generate: whether it was one.
    fn elaborate_generate(
        &self,
        statement: &ast::Stmt,
        place: &mut GeneratePlace,
        at: &crate::elab::GenPath,
        leaves: &mut GenerateLeaves,
    ) -> bool {
        // Block locals are immediate values: a block that writes its own
        // runs in order, as one item, where its statements apart would each
        // see the locals as declared.
        if assigns_block_locals(statement, &mut Vec::new()) {
            return false;
        }
        let build = |block: &ast::Block,
                     place: &mut GeneratePlace,
                     at: &crate::elab::GenPath,
                     leaves: &mut GenerateLeaves| {
            // The block's instances, by the names elaboration built them
            // under: its statements read them by the names they declare.
            let outer = place.instances.len();
            for nested in &block.stmts {
                let ast::Stmt::Let(declaration) = nested else {
                    continue;
                };
                if instance_let_parts(declaration, &self.entities, self.resolved).is_some() {
                    let name = &declaration.name.text;
                    place.instances.push((name.clone(), at.name(name)));
                }
            }
            for nested in &block.stmts {
                // A local is read by the statements that name it.
                if matches!(nested, ast::Stmt::Let(_)) {
                    continue;
                }
                if self.places_instance(nested) {
                    leaves.placed.push(nested.clone());
                    continue;
                }
                if !self.elaborate_generate(nested, place, at, leaves) {
                    self.reject_renamed_instance_reads(nested, !at.name("").is_empty());
                    leaves.built.push(GenerateLeaf {
                        statement: nested.clone(),
                        bindings: place.bindings.clone(),
                        instances: place.instances.clone(),
                    });
                }
            }
            place.instances.truncate(outer);
        };
        match statement {
            ast::Stmt::For {
                label,
                var,
                range: ast::Expr::Range { lo, hi, .. },
                body,
                ..
            } => {
                let (Some(left), Some(right)) = (
                    self.eval_const(lo, &place.env),
                    self.eval_const(hi, &place.env),
                ) else {
                    return false;
                };
                let saved = place.env.get(&var.text).copied();
                for index in loop_range(left, right) {
                    place.env.insert(var.text.clone(), index);
                    place.bindings.push((var.text.clone(), index));
                    let unrolled = ast::Block {
                        stmts: (body.stmts.iter())
                            .map(|nested| subst_stmt(nested, &var.text, index))
                            .collect(),
                        span: body.span,
                    };
                    let at = at.iteration(label.as_ref(), i128::from(index));
                    build(&unrolled, place, &at, leaves);
                    place.bindings.pop();
                }
                match saved {
                    Some(value) => place.env.insert(var.text.clone(), value),
                    None => place.env.remove(&var.text),
                };
                true
            }
            ast::Stmt::If(conditional) if !expr_is_event(&conditional.cond) => {
                let Some(taken) = self.eval_const(&conditional.cond, &place.env) else {
                    return false;
                };
                // One label names the whole chain.
                let at = &at.branch(conditional.label.as_ref());
                // What an untaken branch declares is not built.
                if taken != 0 {
                    build(&conditional.then, place, at, leaves);
                    let mut untaken = conditional.else_.as_deref();
                    while let Some(branch) = untaken {
                        untaken = match branch {
                            ast::ElseBranch::Block(block) => {
                                leaves.untaken.push(block.clone());
                                None
                            }
                            ast::ElseBranch::If(nested) => {
                                leaves.untaken.push(nested.then.clone());
                                nested.else_.as_deref()
                            }
                        };
                    }
                } else {
                    leaves.untaken.push(conditional.then.clone());
                    match conditional.else_.as_deref() {
                        Some(ast::ElseBranch::Block(block)) => build(block, place, at, leaves),
                        Some(ast::ElseBranch::If(nested)) => {
                            let nested = ast::Stmt::If(nested.clone());
                            if !self.elaborate_generate(&nested, place, at, leaves) {
                                self.reject_renamed_instance_reads(
                                    &nested,
                                    !at.name("").is_empty(),
                                );
                                leaves.built.push(GenerateLeaf {
                                    statement: nested,
                                    bindings: place.bindings.clone(),
                                    instances: place.instances.clone(),
                                });
                            }
                        }
                        None => {}
                    }
                }
                true
            }
            _ => false,
        }
    }
}

/// What a generate builds, elaborated.
#[derive(Default)]
struct GenerateLeaves {
    /// Each statement it builds.
    built: Vec<GenerateLeaf>,
    /// The untaken branches, whose signals are unbuilt.
    untaken: Vec<ast::Block>,
    /// The instances it places in their arrays, its loop values written in.
    placed: Vec<ast::Stmt>,
}

/// A statement a generate builds.
struct GenerateLeaf {
    statement: ast::Stmt,
    /// The loop values it was built with, outermost first.
    bindings: Vec<(String, i64)>,
    /// The instances of the generates around it: the name each declares
    /// and the one elaboration built it under, the innermost last.
    instances: Vec<(String, String)>,
}

/// Where the elaboration of a generate stands.
struct GeneratePlace {
    env: HashMap<String, i64>,
    bindings: Vec<(String, i64)>,
    instances: Vec<(String, String)>,
}

/// Whether `statement` assigns a block local it or an enclosing block
/// declared (`let pair: Pair = …; pair.first = …;`), `locals` being those in
/// scope.
fn assigns_block_locals(statement: &ast::Stmt, locals: &mut Vec<String>) -> bool {
    let block = |block: &ast::Block, locals: &mut Vec<String>| {
        let scope = locals.len();
        let found = (block.stmts.iter()).any(|nested| assigns_block_locals(nested, locals));
        locals.truncate(scope);
        found
    };
    match statement {
        ast::Stmt::Let(declaration) => {
            locals.push(declaration.name.text.clone());
            false
        }
        ast::Stmt::Assign { target, .. } => {
            let mut root = target;
            while let ast::Expr::Index { base, .. } | ast::Expr::Field { base, .. } = root {
                root = base;
            }
            matches!(root, ast::Expr::Path(path)
                if matches!(path.segments.as_slice(), [name] if locals.contains(&name.text)))
        }
        ast::Stmt::If(conditional) => {
            let mut link = Some(conditional);
            while let Some(current) = link {
                if block(&current.then, locals) {
                    return true;
                }
                link = match current.else_.as_deref() {
                    Some(ast::ElseBranch::Block(otherwise)) => return block(otherwise, locals),
                    Some(ast::ElseBranch::If(nested)) => Some(nested),
                    None => None,
                };
            }
            false
        }
        ast::Stmt::For { body, .. } | ast::Stmt::While { body, .. } => block(body, locals),
        ast::Stmt::Match(selection) => (selection.arms.iter()).any(|arm| block(&arm.body, locals)),
        _ => false,
    }
}

/// The view field a flattened port leaf names, past the port's element
/// indices: `.valid` and `[2].valid` are both `valid`. A leaf inside that
/// field (`.inner.x`, `.data[0]`) is the field's too: the view lists only
/// the struct's own fields, so those leaves had no direction and were left
/// undriven (#495).
fn view_leaf(mut rest: &str) -> Option<&str> {
    while let Some(tail) = rest.strip_prefix('[') {
        rest = &tail[tail.find(']')? + 1..];
    }
    let field = rest.strip_prefix('.')?;
    Some(&field[..field.find(['.', '[']).unwrap_or(field.len())])
}
