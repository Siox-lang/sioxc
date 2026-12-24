//! Which signals a procedural process writes keep a metavalue's codes.
//!
//! A signal a hardware procedural item writes holds what its process
//! computes. It needs a companion for the codes of a metavalue only where one
//! can reach it: where the process reads a signal that has codes, or makes a
//! metavalue itself (a non-binary literal, a type's default, a local read
//! before it is written). Lowering gives the companion at once to a written
//! signal a driver reads, which carries the codes on; the rest are decided
//! here, from the lowered processes, and appended after every other signal.

use std::collections::{HashMap, HashSet};

use super::design::{Design, Signal};
use super::process::{
    for_each_process_value_dependency, process_instruction_values, process_terminator_values,
    ProcessActivation, ProcessAssignment, ProcessInstruction, ProcessSensitivity, ProcessValueKind,
};
use super::storage::companion_width;
use super::SignalId;
use crate::types::Ty;

/// What one process does with the signals that may yet carry metavalues.
struct Facts {
    /// The signals it writes that could come to hold codes.
    writes: Vec<u32>,
    /// Every signal it reads.
    reads: Vec<u32>,
    /// Whether it makes a metavalue of its own.
    makes: bool,
}

/// Give a companion to each signal a procedural item writes that a
/// metavalue can reach, until no process gains one; then wake each process on
/// the companions of the signals it is woken by.
pub(crate) fn settle_procedural_companions(design: &mut Design) {
    let written: HashSet<u32> = (design.procedural_items.iter())
        .flat_map(|item| {
            let driven = item.contributions.iter().map(|(_, driven)| driven);
            item.writes.iter().chain(&item.registers).chain(driven)
        })
        .map(|signal| signal.0)
        .collect();
    let candidates: HashSet<u32> = (written.iter().copied())
        .filter(|signal| !design.meta_of.contains_key(signal) && carries_codes(design, *signal))
        .collect();
    if candidates.is_empty() {
        return;
    }
    // Signals that keep their codes in their own bits: one carries a
    // metavalue where its first value holds one, or where anything but a
    // procedural item writes it, or a process that carries one does.
    let self_coded: Vec<bool> = (0..design.signals.len() as u32)
        .map(|signal| holds_codes_itself(design, signal))
        .collect();
    let codes = non_binary_codes(design);
    let mut carrying: HashSet<u32> = (0..design.signals.len() as u32)
        .filter(|signal| self_coded[*signal as usize])
        .filter(|signal| !written.contains(signal) || initially_coded(design, *signal))
        .collect();
    let symbols = non_binary_symbols(design);
    let facts: Vec<Facts> = (design.process_ir.processes.iter())
        .map(|process| process_facts(design, process, &written, &symbols, &codes))
        .filter(|facts| {
            (facts.writes.iter())
                .any(|signal| candidates.contains(signal) || self_coded[*signal as usize])
        })
        .collect();
    let mut added: HashMap<u32, u32> = HashMap::new();
    loop {
        let mut grown = false;
        for facts in &facts {
            let reached = facts.makes
                || (facts.reads.iter())
                    .any(|signal| design.meta_of.contains_key(signal) || carrying.contains(signal));
            if !reached {
                continue;
            }
            for &signal in &facts.writes {
                if self_coded[signal as usize] {
                    grown |= carrying.insert(signal);
                } else if candidates.contains(&signal) && !design.meta_of.contains_key(&signal) {
                    let companion = add_companion(design, signal);
                    added.insert(signal, companion);
                    grown = true;
                }
            }
        }
        if !grown {
            break;
        }
    }
    if added.is_empty() {
        return;
    }
    // An `X` that takes a `0`'s place changes the companion alone.
    for process in &mut design.process_ir.processes {
        let ProcessActivation::Reactive { sensitivity } = &mut process.activation else {
            continue;
        };
        let woken: Vec<u32> = (sensitivity.iter())
            .filter_map(|entry| match entry {
                ProcessSensitivity::Signal(signal) => added.get(&signal.0).copied(),
                ProcessSensitivity::Storage(_) => None,
            })
            .collect();
        for companion in woken {
            let entry = ProcessSensitivity::Signal(SignalId(companion));
            if !sensitivity.contains(&entry) {
                sensitivity.push(entry);
            }
        }
    }
}

/// Whether `signal`'s elements take a value their value bit alone does not
/// hold.
fn carries_codes(design: &Design, signal: u32) -> bool {
    let Some(stored) = design.signals.get(signal as usize) else {
        return false;
    };
    !(stored.integer || stored.real || stored.char)
        && (design.array_element_enums.get(&signal))
            .and_then(|element| design.logic_encodings.get(element))
            .is_some_and(|encoding| encoding.value_bits.len() > encoding.binary.len())
}

/// The symbols of every encoding's values that are not binary (`'X'`, `'Z'`).
fn non_binary_symbols(design: &Design) -> HashSet<char> {
    let mut symbols = HashSet::new();
    for (name, encoding) in &design.logic_encodings {
        let Some(names) = design.enum_syms.get(name) else {
            continue;
        };
        for code in encoding.value_bits.keys() {
            if encoding.binary.contains(code) {
                continue;
            }
            if let Some(symbol) = names.get(code).and_then(|name| name.chars().nth(1)) {
                symbols.insert(symbol);
            }
        }
    }
    symbols
}

/// The discriminants of every encoding's values that are not binary.
fn non_binary_codes(design: &Design) -> HashSet<u64> {
    (design.logic_encodings.values())
        .flat_map(|encoding| {
            (encoding.value_bits.keys())
                .filter(|code| !encoding.binary.contains(code))
                .copied()
        })
        .collect()
}

