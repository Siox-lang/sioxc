//! Siox frontend lowering into the language-neutral digital IR.
//!
//! This module is the only large IR component allowed to depend on Siox AST
//! details. The surrounding modules define and transform backend-facing data.

use super::*;

mod block_locals;
mod body;
mod calls;
mod collect;
mod composites;
mod control;
mod diagnostics;
mod element_order;
mod element_writers;
mod expressions;
mod hardware;
mod initializers;
mod item_writes;
mod layout;
mod metavalue;
mod operators;
mod resolution;
mod source_aggregates;
mod source_array_ops;
mod source_bindings;
mod source_calls;
mod source_operators;
mod source_places;
mod source_processes;
mod source_values;
mod values;
mod writes;

/// A design ready to simulate: signals, combinational drivers, and event blocks.
/// `(operator, left type, right type, span)` for an unmatched operator.
type BadOperator = (String, String, Option<String>, crate::diag::Span);

/// Lower the elaborated design into simulation IR, with no testbench.
/// Relative file-read paths resolve against the current working directory
/// (see [`lower_in`] to set a source-relative base directory and to lower a
/// test plan).
pub fn lower(
    modules: &[Module],
    resolved: &Resolved,
    typed: &crate::types::Typed,
    hier: &Hierarchy,
    sink: &mut DiagnosticSink,
) -> Design {
    let base = std::path::Path::new("");
    lower_in(modules, resolved, typed, hier, None, sink, base, false).0
}

/// Lower the design, its hardware and then the tests of `plan`, with
/// `base_dir` as the root that relative `read<T>` paths resolve against (the
/// design's source directory), so a program that bakes in a data file works
/// regardless of the working directory. With `keep_calls`, for a debug
/// build, each source call stays a call a debugger stops in.
///
/// Every process is lowered one way, to a CFG: the hardware's items first,
/// since what each writes decides how its signals resolve, then the
/// testbench's. The second result is why the scheduler's view of the
/// processes could not be built, if it could not.
#[allow(clippy::too_many_arguments)]
pub fn lower_in(
    modules: &[Module],
    resolved: &Resolved,
    typed: &crate::types::Typed,
    hier: &Hierarchy,
    plan: Option<&crate::testbench::TestPlan>,
    sink: &mut DiagnosticSink,
    base_dir: &std::path::Path,
    keep_calls: bool,
) -> (Design, Result<(), String>) {
    let procedures = source_processes::Procedures::new(modules, resolved, typed, hier, keep_calls);
    let mut design = lower_hardware(modules, resolved, hier, &procedures, sink, base_dir);
    let tests = procedures.lower_tests(plan, &mut design, sink);
    (design, tests)
}

