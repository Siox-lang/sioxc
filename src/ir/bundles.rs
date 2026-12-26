//! An array that is a bundle of wires is a signal for each element.
//!
//! An array of vectors is one signal, each element in a field of it: right
//! for a memory, where an index at run time is a shift. An array that a
//! design only ever names by a constant index (`w[3]`, `w[i]` of a generate
//! loop) is wires that happen to share a name. Kept in one signal, a change
//! of one element is a change of the whole: it wakes every reader of any
//! element, and each writer puts the whole back.
//!
//! So once the processes are complete, such an array is taken apart: each
//! element gets a signal, as the leaves of an array of views have from the
//! start, and every `w[k]` names it. A connection of a port to an element is
//! then one of a whole signal to a whole signal, which `ports` shares.
//! `docs/proposals/signal-aliases.md` has the measurements.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::ports::count_written;
use super::process::{
    for_each_process_value_dependency, process_instruction_values, process_terminator_values,
    ProcessActivation, ProcessInstruction, ProcessNumber, ProcessSensitivity, ProcessSignalState,
    ProcessValueId, ProcessValueKind,
};
use super::storage::{codes_held, companion_width, stored_leaves};
use super::{Design, LayoutKind, LayoutRange, Signal, SignalId, SourceLayout};

/// An array signal that may be taken apart.
struct Bundle {
    range: LayoutRange,
    /// The bits an element takes in the array's signal.
    field: u32,
    element: SourceLayout,
    /// The bits of an element's value, and whether its codes follow them.
    value: u32,
    codes: bool,
    /// The labels of the elements that are named, with the values that name
    /// them.
    named: BTreeMap<i64, Vec<ProcessValueId>>,
}

