//! An array that is a bundle of wires is a signal for each element.
//!
//! An array of vectors or structs is one signal, each element in a field of it: right
//! for a memory, where an index at run time is a shift. An array that a
//! design only ever names by a constant index (`w[3]`, `w[i]` of a generate
//! loop) is wires that happen to share a name. Kept in one signal, a change
//! of one element is a change of the whole: it wakes every reader of any
//! element, and each writer puts the whole back.
//!
//! So once the processes are complete, such an array is taken apart: each
//! element gets a signal, or one for each field of a struct, as the leaves of
//! an array of views have from the start, and every `w[k]` and `w[k].f` names
//! them. A connection of a port to an element is
//! then one of a whole signal to a whole signal, which `ports` shares. An
//! array handed whole to a port that is such an array too (`.a = w`) is
//! taken apart with it, and the connection is one of each element to its like.
//! `docs/proposals/signal-aliases.md` has the measurements.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::ports::{copy, count_written};
use super::process::{
    for_each_process_value_dependency, process_instruction_values, process_terminator_values,
    ProcessActivation, ProcessCfg, ProcessInstruction, ProcessIr, ProcessNumber,
    ProcessSensitivity, ProcessSignalState, ProcessValueId, ProcessValueKind,
};
use super::storage::{codes_held, companion_width, stored_leaves, StoredLeaf};
use super::{Design, LayoutKind, LayoutRange, ScalarDomain, Signal, SignalId, SourceLayout};

/// An array signal that may be taken apart.
struct Bundle {
    range: LayoutRange,
    /// The bits an element takes in the array's signal.
    field: u32,
    element: SourceLayout,
    /// What an element holds: itself, or the fields of a struct.
    leaves: Vec<StoredLeaf>,
    /// The values that name an element or fields of one: its label and the
    /// path from it, `.a.b`.
    named: Vec<(ProcessValueId, i64, String)>,
}

/// A connection of one whole array to another like it, `.a = w` of an
/// instance: the two values of its copy and the arrays they are.
struct Link {
    target: ProcessValueId,
    to: u32,
    value: ProcessValueId,
    from: u32,
}

impl Bundle {
    /// Whether an element of `other` at a position is stored as one of this
    /// at that position, leaf for leaf.
    fn like(&self, other: &Bundle) -> bool {
        self.field == other.field
            && self.range.len() == other.range.len()
            && self.leaves.len() == other.leaves.len()
            && (self.leaves.iter().zip(&other.leaves)).all(|(one, other)| {
                (one.path.as_str(), one.offset, one.value, one.codes)
                    == (other.path.as_str(), other.offset, other.value, other.codes)
                    && one.layout.kind == other.layout.kind
            })
    }

    /// Which of the leaves are at `path` from the element or below it.
    fn below(&self, path: &str) -> impl Iterator<Item = usize> + '_ {
        let path = path.to_owned();
        (self.leaves.iter().enumerate())
            .filter(move |(_, leaf)| {
                (leaf.path.strip_prefix(path.as_str()))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            })
            .map(|(index, _)| index)
    }
}

