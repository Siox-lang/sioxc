//! Lowered design objects and flattened hardware storage.

use std::collections::HashMap;

use super::{LookupTable, ProcessIr, SourceLayout};

/// One hardware item of the instance at `path`, simulated as a process.
#[derive(Clone, Debug)]
pub struct ProceduralItem {
    /// The owning instance's hierarchical path.
    pub path: String,
    /// The item's span: the process block, the statement, or the value a port
    /// is connected to.
    pub span: crate::diag::Span,
    /// What its process does.
    pub body: ItemBody,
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
    /// signal of its own, its driver, that the lowering resolves with
    /// theirs: `(signal, contribution)`. It holds what the item last wrote.
    pub contributions: Vec<(SignalId, SignalId)>,
    /// Its instance's `inout` ports that share a parent net: `(port, net)`,
    /// the port's own signal, which nothing uses, and the net's. The item
    /// writes and reads the net.
    pub aliases: Vec<(SignalId, SignalId)>,
}

/// What the process of a [`ProceduralItem`] does.
#[derive(Clone, Debug)]
pub enum ItemBody {
    /// The `process { .. }` or the concurrent statement at the item's span.
    Source,
    /// A port connection that is not of a whole port to a whole signal.
    Connection {
        /// The assignment it is, which no statement writes: from what the
        /// port is connected to to the port, or from an output to its place.
        assignment: Box<crate::syntax::ast::Stmt>,
        /// Whether it takes no delta cycle, as VHDL has it: it selects parts
        /// or converts (`.a = x[3..0]`, `.a = signed<8>(x)`). One that
        /// computes (`.a = x + 1`) is a process of its own.
        wiring: bool,
    },
    /// A whole port connected to a whole signal: `to` has the value of `from`.
    Copy {
        /// What is written.
        to: SignalId,
        /// What it has the value of.
        from: SignalId,
    },
    /// A signal that several items drive has what their values resolve to.
    Resolution(Resolution),
}

/// How a signal gets its value from the items that drive it.
#[derive(Clone, Debug)]
pub struct Resolution {
    /// The signal.
    pub signal: SignalId,
    /// Its bits `(high, low)`, lowest first, that the same items write, and
    /// the signal that has what each of those drives. One is the value; what
    /// several drive folds through the type's `Resolve`.
    pub runs: Vec<((u32, u32), Vec<SignalId>)>,
}

/// What writes a name that a test declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TestWriter {
    /// The `process` at this span.
    Process(crate::diag::Span),
    /// The assignment at this span outside a process, a process of its own.
    Statement(crate::diag::Span),
    /// The connection at this place in [`Design::test_connections`].
    Connection(usize),
    /// The statements outside a process, where they are one process in order.
    Legacy,
}

/// The driver one process of a test has of a name the test declares, which
/// other processes or outputs of instances drive too, as VHDL has one for
/// each process that assigns a signal (IEEE 1076, 14.7.2).
#[derive(Clone, Debug)]
pub struct TestDriver {
    /// The test's path.
    pub test: String,
    /// The name it drives, as the test declares it, or the port.
    pub name: String,
    /// The process whose driver it is.
    pub writer: TestWriter,
    /// The signal of that name, which has what its drivers resolve to.
    pub net: SignalId,
    /// The signal that holds what it drives.
    pub signal: SignalId,
}

impl Design {
    /// The signals but for codes and temporaries, in the order of their paths.
    pub(crate) fn by_path(&self) -> Vec<u32> {
        let codes: std::collections::HashSet<u32> = self.meta_of.values().copied().collect();
        let mut signals: Vec<u32> = (0..self.signals.len() as u32)
            .filter(|id| !codes.contains(id) && !self.metavalue_temps.contains(id))
            .collect();
        signals.sort_by_key(|id| &self.signals[*id as usize].path);
        signals
    }

    /// The signals of `sorted`, which [`Self::by_path`] gave, that `path` is of: itself,
    /// or what is below it.
    pub(crate) fn signals_below(&self, sorted: &[u32], path: &str) -> Vec<SignalId> {
        let name = |id: &u32| self.signals[*id as usize].path.as_str();
        let from = |start: &str| &sorted[sorted.partition_point(|id| name(id) < start)..];
        let mut found: Vec<u32> = (from(path).iter().copied())
            .take_while(|id| name(id) == path)
            .collect();
        // Between `x` and `x.a` may be `x#`.
        for start in [format!("{path}."), format!("{path}[")] {
            let below = from(&start).iter().copied();
            found.extend(below.take_while(|id| name(id).starts_with(&start)));
        }
        found.sort();
        found.into_iter().map(SignalId).collect()
    }

