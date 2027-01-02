//! One body for the processes that differ only in what they work on.
//!
//! The instances of an entity have a process each, equal up to the signals
//! they use. Such processes share one function, `sx.process.body.N`, which is
//! given the signals that differ. They share their entry too,
//! `sx.process.run.N`, which reads those signals from the list the scheduler
//! hands it for the process it runs (`sx_process_contexts`). So the
//! scheduler's call has one target for all the instances of an entity, which
//! a processor can guess; an entry for each had as many as the design has
//! instances, and nearly every call of 1,000 counters was guessed wrong.
//!
//! A function with control flow of its own is such a body too
//! ([`ProcessActivation::Called`]), for the calls of it.
//!
//! Only hardware shares: a process that waits works on the state of its own
//! test, and one that does not leaves nothing in its locals for the next
//! activation, so the body keeps them itself.
//!
//! Equality is decided on the Process IR. Each value is numbered by where the
//! process first reaches it, and each signal by where a value first names it;
//! two processes are equal when all that is left is. What decides how a
//! signal is read or written (its width, its range, the layout it has, its
//! companion) is part of that, and so is each source location a failure is
//! reported at.
//!
//! The body's code is written as any other: a signal's id comes from
//! [`signal_operand`], which finds the argument that holds it.
//!
//! The connections of `a[0]` to `a[n]`, and the instances that a generate
//! loop gives an element each, differ in a literal index too. Where there are
//! many of them ([`give_indices`]) that is one more argument. Few keep a body
//! each, in which LLVM knows the place.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use super::activation_locals::read_before_written;
use super::*;
use crate::ir::process::{
    for_each_process_value_dependency, remap_process_value_dependencies, remap_process_values,
    ProcessBlock, ProcessValueInline,
};
use siox::diag::Span;

/// The processes of a design that share a body.
#[derive(Default)]
pub(in crate::llvm) struct SharedBodies {
    groups: Vec<Group>,
    /// The group of each process that is in one.
    group: HashMap<ProcessId, usize>,
    ranged: Ranged,
}

/// The places of a design with a ranged type of their own.
#[derive(Default)]
struct Ranged {
    /// The locals of each process, and the id each reports a failure as.
    locals: HashMap<ProcessId, Vec<(ProcessLocalId, u32)>>,
    storages: HashSet<ProcessStorageId>,
}

impl Ranged {
    fn new(design: &Design) -> Self {
        let mut ranged = Self::default();
        let ids = design.signals.len() as u32 + 1..;
        for ((root, _, _), id) in super::metadata::ranged_places(design).into_iter().zip(ids) {
            match root {
                StaticPlaceRoot::Local(process, local) => {
                    let locals = ranged.locals.entry(process).or_default();
                    locals.push((local, id));
                }
                StaticPlaceRoot::Storage(storage) => {
                    ranged.storages.insert(storage);
                }
                StaticPlaceRoot::Signal(_) => {}
            }
        }
        ranged
    }

    fn locals(&self, process: ProcessId) -> &[(ProcessLocalId, u32)] {
        self.locals.get(&process).map_or(&[], Vec::as_slice)
    }
}

/// Processes with one body, which is written as that of the first.
struct Group {
    members: Vec<Member>,
    /// Which of a member's signals are not the same in every member.
    differing: Vec<usize>,
}

struct Member {
    process: ProcessId,
    /// Its signals, in the order the body names them.
    signals: Vec<SignalId>,
    /// The literal indices it gives the body, each with the value it is of.
    indices: Vec<(ProcessValueId, i64)>,
}

/// A process without what may differ between those that share a body. A layout
/// is its kind: where it was declared only anchors diagnostics.
#[derive(PartialEq)]
struct Form<'d> {
    procedural: bool,
    entry: siox::ir::ProcessBlockId,
    locals: Vec<(Option<&'d siox::types::Ty>, Option<&'d LayoutKind>, bool)>,
    blocks: Vec<ProcessBlock>,
    values: Vec<Node<'d>>,
    /// How many of the values, the first, the blocks name.
    named: usize,
    signals: Vec<SignalForm<'d>>,
}

