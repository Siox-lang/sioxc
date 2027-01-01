//! Canonical scheduled-process control flow, values, and test descriptors.

use std::collections::HashSet;

use crate::resolve::DefId;

use super::{
    BinOp, LayoutDirection, LayoutKind, LookupTableId, ScalarDomain, SignalId, SourceLayout,
};
#[cfg(test)]
use super::{Expr, UnOp};
/// Index of a [`ProcessCfg`] in [`ProcessIr::processes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessId(pub u32);

/// Index of a [`ProcessBlock`] within its owning [`ProcessCfg`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessBlockId(pub u32);

/// Index of a [`ProcessLocal`] within its owning [`ProcessCfg`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessLocalId(pub u32);

/// Index of persistent testbench-owned storage in [`ProcessIr::storages`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessStorageId(pub u32);

/// Index of a [`ProcessFunction`] in [`ProcessIr::functions`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessFunctionId(pub u32);

/// Index of a [`ProcessValue`] in [`ProcessIr`]'s operand arena. CFG nodes
/// carry these rather than embedding operands, so an operand is stored once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessValueId(pub u32);

/// The canonical control-flow product owned by an elaborated
/// [`Design`](super::Design).
///
/// Source hardware and typed procedural/test CFGs lower directly under
/// `ir::lower`, and so do connections and resolved signals. The representation
/// and its invariants live here so no backend needs a second process product.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessIr {
    /// Every process control-flow graph, indexed by [`ProcessId`].
    pub processes: Vec<ProcessCfg>,
    /// Discovered `#[test]` entities and the processes each one runs.
    pub tests: Vec<ProcessTest>,
    /// Persistent values owned by test entities. These are distinct from
    /// hardware signals and from lexical process locals.
    pub storages: Vec<ProcessStorage>,
    /// Arena-owned process operands. CFG nodes carry only stable IDs, so
    /// cloning a block or edge never clones frontend type/text payloads.
    pub values: Vec<ProcessValue>,
    /// Recursive source layout retained for arena values that have an
    /// aggregate representation independent of a storage/local declaration.
    ///
    /// Transitional hand-built fixtures may leave this empty. Production
    /// lowering keeps it index-aligned with [`Self::values`].
    pub value_layouts: Vec<Option<SourceLayout>>,
    /// Shared value-function bodies, which [`Self::calls`] may call instead
    /// of evaluating the copy expanded at each call site.
    pub functions: Vec<ProcessFunction>,
    /// Values that are also a call of a shared function.
    pub calls: Vec<ProcessCall>,
    /// What the spans of `#[track_caller]` code stand for.
    pub tracked: TrackedSpans,
}

/// Where a `#[track_caller]` function was called: its failures are reported
/// there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Caller {
    /// At this place, which is in no such function itself.
    At(crate::diag::Span),
    /// Where each call says: the code is a body that calls share.
    Given,
}

/// The spans of `#[track_caller]` code. One keeps its place in the source, for
/// a debugger, and its [`expansion`](crate::diag::Span::expansion) numbers an
/// entry here, which has the caller and the expansion it stands for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackedSpans {
    entries: Vec<(Caller, u32)>,
    numbers: std::collections::HashMap<(Caller, u32), u32>,
}

impl TrackedSpans {
    /// Whether nothing is tracked.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn entry(&self, span: crate::diag::Span) -> Option<(Caller, u32)> {
        let number = span.expansion & !crate::diag::Span::TRACKED;
        (span.expansion != number).then(|| self.entries[number as usize])
    }

    /// `span`, in code whose failures are `caller`'s. One that is tracked
    /// already stays as it is.
    pub(crate) fn track(&mut self, span: crate::diag::Span, caller: Caller) -> crate::diag::Span {
        if self.entry(span).is_some() {
            return span;
        }
        let entry = (caller, span.expansion);
        let entries = &mut self.entries;
        let number = *self.numbers.entry(entry).or_insert_with(|| {
            entries.push(entry);
            entries.len() as u32 - 1
        });
        crate::diag::Span {
            expansion: number | crate::diag::Span::TRACKED,
            ..span
        }
    }

    /// The caller a failure at `span` is reported at, in tracked code.
    pub fn caller(&self, span: crate::diag::Span) -> Option<Caller> {
        self.entry(span).map(|(caller, _)| caller)
    }

    /// `span` as the source has it.
    pub fn written(&self, span: crate::diag::Span) -> crate::diag::Span {
        crate::diag::Span {
            expansion: self.entry(span).map_or(span.expansion, |(_, own)| own),
            ..span
        }
    }

    /// Where a failure at `span` is reported. `None` where each call of the
    /// code around it says that.
    pub fn reported(&self, span: crate::diag::Span) -> Option<crate::diag::Span> {
        match self.caller(span) {
            None => Some(span),
            Some(Caller::At(caller)) => Some(caller),
            Some(Caller::Given) => None,
        }
    }

    /// `span` of a shared body, put in place of a call by `caller`.
    #[cfg(feature = "llvm")]
    pub(crate) fn placed(
        &mut self,
        span: crate::diag::Span,
        caller: Option<Caller>,
    ) -> crate::diag::Span {
        match (self.caller(span), caller) {
            (Some(Caller::Given), Some(caller)) => self.track(self.written(span), caller),
            _ => span,
        }
    }
}

/// `value`, an inlined function body, is also `function(arguments)`. The
/// expanded value defines the meaning; the native backend may make the call
/// instead wherever the two are interchangeable, as a
/// [`ProcessValueKind::SharedCall`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessCall {
    /// The expanded result at the call site.
    pub value: ProcessValueId,
    /// The shared body.
    pub function: ProcessFunctionId,
    /// Arguments in [`ProcessFunction::parameters`] order.
    pub arguments: Vec<ProcessValueId>,
    /// Where a [tracked](ProcessFunction::tracked) function is called.
    pub caller: Option<Caller>,
}

/// How the native backend runs the calls it can make or run in place. What a
/// design does never depends on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Calls {
    /// By how often each function is called.
    #[default]
    Chosen,
    /// Run every function in place that can be.
    InPlace,
    /// Call every function that can be.
    Called,
}

/// One shared copy of a pure value function, specialized for one set of
/// argument types: an arena graph from its [`ProcessValueKind::Parameter`]
/// leaves to its result. Only the simulation calls it; its meaning is the
/// inlined value of each [`ProcessCall`] naming it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessFunction {
    /// This function's id.
    pub id: ProcessFunctionId,
    /// Source function name, for the emitted symbol.
    pub name: String,
    /// The source declaration.
    pub span: crate::diag::Span,
    /// One `Parameter` value per argument, in call order (receiver first).
    pub parameters: Vec<ProcessValueId>,
    /// The body's result.
    pub result: ProcessValueId,
    /// Whether the source asks for calls of it (`#[inline(never)]`).
    pub never_inline: bool,
    /// Whether it calls itself. Known once the calls are chosen.
    pub recursive: bool,
    /// Whether running it may fail (`a / b`). Known once the calls are chosen.
    pub fails: bool,
    /// Whether it reads its vectors as numbers alone (`integer(v)`), so that
    /// one with a metavalue, whose number is 0, is passed as 0. Known once the
    /// calls are chosen.
    pub numbers: bool,
    /// Whether its failures are reported where it is called
    /// (`#[track_caller]`).
    pub tracked: bool,
}

/// Persistent state declared in a test entity implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessStorage {
    /// This storage object's arena id.
    pub id: ProcessStorageId,
    /// Test root owning the value.
    pub owner: crate::elab::InstanceId,
    /// Source name within that root.
    pub name: String,
    /// Resolved declaration identity, when resolution succeeded.
    pub source: Option<DefId>,
    /// Declaration extent.
    pub span: crate::diag::Span,
    /// Checked value type, when one was inferred.
    pub ty: Option<crate::types::Ty>,
    /// Concrete recursive storage shape retained by digital lowering.
    pub layout: Option<SourceLayout>,
    /// Initial value. When its owner has an Initialization CFG this retains
    /// source/type metadata; the CFG performs the actual source-ordered write.
    pub initializer: Option<ProcessValueId>,
    /// DUT signal leaves connected to this storage object.
    pub bindings: Vec<ProcessStorageBinding>,
}

impl ProcessStorage {
    /// Whether this is a variable, read as it was last written: a `static let`
    /// of a function or process (`<static:..>`), as a shared variable of VHDL,
    /// and what holds a list or a text of the run time, whose elements change
    /// in place. Any other is a `let` of a test and a signal.
    pub fn is_variable(&self) -> bool {
        fn holds_handle(layout: &SourceLayout) -> bool {
            match &layout.kind {
                LayoutKind::Array { range, element } => range.is_none() || holds_handle(element),
                LayoutKind::Struct { fields, .. } => {
                    fields.iter().any(|field| holds_handle(&field.layout))
                }
                _ => false,
            }
        }
        self.name.starts_with('<') || self.layout.as_ref().is_some_and(holds_handle)
    }
}

/// One flattened DUT signal connected to persistent testbench storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessStorageBinding {
    /// Field/index suffix relative to [`ProcessStorage::name`], empty for a
    /// scalar or packed value.
    pub projection: String,
    /// Connected DUT signal leaf.
    pub signal: SignalId,
    /// Direction at the DUT port endpoint. `In` means storage drives the
    /// signal; `Out` means the signal is observed through storage.
    pub direction: LayoutDirection,
}

/// Runtime test registration metadata. The behavior remains ordinary process
/// CFGs referenced by `processes`; the `test` attribute does not create a
/// different executable representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessTest {
    /// The `#[test]` entity declaration.
    pub entity: DefId,
    /// The elaborated root instance this test runs.
    pub root: crate::elab::InstanceId,
    /// Module-qualified name, used to select and report the test.
    pub qualified_name: String,
    /// The entity declaration site, for selection diagnostics.
    pub span: crate::diag::Span,
    /// `#[should_fail]` and `#[ignore]`, for the runner.
    pub directives: crate::resolve::TestDirectives,
    /// Stimulus, clocks, and nested DUT hardware processes the test runs.
    pub processes: Vec<ProcessId>,
}

/// One process as a control-flow graph.
///
/// ```mermaid
/// flowchart TD
///     entry["entry block"] --> i["instructions:<br/>Declare / Assign / Runtime"]
///     i --> t{"terminator"}
///     t -->|Goto| b2["another block"]
///     t -->|Branch| b3["then / else"]
///     t -->|Match| b4["one block per arm"]
///     t -->|For| b5["body, then exit"]
///     t -->|Suspend| b6["resume block,<br/>once await is ready"]
///     t -->|Return / Stop / Finish| done["process ends"]
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessCfg {
    /// This process's own id.
    pub id: ProcessId,
    /// Elaboration-tree root this process participates in. A test descriptor
    /// uses this to select both stimulus and nested DUT processes.
    pub root: crate::elab::InstanceId,
    /// The instance whose body declared it.
    pub owner: crate::elab::InstanceId,
    /// Optional instance-qualified source label.
    pub label: Option<String>,
    /// The `process` block's source extent.
    pub span: crate::diag::Span,
    /// When the process runs.
    pub activation: ProcessActivation,
    /// Whether the process is one of the source or the wiring between them.
    pub region: ProcessRegion,
    /// The block execution starts in.
    pub entry: ProcessBlockId,
    /// Locals owned by this process, indexed by [`ProcessLocalId`].
    pub locals: Vec<ProcessLocal>,
    /// Source call instances, independent of lexical spans shared by repeated
    /// inlines. This is metadata, not a runtime call stack.
    pub inline_calls: Vec<ProcessInlineCall>,
    /// The control-flow graph's blocks, indexed by [`ProcessBlockId`].
    pub blocks: Vec<ProcessBlock>,
}

impl ProcessCfg {
    /// Innermost source call owning a CFG block. Calls are parent-first;
    /// nested calls therefore override their enclosing allocation ranges.
    pub fn block_inline_call(&self, block: ProcessBlockId) -> Option<u32> {
        // ponytail: linear metadata lookup; index block ownership if profiling
        // finds debug builds with many call instances dominated by this scan.
        self.inline_calls
            .iter()
            .enumerate()
            .rev()
            .find_map(|(id, call)| {
                call.blocks
                    .iter()
                    .any(|range| range.contains(&block.0))
                    .then_some(id as u32)
            })
    }

    /// Distinguish equal-spelled/equal-span locals at separate inline sites.
    pub fn local_inline_call(&self, local: ProcessLocalId) -> Option<u32> {
        self.inline_calls
            .iter()
            .enumerate()
            .rev()
            .find_map(|(id, call)| call.locals.contains(&local.0).then_some(id as u32))
    }

    /// Append one empty block and return its dense id.
    pub(crate) fn push_block(&mut self) -> ProcessBlockId {
        let id = ProcessBlockId(self.blocks.len() as u32);
        self.blocks.push(ProcessBlock::empty(id));
        id
    }
}

/// One source function expanded into a process CFG. Allocation ranges retain
/// identity without attaching a second source payload to every instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInlineCall {
    /// Enclosing call in this process, absent for a direct process call.
    pub parent: Option<u32>,
    /// Resolver-qualified source function name.
    pub name: String,
    /// Callee definition extent.
    pub function: crate::diag::Span,
    /// Caller expression/statement extent.
    pub call: crate::diag::Span,
    /// Where a `#[track_caller]` function's failures are reported.
    pub caller: Option<Caller>,
    /// Captured formal bindings, in signature order, including `self`.
    pub parameters: Vec<ProcessInlineParameter>,
    /// Caller-owned return frame for a value-producing CFG call.
    pub result: Option<ProcessValueId>,
    /// Callee-owned CFG allocation ranges. Normalization can append ranges.
    pub blocks: Vec<std::ops::Range<u32>>,
    /// Callee-local allocation range, including nested calls.
    pub locals: std::ops::Range<u32>,
}

/// A source parameter aliases this already-captured operand. Debug metadata
/// must neither reevaluate its argument expression nor change place semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInlineParameter {
    /// Source spelling; receivers use `self`.
    pub name: String,
    /// Signature declaration extent.
    pub span: crate::diag::Span,
    /// Actual captured operand in the canonical arena.
    pub value: ProcessValueId,
}

