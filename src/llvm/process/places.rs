//! Assignment places and staged storage.

use super::*;
use std::collections::HashSet;

/// Resolve a whole current-signal place. Keeping this fast path preserves the
/// source expression's wider mathematical value for range checking before it
/// is narrowed to the signal's representation.
pub(super) fn staged_signal_target(design: &Design, target: ProcessValueId) -> Option<SignalId> {
    let signals = staged_signal_group(design, target)?;
    let [signal] = signals else {
        return None;
    };
    Some(*signal)
}

pub(super) fn staged_signal_group(design: &Design, target: ProcessValueId) -> Option<&[SignalId]> {
    let value = design.process_ir.values.get(target.0 as usize)?;
    let ProcessValueKind::Signal { signals, state } = &value.kind else {
        return None;
    };
    let width = signal_group_width(design, signals, process_value_layout(design, target))?;
    (matches!(state, ProcessSignalState::Current)
        && !signals.is_empty()
        && value.bit_width == Some(width))
    .then_some(signals)
}

/// The elements, the index and the labels of a target that is one element of
/// an array, each a signal of its own, by an index known at run time.
pub(super) fn staged_element(
    design: &Design,
    target: ProcessValueId,
) -> Option<(&[SignalId], ProcessValueId, LayoutRange)> {
    let value = design.process_ir.values.get(target.0 as usize)?;
    let ProcessValueKind::Index { base, index } = &value.kind else {
        return None;
    };
    let signals = staged_signal_group(design, *base)?;
    let LayoutKind::Array {
        range: Some(range), ..
    } = process_value_layout(design, *base)?.kind
    else {
        return None;
    };
    let whole = Some(signals.len() as u64) == range.len()
        && siox::ir::elements_alike(design, signals)
        && value.bit_width == design.signal_width(signals[0])
        && process_constant_i64(design, *index).is_none();
    whole.then_some((signals, *index, range))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum StaticPlaceRoot {
    Local(ProcessId, ProcessLocalId),
    Storage(ProcessStorageId),
    Signal(SignalId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct StaticPlace {
    pub(super) root: StaticPlaceRoot,
    pub(super) root_width: u32,
    pub(super) offset: u32,
    pub(super) width: u32,
    /// The bits of each element, where the elements run against the order
    /// they are stored in.
    pub(super) reverse: Option<u32>,
}

impl StaticPlace {
    /// The part of this place that `span` names.
    fn elements(mut self, span: ElementSpan) -> Option<Self> {
        let (high, low) = span.bits();
        let offset = match self.reverse {
            Some(_) => self.width.checked_sub(high.checked_add(1)?)?,
            None => low,
        };
        self.offset = self.offset.checked_add(offset)?;
        self.width = span.width();
        self.reverse = (self.reverse.is_some() != span.reversed()).then_some(span.field);
        (self.offset.checked_add(self.width)? <= self.root_width).then_some(self)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct DynamicPlaceIndex {
    pub(super) value: ProcessValueId,
    pub(super) range: LayoutRange,
    pub(super) stride: u32,
    pub(super) source_order: bool,
}

#[derive(Clone, Debug)]
pub(super) struct DynamicPlace {
    pub(super) root: StaticPlaceRoot,
    pub(super) root_width: u32,
    pub(super) constant_offset: u32,
    pub(super) width: u32,
    pub(super) indices: Vec<DynamicPlaceIndex>,
}

#[derive(Clone)]
pub(super) struct ScheduleSite {
    pub(super) id: u32,
    pub(super) process: ProcessId,
    pub(super) block: siox::ir::ProcessBlockId,
    pub(super) instruction: usize,
    pub(super) place: StaticPlace,
    pub(super) width: u32,
    pub(super) metadata_width: Option<u32>,
    pub(super) lanes: Vec<ScheduleLane>,
    pub(super) span: siox::diag::Span,
    /// The place the delayed write writes.
    pub(super) target: ProcessValueId,
}

#[derive(Clone, Copy)]
pub(super) struct ScheduleLane {
    /// Driver/root family. The event-owned offset identifies its scalar lane.
    pub(super) waveform: u32,
    /// Lane offset in the captured target value's logical orientation.
    pub(super) offset: u32,
    /// Packed representation width of this scalar subelement.
    pub(super) width: u32,
}

/// One projected output waveform is owned by one source driver and one scalar
/// subelement of a physical root. Separate source statements and overlapping
/// whole/slice targets for that pair edit the same transaction sequence;
/// distinct drivers never cancel each other on a resolved signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScheduleDriver {
    Compatibility(u32),
    Process(ProcessId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ScheduleWaveform {
    driver: ScheduleDriver,
    root: StaticPlaceRoot,
}

fn scalar_lane_widths(layout: &SourceLayout, widths: &mut Vec<u32>) -> Option<()> {
    match &layout.kind {
        LayoutKind::Scalar { width, .. } => widths.push(*width),
        // A packed source array is one storage leaf but each element has its
        // own projected waveform. A vector's value plane is one bit per
        // element; multi-valued metadata is carried by its companion plane.
        LayoutKind::Packed { width, field, .. } => {
            let count = usize::try_from(width.checked_div(*field)?).ok()?;
            widths.extend(std::iter::repeat_n(*field, count));
        }
        LayoutKind::Array {
            range: Some(range),
            element,
        } => {
            let count = usize::try_from(range.len()?).ok()?;
            for _ in 0..count {
                scalar_lane_widths(element, widths)?;
            }
        }
        LayoutKind::Struct { fields, .. } => {
            for field in fields {
                scalar_lane_widths(&field.layout, widths)?;
            }
        }
        LayoutKind::Opaque {
            width: Some(width), ..
        } => widths.push(*width),
        LayoutKind::Array { range: None, .. } | LayoutKind::Opaque { width: None, .. } => {
            return None;
        }
    }
    Some(())
}

fn scheduled_lane_widths(design: &Design, target: ProcessValueId, width: u32) -> Vec<u32> {
    let mut widths = Vec::new();
    let complete = process_value_layout(design, target)
        .and_then(|layout| scalar_lane_widths(layout, &mut widths))
        .is_some()
        && widths
            .iter()
            .try_fold(0u32, |sum, lane| sum.checked_add(*lane))
            == Some(width);
    if complete && !widths.is_empty() {
        widths
    } else {
        vec![width]
    }
}

/// A delayed write may target object-owned storage or a signal, but never a
/// lexical local: the local could have ended before the event expires. Ranged
/// endpoints stay fail-closed until the event ABI retains the wider
/// mathematical source value used by their diagnostic.
pub(super) fn delayed_place(design: &Design, target: ProcessValueId) -> Option<StaticPlace> {
    // Dynamic selectors are evaluated once at enqueue time. This descriptor
    // owns the root/width; its actual offset is carried by the event, not here.
    let place = composite_delayed_place(design, target)
        .or_else(|| static_place(design, target))
        .or_else(|| {
            dynamic_place(design, target).map(|place| StaticPlace {
                root: place.root,
                root_width: place.root_width,
                offset: 0,
                width: place.width,
                reverse: None,
            })
        })?;
    match place.root {
        StaticPlaceRoot::Local(_, _) => None,
        StaticPlaceRoot::Signal(signal) => design
            .signals
            .get(signal.0 as usize)?
            .range
            .is_none()
            .then_some(place),
        StaticPlaceRoot::Storage(storage) => design
            .process_ir
            .storages
            .get(storage.0 as usize)?
            .bindings
            .iter()
            .all(|binding| {
                design
                    .signals
                    .get(binding.signal.0 as usize)
                    .is_some_and(|signal| signal.range.is_none())
            })
            .then_some(place),
    }
}

/// The drivers that write a root with a delay. Each has a projected waveform
/// for it.
fn delayed_waveforms(design: &Design) -> HashSet<ScheduleWaveform> {
    let mut delayed = HashSet::new();
    for process in &design.process_ir.processes {
        for node in process.blocks.iter().flat_map(|block| &block.instructions) {
            let ProcessInstruction::Schedule {
                driver_context,
                target,
                ..
            } = node
            else {
                continue;
            };
            if let Some(place) = delayed_place(design, *target) {
                delayed.insert(ScheduleWaveform {
                    driver: driver_context.map_or(
                        ScheduleDriver::Process(process.id),
                        ScheduleDriver::Compatibility,
                    ),
                    root: place.root,
                });
            }
        }
    }
    delayed
}

/// The delayed writes of a design, and the plain writes that are edits of a
/// projected waveform too. `x = 7;` of a signal is `x = 7 after 0fs;`, as
/// `x <= 7;` is in VHDL: where its process also writes `x` with a delay, it
/// deletes the writes of `x` that process has pending, and a delayed write
/// after it in the same delta cycle rejects it by the inertial rule. Such a
/// plain write is queued as a delayed one of no delay. Every other plain
/// write has no waveform to edit and stays a store.
pub(super) fn schedule_sites(design: &Design) -> Vec<ScheduleSite> {
    let mut sites = Vec::new();
    let mut waveforms = HashMap::new();
    let delayed = delayed_waveforms(design);
    // A variable of a test that one process alone uses is written at once.
    let signals = match delayed.is_empty() {
        true => Vec::new(),
        false => signal_storages(design),
    };
    for process in &design.process_ir.processes {
        // The declarations give the values the storages start with.
        let declares = matches!(process.activation, ProcessActivation::Initialization);
        for block in &process.blocks {
            for (instruction, node) in block.instructions.iter().enumerate() {
                let (driver_context, target, span, plain) = match node {
                    ProcessInstruction::Schedule {
                        driver_context,
                        target,
                        span,
                        ..
                    } => (driver_context, target, span, false),
                    ProcessInstruction::Assign {
                        semantics: ProcessAssignment::ImmediateStorage,
                        driver_context,
                        target,
                        span,
                        ..
                    } if !declares && !delayed.is_empty() => (driver_context, target, span, true),
                    _ => continue,
                };
                let Some(place) = delayed_place(design, *target) else {
                    continue;
                };
                let driver = driver_context.map_or(
                    ScheduleDriver::Process(process.id),
                    ScheduleDriver::Compatibility,
                );
                let key = ScheduleWaveform {
                    driver,
                    root: place.root,
                };
                if plain {
                    let signal = match place.root {
                        StaticPlaceRoot::Storage(storage) => {
                            signals.get(storage.0 as usize).copied().unwrap_or(false)
                                || (design.process_ir.storages.get(storage.0 as usize))
                                    .is_some_and(|storage| !storage.bindings.is_empty())
                        }
                        _ => false,
                    };
                    if !signal || !delayed.contains(&key) {
                        continue;
                    }
                }
                let Some(next) = u32::try_from(waveforms.len()).ok() else {
                    continue;
                };
                let waveform = *waveforms.entry(key).or_insert(next);
                let mut offset = 0u32;
                let composite = composite_write(design, *target);
                let widths = match composite.as_ref().and_then(|write| write.vector) {
                    // Each element of a vector is a scalar.
                    Some(_) => vec![1; place.width as usize],
                    None => scheduled_lane_widths(design, *target, place.width),
                };
                let lanes = widths
                    .into_iter()
                    .map(|width| {
                        let lane = ScheduleLane {
                            waveform,
                            offset,
                            width,
                        };
                        offset = offset.checked_add(width)?;
                        Some(lane)
                    })
                    .collect::<Option<Vec<_>>>();
                let Some(lanes) = lanes.filter(|_| offset == place.width) else {
                    continue;
                };
                sites.push(ScheduleSite {
                    id: sites.len() as u32,
                    process: process.id,
                    block: block.id,
                    instruction,
                    place,
                    width: place.width,
                    metadata_width: match (place.root, composite) {
                        // An element's codes are in its field, its event's in
                        // the event's companion.
                        (_, Some(write)) => write
                            .has_codes(design)
                            .then(|| companion_width(place.width))
                            .flatten(),
                        (StaticPlaceRoot::Storage(storage), None) => {
                            storage_meta_width(design, storage)
                                .and_then(|_| companion_width(place.width))
                        }
                        _ => None,
                    },
                    target: *target,
                    lanes,
                    span: *span,
                });
            }
        }
    }
    sites
}

/// Whether a read or write of `width` bits is of one element of `layout`. The
/// element of a vector is its enum's code, which the vector keeps as a bit.
fn packed_element_fits(layout: &SourceLayout, width: Option<u32>, element: u32) -> bool {
    // An array's vector or struct is written as its value; its field holds
    // that as it is stored.
    if let Some((composite, _)) = composite_element(layout) {
        return width.is_some() && width == layout_width(composite);
    }
    if layout.field() == 1 {
        width.is_some()
    } else {
        width == Some(element)
    }
}

pub(super) fn static_place(design: &Design, id: ProcessValueId) -> Option<StaticPlace> {
    let value = design.process_ir.values.get(id.0 as usize)?;
    match &value.kind {
        ProcessValueKind::Local { process, local } => {
            let width = local_width(design, *process, *local)?;
            (value.bit_width == Some(width)).then_some(StaticPlace {
                root: StaticPlaceRoot::Local(*process, *local),
                root_width: width,
                offset: 0,
                width,
                reverse: None,
            })
        }
        ProcessValueKind::Storage(storage) => {
            let width = storage_state_width(design, *storage)?;
            (value.bit_width == Some(width)).then_some(StaticPlace {
                root: StaticPlaceRoot::Storage(*storage),
                root_width: width,
                offset: 0,
                width,
                reverse: None,
            })
        }
        ProcessValueKind::Signal { signals, state } => {
            let [signal] = signals.as_slice() else {
                return None;
            };
            if !matches!(state, ProcessSignalState::Current) {
                return None;
            }
            let width = design.signal_width(*signal)?;
            (value.bit_width == Some(width)).then_some(StaticPlace {
                root: StaticPlaceRoot::Signal(*signal),
                root_width: width,
                offset: 0,
                width,
                reverse: None,
            })
        }
        // A field of an element of an array of structs, where its field
        // holds it.
        ProcessValueKind::Field { .. } if composite_part(design, id).is_some() => {
            let (element, layout, offset, bits) = composite_part(design, id)?;
            let mut place = static_place(design, element)?;
            place.offset = place.offset.checked_add(offset)?;
            place.width = bits;
            (value.bit_width)
                .is_none_or(|width| Some(width) == layout_width(layout))
                .then_some(place)
        }
        ProcessValueKind::Field { base, field } => {
            let mut place = static_place(design, *base)?;
            let selected = field_slice(process_value_layout(design, *base)?, field)?;
            place.offset = place.offset.checked_add(selected.offset)?;
            place.width = selected.width;
            value
                .bit_width
                .is_none_or(|width| width == selected.width)
                .then_some(place)
        }
        ProcessValueKind::Index { base, index } => {
            let mut place = static_place(design, *base)?;
            let base_layout = process_value_layout(design, *base)?;
            let index = process_constant_i64(design, *index)?;
            if matches!(base_layout.kind, LayoutKind::Packed { .. }) {
                return place
                    .elements(packed_span(base_layout, index, index)?)
                    .filter(|place| {
                        packed_element_fits(base_layout, value.bit_width, place.width)
                    });
            }
            let selected = array_slice(base_layout, index)?;
            place.offset = place.offset.checked_add(selected.offset)?;
            place.width = selected.width;
            (place.offset.checked_add(place.width)? <= place.root_width
                && value.bit_width == Some(place.width))
            .then_some(place)
        }
        ProcessValueKind::PackedSlice { base, left, right } => {
            let layout = process_value_layout(design, *base)?;
            static_place(design, *base)?
                .elements(packed_span(layout, *left, *right)?)
                .filter(|place| value.bit_width == Some(place.width))
        }
        _ => None,
    }
}

/// Resolve an assignment place whose root is static but one or more aggregate
/// projections are selected at runtime. Constant and dynamic contributions
/// remain separate so codegen can evaluate every index before performing one
/// read/modify/write of the root storage object.
pub(super) fn dynamic_place(design: &Design, id: ProcessValueId) -> Option<DynamicPlace> {
    fn walk(design: &Design, id: ProcessValueId) -> Option<DynamicPlace> {
        let value = design.process_ir.values.get(id.0 as usize)?;
        match &value.kind {
            ProcessValueKind::Local { process, local } => {
                let width = local_width(design, *process, *local)?;
                (value.bit_width == Some(width)).then_some(DynamicPlace {
                    root: StaticPlaceRoot::Local(*process, *local),
                    root_width: width,
                    constant_offset: 0,
                    width,
                    indices: Vec::new(),
                })
            }
            ProcessValueKind::Storage(storage) => {
                let width = storage_state_width(design, *storage)?;
                (value.bit_width == Some(width)).then_some(DynamicPlace {
                    root: StaticPlaceRoot::Storage(*storage),
                    root_width: width,
                    constant_offset: 0,
                    width,
                    indices: Vec::new(),
                })
            }
            ProcessValueKind::Signal { signals, state } => {
                let [signal] = signals.as_slice() else {
                    return None;
                };
                if !matches!(state, ProcessSignalState::Current) {
                    return None;
                }
                let width = design.signal_width(*signal)?;
                (value.bit_width == Some(width)).then_some(DynamicPlace {
                    root: StaticPlaceRoot::Signal(*signal),
                    root_width: width,
                    constant_offset: 0,
                    width,
                    indices: Vec::new(),
                })
            }
            ProcessValueKind::Field { .. } if composite_part(design, id).is_some() => {
                let (element, layout, offset, bits) = composite_part(design, id)?;
                let mut place = walk(design, element)?;
                place.constant_offset = place.constant_offset.checked_add(offset)?;
                place.width = bits;
                (value.bit_width)
                    .is_none_or(|width| Some(width) == layout_width(layout))
                    .then_some(place)
            }
            ProcessValueKind::Field { base, field } => {
                let mut place = walk(design, *base)?;
                let selected = field_slice(process_value_layout(design, *base)?, field)?;
                place.constant_offset = place.constant_offset.checked_add(selected.offset)?;
                place.width = selected.width;
                value
                    .bit_width
                    .is_none_or(|width| width == selected.width)
                    .then_some(place)
            }
            ProcessValueKind::Index { base, index } => {
                let mut place = walk(design, *base)?;
                let base_layout = process_value_layout(design, *base)?;
                if let Some(index) = process_constant_i64(design, *index) {
                    let (offset, width) = match &base_layout.kind {
                        LayoutKind::Array { .. } => {
                            let selected = array_slice(base_layout, index)?;
                            (selected.offset, selected.width)
                        }
                        LayoutKind::Packed { .. } => {
                            let element = packed_span(base_layout, index, index)?;
                            (element.bits().1, element.field)
                        }
                        _ => return None,
                    };
                    place.constant_offset = place.constant_offset.checked_add(offset)?;
                    place.width = width;
                } else {
                    let (range, stride, source_order) = match &base_layout.kind {
                        LayoutKind::Array {
                            range: Some(range),
                            element,
                        } => (*range, layout_width(element)?, true),
                        LayoutKind::Packed {
                            range: Some(range),
                            field,
                            ..
                        } => (*range, *field, false),
                        _ => return None,
                    };
                    place.indices.push(DynamicPlaceIndex {
                        value: *index,
                        range,
                        stride,
                        source_order,
                    });
                    place.width = stride;
                }
                let width_matches = match &base_layout.kind {
                    LayoutKind::Packed { .. } => {
                        packed_element_fits(base_layout, value.bit_width, place.width)
                    }
                    _ => value.bit_width == Some(place.width),
                };
                width_matches.then_some(place)
            }
            // Part of an element selected at run time (`tarr[i][3..0]`).
            ProcessValueKind::PackedSlice { base, left, right } => {
                let mut place = walk(design, *base)?;
                let span = packed_span(process_value_layout(design, *base)?, *left, *right)?;
                if span.reversed() {
                    return None;
                }
                place.constant_offset = place.constant_offset.checked_add(span.bits().1)?;
                place.width = span.width();
                (value.bit_width == Some(place.width)).then_some(place)
            }
            _ => None,
        }
    }

    let place = walk(design, id)?;
    if place.indices.is_empty() {
        return None;
    }
    let maximum_offset =
        place
            .indices
            .iter()
            .try_fold(place.constant_offset, |offset, projection| {
                let count = u32::try_from(projection.range.len()?).ok()?;
                offset.checked_add(count.checked_sub(1)?.checked_mul(projection.stride)?)
            })?;
    (maximum_offset.checked_add(place.width)? <= place.root_width).then_some(place)
}

pub(super) fn place_has_semantics(
    place: StaticPlace,
    owner: ProcessId,
    semantics: ProcessAssignment,
) -> bool {
    root_has_semantics(place.root, owner, semantics)
}

pub(super) fn root_has_semantics(
    root: StaticPlaceRoot,
    owner: ProcessId,
    semantics: ProcessAssignment,
) -> bool {
    matches!(
        (root, semantics),
        (
            StaticPlaceRoot::Local(process, _),
            ProcessAssignment::ImmediateLocal
        ) if process == owner
    ) || matches!(
        (root, semantics),
        (
            StaticPlaceRoot::Storage(_),
            ProcessAssignment::ImmediateStorage
        ) | (StaticPlaceRoot::Signal(_), ProcessAssignment::StagedSignal)
    )
}

pub(super) fn assignment_place_supported(
    design: &Design,
    target: ProcessValueId,
    owner: ProcessId,
    semantics: ProcessAssignment,
    supported_values: &[bool],
) -> bool {
    static_place(design, target).is_some_and(|place| place_has_semantics(place, owner, semantics))
        || dynamic_place(design, target).is_some_and(|place| {
            root_has_semantics(place.root, owner, semantics)
                && place.indices.iter().all(|index| {
                    supported_values
                        .get(index.value.0 as usize)
                        .copied()
                        .unwrap_or(false)
                })
        })
}

pub(super) fn place_class(place: StaticPlace, owner: ProcessId) -> Option<u8> {
    match place.root {
        StaticPlaceRoot::Local(process, _) if process == owner => Some(0),
        StaticPlaceRoot::Storage(_) => Some(1),
        StaticPlaceRoot::Signal(_) => Some(2),
        StaticPlaceRoot::Local(_, _) => None,
    }
}

pub(super) fn per_place_targets(
    design: &Design,
    target: ProcessValueId,
) -> Option<Vec<StaticPlace>> {
    let ProcessValueKind::Concat(parts) = &design.process_ir.values.get(target.0 as usize)?.kind
    else {
        return None;
    };
    let places = parts
        .iter()
        .map(|part| static_place(design, *part))
        .collect::<Option<Vec<_>>>()?;
    // Each part is written in turn from one value, so parts may share a
    // root as long as they do not overlap: `{ p.x, p.y } = v` is two fields
    // of one `p` (#332). An overlapping pair has no single meaning.
    let disjoint = places.iter().enumerate().all(|(index, place)| {
        places[..index].iter().all(|other| {
            other.root != place.root
                || place.offset + place.width <= other.offset
                || other.offset + other.width <= place.offset
        })
    });
    (!places.is_empty() && disjoint).then_some(places)
}

pub(super) fn supported_per_place_assignment(
    design: &Design,
    owner: ProcessId,
    target: ProcessValueId,
    value: ProcessValueId,
) -> bool {
    let Some(places) = per_place_targets(design, target) else {
        return false;
    };
    let Some(width) = places.iter().try_fold(0u32, |width, place| {
        place_class(*place, owner)?;
        width.checked_add(place.width)
    }) else {
        return false;
    };
    design
        .process_ir
        .values
        .get(value.0 as usize)
        .and_then(|value| value.bit_width)
        == Some(width)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn assignment_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    target: ProcessValueId,
    value: ProcessValueId,
    width: u32,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let part = composite_index(design, target)
        .map(|(_, _, _, element, field)| (element, field))
        .or_else(|| composite_part(design, target).map(|(_, part, _, bits)| (part, bits)));
    if let Some((element, field)) = part {
        if width != field {
            return None;
        }
        let frame = process_value_in_layout(
            context,
            module,
            builder,
            design,
            value,
            element,
            None,
            index_sites,
            cache,
        )?;
        let meta = match layout_has_packed_metadata(design, element) {
            true => Some(process_value_meta_in_layout(
                context,
                module,
                builder,
                design,
                value,
                element,
                None,
                index_sites,
                cache,
            )?),
            false => None,
        };
        return element_to_stored(builder, design, element, field, frame, meta);
    }
    if let Some(layout) = packed_bit_place_layout(design, target) {
        if width != 1 {
            return None;
        }
        let (_, encoding) = packed_logic_layout(design, layout)?;
        let scalar_width = design.process_ir.values.get(value.0 as usize)?.bit_width?;
        let scalar = process_value_at(
            context,
            module,
            builder,
            design,
            value,
            scalar_width,
            false,
            None,
            index_sites,
            cache,
        )?;
        return logic_plane_bit(context, builder, encoding, scalar);
    }
    if let Some(layout) = process_value_layout(design, target)
        .filter(|layout| process_value_width_in_layout(design, target, layout) == Some(width))
    {
        process_value_in_layout(
            context,
            module,
            builder,
            design,
            value,
            layout,
            None,
            index_sites,
            cache,
        )
    } else {
        process_value_at(
            context,
            module,
            builder,
            design,
            value,
            width,
            false,
            None,
            index_sites,
            cache,
        )
    }
}

pub(super) fn place_root_layout(design: &Design, root: StaticPlaceRoot) -> Option<&SourceLayout> {
    match root {
        StaticPlaceRoot::Local(process, local) => design
            .process_ir
            .processes
            .get(process.0 as usize)?
            .locals
            .get(local.0 as usize)
            .and_then(|local| {
                local
                    .layout
                    .as_ref()
                    .or_else(|| local.ty.as_ref().and_then(|ty| layout_for_type(design, ty)))
            }),
        StaticPlaceRoot::Storage(storage) => design
            .process_ir
            .storages
            .get(storage.0 as usize)
            .and_then(|storage| {
                storage.layout.as_ref().or_else(|| {
                    storage
                        .ty
                        .as_ref()
                        .and_then(|ty| layout_for_type(design, ty))
                })
            }),
        StaticPlaceRoot::Signal(signal) => signal_layout(design, &[signal]),
    }
}

/// A bit place belongs to the packed base of its final index, not necessarily
/// to the root frame (which may be an array or struct containing that base).
pub(super) fn packed_bit_place_layout(
    design: &Design,
    target: ProcessValueId,
) -> Option<&SourceLayout> {
    let ProcessValueKind::Index { base, .. } =
        &design.process_ir.values.get(target.0 as usize)?.kind
    else {
        return None;
    };
    let layout = process_value_layout(design, *base)?;
    packed_logic_layout(design, layout)?;
    Some(layout)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn assignment_metadata<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    root: StaticPlaceRoot,
    target: ProcessValueId,
    assigned: ProcessValueId,
    width: u32,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<Option<IntValue<'ctx>>> {
    // A signal keeps codes only in a companion: without one, it has none.
    // Codes that cannot be worked out leave the companion as it is.
    if let StaticPlaceRoot::Signal(signal) = root {
        if !design.meta_of.contains_key(&signal.0) {
            return Some(None);
        }
        return Some(
            place_metadata(
                context,
                module,
                builder,
                design,
                root,
                target,
                assigned,
                width,
                index_sites,
                cache,
            )
            .flatten(),
        );
    }
    place_metadata(
        context,
        module,
        builder,
        design,
        root,
        target,
        assigned,
        width,
        index_sites,
        cache,
    )
}

/// The codes a write of `assigned` to `target` stores beside its value, as
/// [`assignment_metadata`] gives them.
#[allow(clippy::too_many_arguments)]
fn place_metadata<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    root: StaticPlaceRoot,
    target: ProcessValueId,
    assigned: ProcessValueId,
    width: u32,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<Option<IntValue<'ctx>>> {
    let Some(root_layout) = place_root_layout(design, root) else {
        return Some(None);
    };
    // An array's vector or struct keeps its codes in its field.
    if !layout_has_packed_metadata(design, root_layout) || writes_composite(design, target) {
        return Some(None);
    }
    if let Some(layout) = packed_bit_place_layout(design, target) {
        let (_, encoding) = packed_logic_layout(design, layout)?;
        if width != 1 {
            return None;
        }
        let assigned_width = design
            .process_ir
            .values
            .get(assigned.0 as usize)?
            .bit_width?;
        let assigned = process_value_at(
            context,
            module,
            builder,
            design,
            assigned,
            assigned_width,
            false,
            None,
            index_sites,
            cache,
        )?;
        return compact_discriminant(context, builder, encoding, assigned).map(Some);
    }
    let layout = process_value_layout(design, target)?;
    if layout_width(layout)? != width {
        return None;
    }
    process_value_meta_in_layout(
        context,
        module,
        builder,
        design,
        assigned,
        layout,
        None,
        index_sites,
        cache,
    )
    .map(Some)
}

/// A ranged port and a number written to it, as wide as it was worked out.
pub(super) type ExactNumber<'ctx> = (SignalId, IntValue<'ctx>);

#[allow(clippy::too_many_arguments)]
pub(super) fn stage_storage_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
    (value, exact): (IntValue<'ctx>, &[ExactNumber<'ctx>]),
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    let metadata = design.process_ir.storages.get(storage.0 as usize)?;
    for binding in &metadata.bindings {
        if !matches!(
            binding.direction,
            LayoutDirection::In | LayoutDirection::InOut
        ) {
            continue;
        }
        let signal = binding.signal;
        let (offset, binding_width) = storage_binding_slice(design, storage, &binding.projection)?;
        let signal_width = design.signal_width(signal)?;
        let part = extract_region(builder, value, offset, binding_width)?;
        let part = if binding_width == signal_width {
            part
        } else {
            let source = storage_binding_layout_slice(design, storage, &binding.projection)?.layout;
            let target = signal_layout(design, &[signal])?;
            adapt_binding_value(context, builder, design, source, target, part)?
        };
        let tags = written_tags(builder, design, metadata, &binding.projection, value)?;
        let part = variant_written(context, module, builder, design, signal, part, tags)?;
        let ranged = design.signals.get(signal.0 as usize)?.range.is_some();
        let staged = if ranged {
            let checked = range_candidate(builder, design.signals.get(signal.0 as usize)?, part)?;
            let exact = exact.iter().find(|(port, _)| *port == signal);
            latch_range_failure(
                context,
                module,
                builder,
                design,
                signal,
                exact.map_or(checked, |(_, number)| *number),
                span,
                range_sites,
            )?;
            fit(builder, checked, signal_width)?
        } else {
            fit(builder, part, signal_width)?
        };
        stage_signal(module, builder, signal, staged)?;
        drive_stored_codes(
            module,
            builder,
            design,
            storage,
            &binding.projection,
            signal,
            value,
        )?;
    }
    Some(())
}

pub(super) fn stage_storage_metadata<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
    metadata: IntValue<'ctx>,
) -> Option<()> {
    let storage = design.process_ir.storages.get(storage.0 as usize)?;
    for binding in &storage.bindings {
        if !matches!(
            binding.direction,
            LayoutDirection::In | LayoutDirection::InOut
        ) {
            continue;
        }
        let Some(companion) = design.meta_of.get(&binding.signal.0).copied() else {
            continue;
        };
        let (offset, width) = storage_binding_slice(design, storage.id, &binding.projection)?;
        let value = extract_companion(builder, metadata, offset, width)?;
        stage_signal(module, builder, SignalId(companion), value)?;
    }
    Some(())
}

/// One of the signals that hold a value together.
#[derive(Clone, Default)]
pub(super) struct GroupLeaf {
    /// Its lowest bit in the value.
    pub(super) offset: u32,
    /// Where it is in variants of payload enums, the tags that make them the
    /// active ones: each one's place in the group and the value it then has.
    guards: Vec<(usize, u64)>,
}

/// What is written to the elements of an array that are signals of their own.
#[derive(Clone, Copy)]
pub(super) enum WrittenElements<'d> {
    /// The values of `[a, b]` or `[v; N]`.
    Values(&'d [ProcessValueId]),
    /// The elements of another such array.
    Signals(&'d [SignalId], ProcessSignalState),
}

/// The elements of `value`, an array written as them (`[a, b]`, `[v; N]`) or
/// another one of signals, where each is a number in a signal of its own.
pub(super) fn written_elements<'d>(
    design: &'d Design,
    signals: &[SignalId],
    value: ProcessValueId,
    layout: &'d SourceLayout,
) -> Option<(WrittenElements<'d>, &'d SourceLayout)> {
    let LayoutKind::Array { element, .. } = &layout.kind else {
        return None;
    };
    let coded = |signal: &SignalId| design.meta_of.contains_key(&signal.0);
    if !matches!(element.kind, LayoutKind::Scalar { .. }) || signals.iter().any(coded) {
        return None;
    }
    let (elements, count) = match &design.process_ir.values.get(value.0 as usize)?.kind {
        ProcessValueKind::Array(parts) => (WrittenElements::Values(parts), parts.len()),
        ProcessValueKind::Signal {
            signals: from,
            state,
        } if *state != ProcessSignalState::Event
            && !from.iter().any(coded)
            && matches!(
                process_value_layout(design, value).map(|layout| &layout.kind),
                Some(LayoutKind::Array { element: of, .. }) if of.kind == element.kind
            )
            && (signals.iter().zip(from))
                .all(|(to, from)| design.signal_width(*to) == design.signal_width(*from)) =>
        {
            (WrittenElements::Signals(from, *state), from.len())
        }
        _ => return None,
    };
    (count == signals.len()).then_some((elements, element.as_ref()))
}

/// Elements above this many are written in a loop, where all are alike.
const FEW_ELEMENTS: usize = 32;

/// Write [`written_elements`] each to its signal. Joined first, the whole array
/// was cut up again for every one of them.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_elements<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    (elements, element): (WrittenElements<'_>, &SourceLayout),
    span: siox::diag::Span,
    index_sites: &HashMap<IndexSite, u32>,
    range_sites: &HashMap<siox::diag::Span, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let whole = GroupLeaf {
        offset: 0,
        guards: Vec::new(),
    };
    let many = signals.len() > FEW_ELEMENTS && siox::ir::elements_alike(design, signals);
    match elements {
        // One value in all of them.
        WrittenElements::Values(parts) if many && parts.iter().all(|part| *part == parts[0]) => {
            let value = process_value_in_layout(
                context,
                module,
                builder,
                design,
                parts[0],
                element,
                None,
                index_sites,
                cache,
            )?;
            return stage_each(
                context,
                module,
                builder,
                design,
                signals,
                |_| Some(value),
                (span, range_sites),
            );
        }
        WrittenElements::Signals(from, state)
            if many && siox::ir::elements_alike(design, from) && cache.planes.is_some() =>
        {
            let planes = cache.planes?;
            return stage_each(
                context,
                module,
                builder,
                design,
                signals,
                |at| {
                    element_signal_value(context, module, builder, design, planes, from, state, at)
                },
                (span, range_sites),
            );
        }
        _ => {}
    }
    for (at, signal) in signals.iter().enumerate() {
        let value = match elements {
            WrittenElements::Values(parts) => process_value_in_layout(
                context,
                module,
                builder,
                design,
                parts[at],
                element,
                None,
                index_sites,
                cache,
            )?,
            WrittenElements::Signals(from, state) => cached_signal_value(
                context,
                module,
                builder,
                design,
                &from[at..=at],
                state,
                design.signal_width(*signal)?,
                cache,
            )?,
        };
        let value = fit(builder, value, design.signal_width(*signal)?)?;
        let (signal, whole) = (std::slice::from_ref(signal), std::slice::from_ref(&whole));
        stage_signal_group(
            context,
            module,
            builder,
            design,
            signal,
            whole,
            value,
            span,
            range_sites,
        )?;
    }
    Some(())
}