/// A value, its operands numbered by the process.
#[derive(PartialEq)]
struct Node<'d> {
    kind: ProcessValueKind,
    ty: Option<&'d siox::types::Ty>,
    width: Option<u32>,
    layout: Option<&'d LayoutKind>,
    /// Where a failure of it is reported.
    reported: Option<Span>,
    /// What the analyses of the design say of it.
    facts: [bool; 3],
    /// The paths of the signals it is made of, from the one they share on.
    leaves: Vec<&'d str>,
    /// Those signals, if their ids do not follow each other.
    apart: Vec<SignalId>,
}

/// What a signal's id decides of the code that uses it.
#[derive(PartialEq)]
struct SignalForm<'d> {
    width: Option<u32>,
    kind: [bool; 3],
    range: Option<(i64, i64)>,
    enum_type: Option<&'d str>,
    layout: Option<&'d LayoutKind>,
    companion: Option<u32>,
}

impl SharedBodies {
    pub(in crate::llvm) fn new(design: &Design, facts: &HardwareValueFacts) -> Self {
        let ranged = Ranged::new(design);
        let mut groups: Vec<(Form<'_>, Vec<Member>)> = Vec::new();
        let mut alike: HashMap<u64, Vec<usize>> = HashMap::new();
        for process in &design.process_ir.processes {
            let Some((form, signals, values)) = Form::of(design, facts, &ranged, process) else {
                continue;
            };
            let member = Member {
                process: process.id,
                signals,
                indices: (values.into_iter())
                    .filter_map(|id| match design.process_ir.values[id.0 as usize].kind {
                        ProcessValueKind::Given(index) => Some((id, index)),
                        _ => None,
                    })
                    .collect(),
            };
            let candidates = alike.entry(form.outline()).or_default();
            match candidates.iter().find(|&&group| groups[group].0 == form) {
                Some(&group) => groups[group].1.push(member),
                None => {
                    candidates.push(groups.len());
                    groups.push((form, vec![member]));
                }
            }
        }
        let groups: Vec<Group> = (groups.into_iter())
            .map(|(_, members)| members)
            .filter(|members| members.len() > 1)
            .map(|members| Group {
                differing: (0..members[0].signals.len())
                    .filter(|&at| {
                        (members.iter()).any(|other| other.signals[at] != members[0].signals[at])
                    })
                    .collect(),
                members,
            })
            .collect();
        let group = (groups.iter().enumerate())
            .flat_map(|(index, group)| {
                (group.members.iter()).map(move |member| (member.process, index))
            })
            .collect();
        Self {
            groups,
            group,
            ranged,
        }
    }

    /// Whether the function of `process` keeps its state itself: a body that
    /// processes share, or one that is called.
    pub(super) fn keeps_state(&self, process: &ProcessCfg) -> bool {
        self.group.contains_key(&process.id) || is_called(process)
    }

    /// The function with the code of `process`, unless another process of its
    /// group stands for it.
    pub(super) fn body_name(&self, process: &ProcessCfg) -> Option<String> {
        if is_called(process) {
            return Some(body_name(process.id));
        }
        let process = process.id;
        match self.group.get(&process) {
            None => Some(entry_name(process)),
            Some(&group) => {
                (self.groups[group].members[0].process == process).then(|| body_name(process))
            }
        }
    }

    /// The function the code of `process` is written into, unless another
    /// process of its group stands for it: its entry, or the body it shares,
    /// whose arguments are named after what this process has in their place.
    pub(super) fn body<'ctx>(
        &self,
        context: &'ctx Context,
        module: &Module<'ctx>,
        process: &ProcessCfg,
    ) -> Option<FunctionValue<'ctx>> {
        let name = self.body_name(process)?;
        let Some(&group) = self.group.get(&process.id) else {
            return module.get_function(&name);
        };
        let group = &self.groups[group];
        let mut names: Vec<_> = (group.differing.iter())
            .map(|&at| signal_argument(group.members[0].signals[at]))
            .collect();
        names.extend(
            (self.ranged.locals(process.id).iter()).map(|(local, _)| range_argument(*local)),
        );
        names.extend((group.members[0].indices.iter()).map(|(index, _)| index_argument(*index)));
        let function = module.add_function(
            &name,
            (context.i8_type()).fn_type(&vec![context.i32_type().into(); names.len()], false),
            Some(Linkage::Internal),
        );
        for (parameter, name) in function.get_param_iter().zip(&names) {
            parameter.set_name(name);
        }
        Some(function)
    }

    /// Whether `process` shares its body, and with it its entry.
    pub(super) fn shares(&self, process: ProcessId) -> bool {
        self.group.contains_key(&process)
    }

    /// Write the entry of each group of processes that share a body, and
    /// for each of its processes the list of what the body is given: the
    /// entry and the list of each process.
    pub(super) fn emit_entries<'ctx>(
        &self,
        context: &'ctx Context,
        module: &Module<'ctx>,
    ) -> HashMap<ProcessId, (PointerValue<'ctx>, PointerValue<'ctx>)> {
        let builder = context.create_builder();
        let i32 = context.i32_type();
        let mut entries = HashMap::new();
        for group in &self.groups {
            let first = group.members[0].process;
            let body = module
                .get_function(&body_name(first))
                .expect("the body of a group is written");
            clear_slots(context, body);
            let run = module.add_function(
                &format!("sx.process.run.{}", first.0),
                entry_type(context),
                Some(Linkage::Internal),
            );
            builder.position_at_end(context.append_basic_block(run, "entry"));
            let list = run
                .get_nth_param(1)
                .expect("an entry is given the list of its process")
                .into_pointer_value();
            let arguments: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = (0u64..)
                .zip(body.get_param_iter())
                .map(|(at, parameter)| {
                    // An array written by its first element's id leaves the
                    // others unread.
                    if inkwell::values::BasicValue::get_first_use(&parameter).is_none() {
                        return i32.get_poison().into();
                    }
                    let at = i32.const_int(at, false);
                    // SAFETY: the list of a member has a word for each
                    // argument of the body.
                    let slot = unsafe { builder.build_in_bounds_gep(i32, list, &[at], "slot") };
                    (builder.build_load(i32, slot.unwrap(), "given").unwrap()).into()
                })
                .collect();
            let call = builder.build_call(body, &arguments, "status").unwrap();
            call.set_tail_call(true);
            let inkwell::values::ValueKind::Basic(status) = call.try_as_basic_value() else {
                unreachable!("a process returns its status");
            };
            builder.build_return(Some(&status)).unwrap();
            let run = run.as_global_value().as_pointer_value();
            for member in &group.members {
                let signals = group.differing.iter().map(|&at| member.signals[at].0);
                let ranges = self.ranged.locals(member.process).iter().map(|(_, id)| *id);
                let indices = member.indices.iter().map(|(_, index)| *index as u32);
                let given: Vec<_> = (signals.chain(ranges).chain(indices))
                    .map(|argument| i32.const_int(u64::from(argument), false))
                    .collect();
                let list = module.add_global(
                    i32.array_type(given.len() as u32),
                    None,
                    &format!("sx.process.given.{}", member.process.0),
                );
                list.set_initializer(&i32.const_array(&given));
                list.set_constant(true);
                list.set_linkage(Linkage::Internal);
                entries.insert(member.process, (run, list.as_pointer_value()));
            }
        }
        entries
    }
}