/// Take apart each array signal that is only named by a constant index.
pub(crate) fn split_wire_bundles(design: &mut Design) {
    let mut bundles = candidates(design);
    if bundles.is_empty() {
        return;
    }
    keep_named_by_element(design, &mut bundles);
    if bundles.is_empty() {
        return;
    }
    // In the order of the signals, so that every build numbers alike.
    let bundles: BTreeMap<u32, Bundle> = bundles.into_iter().collect();
    // Each element's signal, by the array's and the element's bit position.
    let mut elements: HashMap<(u32, u32), SignalId> = HashMap::new();
    for (&array, bundle) in &bundles {
        let length = u32::try_from(bundle.range.len().unwrap_or(0)).unwrap_or(0);
        for position in (0..length).rev() {
            let label = bundle.range.label_of_bit(position);
            let signal = add_element(design, array, bundle, position, label);
            elements.insert((array, position), signal);
            for value in bundle.named.get(&label).into_iter().flatten() {
                design.process_ir.values[value.0 as usize].kind = ProcessValueKind::Signal {
                    signals: vec![signal],
                    state: ProcessSignalState::Current,
                };
            }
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

/// The signals that are an array of vectors in fields, with nothing yet known
/// of how they are named.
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
        // An element that is one vector: a struct's fields are for later.
        let Some(leaves) = stored_leaves(element, &holds) else {
            continue;
        };
        let [leaf] = leaves.as_slice() else {
            continue;
        };
        if !leaf.path.is_empty() || !matches!(element.kind, LayoutKind::Packed { .. }) {
            continue;
        }
        let whole = range.len().and_then(|length| u32::try_from(length).ok());
        let fits = whole.and_then(|length| length.checked_mul(*field)) == Some(*width);
        if !fits || leaf.offset != 0 || *width != signal.width {
            continue;
        }
        bundles.insert(
            id,
            Bundle {
                range: *range,
                field: *field,
                element: (**element).clone(),
                value: leaf.value,
                codes: leaf.codes,
                named: BTreeMap::new(),
            },
        );
    }
    bundles
}

/// Drop each array that anything names but by a constant index, and note
/// for the others which value names which element.
fn keep_named_by_element(design: &Design, bundles: &mut HashMap<u32, Bundle>) {
    let ir = &design.process_ir;
    let mut whole: HashSet<u32> = HashSet::new();
    // What stands outside the processes: another signal's store or codes, a
    // net, a variable of a test, a driver beside others.
    let outside = (design.connected.iter().chain(&design.meta_of))
        .flat_map(|(one, other)| [*one, *other])
        .chain(design.testbench_nets.values().map(|net| net.0))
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
    // An item that drives it says which bits. One that clocks it does not:
    // its process says which elements.
    for item in design
        .procedural_items
        .iter()
        .chain(&design.test_connections)
    {
        for signal in &item.writes {
            if !item.parts.iter().any(|(part, _)| part == signal) {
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
    let mut named: Vec<(u32, i64, ProcessValueId)> = Vec::new();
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
            let label = (element.as_ref())
                .filter(|(base, words)| *base == child && words.len() == 1)
                .and_then(|(_, words)| i64::try_from(words[0]).ok());
            match (label, signals) {
                (Some(label), [signal]) => named.push((signal.0, label, ProcessValueId(id))),
                _ => whole.extend(signals.iter().map(|signal| signal.0)),
            }
        });
    }
    for process in &ir.processes {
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
    for (array, label, value) in named {
        let Some(bundle) = bundles.get_mut(&array) else {
            continue;
        };
        match bundle.range.bit_position(label) {
            Some(_) => bundle.named.entry(label).or_default().push(value),
            None => drop(whole.insert(array)),
        }
    }
    bundles.retain(|array, _| !whole.contains(array));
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

/// A signal for the element at `position` of `array`, which starts as the
/// array has it there, with a companion where its codes do not start clean.
fn add_element(
    design: &mut Design,
    array: u32,
    bundle: &Bundle,
    position: u32,
    label: i64,
) -> SignalId {
    let whole = &design.signals[array as usize];
    let offset = position * bundle.field;
    let path = format!("{}[{label}]", whole.path);
    let span = whole.declaration_span;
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
    let value = bits(&whole.init, offset, bundle.value);
    let codes = (bundle
        .codes
        .then(|| companion_width(bundle.value))
        .flatten())
    .map(|width| (width, bits(&whole.init, offset + bundle.value, width)))
    .filter(|(_, codes)| codes.iter().any(|word| *word != 0));
    let element_enum = match &bundle.element.kind {
        LayoutKind::Packed { element_enum, .. } => element_enum.clone(),
        _ => None,
    };
    let signal = design.signals.len() as u32;
    design
        .signals
        .push(plain(path.clone(), bundle.value, value));
    if let Some((width, codes)) = codes {
        let companion = design.signals.len() as u32;
        (design.signals).push(plain(format!("{path}$meta"), width, codes));
        design.meta_of.insert(signal, companion);
    }
    if let Some(element_enum) = element_enum {
        design.array_element_enums.insert(signal, element_enum);
    }
    design.source_layouts.insert(path, bundle.element.clone());
    SignalId(signal)
}

/// Have each item that writes an array write the elements it does: those of
/// the bits it drives, or those its processes assign where it clocks them.
fn name_elements_in_items(
    design: &mut Design,
    bundles: &BTreeMap<u32, Bundle>,
    elements: &HashMap<(u32, u32), SignalId>,
) {
    let of_array: HashMap<u32, u32> = (elements.iter())
        .map(|(&(array, _), element)| (element.0, array))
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
            let positions =
                (parts.iter()).flat_map(|&(high, low)| low / bundle.field..=high / bundle.field);
            let signals = positions
                .filter_map(|position| elements.get(&(signal.0, position)).copied())
                .collect();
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
    elements: &HashMap<(u32, u32), SignalId>,
) {
    let Design {
        process_ir: ir,
        meta_of,
        ..
    } = design;
    let mut of_elements: HashSet<u32> = elements.values().map(|signal| signal.0).collect();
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