/// Take apart each array signal that is only named by a constant index.
pub(crate) fn split_wire_bundles(design: &mut Design) {
    let mut bundles = candidates(design);
    if bundles.is_empty() {
        return;
    }
    let links = keep_named_by_element(design, &mut bundles);
    if bundles.is_empty() {
        return;
    }
    // In the order of the signals, so that every build numbers alike.
    let bundles: BTreeMap<u32, Bundle> = bundles.into_iter().collect();
    // The signals of each element, by the array's and the element's
    // position in it.
    let mut elements: HashMap<(u32, u32), Vec<SignalId>> = HashMap::new();
    for (&array, bundle) in &bundles {
        let length = u32::try_from(bundle.range.len().unwrap_or(0)).unwrap_or(0);
        for position in (0..length).rev() {
            let label = bundle.range.label_of_bit(position);
            let signals = add_element(design, array, bundle, position, label);
            elements.insert((array, position), signals);
        }
        for (value, label, path) in &bundle.named {
            let Some(position) = bundle.range.bit_position(*label) else {
                continue;
            };
            let of_element = &elements[&(array, position)];
            design.process_ir.values[value.0 as usize].kind = ProcessValueKind::Signal {
                signals: bundle.below(path).map(|leaf| of_element[leaf]).collect(),
                state: ProcessSignalState::Current,
            };
        }
    }
    // A connection of the whole is one of every leaf to its like, in one
    // order on both sides.
    for link in &links {
        for (value, array) in [(link.target, link.to), (link.value, link.from)] {
            let length = u32::try_from(bundles[&array].range.len().unwrap_or(0)).unwrap_or(0);
            design.process_ir.values[value.0 as usize].kind = ProcessValueKind::Signal {
                signals: (0..length)
                    .flat_map(|position| elements[&(array, position)].iter().copied())
                    .collect(),
                state: ProcessSignalState::Current,
            };
        }
    }
    name_elements_in_items(design, &bundles, &elements);
    wake_for_elements(design, &bundles, &elements);
    for (&array, bundle) in &bundles {
        // The array is its elements now. Its own signal has no reader and no
        // writer left, and is of the implementation, as a companion is.
        let stored = &mut design.signals[array as usize];
        let path = std::mem::take(&mut stored.path);
        stored.path = format!("{path}$packed");
        design.metavalue_temps.insert(array);
        design.array_element_enums.remove(&array);
        if let Some(layout) = design.source_layouts.get_mut(&path) {
            layout.kind = LayoutKind::Array {
                range: Some(bundle.range),
                element: Box::new(bundle.element.clone()),
            };
        }
    }
}

/// The signals that are an array of vectors or structs in fields, with nothing
/// yet known of how they are named.
fn candidates(design: &Design) -> HashMap<u32, Bundle> {
    let holds = codes_held(&design.logic_encodings);
    // A design built as an object is read and written from outside by the
    // numbers of its signals, so there each stays what it is. A test has no
    // outside.
    let tests: HashSet<&str> = (design.process_ir.tests.iter())
        .filter_map(|test| test.qualified_name.rsplit("::").next())
        .collect();
    let mut bundles = HashMap::new();
    for (id, signal) in (0u32..).zip(&design.signals) {
        if !(signal.path.split('.').next()).is_some_and(|root| tests.contains(root)) {
            continue;
        }
        let Some(layout) = design.source_layouts.get(&signal.path) else {
            continue;
        };
        let LayoutKind::Packed {
            width,
            field,
            range: Some(range),
            element: Some(element),
            ..
        } = &layout.kind
        else {
            continue;
        };
        // Each leaf of an element is to be a signal as lowering makes one: a
        // number, an enum, a vector.
        let Some(leaves) = stored_leaves(element, &holds) else {
            continue;
        };
        let plain = leaves.iter().all(|leaf| match &leaf.layout.kind {
            LayoutKind::Scalar { .. } => true,
            LayoutKind::Packed { element, .. } => element.is_none(),
            _ => false,
        });
        let whole = range.len().and_then(|length| u32::try_from(length).ok());
        let fits = whole.and_then(|length| length.checked_mul(*field)) == Some(*width);
        if !plain || !fits || *width != signal.width {
            continue;
        }
        bundles.insert(
            id,
            Bundle {
                range: *range,
                field: *field,
                element: (**element).clone(),
                leaves,
                named: Vec::new(),
            },
        );
    }
    bundles
}

/// The connection `process` is, where it copies one whole array to another
/// that is stored like it.
fn link(process: &ProcessCfg, ir: &ProcessIr, bundles: &HashMap<u32, Bundle>) -> Option<Link> {
    let pairs = copy(process, ir)?;
    let [(to, from)] = pairs.as_slice() else {
        return None;
    };
    let [ProcessInstruction::Assign { target, value, .. }] =
        process.blocks.first()?.instructions.as_slice()
    else {
        return None;
    };
    (bundles.get(to)?.like(bundles.get(from)?)).then_some(Link {
        target: *target,
        to: *to,
        value: *value,
        from: *from,
    })
}