/// The hardware of the design: its signals, its wiring and its items.
fn lower_hardware(
    modules: &[Module],
    resolved: &Resolved,
    hier: &Hierarchy,
    procedures: &source_processes::Procedures<'_>,
    sink: &mut DiagnosticSink,
    base_dir: &std::path::Path,
) -> Design {
    let mut l = Lowering::new(sink, resolved);
    l.expr_types = hier.expr_types.clone();
    l.literal_elements = hier.literal_elements.clone();
    l.promotions = hier.promotions.clone();
    l.conversions = hier.conversions.clone();
    l.covered_matches = hier.covered_matches.clone();
    l.base_dir = base_dir.to_path_buf();
    l.out.base_dir = base_dir.to_path_buf();
    // Enum discriminants first: `collect` folds constants, and a constant may
    // *be* a variant (`const M: Mode = Mode::Fast;`). Populating the map
    // afterwards left the fold with nothing to look the variant up in, so the
    // constant never entered the tables and every read of it reported the
    // name as unknown.
    l.enum_variants = enum_discriminants(modules, &l.free_fns);
    l.free_fns.set_enum_numbers(l.enum_variants.clone());
    l.enum_first_disc = enum_first_discriminants(modules, &l.free_fns);
    // The type tables that read only the source come before `collect` too:
    // a module constant's aggregate is laid out by them, and folded with
    // them empty an enum field was opaque and its `'1'` never resolved,
    // where the same constant in an impl, folded later, worked (#702).
    {
        let enums = enum_index(modules, &l.free_fns);
        for (name, e) in &enums {
            if let Some(b) = enum_base_name(e, &enums, &l.free_fns) {
                l.enum_bases.insert(name.clone(), b);
            }
        }
        l.out.enum_bases = l.enum_bases.clone();
    }
    l.enum_reprs = enum_reprs(modules, &l.free_fns);
    l.array_families = array_families(modules, &l.free_fns);
    l.free_fns.set_vectors(l.array_families.clone());
    l.collect(modules);
    l.report_unpackable_enum_families();
    l.out.logic_encodings = l.logic_encodings.clone();
    l.new_defaults = l.enum_first_disc.clone();
    l.new_defaults.extend(l.compute_new_defaults());
    l.out.new_defaults = l.new_defaults.clone();
    // Reverse each enum's variant map (name -> disc) into disc -> symbol, so
    // consumers can render stored discriminants symbolically.
    l.out.enum_syms = l
        .enum_variants
        .iter()
        .map(|(ty, vars)| {
            (
                ty.clone(),
                vars.iter().map(|(sym, &d)| (d, sym.clone())).collect(),
            )
        })
        .collect();
    // Record what each family's elements are, so a consumer that sees only
    // the finished `Design` (the testbench emitter) can type a bit of a
    // packed vector the same way lowering does.
    for family in &l.array_families {
        if let Some(element) = l.array_element_enum(family) {
            l.out
                .array_element_of_family
                .insert(family.clone(), element);
        }
    }
    // Retain concrete declaration shapes even when no instance flattens that
    // type into signals. Procedural locals and returned values consume this
    // metadata instead of deriving a second representation from struct ASTs.
    for declaration in modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            ast::Item::Struct(declaration) if declaration.params.params.is_empty() => {
                Some(declaration)
            }
            _ => None,
        })
    {
        let Some(definition) = resolved.declared(declaration.name.span) else {
            continue;
        };
        let key = l.free_fns.struct_decl_key(&declaration.name);
        let ty = ast::Type::Path(ast::Path {
            segments: vec![ast::Ident {
                text: key,
                span: declaration.name.span,
            }],
            span: declaration.name.span,
        });
        let layout = l.source_layout(&ty, &HashMap::new());
        if layout.packed_width().is_some() {
            l.out.type_layouts.insert(definition, layout);
        }
    }
    // The entity types that appear in the elaborated hierarchy, in first-seen
    // order, deduplicated. Each entity's parameters are taken from its first
    // instance, so `unsigned<W>` lowers with the instance's concrete `W`.
    let mut seen = Vec::new();
    for inst in &hier.instances {
        if !seen.contains(&inst.entity_id) {
            seen.push(inst.entity_id);
            l.entity_params.entry(inst.entity_id).or_insert_with(|| {
                inst.params
                    .iter()
                    .filter_map(|(n, v)| match v {
                        // The 64-bit pattern, as lowering's words hold it.
                        crate::elab::ParamValue::Int(i) => Some((n.clone(), *i as i64)),
                        crate::elab::ParamValue::Unknown => None,
                    })
                    .collect()
            });
        }
    }
    // Hierarchy owns the authoritative result of generate elaboration. Keep
    // its per-parent instance-array facts keyed by the same dotted paths IR
    // uses while recursively lowering bodies.
    for &root in &hier.roots {
        let path = hier.root_path(root);
        l.collect_instance_array_facts(hier, root, &path);
    }
    // Lower only the selected root designs. Their
    // sub-instances (and a testbench's DUTs) are lowered recursively from there,
    // each per-instance, so no entity is lowered standalone by type.
    let mut roots = Vec::new();
    for &r in &hier.roots {
        let ent = hier.instance(r).entity_id;
        if !roots.iter().any(|(id, _)| *id == ent) {
            roots.push((ent, hier.root_path(r)));
        }
    }
    for (entity, path) in &roots {
        l.lower_entity(*entity, path);
    }
    // The items as processes, in an arena of their own until the wiring
    // they are resolved with is lowered.
    let mut item_ir = ProcessIr::default();
    let items = procedures.lower_items(&l.out, &mut item_ir);
    l.read_item_facts(&item_ir, &items, procedures);
    l.report_depth_exceeded();
    l.report_bad_operators();
    l.report_bad_conversions();
    l.report_unresolved_names();
    l.report_unelaborated_instance_uses();
    l.report_unsupported_exprs();
    l.lint_possible_latches();
    l.split_procedural_contributions();
    l.prepare_test_input_metavalues(modules, hier);
    l.combine_element_writers();
    l.report_clocked_conflicts();
    l.report_item_conflicts();
    l.resolve_driver_contexts();
    l.propagate_metavalues();
    // Finalized write/guard roots join their operands before representation
    // passes. Reconstruction, literal resolution and lookup recognition all
    // operate on the same dependency-ordered canonical arena.
    hardware::canonicalize_draft(hier, &l.out, &mut l.hardware, l.source_values.get_mut());
    hardware::canonicalize_draft(hier, &l.out, &mut l.combined, l.source_values.get_mut());
    l.reconstruct_reads();
    l.separate_fed_elements();
    l.lint_combinational_loops();
    l.lint_procedural_loops();
    l.lint_undriven_outputs();
    l.lint_unused_signals();
    // What the lints read of the elements apart is read.
    l.combined = HardwareDraft::default();
    // Resolve any logic literal that no typed context claimed to its position
    // in std's default logic type, so the IR the backends consume carries only
    // `Const`s — no raw chars, no compiler-side value table.
    l.normalize_logic_literals();
    l.start_ranges_in_range();
    l.compact_source_lookups();
    l.source_values.get_mut().retain_reachable(&mut l.hardware);
    let mut process_ir = hardware::lower(
        hier,
        &l.out,
        &l.hardware,
        l.source_values.into_inner().ir,
        l.sink,
    );
    // The items' processes follow the wiring's.
    let (_, _, first) = process_ir.append(item_ir);
    source_processes::finish_items(&l.out, &mut process_ir, first as usize, &items);
    l.out.process_ir = process_ir;
    // Values and CFGs now own every normalized write. Release source trees
    // before allocating the derived compatibility view, rather than holding
    // three complete behavior representations at the projection peak.
    drop(l.hardware);
    // Backend compatibility forms are always a projection of canonical CFGs,
    // not the source normalization draft. Failed source expressions remain in
    // Process IR for validation; the compiler reports projection failure.
    l.out.parametric = l.parametric_unknown.get();
    if let Err(error) = derive_scheduler_forms(&mut l.out) {
        if !l.sink.has_errors() && !l.out.parametric {
            let diagnostic = crate::diag::Diagnostic::error(format!(
                "cannot construct the hardware scheduler view from canonical source CFGs: {error}"
            ))
            .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
            .at(error.span);
            l.sink.emit(diagnostic);
        }
    }
    l.out
}

