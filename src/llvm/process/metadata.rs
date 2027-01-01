//! Waveform and source-location metadata, and `emit_metadata`, the entry
//! point that writes every table the runtime discovers.

use super::*;

/// What a waveform shows under one name: a signal, or an element of one, by its
/// lowest bit and its width.
pub(super) type WaveItem = (usize, Option<(u32, u32)>);

#[derive(Default)]
pub(super) struct WaveScope {
    pub(super) children: BTreeMap<String, WaveScope>,
    pub(super) signals: Vec<(WaveItem, String)>,
}

/// An element a waveform shows: its label, its lowest bit and its width.
type WaveElement = (i64, (u32, u32));

/// The enum and the elements of an array that keeps them in one signal. A
/// waveform shows each as a signal of its own.
fn wave_elements<'d>(
    design: &'d Design,
    signal: &siox::ir::Signal,
) -> Option<(&'d str, Vec<WaveElement>)> {
    enum_elements(design, design.source_layouts.get(&signal.path)?)
}

/// The same of an array with this layout, from the array's lowest bit.
fn enum_elements<'d>(
    design: &Design,
    layout: &'d SourceLayout,
) -> Option<(&'d str, Vec<WaveElement>)> {
    let LayoutKind::Packed {
        width,
        field,
        family,
        range: Some(range),
        element_enum: Some(name),
        ..
    } = &layout.kind
    else {
        return None;
    };
    if !family.is_empty() || !design.enum_syms.contains_key(name) {
        return None;
    }
    let elements = (0..width / field).rev().map(|position| {
        let (_, low) = siox::ir::ElementSpan::one(position, *field).bits();
        (range.label_of_bit(position), (low, *field))
    });
    Some((name, elements.collect()))
}

/// A leaf of an element of an array of vectors or structs, as a waveform
/// shows it: its name after the signal's, its lowest bit and its width, the
/// lowest bit of its codes where it holds metavalues, and the enum of its
/// elements or, of a leaf that is one value, its own.
struct WaveLeaf {
    name: String,
    bits: (u32, u32),
    codes: Option<u32>,
    element_enum: Option<String>,
    enum_type: Option<String>,
    real: bool,
}

/// The leaves of every element of an array of vectors or structs, the first
/// label first. A waveform shows each as a signal of its own.
fn wave_composite(design: &Design, signal: &siox::ir::Signal) -> Option<Vec<WaveLeaf>> {
    let layout = design.source_layouts.get(&signal.path)?;
    let mut out = Vec::new();
    wave_composite_leaves(design, layout, "", 0, &mut out)?;
    Some(out)
}

/// The leaves of every element of the packed `layout`, whose lowest bit is
/// at `low`, named after `prefix`. An array of vectors or structs in a field
/// of an element shows its own elements, each with its codes, as it did
/// before the array was stored in that field.
fn wave_composite_leaves(
    design: &Design,
    layout: &SourceLayout,
    prefix: &str,
    low: u32,
    out: &mut Vec<WaveLeaf>,
) -> Option<()> {
    let (element, field) = composite_element(layout)?;
    let LayoutKind::Packed {
        width,
        range: Some(range),
        ..
    } = &layout.kind
    else {
        return None;
    };
    let leaves = element_leaves(design, element);
    for position in (0..width / field).rev() {
        let (_, lowest) = ElementSpan::one(position, field).bits();
        let name = format!("{prefix}[{}]", range.label_of_bit(position));
        for leaf in &leaves {
            let at = low + lowest + leaf.offset;
            let name = format!("{name}{}", leaf.path);
            if wave_composite_leaves(design, &leaf.layout, &name, at, out).is_some() {
                continue;
            }
            if let Some((enum_type, elements)) = enum_elements(design, &leaf.layout) {
                out.extend(elements.into_iter().map(|(label, (low, width))| WaveLeaf {
                    name: format!("{name}[{label}]"),
                    bits: (at + low, width),
                    codes: None,
                    element_enum: None,
                    enum_type: Some(enum_type.to_owned()),
                    real: false,
                }));
                continue;
            }
            let (mut element_enum, mut enum_type, mut real) = (None, None, false);
            match &leaf.layout.kind {
                LayoutKind::Packed {
                    element_enum: name, ..
                } => element_enum = name.clone(),
                LayoutKind::Scalar {
                    domain: ScalarDomain::Enum(name),
                    ..
                } => {
                    enum_type = Some(name.clone());
                }
                LayoutKind::Scalar {
                    domain: ScalarDomain::Real,
                    ..
                } => real = true,
                _ => {}
            }
            out.push(WaveLeaf {
                name,
                bits: (at, leaf.value),
                codes: leaf.codes.then_some(at + leaf.value),
                element_enum,
                enum_type,
                real,
            });
        }
    }
    Some(())
}