/// What the scheduler calls for a process: it is given the block to resume
/// at and, where processes share the entry, the list of this one's signals.
pub(super) fn entry_type<'ctx>(context: &'ctx Context) -> inkwell::types::FunctionType<'ctx> {
    let list = context.ptr_type(inkwell::AddressSpace::default());
    (context.i8_type()).fn_type(&[context.i32_type().into(), list.into()], false)
}

const BODY: &str = "sx.process.body.";

pub(super) fn body_name(process: ProcessId) -> String {
    format!("{BODY}{}", process.0)
}

pub(super) fn entry_name(process: ProcessId) -> String {
    format!("sx.process.{}", process.0)
}

fn signal_argument(signal: SignalId) -> String {
    format!("signal.{}", signal.0)
}

fn range_argument(local: ProcessLocalId) -> String {
    format!("range.{}", local.0)
}

fn index_argument(value: ProcessValueId) -> String {
    format!("index.{}", value.0)
}

/// The literal index `index`, which is the value `id`, as `ty`: an argument
/// of a shared body whose processes have different ones there.
pub(super) fn index_operand<'ctx>(
    builder: &Builder<'ctx>,
    id: ProcessValueId,
    index: i64,
    ty: inkwell::types::IntType<'ctx>,
) -> Option<IntValue<'ctx>> {
    match argument(builder, &index_argument(id)) {
        Some(given) => (builder.build_int_s_extend_or_bit_cast(given, ty, "pv.index")).ok(),
        None => Some(ty.const_int(index as u64, true)),
    }
}