/// Write `value` of each position to the signal there: all alike, they take the
/// code of one, in a loop.
fn stage_each<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    value: impl FnOnce(IntValue<'ctx>) -> Option<IntValue<'ctx>>,
    (span, range_sites): (siox::diag::Span, &HashMap<siox::diag::Span, u32>),
) -> Option<()> {
    let like = design.signals.get(signals[0].0 as usize)?;
    let i32 = context.i32_type();
    let before = builder.get_insert_block()?;
    let function = before.get_parent()?;
    let each = context.append_basic_block(function, "elements");
    let after = context.append_basic_block(function, "elements.done");
    builder.build_unconditional_branch(each).ok()?;
    builder.position_at_end(each);
    let at = builder.build_phi(i32, "element").ok()?;
    let position = at.as_basic_value().into_int_value();
    let value = fit(builder, value(position)?, like.width)?;
    let signal = element_operand(module, builder, signals, position)?;
    if like.range.is_some() {
        let checked = range_candidate(builder, like, value)?;
        let site = range_site(context, builder, design, span, range_sites);
        latch_range_failure_at(module, builder, signal, checked, site)?;
    }
    stage_signal_at(module, builder, signal, value)?;
    let next = builder
        .build_int_add(position, i32.const_int(1, false), "element.next")
        .ok()?;
    at.add_incoming(&[
        (&i32.const_zero(), before),
        (&next, builder.get_insert_block()?),
    ]);
    let count = i32.const_int(signals.len() as u64, false);
    let more = builder
        .build_int_compare(IntPredicate::ULT, next, count, "element.more")
        .ok()?;
    builder.build_conditional_branch(more, each, after).ok()?;
    builder.position_at_end(after);
    Some(())
}

