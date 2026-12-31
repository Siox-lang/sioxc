//! The entries of the groups ([`siox::ir::groups`]) as the scheduler has them.
//!
//! Groups whose sources are written by processes that wake on the same are
//! ready in the same delta cycles, as the logic behind the registers of a clock
//! is. They are one process of the scheduler, a *bundle*, which runs those of
//! its groups that have a source that changed. None of them reads what another
//! of the same bundle writes.
//!
//! Bundles that do the same with other signals, as those of the instances of an
//! entity do, share one entry. It is called with a list of its own: for each
//! group what its members are given, the signals they write and its sources.

use std::collections::{BTreeSet, HashSet};

use siox::elab::InstanceId;
use siox::ir::groups::Group;

use super::*;

/// How many groups a bundle has at most.
const MOST: usize = 64;

/// Groups that the scheduler knows as one process.
pub(super) struct Bundle {
    pub root: InstanceId,
    /// Places in [`Design::run_as_one`].
    pub groups: Vec<usize>,
    /// What wakes it: the sources of its groups, with their companions.
    pub sources: Vec<u32>,
}

/// One entry, to be written once the signals have their places.
pub(in crate::llvm) struct BundleEntry<'ctx> {
    pub function: FunctionValue<'ctx>,
    /// The groups of a bundle it runs, those alike beside each other as one,
    /// with how many there are. The other bundles are as this one.
    pub runs: Vec<(GroupBody<'ctx>, u32)>,
}

/// What an entry does for one group.
pub(in crate::llvm) struct GroupBody<'ctx> {
    /// A group it is of; the others are as this one.
    pub group: usize,
    pub members: Vec<GroupMember<'ctx>>,
    /// The number of its sources, companions included.
    pub sources: u32,
}

/// What an entry does for one member.
pub(in crate::llvm) struct GroupMember<'ctx> {
    /// What it calls.
    pub entry: PointerValue<'ctx>,
    /// The signals it writes, and whether a connection carries each on.
    pub writes: Vec<(SignalId, bool)>,
}

/// What a process wakes on: a signal, a storage, or as it waits itself alone.
type Cause = (u8, u32);

/// The bundles of `design`, each after those that write what it reads.
pub(super) fn bundles(design: &Design) -> Vec<Bundle> {
    let groups = &design.run_as_one;
    let companions = companions(design);
    // What the processes that write each signal wake on; one that waits, or
    // wakes on nothing, stands for itself.
    let mut writers: HashMap<u32, BTreeSet<Cause>> = HashMap::new();
    let sources: HashSet<u32> = (groups.iter())
        .flat_map(|group| group.sources.iter().copied())
        .collect();
    for process in &design.process_ir.processes {
        let causes: Vec<Cause> = match &process.activation {
            ProcessActivation::Reactive { sensitivity } if !sensitivity.is_empty() => (sensitivity
                .iter())
            .map(|source| match source {
                ProcessSensitivity::Signal(signal) => (0, design.stored(*signal).0),
                ProcessSensitivity::Storage(storage) => (1, storage.0),
            })
            .collect(),
            _ => vec![(2, process.id.0)],
        };
        for signal in design.written_signals(process) {
            if sources.contains(&signal) {
                (writers.entry(signal).or_default()).extend(causes.iter().copied());
            }
        }
    }
    // How many groups one after the other lead to each.
    let mut level: HashMap<u32, usize> = HashMap::new();
    let mut open: HashMap<(InstanceId, usize, BTreeSet<Cause>), usize> = HashMap::new();
    let mut bundles: Vec<(usize, Bundle)> = Vec::new();
    let processes = &design.process_ir.processes;
    for (number, group) in groups.iter().enumerate() {
        let members = || (group.members.iter()).map(|member| &processes[member.0 as usize]);
        let behind = members()
            .filter_map(|process| match &process.activation {
                ProcessActivation::Reactive { sensitivity } => Some(sensitivity),
                _ => None,
            })
            .flatten()
            .filter_map(|source| match source {
                ProcessSensitivity::Signal(signal) => level.get(&design.stored(*signal).0),
                ProcessSensitivity::Storage(_) => None,
            })
            .max()
            .map_or(0, |level| level + 1);
        let written: Vec<_> = members()
            .flat_map(|process| design.written_signals(process))
            .collect();
        level.extend(written.into_iter().map(|signal| (signal, behind)));
        let causes: BTreeSet<_> = (group.sources.iter())
            .filter_map(|source| writers.get(source))
            .flatten()
            .copied()
            .collect();
        let key = (group.root, behind, causes);
        let at = match open.get(&key) {
            Some(&at) if bundles[at].1.groups.len() < MOST => at,
            _ => {
                open.insert(key, bundles.len());
                bundles.push((
                    behind,
                    Bundle {
                        root: group.root,
                        groups: Vec::new(),
                        sources: Vec::new(),
                    },
                ));
                bundles.len() - 1
            }
        };
        let bundle = &mut bundles[at].1;
        bundle.groups.push(number);
        bundle.sources.extend(woken_by(group, &companions));
    }
    bundles.sort_by_key(|(level, _)| *level);
    (bundles.into_iter())
        .map(|(_, mut bundle)| {
            bundle.sources.sort_unstable();
            bundle.sources.dedup();
            bundle
        })
        .collect()
}