    /// The signals that `path` is of, once the design is final.
    #[cfg(feature = "llvm")]
    pub(crate) fn signals_of(&self, path: &str) -> Vec<SignalId> {
        self.signals_below(self.signals_by_path.get_or_init(|| self.by_path()), path)
    }

    /// The layout of what is declared with `ty`, if everything that is has the same.
    #[cfg(feature = "llvm")]
    pub(crate) fn layout_for_type(&self, ty: &crate::types::Ty) -> Option<&SourceLayout> {
        let ir = &self.process_ir;
        let layout = |of: LayoutOf| match of {
            LayoutOf::Storage(storage) => ir.storages[storage].layout.as_ref(),
            LayoutOf::Local(process, local) => ir.processes[process].locals[local].layout.as_ref(),
        };
        let layouts = self.layouts_by_type.get_or_init(|| {
            let storages = (ir.storages.iter().enumerate())
                .map(|(index, storage)| (storage.ty.as_ref(), LayoutOf::Storage(index)));
            let locals = ir.processes.iter().enumerate().flat_map(|(process, of)| {
                (of.locals.iter().enumerate())
                    .map(move |(index, local)| (local.ty.as_ref(), LayoutOf::Local(process, index)))
            });
            let mut layouts = HashMap::new();
            for (ty, of) in storages.chain(locals) {
                let (Some(ty), Some(own)) = (ty, layout(of)) else {
                    continue;
                };
                let Some(known) = layouts.get_mut(ty) else {
                    layouts.insert(ty.clone(), Some(of));
                    continue;
                };
                // Same shape, declared in different places (`v: unsigned<8>` and a
                // function's `-> unsigned<8>`), is one layout: spans only anchor
                // diagnostics (#483).
                if known
                    .is_some_and(|known| layout(known).is_none_or(|known| known.kind != own.kind))
                {
                    *known = None;
                }
            }
            layouts
        });
        layout((*layouts.get(ty)?)?)
    }

    /// Whether `signal` is a procedural item's contribution to a resolved
    /// signal, or what a process of a test drives of a name of the test: an
    /// implementation plane, as a companion is.
    pub fn is_contribution(&self, signal: u32) -> bool {
        self.contributions()
            .any(|contribution| contribution == signal)
    }

    /// The signals [`Self::is_contribution`] holds for, to ask it of many.
    pub(crate) fn contributions(&self) -> impl Iterator<Item = u32> + '_ {
        (self.procedural_items.iter())
            .flat_map(|item| &item.contributions)
            .map(|(_, contribution)| contribution.0)
            .chain(self.test_drivers.iter().map(|driver| driver.signal.0))
    }
}