/// The signals of a value laid out as `layout`: one after another, or, where
/// a payload enum is in it, whose variants share their bits, each at its own
/// place. They are its scalar leaves, in the order `layout` declares them.
pub(super) fn signal_group(
    design: &Design,
    signals: &[SignalId],
    layout: Option<&SourceLayout>,
) -> Option<Vec<GroupLeaf>> {
    fn leaves(
        design: &Design,
        layout: &SourceLayout,
        at: &GroupLeaf,
        out: &mut Vec<(GroupLeaf, u32)>,
    ) -> Option<()> {
        let part = |offset: u32| {
            Some(GroupLeaf {
                offset: at.offset.checked_add(offset)?,
                guards: at.guards.clone(),
            })
        };
        match &layout.kind {
            LayoutKind::Struct { fields, .. } => {
                let tag = out.len();
                for (position, field) in fields.iter().enumerate() {
                    let mut leaf = part(field_slice(layout, &field.name)?.offset)?;
                    if layout.is_overlay() && position != 0 {
                        (leaf.guards).push((tag, variant_tag(design, layout, &field.name)?));
                    }
                    leaves(design, &field.layout, &leaf, out)?;
                }
            }
            LayoutKind::Array { range, element } => {
                let width = layout_width(element)?;
                for position in 0..u32::try_from((*range)?.len()?).ok()? {
                    leaves(design, element, &part(position.checked_mul(width)?)?, out)?;
                }
            }
            _ => out.push((at.clone(), layout_width(layout)?)),
        }
        Some(())
    }
    let widths = (signals.iter())
        .map(|signal| design.signal_width(*signal))
        .collect::<Option<Vec<u32>>>()?;
    let Some(layout) = layout.filter(|layout| layout.holds_overlay()) else {
        let starts = widths.iter().scan(0u32, |offset, width| {
            let start = *offset;
            *offset += width;
            Some(GroupLeaf {
                offset: start,
                ..GroupLeaf::default()
            })
        });
        return Some(starts.collect());
    };
    let mut placed = Vec::with_capacity(signals.len());
    leaves(design, layout, &GroupLeaf::default(), &mut placed)?;
    (placed.iter().map(|(_, width)| width).eq(&widths))
        .then(|| placed.into_iter().map(|(leaf, _)| leaf).collect())
}