/// Drop each array that anything names but by a constant index or in a
/// connection to another like it, and note for the others which value names
/// which element. The connections of the arrays that are left come back.
fn keep_named_by_element(design: &Design, bundles: &mut HashMap<u32, Bundle>) -> Vec<Link> {
    let ir = &design.process_ir;
    let mut whole: HashSet<u32> = HashSet::new();
    // What stands outside the processes: another signal's store or codes, a
    // net, a variable of a test, a driver beside others.
    let outside = (design.connected.iter().chain(&design.meta_of))
        .flat_map(|(one, other)| [*one, *other])
        .chain(design.testbench_nets.values().map(|net| net.0))
        .chain(
            (design.testbench_drives.iter())
                .flat_map(|(port, net)| [Some(*port), net.map(|net| net.0)])
                .flatten(),
        )
        .chain(design.metavalue_temps.iter().copied())
        .chain(
            (ir.storages.iter())
                .flat_map(|storage| &storage.bindings)
                .map(|binding| binding.signal.0),
        )
        .chain(design.procedural_items.iter().flat_map(|item| {
            (item.contributions.iter().chain(&item.aliases))
                .flat_map(|(one, other)| [one.0, other.0])
                .chain(item.neutral.iter().map(|neutral| neutral.signal.0))
        }));
    whole.extend(outside);
    // A connection of the whole to another array like it names every element
    // and stands in the way of neither.
    let connections: Vec<Option<Link>> = (ir.processes.iter())
        .map(|process| link(process, ir, bundles))
        .collect();
    let connected: HashSet<(crate::diag::Span, u32)> = (ir.processes.iter().zip(&connections))
        .filter_map(|(process, link)| Some((process.span, link.as_ref()?.to)))
        .collect();
    // An item that drives it says which bits. One that clocks it does not:
    // its process says which elements, as does the one that connects it.
    for item in design
        .procedural_items
        .iter()
        .chain(&design.test_connections)
    {
        for signal in &item.writes {
            let parts = item.parts.iter().any(|(part, _)| part == signal);
            if !parts && !connected.contains(&(item.span, signal.0)) {
                whole.insert(signal.0);
            }
        }
    }
    whole.extend(
        (design.test_connections.iter())
            .flat_map(|item| (item.writes.iter().chain(&item.registers)).map(|signal| signal.0)),
    );
    // The value that is the array, read as it is now, and nothing else of it.
    let array_of = |value: ProcessValueId| match &ir.values[value.0 as usize].kind {
        ProcessValueKind::Signal { signals, state } => Some((signals.as_slice(), *state)),
        _ => None,
    };
    // What names an element, `w[3]`, and from there a field, `w[3].a.b`.
    let mut named: HashMap<u32, (u32, i64, String)> = HashMap::new();
    for (id, value) in (0u32..).zip(&ir.values) {
        if let ProcessValueKind::Signal { signals, state } = &value.kind {
            if signals.len() != 1 || *state != ProcessSignalState::Current {
                whole.extend(signals.iter().map(|signal| signal.0));
            }
            continue;
        }
        let element = match &value.kind {
            ProcessValueKind::Index { base, index } => match &ir.values[index.0 as usize].kind {
                ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
                    Some((*base, words.clone()))
                }
                _ => None,
            },
            _ => None,
        };
        for_each_process_value_dependency(&value.kind, |child| {
            let Some((signals, _)) = array_of(child) else {
                return;
            };
            // The label is a signed word: `w[-2]` is a constant index too.
            let label = (element.as_ref())
                .filter(|(base, words)| *base == child && words.len() == 1)
                .map(|(_, words)| i64::from_ne_bytes(words[0].to_ne_bytes()));
            match (label, signals) {
                (Some(label), [signal]) => drop(named.insert(id, (signal.0, label, String::new()))),
                _ => whole.extend(signals.iter().map(|signal| signal.0)),
            }
        });
    }
    // A field of what names an element names its leaves, where it has any:
    // a member that is no field reads the element.
    let mut fields: Vec<(u32, (u32, i64, String))> = Vec::new();
    for (id, value) in (0u32..).zip(&ir.values) {
        let mut path = String::new();
        let mut at = &value.kind;
        let base = loop {
            let ProcessValueKind::Field { base, field } = at else {
                break None;
            };
            path = format!(".{field}{path}");
            if let Some((array, label, _)) = named.get(&base.0) {
                break Some((*array, *label));
            }
            at = &ir.values[base.0 as usize].kind;
        };
        let Some((array, label)) = base else {
            continue;
        };
        let stored = bundles
            .get(&array)
            .is_some_and(|bundle| bundle.below(&path).next().is_some());
        if stored {
            fields.push((id, (array, label, path)));
        }
    }
    named.extend(fields);
    for (process, link) in ir.processes.iter().zip(&connections) {
        if link.is_some() {
            continue;
        }
        for block in &process.blocks {
            let used = (block.instructions.iter())
                .flat_map(process_instruction_values)
                .chain(process_terminator_values(&block.terminator));
            for value in used {
                if let Some((signals, _)) = array_of(value) {
                    whole.extend(signals.iter().map(|signal| signal.0));
                }
            }
        }
    }
    let mut named: Vec<_> = named.into_iter().collect();
    named.sort_unstable_by_key(|(value, _)| *value);
    for (value, (array, label, path)) in named {
        let Some(bundle) = bundles.get_mut(&array) else {
            continue;
        };
        match bundle.range.bit_position(label) {
            Some(_) => bundle.named.push((ProcessValueId(value), label, path)),
            None => drop(whole.insert(array)),
        }
    }
    // Two arrays so connected are taken apart together or not at all.
    let mut links: Vec<Link> = connections.into_iter().flatten().collect();
    loop {
        let before = whole.len();
        for link in &links {
            if whole.contains(&link.to) || whole.contains(&link.from) {
                whole.extend([link.to, link.from]);
            }
        }
        if whole.len() == before {
            break;
        }
    }
    bundles.retain(|array, _| !whole.contains(array));
    links.retain(|link| bundles.contains_key(&link.to));
    links
}