/// When a process runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessActivation {
    /// Runs once during reset initialization, before reactive bootstrap and
    /// ordinary time-zero entries. Resumes use the same scheduler as processes.
    Initialization,
    /// Starts once at time zero and subsequently only through explicit resume
    /// edges such as [`ProcessTerminator::Suspend`].
    TimeZero,
    /// Runs when a member of the sensitivity set changes. Clock processes are
    /// represented this way rather than entering a separate lowering path.
    /// Reactive processes also receive their initial activation at time zero.
    Reactive {
        /// Storage objects or signals whose change wakes the process.
        sensitivity: Vec<ProcessSensitivity>,
    },
    /// Never by the scheduler: this is the body of a function, which each
    /// [`ProcessValueKind::BodyCall`] of it runs to its `return`.
    Called {
        /// The locals a call gives their values, in signature order.
        parameters: Vec<ProcessLocalId>,
        /// The local whose value its `return` gives.
        result: ProcessLocalId,
        /// Whether its failures are reported where it is called
        /// (`#[track_caller]`).
        tracked: bool,
    },
}

/// What a process is of the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessRegion {
    /// Behavior: a process, a concurrent statement, a computed connection.
    Procedural,
    /// What VHDL has in a net rather than in a process: a port that is
    /// connected to a signal, a part of one or a conversion of it, or the
    /// resolution of several drivers. It takes no delta cycle.
    Wiring,
}

/// The blocks `terminator` may go to.
pub(crate) fn successors(terminator: &ProcessTerminator) -> Vec<ProcessBlockId> {
    match terminator {
        ProcessTerminator::Goto(next) => vec![*next],
        ProcessTerminator::Branch {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        ProcessTerminator::Match { arms, fallback, .. } => {
            arms.iter().map(|arm| arm.block).chain(*fallback).collect()
        }
        ProcessTerminator::For { body, exit, .. } => vec![*body, *exit],
        ProcessTerminator::Suspend {
            operation, resume, ..
        } => std::iter::once(*resume)
            .chain(operation.timeout())
            .collect(),
        ProcessTerminator::Return { .. }
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => Vec::new(),
    }
}

/// One value whose committed change activates a reactive process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcessSensitivity {
    /// A hardware signal.
    Signal(SignalId),
    /// Persistent testbench storage, including clock-generator state.
    Storage(ProcessStorageId),
}

/// A binding owned by one process. Locals are not signals: they are private
/// to the process and update immediately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessLocal {
    /// This local's own id within the owning process.
    pub id: ProcessLocalId,
    /// The name as written. Equal spellings in nested scopes stay distinct
    /// locals; see `source`.
    pub name: String,
    /// Resolved source declaration used only to preserve lexical identity
    /// while the source-process lowerer classifies writes. Equal spellings in
    /// nested scopes remain different locals. Other frontends may leave it
    /// absent once they provide structured places directly.
    pub source: Option<DefId>,
    /// The declaration site.
    pub span: crate::diag::Span,
    /// Lexical statement extent in the declaring source block, for debugger
    /// visibility and shadowing. Synthetic/transitional locals may omit it.
    pub scope: Option<crate::diag::Span>,
    /// Transitional frontend type retained until expression lowering produces
    /// only concrete IR value/layout IDs.
    pub ty: Option<crate::types::Ty>,
    /// The local's source layout, when one was derived.
    pub layout: Option<SourceLayout>,
    /// A vector of a logic enum to which only known elements are ever
    /// written ([`super::known_locals`]): it holds no codes, so it has no
    /// companion.
    pub known: bool,
    /// The numbers an `integer` local holds, where that is less than 64 bits:
    /// the counter of a loop over a known range ([`super::overflow`]).
    pub range: Option<(i64, i64)>,
}

/// One basic block: a straight-line instruction run ending in exactly one
/// terminator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessBlock {
    /// This block's own id within the owning process.
    pub id: ProcessBlockId,
    /// Instructions executed in order.
    pub instructions: Vec<ProcessInstruction>,
    /// How control leaves the block.
    pub terminator: ProcessTerminator,
}

impl ProcessBlock {
    /// Construct an open lowering block whose default terminator returns.
    pub(crate) fn empty(id: ProcessBlockId) -> Self {
        Self {
            id,
            instructions: Vec::new(),
            terminator: ProcessTerminator::Return {
                value: None,
                span: None,
            },
        }
    }
}

/// A non-branching action inside a [`ProcessBlock`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessInstruction {
    /// Bring a local into scope, optionally initializing it.
    Declare {
        /// The local being declared.
        local: ProcessLocalId,
        /// Its initial value, if written.
        initializer: Option<ProcessValueId>,
        /// The `let` statement's extent.
        span: crate::diag::Span,
    },
    /// Write a value to a place.
    ///
    /// Assignment evaluation is transactional: the complete right-hand value
    /// and every index embedded in `target` are read from the pre-write state
    /// before any destination root is mutated or staged. Composite targets are
    /// then merged into their packed roots and published according to
    /// `semantics`. Backends must not interleave operand evaluation with leaf
    /// writes.
    Assign {
        /// Whether the write is immediate or staged to the next delta.
        semantics: ProcessAssignment,
        /// Compatibility driver identity when this write was imported from
        /// the normalized hardware scheduler. Writes from one source context
        /// override in order; writes from different contexts resolve. New
        /// source-first lowering may use the owning [`ProcessId`] directly
        /// and leave this migration field absent.
        driver_context: Option<u32>,
        /// The place written.
        target: ProcessValueId,
        /// The value written.
        value: ProcessValueId,
        /// The assignment's extent.
        span: crate::diag::Span,
    },
    /// Queue a signal write for a later simulation time. Delayed writes are a
    /// scheduler operation rather than a flavour of immediate assignment, so
    /// native lowering never has to infer scheduling from an optional field.
    Schedule {
        /// Compatibility driver identity, with the same meaning as on
        /// [`ProcessInstruction::Assign`]. Testbench storage clocks have none.
        driver_context: Option<u32>,
        /// The signal place written when the delay expires.
        target: ProcessValueId,
        /// The value captured for the future write.
        value: ProcessValueId,
        /// Simulation delay from the current time.
        delay: ProcessValueId,
        /// The assignment's extent.
        span: crate::diag::Span,
    },
    /// Call into the simulation runtime.
    Runtime {
        /// Which runtime operation.
        operation: ProcessRuntimeOp,
        /// Its arguments.
        arguments: Vec<ProcessValueId>,
        /// Frontend-normalized message formatting. Text and display kinds are
        /// explicit so a backend never has to parse source format syntax or
        /// reconstruct presentation semantics from an AST.
        format: Option<Vec<ProcessFormatPart>>,
        /// The call site.
        span: crate::diag::Span,
    },
}

impl ProcessInstruction {
    /// Its extent in the source.
    pub(crate) fn span_mut(&mut self) -> &mut crate::diag::Span {
        match self {
            Self::Declare { span, .. }
            | Self::Assign { span, .. }
            | Self::Schedule { span, .. }
            | Self::Runtime { span, .. } => span,
        }
    }
}

/// Whether a write lands immediately or is staged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessAssignment {
    /// Process-local variables update immediately and are visible to the next
    /// instruction in the same process step.
    ImmediateLocal,
    /// Persistent testbench storage updates immediately for following source
    /// statements. Writes to connected DUT inputs are staged for the process
    /// step's commit boundary.
    ImmediateStorage,
    /// Signals stage a driver write for end-of-step resolution/commit.
    StagedSignal,
    /// A concatenated destination. Each leaf keeps its own
    /// local/storage/signal timing while the right-hand value is evaluated
    /// once before any write is applied.
    PerPlace,
}

/// A call into the simulation runtime rather than into the design.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessRuntimeOp {
    /// `assert!` — fail the test and stop when the condition does not hold.
    Assert,
    /// Report a warning without failing.
    Warn,
    /// `print!` — write to the test binary's output.
    Print,
    /// Replace the deterministic simulation random-generator state.
    Seed,
    /// Call a named function that lowering did not inline.
    Call(String),
}

/// A value returned by a design-independent simulation host service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcessHostValueOp {
    /// One raw deterministic 64-bit random word.
    Random,
    /// One deterministic integer in an inclusive, order-independent range.
    RandomRange,
    /// One deterministic IEEE-754 value in the half-open interval `0.0..1.0`.
    Uniform,
    /// Decode one UTF-8 file into a runtime-owned string and return its handle.
    ReadUtf8,
    /// Read a binary file into a runtime-owned array (`[T]`) and return its
    /// handle. Arguments: the path, and the bytes one element consumes.
    /// Length and indexing use the string services, which serve both.
    ReadArray,
    /// Decode UTF-8 directly into a fixed `[Char; N]` Process value.
    ReadUtf8Fixed,
    /// Read raw bytes into the exact-width Process value supplied by context.
    ReadBinary,
    /// Test whether a filesystem path exists without raising an I/O failure.
    FileExists,
    /// Return the element count of a runtime-owned string or array handle.
    StringLength,
    /// Read one element (a Unicode scalar, or an array element's bits) from a
    /// runtime-owned handle.
    StringIndex,
    /// Compare a runtime-owned string handle with a retained UTF-8 literal.
    StringEqualsUtf8,
    /// Compare two runtime-owned string handles by their text.
    StringEquals,
    /// Save one value of a recursive function's activation on the current
    /// process's runtime frame stack. Its result is zero.
    FramePush,
    /// Restore the value saved last on the current process's frame stack,
    /// at this value's width.
    FramePop,
    /// Restore a local saved by `FramePush` of it: its value and, when it has
    /// one, its X/Z companion plane, written straight into the local's state.
    /// The result is the restored value.
    FrameRestore,
    /// Write one element of a runtime array in place: the handle, the index
    /// and the element value. Its result is zero.
    ArrayStore,
    /// A runtime string made from a fixed `[Char; N]` value.
    StringFrom,
    /// A runtime array made from a fixed array value: the value, its element
    /// count and the element width in bits (element 0 in the low bits).
    ArrayFrom,
    /// A runtime array's own copy, for assignment: arrays are values. The
    /// handle, and how many levels of runtime arrays it holds (`[[integer]]`
    /// is one), which are copied too.
    ArrayCopy,
    /// Read a text file of a character enum's symbols (`read<[Logic]>`) into
    /// a runtime array of the codes they are stored as: the path, the symbols,
    /// and one code for each. Whitespace is skipped.
    ReadSymbols,
    /// Append one element to a runtime array (the handle, the value); the
    /// result is the array's handle, a new one when it was empty (zero).
    ArrayPush,
    /// Set a runtime array's length: the handle, the length and the words of
    /// an element. Added elements are zero; the result is the handle, a new one
    /// when it was empty (zero).
    ArrayResize,
    /// `xs[left..right]` of a runtime string or array, as a new one: the
    /// handle and the inclusive bounds, which are its labels.
    ArraySlice,
    /// A runtime string or array under other labels: the handle, the first
    /// label, 1 where they count down, and 1 for a handle nothing else holds.
    ArrayRelabel,
    /// A bound of a runtime array's labels: the handle, and 0 for its left, 1
    /// for its right, 2 for its low, 3 for its high one or 4 for whether they
    /// count up.
    ArrayBound,
    /// A runtime array after something was done with parts of its elements:
    /// the handle, which is the result, and a map of the parts. For each, the
    /// kind (0 an integer that must lie in a range, 1 an array to enter, 2 an
    /// array to copy and then enter), its first bit and width, the number of
    /// tags it depends on, for each of them its first bit, width and code, the
    /// range's bounds, and the length of the map of the array's own elements,
    /// which follows.
    ArrayWalk,
    /// A runtime array's text, `[a, b]`, as a runtime string: the handle,
    /// how each element reads (0 signed, 1 unsigned, 2 `real`, 3 `Char`, 4 a
    /// runtime string, 5 `Bool`), its width in bits, and 1 for `{:?}`.
    ArrayText,
}

/// One normalized piece of a runtime message.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessFormatPart {
    /// Literal text, with escaped braces already reduced.
    Text(String),
    /// A typed value rendered at this position.
    Value {
        /// Process value to render.
        value: ProcessValueId,
        /// Source-level presentation semantics.
        kind: ProcessDisplayKind,
        /// How a number is written: radix, scientific form, precision, sign
        /// and prefix. Padding is not here; [`Self::Open`] owns it.
        spec: crate::syntax::format::FormatSpec,
    },
    /// The start of one placeholder's output padded to `width`; everything up
    /// to the matching [`Self::Close`] is measured and padded as one piece,
    /// so a struct or a `Display` impl's output aligns as a whole.
    Open {
        /// Padding character.
        fill: char,
        /// Where the output sits within `width`.
        align: crate::syntax::format::FormatAlign,
        /// Minimum width in characters.
        width: u32,
        /// Pad a number with zeros after its sign and radix prefix.
        zero: bool,
    },
    /// The end of the innermost [`Self::Open`].
    Close,
}

/// How a Process value is presented by the simulation runtime.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessDisplayKind {
    /// Unsigned arbitrary-width decimal.
    Unsigned,
    /// Signed two's-complement arbitrary-width decimal.
    Signed,
    /// IEEE-754 `real` using the language's compact display form.
    Real,
    /// One Unicode scalar value.
    Character,
    /// A UTF-8 string value.
    String,
    /// An enum discriminant rendered through the retained symbol table.
    Enum(String),
    /// An enum discriminant rendered as its symbol without quotes: one
    /// element of a printed logic vector, `01XZ` rather than `'0''1'…`.
    Symbol(String),
}

/// One arm of a [`ProcessTerminator::Match`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessMatchArm {
    /// The pattern selecting this arm.
    pub pattern: ProcessPattern,
    /// The block entered when it matches.
    pub block: ProcessBlockId,
    /// The arm's extent.
    pub span: crate::diag::Span,
}

/// A match pattern, lowered to the shapes the CFG needs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessPattern {
    /// `_` — matches anything.
    Wildcard,
    /// A resolver-selected enum variant or other exact scalar value.
    Number(ProcessNumber),
    /// An enum variant or constant path. Valid programs carry its stable
    /// declaration identity; segments remain for diagnostics and intrinsic
    /// patterns that have no declaration.
    Path {
        /// Resolved declaration, when one exists.
        definition: Option<DefId>,
        /// Namespace segments as written.
        segments: Vec<String>,
    },
    /// A bit pattern, with don't-care positions preserved.
    BitPattern(String),
    /// A normalized bit pattern: only positions selected by `mask` must equal
    /// the corresponding positions in `value`.
    BitMask {
        /// Compared positions, least-significant word first.
        mask: Vec<u64>,
        /// Required bits, least-significant word first.
        value: Vec<u64>,
    },
    /// Alternatives, matching if any does.
    Or(Vec<ProcessPattern>),
    /// An inclusive numeric range.
    Range {
        /// Inclusive left bound.
        left: i64,
        /// Inclusive right bound.
        right: i64,
    },
    /// A character literal naming a variant of a char-valued enum.
    Char(char),
}