/// A number, a character, or text: a type with no metavalue.
fn plain(ty: Option<&Ty>) -> bool {
    matches!(ty, Some(Ty::Integer | Ty::Natural | Ty::Real | Ty::Char))
}

fn process_facts(
    design: &Design,
    process: &super::process::ProcessCfg,
    written: &HashSet<u32>,
    symbols: &HashSet<char>,
    codes: &HashSet<u64>,
) -> Facts {
    let ir = &design.process_ir;
    let mut facts = Facts {
        writes: Vec::new(),
        reads: Vec::new(),
        makes: false,
    };
    let mut roots = Vec::new();
    for block in &process.blocks {
        for instruction in &block.instructions {
            match instruction {
                ProcessInstruction::Assign {
                    semantics: ProcessAssignment::StagedSignal,
                    target,
                    value,
                    ..
                } => {
                    roots.push(*value);
                    // The place's own signals are written; its indices read.
                    let mut place = *target;
                    loop {
                        let Some(node) = ir.values.get(place.0 as usize) else {
                            break;
                        };
                        match &node.kind {
                            ProcessValueKind::Signal { signals, .. } => {
                                facts.writes.extend(
                                    (signals.iter())
                                        .map(|signal| signal.0)
                                        .filter(|signal| written.contains(signal)),
                                );
                                break;
                            }
                            ProcessValueKind::Index { base, index } => {
                                roots.push(*index);
                                place = *base;
                            }
                            ProcessValueKind::Field { base, .. }
                            | ProcessValueKind::BitSlice { base, .. }
                            | ProcessValueKind::PackedSlice { base, .. } => place = *base,
                            _ => {
                                roots.push(place);
                                break;
                            }
                        }
                    }
                }
                // A local starts as its type's default: `'U'` for a `Logic`.
                ProcessInstruction::Declare {
                    local,
                    initializer: None,
                    ..
                } => {
                    let ty = process
                        .locals
                        .get(local.0 as usize)
                        .and_then(|local| local.ty.as_ref());
                    facts.makes |= !plain(ty);
                }
                other => roots.extend(process_instruction_values(other)),
            }
        }
        roots.extend(process_terminator_values(&block.terminator));
    }
    let mut seen = HashSet::new();
    let mut reads = HashSet::new();
    while let Some(id) = roots.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = ir.values.get(id.0 as usize) else {
            continue;
        };
        let ty = node.ty.as_ref();
        facts.makes |= match &node.kind {
            ProcessValueKind::Signal { signals, .. } => {
                reads.extend(signals.iter().map(|signal| signal.0));
                false
            }
            ProcessValueKind::Char(symbol) => !plain(ty) && symbols.contains(symbol),
            ProcessValueKind::String(text) => {
                matches!(ty, Some(Ty::Array { .. })) && text.chars().any(|c| symbols.contains(&c))
            }
            ProcessValueKind::Number(super::process::ProcessNumber::Integer(words)) => {
                matches!(ty, Some(Ty::Named(..))) && words.len() == 1 && codes.contains(&words[0])
            }
            ProcessValueKind::Default => !plain(ty),
            // A `0` and a `1` drive an `X` together.
            ProcessValueKind::Binary {
                operation: super::process::ProcessBinaryOp::Resolve,
                ..
            } => true,
            // What a call, a table or the host gives is not looked into.
            ProcessValueKind::Call { .. }
            | ProcessValueKind::HostCall { .. }
            | ProcessValueKind::TableLookup { .. }
            | ProcessValueKind::Storage(_)
            | ProcessValueKind::StorageState { .. } => !plain(ty),
            ProcessValueKind::ForeignCall {
                float_result,
                integer_result,
                void_result,
                ..
            } => !(*float_result || *integer_result || *void_result),
            _ => false,
        };
        for_each_process_value_dependency(&node.kind, |child| roots.push(child));
    }
    facts.writes.sort_unstable();
    facts.writes.dedup();
    facts.reads = reads.into_iter().collect();
    facts
}

/// Whether `signal`'s first value may hold a metavalue: anything but all
/// zeros, where zero is a binary value of every encoding.
fn initially_coded(design: &Design, signal: u32) -> bool {
    let Some(stored) = design.signals.get(signal as usize) else {
        return false;
    };
    !(stored.init.iter().all(|word| *word == 0)
        && (design.logic_encodings.values()).all(|encoding| encoding.binary.contains(&0)))
}

/// Whether `signal` stores its elements' codes in its own bits, needing no
/// companion: a scalar of an enum with metavalues (a `Logic` holds `'X'`),
/// or an array of vectors kept whole in one signal.
fn holds_codes_itself(design: &Design, signal: u32) -> bool {
    let Some(stored) = design.signals.get(signal as usize) else {
        return false;
    };
    let encoded = |name: &str| {
        (design.logic_encodings.get(name))
            .is_some_and(|encoding| encoding.value_bits.len() > encoding.binary.len())
    };
    stored.enum_type.as_deref().is_some_and(|name| {
        encoded(name)
            || design
                .enum_bases
                .get(name)
                .is_some_and(|base| encoded(base))
    }) || (design.source_layouts.get(&stored.path)).is_some_and(|layout| layout.holds_composite())
}

/// A clean companion for `signal`, after every other signal.
fn add_companion(design: &mut Design, signal: u32) -> u32 {
    let stored = &design.signals[signal as usize];
    let companion = Signal {
        path: format!("{}$meta", stored.path),
        declaration_span: stored.declaration_span,
        width: companion_width(stored.width).unwrap_or(u32::MAX),
        real: false,
        integer: false,
        char: false,
        range: None,
        init: vec![0],
        enum_type: None,
    };
    let id = design.signals.len() as u32;
    design.signals.push(companion);
    design.meta_of.insert(signal, id);
    id
}