/// Translate a std-defined logic encoding to the four VCD states. Weak values
/// retain their definite value bit, while every unknown and high-impedance
/// discriminant becomes `x` or `z` respectively.
pub(super) fn wave_logic_symbols_for_type(
    design: &Design,
    name: &str,
) -> Option<Vec<(u64, String)>> {
    let symbols = design.enum_syms.get(name)?;
    let encoding = design.logic_encodings.get(name)?;
    let mut values = symbols
        .keys()
        .copied()
        .map(|discriminant| {
            let symbol = if encoding.high_impedance.contains(&discriminant) {
                "z"
            } else if encoding.unknown.contains(&discriminant) {
                "x"
            } else if encoding.value_bits.get(&discriminant).copied()? {
                "1"
            } else {
                "0"
            };
            Some((discriminant, symbol.to_string()))
        })
        .collect::<Option<Vec<_>>>()?;
    values.sort_by_key(|(discriminant, _)| *discriminant);
    Some(values)
}

/// The leaves of arrays of vectors or structs, by the item each is.
type WaveLeaves = HashMap<WaveItem, WaveLeaf>;

/// The enum whose variants a waveform item takes.
fn wave_enum<'d>(design: &'d Design, leaves: &'d WaveLeaves, item: WaveItem) -> Option<&'d str> {
    if let Some(leaf) = leaves.get(&item) {
        return leaf.enum_type.as_deref();
    }
    let (id, field) = item;
    let signal = &design.signals[id];
    match field {
        Some(_) => wave_elements(design, signal).map(|(name, _)| name),
        None => signal.enum_type.as_deref(),
    }
}

fn emit_wave_scope_header(
    out: &mut String,
    name: &str,
    scope: &WaveScope,
    design: &Design,
    shown: &HashMap<WaveItem, WaveItem>,
    leaves: &WaveLeaves,
) {
    out.push_str(&format!("$scope module {name} $end\n"));
    for &((id, field), ref signal_name) in &scope.signals {
        let signal = &design.signals[id];
        let name = wave_enum(design, leaves, (id, field));
        let logic = name.is_some_and(|name| wave_logic_symbols_for_type(design, name).is_some());
        let real = signal.real || leaves.get(&(id, field)).is_some_and(|leaf| leaf.real);
        let kind = if real {
            "real"
        } else if name.is_some_and(|name| !logic && design.enum_syms.contains_key(name)) {
            "string"
        } else {
            "wire"
        };
        let width = if kind == "string" || logic {
            1
        } else {
            field.map_or(signal.width, |(_, width)| width).max(1)
        };
        // Names of one signal share its identifier, as a VCD allows.
        let (id, field) = shown.get(&(id, field)).copied().unwrap_or((id, field));
        let field = field.map_or(String::new(), |(low, _)| format!("_{low}"));
        out.push_str(&format!(
            "$var {kind} {width} v{id}{field} {signal_name} $end\n"
        ));
    }
    for (child_name, child) in &scope.children {
        emit_wave_scope_header(out, child_name, child, design, shown, leaves);
    }
    out.push_str("$upscope $end\n");
}

pub(super) fn collect_wave_scopes(
    scope: &WaveScope,
    parent: Option<u32>,
    names: &mut Vec<String>,
    parents: &mut Vec<u32>,
    signal_scopes: &mut HashMap<WaveItem, (u32, String)>,
) {
    for (name, child) in &scope.children {
        let id = u32::try_from(names.len()).expect("waveform scope count exceeds its ABI index");
        names.push(name.clone());
        parents.push(parent.unwrap_or(u32::MAX));
        for &(signal, ref leaf) in &child.signals {
            signal_scopes.insert(signal, (id, leaf.clone()));
        }
        collect_wave_scopes(child, Some(id), names, parents, signal_scopes);
    }
}

/// The tags that make what a waveform shows of `path` a value, each with the
/// signal that holds it: one for every payload enum the path goes through a
/// variant of. The variants share their storage, so while another one is
/// active the bits there are that one's.
pub(super) fn wave_guards(
    design: &Design,
    ids: &HashMap<&str, u32>,
    path: &str,
) -> Vec<(u32, u64)> {
    path.match_indices('.')
        .filter_map(|(at, _)| {
            let (whole, rest) = (&path[..at], &path[at + 1..]);
            let layout = design.source_layouts.get(whole)?;
            let variant = rest.split('.').next().filter(|field| *field != "tag")?;
            let value = variant_tag(design, layout.is_overlay().then_some(layout)?, variant)?;
            let tag = SignalId(*ids.get(format!("{whole}.tag").as_str())?);
            Some((design.stored(tag).0, value))
        })
        .collect()
}

/// The signals that only the lowering knows of: planes of codes, temporaries,
/// and what one of several drivers contributes.
pub(super) fn hidden_signals(design: &Design) -> std::collections::HashSet<u32> {
    (design.meta_of.values())
        .chain(design.metavalue_temps.iter())
        .chain(
            (design.procedural_items.iter()).flat_map(|item| {
                (item.contributions.iter()).map(|(_, contribution)| &contribution.0)
            }),
        )
        .chain(design.test_drivers.iter().map(|driver| &driver.signal.0))
        .copied()
        .collect()
}