/// How control leaves a [`ProcessBlock`]. Every block ends in exactly one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessTerminator {
    /// Leave the process, optionally with a value.
    Return {
        /// The returned value, for a function-shaped body.
        value: Option<ProcessValueId>,
        /// The `return` statement's extent, when one was written.
        span: Option<crate::diag::Span>,
    },
    /// Continue unconditionally at another block.
    Goto(ProcessBlockId),
    /// Two-way branch.
    Branch {
        /// The tested condition.
        condition: ProcessValueId,
        /// Entered when the condition holds.
        then_block: ProcessBlockId,
        /// Entered otherwise.
        else_block: ProcessBlockId,
    },
    /// Multi-way branch on a pattern match.
    Match {
        /// The value being matched.
        scrutinee: ProcessValueId,
        /// The arms, tested in order.
        arms: Vec<ProcessMatchArm>,
        /// A non-exhaustive statement match continues through this block when
        /// no arm matches. Exhaustive matches have no fallback edge.
        fallback: Option<ProcessBlockId>,
        /// Whether the arms name every value of the scrutinee's type with no
        /// wildcard among them: only a value outside the type, as a
        /// metavalue is, takes the fallback then.
        covered: bool,
    },
    /// Iterate a range/array value. Entry chooses the first element or `exit`;
    /// a body back-edge to this block advances the iterator before choosing
    /// `body` again. `local` is assigned immediately on each iteration.
    For {
        /// The loop variable, assigned immediately each iteration.
        local: ProcessLocalId,
        /// The range being iterated.
        iterable: ProcessValueId,
        /// The loop body's entry block.
        body: ProcessBlockId,
        /// The block entered once iteration finishes.
        exit: ProcessBlockId,
        /// The `for` statement's extent.
        span: crate::diag::Span,
    },
    /// Suspend this process and continue at `resume` when the runtime operation
    /// becomes ready. `await` arguments keep their typed source identity until
    /// direct value lowering replaces [`ProcessValue`].
    Suspend {
        /// Which suspending operation.
        operation: ProcessSuspendOp,
        /// Its arguments, such as the delay for `await`.
        arguments: Vec<ProcessValueId>,
        /// The block to continue at once ready.
        resume: ProcessBlockId,
        /// The suspending statement's extent.
        span: crate::diag::Span,
    },
    /// End this process, leaving the rest of the simulation running.
    Stop {
        /// The statement's extent.
        span: crate::diag::Span,
    },
    /// End the whole simulation.
    Finish {
        /// The statement's extent.
        span: crate::diag::Span,
    },
}

impl ProcessSuspendOp {
    /// The block a timed-out `await <condition> for <time>` resumes at.
    pub fn timeout(self) -> Option<ProcessBlockId> {
        match self {
            Self::AwaitConditionFor { timeout } => Some(timeout),
            _ => None,
        }
    }
}

/// Which operation suspended a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessSuspendOp {
    /// `await <time>` — resume after the duration on the simulation timeline.
    AwaitTime,
    /// Suspend until simulation state changes. Condition and edge awaits lower
    /// their trigger to an ordinary branch around this scheduler primitive;
    /// an edge enters the suspension before its first trigger check.
    AwaitCondition,
    /// `await <condition> for <time>`: as [`Self::AwaitCondition`], and also
    /// resume at `timeout` once the delay in the suspension's one argument
    /// has passed. The runtime arms the timer at the first suspension and an
    /// [`Self::AwaitMet`] (the condition held) disarms it.
    AwaitConditionFor {
        /// Where the process resumes when the time runs out.
        timeout: ProcessBlockId,
    },
    /// Publish a foreground drive, settle reactive processes to a fixed
    /// point, then resume at the same simulation time.
    Settle,
    /// The condition of an `await` held: go on at `resume` in the same delta
    /// cycle, as a process of VHDL goes on after `wait until`. It ends the
    /// condition: what is read after it does not wake the wait.
    ///
    /// With `await <condition> for <time>` its argument is the timeout, and
    /// it disarms the await's timer. Only this disarms it, so a settle inside
    /// the condition (a helper writing a signal) leaves the timer armed. The
    /// timeout is checked for sign even when the condition held at once; a
    /// negative one fails the test, and only then does the process stop
    /// here.
    AwaitMet,
}

/// A typed process operand. Composite expressions refer to earlier arena
/// values by id, making the value graph backend-independent and cheap to walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessValue {
    /// The expression's source extent.
    pub span: crate::diag::Span,
    /// Its frontend type, where one was inferred.
    pub ty: Option<crate::types::Ty>,
    /// Concrete packed width when this value has a machine representation.
    /// This is authoritative for both scalar values and statically sized
    /// aggregates; [`ProcessIr::value_layouts`] describes aggregate shape and
    /// offsets but does not supply a missing Process-value width. Ranges and
    /// values with no packed representation leave it absent.
    pub bit_width: Option<u32>,
    /// Executable meaning of the value.
    pub kind: ProcessValueKind,
}

/// Non-executable source bindings retained by a value-shaped inline call.
/// A pruned binding has no value; inspection must not make it executable.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessValueBinding {
    /// Source spelling.
    pub name: String,
    /// Declaration extent.
    pub span: crate::diag::Span,
    /// Owning lexical extent; omitted for parameters or synthetic bindings.
    pub scope: Option<crate::diag::Span>,
    /// Declaration-owned inspection shape. Never changes the operand format.
    pub layout: Option<SourceLayout>,
    /// Existing value, when retained by ordinary reachability.
    pub value: Option<ProcessValueId>,
    /// Field-backed aggregate pieces; pruned leaves retain their source path.
    /// These are inspection metadata, never executable dependencies.
    pub fields: Vec<(String, Option<ProcessValueId>)>,
}

impl ProcessValueBinding {
    /// Retained inspection values, without promoting them to execution roots.
    pub fn values(&self) -> impl Iterator<Item = ProcessValueId> + '_ {
        self.value
            .into_iter()
            .chain(self.fields.iter().filter_map(|(_, value)| *value))
    }
}

/// Source identity of one expansion, including calls returning an existing value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessValueInline {
    /// Qualified function spelling.
    pub name: String,
    /// Function declaration extent.
    pub function: crate::diag::Span,
    /// Caller expression extent.
    pub call: crate::diag::Span,
    /// Return expression extent, even when it aliases an existing argument.
    pub result_span: crate::diag::Span,
    /// Declared return shape for inspection; not an executable conversion.
    pub result_layout: Option<SourceLayout>,
    /// One field of a shared aggregate source call: stable expansion identity
    /// and flattened result path. The identity is not an arena value index and
    /// survives value remapping. It creates no executable dependencies.
    pub aggregate: Option<(u64, String)>,
    /// Selected return-expression extents, keyed by existing selection values.
    /// Inspection metadata only; these IDs must not become executable roots.
    pub branches: Vec<(ProcessValueId, [crate::diag::Span; 2])>,
    /// Formal parameters in signature order.
    pub parameters: Vec<ProcessValueBinding>,
    /// Source-local aliases, not simulation storage.
    pub locals: Vec<ProcessValueBinding>,
}

/// Which version of signal storage a process expression reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcessSignalState {
    /// The current settled value.
    Current,
    /// The value from before the most recent commit.
    Old,
    /// Whether the value changed at the most recent commit.
    Event,
}

/// A numeric literal's source-independent magnitude.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessNumber {
    /// An arbitrary-width unsigned magnitude, least-significant word first.
    Integer(Vec<u64>),
    /// An IEEE-754 `real`, stored as bits so the IR remains equality-comparable.
    Real(u64),
}

/// A unary operation after parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcessUnaryOp {
    /// Arithmetic negation.
    Neg,
    /// Logical or per-element complement.
    Not,
    /// Convert an IEEE-754 real to the signed kernel integer: the nearest
    /// one, a half away from zero, as VHDL's `integer(r)`.
    RealToInteger,
    /// Convert a signed kernel integer to the IEEE-754 real of its value.
    IntegerToReal,
    /// `natural(i)`: the same number, which must not be negative.
    IntegerToNatural,
    /// `integer(n)`: the same number, which must be below 2^63.
    NaturalToInteger,
    /// `natural(r)`: an IEEE-754 real rounded as `integer(r)` is, which must
    /// then lie in [0, 2^64).
    RealToNatural,
    /// `real(n)`: the IEEE-754 real of an unsigned kernel natural.
    NaturalToReal,
    /// The same kernel number, which must be one an `unsigned` or `signed` of
    /// `width` bits has: it is stored there without a written conversion.
    Fits {
        /// The vector's length.
        width: u32,
        /// Whether its top bit is a sign.
        signed: bool,
    },
    /// `integer(v)` or `natural(v)`: the number an `unsigned` or `signed` of
    /// `width` bits holds, which must be one the result has.
    WordToNumber {
        /// The vector's length.
        width: u32,
        /// Whether its top bit is a sign.
        signed: bool,
    },
    /// A built-in `real` function (`core::intrinsics::sqrt`).
    Real(super::RealFunction),
}

/// A binary operation after precedence has already shaped the expression tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessBinaryOp {
    /// Addition.
    Add,
    /// Subtraction.
    Sub,
    /// Multiplication.
    Mul,
    /// Division.
    Div,
    /// Signed kernel-integer addition.
    SignedAdd,
    /// Signed kernel-integer subtraction.
    SignedSub,
    /// Signed kernel-integer multiplication.
    SignedMul,
    /// Signed kernel-integer division.
    SignedDiv,
    /// Unsigned remainder.
    Rem,
    /// Signed kernel-integer remainder, with the dividend's sign.
    SignedRem,
    /// Type-directed conjunction.
    And,
    /// Type-directed disjunction.
    Or,
    /// Bitwise exclusive-or after std operator lowering.
    Xor,
    /// What a vector has where both drive it: each element what the `Resolve`
    /// of its enum gives.
    Resolve,
    /// A user/library-defined operator. Precedence is absent because it has
    /// already done its only job during parsing.
    Custom(String),
    /// Left shift.
    Shl,
    /// Right shift.
    Shr,
    /// Arithmetic right shift.
    ArithmeticShr,
    /// Equality.
    Eq,
    /// Inequality.
    Ne,
    /// Less-than comparison.
    Lt,
    /// Less-than-or-equal comparison.
    Le,
    /// Greater-than comparison.
    Gt,
    /// Greater-than-or-equal comparison.
    Ge,
    /// Signed less-than comparison.
    SignedLt,
    /// Signed less-than-or-equal comparison.
    SignedLe,
    /// Signed greater-than comparison.
    SignedGt,
    /// Signed greater-than-or-equal comparison.
    SignedGe,
    /// IEEE-754 addition.
    FloatAdd,
    /// IEEE-754 subtraction.
    FloatSub,
    /// IEEE-754 multiplication.
    FloatMul,
    /// IEEE-754 division.
    FloatDiv,
    /// IEEE-754 remainder, C's `fmod`.
    FloatRem,
    /// A two-operand function of `core::intrinsics`, as `pow`.
    FloatCall(super::RealPairFunction),
    /// Ordered IEEE-754 equality.
    FloatEq,
    /// Ordered IEEE-754 inequality.
    FloatNe,
    /// Ordered IEEE-754 less-than comparison.
    FloatLt,
    /// Ordered IEEE-754 less-than-or-equal comparison.
    FloatLe,
    /// Ordered IEEE-754 greater-than comparison.
    FloatGt,
    /// Ordered IEEE-754 greater-than-or-equal comparison.
    FloatGe,
}

/// A value-producing match arm.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessValueMatchArm {
    /// Pattern selecting this value.
    pub pattern: ProcessPattern,
    /// Value produced by the arm.
    pub value: ProcessValueId,
    /// Source extent of the arm.
    pub span: crate::diag::Span,
}

/// One field or positional element of a constructed aggregate.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessAggregateField {
    /// Explicit field name, or `None` for a positional connection.
    pub name: Option<String>,
    /// Connected value. `None` exists only for parser error recovery.
    pub value: Option<ProcessValueId>,
    /// Source extent of this field.
    pub span: crate::diag::Span,
}