/// Source normalization state, confined to this lowering pass. Resolution and
/// metavalue lowering need ordered guarded writes before constructing CFGs;
/// these drafts are never executable products or published in `Design`.
#[derive(Default)]
struct HardwareDraft {
    drivers: Vec<Driver>,
    event_blocks: Vec<EventBlock>,
    /// Source scope for context-owned implementation temporaries, including
    /// constant helpers that have neither a hierarchical path nor signal reads.
    context_paths: HashMap<u32, String>,
}

/// Stored bits folded from source values, by value and width: what
/// `Lowering::constant_bits` gave, or `None` where it did not fold.
type FoldedBits = HashMap<(ProcessValueId, u32), Option<Vec<u64>>>;

/// Lowers one elaborated hierarchy to a [`Design`].
///
/// Most fields are registries built before the walk so lowering can
/// resolve a name it has not reached yet; the `locals`/`local_*` maps
/// are instead scoped to the single entity being lowered.
struct Lowering<'a> {
    /// Where lowering diagnostics are emitted.
    sink: &'a mut DiagnosticSink,
    /// Name resolution results, for definition lookup.
    resolved: &'a Resolved,
    /// Checked expression types from Stage 4, keyed by span.
    expr_types: HashMap<crate::diag::Span, crate::types::Ty>,
    /// The element enum each string literal of a vector spells out.
    literal_elements: HashMap<crate::diag::Span, crate::resolve::DefId>,
    /// Operands of mixed numeric operations that widen (spec 3.17), by span.
    promotions: HashMap<crate::diag::Span, crate::types::Ty>,
    /// Values an `impl Into` converts where stored.
    conversions: HashMap<crate::diag::Span, crate::types::Conversion>,
    /// Matches the checker proved complete without a `_` arm.
    covered_matches: std::collections::HashSet<crate::diag::Span>,
    /// Operands being widened now: their source value is lowered as written.
    widening: std::cell::RefCell<HashSet<crate::diag::Span>>,
    /// Root for relative compile-time file reads (the source directory).
    base_dir: std::path::PathBuf,
    /// Signals given a default by a match wildcard arm — excluded from the
    /// possible-latch lint even though their lowered drivers are conditional.
    lint_defaulted: std::collections::HashSet<u32>,
    /// Entity declarations by definition identity.
    entities: HashMap<DefId, &'a ast::EntityDecl>,
    /// Entity identity to its impl bodies, for recursive hierarchy
    /// lowering.
    impls: HashMap<DefId, Vec<&'a ast::ImplDecl>>,
    /// Inherent implementations keyed by their complete nominal type. Unlike
    /// `impls`, which groups entity bodies by declaration id for recursive
    /// hierarchy lowering, this must distinguish applied views that share a
    /// view declaration leaf but have different backing structs.
    inherent_impls: HashMap<String, Vec<&'a ast::ImplDecl>>,
    /// Trait name -> its declaration, for the defaulted methods an
    /// implementing type inherits (spec 3.20: a trait body is a contract, and
    /// a method *with* a body is a default the impl may omit — which the type
    /// checker already allows, so dispatch has to find it).
    trait_decls: HashMap<String, &'a ast::TraitDecl>,
    /// Type head -> the traits it implements, for that fallback.
    implemented_traits: HashMap<String, Vec<String>>,
    /// Entity name -> its instance's concrete parameter values.
    entity_params: HashMap<DefId, HashMap<String, i64>>,
    /// Enum name -> variant name -> discriminant value.
    enum_variants: HashMap<String, HashMap<String, u64>>,
    /// Enum name -> discriminant of its *first* (declaration-order) variant,
    /// the derived `new()` default (VHDL `T'LEFT`): an uninitialized enum signal
    /// powers on holding this value, so it is always a valid member of the type.
    enum_first_disc: HashMap<String, u64>,
    /// Type name -> its `impl New for T` default value (a constant `new()`
    /// body), the uninitialized value a signal of that type powers on to. Beats
    /// the structural first-variant default. (`New for Logic` -> `'U'`.)
    new_defaults: HashMap<String, u64>,
    /// Source-owned multi-valued logic semantics, keyed by every enum identity
    /// in the implementing enum's nominal derivation family.
    logic_encodings: HashMap<String, LogicEncoding>,
    /// Struct name -> its declaration (for flattening struct signals).
    structs: HashMap<String, &'a ast::StructDecl>,
    /// Named, storage-free directional views.
    views: HashMap<String, &'a ast::ViewDecl>,
    /// View name -> per-leaf directions.
    view_dirs: HashMap<String, HashMap<String, ast::Direction>>,
    /// Enum name -> its bit width (repr, or bits for the variant count).
    enum_reprs: HashMap<String, u32>,
    /// Enum name -> base enum name (derivation chain, enums only).
    enum_bases: HashMap<String, String>,
    /// (trait name, target type) -> the impl's fns with the impl's declared
    /// rhs type (the `integer` in `impl Add<integer> for T`; `None` reads as
    /// `Self`). Overloads select by that rhs, or the fn's rhs parameter type.
    op_impls: OperatorImpls<'a>,
    /// Generic implementations whose target is an unconstrained scalar array.
    /// Nominal array families forward these when their element satisfies the
    /// implementation's constraint.
    blanket_array_impls: HashMap<String, String>,
    /// Literal suffix -> (target type, fn), for suffix inlining.
    suffix_impls: HashMap<String, (String, &'a ast::FnDecl)>,
    /// Module-level and static associated functions, inlined at call sites /
    /// const-evaluated without collapsing namespaced free functions by leaf.
    free_fns: FunctionIndex<'a>,
    /// Inline depth guard (recursive fns must const-fold; runaway inlining
    /// stops here).
    inline_depth: std::cell::Cell<u32>,
    /// The methods (`(type, "lt")`) being inlined. Inside a comparison
    /// method, the comparison it answers is the built-in one.
    inlining_methods: std::cell::RefCell<Vec<(String, String)>>,
    /// Structs whose fields are currently being expanded, so a cyclic
    /// derivation terminates instead of overflowing the stack.
    expanding_structs: std::cell::RefCell<std::collections::HashSet<String>>,
    /// Functions whose inlining hit the depth guard. Lowering runs behind
    /// `&self`, so the diagnostic is recorded here and flushed by `lower`
    /// instead of silently leaving an `Unknown` in the driver.
    depth_exceeded: std::cell::RefCell<Vec<(String, crate::diag::Span)>>,
    /// The bound of a loop the item being lowered cannot unroll: the item is
    /// then simulated as a procedural process (`Design::procedural_items`).
    procedural_loop: std::cell::Cell<Option<crate::diag::Span>>,
    /// Set when an unbound generic parameter left a value `Unknown`: a
    /// generic root analysed on its own, whose projection is then incomplete
    /// by construction rather than wrong.
    parametric_unknown: std::cell::Cell<bool>,
    /// Signals a procedural item writes, for the undriven-output lint.
    procedural_driven: HashSet<u32>,
    /// The driver context of each procedural item, as
    /// `Design::procedural_items` has them.
    item_contexts: Vec<u32>,
    /// What each procedural item writes and reads, found from its process
    /// (`read_item_facts`): the lints read it beside the drivers.
    item_facts: Vec<crate::ir::item_facts::ItemFacts>,
    /// The contexts of the drivers that stand for a procedural item's
    /// contribution to a resolved signal: the lints read the item's own
    /// writes.
    standin_contexts: HashSet<u32>,
    /// The drivers of elements that were combined into one driver of their
    /// signal, moved aside, and the contexts of the combinations: the loop
    /// lint reads elements apart.
    combined: HardwareDraft,
    combined_contexts: HashSet<u32>,
    /// Each instance's `inout` ports that share a parent net, as the port's
    /// own signal and that net's: its procedural items write and read the
    /// net, as its drivers do.
    port_aliases: HashMap<String, Vec<(SignalId, SignalId)>>,
    /// Loop bounds already warned about (one W-P019 per bound).
    procedural_bounds: HashSet<crate::diag::Span>,
    /// Recursive calls already reported to have no end (one E-P015 a call).
    endless_calls: HashSet<crate::diag::Span>,
    /// Arena-owned values bound by source functions and lexical locals.
    source_values: std::cell::RefCell<source_values::SourceValues>,
    /// Operands hoisted out of a per-element metavalue unroll by a helper that
    /// holds only `&self` -- resolution folding and the two partial-write
    /// helpers. Those cannot append a signal themselves, so they hoist here and
    /// the `&mut self` caller drains it with [`Lowering::flush_meta_temps`]
    /// immediately afterwards. Nothing may create a signal in between: the
    /// hoisted expressions already carry the ids they were promised.
    ///
    /// Left non-hoisting between those windows, so any other caller keeps the
    /// fully inlined lowering.
    meta_temps: std::cell::RefCell<MetaTemps>,
    /// Packed signal -> the enum of its elements and the bits each takes, for a
    /// plain array of elements wider than a bit. They are whole codes, so
    /// nothing about them is in a companion. `array_element_enums` has the
    /// signals that hold a value bit per element.
    code_elements: HashMap<u32, (String, u32)>,
    /// Packed signal -> the layout of its elements and the bits each takes,
    /// for an array of vectors or structs, each element in a field as
    /// `storage::stored_leaves` lays it out. It has no companion either.
    composite_elements: HashMap<u32, (SourceLayout, u32)>,
    /// Such signals whose vectors hold metavalues no hardware write gives
    /// them: a testbench writes them, or they start with one.
    composite_inputs: std::collections::HashSet<u32>,
    /// A computed comparison operand's codes (`(a or b) != a`), by the
    /// operand's canonical value.
    compare_companions: HashMap<ProcessValueId, source_values::ComputedCodes>,
    /// Value names that resolved to nothing while lowering. Name
    /// resolution deliberately leaves plain value identifiers to later
    /// stages, and this is the stage that knows every signal, constant
    /// and parameter — so an unmatched name here is a genuine typo. It
    /// used to become a silent `Unknown`, which `check` reported as ok
    /// and a build reported as "driver 0 contains an Unknown".
    unresolved_names: std::cell::RefCell<Vec<(String, crate::diag::Span)>>,
    /// Constants already reported as not folding (E-P021): a read of one is
    /// not reported again as an unknown name (#636).
    unfolded_constants: std::collections::HashSet<String>,
    /// The event-controlled `if` being lowered without an `else`: its edge
    /// (with every enclosing condition) and the block-scope depth it opens
    /// at. A block local from outside it, written in it by any statement,
    /// holds only with that guard ([`Self::store_block_local`]).
    edge_guard: std::cell::RefCell<Option<(Expr, usize)>>,
    /// Lexical, storage-free values declared by `let` inside a hardware block.
    /// Each assignment replaces the binding with an expression (a conditional
    /// assignment becomes a `Select`), so event blocks retain next-state
    /// semantics for signals while their local values update immediately.
    block_scopes: std::cell::RefCell<Vec<HashMap<String, BlockLocal>>>,
    /// Field/index expressions with no hardware form. Recorded here with the
    /// source spelling, which the IR no longer has by the time validation sees
    /// an `Unknown`.
    unsupported_exprs: std::cell::RefCell<Vec<(String, crate::diag::Span)>>,
    /// Concrete instance-array shapes from hierarchy elaboration, keyed by
    /// the owning instance's dotted IR path.
    instance_array_facts: HashMap<String, Vec<crate::elab::InstanceArrayFact>>,
    /// Each instance's children as elaboration built them, keyed by the same
    /// dotted path: a generate `if` lowering cannot fold follows these (#624).
    built_children: HashMap<String, std::collections::HashSet<String>>,
    /// Dotted path of the body currently being lowered.
    cur_instance_path: String,
    /// Reads of declared slots omitted by the active generate conditions.
    /// Expression lowering is intentionally `&self`, so these are collected
    /// through interior mutability and emitted after the design is lowered.
    unelaborated_instance_uses: std::cell::RefCell<Vec<UnelaboratedInstanceUse>>,
    /// The receiver signal bound to `self` while inlining a method body, so a
    /// `self::event`/`self::old` sysattr in the body resolves to the receiver's
    /// signal (the `ClockLike` edge methods are defined this way in std).
    self_signal: std::cell::Cell<Option<SignalId>>,
    /// The same for a receiver that is an element of a packed signal.
    self_part: std::cell::Cell<Option<(SignalId, ElementSpan)>>,
    /// Type-family of each generic-fn parameter during inlining (param name ->
    /// the concrete argument's family), so operator dispatch in the body uses
    /// the caller's type (e.g. signed's signed `Ord`, not the kernel compare).
    param_types: std::cell::RefCell<HashMap<String, String>>,
    /// Parameters of the function currently being inlined whose *declared*
    /// type is the kernel `integer`.
    ///
    /// Signedness of an operation is decided from the recorded type of its
    /// operand expressions, and a free function's body is type-checked with
    /// no parameters in scope, so every use of a parameter records as
    /// `Ty::Error`. `if v < 0` inside `fn f(v: integer)` therefore compiled to
    /// an *unsigned* comparison: `abs(n)` returned `n` for every negative `n`,
    /// and `min`/`max` picked the wrong side — in hardware only, since the
    /// testbench evaluates the body in C where the values are signed.
    param_integers: std::cell::RefCell<HashSet<String>>,
    /// A bound parameter's width, alongside its family in `param_types`. The
    /// family alone let the body dispatch `signed`'s operators while
    /// `self::length` inside them fell back to 1, so the sign-bit test shifted
    /// by 0 and `abs(-5)` returned 251.
    param_widths: std::cell::RefCell<HashMap<String, u32>>,
    /// What a function's `let`s registered in `param_types`, `param_widths`
    /// and `param_integers`, undone when their block ends. A local is typed
    /// like a parameter: without it `m < 0` on a `let m: signed` compared
    /// unsigned, in hardware only.
    local_type_saves: std::cell::RefCell<Vec<LocalTypeSave>>,
    /// Lexical aggregate shapes beside canonical leaf bindings. These are
    /// source normalization context, not a second executable representation.
    source_shapes: std::cell::RefCell<Vec<source_bindings::SourceShapeFrame>>,
    /// Statement-call arguments own values or captured writable locations,
    /// never caller ASTs. Pure call shape scopes isolate these bindings.
    source_calls: Vec<source_calls::SourceCallFrame>,
    /// Module-level integer constants (`const N: integer = 4`).
    consts: HashMap<String, i64>,
    /// Exact literal values for module constants, including values wider than
    /// the signed width/parameter evaluator can represent.
    const_values: HashMap<String, Expr>,
    /// Constant lookup tables (`const TAB: [unsigned<8>; 4] = [..]`), whose
    /// elements are folded individually. `const_values` holds one scalar
    /// per name and has no room for a sequence, so an indexed read of a
    /// const array used to find nothing and lower to `Unknown`.
    const_arrays: HashMap<String, Vec<Expr>>,
    /// The stored layout of each folded constant of an array or struct type,
    /// by its key: what a read of a part of it at a run-time index is.
    const_layouts: HashMap<String, SourceLayout>,
    /// Stored bits folded from source values, by value and width, kept while
    /// a constant table is folded into a lookup: its elements' leaves are
    /// slices of one value joined from all of them, which a fold of each
    /// leaf folded anew. `None` otherwise.
    folded_bits: std::cell::RefCell<Option<FoldedBits>>,
    /// A literal constant table's left label and direction (`[1..4]` is
    /// `(1, true)`, `[3..0]` is `(3, false)`): its values are in written
    /// order, from `'left` (#619).
    const_array_bounds: HashMap<String, (i64, bool)>,
    /// Module-level `real` constants (`const PI: real = 3.14159...`).
    consts_real: HashMap<String, f64>,
    /// Module-level range constants (`const BYTE: range = 7..0`), as written
    /// (left, right) so direction is preserved.
    const_ranges: HashMap<String, (i64, i64)>,
    /// Type aliases (`type Word = unsigned<32>`).
    aliases: HashMap<String, ast::Type>,
    /// The active entity's width environment (consts + instance params),
    /// for const-evaluating slice bounds during expression lowering.
    cur_env: HashMap<String, i64>,
    /// The active entity's type-parameter bindings (`T -> unsigned<8>` for a
    /// generic entity `Buf<unsigned<8>>`), substituted into port/signal types.
    cur_type_env: HashMap<String, ast::Type>,
    /// The stack of entity names currently being lowered (`lower_body`), so a
    /// sub-instance that would re-enter an entity already on the stack is
    /// skipped instead of recursing forever. The elaborator has already
    /// emitted the `cyclic instantiation` diagnostic; this just keeps lowering
    /// from overflowing on the same cycle (best-effort, spec cross-cutting).
    lower_stack: Vec<DefId>,
    /// Plain (non-bus-mode, non-`inout`) `out` port signals, for the
    /// undriven-output warning after all drivers are collected.
    plain_out_ports: Vec<SignalId>,
    /// Internal `let` signals with no initializer, in a non-`#[test]` entity —
    /// they must be driven, so an undriven one is a forgotten assignment.
    undriven_lets: Vec<SignalId>,
    /// Signals named only in a generate `if` branch lowering did not take:
    /// a signal of that branch (`tap.seen`, `syntax::generate`) exists but is
    /// never built, so it is not a forgotten assignment.
    unbuilt: std::collections::HashSet<u32>,
    /// The vector each signal of [`Self::separate_fed_elements`] is part of.
    element_of: HashMap<u32, u32>,
    /// Internal component locals eligible for W-P003. Test/top locals are
    /// externally observed by the runner and deliberately excluded.
    unused_lets: Vec<SignalId>,
    /// The design being built; returned once the walk completes.
    out: Design,
    /// Private, non-executable source writes while their representation is
    /// being normalized. Finalization lowers these once into canonical CFGs.
    hardware: HardwareDraft,
    /// Signal name -> id, valid while lowering a single entity.
    locals: HashMap<String, SignalId>,
    /// Local name -> its enum type name (operator-impl operands).
    local_enum: HashMap<String, String>,
    /// Local name -> its struct type name (multi-signal operands/targets).
    /// Applied views store the view name here so method dispatch uses the
    /// view's nominal interface rather than the backing struct.
    local_struct: HashMap<String, String>,
    /// Local name -> its backing struct representation. This differs from
    /// `local_struct` for an applied view (`Controller Bus`): methods dispatch
    /// on `Controller`, while reads of the aggregate bind all fields of `Bus`.
    local_struct_repr: HashMap<String, String>,
    /// Locals of the symbol base type `Char`.
    local_char: std::collections::HashSet<String>,
    /// Array-typed locals -> their ordered element indices (whole-array
    /// assignment and string literals expand per element).
    local_array: HashMap<String, Vec<i64>>,
    /// Binary operators where the left operand's type has `Operator` impls but
    /// none accepts the right operand. For an aggregate struct there is no
    /// builtin arithmetic to fall back to, so the expression produced nothing
    /// and the assignment it fed was silently dropped.
    bad_operators: std::cell::RefCell<Vec<BadOperator>>,
    /// Conversions `T(x)` where `T` names a real struct/enum but no `From`
    /// impl and no derivation connects it to the argument's type. Lowering
    /// left an `Unknown`, which surfaced at the very end as "contains an
    /// Unknown (unlowered) expression" with no code and no span.
    bad_conversions: std::cell::RefCell<Vec<(String, Option<String>, crate::diag::Span)>>,
    /// Locals whose element type is an entity (`let stage: [Inc; 3]`), so an
    /// out-of-range element can be named an instance the way the `types` check
    /// names it rather than being called an array element.
    instance_arrays: HashSet<String>,
    /// Out-of-range constant indices already reported, keyed by
    /// (array, index, span start). One source index is visited once per
    /// generate iteration, so without this a loop reports the same element
    /// as many times as the loop is long.
    reported_oob: HashSet<(String, i64, u32)>,
    /// Generated dead assignments already reported, keyed by the two source
    /// sites and the concrete target after loop/parameter substitution. The
    /// same entity body may be lowered for several instances; diagnostics are
    /// source facts and must not repeat per instance.
    reported_generated_dead_assignments: HashSet<(crate::diag::Span, crate::diag::Span, String)>,
    /// The assignment statement being lowered, so the drivers and next-state
    /// updates it produces can carry it without every construction site
    /// having to be handed one. `None` outside statement lowering — the
    /// drivers synthesized there answer to no source line.
    cur_span: Option<crate::diag::Span>,
    /// The active driver context (bumped per process/concurrent statement or
    /// connection).
    cur_ctx: u32,
    /// The last driver context handed out. A context that ends restores
    /// `cur_ctx`, but its number stays taken.
    last_ctx: u32,
    /// Driver context -> the source site that created it (a port connection's
    /// value expression). Lets the conflicting-driver error point at each
    /// contributing connection instead of naming only the signal.
    ctx_span: HashMap<u32, crate::diag::Span>,
    /// Signal -> declared type name (enum / unsigned / signed), for Resolve lookup.
    sig_type: HashMap<u32, String>,
    /// Nominal array families (`struct F([Logic])`). Unsigned and signed are
    /// just the first two; the family set is read from declarations.
    array_families: std::collections::HashSet<String>,
    /// Numeric-vector locals -> the family name, for operator-impl dispatch
    /// (kernel `integer`/`real` keep builtin operators; unsigned/signed live in std).
    local_numeric: HashMap<String, String>,
}