/// The `width` bits of `words` from `offset`.
fn bits(words: &[u64], offset: u32, width: u32) -> Vec<u64> {
    let bit =
        |at: u32| (words.get((at / 64) as usize)).is_some_and(|word| word >> (at % 64) & 1 == 1);
    let mut cut = vec![0u64; width.div_ceil(64).max(1) as usize];
    for at in (0..width).filter(|at| bit(offset + at)) {
        cut[(at / 64) as usize] |= 1 << (at % 64);
    }
    cut
}

/// The signals of the element at `position` of `array`, one for each leaf,
/// which start as the array has them there: each as lowering makes a signal
/// of its kind, with a companion where its codes do not start clean.
fn add_element(
    design: &mut Design,
    array: u32,
    bundle: &Bundle,
    position: u32,
    label: i64,
) -> Vec<SignalId> {
    let (span, first) = {
        let whole = &design.signals[array as usize];
        (whole.declaration_span, whole.init.clone())
    };
    let element = format!("{}[{label}]", design.signals[array as usize].path);
    let plain = |path: String, width: u32, init: Vec<u64>| Signal {
        path,
        declaration_span: span,
        width,
        real: false,
        integer: false,
        char: false,
        range: None,
        init,
        enum_type: None,
    };
    let mut signals = Vec::with_capacity(bundle.leaves.len());
    for leaf in &bundle.leaves {
        let offset = position * bundle.field + leaf.offset;
        let path = format!("{element}{}", leaf.path);
        let mut stored = plain(path.clone(), leaf.value, bits(&first, offset, leaf.value));
        let mut element_enum = None;
        match &leaf.layout.kind {
            LayoutKind::Scalar {
                domain,
                value_range,
                ..
            } => {
                stored.range = *value_range;
                match domain {
                    ScalarDomain::Bits | ScalarDomain::Natural => {}
                    ScalarDomain::Integer => stored.integer = true,
                    ScalarDomain::Real => stored.real = true,
                    ScalarDomain::Character => stored.char = true,
                    ScalarDomain::Enum(name) => stored.enum_type = Some(name.clone()),
                }
            }
            LayoutKind::Packed {
                field: 1,
                element_enum: Some(name),
                ..
            } => element_enum = Some(name.clone()),
            _ => {}
        }
        let codes = (leaf.codes.then(|| companion_width(leaf.value)).flatten())
            .map(|width| (width, bits(&first, offset + leaf.value, width)))
            .filter(|(_, codes)| codes.iter().any(|word| *word != 0));
        let signal = design.signals.len() as u32;
        design.signals.push(stored);
        if let Some((width, codes)) = codes {
            let companion = design.signals.len() as u32;
            (design.signals).push(plain(format!("{path}$meta"), width, codes));
            design.meta_of.insert(signal, companion);
        }
        if let Some(element_enum) = element_enum {
            design.array_element_enums.insert(signal, element_enum);
        }
        design.source_layouts.insert(path, leaf.layout.clone());
        signals.push(SignalId(signal));
    }
    signals
}