/// Executable value forms used by process CFGs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessValueKind {
    /// A numeric literal without a language width ceiling.
    Number(ProcessNumber),
    /// A literal index that each process of those with one body gives it.
    /// Lowering makes none: the emitter does, of a [`Self::Number`].
    Given(i64),
    /// A number interpreted through a std-defined suffix such as `ns` or
    /// `MHz`. `suffix` is the semantic dispatch symbol, not source text.
    Suffixed {
        /// Literal magnitude before the suffix conversion.
        number: ProcessNumber,
        /// Suffix symbol.
        suffix: String,
    },
    /// A radix bit-string literal, already decoded into words.
    BitString {
        /// Number of meaningful bits.
        width: u32,
        /// Literal bits, least-significant word first.
        words: Vec<u64>,
    },
    /// A context-typed character or enum literal.
    Char(char),
    /// A UTF-8 string literal.
    String(String),
    /// A process-local variable.
    Local {
        /// Process owning the local.
        process: ProcessId,
        /// Local within that process.
        local: ProcessLocalId,
    },
    /// Persistent state owned by a test entity.
    Storage(ProcessStorageId),
    /// A historical/event observation of persistent test state. Ordinary
    /// writes continue to use [`ProcessValueKind::Storage`], so this form can
    /// never accidentally become an assignment place.
    StorageState {
        /// Observed storage frame.
        storage: ProcessStorageId,
        /// Old or event state; current reads use `Storage`.
        state: ProcessSignalState,
    },
    /// One or more flattened signals making up a source value.
    Signal {
        /// Scalar leaves, in source-layout order.
        signals: Vec<SignalId>,
        /// Which signal state is observed.
        state: ProcessSignalState,
    },
    /// A resolved declaration such as a constant or enum variant.
    Definition(DefId),
    /// A compiler/runtime name that intentionally has no source declaration.
    Intrinsic(String),
    /// An associated function selected by its owner's identity: `T::f`
    /// (`owner` `None` selects blanket impls only), or trait `Tr`'s member
    /// for `T`. `name` is the member's; the call is never selected by a
    /// spelled owner.
    Associated {
        /// The implementing owner.
        owner: Option<crate::ir::ImplOwner>,
        /// The trait whose member is meant, when it is a trait's.
        trait_: Option<DefId>,
        /// The member's name.
        name: String,
        /// The packed type `Self` is in its body: the applied `unsigned<8>`
        /// of `unsigned<8>::f(x)`, which the owner alone does not say.
        self_type: Option<crate::types::Ty>,
    },
    /// The recursive default value of the declared [`ProcessValue::ty`].
    ///
    /// This represents zero-argument type construction (`T()` and
    /// `T::new()`) without retaining callable source syntax. Scalar defaults,
    /// enum first-variant values, packed families, arrays, and structs are all
    /// obtained from the same retained source layout metadata.
    Default,
    /// A field or method member selected from a value.
    Field {
        /// Aggregate or receiver value.
        base: ProcessValueId,
        /// Selected member.
        field: String,
    },
    /// A system attribute that is not represented directly as a signal state.
    Attribute {
        /// Value being queried.
        base: ProcessValueId,
        /// Canonical attribute name.
        attribute: String,
    },
    /// Checked element indexing or slicing.
    Index {
        /// Indexed value.
        base: ProcessValueId,
        /// Index or range operand.
        index: ProcessValueId,
    },
    /// A fixed inclusive bit slice produced after range/index elaboration.
    BitSlice {
        /// Packed value being sliced.
        base: ProcessValueId,
        /// Inclusive high storage bit.
        high: u32,
        /// Inclusive low storage bit.
        low: u32,
    },
    /// A source-labelled packed slice. Unlike [`Self::BitSlice`], endpoints
    /// retain their written order, so `value[7..4]` and `value[4..7]` select
    /// the same storage bits with opposite result significance.
    PackedSlice {
        /// Packed source value.
        base: ProcessValueId,
        /// Written left endpoint.
        left: i64,
        /// Written right endpoint.
        right: i64,
    },
    /// A checked runtime index. Evaluation latches a bounds failure when the
    /// validity predicate is false on the active control-flow path.
    CheckedIndex {
        /// Runtime index value.
        index: ProcessValueId,
        /// In-domain predicate.
        valid: ProcessValueId,
        /// Written left endpoint of the declared range.
        left: i64,
        /// Written right endpoint of the declared range.
        right: i64,
        /// Original access site used by diagnostics.
        span: crate::diag::Span,
        /// Whether `index` is a value of a type with this range, not an
        /// index into labels.
        value: bool,
    },
    /// Read one elaboration-owned constant lookup table. An out-of-range index
    /// yields zero, matching the normalized digital expression.
    TableLookup {
        /// Table in [`Design::lookup_tables`](super::Design::lookup_tables).
        table: LookupTableId,
        /// Runtime table index.
        index: ProcessValueId,
    },
    /// An inclusive range; absent bounds are supplied by the indexing value.
    Range {
        /// Written left bound.
        left: Option<ProcessValueId>,
        /// Written right bound.
        right: Option<ProcessValueId>,
    },
    /// A unary operation.
    Unary {
        /// Operation performed.
        operation: ProcessUnaryOp,
        /// Operand.
        operand: ProcessValueId,
    },
    /// Explicit packed conversion: truncate or zero-extend the operand's raw
    /// bit pattern to this value's declared width. Numeric interpretation is
    /// carried by [`ProcessValue::ty`], not by the resize operation.
    RawResize {
        /// Value whose bit pattern is resized.
        operand: ProcessValueId,
    },
    /// Transparent source-call boundary. Unlike RawResize, this preserves
    /// the consumer's arithmetic width and introduces no simulation copy.
    InlineCall {
        /// Executable result.
        operand: ProcessValueId,
        /// The arguments that may fail or hold a call, and that `operand` need
        /// not read: evaluated first, in source order, whether it does or not.
        given: Vec<ProcessValueId>,
        /// Likewise what the body's `let`s are, evaluated after `given` and
        /// before `operand`, within the call.
        written: Vec<ProcessValueId>,
        /// Inspection-only source identity and bindings. Without them this is
        /// no call, but the rest of a body after the `let`s in `written`.
        source: Option<Box<ProcessValueInline>>,
    },
    /// A binary operation.
    Binary {
        /// Operation performed.
        operation: ProcessBinaryOp,
        /// Left operand.
        left: ProcessValueId,
        /// Right operand.
        right: ProcessValueId,
    },
    /// A value-level conditional.
    Select {
        /// Condition.
        condition: ProcessValueId,
        /// Value when true.
        then_value: ProcessValueId,
        /// Value when false.
        else_value: ProcessValueId,
    },
    /// A vector comparison whose unknown-value rule is resolved after
    /// metavalue companions are known.
    MetaCompare {
        /// Inequality reverses the unknown result.
        not_equal: bool,
        /// Compared values whose companion planes decide unknownness.
        operands: Vec<ProcessValueId>,
        /// Ordinary comparison result used when all operands are binary.
        inner: ProcessValueId,
    },
    /// A value-level pattern match.
    Match {
        /// Matched value.
        scrutinee: ProcessValueId,
        /// Arms in first-match order.
        arms: Vec<ProcessValueMatchArm>,
    },
    /// Argument `index` of shared function `function`, inside its body.
    Parameter {
        /// The function whose body this value belongs to.
        function: ProcessFunctionId,
        /// Position in [`ProcessFunction::parameters`].
        index: u32,
    },
    /// A call of a shared function, chosen over the copy expanded there.
    /// Before the native backend chooses, a value that can be one is listed
    /// in [`ProcessIr::calls`] instead.
    SharedCall {
        /// The function called.
        function: ProcessFunctionId,
        /// Arguments in [`ProcessFunction::parameters`] order.
        arguments: Vec<ProcessValueId>,
        /// Where a [tracked](ProcessFunction::tracked) function is called.
        caller: Option<Caller>,
    },
    /// A function, method, intrinsic, or conversion call.
    Call {
        /// Callable value or method field.
        callee: ProcessValueId,
        /// Explicit concrete type arguments. Phase 1 permits these only on
        /// `read<T>`, whose checked result type is the requested `T`.
        type_arguments: Vec<crate::types::Ty>,
        /// Value arguments.
        arguments: Vec<ProcessValueId>,
        /// Whether macro-shaped lazy syntax was used.
        bang: bool,
    },
    /// A call that runs the body of a function with control flow of its own,
    /// each activation with its own locals. Only ever the initializer of a
    /// local, so it runs once, where it is written.
    BodyCall {
        /// The body, activated as [`ProcessActivation::Called`].
        body: ProcessId,
        /// The values of its parameters, in order.
        arguments: Vec<ProcessValueId>,
        /// Where a tracked body is called.
        caller: Option<Caller>,
    },
    /// A normalized foreign C call with its scalar ABI made explicit.
    ForeignCall {
        /// Linker-visible C symbol.
        name: String,
        /// Arguments in source order.
        arguments: Vec<ProcessValueId>,
        /// Whether each argument is passed as f64.
        float_arguments: Vec<bool>,
        /// Whether each non-float argument is a signed kernel integer.
        integer_arguments: Vec<bool>,
        /// Whether the result is returned as f64.
        float_result: bool,
        /// Whether the non-float result is a signed kernel integer.
        integer_result: bool,
        /// Whether the C function returns nothing: called for its effect,
        /// it reads as 0.
        void_result: bool,
        /// Per argument, the narrower C scalar its `std::ffi` type names;
        /// missing entries are the 64-bit word or `double`.
        c_arguments: Vec<Option<crate::ir::CScalar>>,
        /// The narrower C scalar the result's `std::ffi` type names.
        c_result: Option<crate::ir::CScalar>,
        /// Per argument, whether it is a struct or array passed by pointer to
        /// a copy laid out as C lays it out; missing entries are scalars. A
        /// process-local variable passed so receives what C writes.
        pointer_arguments: Vec<bool>,
        /// Whether the result is a struct, array or wide packed value,
        /// returned by the platform's struct-return rules.
        aggregate_result: bool,
        /// Whether the simulation runtime implements it (`extern "runtime"`):
        /// each argument and the result is a word, a `String` its handle. One
        /// without a result is also given where it is called, and says
        /// whether it failed, which stops the process.
        runtime: bool,
    },
    /// A value-producing operation owned by the fixed simulation runtime.
    HostCall {
        /// Service selected before source syntax is discarded.
        operation: ProcessHostValueOp,
        /// Normalized service arguments in source order.
        arguments: Vec<ProcessValueId>,
    },
    /// Text formatted when the test runs, as a new runtime string: Rust's
    /// `format!`. The parts are a `print!`'s.
    Format {
        /// The message, as a runtime print's format.
        parts: Vec<ProcessFormatPart>,
    },
    /// A struct/entity aggregate literal.
    Construct {
        /// Concrete result type, when type checking supplied one.
        ty: Option<crate::types::Ty>,
        /// Explicit and positional fields in source order.
        fields: Vec<ProcessAggregateField>,
        /// Struct-update base.
        spread: Option<ProcessValueId>,
    },
    /// Packed concatenation, most-significant part first.
    Concat(Vec<ProcessValueId>),
    /// Ordinary array literal in ascending source order.
    Array(Vec<ProcessValueId>),
    /// Error-recovery value copied from an invalid normalized digital
    /// expression. Validation rejects it before any backend runs.
    Invalid,
}

/// Natural width of an arbitrary-precision little-endian integer literal.
///
/// Both procedural and representation-normalized hardware source values use
/// this rule, so it belongs with the canonical arena rather than either input
/// lowerer.
pub(crate) fn integer_words_width(words: &[u64]) -> Option<u32> {
    let high = words.last().copied().unwrap_or(0);
    let high_width = (64 - high.leading_zeros()).max(1);
    let lower = u32::try_from(words.len().saturating_sub(1))
        .ok()?
        .checked_mul(64)?;
    lower.checked_add(high_width)
}

/// Natural result width for a left shift whose count may fold in the arena.
pub(crate) fn shifted_arena_width(
    left: u32,
    right: ProcessValueId,
    values: &[ProcessValue],
) -> Option<u32> {
    let Some(shift) = arena_constant_integer(right, values).and_then(|value| value.try_into().ok())
    else {
        return Some(left);
    };
    left.checked_add(shift)
}

/// Whether an operation reads its operands as signed kernel integers.
pub(crate) fn process_binary_is_signed(operation: &ProcessBinaryOp) -> bool {
    matches!(
        operation,
        ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedMul
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem
            | ProcessBinaryOp::SignedLt
            | ProcessBinaryOp::SignedLe
            | ProcessBinaryOp::SignedGt
            | ProcessBinaryOp::SignedGe
    )
}

/// Conservatively fold an integer-only Process value graph.
///
/// Dependencies precede their users, so no recursion guard is needed. Values
/// outside this closed integer subset deliberately return `None`.
pub(crate) fn arena_constant_integer(id: ProcessValueId, values: &[ProcessValue]) -> Option<i128> {
    arena_constant_integer_with_layouts(id, values, &[])
}