/// The companions of each signal: one may change alone.
fn companions(design: &Design) -> HashMap<u32, Vec<u32>> {
    let mut companions: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&signal, &companion) in &design.meta_of {
        let [signal, companion] = [signal, companion].map(|id| design.stored(SignalId(id)).0);
        companions.entry(signal).or_default().push(companion);
    }
    companions
}

/// The sources of `group` with their companions.
fn woken_by(group: &Group, companions: &HashMap<u32, Vec<u32>>) -> BTreeSet<u32> {
    let own = |source: &u32| companions.get(source).into_iter().flatten().copied();
    (group.sources.iter())
        .flat_map(|source| std::iter::once(*source).chain(own(source)))
        .collect()
}

/// Declare the entry of each of `bundles` and add it to `entries`.
pub(super) fn bundle_entries<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    facts: &HardwareValueFacts,
    bundles: &[Bundle],
    entries: &mut together::Entries<'ctx>,
) -> Vec<BundleEntry<'ctx>> {
    let processes = &design.process_ir.processes;
    // What the wiring carries on.
    let mut carried: HashSet<u32> = HashSet::new();
    for id in facts.wiring.all() {
        if let ProcessActivation::Reactive { sensitivity } = &processes[id.0 as usize].activation {
            carried.extend(sensitivity.iter().filter_map(|read| match read {
                ProcessSensitivity::Signal(signal) => Some(design.stored(*signal).0),
                ProcessSensitivity::Storage(_) => None,
            }));
        }
    }
    let companions = companions(design);
    let pointer = context.ptr_type(AddressSpace::default());
    let word = context.i32_type();
    let list = |name: String, values: inkwell::values::ArrayValue<'ctx>| {
        let global = module.add_global(values.get_type(), None, &name);
        global.set_initializer(&values);
        global.set_constant(true);
        global.set_linkage(Linkage::Internal);
        global.as_pointer_value()
    };
    let words = |values: &mut dyn Iterator<Item = u32>| {
        let values: Vec<_> = values
            .map(|value| word.const_int(value.into(), false))
            .collect();
        word.const_array(&values)
    };
    let mut written: Vec<BundleEntry> = Vec::new();
    let mut known = HashMap::new();
    for (number, bundle) in bundles.iter().enumerate() {
        // Those that are alike beside each other, to be one loop.
        let mut alike: Vec<(GroupBody, Vec<PointerValue>)> = Vec::new();
        let mut shapes = HashMap::new();
        for &at in &bundle.groups {
            let group = &design.run_as_one[at];
            let members = members(design, group, &carried, entries);
            let sources = woken_by(group, &companions);
            let shape: Vec<_> = (members.iter())
                .map(|member| {
                    let writes = (member.writes.iter())
                        .map(|&(signal, carried)| (design.signal_width(signal), carried))
                        .collect::<Vec<_>>();
                    (member.entry, writes)
                })
                .collect();
            let mut given: Vec<_> = (group.members.iter())
                .map(|member| entries[member.0 as usize].1)
                .collect();
            let mut signals = members.iter().flat_map(|member| &member.writes);
            given.push(list(
                format!("sx.group.signals.{at}"),
                words(&mut signals.by_ref().map(|(signal, _)| signal.0)),
            ));
            given.push(list(
                format!("sx.group.sources.{at}"),
                words(&mut sources.iter().copied()),
            ));
            let given = list(format!("sx.group.given.{at}"), pointer.const_array(&given));
            let sources = sources.len() as u32;
            let run = *shapes.entry((shape, sources)).or_insert(alike.len());
            if run == alike.len() {
                let body = GroupBody {
                    group: at,
                    members,
                    sources,
                };
                alike.push((body, Vec::new()));
            }
            alike[run].1.push(given);
        }
        let given: Vec<_> = alike.iter().flat_map(|(_, given)| given).copied().collect();
        let given = list(
            format!("sx.bundle.given.{number}"),
            pointer.const_array(&given),
        );
        let mut shape: Vec<_> = (shapes.into_iter())
            .map(|(shape, run)| (run, shape, alike[run].1.len()))
            .collect();
        shape.sort_by_key(|(run, ..)| *run);
        let function = *known.entry(shape).or_insert_with(|| {
            let function = module.add_function(
                &format!("sx.process.group.{number}"),
                shared::entry_type(context),
                Some(Linkage::Internal),
            );
            let runs = (alike.into_iter())
                .map(|(body, given)| (body, given.len() as u32))
                .collect();
            written.push(BundleEntry { function, runs });
            function
        });
        entries.push((function.as_global_value().as_pointer_value(), given));
    }
    written
}

fn members<'ctx>(
    design: &Design,
    group: &Group,
    carried: &HashSet<u32>,
    entries: &together::Entries<'ctx>,
) -> Vec<GroupMember<'ctx>> {
    (group.members.iter())
        .map(|member| GroupMember {
            entry: entries[member.0 as usize].0,
            writes: (design.written_signals(&design.process_ir.processes[member.0 as usize]))
                .into_iter()
                .map(|signal| (SignalId(signal), carried.contains(&signal)))
                .collect(),
        })
        .collect()
}