/// The body `builder` is writing, shared or called, if it is writing one.
fn shared_body<'ctx>(builder: &Builder<'ctx>) -> Option<FunctionValue<'ctx>> {
    let function = builder.get_insert_block()?.get_parent()?;
    (function.get_name().to_bytes().starts_with(BODY.as_bytes())).then_some(function)
}

/// The argument `name` of the shared body being written.
fn argument<'ctx>(builder: &Builder<'ctx>, name: &str) -> Option<IntValue<'ctx>> {
    (shared_body(builder)?.get_param_iter())
        .filter(|parameter| parameter.is_int_value())
        .map(|parameter| parameter.into_int_value())
        .find(|parameter| parameter.get_name().to_bytes() == name.as_bytes())
}

/// `signal`'s id, as the code being written has it: an argument of a shared
/// body whose processes have different ones there.
pub(super) fn signal_operand<'ctx>(builder: &Builder<'ctx>, signal: SignalId) -> IntValue<'ctx> {
    argument(builder, &signal_argument(signal)).unwrap_or_else(|| number(builder, signal.0))
}

/// What a range failure of the ranged place `root` is reported as: `id`, or
/// what each process has for its own local.
pub(super) fn range_operand<'ctx>(
    builder: &Builder<'ctx>,
    root: StaticPlaceRoot,
    id: u32,
) -> IntValue<'ctx> {
    match root {
        StaticPlaceRoot::Local(_, local) => argument(builder, &range_argument(local)),
        _ => None,
    }
    .unwrap_or_else(|| number(builder, id))
}

fn number<'ctx>(builder: &Builder<'ctx>, value: u32) -> IntValue<'ctx> {
    let block = builder.get_insert_block().expect("code is being written");
    let i32 = block.get_context().i32_type();
    i32.const_int(u64::from(value), false)
}

/// Where the state `name` of a process, a local or a loop's, is kept and how
/// wide it is: in a global, or in a slot of the shared body being written.
pub(super) fn state_slot<'ctx>(
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
) -> Option<(PointerValue<'ctx>, inkwell::types::BasicTypeEnum<'ctx>)> {
    if let Some(global) = module.get_global(name) {
        let ty = global.get_value_type().try_into().ok()?;
        return Some((global.as_pointer_value(), ty));
    }
    slots(shared_body(builder)?)
        .into_iter()
        .find(|(slot, _)| slot.get_name().to_bytes() == name.as_bytes())
}

/// Make a slot at `builder` for each state of the shared body of `process`.
pub(super) fn declare_slots<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    process: &ProcessCfg,
) {
    for (name, width) in process_state(design, process) {
        let ty = state_type(context, width);
        builder.build_alloca(ty, &name).unwrap();
    }
}

/// The slots at the start of `body`.
fn slots<'ctx>(
    body: FunctionValue<'ctx>,
) -> Vec<(PointerValue<'ctx>, inkwell::types::BasicTypeEnum<'ctx>)> {
    let first = body
        .get_first_basic_block()
        .and_then(|block| block.get_first_instruction());
    std::iter::successors(first, |at| at.get_next_instruction())
        .map_while(|at| {
            let slot = PointerValue::try_from(at).ok()?;
            Some((slot, at.get_allocated_type().ok()?))
        })
        .collect()
}

/// Start with zero in each slot of `body` that a path may read before it is
/// written, such as whether a loop at the start of the process is running.
pub(super) fn clear_slots<'ctx>(context: &'ctx Context, body: FunctionValue<'ctx>) {
    let builder = context.create_builder();
    for (slot, ty) in slots(body) {
        // Any other slot is a buffer, filled where it is used.
        let state = slot.get_name().to_bytes().starts_with(b"sx.process.");
        if state && read_before_written(body, slot, ty) {
            let last = slots(body)
                .pop()
                .and_then(|(slot, _)| slot.as_instruction());
            let next = last.and_then(|slot| slot.get_next_instruction());
            builder.position_before(&next.expect("a block ends in a branch"));
            builder.build_store(slot, ty.const_zero()).unwrap();
        }
    }
}