/// Have each item that writes an array write the elements it does: those of
/// the bits it drives, or those its processes assign where it clocks them.
fn name_elements_in_items(
    design: &mut Design,
    bundles: &BTreeMap<u32, Bundle>,
    elements: &HashMap<(u32, u32), Vec<SignalId>>,
) {
    let of_array: HashMap<u32, u32> = (elements.iter())
        .flat_map(|(&(array, _), signals)| signals.iter().map(move |signal| (signal.0, array)))
        .collect();
    let ir = &design.process_ir;
    let mut assigned: HashMap<crate::diag::Span, Vec<u32>> = HashMap::new();
    let mut writes = vec![0u32; design.signals.len()];
    for process in &ir.processes {
        writes.iter_mut().for_each(|count| *count = 0);
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            if let ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. } = instruction
            {
                count_written(ir, *target, &mut writes);
            }
        }
        let written = (0u32..).zip(&writes).filter(|(_, count)| **count > 0);
        (assigned.entry(process.span).or_default()).extend(
            written
                .map(|(signal, _)| signal)
                .filter(|signal| of_array.contains_key(signal)),
        );
    }
    for item in &mut design.procedural_items {
        let mut driven: HashMap<u32, Vec<SignalId>> = HashMap::new();
        item.parts.retain(|(signal, parts)| {
            let Some(bundle) = bundles.get(&signal.0) else {
                return true;
            };
            // The leaves that have a bit among those it drives.
            let mut signals = Vec::new();
            for &(high, low) in parts {
                for position in low / bundle.field..=high / bundle.field {
                    let Some(of_element) = elements.get(&(signal.0, position)) else {
                        continue;
                    };
                    let from = position * bundle.field;
                    let driven = (bundle.leaves.iter().zip(of_element)).filter(|(leaf, _)| {
                        from + leaf.offset <= high && low < from + leaf.offset + leaf.bits()
                    });
                    signals.extend(driven.map(|(_, signal)| *signal));
                }
            }
            driven.insert(signal.0, signals);
            false
        });
        let clocked = |array: u32| -> Vec<SignalId> {
            (assigned.get(&item.span).into_iter().flatten())
                .filter(|element| of_array.get(element) == Some(&array))
                .map(|element| SignalId(*element))
                .collect()
        };
        for list in [&mut item.writes, &mut item.registers] {
            let mut named: Vec<SignalId> = Vec::with_capacity(list.len());
            for signal in list.iter() {
                let mut of_it = match (bundles.contains_key(&signal.0), driven.get(&signal.0)) {
                    (false, _) => vec![*signal],
                    (true, Some(driven)) => driven.clone(),
                    (true, None) => clocked(signal.0),
                };
                of_it.sort_unstable_by_key(|signal| signal.0);
                of_it.dedup();
                named.extend(of_it);
            }
            *list = named;
        }
    }
}

/// Wake each process that an array woke for the elements it reads, where it
/// reads them without an event.
fn wake_for_elements(
    design: &mut Design,
    bundles: &BTreeMap<u32, Bundle>,
    elements: &HashMap<(u32, u32), Vec<SignalId>>,
) {
    let Design {
        process_ir: ir,
        meta_of,
        ..
    } = design;
    let mut of_elements: HashSet<u32> = (elements.values().flatten())
        .map(|signal| signal.0)
        .collect();
    let codes: Vec<u32> = (of_elements.iter())
        .filter_map(|signal| meta_of.get(signal).copied())
        .collect();
    of_elements.extend(codes);
    let of_array = |entry: &ProcessSensitivity| matches!(entry, ProcessSensitivity::Signal(signal) if bundles.contains_key(&signal.0));
    for index in 0..ir.processes.len() {
        let woken = match &ir.processes[index].activation {
            ProcessActivation::Reactive { sensitivity } => sensitivity.iter().any(of_array),
            _ => false,
        };
        if !woken {
            continue;
        }
        let reads = super::sensitivity::of_blocks(&ir.processes[index].blocks, ir, meta_of);
        let ProcessActivation::Reactive { sensitivity } = &mut ir.processes[index].activation
        else {
            continue;
        };
        sensitivity.retain(|entry| !of_array(entry));
        for entry in reads {
            let element = matches!(entry, ProcessSensitivity::Signal(signal) if of_elements.contains(&signal.0));
            if element && !sensitivity.contains(&entry) {
                sensitivity.push(entry);
            }
        }
    }
}