/// A lowered design, ready to simulate.
///
/// All its behavior is processes: what the source writes, its connections and
/// the resolution of what several of them drive.
///
/// A `Logic` vector additionally carries a discriminant companion plane, keyed
/// by [`Design::meta_of`], so `'X'` and `'Z'` survive operations that a single
/// value bit could not represent.
#[derive(Clone, Default)]
pub struct Design {
    /// Every scalar storage leaf, indexed by [`SignalId`].
    pub signals: Vec<Signal>,
    /// Every process: the hardware's items, their wiring and the tests.
    pub process_ir: ProcessIr,
    /// Driver-context labels retained from `name: process { ... }`, qualified
    /// by instance path for diagnostics and backend tracing.
    pub process_labels: HashMap<u32, String>,
    /// The hardware's processes, concurrent statements, connections and
    /// resolved signals, each of which becomes a process.
    pub procedural_items: Vec<ProceduralItem>,
    /// The computed connections of the tests' instances (`.a = x + 1`), which
    /// read what a test declares: simulated as every other connection, but
    /// lowered with the tests.
    pub test_connections: Vec<ProceduralItem>,
    /// The statements outside a test's processes that its connections are:
    /// no process runs these.
    pub test_connected: std::collections::HashSet<crate::diag::Span>,
    /// What a generate with instances builds in a test whose statements
    /// outside its processes run in order, by the generate's place.
    pub(crate) test_generates: HashMap<crate::diag::Span, Vec<crate::syntax::ast::Stmt>>,
    /// A generic root was lowered without values for its parameters (`check`
    /// analysing a library on its own), so parts of it may not fold.
    pub parametric: bool,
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
    /// (waveforms) hide these too, as they do a net of `testbench_drives`.
    pub metavalue_temps: std::collections::HashSet<u32>,
    /// A signal that only a port connection wrote, or an `inout` port's own
    /// -> the signal it is connected to, which holds its value: see
    /// [`Design::stored`].
    pub connected: HashMap<u32, u32>,
    /// A testbench name several DUT outputs drive (`let line: Logic;` on two
    /// tristate drivers), keyed by its path: the net their drivers resolve
    /// on, which the testbench reads in place of any one output.
    pub testbench_nets: HashMap<String, SignalId>,
    /// A DUT input that a connection converts for: the signal the testbench
    /// drives in its place (`Tb.step#`, of the type of its own `step`), or
    /// `None` where another DUT's output drives it.
    pub testbench_drives: HashMap<u32, Option<SignalId>>,
    /// What each process of a test drives of a name the test declares that
    /// has other sources too: the name is the net of `testbench_nets` they
    /// resolve on.
    pub test_drivers: Vec<TestDriver>,
    /// The block that another simulator hosts, which writes its inputs.
    pub outside: Option<super::OutsideBlock>,
    /// The assignments a test executable runs as one process, across delta
    /// cycles ([`groups`](super::groups)).
    #[cfg_attr(not(feature = "llvm"), allow(dead_code))]
    pub(crate) run_as_one: Vec<super::groups::Group>,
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
    /// [`Design::callers`], computed once the design is final.
    pub(crate) callers:
        std::sync::OnceLock<(Vec<crate::diag::Span>, HashMap<crate::diag::Span, u32>)>,
    /// The signals but for codes and temporaries, in the order of their paths,
    /// computed once the design is final.
    #[cfg(feature = "llvm")]
    pub(crate) signals_by_path: std::sync::OnceLock<Vec<u32>>,
    /// [`Design::layout_for_type`] of each type, computed once the storages and
    /// locals are final.
    #[cfg(feature = "llvm")]
    pub(crate) layouts_by_type: std::sync::OnceLock<HashMap<crate::types::Ty, Option<LayoutOf>>>,
}

/// What has a layout: a storage, or a local of a process, each by its place.
#[cfg(feature = "llvm")]
#[derive(Clone, Copy, Debug)]
pub(crate) enum LayoutOf {
    Storage(usize),
    Local(usize, usize),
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

    /// Whether a vector anywhere in `layout` has elements whose default is a
    /// metavalue (`unsigned<8>` starts at all `'U'`), which the value bits of
    /// the vector alone do not tell.
    pub(crate) fn default_holds_codes(&self, layout: &crate::ir::SourceLayout) -> bool {
        use crate::ir::LayoutKind;
        match &layout.kind {
            LayoutKind::Packed {
                field: 1,
                family,
                element_enum: Some(element),
                element: None,
                ..
            } => {
                !family.is_empty()
                    && !self.new_defaults.contains_key(family)
                    && self.logic_encodings.get(element).is_some_and(|encoding| {
                        let default = self.new_defaults.get(element).copied().unwrap_or(0);
                        !encoding.binary.contains(&default)
                    })
            }
            LayoutKind::Packed {
                element: Some(element),
                ..
            } => self.default_holds_codes(element),
            LayoutKind::Array { element, .. } => self.default_holds_codes(element),
            LayoutKind::Struct { fields, .. } => {
                (fields.iter()).any(|field| self.default_holds_codes(&field.layout))
            }
            _ => false,
        }
    }

    /// The number the source gives the variant of `name` stored as `code`.
    pub fn enum_number(&self, name: &str, code: u64) -> u64 {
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

/// Whether `signals`, the elements of an array, are read and written by the
/// same code but for which of them it is: one element's signal is then found
/// by its index as the simulation runs.
pub fn elements_alike(design: &Design, signals: &[SignalId]) -> bool {
    let facts = |id: SignalId| {
        let signal = design.signals.get(id.0 as usize)?;
        let own = !design.meta_of.contains_key(&id.0);
        own.then_some((signal.width, signal.integer, signal.real, signal.range))
    };
    let first = signals.first().and_then(|first| facts(*first));
    signals.len() > 1 && first.is_some() && signals.iter().all(|signal| facts(*signal) == first)
}