/// How wide the value that `signals` hold together is, laid out as `layout`.
pub(super) fn signal_group_width(
    design: &Design,
    signals: &[SignalId],
    layout: Option<&SourceLayout>,
) -> Option<u32> {
    match layout.filter(|layout| layout.holds_overlay()) {
        Some(layout) => layout_width(layout),
        None => signals.iter().try_fold(0u32, |total, signal| {
            total.checked_add(design.signal_width(*signal)?)
        }),
    }
}

/// Whether `leaf` of a group is part of its value: whether each variant it is
/// in is the active one, by the tags `state` has. `None` where it always is.
#[allow(clippy::too_many_arguments)]
pub(super) fn group_leaf_active<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    leaf: &GroupLeaf,
    state: ProcessSignalState,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<Option<IntValue<'ctx>>> {
    let mut active = None;
    for &(tag, code) in &leaf.guards {
        let tag = *signals.get(tag)?;
        let width = design.signal_width(tag)?;
        let tag = cached_signal_value(
            context,
            module,
            builder,
            design,
            &[tag],
            state,
            width,
            cache,
        )?;
        let code = tag.get_type().const_int(code, false);
        let is = builder
            .build_int_compare(IntPredicate::EQ, tag, code, "pv.variant.active")
            .ok()?;
        active = Some(match active {
            Some(outer) => builder.build_and(outer, is, "pv.variant.active").ok()?,
            None => is,
        });
    }
    Some(active)
}