/// Fold typed storage boundaries only with their declared representation.
pub(crate) fn arena_constant_integer_with_layouts(
    id: ProcessValueId,
    values: &[ProcessValue],
    layouts: &[Option<SourceLayout>],
) -> Option<i128> {
    let value = values.get(id.0 as usize)?;
    match &value.kind {
        ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
            let mut result = 0i128;
            for &word in words.iter().rev() {
                result = result
                    .checked_mul(1i128 << 64)?
                    .checked_add(i128::from(word))?;
            }
            // Kernel numbers store a signed value's bits; packed/untyped words
            // keep their raw mathematical interpretation.
            if matches!(&value.ty, Some(ty @ crate::types::Ty::Integer)
                if ty.bit_width() == value.bit_width)
            {
                result = i128::from(result as u64 as i64);
            }
            Some(result)
        }
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Neg,
            operand,
        } => arena_constant_integer_with_layouts(*operand, values, layouts)?.checked_neg(),
        // One that may fail beside its result is no constant.
        ProcessValueKind::InlineCall {
            operand,
            given,
            written,
            ..
        } if given.is_empty() && written.is_empty() => {
            arena_constant_integer_with_layouts(*operand, values, layouts)
        }
        ProcessValueKind::RawResize { operand } => {
            let number = arena_constant_integer_with_layouts(*operand, values, layouts)?;
            if matches!(layouts.get(id.0 as usize).and_then(Option::as_ref),
                Some(SourceLayout { kind: LayoutKind::Scalar { value_range: Some((left, right)), .. }, .. })
                    if number < i128::from(*left) || number > i128::from(*right))
            {
                return None;
            }
            let (width, domain) = match layouts.get(id.0 as usize).and_then(Option::as_ref) {
                Some(SourceLayout {
                    kind: LayoutKind::Packed { width, .. },
                    ..
                }) => (*width, &ScalarDomain::Bits),
                Some(SourceLayout {
                    kind: LayoutKind::Scalar { width, domain, .. },
                    ..
                }) => (*width, domain),
                _ => match value.ty {
                    Some(crate::types::Ty::Integer) => (64, &ScalarDomain::Integer),
                    Some(crate::types::Ty::Natural) => (64, &ScalarDomain::Natural),
                    Some(crate::types::Ty::Char) => (32, &ScalarDomain::Character),
                    _ => return None,
                },
            };
            if width == 0 || matches!(domain, ScalarDomain::Real) {
                return None;
            }
            if matches!(domain, ScalarDomain::Natural) {
                let number = u64::try_from(number).ok()?;
                return (width >= 64 || number < (1u64 << width)).then_some(i128::from(number));
            }
            if matches!(domain, ScalarDomain::Character) {
                return char::from_u32(u32::try_from(number).ok()?)
                    .map(|character| i128::from(u32::from(character)));
            }
            if width >= i128::BITS {
                return (number >= 0).then_some(number);
            }
            let bits = (number as u128) & ((1u128 << width) - 1);
            if matches!(domain, ScalarDomain::Integer) {
                let shift = i128::BITS - width;
                Some(((bits << shift) as i128) >> shift)
            } else {
                i128::try_from(bits).ok()
            }
        }
        ProcessValueKind::BitSlice { base, high, low } => {
            if high < low || *high >= i128::BITS {
                return None;
            }
            let bits = arena_constant_integer_with_layouts(*base, values, layouts)? as u128;
            let width = high - low + 1;
            let mask = u128::MAX >> (u128::BITS - width);
            i128::try_from((bits >> low) & mask).ok()
        }
        ProcessValueKind::Binary {
            operation,
            left: left_id,
            right: right_id,
        } => {
            let mut left = arena_constant_integer_with_layouts(*left_id, values, layouts)?;
            let mut right = arena_constant_integer_with_layouts(*right_id, values, layouts)?;
            // A 64-bit operand of a signed operation is a kernel integer: its
            // top bit is the sign. Read unsigned, `0 - x::low` with
            // `x::low = -4` did not fold to 4, and `1 << (0 - x::low)` kept the
            // one-bit width of its literal.
            if process_binary_is_signed(operation) {
                let as_i64 = |id: ProcessValueId, value: i128| match values.get(id.0 as usize) {
                    Some(operand) if operand.bit_width == Some(64) => {
                        i128::from(value as u64 as i64)
                    }
                    _ => value,
                };
                left = as_i64(*left_id, left);
                right = as_i64(*right_id, right);
            }
            let result = match operation {
                ProcessBinaryOp::Add | ProcessBinaryOp::SignedAdd => left.checked_add(right),
                ProcessBinaryOp::Sub | ProcessBinaryOp::SignedSub => left.checked_sub(right),
                ProcessBinaryOp::Mul | ProcessBinaryOp::SignedMul => left.checked_mul(right),
                ProcessBinaryOp::Div | ProcessBinaryOp::SignedDiv => left.checked_div(right),
                ProcessBinaryOp::Rem | ProcessBinaryOp::SignedRem => left.checked_rem(right),
                ProcessBinaryOp::Shl => left.checked_shl(right.try_into().ok()?),
                ProcessBinaryOp::Shr | ProcessBinaryOp::ArithmeticShr => {
                    left.checked_shr(right.try_into().ok()?)
                }
                ProcessBinaryOp::And => Some(left & right),
                ProcessBinaryOp::Or => Some(left | right),
                ProcessBinaryOp::Xor => Some(left ^ right),
                ProcessBinaryOp::Eq => Some(i128::from(left == right)),
                ProcessBinaryOp::Ne => Some(i128::from(left != right)),
                ProcessBinaryOp::Lt | ProcessBinaryOp::SignedLt => Some(i128::from(left < right)),
                ProcessBinaryOp::Le | ProcessBinaryOp::SignedLe => Some(i128::from(left <= right)),
                ProcessBinaryOp::Gt | ProcessBinaryOp::SignedGt => Some(i128::from(left > right)),
                ProcessBinaryOp::Ge | ProcessBinaryOp::SignedGe => Some(i128::from(left >= right)),
                ProcessBinaryOp::FloatAdd
                | ProcessBinaryOp::FloatSub
                | ProcessBinaryOp::FloatMul
                | ProcessBinaryOp::FloatDiv
                | ProcessBinaryOp::FloatRem
                | ProcessBinaryOp::FloatCall(_)
                | ProcessBinaryOp::FloatEq
                | ProcessBinaryOp::FloatNe
                | ProcessBinaryOp::FloatLt
                | ProcessBinaryOp::FloatLe
                | ProcessBinaryOp::FloatGt
                | ProcessBinaryOp::FloatGe
                | ProcessBinaryOp::Resolve
                | ProcessBinaryOp::Custom(_) => None,
            }?;
            // An `integer` or `natural` result outside its 64 bits is an error,
            // not a value: leave it to the run-time check.
            let fits = match value.ty {
                Some(crate::types::Ty::Natural) => u64::try_from(result).is_ok(),
                Some(crate::types::Ty::Integer) => i64::try_from(result).is_ok(),
                _ => true,
            };
            fits.then_some(result)
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            let selected = if arena_constant_integer_with_layouts(*condition, values, layouts)? != 0
            {
                then_value
            } else {
                else_value
            };
            arena_constant_integer_with_layouts(*selected, values, layouts)
        }
        ProcessValueKind::Attribute { base, attribute } if attribute == "length" => {
            values.get(base.0 as usize)?.bit_width.map(i128::from)
        }
        _ => None,
    }
}