/// One local's earlier entries in the parameter type tables: its name, family,
/// width and kernel-integer flag before its `let` replaced them.
type LocalTypeSave = (String, Option<String>, Option<u32>, bool);

/// A lowered value: a scalar expression, or one expression per struct field
/// (a struct-typed value has no single-signal representation).
#[derive(Clone, Debug)]
enum Val {
    /// A single-signal value.
    Scalar(Expr),
    /// A struct value, as one expression per flattened field.
    Fields(Vec<(String, Expr)>),
}

/// One suffix in a flattened aggregate access. Keeping the source expression
/// for an index lets a runtime access expand into a mux or gated writes over
/// the concrete leaf signals.
#[derive(Clone, Copy)]
pub(super) enum AccessStep<'e> {
    /// A named field step (`pkt.data`).
    Field(&'e str),
    /// A subscript step (`xs[i]`). The source expression is kept so a
    /// runtime index can still be lowered to a mux.
    Index(&'e ast::Expr),
}

/// One candidate leaf of a runtime-indexed write. A dynamic write
/// lowers to a gated update per candidate, each guarded by the `hit`
/// condition that selects it.
enum DynamicWriteTarget {
    /// The whole signal is the leaf.
    Whole {
        /// Signal written when `hit` holds.
        signal: SignalId,
        /// Condition selecting this leaf.
        hit: Expr,
    },
    /// One checked element of a packed storage leaf.
    PackedElement {
        /// Packed signal the element lives in.
        signal: SignalId,
        /// Constant or runtime position of the element within that signal.
        position: Expr,
        /// Condition selecting this packed leaf through enclosing arrays.
        hit: Expr,
        /// The part of an element of an array of structs that a field names
        /// (`ps[i].x`): its layout and its lowest bit in the element's field.
        /// `None` for the whole element.
        within: Option<Box<(SourceLayout, u32)>>,
    },
}

/// One block-local binding. The declared type is retained because substituting
/// the value expression alone would lose its operator family and width.
#[derive(Clone, Debug)]
struct BlockLocal {
    /// The bound value.
    value: Val,
    /// Its declared type.
    ty: ast::Type,
}

/// A use of an instance slot that elaboration never populated. Kept
/// with both spans so the diagnostic can point at the use and at the
/// declaration it refers to.
#[derive(Clone, Debug)]
struct UnelaboratedInstanceUse {
    /// Slot name as written.
    slot: String,
    /// Path of the entity the slot belongs to.
    parent_path: String,
    /// Span of the use.
    use_span: crate::diag::Span,
    /// Span of the slot's declaration.
    declaration_span: crate::diag::Span,
}

impl UnelaboratedInstanceUse {
    /// The storage root this slot belongs to, i.e. the path prefix its leaves
    /// share.
    fn slot_root(&self) -> &str {
        self.slot
            .split_once('[')
            .map_or(self.slot.as_str(), |(root, _)| root)
    }
}
