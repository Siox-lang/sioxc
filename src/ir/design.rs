//! Lowered design objects and flattened hardware storage.

use std::collections::HashMap;

use super::{Expr, LookupTable, ProcessIr, SourceLayout};

/// One hardware item (`process { .. }` or a concurrent statement) of the
/// instance at `path`, found again by its source span.
#[derive(Clone, Debug)]
pub struct ProceduralItem {
    /// The owning instance's hierarchical path.
    pub path: String,
    /// The item's span: the process block or the statement.
    pub span: crate::diag::Span,
    /// The assignment a port connection is (`.a = x + 1`), which no
    /// statement at `span` writes: from what the port is connected to to the
    /// port, or from an output to its place.
    pub connection: Option<crate::syntax::ast::Stmt>,
    /// Its qualified label, if it has one.
    pub label: Option<String>,
    /// The loop values of the generates that built it, outermost first:
    /// the statement at `span` with each written in is the item.
    pub bindings: Vec<(String, i64)>,
    /// The instances those generates declare: the name each is declared by
    /// and the one elaboration built it under (`s`, `s_0`), the innermost
    /// last. The item reads them by the first.
    pub instances: Vec<(String, String)>,
    /// Its instance's generic parameters, by the names the entity and its
    /// implementation give them.
    pub parameters: HashMap<String, i64>,
    /// Those of them that an enum bounds, whose value is a source number.
    pub parameter_enums: Vec<(String, crate::resolve::DefId)>,
    /// The signals it writes continuously, as a driver does.
    pub writes: Vec<SignalId>,
    /// The bits, `(high, low)`, it writes of those it writes only part of,
    /// as its drivers' parts are: beside other writers, an element is
    /// resolved only among those that write it.
    pub parts: Vec<(SignalId, Vec<(u32, u32)>)>,
    /// The signals its clocked part updates, which hold between updates.
    pub registers: Vec<SignalId>,
    /// Resolved signals it writes beside other drivers, each through a
    /// signal of its own that the lowering resolves with them, as it does
    /// a concurrent assignment's value: `(signal, contribution)`.
    pub contributions: Vec<(SignalId, SignalId)>,
    /// Its instance's `inout` ports that share a parent net: `(port, net)`,
    /// the port's own signal, which nothing uses, and the net's. The item
    /// writes and reads the net.
    pub aliases: Vec<(SignalId, SignalId)>,
    /// What every activation starts by releasing: its contribution to a
    /// resolved signal it writes continuously, where others write it too.
    /// An element it does not write then contributes nothing.
    pub neutral: Vec<NeutralStart>,
}

/// Elements an activation of a procedural item starts by releasing.
#[derive(Clone, Debug)]
pub struct NeutralStart {
    /// The item's contribution.
    pub signal: SignalId,
    /// The code of an element that drives nothing.
    pub code: u64,
    /// The bits `(high, low)` of the elements it releases: every one of the
    /// signal's where this is empty.
    pub part: Vec<(u32, u32)>,
}

impl Design {
    /// Whether `signal` is a procedural item's contribution to a resolved
    /// signal: an implementation plane, as a companion is.
    pub fn is_contribution(&self, signal: u32) -> bool {
        (self.procedural_items.iter())
            .flat_map(|item| &item.contributions)
            .any(|(_, contribution)| contribution.0 == signal)
    }
}