/// `with` where `active` holds, else `without`.
pub(super) fn where_active<'ctx>(
    builder: &Builder<'ctx>,
    active: Option<IntValue<'ctx>>,
    with: IntValue<'ctx>,
    without: IntValue<'ctx>,
) -> Option<IntValue<'ctx>> {
    let Some(active) = active else {
        return Some(with);
    };
    let value = builder.build_select(active, with, without, "pv.variant");
    Some(value.ok()?.into_int_value())
}

/// What a write of `part` gives `signal`, a leaf in variants of payload enums
/// whose tags are written the first of each of `tags`, and which are the
/// active ones where they are the second. The bits of another variant are no
/// value of this one, nor in its range: then it keeps its own.
pub(super) fn variant_written<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signal: SignalId,
    part: IntValue<'ctx>,
    tags: Vec<(IntValue<'ctx>, u64)>,
) -> Option<IntValue<'ctx>> {
    if tags.is_empty() {
        return Some(part);
    }
    let width = design.signal_width(signal)?;
    let state = ProcessSignalState::Current;
    let held = signal_value(context, module, builder, design, &[signal], state, width)?;
    tags.into_iter().try_fold(part, |part, (tag, code)| {
        let code = tag.get_type().const_int(code, false);
        let active = builder
            .build_int_compare(IntPredicate::EQ, tag, code, "pv.variant.written")
            .ok()?;
        where_active(builder, Some(active), part, held)
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stage_signal_group<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    signals: &[SignalId],
    leaves: &[GroupLeaf],
    value: IntValue<'ctx>,
    span: siox::diag::Span,
    range_sites: &HashMap<siox::diag::Span, u32>,
) -> Option<()> {
    let mut end = 0u32;
    for (signal, GroupLeaf { offset, guards }) in signals.iter().zip(leaves) {
        let (offset, width) = (*offset, design.signal_width(*signal)?);
        end = end.max(offset.checked_add(width)?);
        let part = extract_region(builder, value, offset, width)?;
        let tags = (guards.iter())
            .map(|&(tag, code)| {
                let width = design.signal_width(*signals.get(tag)?)?;
                let tag = extract_region(builder, value, leaves.get(tag)?.offset, width)?;
                Some((tag, code))
            })
            .collect::<Option<_>>()?;
        let part = variant_written(context, module, builder, design, *signal, part, tags)?;
        if design.signals.get(signal.0 as usize)?.range.is_some() {
            let checked = range_candidate(builder, design.signals.get(signal.0 as usize)?, part)?;
            latch_range_failure(
                context,
                module,
                builder,
                design,
                *signal,
                checked,
                span,
                range_sites,
            )?;
        }
        stage_signal(module, builder, *signal, part)?;
    }
    (signals.len() == leaves.len() && end == value.get_type().get_bit_width()).then_some(())
}
