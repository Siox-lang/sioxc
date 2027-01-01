//! Siox frontend lowering into the language-neutral digital IR.
//!
//! This module is the only large IR component allowed to depend on Siox AST
//! details. The surrounding modules define and transform backend-facing data.

use super::logic_tables::LogicTables;
use super::*;

mod block_locals;
pub(crate) use block_locals::mentions_name;
mod body;
mod calls;
mod collect;
mod composites;
mod constant_values;
mod control;
#[cfg(test)]
mod conversion_identity_tests;
mod diagnostics;
mod element_writers;
#[cfg(test)]
mod enum_facts_tests;
mod expressions;
mod hardware;
mod initializers;
mod inouts;
mod item_writes;
mod layout;
mod metavalue;
mod operators;
mod resolution;
mod source_aggregates;
mod source_bindings;
mod source_processes;
mod source_values;
mod test_drivers;
mod test_ports;
#[cfg(test)]
pub(super) use source_values::digital_expression;
mod values;
mod writes;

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
    lower_in(modules, resolved, typed, hier, None, sink, base, false)
}

/// Lower the design, its hardware and then the tests of `plan`, with
/// `base_dir` as the root that relative `read<T>` paths resolve against (the
/// design's source directory), so a program that bakes in a data file works
/// regardless of the working directory. With `keep_calls`, for a debug
/// build, each source call stays a call a debugger stops in.
///
/// Every process is lowered one way, to a CFG: the hardware's items first,
/// since what each writes decides how its signals resolve, then the
/// testbench's.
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
) -> Design {
    let tables = &mut LogicTables::default();
    lower_with(
        modules, resolved, typed, hier, plan, sink, base_dir, keep_calls, tables,
    )
}

/// [`lower_in`], with the logic tables of earlier builds.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_with(
    modules: &[Module],
    resolved: &Resolved,
    typed: &crate::types::Typed,
    hier: &Hierarchy,
    plan: Option<&crate::testbench::TestPlan>,
    sink: &mut DiagnosticSink,
    base_dir: &std::path::Path,
    keep_calls: bool,
    tables: &mut LogicTables,
) -> Design {
    let functions = source_processes::process_functions(modules, resolved, typed);
    let procedures =
        source_processes::Procedures::new(modules, resolved, typed, hier, &functions, keep_calls);
    let mut design = lower_hardware(modules, resolved, hier, &procedures, sink, base_dir, tables);
    procedures.lower_tests(plan, &mut design, sink);
    design
}