/// A lowered design, ready to simulate.
///
/// Hardware behavior appears in two deliberately separate forms: combinational
/// [`Driver`]s that settle to a fixed point within a delta cycle, and
/// [`EventBlock`]s that compute next state from pre-commit values and commit
/// together. Preserving that split gives Process lowering one unambiguous
/// meaning for `clk.rising()`.
///
/// A `Logic` vector additionally carries a discriminant companion plane, keyed
/// by [`Design::meta_of`], so `'X'` and `'Z'` survive operations that a single
/// value bit could not represent.
#[derive(Default)]
pub struct Design {
    /// Every scalar storage leaf, indexed by [`SignalId`].
    pub signals: Vec<Signal>,
    /// Combinational writes. These settle to a fixed point each delta cycle.
    pub drivers: Vec<Driver>,
    /// Event-controlled next-state writes, applied together after settling.
    pub event_blocks: Vec<EventBlock>,
    /// Canonical independently scheduled behavior. Test CFGs enter from typed
    /// source; hardware CFGs are constructed by source hardware lowering.
    /// Finalized drivers/event blocks are derived from these CFGs, never kept
    /// as an independent executable source of truth. Private source
    /// normalization drafts never leave the lowering pass.
    pub process_ir: ProcessIr,
    /// Driver-context labels retained from `name: process { ... }`, qualified
    /// by instance path for diagnostics and backend tracing.
    pub process_labels: HashMap<u32, String>,
    /// Hardware processes and concurrent statements whose loops do not
    /// unroll (a bound that is not constant): Process lowering simulates
    /// each as a procedural CFG instead of a driver graph.
    pub procedural_items: Vec<ProceduralItem>,
    /// The computed connections of the tests' instances (`.a = x + 1`), which
    /// read what a test declares: simulated as every other connection, but
    /// lowered with the tests.
    pub test_connections: Vec<ProceduralItem>,
    /// A generic root was lowered without values for its parameters (`check`
    /// analysing a library on its own). Its scheduler view is incomplete by
    /// construction, so a projection failure there is not an error.
    pub parametric: bool,
    /// Labels from every source context folded into one resolved
    /// combinational target. Resolution replaces those context drivers with a
    /// normalized driver, so target ownership must survive independently of
    /// the replacement driver's synthetic context id.
    pub resolved_process_labels: HashMap<u32, Vec<String>>,
    /// Enum name -> (stored code -> variant symbol), over every module
    /// (including `std`). Consumers render a `Signal::enum_type` value as its
    /// symbol (`'X'`, `Idle`) instead of a bare number.
    pub enum_syms: HashMap<String, HashMap<u64, String>>,
    /// Enum name -> (stored code -> the number the source gives the variant),
    /// for an enum stored as other codes than its numbers. Only an explicit
    /// conversion (`integer(x)`) reads it.
    pub enum_numbers: HashMap<String, HashMap<u64, u64>>,
    /// Enum name -> the enum it is a newtype over (`Logic` -> `ULogic`). A
    /// conversion `T(x)` between enums is only representation-identity when a
    /// chain connects them; without this the testbench emitter had the target
    /// enum but no way to ask whether the source was related to it, so it
    /// passed *every* `EnumName(x)` straight through.
    pub enum_bases: HashMap<String, String>,
    /// Nominal array family -> its element enum (`unsigned` -> `Logic`). A bit
    /// of a packed scalar array is not a signal of its own, so an operator on one has no
    /// type to dispatch by unless the family says what its elements are.
    /// Keyed by the family's declaration; the element by its output name.
    pub array_element_of_family: HashMap<crate::resolve::DefId, String>,
    /// The two's-complement array families (std's `signed`, by its
    /// `signed_word` lang role), so a backend that sees only a checked type
    /// extends and exports its top bit as a sign.
    pub signed_families: std::collections::HashSet<crate::resolve::DefId>,
    /// `[false, true]` discriminants of the condition type (core's `bool`
    /// lang item), so a backend that sees only the `Design` builds a Boolean
    /// without naming the enum.
    pub bool_discriminants: Option<[u64; 2]>,
    /// Type name -> its `impl New for T` uninitialized default value (`Logic` ->
    /// `'U'`), so testbench-local seeding matches the hardware signal default.
    pub new_defaults: HashMap<String, u64>,
    /// Enum type -> its std-owned packed logic interpretation. These tables are
    /// elaborated from `impl LogicEncoding` and the ordinary operator impls;
    /// engines consume them without knowing any logic symbols or discriminant
    /// ordering.
    pub logic_encodings: HashMap<String, LogicEncoding>,
    /// Compact constant lookup tables referenced by [`Expr::TableLookup`].
    /// Lowering interns these after all std-defined logic operations have been
    /// expanded, so a table is stored once even when thousands of expressions
    /// use it. Backends may choose their native constant-storage representation.
    pub lookup_tables: Vec<LookupTable>,
    /// Directory that relative `read<T>`/`exists` paths resolve
    /// against — the design's source directory. Empty means the current working
    /// directory (the default; a bare `Design` reads CWD-relative).
    pub base_dir: std::path::PathBuf,
    /// A `Logic`-vector signal id -> its metavalue-companion signal id. The
    /// companion carries which elements are metavalues (`'X'`/`'Z'`/…), the
    /// storage half of X/Z vector propagation. Absent for metavalue-free
    /// vectors, so a design that never touches metavalues is unchanged. See
    /// "X/Z propagation through vectors" in `siox-paper/docs/simulation.md`.
    pub meta_of: HashMap<u32, u32>,
    /// Signals metavalue lowering created to hold a shared operand. A
    /// per-element unroll reads such a signal as a leaf instead of deep-copying
    /// the operand once per element, which is what stopped nested metavalue
    /// expressions from growing as `width^depth`. They are an implementation
    /// plane like `meta_of`'s companions, so consumers that hide companions
    /// (waveforms) hide these too.
    pub metavalue_temps: std::collections::HashSet<u32>,
    /// A signal that only a port connection wrote, or an `inout` port's own
    /// -> the signal it is connected to, which holds its value: see
    /// [`Design::stored`].
    pub connected: HashMap<u32, u32>,
    /// A testbench name several DUT outputs drive (`let line: Logic;` on two
    /// tristate drivers), keyed by its path: the net their drivers resolve
    /// on, which the testbench reads in place of any one output.
    pub testbench_nets: HashMap<String, SignalId>,
    /// Packed-array signal -> enum used by each element. This is declaration
    /// metadata (`struct F([E])`), not a std type-name
    /// convention. Consumers use it to render metavalue companions.
    pub array_element_enums: HashMap<u32, String>,
    /// Concrete source value -> its complete recursive type layout. Keys use
    /// the same hierarchical spelling as `Signal::path`; aggregates have an
    /// entry even though storage is flattened into leaf signals. Backends and
    /// tooling consume this instead of reconstructing struct inheritance,
    /// generic substitutions, array ranges, or packed-vector shape from the
    /// frontend AST.
    pub source_layouts: HashMap<String, SourceLayout>,
    /// Concrete, non-parametric declaration layouts keyed by resolved type
    /// identity. Lexical-only process values need the same representation as
    /// types that happen to occur in ports or persistent instance storage.
    pub type_layouts: HashMap<crate::resolve::DefId, SourceLayout>,
    /// [`Design::arithmetic_sites`], computed once the design is final.
    pub(crate) arithmetic_sites:
        std::sync::OnceLock<(Vec<crate::diag::Span>, HashMap<crate::diag::Span, u32>)>,
}