impl ProcessIr {
    /// Whether the body `id` calls itself, by itself or through others.
    #[cfg(feature = "llvm")]
    pub(crate) fn body_recurs(&self, id: ProcessId) -> bool {
        let mut seen = vec![false; self.processes.len()];
        let mut pending = vec![id];
        while let Some(at) = pending.pop() {
            let blocks = &self.processes[at.0 as usize].blocks;
            for instruction in blocks.iter().flat_map(|block| &block.instructions) {
                match self.body_call(instruction) {
                    Some((body, _)) if body == id => return true,
                    Some((body, _)) if !std::mem::replace(&mut seen[body.0 as usize], true) => {
                        pending.push(body);
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// Track the instructions of `#[track_caller]` functions expanded in
    /// their callers, as their values were when they were made.
    pub(crate) fn track_instructions(&mut self) {
        for process in &mut self.processes {
            if process
                .inline_calls
                .iter()
                .all(|call| call.caller.is_none())
            {
                continue;
            }
            for block in 0..process.blocks.len() {
                let Some(caller) = process
                    .block_inline_call(ProcessBlockId(block as u32))
                    .and_then(|call| process.inline_calls[call as usize].caller)
                else {
                    continue;
                };
                for instruction in &mut process.blocks[block].instructions {
                    let span = instruction.span_mut();
                    *span = self.tracked.track(*span, caller);
                }
            }
        }
    }

    /// The body `instruction` calls, and with what: a call is only ever what
    /// a declaration starts with, so it is made once, where it is written.
    pub(crate) fn body_call(
        &self,
        instruction: &ProcessInstruction,
    ) -> Option<(ProcessId, &[ProcessValueId])> {
        let ProcessInstruction::Declare {
            initializer: Some(call),
            ..
        } = instruction
        else {
            return None;
        };
        match &self.values.get(call.0 as usize)?.kind {
            ProcessValueKind::BodyCall {
                body, arguments, ..
            } => Some((*body, arguments)),
            _ => None,
        }
    }

    /// Where the body call `instruction` is made, for a tracked body.
    #[cfg(feature = "llvm")]
    pub(crate) fn caller(&self, instruction: &ProcessInstruction) -> Option<Caller> {
        let ProcessInstruction::Declare { initializer, .. } = instruction else {
            return None;
        };
        match self.values.get((*initializer)?.0 as usize)?.kind {
            ProcessValueKind::BodyCall { caller, .. } => caller,
            _ => None,
        }
    }

    /// First-seen distinct signal reads of one canonical value graph. Walk
    /// arena identities once rather than recursively expanding a shared DAG.
    /// Malformed dependencies fail closed even before Design validation.
    pub fn signal_reads(&self, root: ProcessValueId) -> Result<Vec<SignalId>, String> {
        let mut pending = vec![root];
        let mut seen = HashSet::new();
        let mut signals = HashSet::new();
        let mut reads = Vec::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let value = self
                .values
                .get(id.0 as usize)
                .ok_or_else(|| format!("missing Process value {id:?}"))?;
            if let ProcessValueKind::Signal { signals: ids, .. } = &value.kind {
                for signal in ids {
                    if signals.insert(*signal) {
                        reads.push(*signal);
                    }
                }
            }
            for child in process_value_dependencies(&value.kind).into_iter().rev() {
                if child.0 >= id.0 {
                    return Err(format!(
                        "Process value {id:?} has non-dominating dependency {child:?}"
                    ));
                }
                pending.push(child);
            }
        }
        Ok(reads)
    }

    /// The distinct storages the values of `roots` read, in the order found.
    pub(crate) fn storage_reads(&self, roots: &[ProcessValueId]) -> Vec<ProcessStorageId> {
        let mut pending = roots.to_vec();
        let mut seen = HashSet::new();
        let mut storages = Vec::new();
        while let Some(id) = pending.pop() {
            let Some(value) = self.values.get(id.0 as usize).filter(|_| seen.insert(id)) else {
                continue;
            };
            // `s::event` and `s::old` change with `s`.
            if let ProcessValueKind::Storage(storage)
            | ProcessValueKind::StorageState { storage, .. } = value.kind
            {
                if !storages.contains(&storage) {
                    storages.push(storage);
                }
            }
            pending.extend(process_value_dependencies(&value.kind));
        }
        storages
    }

    /// Import handcrafted fragments for differential/representation tests.
    /// No compiler build contains this recursive fixture constructor.
    #[cfg(test)]
    pub(crate) fn import_test_fragment(
        &mut self,
        expression: &Expr,
        fallback_span: crate::diag::Span,
    ) -> ProcessValueId {
        let kind = match expression {
            Expr::Canonical { value, .. } => return *value,
            Expr::Const(value) => ProcessValueKind::Number(ProcessNumber::Integer(vec![*value])),
            Expr::WideConst(words) => {
                ProcessValueKind::Number(ProcessNumber::Integer(words.clone()))
            }
            Expr::Real(value) => ProcessValueKind::Number(ProcessNumber::Real(value.to_bits())),
            Expr::Logic(character) => ProcessValueKind::Char(*character),
            Expr::Current(signal) => ProcessValueKind::Signal {
                signals: vec![*signal],
                state: ProcessSignalState::Current,
            },
            Expr::Old(signal) => ProcessValueKind::Signal {
                signals: vec![*signal],
                state: ProcessSignalState::Old,
            },
            Expr::Event(signal) => ProcessValueKind::Signal {
                signals: vec![*signal],
                state: ProcessSignalState::Event,
            },
            Expr::Unary { op, rhs } => ProcessValueKind::Unary {
                operation: match op {
                    UnOp::Neg => ProcessUnaryOp::Neg,
                    UnOp::Not => ProcessUnaryOp::Not,
                    UnOp::RealToInt => ProcessUnaryOp::RealToInteger,
                    UnOp::IntToReal => ProcessUnaryOp::IntegerToReal,
                    UnOp::IntToNatural => ProcessUnaryOp::IntegerToNatural,
                    UnOp::NaturalToInt => ProcessUnaryOp::NaturalToInteger,
                    UnOp::RealToNatural => ProcessUnaryOp::RealToNatural,
                    UnOp::NaturalToReal => ProcessUnaryOp::NaturalToReal,
                    UnOp::Fits { width, signed } => ProcessUnaryOp::Fits {
                        width: *width,
                        signed: *signed,
                    },
                    UnOp::WordToNumber { width, signed } => ProcessUnaryOp::WordToNumber {
                        width: *width,
                        signed: *signed,
                    },
                    UnOp::Real(function) => ProcessUnaryOp::Real(*function),
                },
                operand: self.import_test_fragment(rhs, fallback_span),
            },
            Expr::Binary { op, lhs, rhs } => ProcessValueKind::Binary {
                operation: process_binary_from_digital(*op),
                left: self.import_test_fragment(lhs, fallback_span),
                right: self.import_test_fragment(rhs, fallback_span),
            },
            Expr::Slice { base, hi, lo } => ProcessValueKind::BitSlice {
                base: self.import_test_fragment(base, fallback_span),
                high: *hi,
                low: *lo,
            },
            Expr::TableLookup { table, index } => ProcessValueKind::TableLookup {
                table: *table,
                index: self.import_test_fragment(index, fallback_span),
            },
            Expr::CheckedIndex {
                index,
                valid,
                left,
                right,
                span,
            } => ProcessValueKind::CheckedIndex {
                index: self.import_test_fragment(index, *span),
                valid: self.import_test_fragment(valid, *span),
                left: *left,
                right: *right,
                span: *span,
                value: false,
            },
            Expr::Select { cond, then, els } => ProcessValueKind::Select {
                condition: self.import_test_fragment(cond, fallback_span),
                then_value: self.import_test_fragment(then, fallback_span),
                else_value: self.import_test_fragment(els, fallback_span),
            },
            Expr::MetaCmp {
                ne,
                operands,
                inner,
            } => ProcessValueKind::MetaCompare {
                not_equal: *ne,
                operands: operands
                    .iter()
                    .map(|operand| self.import_test_fragment(operand, fallback_span))
                    .collect(),
                inner: self.import_test_fragment(inner, fallback_span),
            },
            Expr::CCall {
                name,
                args,
                f64_args,
                integer_args,
                f64_ret,
                integer_ret,
                c_args,
                c_ret,
            } => ProcessValueKind::ForeignCall {
                name: name.clone(),
                arguments: args
                    .iter()
                    .map(|argument| self.import_test_fragment(argument, fallback_span))
                    .collect(),
                float_arguments: f64_args.clone(),
                integer_arguments: integer_args.clone(),
                float_result: *f64_ret,
                integer_result: *integer_ret,
                void_result: false,
                c_arguments: c_args.clone(),
                c_result: *c_ret,
                pointer_arguments: Vec::new(),
                aggregate_result: false,
                runtime: false,
            },
            Expr::Unknown => ProcessValueKind::Invalid,
        };
        let id = ProcessValueId(self.values.len() as u32);
        self.values.push(ProcessValue {
            span: fallback_span,
            ty: None,
            bit_width: None,
            kind,
        });
        if !self.value_layouts.is_empty() {
            self.value_layouts.push(None);
        }
        id
    }

    /// Structural invariants shared by every process backend.
    pub fn validate(&self, signal_count: u32) -> Vec<String> {
        let mut issues = Vec::new();
        let mut test_names = HashSet::new();
        let mut test_roots = HashSet::new();
        let value_count = self.values.len() as u32;

        let invalid_native_duration = |value: ProcessValueId| -> Option<&'static str> {
            let value = self.values.get(value.0 as usize)?;
            match &value.kind {
                ProcessValueKind::Suffixed {
                    number: ProcessNumber::Integer(words),
                    ..
                } if words
                    .get(1..)
                    .is_some_and(|rest| rest.iter().any(|word| *word != 0)) =>
                {
                    Some("does not fit the native 64-bit femtosecond timeline")
                }
                ProcessValueKind::Suffixed {
                    number: ProcessNumber::Integer(_),
                    ..
                } => Some("exceeds the native 64-bit femtosecond timeline"),
                ProcessValueKind::Number(ProcessNumber::Integer(words))
                    if words
                        .get(1..)
                        .is_some_and(|rest| rest.iter().any(|word| *word != 0)) =>
                {
                    Some("does not fit the native 64-bit femtosecond timeline")
                }
                _ => None,
            }
        };

        if !self.value_layouts.is_empty() && self.value_layouts.len() != self.values.len() {
            issues.push(format!(
                "process value layout arena has {} entries for {} values",
                self.value_layouts.len(),
                self.values.len()
            ));
        }

        for (index, value) in self.values.iter().enumerate() {
            let retained = (self.value_layouts.len() == self.values.len())
                .then(|| self.value_layouts[index].as_ref())
                .flatten();
            if let Some(layout) = retained.or_else(|| process_value_declaration_layout(self, value))
            {
                match (layout.bit_width(), layout.packed_width()) {
                    (Some(_), None) => issues.push(format!(
                        "process value {:?} has a layout without a representable packed width",
                        ProcessValueId(index as u32)
                    )),
                    (_, Some(width)) if value.bit_width != Some(width) => issues.push(format!(
                        "process value {:?} declares packed width {:?}, but its layout requires {}",
                        ProcessValueId(index as u32),
                        value.bit_width,
                        width
                    )),
                    _ => {}
                }
            }
        }

        for (index, process) in self.processes.iter().enumerate() {
            if process.id != ProcessId(index as u32) {
                issues.push(format!(
                    "process at index {index} has non-dense id {:?}",
                    process.id
                ));
            }
            for (id, call) in process.inline_calls.iter().enumerate() {
                if call
                    .parameters
                    .iter()
                    .any(|parameter| parameter.value.0 >= value_count)
                    || call.result.is_some_and(|value| value.0 >= value_count)
                {
                    issues.push(format!(
                        "process {:?} inline call {id} has an invalid binding",
                        process.id
                    ));
                }
                if call.parent.is_some_and(|parent| parent as usize >= id) {
                    issues.push(format!(
                        "process {:?} inline call {id} has an invalid parent",
                        process.id
                    ));
                }
                if call.blocks.is_empty()
                    || call.blocks.iter().any(|range| {
                        range.start >= range.end || range.end as usize > process.blocks.len()
                    })
                    || call.locals.start > call.locals.end
                    || call.locals.end as usize > process.locals.len()
                {
                    issues.push(format!(
                        "process {:?} inline call {id} has invalid allocation ranges",
                        process.id
                    ));
                }
            }
            if process
                .blocks
                .get(process.entry.0 as usize)
                .map(|block| block.id)
                != Some(process.entry)
            {
                issues.push(format!(
                    "process {:?} has an invalid entry block",
                    process.id
                ));
            }
            if let ProcessActivation::Reactive { sensitivity } = &process.activation {
                for item in sensitivity {
                    match item {
                        ProcessSensitivity::Signal(signal) if signal.0 >= signal_count => {
                            issues.push(format!(
                                "process {:?} has out-of-range sensitivity signal {}",
                                process.id, signal.0
                            ));
                        }
                        ProcessSensitivity::Storage(storage)
                            if storage.0 >= self.storages.len() as u32 =>
                        {
                            issues.push(format!(
                                "process {:?} has out-of-range sensitivity storage {}",
                                process.id, storage.0
                            ));
                        }
                        ProcessSensitivity::Signal(_) | ProcessSensitivity::Storage(_) => {}
                    }
                }
            }
            for (local_index, local) in process.locals.iter().enumerate() {
                if local.id != ProcessLocalId(local_index as u32) {
                    issues.push(format!(
                        "process {:?} has a non-dense local id {:?}",
                        process.id, local.id
                    ));
                }
            }
            for (block_index, block) in process.blocks.iter().enumerate() {
                if block.id != ProcessBlockId(block_index as u32) {
                    issues.push(format!(
                        "process {:?} has a non-dense block id {:?}",
                        process.id, block.id
                    ));
                }
                for instruction in &block.instructions {
                    match instruction {
                        ProcessInstruction::Declare {
                            local, initializer, ..
                        } => {
                            if process.locals.get(local.0 as usize).map(|value| value.id)
                                != Some(*local)
                            {
                                issues.push(format!(
                                    "process {:?} references invalid local {:?}",
                                    process.id, local
                                ));
                            }
                            // `let t: time = 18446744073709551615ns;` was left
                            // unfolded and failed only when the test ran.
                            if let Some(problem) = initializer.and_then(|value| {
                                matches!(
                                    self.values.get(value.0 as usize).map(|value| &value.kind),
                                    Some(ProcessValueKind::Suffixed { .. })
                                )
                                .then(|| invalid_native_duration(value))
                                .flatten()
                            }) {
                                issues.push(format!(
                                    "process {:?} block {:?} time literal {problem}",
                                    process.id, block.id
                                ));
                            }
                        }
                        ProcessInstruction::Assign {
                            semantics,
                            target,
                            value,
                            ..
                        } => {
                            let snapshot = process_assignment_snapshot(self, *target);
                            let concatenated = matches!(
                                self.values.get(target.0 as usize).map(|value| &value.kind),
                                Some(ProcessValueKind::Concat(_))
                            );
                            let valid = snapshot.as_ref().is_some_and(|snapshot| {
                                !snapshot.roots.is_empty()
                                    && match semantics {
                                        ProcessAssignment::ImmediateLocal => {
                                            !concatenated
                                                && snapshot.roots.iter().all(|root| {
                                                    matches!(
                                                        root,
                                                        ProcessPlaceRoot::Local(owner, _)
                                                            if *owner == process.id
                                                    )
                                                })
                                        }
                                        ProcessAssignment::ImmediateStorage => {
                                            !concatenated
                                                && snapshot.roots.iter().all(|root| {
                                                    matches!(root, ProcessPlaceRoot::Storage(_))
                                                })
                                        }
                                        ProcessAssignment::StagedSignal => {
                                            !concatenated
                                                && snapshot.roots.iter().all(|root| {
                                                    matches!(root, ProcessPlaceRoot::Signal(_))
                                                })
                                        }
                                        ProcessAssignment::PerPlace => {
                                            concatenated
                                                && snapshot.roots.iter().all(|root| {
                                                    !matches!(
                                                        root,
                                                        ProcessPlaceRoot::Local(owner, _)
                                                            if *owner != process.id
                                                    )
                                                })
                                        }
                                    }
                            });
                            if !valid {
                                issues.push(format!(
                                    "process {:?} block {:?} has {:?} assignment to incompatible place {:?}",
                                    process.id, block.id, semantics, target
                                ));
                            }
                            if self
                                .values
                                .get(target.0 as usize)
                                .is_some_and(|target| target.bit_width.is_none())
                            {
                                issues.push(format!(
                                    "process {:?} block {:?} assignment snapshot target {:?} has no packed width",
                                    process.id, block.id, target
                                ));
                            }
                            if self
                                .values
                                .get(value.0 as usize)
                                .is_some_and(|value| value.bit_width.is_none())
                            {
                                issues.push(format!(
                                    "process {:?} block {:?} assignment snapshot value {:?} has no packed width",
                                    process.id, block.id, value
                                ));
                            }
                            if let Some(snapshot) = snapshot {
                                for index in snapshot.indices {
                                    if self
                                        .values
                                        .get(index.0 as usize)
                                        .is_some_and(|value| value.bit_width.is_none())
                                    {
                                        issues.push(format!(
                                            "process {:?} block {:?} assignment snapshot index {:?} has no packed width",
                                            process.id, block.id, index
                                        ));
                                    }
                                }
                            }
                        }
                        ProcessInstruction::Schedule { target, delay, .. } => {
                            if !process_place_classes(self, *target).is_some_and(|classes| {
                                classes.iter().all(|class| {
                                    matches!(
                                        class,
                                        ProcessPlaceClass::Storage | ProcessPlaceClass::Signal
                                    )
                                })
                            }) {
                                issues.push(format!(
                                    "process {:?} block {:?} schedules non-storage/signal place {:?}",
                                    process.id, block.id, target
                                ));
                            }
                            if let Some(problem) = invalid_native_duration(*delay) {
                                issues.push(format!(
                                    "process {:?} block {:?} delayed assignment duration {problem}",
                                    process.id, block.id
                                ));
                            }
                        }
                        ProcessInstruction::Runtime { .. } => {}
                    }
                    for value in process_instruction_values(instruction) {
                        if value.0 >= value_count {
                            issues.push(format!(
                                "process {:?} block {:?} references invalid value {:?}",
                                process.id, block.id, value
                            ));
                        }
                    }
                }
                for value in process_terminator_values(&block.terminator) {
                    if value.0 >= value_count {
                        issues.push(format!(
                            "process {:?} block {:?} terminator references invalid value {:?}",
                            process.id, block.id, value
                        ));
                    }
                }
                if let ProcessTerminator::Suspend {
                    operation:
                        ProcessSuspendOp::AwaitTime
                        | ProcessSuspendOp::AwaitConditionFor { .. }
                        | ProcessSuspendOp::AwaitMet,
                    arguments,
                    ..
                } = &block.terminator
                {
                    if let Some(problem) = arguments
                        .first()
                        .and_then(|delay| invalid_native_duration(*delay))
                    {
                        issues.push(format!(
                            "process {:?} block {:?} await duration {problem}",
                            process.id, block.id
                        ));
                    }
                }
                if let ProcessTerminator::For { local, .. } = &block.terminator {
                    if process.locals.get(local.0 as usize).map(|value| value.id) != Some(*local) {
                        issues.push(format!(
                            "process {:?} block {:?} loop references invalid local {:?}",
                            process.id, block.id, local
                        ));
                    }
                }
                for target in process_terminator_targets(&block.terminator) {
                    if process.blocks.get(target.0 as usize).map(|value| value.id) != Some(target) {
                        issues.push(format!(
                            "process {:?} branches to invalid block {:?}",
                            process.id, target
                        ));
                    }
                }
            }
        }

        let storage_count = self.storages.len() as u32;
        let mut storage_names = HashSet::new();
        for (index, storage) in self.storages.iter().enumerate() {
            let id = ProcessStorageId(index as u32);
            if storage.id != id {
                issues.push(format!(
                    "storage {:?} is stored at index {} under {:?}",
                    storage.id, index, id
                ));
            }
            if !storage_names.insert((storage.owner, storage.name.clone())) {
                issues.push(format!(
                    "storage `{}` is declared more than once in {:?}",
                    storage.name, storage.owner
                ));
            }
            if let Some(initializer) = storage.initializer {
                if initializer.0 >= value_count {
                    issues.push(format!(
                        "storage {:?} initializer references invalid value {:?}",
                        id, initializer
                    ));
                }
            }
            let mut bindings = HashSet::new();
            for binding in &storage.bindings {
                if binding.signal.0 >= signal_count {
                    issues.push(format!(
                        "storage {:?} binds `{}` to invalid signal {:?}",
                        id, binding.projection, binding.signal
                    ));
                }
                if !bindings.insert((binding.projection.clone(), binding.signal)) {
                    issues.push(format!(
                        "storage {:?} binds `{}` to {:?} more than once",
                        id, binding.projection, binding.signal
                    ));
                }
            }
        }

        for (index, value) in self.values.iter().enumerate() {
            let id = ProcessValueId(index as u32);
            if value.bit_width == Some(0) {
                issues.push(format!("process value {:?} has zero packed width", id));
            }
            for_each_process_value_dependency(&value.kind, |dependency| {
                if dependency.0 >= value_count {
                    issues.push(format!(
                        "process value {:?} references invalid value {:?}",
                        id, dependency
                    ));
                } else if dependency.0 >= id.0 {
                    issues.push(format!(
                        "process value {:?} has non-dominating dependency {:?}",
                        id, dependency
                    ));
                }
            });
            match &value.kind {
                ProcessValueKind::InlineCall {
                    source: Some(source),
                    ..
                } => {
                    for (selection, _) in &source.branches {
                        if selection.0 >= id.0 {
                            issues.push(format!(
                                "process value {:?} has invalid source selection {:?}",
                                id, selection
                            ));
                        }
                    }
                    for binding in source.parameters.iter().chain(&source.locals) {
                        for child in binding.values() {
                            if child.0 >= id.0 {
                                issues.push(format!(
                                    "process value {:?} has invalid source binding {}: {:?}",
                                    id, binding.name, child
                                ));
                            }
                        }
                    }
                }
                ProcessValueKind::Signal { signals, .. } => {
                    if signals.is_empty() {
                        issues.push(format!("process value {:?} has no signal leaves", id));
                    }
                    // One may repeat: the clock port of every cell of an array
                    // is the clock.
                    for signal in signals {
                        if signal.0 >= signal_count {
                            issues.push(format!(
                                "process value {:?} references invalid signal {:?}",
                                id, signal
                            ));
                        }
                    }
                }
                ProcessValueKind::Storage(storage) => {
                    if storage.0 >= storage_count {
                        issues.push(format!(
                            "process value {:?} references invalid storage {:?}",
                            id, storage
                        ));
                    }
                }
                ProcessValueKind::Local { process, local } => {
                    match self.processes.get(process.0 as usize) {
                        Some(owner)
                            if owner.id == *process
                                && owner.locals.get(local.0 as usize).map(|item| item.id)
                                    == Some(*local) => {}
                        _ => issues.push(format!(
                            "process value {:?} references invalid local {:?} in {:?}",
                            id, local, process
                        )),
                    }
                }
                ProcessValueKind::BodyCall {
                    body, arguments, ..
                } => {
                    let called = self.processes.get(body.0 as usize);
                    if !called.is_some_and(|called| {
                        matches!(&called.activation, ProcessActivation::Called { parameters, .. }
                            if parameters.len() == arguments.len())
                    }) {
                        issues.push(format!(
                            "process value {id:?} calls {body:?}, which takes no such call"
                        ));
                    }
                }
                ProcessValueKind::BitSlice { high, low, .. } if low > high => {
                    issues.push(format!(
                        "process value {:?} has slice bounds low {} above high {}",
                        id, low, high
                    ));
                }
                ProcessValueKind::ForeignCall {
                    arguments,
                    float_arguments,
                    integer_arguments,
                    ..
                } if arguments.len() != float_arguments.len()
                    || arguments.len() != integer_arguments.len() =>
                {
                    issues.push(format!(
                        "process value {:?} has inconsistent foreign-call ABI vectors",
                        id
                    ));
                }
                ProcessValueKind::HostCall {
                    operation,
                    arguments,
                } if arguments.len()
                    != match operation {
                        ProcessHostValueOp::Random
                        | ProcessHostValueOp::Uniform
                        | ProcessHostValueOp::FramePop => 0,
                        ProcessHostValueOp::RandomRange => 2,
                        // The path, and where each bit of an array of
                        // vectors or structs goes: (from, to, width).
                        ProcessHostValueOp::ReadBinary => {
                            1 + arguments.len().saturating_sub(1) / 3 * 3
                        }
                        // The path and an element's bytes; for an array of
                        // vectors or structs, its words and where each bit
                        // goes.
                        ProcessHostValueOp::ReadArray if arguments.len() > 2 => {
                            3 + (arguments.len() - 3) / 3 * 3
                        }
                        ProcessHostValueOp::ReadUtf8
                        | ProcessHostValueOp::ReadUtf8Fixed
                        | ProcessHostValueOp::FileExists
                        | ProcessHostValueOp::StringLength
                        | ProcessHostValueOp::FramePush
                        | ProcessHostValueOp::FrameRestore
                        | ProcessHostValueOp::StringFrom => 1,
                        ProcessHostValueOp::StringIndex
                        | ProcessHostValueOp::StringEqualsUtf8
                        | ProcessHostValueOp::StringEquals
                        | ProcessHostValueOp::ReadArray
                        | ProcessHostValueOp::ArrayPush
                        | ProcessHostValueOp::ArrayBound
                        | ProcessHostValueOp::ArrayCopy => 2,
                        // The path, the symbols, and a code for each.
                        ProcessHostValueOp::ReadSymbols => {
                            2 + arguments
                                .get(1)
                                .and_then(|symbols| self.values.get(symbols.0 as usize))
                                .map_or(0, |symbols| match &symbols.kind {
                                    ProcessValueKind::String(text) => text.chars().count(),
                                    _ => 0,
                                })
                        }
                        ProcessHostValueOp::ArrayStore
                        | ProcessHostValueOp::ArrayResize
                        | ProcessHostValueOp::ArrayFrom
                        | ProcessHostValueOp::ArraySlice => 3,
                        ProcessHostValueOp::ArrayText | ProcessHostValueOp::ArrayRelabel => 4,
                        ProcessHostValueOp::ArrayWalk => arguments.len().max(2),
                    } =>
                {
                    issues.push(format!(
                        "process value {:?} has the wrong host-service arity",
                        id
                    ));
                }
                ProcessValueKind::Invalid => {
                    issues.push(format!("process value {:?} is invalid", id));
                }
                _ => {}
            }
        }

        let width = |value: &ProcessValueId| {
            self.values
                .get(value.0 as usize)
                .and_then(|value| value.bit_width)
        };
        let made =
            (self.values.iter().enumerate()).filter_map(|(index, value)| match &value.kind {
                ProcessValueKind::SharedCall {
                    function,
                    arguments,
                    ..
                } => Some((ProcessValueId(index as u32), *function, arguments)),
                _ => None,
            });
        let possible = (self.calls.iter()).map(|call| (call.value, call.function, &call.arguments));
        for (value, function, arguments) in possible.chain(made) {
            // Arguments are passed at their parameter's width, never narrower.
            let consistent = (self.functions.get(function.0 as usize)).is_some_and(|callee| {
                value.0 < value_count
                    && arguments.iter().all(|argument| argument.0 < value.0)
                    && callee.parameters.len() == arguments.len()
                    && (callee.parameters.iter().zip(arguments))
                        .all(|(parameter, argument)| width(parameter) >= width(argument))
                    && width(&callee.result) == width(&value)
            });
            if !consistent {
                issues.push(format!(
                    "process value {value:?} records an inconsistent call of {function:?}"
                ));
            }
        }
        for (index, function) in self.functions.iter().enumerate() {
            if function.id.0 as usize != index {
                issues.push(format!(
                    "process function {:?} is out of order",
                    function.id
                ));
            }
            if function.result.0 >= value_count {
                issues.push(format!(
                    "process function {:?} has invalid result {:?}",
                    function.id, function.result
                ));
            }
            for (position, parameter) in function.parameters.iter().enumerate() {
                let declared = self.values.get(parameter.0 as usize).is_some_and(|value| {
                    matches!(
                        value.kind,
                        ProcessValueKind::Parameter { function: owner, index }
                            if owner == function.id && index as usize == position
                    )
                });
                if !declared {
                    issues.push(format!(
                        "process function {:?} parameter {} is not its Parameter value",
                        function.id, position
                    ));
                }
            }
        }

        for test in &self.tests {
            if !test_names.insert(test.qualified_name.clone()) {
                issues.push(format!(
                    "duplicate test descriptor `{}`",
                    test.qualified_name
                ));
            }
            if !test_roots.insert(test.root) {
                issues.push(format!("test root {:?} is used more than once", test.root));
            }
            let mut referenced = HashSet::new();
            for process_id in &test.processes {
                if !referenced.insert(*process_id) {
                    issues.push(format!(
                        "test `{}` references process {:?} more than once",
                        test.qualified_name, process_id
                    ));
                    continue;
                }
                match self.processes.get(process_id.0 as usize) {
                    Some(process) if process.id == *process_id && process.root == test.root => {}
                    Some(_) => issues.push(format!(
                        "test `{}` references process {:?} assigned to another root",
                        test.qualified_name, process_id
                    )),
                    None => issues.push(format!(
                        "test `{}` references invalid process {:?}",
                        test.qualified_name, process_id
                    )),
                }
            }
        }
        issues
    }

    /// The values in use: those a process's instructions and terminators
    /// reach, and those a shared function's body or a call reaches. What is
    /// not among them was built and left unused, and no backend emits it.
    pub fn reachable_values(&self) -> std::collections::HashSet<ProcessValueId> {
        let mut pending: Vec<ProcessValueId> = (self.processes.iter())
            .flat_map(|process| &process.blocks)
            .flat_map(|block| {
                (block.instructions.iter())
                    .flat_map(process_instruction_values)
                    .chain(process_terminator_values(&block.terminator))
            })
            .chain(self.functions.iter().map(|function| function.result))
            .chain(self.calls.iter().map(|call| call.value))
            .collect();
        let mut reached = std::collections::HashSet::new();
        while let Some(value) = pending.pop() {
            if reached.insert(value) {
                pending.extend(process_value_dependencies(
                    &self.values[value.0 as usize].kind,
                ));
            }
        }
        reached
    }

    /// Render the process IR as text, for `--emit ir` and for debugging a
    /// lowering change.
    pub fn to_ir_string(&self) -> String {
        let mut output = String::new();
        for (index, value) in self.values.iter().enumerate() {
            let width = value
                .bit_width
                .map(|width| format!(" i{width}"))
                .unwrap_or_default();
            let ty = value
                .ty
                .as_ref()
                .map(|ty| format!(" : {ty:?}"))
                .unwrap_or_default();
            let kind = match &value.kind {
                // `[v; N]` is one value, however many elements have it.
                ProcessValueKind::Array(parts) | ProcessValueKind::Concat(parts)
                    if parts.len() > 2 && parts.iter().all(|part| *part == parts[0]) =>
                {
                    let name = match value.kind {
                        ProcessValueKind::Array(_) => "Array",
                        _ => "Concat",
                    };
                    format!("{name}([{:?}; {}])", parts[0], parts.len())
                }
                // As is an array of a signal for each element.
                ProcessValueKind::Signal { signals, state }
                    if signals.len() > 2
                        && (signals.windows(2)).all(|pair| pair[0].0 + 1 == pair[1].0) =>
                {
                    let (first, last) = (signals[0], signals[signals.len() - 1]);
                    format!("Signal {{ signals: [{first:?}..={last:?}], state: {state:?} }}")
                }
                kind => format!("{kind:?}"),
            };
            output.push_str(&format!("value %v{index}{width}{ty} = {kind}\n"));
        }
        for function in &self.functions {
            let parameters = function
                .parameters
                .iter()
                .map(|parameter| format!("%v{}", parameter.0))
                .collect::<Vec<_>>()
                .join(", ");
            output.push_str(&format!(
                "function f{} {}({parameters}) = %v{}\n",
                function.id.0, function.name, function.result.0
            ));
        }
        for call in &self.calls {
            let arguments = call
                .arguments
                .iter()
                .map(|argument| format!("%v{}", argument.0))
                .collect::<Vec<_>>()
                .join(", ");
            output.push_str(&format!(
                "call %v{} = f{}({arguments})\n",
                call.value.0, call.function.0
            ));
        }
        for storage in &self.storages {
            let ty = storage
                .ty
                .as_ref()
                .map(|ty| format!(" : {ty:?}"))
                .unwrap_or_default();
            let initializer = storage
                .initializer
                .map(|value| format!(" = %v{}", value.0))
                .unwrap_or_default();
            let bindings = storage
                .bindings
                .iter()
                .map(|binding| {
                    format!(
                        "{}-{:?}->s{}",
                        binding.projection, binding.direction, binding.signal.0
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let bindings = if bindings.is_empty() {
                String::new()
            } else {
                format!(" bound [{bindings}]")
            };
            output.push_str(&format!(
                "storage %g{} root {} {}{ty}{initializer}{bindings}\n",
                storage.id.0, storage.owner.0, storage.name
            ));
        }
        for test in &self.tests {
            let processes = test
                .processes
                .iter()
                .map(|process| format!("%p{}", process.0))
                .collect::<Vec<_>>()
                .join(", ");
            let mut directives = String::new();
            if test.directives.should_fail {
                directives.push_str(" should_fail");
            }
            if test.directives.ignore {
                directives.push_str(" ignore");
            }
            output.push_str(&format!(
                "test @{} root {} processes [{}]{directives}\n",
                test.qualified_name, test.root.0, processes
            ));
        }
        for process in &self.processes {
            let label = process
                .label
                .as_ref()
                .map(|label| format!(" [{label}]"))
                .unwrap_or_default();
            output.push_str(&format!(
                "process %p{} root {} owner {}{label} {:?} {:?} {{\n",
                process.id.0, process.root.0, process.owner.0, process.activation, process.region
            ));
            for local in &process.locals {
                output.push_str(&format!("  local %{} {}\n", local.id.0, local.name));
            }
            for block in &process.blocks {
                output.push_str(&format!("  bb{}:\n", block.id.0));
                for instruction in &block.instructions {
                    output.push_str(&format!("    {instruction:?}\n"));
                }
                output.push_str(&format!("    {:?}\n", block.terminator));
            }
            output.push_str("}\n");
        }
        output
    }
}

/// Declaration-owned layout for a state-reference value. Aggregate literals
/// carry their own entry in `value_layouts`; locals and persistent storage
/// deliberately share the declaration's single recursive layout instead.
fn process_value_declaration_layout<'a>(
    process_ir: &'a ProcessIr,
    value: &ProcessValue,
) -> Option<&'a SourceLayout> {
    match &value.kind {
        ProcessValueKind::Storage(storage)
        | ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => process_ir.storages.get(storage.0 as usize)?.layout.as_ref(),
        ProcessValueKind::Local { process, local } => process_ir
            .processes
            .get(process.0 as usize)?
            .locals
            .get(local.0 as usize)?
            .layout
            .as_ref(),
        _ => None,
    }
}

/// The blocks a terminator can transfer control to, for CFG validation and
/// reachability.
fn process_terminator_targets(terminator: &ProcessTerminator) -> Vec<ProcessBlockId> {
    match terminator {
        ProcessTerminator::Return { .. }
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => Vec::new(),
        ProcessTerminator::Goto(target) => vec![*target],
        ProcessTerminator::Branch {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        ProcessTerminator::Match { arms, fallback, .. } => arms
            .iter()
            .map(|arm| arm.block)
            .chain(fallback.iter().copied())
            .collect(),
        ProcessTerminator::For { body, exit, .. } => vec![*body, *exit],
        ProcessTerminator::Suspend {
            resume, operation, ..
        } => std::iter::once(*resume)
            .chain(operation.timeout())
            .collect(),
    }
}

/// The operand ids an instruction reads.
pub(crate) fn process_instruction_values(instruction: &ProcessInstruction) -> Vec<ProcessValueId> {
    match instruction {
        ProcessInstruction::Declare { initializer, .. } => initializer.iter().copied().collect(),
        ProcessInstruction::Assign { target, value, .. } => vec![*target, *value],
        ProcessInstruction::Schedule {
            target,
            value,
            delay,
            ..
        } => vec![*target, *value, *delay],
        ProcessInstruction::Runtime {
            arguments, format, ..
        } => arguments
            .iter()
            .copied()
            .chain(format.iter().flatten().filter_map(|part| match part {
                ProcessFormatPart::Value { value, .. } => Some(*value),
                ProcessFormatPart::Text(_)
                | ProcessFormatPart::Open { .. }
                | ProcessFormatPart::Close => None,
            }))
            .collect(),
    }
}

/// The operand ids a terminator reads.
pub(crate) fn process_terminator_values(terminator: &ProcessTerminator) -> Vec<ProcessValueId> {
    match terminator {
        ProcessTerminator::Return { value, .. } => value.iter().copied().collect(),
        ProcessTerminator::Branch { condition, .. } => vec![*condition],
        ProcessTerminator::Match { scrutinee, .. } => vec![*scrutinee],
        ProcessTerminator::For { iterable, .. } => vec![*iterable],
        ProcessTerminator::Suspend { arguments, .. } => arguments.clone(),
        ProcessTerminator::Goto(_)
        | ProcessTerminator::Stop { .. }
        | ProcessTerminator::Finish { .. } => Vec::new(),
    }
}

/// Operand ids embedded by one value node, collected. Prefer
/// [`for_each_process_value_dependency`] or
/// [`any_process_value_dependency`] where a visit is enough: this allocates.
pub(crate) fn process_value_dependencies(value: &ProcessValueKind) -> Vec<ProcessValueId> {
    let mut dependencies = Vec::new();
    for_each_process_value_dependency(value, |id| dependencies.push(id));
    dependencies
}

/// Visit each operand id embedded by one value node, in operand order,
/// without allocating.
pub fn for_each_process_value_dependency(
    value: &ProcessValueKind,
    mut visit: impl FnMut(ProcessValueId),
) {
    let _ = try_for_each_process_value_dependency(value, |id| {
        visit(id);
        std::ops::ControlFlow::Continue(())
    });
}

/// Whether any operand id embedded by one value node satisfies `predicate`;
/// stops at the first that does.
pub fn any_process_value_dependency(
    value: &ProcessValueKind,
    mut predicate: impl FnMut(ProcessValueId) -> bool,
) -> bool {
    try_for_each_process_value_dependency(value, |id| {
        if predicate(id) {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    })
    .is_break()
}

fn try_for_each_process_value_dependency(
    value: &ProcessValueKind,
    mut visit: impl FnMut(ProcessValueId) -> std::ops::ControlFlow<()>,
) -> std::ops::ControlFlow<()> {
    use std::ops::ControlFlow::Continue;
    match value {
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Attribute { base, .. }
        | ProcessValueKind::BitSlice { base, .. }
        | ProcessValueKind::PackedSlice { base, .. }
        | ProcessValueKind::TableLookup { index: base, .. }
        | ProcessValueKind::Unary { operand: base, .. }
        | ProcessValueKind::RawResize { operand: base } => visit(*base),
        ProcessValueKind::InlineCall {
            operand,
            given,
            written,
            ..
        } => {
            (given.iter().chain(written)).try_for_each(|id| visit(*id))?;
            visit(*operand)
        }
        ProcessValueKind::Index { base, index } => {
            visit(*base)?;
            visit(*index)
        }
        ProcessValueKind::CheckedIndex { index, valid, .. } => {
            visit(*index)?;
            visit(*valid)
        }
        ProcessValueKind::Range { left, right } => {
            left.iter().chain(right).try_for_each(|id| visit(*id))
        }
        ProcessValueKind::Binary { left, right, .. } => {
            visit(*left)?;
            visit(*right)
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            visit(*condition)?;
            visit(*then_value)?;
            visit(*else_value)
        }
        ProcessValueKind::MetaCompare {
            operands, inner, ..
        } => {
            operands.iter().try_for_each(|id| visit(*id))?;
            visit(*inner)
        }
        ProcessValueKind::Match { scrutinee, arms } => {
            visit(*scrutinee)?;
            arms.iter().try_for_each(|arm| visit(arm.value))
        }
        ProcessValueKind::Call {
            callee, arguments, ..
        } => {
            visit(*callee)?;
            arguments.iter().try_for_each(|id| visit(*id))
        }
        ProcessValueKind::ForeignCall { arguments, .. }
        | ProcessValueKind::HostCall { arguments, .. }
        | ProcessValueKind::BodyCall { arguments, .. }
        | ProcessValueKind::SharedCall { arguments, .. } => {
            arguments.iter().try_for_each(|id| visit(*id))
        }
        ProcessValueKind::Format { parts } => parts.iter().try_for_each(|part| match part {
            ProcessFormatPart::Value { value, .. } => visit(*value),
            _ => std::ops::ControlFlow::Continue(()),
        }),
        ProcessValueKind::Construct { fields, spread, .. } => {
            fields
                .iter()
                .filter_map(|field| field.value)
                .try_for_each(&mut visit)?;
            spread.iter().try_for_each(|id| visit(*id))
        }
        ProcessValueKind::Concat(values) | ProcessValueKind::Array(values) => {
            values.iter().try_for_each(|id| visit(*id))
        }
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
        | ProcessValueKind::Intrinsic(_)
        | ProcessValueKind::Associated { .. }
        | ProcessValueKind::Default
        | ProcessValueKind::Parameter { .. }
        | ProcessValueKind::Invalid => Continue(()),
    }
}

/// Remap arena operands without projecting a canonical node to expressions.
/// Leaves keep their declaration/storage identities; only value ids move.
pub(crate) fn remap_process_value_dependencies(
    value: &mut ProcessValueKind,
    mut map: impl FnMut(ProcessValueId) -> ProcessValueId,
) {
    let mut remap = |value: &mut ProcessValueId| *value = map(*value);
    match value {
        ProcessValueKind::Field { base, .. }
        | ProcessValueKind::Attribute { base, .. }
        | ProcessValueKind::BitSlice { base, .. }
        | ProcessValueKind::PackedSlice { base, .. }
        | ProcessValueKind::TableLookup { index: base, .. }
        | ProcessValueKind::Unary { operand: base, .. }
        | ProcessValueKind::RawResize { operand: base } => remap(base),
        ProcessValueKind::InlineCall {
            operand,
            given,
            written,
            ..
        } => {
            (given.iter_mut().chain(written)).for_each(&mut remap);
            remap(operand)
        }
        ProcessValueKind::Index { base, index } => {
            remap(base);
            remap(index);
        }
        ProcessValueKind::CheckedIndex { index, valid, .. } => {
            remap(index);
            remap(valid);
        }
        ProcessValueKind::Range { left, right } => left.iter_mut().chain(right).for_each(remap),
        ProcessValueKind::Binary { left, right, .. } => {
            remap(left);
            remap(right);
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            remap(condition);
            remap(then_value);
            remap(else_value);
        }
        ProcessValueKind::MetaCompare {
            operands, inner, ..
        } => {
            operands.iter_mut().for_each(&mut remap);
            remap(inner);
        }
        ProcessValueKind::Match { scrutinee, arms } => {
            remap(scrutinee);
            for arm in arms {
                remap(&mut arm.value);
            }
        }
        ProcessValueKind::Call {
            callee, arguments, ..
        } => {
            remap(callee);
            arguments.iter_mut().for_each(remap);
        }
        ProcessValueKind::ForeignCall { arguments, .. }
        | ProcessValueKind::HostCall { arguments, .. }
        | ProcessValueKind::BodyCall { arguments, .. }
        | ProcessValueKind::SharedCall { arguments, .. } => arguments.iter_mut().for_each(remap),
        ProcessValueKind::Format { parts } => {
            for part in parts {
                if let ProcessFormatPart::Value { value, .. } = part {
                    remap(value);
                }
            }
        }
        ProcessValueKind::Construct { fields, spread, .. } => {
            fields
                .iter_mut()
                .filter_map(|field| field.value.as_mut())
                .for_each(&mut remap);
            spread.iter_mut().for_each(remap);
        }
        ProcessValueKind::Concat(values) | ProcessValueKind::Array(values) => {
            values.iter_mut().for_each(remap)
        }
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
        | ProcessValueKind::Intrinsic(_)
        | ProcessValueKind::Associated { .. }
        | ProcessValueKind::Default
        | ProcessValueKind::Parameter { .. }
        | ProcessValueKind::Invalid => {}
    }
}

/// Remap inspection-only bindings separately from executable dependencies.
pub(crate) fn remap_process_value_bindings(
    value: &mut ProcessValueKind,
    mut map: impl FnMut(ProcessValueId) -> Option<ProcessValueId>,
) {
    if let ProcessValueKind::InlineCall {
        source: Some(source),
        ..
    } = value
    {
        source.branches.retain_mut(|(selection, _)| {
            if let Some(mapped) = map(*selection) {
                *selection = mapped;
                true
            } else {
                false
            }
        });
        for binding in source.parameters.iter_mut().chain(&mut source.locals) {
            binding.value = binding.value.and_then(&mut map);
            for (_, value) in &mut binding.fields {
                *value = value.and_then(&mut map);
            }
        }
    }
}

/// Read `map(v)` in place of each value `v` that a process's instructions
/// and terminators name.
#[cfg(feature = "llvm")]
pub(crate) fn remap_process_values(
    process: &mut ProcessCfg,
    mut map: impl FnMut(ProcessValueId) -> ProcessValueId,
) {
    let mut remap = |value: &mut ProcessValueId| *value = map(*value);
    for block in &mut process.blocks {
        for instruction in &mut block.instructions {
            match instruction {
                ProcessInstruction::Declare { initializer, .. } => {
                    initializer.iter_mut().for_each(&mut remap);
                }
                ProcessInstruction::Assign { target, value, .. } => {
                    remap(target);
                    remap(value);
                }
                ProcessInstruction::Schedule {
                    target,
                    value,
                    delay,
                    ..
                } => [target, value, delay].into_iter().for_each(&mut remap),
                ProcessInstruction::Runtime {
                    arguments, format, ..
                } => {
                    arguments.iter_mut().for_each(&mut remap);
                    for part in format.iter_mut().flatten() {
                        if let ProcessFormatPart::Value { value, .. } = part {
                            remap(value);
                        }
                    }
                }
            }
        }
        match &mut block.terminator {
            ProcessTerminator::Return { value, .. } => value.iter_mut().for_each(&mut remap),
            ProcessTerminator::Branch { condition, .. } => remap(condition),
            ProcessTerminator::Match { scrutinee, .. } => remap(scrutinee),
            ProcessTerminator::For { iterable, .. } => remap(iterable),
            ProcessTerminator::Suspend { arguments, .. } => {
                arguments.iter_mut().for_each(&mut remap)
            }
            ProcessTerminator::Goto(_)
            | ProcessTerminator::Stop { .. }
            | ProcessTerminator::Finish { .. } => {}
        }
    }
}

/// Root storage class of an assignable process value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ProcessPlaceClass {
    Local,
    Storage,
    Signal,
}

/// Identity of a mutable root captured by one assignment. Projections retain
/// this identity so validation can reason about the atomic update without
/// knowing backend offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ProcessPlaceRoot {
    Local(ProcessId, ProcessLocalId),
    Storage(ProcessStorageId),
    Signal(SignalId),
}

impl ProcessPlaceRoot {
    fn class(self) -> ProcessPlaceClass {
        match self {
            Self::Local(_, _) => ProcessPlaceClass::Local,
            Self::Storage(_) => ProcessPlaceClass::Storage,
            Self::Signal(_) => ProcessPlaceClass::Signal,
        }
    }
}

/// Operands that must be captured before an assignment publishes any update.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProcessAssignmentSnapshot {
    roots: Vec<ProcessPlaceRoot>,
    indices: Vec<ProcessValueId>,
}

/// Recover the canonical mutable roots and index operands encoded by a target
/// value. A recursion guard keeps malformed hand-built IR diagnostic instead
/// of letting validation recurse forever; ordinary arena dominance already
/// guarantees production targets are acyclic.
fn process_assignment_snapshot(
    ir: &ProcessIr,
    target: ProcessValueId,
) -> Option<ProcessAssignmentSnapshot> {
    fn walk(
        ir: &ProcessIr,
        value: ProcessValueId,
        active: &mut HashSet<ProcessValueId>,
        snapshot: &mut ProcessAssignmentSnapshot,
    ) -> Option<()> {
        if !active.insert(value) {
            return None;
        }
        match &ir.values.get(value.0 as usize)?.kind {
            ProcessValueKind::Local { process, local } => {
                snapshot
                    .roots
                    .push(ProcessPlaceRoot::Local(*process, *local));
            }
            ProcessValueKind::Storage(storage) => {
                snapshot.roots.push(ProcessPlaceRoot::Storage(*storage));
            }
            ProcessValueKind::Signal {
                signals,
                state: ProcessSignalState::Current,
            } if !signals.is_empty() => snapshot
                .roots
                .extend(signals.iter().copied().map(ProcessPlaceRoot::Signal)),
            ProcessValueKind::Field { base, .. }
            | ProcessValueKind::BitSlice { base, .. }
            | ProcessValueKind::PackedSlice { base, .. } => {
                walk(ir, *base, active, snapshot)?;
            }
            ProcessValueKind::Index { base, index } => {
                walk(ir, *base, active, snapshot)?;
                snapshot.indices.push(*index);
            }
            ProcessValueKind::Concat(parts) if !parts.is_empty() => {
                for part in parts {
                    walk(ir, *part, active, snapshot)?;
                }
            }
            _ => return None,
        }
        active.remove(&value);
        Some(())
    }

    let mut snapshot = ProcessAssignmentSnapshot {
        roots: Vec::new(),
        indices: Vec::new(),
    };
    walk(ir, target, &mut HashSet::new(), &mut snapshot)?;
    (!snapshot.roots.is_empty()).then_some(snapshot)
}

/// Every root storage class written by an assignable process value.
fn process_place_classes(ir: &ProcessIr, value: ProcessValueId) -> Option<Vec<ProcessPlaceClass>> {
    Some(
        process_assignment_snapshot(ir, value)?
            .roots
            .into_iter()
            .map(ProcessPlaceRoot::class)
            .collect(),
    )
}

/// Preserve the fully selected arithmetic domain of a normalized digital
/// operation. Unlike source operators, these variants require no type lookup
/// or std dispatch in a backend.
pub(crate) fn process_binary_from_digital(operation: BinOp) -> ProcessBinaryOp {
    match operation {
        BinOp::Add => ProcessBinaryOp::Add,
        BinOp::Sub => ProcessBinaryOp::Sub,
        BinOp::Mul => ProcessBinaryOp::Mul,
        BinOp::Div => ProcessBinaryOp::Div,
        BinOp::Rem => ProcessBinaryOp::Rem,
        BinOp::SAdd => ProcessBinaryOp::SignedAdd,
        BinOp::SSub => ProcessBinaryOp::SignedSub,
        BinOp::SMul => ProcessBinaryOp::SignedMul,
        BinOp::SDiv => ProcessBinaryOp::SignedDiv,
        BinOp::SRem => ProcessBinaryOp::SignedRem,
        BinOp::And => ProcessBinaryOp::And,
        BinOp::Or => ProcessBinaryOp::Or,
        BinOp::Xor => ProcessBinaryOp::Xor,
        BinOp::Shl => ProcessBinaryOp::Shl,
        BinOp::Shr => ProcessBinaryOp::Shr,
        BinOp::AShr => ProcessBinaryOp::ArithmeticShr,
        BinOp::Eq => ProcessBinaryOp::Eq,
        BinOp::Ne => ProcessBinaryOp::Ne,
        BinOp::Lt => ProcessBinaryOp::Lt,
        BinOp::Le => ProcessBinaryOp::Le,
        BinOp::Gt => ProcessBinaryOp::Gt,
        BinOp::Ge => ProcessBinaryOp::Ge,
        BinOp::SLt => ProcessBinaryOp::SignedLt,
        BinOp::SLe => ProcessBinaryOp::SignedLe,
        BinOp::SGt => ProcessBinaryOp::SignedGt,
        BinOp::SGe => ProcessBinaryOp::SignedGe,
        BinOp::FAdd => ProcessBinaryOp::FloatAdd,
        BinOp::FSub => ProcessBinaryOp::FloatSub,
        BinOp::FMul => ProcessBinaryOp::FloatMul,
        BinOp::FDiv => ProcessBinaryOp::FloatDiv,
        BinOp::FRem => ProcessBinaryOp::FloatRem,
        BinOp::FCall(function) => ProcessBinaryOp::FloatCall(function),
        BinOp::FEq => ProcessBinaryOp::FloatEq,
        BinOp::FNe => ProcessBinaryOp::FloatNe,
        BinOp::FLt => ProcessBinaryOp::FloatLt,
        BinOp::FLe => ProcessBinaryOp::FloatLe,
        BinOp::FGt => ProcessBinaryOp::FloatGt,
        BinOp::FGe => ProcessBinaryOp::FloatGe,
    }
}