/// The hardware of the design: its signals, its wiring and its items.
fn lower_hardware(
    modules: &[Module],
    resolved: &Resolved,
    hier: &Hierarchy,
    procedures: &source_processes::Procedures<'_>,
    sink: &mut DiagnosticSink,
    base_dir: &std::path::Path,
    tables: &mut LogicTables,
) -> Design {
    let mut l = Lowering::new(sink, resolved);
    l.free_fns
        .set_enum_values(std::sync::Arc::clone(&hier.enum_values));
    l.expr_types = hier.expr_types.clone();
    l.literal_elements = hier.literal_elements.clone();
    l.conversions = hier.conversions.clone();
    l.specialized_calls = Some(&hier.specialized_calls);
    l.free_fns.set_specialized_calls(&hier.specialized_calls);
    l.base_dir = base_dir.to_path_buf();
    l.out.base_dir = base_dir.to_path_buf();
    // Enum phase facts already exist before `collect` folds variant constants.
    let constant_decls = l.collect(modules);
    {
        for (owner, _) in l.free_fns.declarations().enumerations() {
            if let Some(base) = l.free_fns.declarations().enum_base(owner) {
                if let Some((name, base)) = l
                    .free_fns
                    .enum_id_key(owner)
                    .zip(l.free_fns.enum_id_key(base))
                {
                    l.out.enum_bases.insert(name, base);
                }
            }
        }
    }
    l.array_families = array_families(modules, &l.free_fns);
    l.store_codes(tables);
    // Constants need structural enum defaults before explicit overrides can fold.
    l.out.new_defaults = (hier.enum_values.owners())
        .filter_map(|owner| {
            Some((
                l.free_fns.enum_id_key(owner)?,
                l.code_of(owner, l.free_fns.first_enum_value(owner)?)?,
            ))
        })
        .collect();
    // Serialize symbols only for runtime/waveform consumers; source queries
    // continue borrowing the original owner/member phase facts.
    l.out.enum_syms = hier
        .enum_values
        .owners()
        .filter_map(|owner| {
            Some((
                l.free_fns.enum_id_key(owner)?,
                l.free_fns
                    .enum_members(owner)?
                    .iter()
                    .filter_map(|(variant, _)| {
                        Some((
                            l.code_of(owner, l.free_fns.enum_value(owner, *variant)?)?,
                            resolved.def(*variant)?.name.clone(),
                        ))
                    })
                    .collect(),
            ))
        })
        .collect();
    l.report_unpackable_enum_families();
    l.fold_module_constants(&constant_decls);
    l.explicit_defaults = l.compute_explicit_defaults();
    l.out.new_defaults.extend(
        l.explicit_defaults
            .iter()
            .filter_map(|(&owner, &value)| Some((l.free_fns.nominal_type_key(owner)?, value))),
    );
    // Record what each family's elements are, so a consumer that sees only
    // the finished `Design` (the testbench emitter) can type a bit of a
    // packed vector the same way lowering does.
    l.out.signed_families = l
        .array_families
        .iter()
        .copied()
        .filter(|&family| l.family_signed(family))
        .collect();
    l.out.bool_discriminants = resolved.lang("bool").and_then(|owner| {
        let value = |name| {
            let variant = resolved.enum_variant(owner, name)?;
            l.code_of(owner, l.free_fns.enum_value(owner, variant)?)
        };
        Some([value("false")?, value("true")?])
    });
    for &family in &l.array_families {
        if let Some(element) = l.family_element_enum(family) {
            l.out.array_element_of_family.insert(family, element);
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
        l.collect_built_children(hier, root, &path);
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
    // After every signal of the hierarchy: a run-time index reaches the
    // instances of an array by the distance between their signals.
    for (signal, codes) in std::mem::take(&mut l.start_codes) {
        l.ensure_meta_companion(SignalId(signal), codes);
    }
    let mut item_ir = ProcessIr::default();
    let mut items = procedures.lower_items(&l.out, &mut item_ir);
    l.read_item_facts(&item_ir, &items, procedures);
    l.drive_part_ports();
    l.report_unresolved_names();
    l.report_unsupported_exprs();
    l.lint_possible_latches();
    l.prepare_test_input_metavalues(hier);
    l.report_clocked_conflicts();
    let conflicts = l.report_conflicts();
    let absorbed = l.resolve_writers(&conflicts);
    l.lint_combinational_loops();
    l.lint_undriven_outputs();
    l.lint_unused_signals();
    l.start_ranges_in_range();
    let mut tables = std::mem::take(&mut l.out.lookup_tables);
    let unresolved =
        procedures.lower_wiring(&l.out, &absorbed, &mut tables, &mut item_ir, &mut items);
    l.out.lookup_tables = tables;
    for signal in unresolved {
        l.report_no_resolve(signal);
    }
    source_processes::finish_items(&l.out, &mut item_ir, &items);
    l.out.process_ir = item_ir;
    l.out.connected = (l.port_aliases.values().flatten())
        .map(|(port, net)| (port.0, net.0))
        .collect();
    l.out.parametric = l.parametric_unknown.get();
    l.out
}

/// Stored bits folded from source values, by value and width: what
/// `Lowering::constant_bits` gave, or `None` where it did not fold.
type FoldedBits = HashMap<(ProcessValueId, u32), Option<Vec<u64>>>;

/// The path, the source and the loop values of a procedural item.
type ItemPlace = (String, crate::diag::Span, Vec<(String, i64)>);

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
    /// Values an `impl Assign` converts where stored.
    conversions: HashMap<crate::diag::Span, crate::types::Conversion>,
    specialized_calls: Option<&'a HashMap<crate::diag::Span, DefId>>,
    /// Root for relative compile-time file reads (the source directory).
    base_dir: std::path::PathBuf,
    /// Entity identity to its impl bodies, for recursive hierarchy
    /// lowering.
    impls: HashMap<DefId, Vec<&'a ast::ImplDecl>>,
    /// Resolved implementing owner -> resolved traits; source defaults are
    /// borrowed from the shared declaration index, never recovered by
    /// trait spelling.
    implemented_traits: HashMap<super::ImplOwner, Vec<DefId>>,
    /// Entity name -> its instance's concrete parameter values.
    entity_params: HashMap<DefId, HashMap<String, i64>>,
    /// The metavalue codes a signal starts with, by the signal, until their
    /// companions are added.
    start_codes: std::collections::BTreeMap<u32, Vec<u64>>,
    /// Explicit constant `Default` impls, keyed by their source owner. The
    /// structural first-variant value is already in the shared enum facts.
    explicit_defaults: HashMap<DefId, u64>,
    /// Fast source classification. The encoding tables themselves are stored
    /// only once, in the exported design.
    encoded_enum_owners: std::collections::HashSet<DefId>,
    /// (trait name, target type) -> the impl's fns with the impl's declared
    /// rhs type (the `integer` in `impl Add<integer> for T`; `None` reads as
    /// `Self`). Overloads select by that rhs, or the fn's rhs parameter type.
    op_impls: OperatorImpls<'a>,
    /// Module-level and static associated functions, inlined at call sites /
    /// const-evaluated without collapsing namespaced free functions by leaf.
    free_fns: FunctionIndex<'a>,
    /// Structs whose fields are currently being expanded, so a cyclic
    /// derivation terminates instead of overflowing the stack.
    expanding_structs: std::cell::RefCell<std::collections::HashSet<DefId>>,
    /// Set when an unbound generic parameter left a value `Unknown`: a
    /// generic root analysed on its own, whose projection is then incomplete
    /// by construction rather than wrong.
    parametric_unknown: std::cell::Cell<bool>,
    /// Signals a procedural item writes, for the undriven-output lint.
    procedural_driven: HashSet<u32>,
    /// The driver context of each procedural item, as
    /// `Design::procedural_items` has them.
    item_contexts: Vec<u32>,
    /// Where each of them is, to add none twice.
    item_places: HashSet<ItemPlace>,
    /// What each procedural item writes and reads, found from its process
    /// (`read_item_facts`), for the lints.
    item_facts: Vec<crate::ir::item_facts::ItemFacts>,
    /// Each instance's `inout` ports that share a parent net, as the port's
    /// own signal and that net's: its procedural items write and read the
    /// net, as its drivers do.
    port_aliases: HashMap<String, Vec<(SignalId, SignalId)>>,
    /// The `inout` ports that are connected to a part of a signal.
    part_ports: Vec<inouts::PartPort>,
    /// The signals made for the drivers of a test's input ports, and those
    /// drivers: found by their names until the items are lowered.
    port_drivers: (Vec<u32>, Vec<TestDriver>),
    /// The driver contexts that processes of a test have of an input port.
    process_contexts: HashSet<u32>,
    /// The ports of each instance lowered so far, by its path, with their
    /// directions.
    instance_ports: HashMap<String, HashMap<String, Option<ast::Direction>>>,
    /// What each output of an instance is connected to, by the port's path:
    /// the part of it, and the target as written, or nothing where the
    /// instance is built (`port_connection`).
    connected_outputs: HashMap<String, Vec<(Vec<diagnostics::PlaceStep>, String)>>,
    /// Loop bounds already warned about (one W-P019 per bound).
    procedural_bounds: HashSet<crate::diag::Span>,
    /// Recursive calls already reported to have no end (one E-P015 a call).
    endless_calls: HashSet<crate::diag::Span>,
    /// Arena-owned values bound by source functions and lexical locals.
    source_values: std::cell::RefCell<source_values::SourceValues>,
    /// Packed signal -> the enum of its elements and the bits each takes, for a
    /// plain array of elements wider than a bit. They are whole codes, so
    /// nothing about them is in a companion. `array_element_enums` has the
    /// signals that hold a value bit per element.
    code_elements: HashMap<u32, (DefId, u32)>,
    /// Packed signal -> the layout of its elements and the bits each takes,
    /// for an array of vectors or structs, each element in a field as
    /// `storage::stored_leaves` lays it out. It has no companion either.
    composite_elements: HashMap<u32, (SourceLayout, u32)>,
    /// Value names that resolved to nothing while lowering. Name
    /// resolution deliberately leaves plain value identifiers to later
    /// stages, and this is the stage that knows every signal, constant
    /// and parameter — so an unmatched name here is a genuine typo. It
    /// used to become a silent `Unknown`, which `check` reported as ok
    /// and a build reported as "driver 0 contains an Unknown".
    unresolved_names: std::cell::RefCell<Vec<(String, crate::diag::Span)>>,
    /// Constants already reported as not folding (E-P021): a read of one is
    /// not reported again as an unknown name (#636).
    unfolded_constants: std::collections::HashSet<crate::diag::Span>,
    /// Field/index expressions with no hardware form. Recorded here with the
    /// source spelling, which the IR no longer has by the time validation sees
    /// an `Unknown`.
    unsupported_exprs: std::cell::RefCell<Vec<(String, crate::diag::Span)>>,
    /// Each instance's children as elaboration built them, keyed by the same
    /// dotted path: a generate `if` lowering cannot fold follows these (#624).
    built_children: HashMap<String, std::collections::HashSet<String>>,
    /// Dotted path of the body currently being lowered.
    cur_instance_path: String,
    /// Whether the connections found now read what a test declares
    /// (`Design::test_connections`).
    test_wiring: bool,
    /// Exact scalar values for constants and their members, by resolved
    /// owner, including reals and values wider than the signed
    /// width/parameter evaluator can represent. Their narrow integer words
    /// are `FunctionIndex::constant_words`, which width environments read.
    const_values: HashMap<ConstMember, Expr>,
    /// Stored bits folded from source values, by value and width, kept while
    /// a constant table is folded into a lookup: its elements' leaves are
    /// slices of one value joined from all of them, which a fold of each
    /// leaf folded anew. `None` otherwise.
    folded_bits: std::cell::RefCell<Option<FoldedBits>>,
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
    /// Internal component locals eligible for W-P003. Test/top locals are
    /// externally observed by the runner and deliberately excluded.
    unused_lets: Vec<SignalId>,
    /// The design being built; returned once the walk completes.
    out: Design,
    /// Signal name -> id, valid while lowering a single entity.
    locals: HashMap<String, SignalId>,
    /// Array-typed locals -> their ordered element indices (whole-array
    /// assignment and string literals expand per element).
    local_array: HashMap<String, Vec<i64>>,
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
    /// Signal -> declared type (enum / unsigned / signed), for Resolve lookup.
    sig_type: HashMap<u32, ImplOwner>,
    /// Nominal array families (`struct F([Logic])`), by declaration. Unsigned
    /// and signed are just the first two; the family set is read from
    /// declarations, and a namesake is a different family.
    array_families: std::collections::HashSet<DefId>,
}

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