/// Elaborated semantics for one multi-valued logic enum, over the codes its
/// values are stored as.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogicEncoding {
    /// Full discriminant -> packed value-plane bit.
    pub value_bits: HashMap<u64, bool>,
    /// Values whose exact identity is completely represented by the value bit.
    pub binary: std::collections::HashSet<u64>,
    /// Values that numeric operations normalize to the contract's canonical
    /// unknown rather than a definite low/high.
    pub unknown: std::collections::HashSet<u64>,
    /// Values rendered as high impedance by waveform backends.
    pub high_impedance: std::collections::HashSet<u64>,
    /// Full discriminant -> the std `to_x01` result.
    pub x01: HashMap<u64, u64>,
    /// Operator symbol -> `(left discriminant, right discriminant) -> result`.
    pub binary_ops: HashMap<String, HashMap<(u64, u64), u64>>,
    /// Operator symbol -> `operand discriminant -> result`.
    pub unary_ops: HashMap<String, HashMap<u64, u64>>,
}

/// The bit each element of a packed array of the enum `name` starts at.
pub(crate) fn element_default_bit(
    defaults: &HashMap<String, u64>,
    encodings: &HashMap<String, LogicEncoding>,
    name: &str,
) -> bool {
    let default = defaults.get(name).copied().unwrap_or(0);
    match encodings.get(name) {
        Some(encoding) => encoding.value_bit(default) == Some(1),
        None => default & 1 == 1,
    }
}

impl Design {
    /// The bits a value of the enum `name` is stored in: the field that holds
    /// its highest code, alone or as an element of an array.
    pub(crate) fn enum_width(&self, name: &str) -> Option<u32> {
        let highest = self.enum_syms.get(name)?.keys().max();
        let bits = crate::ir::storage::bits_for(highest.copied().unwrap_or(0));
        Some(crate::ir::storage::field_bits(bits))
    }