/// Emit the design-independent waveform ABI as immutable object data.
///
/// Kinds are `0 = bits`, `1 = real`, `2 = symbolic enum`, `3 = scalar Logic`,
/// and `4 = packed Logic with a discriminant companion plane`. A companion
/// field other than `u32::MAX` is the lowest bit of an element's codes in its
/// companion, which is then the element's own signal. Symbol ranges
/// map either enum discriminants to names or Logic discriminants to one VCD
/// character. A field other than `u32::MAX` is the lowest bit of the element
/// of a signal an entry stands for, and the entry's width is the element's.
/// An entry's identifier is the number of the signal it names; its value is
/// that of the signal in `ids`, which another entry may show already: then its
/// alias is that entry, and else itself. An entry shows zero unless each of
/// its guards holds ([`wave_guards`]).
/// Companion and temporary metavalue planes, and what a procedural process
/// contributes to a resolved signal, are deliberately not visible as
/// independent waveform signals.
pub(super) fn emit_wave_metadata<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
) {
    let hidden = hidden_signals(design);
    let block = served_block(design);
    let mut composite = WaveLeaves::new();
    let visible = design
        .signals
        .iter()
        .enumerate()
        .filter(|(id, _)| !hidden.contains(&(*id as u32)))
        .filter(|(_, signal)| block.as_ref().is_none_or(|block| block.shows(&signal.path)))
        .flat_map(|(id, signal)| {
            if let Some(leaves) = wave_composite(design, signal) {
                return (leaves.into_iter())
                    .map(|leaf| {
                        let path = format!("{}{}", signal.path, leaf.name);
                        let item = (id, Some(leaf.bits));
                        composite.insert(item, leaf);
                        (item, signal, path)
                    })
                    .collect();
            }
            match wave_elements(design, signal) {
                None => vec![((id, None), signal, signal.path.clone())],
                Some((_, elements)) => (elements.into_iter())
                    .map(|(label, bits)| {
                        let path = format!("{}[{label}]", signal.path);
                        ((id, Some(bits)), signal, path)
                    })
                    .collect(),
            }
        })
        .collect::<Vec<_>>();

    let mut root = WaveScope::default();
    for (item, _, path) in &visible {
        let path = match &block {
            Some(block) => block.own_name(path),
            None => path.clone(),
        };
        let mut parts = path.split('.').collect::<Vec<_>>();
        let signal_name = parts.pop().unwrap_or("signal").to_string();
        if parts.is_empty() {
            parts.push("top");
        }
        let mut scope = &mut root;
        for part in parts {
            scope = scope.children.entry(part.to_string()).or_default();
        }
        scope.signals.push((*item, signal_name));
    }
    let ids_by_path: HashMap<&str, u32> = (0u32..)
        .zip(&design.signals)
        .map(|(id, signal)| (signal.path.as_str(), id))
        .collect();
    let guards = (visible.iter())
        .map(|(_, signal, _)| wave_guards(design, &ids_by_path, &signal.path))
        .collect::<Vec<_>>();
    // The entry that shows each other one's signal, the same way.
    let mut first = HashMap::new();
    let mut shown = HashMap::new();
    let mut aliases = Vec::with_capacity(visible.len());
    for (index, &(item, ..)) in (0u32..).zip(&visible) {
        let stored = design.stored(siox::ir::SignalId(item.0 as u32));
        let codes = composite.get(&item).and_then(|leaf| leaf.codes);
        let kind = wave_enum(design, &composite, item);
        let key = (stored.0, item.1, codes, kind, &guards[index as usize]);
        let &mut (at, entry) = first.entry(key).or_insert((index, item));
        aliases.push(at);
        shown.insert(item, entry);
    }
    let mut header =
        String::from("$version siox native test executable $end\n$timescale 1fs $end\n");
    for (name, scope) in &root.children {
        emit_wave_scope_header(&mut header, name, scope, design, &shown, &composite);
    }
    header.push_str("$enddefinitions $end\n");

    let mut scope_names = Vec::new();
    let mut scope_parents = Vec::new();
    let mut signal_scope_map = HashMap::new();
    collect_wave_scopes(
        &root,
        None,
        &mut scope_names,
        &mut scope_parents,
        &mut signal_scope_map,
    );

    let mut ids = Vec::with_capacity(visible.len());
    let mut widths = Vec::with_capacity(visible.len());
    let mut fields = Vec::with_capacity(visible.len());
    let mut kinds = Vec::with_capacity(visible.len());
    let mut companions = Vec::with_capacity(visible.len());
    let mut companion_fields = Vec::with_capacity(visible.len());
    let mut signal_scopes = Vec::with_capacity(visible.len());
    let mut signal_names = Vec::with_capacity(visible.len());
    // Each signal names its list of symbols, one for all signals of an enum.
    let mut signal_symbols = Vec::with_capacity(visible.len());
    let mut symbol_lists: HashMap<Vec<(u64, String)>, u32> = HashMap::new();
    let mut symbol_offsets = vec![0];
    let mut symbol_values = Vec::new();
    let mut symbol_texts = Vec::new();
    for &(item, signal, _) in &visible {
        let (id, field) = item;
        // One connected to another signal has its value there.
        let stored = design.stored(siox::ir::SignalId(id as u32)).0;
        ids.push(stored);
        widths.push(field.map_or(signal.width.max(1), |(_, width)| width));
        fields.push(field.map_or(u32::MAX, |(low, _)| low));
        let (scope, label) = signal_scope_map
            .get(&item)
            .expect("visible waveform signal belongs to a scope");
        signal_scopes.push(*scope);
        signal_names.push(label.clone());
        // Scalar logic retains its full discriminant in the value frame.
        // An incidental IR companion cannot change its waveform shape or
        // cause extra change events; only packed values consume that plane.
        let name = wave_enum(design, &composite, item);
        let scalar_symbols = name.and_then(|name| wave_logic_symbols_for_type(design, name));
        // A vector element of an array of them keeps its codes beside its
        // value plane, in the same signal.
        let leaf = composite.get(&item);
        let codes = leaf.and_then(|leaf| leaf.codes);
        let companion = match leaf {
            Some(_) => codes.map(|_| stored),
            None => design
                .meta_of
                .get(&stored)
                .copied()
                .filter(|_| scalar_symbols.is_none()),
        };
        companions.push(companion.unwrap_or(u32::MAX));
        companion_fields.push(codes.unwrap_or(u32::MAX));

        let (kind, symbols) = if signal.real || leaf.is_some_and(|leaf| leaf.real) {
            (1, Vec::new())
        } else if let Some(symbols) = scalar_symbols {
            (3, symbols)
        } else if companion.is_some() {
            let element = match leaf {
                Some(leaf) => leaf.element_enum.as_ref(),
                None => design.array_element_enums.get(&(id as u32)),
            };
            let symbols = element
                .and_then(|name| wave_logic_symbols_for_type(design, name))
                .unwrap_or_default();
            (4, symbols)
        } else if let Some(symbols) = name.and_then(|name| design.enum_syms.get(name)) {
            let mut symbols = symbols
                .iter()
                .map(|(&discriminant, symbol)| (discriminant, symbol.clone()))
                .collect::<Vec<_>>();
            symbols.sort_by_key(|(discriminant, _)| *discriminant);
            (2, symbols)
        } else {
            (0, Vec::new())
        };
        kinds.push(kind);
        let next = symbol_lists.len() as u32;
        signal_symbols.push(*symbol_lists.entry(symbols).or_insert_with_key(|symbols| {
            for (value, text) in symbols {
                symbol_values.push(*value);
                symbol_texts.push(text.clone());
            }
            symbol_offsets.push(symbol_values.len() as u32);
            next
        }));
    }

    u32_global(
        context,
        module,
        "sx_wave_signal_count",
        visible.len() as u32,
    );
    u32_table(context, module, "sx_wave_signal_ids", &ids);
    let numbers = (visible.iter())
        .map(|((id, _), ..)| *id as u32)
        .collect::<Vec<_>>();
    u32_table(context, module, "sx_wave_signal_numbers", &numbers);
    u32_table(context, module, "sx_wave_signal_aliases", &aliases);
    u32_table(context, module, "sx_wave_signal_widths", &widths);
    u32_table(context, module, "sx_wave_signal_fields", &fields);
    u8_table(context, module, "sx_wave_signal_kinds", &kinds);
    u32_table(context, module, "sx_wave_signal_companions", &companions);
    u32_table(
        context,
        module,
        "sx_wave_signal_companion_fields",
        &companion_fields,
    );
    let (guard_offsets, guards) = flattened(&guards);
    let (guard_tags, guard_values): (Vec<_>, Vec<_>) = guards.into_iter().unzip();
    u32_table(context, module, "sx_wave_guard_offsets", &guard_offsets);
    u32_table(context, module, "sx_wave_guard_tags", &guard_tags);
    u64_table(context, module, "sx_wave_guard_values", &guard_values);
    u32_global(
        context,
        module,
        "sx_wave_scope_count",
        u32::try_from(scope_names.len()).expect("waveform scope count exceeds its ABI index"),
    );
    u32_table(context, module, "sx_wave_scope_parents", &scope_parents);
    string_table(
        context,
        module,
        "sx_wave_scope_names",
        "sx.wave.scope",
        &scope_names,
    );
    u32_table(context, module, "sx_wave_signal_scopes", &signal_scopes);
    string_table(
        context,
        module,
        "sx_wave_signal_names",
        "sx.wave.signal",
        &signal_names,
    );
    u32_table(context, module, "sx_wave_signal_symbols", &signal_symbols);
    u32_table(context, module, "sx_wave_symbol_offsets", &symbol_offsets);
    u64_table(context, module, "sx_wave_symbol_values", &symbol_values);
    string_table(
        context,
        module,
        "sx_wave_symbol_texts",
        "sx.wave.symbol",
        &symbol_texts,
    );
    public_string(context, module, "sx_wave_vcd_header", &header);
}