impl<'d> Form<'d> {
    /// The form of `process`, and the signals and values it names. `None` for one that
    /// waits, for one with a delayed write, which a function elsewhere has a
    /// case for, and for a body that is called: no entry stands for it.
    fn of(
        design: &'d Design,
        facts: &HardwareValueFacts,
        ranged_places: &Ranged,
        process: &'d ProcessCfg,
    ) -> Option<(Self, Vec<SignalId>, Vec<ProcessValueId>)> {
        if is_called(process) {
            return None;
        }
        let mut own = process.clone();
        let mut values = Numbering::default();
        remap_process_values(&mut own, |value| ProcessValueId(values.of(value.0)));
        let named = values.order.len();
        let mut signals = Numbering::default();
        let mut nodes = Vec::new();
        while let Some(&value) = values.order.get(nodes.len()) {
            nodes.push(Node::of(
                design,
                facts,
                process.id,
                value,
                &mut values,
                &mut signals,
            )?);
        }
        let mut signal_forms = Vec::new();
        while let Some(&signal) = signals.order.get(signal_forms.len()) {
            signal_forms.push(SignalForm::of(design, signal, &mut signals)?);
        }
        // A range failure is reported at the write.
        let ranged = signal_forms.iter().any(|signal| signal.range.is_some())
            || !ranged_places.locals(process.id).is_empty()
            || (nodes.iter()).any(|node| match node.kind {
                ProcessValueKind::Storage(storage) => ranged_places.storages.contains(&storage),
                _ => false,
            });
        for block in &mut own.blocks {
            for instruction in &mut block.instructions {
                match instruction {
                    ProcessInstruction::Schedule { .. } => return None,
                    ProcessInstruction::Declare { span, .. } if !ranged => *span = NOWHERE,
                    ProcessInstruction::Assign {
                        span,
                        driver_context,
                        ..
                    } => {
                        *driver_context = None;
                        if !ranged {
                            *span = NOWHERE;
                        }
                    }
                    _ => {}
                }
            }
            match &mut block.terminator {
                ProcessTerminator::Return { span, .. } => *span = None,
                ProcessTerminator::For { span, .. }
                | ProcessTerminator::Stop { span }
                | ProcessTerminator::Finish { span } => *span = NOWHERE,
                ProcessTerminator::Suspend { .. } => return None,
                ProcessTerminator::Goto(_)
                | ProcessTerminator::Branch { .. }
                | ProcessTerminator::Match { .. } => {}
            }
        }
        let form = Self {
            procedural: matches!(process.region, siox::ir::ProcessRegion::Procedural),
            entry: process.entry,
            locals: (process.locals.iter())
                .map(|local| {
                    (
                        local.ty.as_ref(),
                        local.layout.as_ref().map(|layout| &layout.kind),
                        local.known,
                    )
                })
                .collect(),
            blocks: own.blocks,
            values: nodes,
            named,
            signals: signal_forms,
        };
        let signals = signals.order.into_iter().map(SignalId).collect();
        let values = values.order.into_iter().map(ProcessValueId).collect();
        Some((form, signals, values))
    }

    /// The places of the values that are a literal index inside the array
    /// they select from, and nothing else, each with its index.
    fn literal_indices(&self, design: &Design, values: &[ProcessValueId]) -> Vec<(usize, i64)> {
        let literal = |base: ProcessValueId, index: ProcessValueId| {
            let node = &self.values[index.0 as usize];
            let ProcessValueKind::Number(ProcessNumber::Integer(words)) = &node.kind else {
                return None;
            };
            let [word] = words[..] else {
                return None;
            };
            let index = i64::from(i32::try_from(word as i64).ok()?);
            let range = process_value_layout(design, values[base.0 as usize])?.index_range()?;
            let inside = range.left.min(range.right)..=range.left.max(range.right);
            inside.contains(&index).then_some(index)
        };
        let mut found: Vec<Option<i64>> = vec![None; self.values.len()];
        for node in &self.values {
            if let ProcessValueKind::Index { base, index } = node.kind {
                found[index.0 as usize] = literal(base, index);
            }
        }
        found[..self.named].fill(None);
        for node in &self.values {
            let index = match node.kind {
                ProcessValueKind::Index { base, index } if literal(base, index).is_some() => {
                    Some(index)
                }
                _ => None,
            };
            for_each_process_value_dependency(&node.kind, |id| {
                if Some(id) != index {
                    found[id.0 as usize] = None;
                }
            });
        }
        (found.into_iter().enumerate())
            .filter_map(|(at, index)| Some((at, index?)))
            .collect()
    }