    /// The bit each element of a packed array of the enum `name` starts at.
    pub fn element_default_bit(&self, name: &str) -> bool {
        element_default_bit(&self.new_defaults, &self.logic_encodings, name)
    }

    /// The number the source gives the variant of `name` stored as `code`.
    pub(crate) fn enum_number(&self, name: &str, code: u64) -> u64 {
        let numbers = self.enum_numbers.get(name);
        let number = numbers.and_then(|numbers| numbers.get(&code));
        number.copied().unwrap_or(code)
    }

    /// The code stored for the variant that the source numbers `number`, for
    /// an enum stored as other codes than its numbers. A number no variant has
    /// gives a code none has.
    pub(crate) fn enum_code(&self, name: &str, number: u64) -> Option<u64> {
        let numbers = self.enum_numbers.get(name)?;
        let code = numbers.iter().find(|(_, of)| **of == number);
        let unused = || numbers.keys().max().map_or(0, |highest| highest + 1);
        Some(code.map_or_else(unused, |(code, _)| *code))
    }
}

impl LogicEncoding {
    /// The discriminant used when an operation must produce "unknown" — the
    /// lowest unknown in std's declaration order, normally `'X'`.
    pub fn canonical_unknown(&self) -> Option<u64> {
        self.unknown
            .iter()
            .filter_map(|disc| self.x01.get(disc).copied())
            .min()
    }

    /// The 0/1 value plane bit for a discriminant, or `None` if std's
    /// encoding gives it none.
    pub fn value_bit(&self, disc: u64) -> Option<u64> {
        self.value_bits.get(&disc).map(|bit| u64::from(*bit))
    }

    /// What a vector stores for elements of these codes, the first at the
    /// lowest bit: its value plane and its companion.
    pub fn packed(&self, codes: &[u64]) -> (Vec<u64>, Vec<u64>) {
        let mut value = vec![0u64; codes.len().div_ceil(64).max(1)];
        for (element, &code) in codes.iter().enumerate() {
            // The value plane has the lowest bit of every code.
            value[element / 64] |= (code & 1) << (element % 64);
        }
        let companion = crate::ir::storage::companion_words(codes, &self.binary_codes());
        (value, companion)
    }

    /// The codes of the two values a bit has.
    pub(crate) fn binary_codes(&self) -> Vec<u64> {
        self.binary.iter().copied().collect()
    }

    /// The unique ordinary binary value represented by `bit` in the packed
    /// value plane. Taking the minimum keeps malformed duplicate contracts
    /// deterministic; a valid contract has exactly one value for each bit.
    pub fn binary_value(&self, bit: bool) -> Option<u64> {
        self.binary
            .iter()
            .copied()
            .filter(|disc| self.value_bits.get(disc) == Some(&bit))
            .min()
    }

    /// The contract's high-impedance value, when the domain has one.
    pub fn high_impedance_value(&self) -> Option<u64> {
        self.high_impedance.iter().copied().min()
    }
}

/// Index of a [`Signal`] in [`Design::signals`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SignalId(pub u32);

/// One scalar storage leaf. Aggregates are flattened, so a struct or array in
/// the source becomes several of these.
#[derive(Clone, Debug)]
pub struct Signal {
    /// Hierarchical path, e.g. `Counter.count`.
    pub path: String,
    /// Source declaration that created this scalar storage leaf. Flattened
    /// fields/elements and metavalue companions retain their owning port or
    /// `let` declaration so diagnostics emitted after lowering still have an
    /// authoritative source anchor.
    pub declaration_span: crate::diag::Span,
    /// Bit width; `0` means "not yet known" (a parametric width).
    pub width: u32,
    /// A `real`-typed value: the 64-bit slot holds f64 bits, and arithmetic
    /// uses the float operators.
    pub real: bool,
    /// A kernel `integer` value uses signed ABI-word comparisons/division and
    /// formatting in native testbench expressions.
    pub integer: bool,
    /// A `Char`-typed value: the slot holds a symbol (stored as its Unicode
    /// code point — an implementation detail); character literals compared or
    /// assigned to it read through the Unicode table.
    pub char: bool,
    /// A ranged numeric's value domain (`integer<left..right>`, spec 3.26): the
    /// simulation checks every settled value against it — a dynamic range
    /// assert. Plain `unsigned<N>`/`signed<N>` wrap instead (documented semantics).
    pub range: Option<(i64, i64)>,
    /// The declared initial value's bit pattern (`let v: T = 1;`), stored as
    /// low-word-first 64-bit chunks. Engines reset signals to it (VHDL-style
    /// initial values), not to zero. The vector grows with the signal width;
    /// there is no initializer-width ceiling.
    pub init: Vec<u64>,
    /// The enum type name, when this signal holds an enum value (`Logic`,
    /// `Bit`, a user FSM `State`). Lets consumers render the stored
    /// discriminant as its variant symbol (`'X'`, `Idle`) instead of a number.
    pub enum_type: Option<String>,
}