/// Where the runtime finds the bits of an element's code in a companion: in
/// so many groups, one bit of each element in each.
fn emit_companion_layout<'ctx>(context: &'ctx Context, module: &Module<'ctx>) {
    u32_global(context, module, "sx_companion_groups", GROUPS);
}

/// Embed only source locations referenced by Process runtime operations.
///
/// The fixed runtime performs a `(file, offset)` lookup and never reads source
/// files from disk. Keeping the rendered location in object data makes runtime
/// diagnostics use the same [`SourceMap`](crate::diag::SourceMap) rendering as compiler diagnostics.
pub(super) fn emit_source_locations<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    sources: Option<&siox::diag::SourceMap>,
) {
    let mut locations = BTreeMap::new();
    if let Some(sources) = sources {
        for storage in &design.process_ir.storages {
            if storage
                .initializer
                .is_some_and(|initializer| initializer_can_raise_host_error(design, initializer))
            {
                if let Some(location) = sources.location(storage.span) {
                    locations.insert((storage.span.file.0, storage.span.start), location);
                }
            }
        }
        let mut given = false;
        let mut insert = |span| match design.process_ir.tracked.reported(span) {
            None => given = true,
            Some(span) => {
                if let Some(location) = sources.location(span) {
                    locations.insert((span.file.0, span.start), location);
                }
            }
        };
        for value in &design.process_ir.values {
            if matches!(
                value.kind,
                ProcessValueKind::HostCall {
                    operation: ProcessHostValueOp::StringIndex
                        | ProcessHostValueOp::ReadUtf8
                        | ProcessHostValueOp::ReadArray
                        | ProcessHostValueOp::ArrayStore
                        | ProcessHostValueOp::ArrayCopy
                        | ProcessHostValueOp::ArraySlice
                        | ProcessHostValueOp::ArrayRelabel
                        | ProcessHostValueOp::ArrayWalk
                        | ProcessHostValueOp::ArrayPush
                        | ProcessHostValueOp::ArrayResize
                        | ProcessHostValueOp::ReadSymbols
                        | ProcessHostValueOp::ArrayFrom
                        | ProcessHostValueOp::ReadUtf8Fixed
                        | ProcessHostValueOp::ReadBinary,
                    ..
                } | ProcessValueKind::ForeignCall {
                    runtime: true,
                    void_result: true,
                    ..
                }
            ) {
                insert(value.span);
            }
        }
        for process in &design.process_ir.processes {
            for block in &process.blocks {
                for instruction in &block.instructions {
                    match instruction {
                        ProcessInstruction::Runtime { span, .. } => insert(*span),
                        // A delayed write whose delay may turn out negative.
                        ProcessInstruction::Schedule { delay, span, .. }
                            if computed_time(design, *delay) =>
                        {
                            insert(*span)
                        }
                        _ => {}
                    }
                }
            }
        }
        for (caller, number) in design.callers().iter().zip(1..).filter(|_| given) {
            if let Some(location) = sources.location(*caller) {
                locations.insert((GIVEN_FILE, number), location);
            }
        }
    }
    // By their text: files are numbered in the order they were loaded, which is another
    // one with compiled libraries.
    let mut locations: Vec<_> = locations.into_iter().collect();
    locations.sort_by(|(_, a), (_, b)| a.cmp(b));
    let files: Vec<_> = locations.iter().map(|((file, _), _)| *file).collect();
    let offsets: Vec<_> = locations.iter().map(|((_, offset), _)| *offset).collect();
    let texts: Vec<_> = locations.into_iter().map(|(_, text)| text).collect();
    u32_global(
        context,
        module,
        "sx_source_location_count",
        u32::try_from(texts.len()).expect("runtime source location count exceeds its ABI index"),
    );
    u32_table(context, module, "sx_source_location_files", &files);
    u32_table(context, module, "sx_source_location_offsets", &offsets);
    string_table(
        context,
        module,
        "sx_source_location_texts",
        "sx.source.location",
        &texts,
    );

    let index_sites = design.index_sites();
    let index_left = index_sites
        .iter()
        .map(|site| site.left as u64)
        .collect::<Vec<_>>();
    let index_right = index_sites
        .iter()
        .map(|site| site.right as u64)
        .collect::<Vec<_>>();
    let index_values = index_sites
        .iter()
        .map(|site| u64::from(site.value) | u64::from(site.natural) << 1)
        .collect::<Vec<_>>();
    let index_locations = index_sites
        .iter()
        .map(|site| {
            sources
                .and_then(|sources| sources.location(site.span))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    u32_global(
        context,
        module,
        "sx_index_site_count",
        u32::try_from(index_sites.len()).expect("runtime index site count exceeds its ABI index"),
    );
    u64_table(context, module, "sx_index_site_left", &index_left);
    u64_table(context, module, "sx_index_site_right", &index_right);
    u64_table(context, module, "sx_index_site_value", &index_values);
    string_table(
        context,
        module,
        "sx_index_site_locations",
        "sx.index.location",
        &index_locations,
    );

    let range_sites = design.range_sites();
    let range_locations = range_sites
        .iter()
        .map(|span| {
            sources
                .and_then(|sources| sources.location(*span))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    u32_global(
        context,
        module,
        "sx_range_site_count",
        u32::try_from(range_sites.len()).expect("runtime range site count exceeds its ABI index"),
    );
    string_table(
        context,
        module,
        "sx_range_site_locations",
        "sx.range.location",
        &range_locations,
    );

    let arithmetic_locations = design
        .arithmetic_sites()
        .iter()
        .map(|span| {
            sources
                .and_then(|sources| sources.location(*span))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    u32_global(
        context,
        module,
        "sx_arith_site_count",
        u32::try_from(arithmetic_locations.len())
            .expect("runtime arithmetic site count exceeds its ABI index"),
    );
    string_table(
        context,
        module,
        "sx_arith_site_locations",
        "sx.arith.location",
        &arithmetic_locations,
    );

    // Ranged testbench storages and locals follow the signals, numbered by
    // [`ranged_places`].
    let places = ranged_places(design);
    let mut signal_names = design
        .signals
        .iter()
        // `Tb.step#` is what a testbench's `step` drives.
        .map(|signal| signal.path.trim_end_matches('#').to_string())
        .collect::<Vec<_>>();
    let mut signal_left = design
        .signals
        .iter()
        .map(|signal| signal.range.unwrap_or_default().0 as u64)
        .collect::<Vec<_>>();
    let mut signal_right = design
        .signals
        .iter()
        .map(|signal| signal.range.unwrap_or_default().1 as u64)
        .collect::<Vec<_>>();
    let mut signal_natural = (design.signals.iter())
        .map(|signal| design.source_layouts.get(&signal.path))
        .map(|layout| u64::from(layout.is_some_and(SourceLayout::is_natural)))
        .collect::<Vec<_>>();
    let mut signal_locations = design
        .signals
        .iter()
        .map(|signal| {
            sources
                .and_then(|sources| sources.location(signal.declaration_span))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    for &(place, left, right) in &places {
        let (name, span, layout) = match place {
            StaticPlaceRoot::Storage(storage) => {
                let storage = &design.process_ir.storages[storage.0 as usize];
                (storage.name.clone(), storage.span, &storage.layout)
            }
            StaticPlaceRoot::Local(process, local) => {
                let local =
                    &design.process_ir.processes[process.0 as usize].locals[local.0 as usize];
                (local.name.clone(), local.span, &local.layout)
            }
            StaticPlaceRoot::Signal(_) => unreachable!("signals have their own entries"),
        };
        signal_names.push(name);
        signal_left.push(left as u64);
        signal_right.push(right as u64);
        let natural = layout.as_ref().is_some_and(SourceLayout::is_natural);
        signal_natural.push(natural.into());
        signal_locations.push(
            sources
                .and_then(|sources| sources.location(span))
                .unwrap_or_default(),
        );
    }
    u32_global(
        context,
        module,
        "sx_range_signal_count",
        u32::try_from(signal_names.len())
            .expect("runtime range signal count exceeds its ABI index"),
    );
    string_table(
        context,
        module,
        "sx_range_signal_names",
        "sx.range.signal.name",
        &signal_names,
    );
    u64_table(context, module, "sx_range_signal_left", &signal_left);
    u64_table(context, module, "sx_range_signal_right", &signal_right);
    u64_table(context, module, "sx_range_signal_natural", &signal_natural);
    string_table(
        context,
        module,
        "sx_range_signal_locations",
        "sx.range.signal.location",
        &signal_locations,
    );
}

/// The ports of a hosted block, as `runtime/outside.h` declares them.
fn emit_outside_ports<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    block: &siox::ir::OutsideBlock,
) {
    public_string(context, module, "sx_outside_name", &block.name);
    let ports = &block.ports;
    u32_global(context, module, "sx_outside_port_count", ports.len() as u32);
    let table = |name: &str, of: &dyn Fn(&siox::ir::OutsidePort) -> u32| {
        let values: Vec<_> = ports.iter().map(of).collect();
        u32_table(context, module, &format!("sx_outside_port_{name}"), &values);
    };
    table("inputs", &|port| u32::from(port.input));
    table("kinds", &|port| port.kind as u32);
    table("widths", &|port| port.elements);
    table("fields", &|port| port.field);
    table("vectors", &|port| u32::from(port.bounds.is_some()));
    table("signals", &|port| port.signal.0);
    table("defaults", &|port| {
        (port.values.iter().position(|value| value.default)).unwrap_or(0) as u32
    });
    table("companions", &|port| {
        port.companion.map_or(u32::MAX, |signal| signal.0)
    });
    let texts = |name: &str, of: &dyn Fn(&siox::ir::OutsidePort) -> String| {
        let values: Vec<_> = ports.iter().map(of).collect();
        let private = format!("sx.outside.{name}");
        string_table(
            context,
            module,
            &format!("sx_outside_port_{name}"),
            &private,
            &values,
        );
    };
    texts("names", &|port| siox::cosim::vhdl_name(&port.name));
    texts("symbols", &|port| port.symbols.clone());
    let listed = |values: Vec<String>| values.join(" ");
    texts("codes", &|port| {
        listed(
            (port.values.iter())
                .map(|value| value.code.to_string())
                .collect(),
        )
    });
    texts("numbers", &|port| {
        let unused = 64 - port.number_bits().0;
        let bits = |number: i64| (number as u64) << unused >> unused;
        listed(
            (port.values.iter())
                .map(|value| bits(value.number).to_string())
                .collect(),
        )
    });
}

/// Materialize the runtime-facing test/process descriptor tables.
///
/// All lists use offset + flattened-value tables, avoiding generated symbols
/// whose shape changes per test. Process sensitivity kinds are encoded as
/// `0 = signal` and `1 = persistent storage`; process activation is `0 = once
/// at time zero`, `1 = reactive`, `2 = reset initialization`, `4 =
/// wiring`, which the commit runs, `5 = a group`, which runs its members from the
/// second moment on. The counts make the sentinel elements of
/// logically empty arrays unobservable.
pub(in crate::llvm) fn emit_metadata<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    sources: Option<&siox::diag::SourceMap>,
    facts: &HardwareValueFacts,
    bodies: &SharedBodies,
    debug: Option<&DebugInfo<'ctx, '_>>,
) -> Vec<BundleEntry<'ctx>> {
    let process_ir = &design.process_ir;
    let wired: std::collections::HashSet<_> = facts.wiring.all().collect();
    let supported_values = &facts.supported;
    let activity_values = &facts.activity_sensitive;
    emit_state_helpers(
        context,
        module,
        design,
        bodies,
        supported_values,
        activity_values,
    );
    emit_wave_metadata(context, module, design);
    if let Some(block) = &design.outside {
        match &block.served {
            Some(instances) => emit_objects(context, module, design, &block.name, instances),
            None => emit_outside_ports(context, module, block),
        }
    }
    emit_source_locations(context, module, design, sources);
    emit_companion_layout(context, module);
    u32_global(
        context,
        module,
        "sx_process_abi_version",
        PROCESS_ABI_VERSION,
    );
    u32_global(
        context,
        module,
        "sx_test_count",
        process_ir.tests.len() as u32,
    );
    let (scheduled, _) = scheduled_processes(design);
    // The groups come after all processes, to run last in a delta cycle.
    let groups = &design.run_as_one;
    let bundles = grouped::bundles(design);
    let numbered = (scheduled.len() as u32..).zip(&bundles);
    u32_global(
        context,
        module,
        "sx_process_count",
        (scheduled.len() + bundles.len()) as u32,
    );
    test_name_table(context, module, design);
    source_directory(context, module, design);
    let (members, bundle_entries) =
        process_entry_table(context, module, design, bodies, facts, &bundles, debug);
    reset_process_stop(context, module);

    let test_flags = process_ir
        .tests
        .iter()
        .map(|test| u32::from(test.directives.should_fail) | u32::from(test.directives.ignore) << 1)
        .collect::<Vec<_>>();
    u32_table(context, module, "sx_test_flags", &test_flags);
    let test_roots = process_ir
        .tests
        .iter()
        .map(|test| test.root.0)
        .collect::<Vec<_>>();
    let mut test_process_offsets = Vec::with_capacity(process_ir.tests.len() + 1);
    let mut test_process_ids = Vec::new();
    for test in &process_ir.tests {
        test_process_offsets.push(test_process_ids.len() as u32);
        test_process_ids.extend(test.processes.iter().map(|process| process.0));
        let own = numbered
            .clone()
            .filter(|(_, bundle)| bundle.root == test.root);
        test_process_ids.extend(own.map(|(number, _)| number));
    }
    test_process_offsets.push(test_process_ids.len() as u32);
    u32_table(context, module, "sx_test_roots", &test_roots);
    u32_table(
        context,
        module,
        "sx_test_process_offsets",
        &test_process_offsets,
    );
    u32_table(context, module, "sx_test_process_ids", &test_process_ids);

    let roots = scheduled
        .iter()
        .map(|process| process.root.0)
        .chain(bundles.iter().map(|bundle| bundle.root.0))
        .collect::<Vec<_>>();
    let initial_blocks = scheduled
        .iter()
        .map(|process| process.entry.0)
        .chain(bundles.iter().map(|_| 0))
        .collect::<Vec<_>>();
    let activations = scheduled
        .iter()
        .map(|process| match process.activation {
            _ if wired.contains(&process.id) || members.contains(&process.id) => 4,
            ProcessActivation::Initialization => 2,
            ProcessActivation::TimeZero => 0,
            ProcessActivation::Reactive { .. } => 1,
            ProcessActivation::Called { .. } => unreachable!("a body is not scheduled"),
        })
        .chain(bundles.iter().map(|_| 5))
        .collect::<Vec<_>>();
    let grouped = (groups.iter())
        .flat_map(|group| (group.members.iter()).filter(|member| !group.wires.contains(member)))
        .map(|member| member.0)
        .collect::<Vec<_>>();
    u32_global(context, module, "sx_grouped_count", grouped.len() as u32);
    u32_table(context, module, "sx_grouped", &grouped);
    let signals = design.signals.len();
    let source = |item: &ProcessSensitivity| match item {
        ProcessSensitivity::Signal(signal) => design.stored(*signal).0 as usize,
        ProcessSensitivity::Storage(storage) => signals + storage.0 as usize,
    };
    let mut waiting = vec![Vec::new(); signals + process_ir.storages.len()];
    for (process, waiter) in scheduled.iter().zip(0u32..) {
        let ProcessActivation::Reactive { sensitivity } = &process.activation else {
            continue;
        };
        if wired.contains(&process.id) || members.contains(&process.id) {
            continue;
        }
        for item in sensitivity {
            waiting[source(item)].push(waiter);
        }
    }
    for (number, bundle) in numbered {
        for &source in &bundle.sources {
            waiting[source as usize].push(number);
        }
    }
    let (waiter_offsets, waiters) = flattened(&waiting);
    // Where a process waiting for a condition tests it again, under each
    // source it reads; first those that test it after any change.
    let mut conditions = vec![Vec::new(); waiting.len() + 1];
    for process in &process_ir.processes {
        for block in &process.blocks {
            let ProcessTerminator::Suspend {
                operation:
                    siox::ir::ProcessSuspendOp::AwaitCondition
                    | siox::ir::ProcessSuspendOp::AwaitConditionFor { .. },
                resume,
                ..
            } = &block.terminator
            else {
                continue;
            };
            let read =
                crate::ir::sensitivity::of_condition(process, *resume, process_ir, &design.meta_of);
            let sources = match &read {
                Some(read) => read.iter().map(|item| source(item) + 1).collect(),
                None => vec![0],
            };
            for source in sources {
                let waiter = (process.id.0, resume.0);
                if !conditions[source].contains(&waiter) {
                    conditions[source].push(waiter);
                }
            }
        }
    }
    let (condition_offsets, conditions) = flattened(&conditions);
    let (condition_processes, condition_blocks): (Vec<_>, Vec<_>) = conditions.into_iter().unzip();

    u32_table(context, module, "sx_process_roots", &roots);
    u32_table(
        context,
        module,
        "sx_process_initial_blocks",
        &initial_blocks,
    );
    u8_table(context, module, "sx_process_activations", &activations);
    u32_global(context, module, "sx_process_signal_count", signals as u32);
    u32_global(
        context,
        module,
        "sx_process_source_count",
        waiting.len() as u32,
    );
    u32_table(
        context,
        module,
        "sx_process_waiter_offsets",
        &waiter_offsets,
    );
    u32_table(context, module, "sx_process_waiters", &waiters);
    u32_global(
        context,
        module,
        "sx_condition_count",
        condition_processes.len() as u32,
    );
    u32_table(context, module, "sx_condition_offsets", &condition_offsets);
    u32_table(
        context,
        module,
        "sx_condition_processes",
        &condition_processes,
    );
    u32_table(context, module, "sx_condition_blocks", &condition_blocks);
    bundle_entries
}

/// `lists` end to end, and where each starts, with the end of the last.
pub(super) fn flattened<T: Clone>(lists: &[Vec<T>]) -> (Vec<u32>, Vec<T>) {
    let mut offsets = vec![0];
    offsets.extend(lists.iter().scan(0, |end, list| {
        *end += list.len() as u32;
        Some(*end)
    }));
    (offsets, lists.concat())
}

/// Testbench storages and process locals with a ranged type (`let s:
/// integer<0..5>`), with their bounds. Their range failures are reported
/// after the signals', so entry `k` of this list is range id `signals + k`.
pub(super) fn ranged_places(design: &Design) -> Vec<(StaticPlaceRoot, i64, i64)> {
    let range = |layout: Option<&SourceLayout>| match layout.map(|layout| &layout.kind) {
        Some(LayoutKind::Scalar {
            value_range: Some((left, right)),
            ..
        }) => Some((*left, *right)),
        _ => None,
    };
    let storages = design.process_ir.storages.iter().filter_map(|storage| {
        let (left, right) = range(storage.layout.as_ref())?;
        Some((StaticPlaceRoot::Storage(storage.id), left, right))
    });
    let locals = design.process_ir.processes.iter().flat_map(|process| {
        process.locals.iter().filter_map(move |local| {
            let (left, right) = range(local.layout.as_ref())?;
            Some((StaticPlaceRoot::Local(process.id, local.id), left, right))
        })
    });
    storages.chain(locals).collect()
}