    /// A number equal forms have in common, and few others do.
    fn outline(&self) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        (self.blocks.len(), self.locals.len(), self.values.len()).hash(&mut hasher);
        for node in &self.values {
            (&node.kind, node.width, node.reported).hash(&mut hasher);
        }
        for signal in &self.signals {
            (signal.width, signal.companion).hash(&mut hasher);
        }
        hasher.finish()
    }
}

/// How many processes alike but for a literal index share a body. With one of
/// its own each runs up to 20% faster in an array of 64 or 128, and each takes
/// LLVM about 2 ms: 0.4 s for 128 inputs and outputs.
const MANY: usize = 128;

/// `design` with each literal index that [`MANY`] processes or more, alike
/// otherwise, have different ones of as a [`ProcessValueKind::Given`]; `None`
/// where there is none.
pub(in crate::llvm) fn give_indices(design: &Design) -> Option<Design> {
    if design.process_ir.processes.len() < MANY {
        return None;
    }
    // What the analyses say of a value is not known yet, and compared later.
    let facts = HardwareValueFacts::default();
    let ranged = Ranged::new(design);
    // Of processes with one outline and their indices at the same places.
    type Indices = Vec<(ProcessValueId, i64)>;
    let mut alike: HashMap<(u64, Vec<usize>), Vec<Indices>> = HashMap::new();
    for process in &design.process_ir.processes {
        let Some((mut form, _, values)) = Form::of(design, &facts, &ranged, process) else {
            continue;
        };
        let places = form.literal_indices(design, &values);
        if places.is_empty() {
            continue;
        }
        for &(at, _) in &places {
            form.values[at].kind = ProcessValueKind::Given(0);
        }
        let indices = (places.iter())
            .map(|&(at, index)| (values[at], index))
            .collect();
        let places = places.into_iter().map(|(at, _)| at).collect();
        let key = (form.outline(), places);
        alike.entry(key).or_default().push(indices);
    }
    let mut given = Vec::new();
    for members in alike.values().filter(|members| members.len() >= MANY) {
        for at in 0..members[0].len() {
            if (members.iter()).any(|member| member[at].1 != members[0][at].1) {
                given.extend(members.iter().map(|member| member[at]));
            }
        }
    }
    (!given.is_empty()).then(|| {
        let mut design = design.clone();
        for (id, index) in given {
            design.process_ir.values[id.0 as usize].kind = ProcessValueKind::Given(index);
        }
        design
    })
}

/// Numbers given to ids in the order they are first asked for.
#[derive(Default)]
struct Numbering {
    order: Vec<u32>,
    given: HashMap<u32, u32>,
}

impl Numbering {
    fn of(&mut self, id: u32) -> u32 {
        *self.given.entry(id).or_insert_with(|| {
            self.order.push(id);
            self.order.len() as u32 - 1
        })
    }
}

/// The place of what no code reports.
const NOWHERE: Span = Span {
    file: siox::diag::FileId(0),
    start: 0,
    end: 0,
    expansion: 0,
};