/// A combinational driver: `signal = expr` under `cond` (spec 3.14 source-order
/// override is resolved during lowering into a priority chain).
#[derive(Clone, Debug)]
pub struct Driver {
    /// The signal this driver writes.
    pub target: SignalId,
    /// Guard for a conditional write. `None` drives unconditionally.
    pub cond: Option<Expr>,
    /// The value driven onto `target`.
    pub expr: Expr,
    /// Driver context (spec 3.14): one per source process, bare concurrent
    /// statement, or port connection.
    /// Within a context later drivers override; a signal driven from several
    /// contexts folds via its type's `Resolve` impl (or errors without one).
    pub ctx: u32,
    /// The assignment this driver came from, when one statement produced it.
    /// `None` for drivers the lowering synthesized rather than read (a port
    /// connection, a metavalue companion), which have no line to point at.
    /// A dynamic range failure anchors its report here in preference to the
    /// signal's declaration.
    pub span: Option<crate::diag::Span>,
    /// The bits of a packed signal this driver writes, as `(high, low)`
    /// ranges; empty when it writes the whole signal. Only lowering reads it,
    /// to tell writers of separate elements from conflicting ones; finalized
    /// IR always has none here.
    pub part: Vec<(u32, u32)>,
}

/// An event-controlled block: on `condition`, queue `next(target) = expr`
/// (spec 3.13 next-state semantics).
///
/// Keeping this separate from [`Driver`] is the central distinction in the IR.
/// Combinational writes settle to a fixed point within a delta cycle, while
/// these compute from pre-commit state and are applied together, so
/// simultaneous updates never observe each other.
///
/// ```mermaid
/// flowchart LR
///     src["clk.rising()"] --> ev["Event(clk)"]
///     src --> old["Old(clk) == '0'"]
///     src --> cur["Current(clk) == '1'"]
///     ev --> cond["EventBlock::condition"]
///     old --> cond
///     cur --> cond
///     cond --> upd["NextUpdate:<br/>next(target) = expr"]
/// ```
#[derive(Clone, Debug)]
pub struct EventBlock {
    /// When to fire. An edge lowers to `Event(clk) && Old(clk)=='0' &&
    /// Current(clk)=='1'` rather than to a dedicated edge node.
    pub condition: Expr,
    /// The next-state writes queued when `condition` holds.
    pub updates: Vec<NextUpdate>,
    /// The driver context that lowered this block — one per source process, the
    /// same identity `Driver::ctx` carries (spec 3.14: override within a
    /// context, resolution across). Several blocks share it when one impl
    /// writes from more than one event, or when a generate loop unrolls a
    /// single clocked statement, and a partial write in a later block merges
    /// over what the earlier ones in that context left behind.
    pub ctx: u32,
}

/// One queued next-state write inside an [`EventBlock`].
#[derive(Clone, Debug)]
pub struct NextUpdate {
    /// The signal to update when the block fires.
    pub target: SignalId,
    /// Guard for a conditional update within the firing block.
    pub cond: Option<Expr>,
    /// The next-state value, computed from pre-commit state.
    pub expr: Expr,
    /// The assignment this update came from — see [`Driver::span`].
    pub span: Option<crate::diag::Span>,
    /// The bits it writes — see [`Driver::part`].
    pub part: Vec<(u32, u32)>,
}