impl<'d> Node<'d> {
    fn of(
        design: &'d Design,
        facts: &HardwareValueFacts,
        process: ProcessId,
        id: u32,
        values: &mut Numbering,
        signals: &mut Numbering,
    ) -> Option<Self> {
        let at = id as usize;
        let value = design.process_ir.values.get(at)?;
        let mut kind = match &value.kind {
            // What a debugger shows of the call, which a build that shares
            // bodies has none of.
            ProcessValueKind::InlineCall {
                operand,
                given,
                written,
                source,
            } => ProcessValueKind::InlineCall {
                operand: *operand,
                given: given.clone(),
                written: written.clone(),
                source: source.as_ref().map(|source| {
                    Box::new(ProcessValueInline {
                        name: source.name.clone(),
                        function: source.function,
                        call: NOWHERE,
                        result_span: NOWHERE,
                        result_layout: source.result_layout.clone(),
                        aggregate: None,
                        branches: Vec::new(),
                        parameters: Vec::new(),
                        locals: Vec::new(),
                    })
                }),
            },
            kind => kind.clone(),
        };
        remap_process_value_dependencies(&mut kind, |value| ProcessValueId(values.of(value.0)));
        let mut leaves = Vec::new();
        let mut apart = Vec::new();
        match &mut kind {
            ProcessValueKind::Signal { signals: ids, .. } => {
                if ids.len() > 1 {
                    leaves = paths_from_common(design, ids)?;
                    // An element of an array is found by the first one's id
                    // where they follow each other, or else in a table of them
                    // (`element_operand`): the same way in all of them.
                    let array = (design.process_ir.value_layouts.get(at))
                        .and_then(|layout| Some(&layout.as_ref()?.kind))
                        .is_none_or(|kind| matches!(kind, LayoutKind::Array { .. }));
                    if consecutive(ids) {
                        leaves.push("consecutive");
                    } else if array && siox::ir::elements_alike(design, ids) {
                        apart.clone_from(ids);
                    }
                }
                for id in ids {
                    id.0 = signals.of(id.0);
                }
            }
            ProcessValueKind::Local { process: owner, .. } => {
                if *owner != process {
                    return None;
                }
                owner.0 = 0;
            }
            ProcessValueKind::Given(index) => *index = 0,
            _ => {}
        }
        let is = |facts: &[bool]| facts.get(at).copied().unwrap_or(false);
        Some(Self {
            reported: may_report(&kind).then_some(value.span),
            kind,
            ty: value.ty.as_ref(),
            width: value.bit_width,
            layout: (design.process_ir.value_layouts.get(at))
                .and_then(|layout| Some(&layout.as_ref()?.kind)),
            facts: [
                is(&facts.supported.values),
                is(&facts.supported.meta_free),
                is(&facts.activity_sensitive),
            ],
            leaves,
            apart,
        })
    }
}

/// Whether code for a value of this kind may report a failure at the value's
/// own place. All but those that plainly cannot do.
fn may_report(kind: &ProcessValueKind) -> bool {
    use ProcessBinaryOp as Op;
    match kind {
        ProcessValueKind::Number(_)
        | ProcessValueKind::Given(_)
        | ProcessValueKind::Suffixed { .. }
        | ProcessValueKind::BitString { .. }
        | ProcessValueKind::Char(_)
        | ProcessValueKind::String(_)
        | ProcessValueKind::Local { .. }
        | ProcessValueKind::Storage(_)
        | ProcessValueKind::StorageState { .. }
        | ProcessValueKind::Signal { .. }
        | ProcessValueKind::Definition(_)
        | ProcessValueKind::Default
        | ProcessValueKind::Field { .. }
        | ProcessValueKind::BitSlice { .. }
        | ProcessValueKind::PackedSlice { .. }
        | ProcessValueKind::RawResize { .. }
        | ProcessValueKind::InlineCall { .. }
        | ProcessValueKind::Select { .. }
        | ProcessValueKind::MetaCompare { .. }
        | ProcessValueKind::Concat(_)
        | ProcessValueKind::Array(_)
        // One that is checked has its place in itself.
        | ProcessValueKind::CheckedIndex { .. } => false,
        ProcessValueKind::Binary { operation, .. } => {
            !matches!(operation, Op::And | Op::Or | Op::Xor | Op::Eq | Op::Ne)
        }
        _ => true,
    }
}

/// The path of each of `signals` from the last `.` or `[` they share.
fn paths_from_common<'d>(design: &'d Design, signals: &[SignalId]) -> Option<Vec<&'d str>> {
    let paths = (signals.iter())
        .map(|signal| Some(design.signals.get(signal.0 as usize)?.path.as_str()))
        .collect::<Option<Vec<_>>>()?;
    let first = paths[0];
    let shared = paths.iter().fold(first.len(), |shared, path| {
        (first.bytes().zip(path.bytes()).take(shared))
            .take_while(|(left, right)| left == right)
            .count()
    });
    let start = (first.as_bytes()[..shared].iter())
        .rposition(|byte| matches!(byte, b'.' | b'['))
        .unwrap_or(0);
    Some(paths.iter().map(|path| &path[start..]).collect())
}

impl<'d> SignalForm<'d> {
    fn of(design: &'d Design, id: u32, signals: &mut Numbering) -> Option<Self> {
        let signal = design.signals.get(id as usize)?;
        Some(Self {
            width: design.signal_width(SignalId(id)),
            kind: [signal.real, signal.integer, signal.char],
            range: signal.range,
            enum_type: signal.enum_type.as_deref(),
            layout: (design.source_layouts.get(&signal.path)).map(|layout| &layout.kind),
            companion: (design.meta_of.get(&id)).map(|&companion| signals.of(companion)),
        })
    }
}
