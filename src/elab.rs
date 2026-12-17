//! Entity specialization and elaboration for siox Phase 1 (spec Stage 5).
//!
//! Turns parameterized entities and instances into a concrete elaborated
//! hierarchy: parameter substitution, instance creation, port connection
//! resolution (explicit `.port = signal` and positional forms), nested
//! hierarchy, external entity stubs, direction checking, and
//! constant-expression evaluation for parameters.
//!
//! Acceptance (spec Stage 5): all entity parameters known after elaboration;
//! all required ports connected or defaulted; direction violations reported;
//! bus modes expand to leaf permissions; external entities are black boxes;
//! the hierarchy can be printed as a tree (`siox tree`).
//!
//! Phase-1 scope of this pass: roots are selected structurally or explicitly;
//! instances are top-level `let x: Entity<args> = { ... }` constructs in an impl body.
//! Generated instances (loops/arrays), applied-view leaf expansion, and full
//! direction analysis are noted as follow-ups.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::diag::{codes, Diagnostic, DiagnosticSink, Span};
use crate::resolve::{DefId, Resolved};
use crate::syntax::ast::*;
use crate::syntax::Module;
use crate::types::{Ty, Typed};

/// Index into [`Hierarchy::instances`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceId(pub u32);

/// A resolved parameter value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamValue {
    /// A parameter folded to a concrete integer.
    Int(i128),
    /// Could not be evaluated to a constant (e.g. an unbound top-level param).
    Unknown,
}

/// An elaborated type with concrete widths substituted in. A width of `None`
/// means "not yet known" (an unbound parameter). Bus/mode and generic types
/// that don't carry a simple width are kept as a rendered `Other`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EType {
    /// Any named type: an enum scalar, a struct, or a
    /// bare bit-vector family (`unsigned`). No bit-vector width, so the width check
    /// skips it.
    Named(String),
    /// A sized array. A bit vector is just an array of bits: `unsigned<8>` is
    /// `Array { elem: Named("unsigned"), len: 8 }` (element names the family so it
    /// renders as `unsigned<8>`), the same encoding as `[Bit; 8]` or `[Point; 4]`.
    /// Signedness/behaviour lives in the family's operator impls, not here.
    Array {
        /// The element type; for a bit vector this names the family.
        elem: Box<EType>,
        /// Element count, or `None` when it depends on an unbound parameter.
        len: Option<u32>,
    },
    /// Anything with no simple width — a bus, mode, or generic type — kept as
    /// its rendered spelling so diagnostics can still name it.
    Other(String),
}

/// Whether two instantiations of one generic type differ in their value
/// arguments, folded: `SrcPkt<8>` wired to a `SrcPkt<16>` port connected
/// (#779). A position where both are numbers and differ is a mismatch; a
/// type argument is compared by its own value arguments
/// (`Packet<Bit, 8>`, `Outer<Inner<2, 3>, 8>`, #919), and an unfolded one
/// never reads as a mismatch.
fn value_arguments_differ(port: &str, signal: &str) -> bool {
    let split = |rendered: &str| -> Option<(String, Vec<String>)> {
        let (base, rest) = rendered.split_once('<')?;
        let arguments = rest.trim().strip_suffix('>')?;
        // Commas at the top level only.
        let (mut parts, mut depth, mut start) = (Vec::new(), 0usize, 0);
        for (at, c) in arguments.char_indices() {
            match c {
                '<' | '(' | '[' => depth += 1,
                '>' | ')' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    parts.push(arguments[start..at].trim().to_string());
                    start = at + 1;
                }
                _ => {}
            }
        }
        parts.push(arguments[start..].trim().to_string());
        Some((base.trim().to_string(), parts))
    };
    let (Some((port_base, ports)), Some((signal_base, signals))) = (split(port), split(signal))
    else {
        return false;
    };
    port_base == signal_base
        && ports.len() == signals.len()
        && ports.iter().zip(&signals).any(|(port, signal)| {
            match (port.parse::<i128>(), signal.parse::<i128>()) {
                (Ok(port), Ok(signal)) => port != signal,
                _ => value_arguments_differ(port, signal),
            }
        })
}

/// Whether two array element types differ: in shape (nesting depth, or a
/// known length: `unsigned<16>` elements against `unsigned<8>` ones, or
/// against a scalar element), or at the leaves, by name, where either is
/// `definite` (a struct, a user enum, a kernel type): `[Pt; 8]` or
/// `[integer; 8]` wired to `unsigned<8>`, `[State; 2]` to `[Color; 2]` (#776).
/// What `bit` accepts (the logic elements and the vector families) is one
/// kind of bit and interconnects: `[Logic; 8]` to `unsigned<8>`.
fn elements_differ(port: &EType, signal: &EType, bit: &dyn Fn(&EType) -> bool) -> bool {
    match (port, signal) {
        (EType::Named(port_name), EType::Named(signal_name)) => {
            port_name != signal_name && !(bit(port) && bit(signal))
        }
        (
            EType::Array {
                elem: port_elem,
                len: port_len,
            },
            EType::Array {
                elem: signal_elem,
                len: signal_len,
            },
        ) => {
            matches!((port_len, signal_len), (Some(a), Some(b)) if a != b)
                || elements_differ(port_elem, signal_elem, bit)
        }
        (EType::Array { .. }, EType::Named(_)) | (EType::Named(_), EType::Array { .. }) => true,
        _ => false,
    }
}

impl EType {
    /// The width the connection check compares: an array's length (a bit
    /// vector's bit count). A named scalar has none, so the check skips it.
    pub fn width(&self) -> Option<u32> {
        match self {
            EType::Array { len, .. } => *len,
            _ => None,
        }
    }
}

impl fmt::Display for EType {
    /// Render the type the way the source spelled it, so diagnostics can quote
    /// `unsigned<8>` rather than an internal shape.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EType::Named(n) => write!(f, "{n}"),
            // A vector family's width: `unsigned<8>`.
            EType::Array { elem, len: Some(l) }
                if matches!(elem.as_ref(), EType::Named(n)
                    if matches!(n.rsplit("::").next(), Some("unsigned" | "signed"))) =>
            {
                write!(f, "{elem}<{l}>")
            }
            EType::Array { elem, len: Some(l) } => write!(f, "[{elem}; {l}]"),
            EType::Array { elem, len: None } => write!(f, "[{elem}]"),
            EType::Other(s) => write!(f, "{s}"),
        }
    }
}

/// One resolved port connection: `port` of the instance is driven by / drives
/// the local `signal` in the parent. `ty` is the port's type after parameter
/// substitution (e.g. `unsigned<W>` with `W=8` becomes `unsigned<8>`).
#[derive(Clone, Debug)]
pub struct Connection {
    /// The port's name on the instantiated entity.
    pub port: String,
    /// The parent-local signal wired to it.
    pub signal: String,
    /// The port's type after parameter substitution.
    pub ty: EType,
    /// The connection site (`.bus = wire`), for diagnostics.
    pub span: Span,
}

/// Concrete elaboration facts for one instance-array declaration in a parent
/// instance. An array may be only partially populated by generate conditions;
/// retaining both sets lets later stages distinguish an intentionally absent
/// slot from an ordinary unresolved signal path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceArrayFact {
    /// The local declaration name (`stage` in `let stage: [Cell; N]`).
    pub name: String,
    /// Ordered indices implied by the declaration after parameter evaluation.
    pub declared: Vec<i64>,
    /// Declared indices whose construction sites survived generate elaboration.
    pub built: Vec<i64>,
    /// The array declaration, used as a related diagnostic location.
    pub span: Span,
}

/// One node in the elaborated instance tree.
#[derive(Clone, Debug)]
pub struct Instance {
    /// Instance name (the `let` binding; equals the entity name for a root).
    pub name: String,
    /// Metadata bound on the instance `let` (`attr external_clock for p =
    /// true;`) — (name, pretty-printed value). Preserved for external tools
    /// (netlist/constraint emission, spec 3.5).
    pub attrs: Vec<(String, Option<String>)>,
    /// Entity type being instantiated.
    pub entity: String,
    /// Stable identity of `entity`; the string above is presentation only.
    pub entity_id: DefId,
    /// Elaboration parameters bound for this instance, as `(name, value)`.
    pub params: Vec<(String, ParamValue)>,
    /// How this instance's ports connect to the parent's signals (empty for a
    /// root, which has no parent).
    pub connections: Vec<Connection>,
    /// Declared versus built slots for entity arrays owned by this instance.
    pub instance_arrays: Vec<InstanceArrayFact>,
    /// Sub-instances declared inside this one.
    pub children: Vec<InstanceId>,
    /// Whether the entity is `extern`, so nothing is elaborated beneath it.
    pub is_extern: bool,
}

/// A concrete elaborated design: a forest of structurally or explicitly
/// selected instance trees.
#[derive(Default)]
pub struct Hierarchy {
    /// The tree roots: entities nothing instantiates, or the one `--top`
    /// selected.
    pub roots: Vec<InstanceId>,
    /// Every instance, indexed by [`InstanceId`].
    pub instances: Vec<Instance>,
    /// Checked expression types carried through from Stage 4, keyed by the
    /// expression's span. Lowering reads them from here rather than
    /// re-deriving types over the elaborated tree.
    pub(crate) expr_types: HashMap<Span, Ty>,
    /// As [`Typed::literal_elements`].
    pub(crate) literal_elements: HashMap<Span, DefId>,
    /// Operands of mixed numeric operations that widen, by span, to the type
    /// they widen to (Stage 4's `Typed::promotions`).
    pub(crate) promotions: HashMap<Span, Ty>,
    /// Each value an `impl Into` converts where stored (Stage 4's
    /// `Typed::conversions`).
    pub(crate) conversions: HashMap<Span, crate::types::Conversion>,
    /// Matches proved to cover their scrutinee without a `_` arm (see
    /// `Typed::covered_matches`).
    pub(crate) covered_matches: std::collections::HashSet<Span>,
    /// Stable display/storage spelling for each entity declaration. Keeping it
    /// beside the instance forest lets downstream consumers disambiguate equal
    /// root leaves without rediscovering module ownership from source text.
    entity_names: HashMap<DefId, String>,
}

impl Hierarchy {
    /// The instance `id` names.
    ///
    /// # Panics
    /// If `id` did not come from this hierarchy.
    pub fn instance(&self, id: InstanceId) -> &Instance {
        &self.instances[id.0 as usize]
    }

    /// Qualified declaration name for an entity identity.
    pub fn qualified_entity_name(&self, id: DefId) -> Option<&str> {
        self.entity_names.get(&id).map(String::as_str)
    }

    /// Root path used by IR and output consumers. Preserve the familiar leaf
    /// for an unambiguous root; qualify only when two roots share that leaf.
    pub fn root_path(&self, root: InstanceId) -> String {
        let instance = self.instance(root);
        let collides = self
            .roots
            .iter()
            .filter(|&&candidate| self.instance(candidate).entity == instance.entity)
            .count()
            > 1;
        if collides {
            self.qualified_entity_name(instance.entity_id)
                .unwrap_or(&instance.entity)
                .to_string()
        } else {
            instance.entity.clone()
        }
    }

    /// Render the instance tree (backs `siox tree`).
    pub fn to_tree_string(&self) -> String {
        let mut out = String::new();
        for &root in &self.roots {
            self.write_instance(&mut out, root, 0, Some(&self.root_path(root)));
        }
        out
    }

    /// Append one instance and its subtree to the `--emit tree` rendering.
    fn write_instance(
        &self,
        out: &mut String,
        id: InstanceId,
        depth: usize,
        root_name: Option<&str>,
    ) {
        let inst = self.instance(id);
        let pad = "  ".repeat(depth);
        let params = format_params(&inst.params);
        let tag = if inst.is_extern { " [extern]" } else { "" };
        let attrs = inst
            .attrs
            .iter()
            .map(|(n, v)| match v {
                Some(v) => format!(" [{n} = {v}]"),
                None => format!(" [{n}]"),
            })
            .collect::<String>();
        if let Some(root_name) = root_name {
            out.push_str(&format!("{pad}{root_name}{params}{tag}{attrs}\n"));
        } else {
            out.push_str(&format!(
                "{pad}{}: {}{params}{tag}{attrs}\n",
                inst.name, inst.entity
            ));
        }
        for c in &inst.connections {
            out.push_str(&format!("{pad}  .{}: {} <- {}\n", c.port, c.ty, c.signal));
        }
        for &child in &inst.children {
            self.write_instance(out, child, depth + 1, None);
        }
    }
}

/// Elaborate every structural root: an entity not instantiated by another
/// entity in this compilation. Attributes do not change root selection.
pub fn elaborate(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
) -> Hierarchy {
    let roots = structural_root_entities(modules, resolved);
    elaborate_entities(modules, resolved, typed, sink, &roots)
}

/// Elaborate for `check`: every entity that nothing instantiates.
///
/// Structural analysis — unknown ports, undriven signals, combinational loops,
/// unresolved names — only sees what elaboration reaches, so a library entity
/// written before its first use was never analysed at all. A body with a
/// misspelled port, an undriven signal and an unresolved name in it reported
/// `check ok`. An entity that *is* instantiated still arrives through its
/// parent, so it is not rooted twice.
pub fn elaborate_for_check(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
) -> Hierarchy {
    elaborate(modules, resolved, typed, sink)
}

/// Entity declarations that no other entity instantiates.
///
/// This is the compiler's attribute-free default root model. Consumers that
/// need one design can accept the sole structural root or require an explicit
/// entity selection when several independent roots exist.
pub fn structural_root_entities(modules: &[Module], resolved: &Resolved) -> HashSet<DefId> {
    let instantiated = instantiated_entities(modules, resolved);
    modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            Item::Entity(entity) => resolved.declared(entity.name.span),
            _ => None,
        })
        .filter(|id| !instantiated.contains(id))
        .collect()
}

/// Entity names used as the type of an instance `let` anywhere. Such a name is
/// reached through its parent, so `check` need not root it itself.
fn instantiated_entities(modules: &[Module], resolved: &Resolved) -> HashSet<DefId> {
    let declared: HashMap<DefId, &EntityDecl> = modules
        .iter()
        .flat_map(|m| &m.items)
        .filter_map(|item| match item {
            Item::Entity(entity) => resolved.declared(entity.name.span).map(|id| (id, entity)),
            _ => None,
        })
        .collect();
    let mut out = HashSet::new();

    /// Record an entity instantiated by a type mention, skipping names bound to
    /// the enclosing declaration's own type parameters.
    fn record_type(
        ty: &Type,
        type_params: &HashSet<String>,
        declared: &HashMap<DefId, &EntityDecl>,
        resolved: &Resolved,
        out: &mut HashSet<DefId>,
    ) {
        if type_head_name(ty).is_some_and(|name| type_params.contains(name)) {
            return;
        }
        if let Some(id) = type_def_id(ty, resolved).filter(|id| declared.contains_key(id)) {
            out.insert(id);
        }
    }

    /// Record any entity instantiated by a `let`, including through its
    /// initializer's construction site.
    fn record_let(
        declaration: &LetDecl,
        type_params: &HashSet<String>,
        declared: &HashMap<DefId, &EntityDecl>,
        resolved: &Resolved,
        out: &mut HashSet<DefId>,
    ) {
        if let Some(Expr::Construct { ty: Some(ty), .. }) = &declaration.value {
            record_type(ty, type_params, declared, resolved, out);
            return;
        }
        if let Some(ty) = &declaration.ty {
            record_type(ty, type_params, declared, resolved, out);
        }
    }

    /// Record entities instantiated anywhere within a block.
    fn record_block(
        block: &Block,
        type_params: &HashSet<String>,
        declared: &HashMap<DefId, &EntityDecl>,
        resolved: &Resolved,
        out: &mut HashSet<DefId>,
    ) {
        for statement in &block.stmts {
            record_statement(statement, type_params, declared, resolved, out);
        }
    }

    /// Record entities instantiated by one statement, walking into nested
    /// blocks.
    fn record_statement(
        statement: &Stmt,
        type_params: &HashSet<String>,
        declared: &HashMap<DefId, &EntityDecl>,
        resolved: &Resolved,
        out: &mut HashSet<DefId>,
    ) {
        match statement {
            Stmt::Use(_) | Stmt::Process(_) => {}
            Stmt::Let(declaration) => record_let(declaration, type_params, declared, resolved, out),
            Stmt::Assign {
                value: Expr::Construct { ty: Some(ty), .. },
                ..
            } => record_type(ty, type_params, declared, resolved, out),
            Stmt::If(statement) => {
                record_block(&statement.then, type_params, declared, resolved, out);
                if let Some(branch) = statement.else_.as_deref() {
                    match branch {
                        ElseBranch::Block(block) => {
                            record_block(block, type_params, declared, resolved, out)
                        }
                        ElseBranch::If(statement) => record_statement(
                            &Stmt::If(statement.clone()),
                            type_params,
                            declared,
                            resolved,
                            out,
                        ),
                    }
                }
            }
            Stmt::Match(statement) => {
                for arm in &statement.arms {
                    record_block(&arm.body, type_params, declared, resolved, out);
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => {
                record_block(body, type_params, declared, resolved, out)
            }
            Stmt::Assign { .. } | Stmt::Expr(_) | Stmt::Return { .. } => {}
        }
    }

    for m in modules {
        for item in &m.items {
            let Item::Impl(im) = item else { continue };
            let Some(owner) = type_def_id(&im.target, resolved) else {
                continue;
            };
            let Some(entity) = declared.get(&owner) else {
                continue;
            };
            let type_params: HashSet<String> = entity
                .params
                .params
                .iter()
                .filter(|parameter| parameter.bound.is_none())
                .map(|parameter| parameter.name.text.clone())
                .collect();
            for it in &im.items {
                match it {
                    ImplItem::Let(declaration) => {
                        record_let(declaration, &type_params, &declared, resolved, &mut out)
                    }
                    ImplItem::Stmt(statement) => {
                        record_statement(statement, &type_params, &declared, resolved, &mut out)
                    }
                    ImplItem::Type { .. } => {}
                    ImplItem::Const(_)
                    | ImplItem::Fn(_)
                    | ImplItem::ModeField { .. }
                    | ImplItem::Process(_)
                    | ImplItem::AttrBinding(_)
                    | ImplItem::Attr(_)
                    | ImplItem::Block(_) => {}
                }
            }
        }
    }
    out
}

/// Elaborate rooted at a single named entity — for `sioxc build`, which builds
/// one top-level module setup (not the testbenches). Lowering only lowers
/// entities that appear in the hierarchy, so this yields just the top and its
/// instantiated children. `roots` is empty if the entity isn't found.
pub fn elaborate_top(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
    top: &str,
) -> Hierarchy {
    elaborate_roots(modules, resolved, typed, sink, |ent, id| {
        ent.name.text == top || resolved.qualified_name_str(id) == Some(top)
    })
}

/// Elaborate exactly the entities selected by a frontend consumer.
///
/// Native test discovery uses this entry point after resolving the canonical
/// `#[test]` directives. Keeping selection outside elaboration
/// prevents this stage and Process-IR lowering from independently
/// rediscovering roots by attribute spelling.
pub fn elaborate_entities(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
    entities: &HashSet<DefId>,
) -> Hierarchy {
    elaborate_roots(modules, resolved, typed, sink, |_, id| {
        entities.contains(&id)
    })
}

/// Elaborate the roots `is_selected` accepts, building the instance forest
/// beneath each.
fn elaborate_roots(
    modules: &[Module],
    resolved: &Resolved,
    typed: &Typed,
    sink: &mut DiagnosticSink,
    is_selected: impl Fn(&EntityDecl, DefId) -> bool,
) -> Hierarchy {
    let mut e = Elaborator {
        sink,
        resolved,
        misplaced: std::cell::RefCell::new(Vec::new()),
        misplaced_processes: std::cell::RefCell::new(Vec::new()),
        collisions: std::cell::RefCell::new(Vec::new()),
        entities: HashMap::new(),
        impls: HashMap::new(),
        record_structs: modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Struct(s) if !s.fields.is_empty() => Some(s.name.text.clone()),
                _ => None,
            })
            .collect(),
        struct_modules: modules
            .iter()
            .flat_map(|m| {
                let path = m
                    .path
                    .segments
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::");
                m.items.iter().filter_map(move |item| match item {
                    Item::Struct(s) => Some((s.name.text.clone(), path.clone())),
                    _ => None,
                })
            })
            .collect(),
        vector_families: modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Struct(s) if matches!(s.base, Some(Type::Indexed { .. })) => {
                    Some(s.name.text.clone())
                }
                _ => None,
            })
            .collect(),
        family_elements: modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Struct(s) => match &s.base {
                    Some(Type::Indexed {
                        base, index: None, ..
                    }) => Some((s.name.text.clone(), concrete_ty(base, &HashMap::new()))),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
        struct_fields: modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Struct(s) if !s.fields.is_empty() => Some((
                    s.name.text.clone(),
                    s.fields
                        .iter()
                        .map(|field| (field.name.text.clone(), field.ty.clone()))
                        .collect(),
                )),
                _ => None,
            })
            .collect(),
        enums: modules
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                Item::Enum(e) => Some(e.name.text.clone()),
                // A newtype (`struct Score(unsigned<8>)`) is nominal too.
                Item::Struct(s) if s.base.is_some() => Some(s.name.text.clone()),
                _ => None,
            })
            .collect(),
        module_consts: module_constants(modules),
        out: Hierarchy::default(),
    };
    e.out.expr_types = typed.expr_types().clone();
    e.out.literal_elements = typed.literal_elements().clone();
    e.out.promotions = typed.promotions().clone();
    e.out.conversions = typed.conversions().clone();
    e.out.covered_matches = typed.covered_matches().clone();
    e.collect(modules);

    let mut stack = Vec::new();
    for m in modules {
        for item in &m.items {
            if let Item::Entity(ent) = item {
                let Some(entity_id) = resolved.declared(ent.name.span) else {
                    continue;
                };
                if is_selected(ent, entity_id) {
                    let params = ent
                        .params
                        .params
                        .iter()
                        .map(|p| (p.name.text.clone(), ParamValue::Unknown))
                        .collect();
                    let id = e.build(
                        &ent.name.text,
                        entity_id,
                        params,
                        Vec::new(),
                        Vec::new(),
                        &mut stack,
                    );
                    e.out.roots.push(id);
                }
            }
        }
    }
    e.report_misplaced();
    e.report_collisions();
    e.out
}

/// Builds the instance forest for one resolved set of modules.
struct Elaborator<'a> {
    /// Where elaboration diagnostics are emitted.
    sink: &'a mut DiagnosticSink,
    /// Name resolution results this walk looks definitions up in.
    resolved: &'a Resolved,
    /// Instances found where structural elaboration cannot reach them: inside
    /// a behavioural `if`, whose condition is not a constant and so is a
    /// process, not a generate. Recorded during gathering (which borrows
    /// `&self`) and reported once, deduplicated by span — one entity is
    /// elaborated once per instantiation of it.
    misplaced: std::cell::RefCell<Vec<(String, Span)>>,
    /// Processes inside a run-time `if`/`match`, reported like `misplaced`:
    /// a process is built by a generate block, never by a signal's value.
    misplaced_processes: std::cell::RefCell<Vec<Span>>,
    /// Two instances elaborated to one name in one parent, as
    /// `(name, later site, first site)`. Recorded while gathering (which
    /// borrows `&self`) and reported once per site, like `misplaced`.
    collisions: std::cell::RefCell<Vec<(String, Span, Span)>>,
    /// Entity declarations by definition, for instantiation lookup.
    entities: HashMap<DefId, &'a EntityDecl>,
    /// Entity identity -> its inherent impls (where instances live).
    impls: HashMap<DefId, Vec<&'a ImplDecl>>,
    /// Names of structs with fields, which are connected field by field.
    record_structs: HashSet<String>,
    /// Newtypes over an array (`unsigned`, `struct Byte([Bit; 8])`): vector
    /// families, whose elements are bits like `Logic`'s (#776).
    vector_families: HashSet<String>,
    /// The element type of each family that takes its width where it is used:
    /// `Logic` for `struct unsigned([Logic])`.
    family_elements: HashMap<String, EType>,
    /// Names of user enums and newtypes: types as definite as a record
    /// (#719).
    enums: HashSet<String>,
    /// Each struct's declared fields, to project `pkt.a` in a connection.
    struct_fields: HashMap<String, Vec<(String, Type)>>,
    /// Each struct's module path, whose constants its field types name by
    /// bare name (`unsigned<W>`, #776).
    struct_modules: HashMap<String, String>,
    /// Module-level integer and `Bool` constants, folded once and keyed by
    /// qualified name (`m1::N`): the base of every entity's constant
    /// environment, which its parameters shadow, with its own module's by
    /// bare name. A generate `if USE_FEATURE` or `for i in 0..N` on one read
    /// unknown (#584); keyed by bare name, two modules' `N` collided (#648).
    module_consts: HashMap<String, i128>,
    /// The hierarchy being built; returned once the walk completes.
    out: Hierarchy,
}

impl<'a> Elaborator<'a> {
    /// Index every entity, struct and view declaration across the modules so
    /// later lookups are by definition rather than by name.
    fn collect(&mut self, modules: &'a [Module]) {
        for m in modules {
            for item in &m.items {
                match item {
                    Item::Entity(e) => {
                        if let Some(id) = self.resolved.declared(e.name.span) {
                            self.entities.insert(id, e);
                            if let Some(name) = self.resolved.qualified_name(id) {
                                self.out.entity_names.insert(id, name);
                            }
                        }
                    }
                    Item::Struct(_) => {}
                    Item::View(_) => {}
                    Item::Impl(im) if im.trait_.is_none() => {
                        if let Some(id) = type_def_id(&im.target, self.resolved) {
                            self.impls.entry(id).or_default().push(im);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Build one instance and, recursively, everything it instantiates.
    /// Parameters are substituted here, so each instance carries concrete widths.
    fn build(
        &mut self,
        inst_name: &str,
        entity_id: DefId,
        params: Vec<(String, ParamValue)>,
        connections: Vec<Connection>,
        attrs: Vec<(String, Option<String>)>,
        stack: &mut Vec<DefId>,
    ) -> InstanceId {
        let entity_name = self
            .entities
            .get(&entity_id)
            .map(|entity| entity.name.text.as_str())
            .unwrap_or("<unknown>");
        // Cycle guard: an entity may not (transitively) instantiate itself.
        if stack.contains(&entity_id) {
            let span = self.entities.get(&entity_id).map(|e| e.name.span);
            if let Some(span) = span {
                self.error(
                    codes::DUPLICATE_ITEM,
                    span,
                    format!("cyclic instantiation of entity `{entity_name}`"),
                );
            }
            return self.push(Instance {
                name: inst_name.to_string(),
                attrs,
                entity: entity_name.to_string(),
                entity_id,
                params,
                connections,
                instance_arrays: Vec::new(),
                children: Vec::new(),
                is_extern: true,
            });
        }

        let is_extern = self
            .entities
            .get(&entity_id)
            .map(|e| e.is_extern)
            .unwrap_or(true);
        let mut env = self.module_consts.clone();
        // The entity's own module's constants by bare name (#648).
        if let Some(module) = self.resolved.qualified_name(entity_id).and_then(|name| {
            name.rsplit_once("::")
                .map(|(module, _)| format!("{module}::"))
        }) {
            for (name, value) in &self.module_consts {
                if let Some(leaf) = name
                    .strip_prefix(&module)
                    .filter(|leaf| !leaf.contains("::"))
                {
                    env.insert(leaf.to_string(), *value);
                }
            }
        }
        env.extend(param_env(&params));
        let mut env = self.with_impl_binders(entity_id, env);
        // `impl Top { const W: integer = 8; let sub: Sub<W> = {}; }`: an
        // impl's own constants name values its body uses (#658).
        if let Some(impls) = self.impls.get(&entity_id) {
            let constants: Vec<&ConstDecl> = impls
                .iter()
                .flat_map(|im| &im.items)
                .filter_map(|item| match item {
                    ImplItem::Const(constant) => Some(constant),
                    _ => None,
                })
                .collect();
            for _ in 0..constants.len() {
                for constant in &constants {
                    if let ParamValue::Int(value) = eval(&constant.value, &env) {
                        env.insert(constant.name.text.clone(), value);
                    }
                }
            }
        }
        let env = env;
        let specs = self.gather_instances(entity_id, is_extern, &env);
        let instance_arrays = self.instance_array_facts(entity_id, &env, &specs);
        // This instance's own signals (ports + impl lets), for width-checking the
        // connections of the children it instantiates.
        let parent_signals = self.entity_signals(entity_id, &env);

        // Arrays wired element by element (`stage[i] = Cell { .. }`): a slot
        // of one that nothing wires is still built, and warned about.
        let array_of = |name: &str| {
            let mut array = name;
            while let Some((rest, _)) = array.strip_suffix(']').and_then(|n| n.rsplit_once('[')) {
                array = rest;
            }
            (array.len() < name.len()).then(|| array.to_string())
        };
        let wired_arrays: HashSet<String> = specs
            .iter()
            .filter(|spec| !spec.declared_slot)
            .filter_map(|spec| array_of(&spec.name))
            .collect();
        stack.push(entity_id);
        let mut children = Vec::new();
        for spec in specs {
            let Some(sub_id) = type_def_id(spec.ty, self.resolved) else {
                continue;
            };
            // Only entity constructions are instances; struct/data constructs
            // are ignored here.
            if let Some(sub_decl) = self.entities.get(&sub_id).copied() {
                // Args may reference this instance's params; ports substitute
                // the child's resolved params.
                self.check_generic_arg_names(sub_decl, spec.ty, spec.site);
                // In the generate loop's environment, as its connections
                // are: `Sub<i>` reads the loop index (#427).
                let cparams = eval_params(sub_decl, spec.ty, &spec.loop_env);
                self.check_params_bound(sub_decl, &cparams, spec.site);
                let child_env = param_env(&cparams);
                // Ports this instance drives post-declaration (`inst.p = x;`)
                // count as connected for the missing-connection check.
                let driven = self.post_decl_driven(entity_id, &spec.name);
                let unwired = spec.declared_slot
                    && driven.is_empty()
                    && array_of(&spec.name).is_some_and(|array| wired_arrays.contains(&array));
                if unwired {
                    self.sink.emit(
                        Diagnostic::warning(format!(
                            "`{}` is built but nothing wires it; it simulates on its default inputs",
                            spec.name
                        ))
                        .with_code(codes::UNWIRED_INSTANCE)
                        .at(spec.site)
                        .help(format!(
                            "wire it with `{} = {{ .. }}` or its ports, or size the array to the \
                             slots in use",
                            spec.name
                        )),
                    );
                }
                // An unwired slot's warning stands for its inputs.
                let instance = if unwired { "" } else { spec.name.as_str() };
                let cconns = self.resolve_connections(
                    sub_decl,
                    instance,
                    &spec.args,
                    spec.site,
                    &child_env,
                    &spec.loop_env,
                    &driven,
                );
                self.check_widths(&parent_signals, &cconns, spec.site);
                let child_attrs = spec
                    .attrs
                    .iter()
                    .map(|a| {
                        let name = a
                            .name
                            .segments
                            .last()
                            .map(|s| s.text.clone())
                            .unwrap_or_default();
                        (
                            name,
                            a.value.as_ref().map(crate::syntax::pretty::expr_string),
                        )
                    })
                    .collect();
                let child = self.build(&spec.name, sub_id, cparams, cconns, child_attrs, stack);
                children.push(child);
            }
        }
        stack.pop();

        self.push(Instance {
            name: inst_name.to_string(),
            attrs,
            entity: entity_name.to_string(),
            entity_id,
            params,
            connections,
            instance_arrays,
            children,
            is_extern,
        })
    }

    /// Collect the instance-construction sites inside an entity's impl bodies.
    /// A generic implementation binds its own names for the entity's
    /// parameters (`impl<M: integer> Outer<M>`), matched by position. The env
    /// here is keyed by the *entity's* names, and everything downstream reads
    /// it — including the arguments an instance passes to a child, so
    /// `let child: Inner<K = M> = {}` could not evaluate `M` and reported the
    /// child's parameter as unbound. Add each binder's names alongside.
    fn with_impl_binders(
        &self,
        entity_id: DefId,
        mut env: HashMap<String, i128>,
    ) -> HashMap<String, i128> {
        let (Some(edecl), Some(impls)) = (
            self.entities.get(&entity_id).copied(),
            self.impls.get(&entity_id),
        ) else {
            return env;
        };
        for im in impls {
            let Type::Generic { args, .. } = &im.target else {
                continue;
            };
            for (i, arg) in args.iter().enumerate() {
                let GenericArg::Positional(Expr::Path(path)) = arg else {
                    continue;
                };
                let ([seg], Some(param)) = (path.segments.as_slice(), edecl.params.params.get(i))
                else {
                    continue;
                };
                if seg.text == param.name.text {
                    continue;
                }
                if let Some(&value) = env.get(&param.name.text) {
                    env.insert(seg.text.clone(), value);
                }
            }
        }
        env
    }

    /// The instance-construction sites inside an entity body: its root layer and
    /// any generate `for`/`if`, but never a process, match arm, or function.
    /// An `extern` entity is a black box and contributes none.
    fn gather_instances(
        &self,
        entity_id: DefId,
        is_extern: bool,
        env: &HashMap<String, i128>,
    ) -> Vec<InstanceSpec<'a>> {
        let mut specs = Vec::new();
        if is_extern {
            return specs;
        }
        // This entity's bare type parameters (`Buf<T>`): a `let s: T` names data
        // whose type is the bound argument (`unsigned<8>`), never an instance — even
        // when an entity happens to be named `T`.
        let tparams: HashSet<String> = self
            .entities
            .get(&entity_id)
            .map(|e| {
                e.params
                    .params
                    .iter()
                    .filter(|p| p.bound.is_none())
                    .map(|p| p.name.text.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(impls) = self.impls.get(&entity_id) {
            for im in impls {
                for item in &im.items {
                    match item {
                        ImplItem::Let(l) => {
                            self.gather_let(l, env, &GenPath::default(), &tparams, &mut specs)
                        }
                        ImplItem::Stmt(s) => {
                            self.gather_stmt(s, env, &GenPath::default(), &tparams, &mut specs)
                        }
                        ImplItem::Process(process) => self.note_misplaced(&process.body, &tparams),
                        _ => {}
                    }
                }
            }
        }
        // Every declared slot exists (`let stage: [Cell; N];`); a construction
        // of one (`stage[i] = Cell { .. }`, `= { .. }`) only wires it, so it
        // replaces that slot's declaration and no other.
        let constructed: HashSet<String> = specs
            .iter()
            .filter(|spec| !spec.declared_slot)
            .map(|spec| spec.name.clone())
            .collect();
        specs.retain(|spec| !spec.declared_slot || !constructed.contains(&spec.name));
        // A generated name (`s_0`) shares the parent's namespace with declared
        // ones, and two loops can generate the same name. Recorded here and
        // reported once per site by `report_collisions`.
        // Only entity constructions are instances: `r = Pkt { .. }` on a struct
        // value is gathered here too, and dropped later by `build`, so a
        // reassigned struct is not a second instance named `r`.
        let mut first: HashMap<&str, Span> = HashMap::new();
        let is_instance = |spec: &InstanceSpec<'_>| {
            type_def_id(spec.ty, self.resolved).is_some_and(|id| self.entities.contains_key(&id))
        };
        for spec in specs.iter().filter(|spec| is_instance(spec)) {
            if let Some(&earlier) = first.get(spec.name.as_str()) {
                self.collisions
                    .borrow_mut()
                    .push((spec.name.clone(), spec.site, earlier));
            } else {
                first.insert(&spec.name, spec.site);
            }
        }
        specs
    }

    /// Retain the shape of every entity array in this concrete parent and the
    /// slots that generate elaboration actually constructed. Unresolved
    /// generic bounds yield no fact: without a concrete shape, reporting a
    /// missing slot would be a false positive.
    fn instance_array_facts(
        &self,
        entity_id: DefId,
        env: &HashMap<String, i128>,
        specs: &[InstanceSpec<'a>],
    ) -> Vec<InstanceArrayFact> {
        let mut out = Vec::new();
        let Some(impls) = self.impls.get(&entity_id) else {
            return out;
        };
        let type_params: HashSet<&str> = self
            .entities
            .get(&entity_id)
            .into_iter()
            .flat_map(|entity| &entity.params.params)
            .filter(|parameter| parameter.bound.is_none())
            .map(|parameter| parameter.name.text.as_str())
            .collect();
        for im in impls {
            for item in &im.items {
                let ImplItem::Let(l) = item else {
                    continue;
                };
                let Some(Type::Indexed {
                    base,
                    index: Some(index),
                    ..
                }) = l.ty.as_ref()
                else {
                    continue;
                };
                let base_parameter =
                    type_head_name(base).is_some_and(|name| type_params.contains(name));
                if base_parameter
                    || !type_def_id(base, self.resolved)
                        .is_some_and(|id| self.entities.contains_key(&id))
                {
                    continue;
                }
                let declared: Vec<i128> = match index.as_ref() {
                    Expr::Range { lo, hi, .. } => {
                        let (ParamValue::Int(left), ParamValue::Int(right)) =
                            (eval(lo, env), eval(hi, env))
                        else {
                            continue;
                        };
                        loop_range(left, right)
                    }
                    width => {
                        let ParamValue::Int(width) = eval(width, env) else {
                            continue;
                        };
                        if width < 0 {
                            continue;
                        }
                        (0..width).collect()
                    }
                };
                let built = declared
                    .iter()
                    .copied()
                    .filter(|index| {
                        let slot = format!("{}[{index}]", l.name.text);
                        specs.iter().any(|spec| spec.name == slot)
                    })
                    .collect();
                // Instance labels are small: the facts keep `i64`.
                let narrow = |labels: Vec<i128>| -> Vec<i64> {
                    labels
                        .into_iter()
                        .filter_map(|i| i64::try_from(i).ok())
                        .collect()
                };
                out.push(InstanceArrayFact {
                    name: l.name.text.clone(),
                    declared: narrow(declared),
                    built: narrow(built),
                    span: l.span,
                });
            }
        }
        out
    }

    /// An instance `let`, in either form, as `(instance type, connections,
    /// site span)`:
    /// - `let x: Entity = { .. }` — the type is on the construct.
    /// - `let x: Entity = { .. }` — the type is the annotation; the value is a
    ///   name-less construct (`{ .a = a }`, dotted) or, since a positional/empty
    ///   `{ .. }` lexes as a concatenation, a concat whose parts are positional
    ///   connections.
    /// - `let x: Entity;` — the type is the annotation; no connections (ports
    ///   wired post-declaration).
    fn instance_let(
        &self,
        l: &'a LetDecl,
        tparams: &HashSet<String>,
    ) -> Option<(&'a Type, Vec<ConnectArg>, Span)> {
        // Old form: `= Entity { .. }`.
        if let Some(Expr::Construct {
            ty: Some(ty),
            args,
            span,
            ..
        }) = &l.value
        {
            return Some((ty, args.clone(), *span));
        }
        // New forms need a bare entity-typed annotation. An *array* of an
        // entity (`let stage: [Inc; N]`) is an instance array, built element-wise
        // by `stage[i] = Inc { .. }` assignments — not a single instance here.
        let ann = l.ty.as_ref()?;
        if matches!(ann, Type::Indexed { .. }) {
            return None;
        }
        // A bare type parameter (`let s: T` in `impl Buf<T>`) is data, not an
        // instance, even when an entity is named `T`.
        if type_head_name(ann).is_some_and(|n| tparams.contains(n)) {
            return None;
        }
        if !type_def_id(ann, self.resolved).is_some_and(|id| self.entities.contains_key(&id)) {
            return None;
        }
        match &l.value {
            // `let x: Entity = { .a = a }` — dotted name-less construct.
            Some(Expr::Construct { ty: None, args, .. }) => Some((ann, args.clone(), l.span)),
            // `let x: Entity = { a, b }` / `= {}` — a positional/empty block
            // lexes as a concat; its parts are positional connections.
            Some(Expr::Concat { parts, .. }) => {
                let args = parts
                    .iter()
                    .map(|p| ConnectArg {
                        field: None,
                        value: Some(p.clone()),
                        span: l.span,
                    })
                    .collect();
                Some((ann, args, l.span))
            }
            // `let x: Entity;` — no connections.
            None => Some((ann, Vec::new(), l.span)),
            _ => None,
        }
    }

    /// One instance `let` -> an instance spec (with the current loop bindings
    /// for its connection rendering).
    fn gather_let(
        &self,
        l: &'a LetDecl,
        env: &HashMap<String, i128>,
        at: &GenPath,
        tparams: &HashSet<String>,
        out: &mut Vec<InstanceSpec<'a>>,
    ) {
        // `let stage: [Cell; N];` declares its N instances (#290), and
        // `[[Cell; R]; C]` its C * R (#300); ports are wired afterwards,
        // `stage[i].din = ..`.
        if let (None, Some(ty)) = (&l.value, &l.ty) {
            if let Some((base, slots)) = array_slots(ty, env) {
                let entity = !type_head_name(base).is_some_and(|n| tparams.contains(n))
                    && type_def_id(base, self.resolved)
                        .is_some_and(|id| self.entities.contains_key(&id));
                if entity {
                    for slot in slots {
                        out.push(InstanceSpec {
                            name: at.name(&format!("{}{slot}", l.name.text)),
                            ty: base,
                            args: Vec::new(),
                            attrs: &l.attrs,
                            site: l.span,
                            loop_env: env.clone(),
                            declared_slot: true,
                        });
                    }
                }
            }
        }
        if let Some((ty, args, span)) = self.instance_let(l, tparams) {
            out.push(InstanceSpec {
                name: at.name(&l.name.text),
                ty,
                args,
                attrs: &l.attrs,
                site: span,
                loop_env: env.clone(),
                declared_slot: false,
            });
        }
    }

    /// A statement inside an impl body / loop: `let` instances and `for` loops
    /// (unrolled over a static range, binding the loop variable).
    fn gather_stmt(
        &self,
        s: &'a Stmt,
        env: &HashMap<String, i128>,
        at: &GenPath,
        tparams: &HashSet<String>,
        out: &mut Vec<InstanceSpec<'a>>,
    ) {
        match s {
            Stmt::Let(l) => self.gather_let(l, env, at, tparams, out),
            // Instance-array element construction: `stage[i] = Sub { .. }`. The
            // target renders to the element name (`stage[1]`) with the loop
            // index evaluated, so `stage[i].port` reads resolve to it.
            Stmt::Assign {
                target,
                value:
                    Expr::Construct {
                        ty: Some(ty),
                        args,
                        span,
                        ..
                    },
                ..
            } => {
                out.push(InstanceSpec {
                    name: render_signal(target, env),
                    ty,
                    args: args.clone(),
                    attrs: &[],
                    site: *span,
                    loop_env: env.clone(),
                    declared_slot: false,
                });
            }
            Stmt::For {
                label,
                var,
                range: Expr::Range { lo, hi, .. },
                body,
                ..
            } => {
                if let (ParamValue::Int(a), ParamValue::Int(b)) = (eval(lo, env), eval(hi, env)) {
                    // Inclusive, directional range (`0..2` -> 0,1,2;
                    // `2..0` -> 2,1,0), matching slices/array ranges.
                    for i in loop_range(a, b) {
                        let mut e = env.clone();
                        e.insert(var.text.clone(), i);
                        let at = at.iteration(label.as_ref(), i);
                        for st in &body.stmts {
                            self.gather_stmt(st, &e, &at, tparams, out);
                        }
                    }
                }
            }
            // `if <const> { .. } else { .. }`: a generate-if. The condition is
            // constant-folded; only the taken branch's instances are gathered.
            // A non-constant condition is a behavioral `if`, not a generate-if.
            Stmt::If(iff) => {
                let at = at.branch(iff.label.as_ref());
                self.gather_if(iff, env, &at, tparams, out)
            }
            _ => {}
        }
    }

    /// Emit one error per pair of instances that elaborated to the same name.
    fn report_collisions(&mut self) {
        let mut seen: Vec<(String, Span, Span)> = self.collisions.borrow().clone();
        seen.sort_by_key(|(_, span, _)| (span.file.0, span.start));
        seen.dedup_by_key(|(_, span, _)| (span.file.0, span.start));
        for (name, span, first) in seen {
            self.sink.emit(
                Diagnostic::error(format!("two instances are both named `{name}`"))
                    .with_code(codes::DUPLICATE_ITEM)
                    .at(span)
                    .label(first, format!("the first `{name}` is here"))
                    .help(
                        "an instance inside an unlabelled generate `for` is named after \
                         its loop indices (`s` becomes `s_0`, `s_1`, …), in the same \
                         namespace as every other instance here; rename one of them, or \
                         label the loop (`stages: for …`) to name its instances in their \
                         own scope (`stages[0].s`)",
                    ),
            );
        }
    }

    /// Emit one error per instantiation elaboration could not reach. An
    /// entity is elaborated once per instantiation of *it*, so the same
    /// source line can be recorded several times.
    fn report_misplaced(&mut self) {
        let mut processes: Vec<Span> = self.misplaced_processes.borrow().clone();
        processes.sort_by_key(|span| (span.file.0, span.start));
        processes.dedup();
        for span in processes {
            self.sink.emit(
                Diagnostic::error("a process cannot be built by a run-time `if` or `match`")
                    .with_code(codes::INSTANCE_PLACEMENT)
                    .at(span)
                    .help(
                        "this condition tests a signal, so it is behaviour, not a generate. \
                         Put the process at the top of the entity body and test the condition \
                         inside it, or use a generate `if` whose condition folds to a constant",
                    ),
            );
        }
        let mut seen: Vec<(String, Span)> = self.misplaced.borrow().clone();
        seen.sort_by_key(|(_, span)| (span.file.0, span.start));
        seen.dedup_by_key(|(_, span)| (span.file.0, span.start));
        for (name, span) in seen {
            self.sink.emit(
                Diagnostic::error(format!(
                    "an entity cannot be instantiated in a process: `{name}`"
                ))
                .with_code(codes::INSTANCE_PLACEMENT)
                .at(span)
                .help(
                    "this `if` tests a signal, so it is a process, not a \
                     generate. Instantiate at the top of the entity body, or \
                     inside a generate `if` whose condition folds to a \
                     constant, and drive the instance's ports from the process",
                ),
            );
        }
    }

    /// Record every entity instantiation inside a block that elaboration will
    /// not walk, so it can be reported rather than silently dropped. Nested
    /// `if`/`for`/`match` bodies count too: none of them is reachable once the
    /// enclosing `if` is behavioural.
    fn note_misplaced(&self, b: &Block, tparams: &HashSet<String>) {
        for st in &b.stmts {
            match st {
                Stmt::Let(l) => {
                    if let Some(head) = l.ty.as_ref().and_then(type_head_name) {
                        // A bare type parameter names data, not an instance,
                        // even when an entity happens to share its name — the
                        // same exclusion `gather_instances` makes.
                        if type_def_id(l.ty.as_ref().expect("checked above"), self.resolved)
                            .is_some_and(|id| self.entities.contains_key(&id))
                            && !tparams.contains(head)
                        {
                            self.misplaced
                                .borrow_mut()
                                .push((l.name.text.clone(), l.span));
                        }
                    }
                }
                Stmt::If(inner) => self.note_misplaced_if(inner, tparams),
                Stmt::For { body, .. } => self.note_misplaced(body, tparams),
                Stmt::Match(m) => {
                    for arm in &m.arms {
                        self.note_misplaced(&arm.body, tparams);
                    }
                }
                Stmt::Process(process) => {
                    self.misplaced_processes.borrow_mut().push(process.span);
                }
                _ => {}
            }
        }
    }

    /// Note instances written somewhere structural elaboration cannot reach, so
    /// they are reported rather than silently dropped.
    fn note_misplaced_if(&self, iff: &IfStmt, tparams: &HashSet<String>) {
        self.note_misplaced(&iff.then, tparams);
        match iff.else_.as_deref() {
            Some(ElseBranch::Block(b)) => self.note_misplaced(b, tparams),
            Some(ElseBranch::If(inner)) => self.note_misplaced_if(inner, tparams),
            None => {}
        }
    }

    /// Gather instances from a generate `if`, taking only the branch its
    /// constant condition selects.
    fn gather_if(
        &self,
        iff: &'a IfStmt,
        env: &HashMap<String, i128>,
        at: &GenPath,
        tparams: &HashSet<String>,
        out: &mut Vec<InstanceSpec<'a>>,
    ) {
        match eval(&iff.cond, env) {
            ParamValue::Int(0) => match iff.else_.as_deref() {
                Some(ElseBranch::Block(b)) => {
                    for st in &b.stmts {
                        self.gather_stmt(st, env, at, tparams, out);
                    }
                }
                Some(ElseBranch::If(inner)) => self.gather_if(inner, env, at, tparams, out),
                None => {}
            },
            ParamValue::Int(_) => {
                for st in &iff.then.stmts {
                    self.gather_stmt(st, env, at, tparams, out);
                }
            }
            // A non-constant condition is behavioural — a process, not a
            // generate. Instances here were dropped without a word, so the
            // design ran as though they had never been written.
            ParamValue::Unknown => {
                self.note_misplaced(&iff.then, tparams);
                match iff.else_.as_deref() {
                    Some(ElseBranch::Block(b)) => self.note_misplaced(b, tparams),
                    Some(ElseBranch::If(inner)) => self.note_misplaced_if(inner, tparams),
                    None => {}
                }
            }
        }
    }

    /// Resolve `{ .clk = clk, .count = c }` against the sub-entity's ports, reporting
    /// unknown ports and missing required connections.
    /// The ports of instance `inst` (inside entity `entity_name`'s impls) that
    /// are driven post-declaration by `inst.port = ...` statements — the third
    /// struct-style connection form (`let dut: E; dut.a = a;`).
    fn post_decl_driven(&self, entity_id: DefId, inst: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        if let Some(impls) = self.impls.get(&entity_id) {
            for im in impls {
                for item in &im.items {
                    if let ImplItem::Stmt(s) = item {
                        collect_field_assign_ports(s, inst, &mut out);
                    }
                }
            }
        }
        out
    }

    /// Spec Stage 5 requires every entity parameter to be known after
    /// elaboration. An instantiation that leaves one unbound produced a signal
    /// of unknown width (`E.d.y : ?`) with no diagnostic, failing much later at
    /// the engine. Roots are exempt — a top-level entity is never instantiated,
    /// so its parameters are legitimately open.
    fn check_params_bound(
        &mut self,
        edecl: &EntityDecl,
        params: &[(String, ParamValue)],
        site: Span,
    ) {
        let bound: HashMap<&str, ParamValue> =
            params.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        let missing: Vec<String> = edecl
            .params
            .params
            .iter()
            // Only *value* parameters (`W: integer`) need a number. A type
            // parameter (`Buf<T>`) is bound to a type, which has no
            // `ParamValue`, so requiring one would reject every generic.
            .filter(|p| {
                p.bound
                    .as_ref()
                    .and_then(|t| type_head_name(t))
                    .is_some_and(|b| b == "integer")
            })
            .map(|p| p.name.text.as_str())
            .filter(|n| !matches!(bound.get(n), Some(ParamValue::Int(_))))
            .map(|n| format!("`{n}`"))
            .collect();
        if !missing.is_empty() {
            self.error(
                codes::UNKNOWN_NAME,
                site,
                format!(
                    "`{}` needs a value for {} — an entity parameter must be known at elaboration",
                    edecl.name.text,
                    missing.join(", ")
                ),
            );
        }
    }

    /// A named generic argument must name a parameter the entity declares.
    /// `S<W = 8, Z = 3>` used to bind `Z` into the instance's parameter list
    /// and carry on, so a typo'd parameter silently did nothing.
    fn check_generic_arg_names(&mut self, edecl: &EntityDecl, ty: &Type, site: Span) {
        let Type::Generic { args, .. } = ty else {
            return;
        };
        for arg in args {
            let name = match arg {
                GenericArg::Named { name, .. } | GenericArg::NamedType { name, .. } => name,
                _ => continue,
            };
            if !edecl.params.params.iter().any(|p| p.name.text == name.text) {
                let known: Vec<&str> = edecl
                    .params
                    .params
                    .iter()
                    .map(|p| p.name.text.as_str())
                    .collect();
                let mut d = Diagnostic::error(format!(
                    "`{}` has no parameter `{}`",
                    edecl.name.text, name.text
                ))
                .with_code(codes::UNKNOWN_NAME)
                .at(site);
                if !known.is_empty() {
                    d = d.help(format!("it declares: {}", known.join(", ")));
                }
                self.sink.emit(d);
            }
        }
    }

    /// Match an instance's connection arguments to the entity's ports, checking
    /// widths after parameter substitution and reporting unknown or unconnected
    /// ports.
    #[allow(clippy::too_many_arguments)]
    fn resolve_connections(
        &mut self,
        edecl: &EntityDecl,
        // The instance's name; empty when its inputs are already warned about.
        instance: &str,
        args: &[ConnectArg],
        site: Span,
        env: &HashMap<String, i128>,
        render_env: &HashMap<String, i128>,
        driven: &HashSet<String>,
    ) -> Vec<Connection> {
        let ports: HashMap<&str, &Type> = edecl
            .ports
            .iter()
            .map(|p| (p.name.text.as_str(), &p.ty))
            .collect();
        let mut conns = Vec::new();
        let mut connected: HashSet<String> = HashSet::new();

        for (i, arg) in args.iter().enumerate() {
            // Positional args (`Inv { a, b }`) bind by declaration order; named
            // args (`.clk` / `.clk = sig`) bind by name.
            let port = match &arg.field {
                Some(f) => f.text.clone(),
                None => match edecl.ports.get(i) {
                    Some(p) => p.name.text.clone(),
                    None => {
                        self.error(
                            codes::UNKNOWN_NAME,
                            arg.span,
                            format!(
                                "`{}` has {} port(s); positional connection {} is out of range",
                                edecl.name.text,
                                edecl.ports.len(),
                                i + 1
                            ),
                        );
                        continue;
                    }
                },
            };
            let Some(port_ty) = ports.get(port.as_str()) else {
                self.error(
                    codes::UNKNOWN_NAME,
                    arg.span,
                    format!("`{}` has no port `{port}`", edecl.name.text),
                );
                continue;
            };
            // Every arg carries a value — `.port = signal` or positional
            // `signal`. A value-less arg only reaches here on parser recovery
            // (already diagnosed), so skip it.
            let Some(e) = &arg.value else { continue };
            // An `out`/`inout` port *drives* whatever it is connected to, so
            // that has to name something assignable. `.y = 9` produced a
            // connection to a signal literally named "9", which then flowed
            // on in silence — an `in` port takes a value quite legitimately,
            // and nothing distinguished the two.
            if let Some(port_decl) = edecl.ports.iter().find(|p| p.name.text == port) {
                let dir = port_decl.dir;
                if matches!(dir, Some(Direction::Out) | Some(Direction::Inout))
                    && !is_connection_target(e)
                {
                    let dir = if dir == Some(Direction::Out) {
                        "out"
                    } else {
                        "inout"
                    };
                    self.error(
                        codes::INVALID_ASSIGN_TARGET,
                        arg.span,
                        format!(
                            "`{port}` is an `{dir}` port, so it must be connected to a \
                             signal it can drive, not to a value"
                        ),
                    );
                    continue;
                }
            }
            let signal = render_signal(e, render_env);
            let ty = concrete_ty(port_ty, env);
            connected.insert(port.clone());
            conns.push(Connection {
                port,
                signal,
                ty,
                span: arg.span,
            });
        }

        for p in &edecl.ports {
            // An `in` port must be driven; an `out`/`inout` port may be left
            // open — its value is still readable as `<instance>.<port>`. A port
            // driven post-declaration (`dut.p = x;`) counts as connected.
            // A method's generated ports (`m#called`, `m#p`) are a protocol
            // its callers drive, and default when nothing calls it.
            if !connected.contains(&p.name.text)
                && !driven.contains(&p.name.text)
                && p.dir == Some(Direction::In)
                && !instance.is_empty()
                && !p.name.text.contains('#')
            {
                // An unconnected input isn't an error — it holds its default
                // value (§3.29; "always initialized, may be undriven"). Warn so
                // a forgotten connection is still surfaced.
                // A slot of an instance array is named, since the array's
                // other slots may be wired: a partly wired array still builds
                // every slot, and this one simulates on its defaults.
                let owner = if instance.ends_with(']') {
                    format!("`{instance}` (`{}`)", edecl.name.text)
                } else {
                    format!("`{}`", edecl.name.text)
                };
                self.sink.emit(
                    Diagnostic::warning(format!(
                        "input port `{}` of {owner} is not connected; it holds its default value",
                        p.name.text
                    ))
                    .with_code(codes::UNCONNECTED_INPUT)
                    .at(site)
                    .help(format!(
                        "connect it with `.{} = <signal>`, or leave it if the default is intended",
                        p.name.text
                    )),
                );
            }
        }
        conns
    }

    /// The concrete types of an entity's own signals (ports + impl-level lets)
    /// with `env` substituted, used to width-check the connections made to its
    /// child instances.
    fn entity_signals(
        &self,
        entity_id: DefId,
        env: &HashMap<String, i128>,
    ) -> HashMap<String, EType> {
        let mut sigs = HashMap::new();
        if let Some(edecl) = self.entities.get(&entity_id) {
            for p in &edecl.ports {
                sigs.insert(p.name.text.clone(), concrete_ty(&p.ty, env));
            }
        }
        if let Some(impls) = self.impls.get(&entity_id) {
            for im in impls {
                for item in &im.items {
                    if let ImplItem::Let(l) = item {
                        if let Some(t) = &l.ty {
                            sigs.insert(l.name.text.clone(), concrete_ty(t, env));
                        }
                    }
                }
            }
        }
        sigs
    }

    /// Report a width mismatch when a port and the local signal it connects to
    /// have different, both-known widths (spec 3.17 / 3.18).
    fn check_widths(
        &mut self,
        parent_signals: &HashMap<String, EType>,
        conns: &[Connection],
        site: Span,
    ) {
        for c in conns {
            // `wires[0]` or `bus[0..3]`: the declared signal's element or
            // slice, which a lookup by the rendered text never found, so the
            // connection went unchecked (#654).
            let projected;
            let sig = match parent_signals.get(&c.signal) {
                Some(sig) => sig,
                None => {
                    let nominal = |name: &str| {
                        self.record_structs.contains(name) || self.enums.contains(name)
                    };
                    let field = |owner: &str, name: &str| {
                        let fields = self.struct_fields.get(owner)?;
                        let (_, ty) = fields.iter().find(|(field, _)| field == name)?;
                        // A field's width may name its module's constant
                        // (`unsigned<W>`): unfolded, it checked as no
                        // width at all (#776).
                        let mut env = self.module_consts.clone();
                        if let Some(module) = self.struct_modules.get(owner) {
                            let prefix = format!("{module}::");
                            for (qualified, value) in &self.module_consts {
                                if let Some(leaf) = qualified
                                    .strip_prefix(&prefix)
                                    .filter(|leaf| !leaf.contains("::"))
                                {
                                    env.insert(leaf.to_string(), *value);
                                }
                            }
                        }
                        Some(concrete_ty(ty, &env))
                    };
                    let Some(found) = project_signal(
                        &c.signal,
                        parent_signals,
                        &nominal,
                        &field,
                        &self.family_elements,
                    ) else {
                        continue;
                    };
                    projected = found;
                    &projected
                }
            };
            // A struct port connects field by field, by name: another struct,
            // or a vector, of the same width matched no field and the
            // connection was dropped in silence (#186).
            let record =
                |ty: &EType| matches!(ty, EType::Named(name) if self.record_structs.contains(name));
            // A kernel scalar port is as definite as a struct one: `integer`
            // wired to a `Bool` or a `real` passed (#651). A port named by a
            // generic parameter (`input: T`) still takes any type (#226).
            let kernel = |ty: &EType| {
                matches!(ty, EType::Named(name) if matches!(
                    name.as_str(),
                    "integer" | "natural" | "real" | "Bit" | "Logic" | "ULogic" | "Bool" | "Char"
                ))
            };
            // A user enum is as definite too: `Color` wired to `State` (of
            // other widths) crashed a testbench at run time (#719).
            let user_enum =
                |ty: &EType| matches!(ty, EType::Named(name) if self.enums.contains(name));
            let definite = |ty: &EType| record(ty) || kernel(ty) || user_enum(ty);
            // `Bit`, `Logic` and `ULogic` connect to one another, as a
            // `Logic` clock drives a `Bit` port.
            let logic = |name: &str| matches!(name, "Bit" | "Logic" | "ULogic");
            let mismatched = match (&c.ty, sig) {
                (EType::Named(port), EType::Named(signal)) => {
                    port != signal
                        && !(logic(port) && logic(signal))
                        && definite(&c.ty)
                        && definite(sig)
                }
                (EType::Named(_), EType::Array { .. }) | (EType::Array { .. }, EType::Named(_)) => {
                    definite(&c.ty) || definite(sig)
                }
                // An array's elements have their own shape: `unsigned<4>`
                // wired to `[unsigned<16>; 4]` matched on the outer length
                // alone (#719).
                (EType::Array { elem: port, .. }, EType::Array { elem: signal, .. }) => {
                    let bit = |ty: &EType| {
                        matches!(ty, EType::Named(name)
                            if logic(name) || self.vector_families.contains(name))
                            || !definite(ty)
                    };
                    elements_differ(port, signal, &bit)
                }
                (EType::Other(port), EType::Other(signal)) => value_arguments_differ(port, signal),
                _ => false,
            };
            if mismatched {
                self.error(
                    codes::TYPE_MISMATCH,
                    site,
                    format!(
                        "type mismatch on port `{}`: the port is `{}` but `{}` is `{}`",
                        c.port, c.ty, c.signal, sig
                    ),
                );
                continue;
            }
            if let (Some(pw), Some(sw)) = (c.ty.width(), sig.width()) {
                if pw != sw {
                    self.error(
                        codes::TYPE_MISMATCH,
                        site,
                        format!(
                            "width mismatch on port `{}`: the port is `{}` but `{}` is `{}`",
                            c.port, c.ty, c.signal, sig
                        ),
                    );
                }
            }
        }
    }

    /// Append an instance to the hierarchy and return its id.
    fn push(&mut self, inst: Instance) -> InstanceId {
        let id = InstanceId(self.out.instances.len() as u32);
        self.out.instances.push(inst);
        id
    }

    /// Emit an error diagnostic with a stable code at `span`.
    fn error(&mut self, code: &'static str, span: Span, msg: String) {
        self.sink
            .emit(Diagnostic::error(msg).with_code(code).at(span));
    }
}

/// An instance-construction site discovered in an impl body.
struct InstanceSpec<'a> {
    /// Instance name as written at the construction site.
    name: String,
    /// Entity type being instantiated, with its generic arguments.
    ty: &'a Type,
    /// Port connections written at this site.
    args: Vec<ConnectArg>,
    /// Attributes attached to the instance.
    attrs: &'a [Attr],
    /// Span of the construction site, for diagnostics.
    site: Span,
    /// Loop-variable bindings for a generated instance (`for i in 0..N`),
    /// substituted into the connection signal names (`wires[i]`).
    loop_env: HashMap<String, i128>,
    /// A slot of an instance array made by its declaration; an element
    /// construction of the same slot replaces it.
    declared_slot: bool,
}

/// A path as the names between its `::`.
fn path_text(path: &Path) -> String {
    let names: Vec<&str> = path.segments.iter().map(|s| s.text.as_str()).collect();
    names.join("::")
}

/// The last name of a plain type path.
fn leaf_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.segments.last().map(|name| name.text.clone()),
        _ => None,
    }
}

/// The name in the constant environment of the number that `integer(path)` is,
/// `path` naming a variant or a constant that is one.
fn variant_number_key(path: &str) -> String {
    format!("integer({path})")
}

/// Every module-level constant that folds to an integer, in as many passes
/// as one constant takes to name another, and the number of every variant
/// under its [`variant_number_key`].
fn module_constants(modules: &[Module]) -> HashMap<String, i128> {
    // Each constant with its module's path, evaluated with its own module's
    // constants by bare name and every module's by qualified name.
    let constants: Vec<(String, &ConstDecl)> = modules
        .iter()
        .flat_map(|module| {
            let path = path_text(&module.path);
            module.items.iter().filter_map(move |item| match item {
                Item::Const(constant) => Some((path.clone(), constant)),
                _ => None,
            })
        })
        .collect();
    // `impl From<State> for integer` says what `integer(state)` is instead.
    let converted: HashSet<String> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            Item::Impl(im) if im.trait_.as_ref()?.segments.last()?.text == "From" => {
                let source = leaf_name(&im.trait_args.first()?.as_type()?)?;
                (leaf_name(&im.target)? == "integer").then_some(source)
            }
            _ => None,
        })
        .collect();
    let enums: Vec<(String, &EnumDecl)> = modules
        .iter()
        .flat_map(|module| {
            let path = path_text(&module.path);
            module.items.iter().filter_map(move |item| match item {
                Item::Enum(declaration) => Some((path.clone(), declaration)),
                _ => None,
            })
        })
        .filter(|(_, declaration)| !converted.contains(&declaration.name.text))
        .collect();
    let mut out: HashMap<String, i128> = HashMap::new();
    loop {
        let before = out.len();
        for (module, declaration) in &enums {
            let mut next = Some(0i128);
            for variant in &declaration.variants {
                let number = match &variant.value {
                    Some(value) => match eval(value, &module_scope(module, &out)) {
                        ParamValue::Int(number) => Some(number),
                        ParamValue::Unknown => None,
                    },
                    None => next,
                };
                if let Some(number) = number {
                    let (owner, name) = (&declaration.name.text, &variant.name.text);
                    out.insert(
                        variant_number_key(&format!("{module}::{owner}::{name}")),
                        number,
                    );
                }
                next = number.and_then(|number| number.checked_add(1));
            }
        }
        for (module, constant) in &constants {
            let key = format!("{module}::{}", constant.name.text);
            if out.contains_key(&key) {
                continue;
            }
            let scope = module_scope(module, &out);
            if let ParamValue::Int(value) = eval(&constant.value, &scope) {
                out.insert(key.clone(), value);
            }
            if let Some(number) = variant_number(&constant.value, &scope) {
                out.insert(variant_number_key(&key), number);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// `constants` with those of `module` by their bare names too.
fn module_scope(module: &str, constants: &HashMap<String, i128>) -> HashMap<String, i128> {
    let prefix = format!("{module}::");
    let mut scope = constants.clone();
    for (name, value) in constants {
        if let Some(leaf) = name
            .strip_prefix(&prefix)
            .filter(|leaf| !leaf.contains("::"))
        {
            scope.insert(leaf.to_string(), *value);
        }
    }
    scope
}

/// What `integer(e)` gives where `e` names a variant of an enum.
fn variant_number(e: &Expr, env: &HashMap<String, i128>) -> Option<i128> {
    let Expr::Path(path) = e else {
        return None;
    };
    let path = path_text(path);
    let (exact, suffix) = (variant_number_key(&path), format!("::{path})"));
    if let Some(&number) = env.get(&exact) {
        return Some(number);
    }
    let mut found = env
        .iter()
        .filter(|(name, _)| name.starts_with("integer(") && name.ends_with(&suffix));
    match (found.next(), found.next()) {
        (Some((_, &number)), None) => Some(number),
        _ => None,
    }
}

/// The `Int`-valued subset of a param list, as a substitution environment.
fn param_env(params: &[(String, ParamValue)]) -> HashMap<String, i128> {
    params
        .iter()
        .filter_map(|(n, v)| match v {
            ParamValue::Int(i) => Some((n.clone(), *i)),
            ParamValue::Unknown => None,
        })
        .collect()
}

/// Map the construct's generic arguments to the entity's parameter names,
/// evaluating each in `env` (the instantiating scope's parameters).
fn eval_params(
    edecl: &EntityDecl,
    ty: &Type,
    env: &HashMap<String, i128>,
) -> Vec<(String, ParamValue)> {
    let args: &[GenericArg] = match ty {
        Type::Generic { args, .. } => args,
        _ => &[],
    };
    let mut out = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        match arg {
            GenericArg::Named { name, value } => out.push((name.text.clone(), eval(value, env))),
            GenericArg::NamedType { name, .. } => {
                out.push((name.text.clone(), ParamValue::Unknown));
            }
            GenericArg::Positional(value) => {
                let name = edecl
                    .params
                    .params
                    .get(i)
                    .map(|p| p.name.text.clone())
                    .unwrap_or_else(|| format!("arg{i}"));
                out.push((name, eval(value, env)));
            }
            GenericArg::PositionalType(_) => {
                let name = edecl
                    .params
                    .params
                    .get(i)
                    .map(|p| p.name.text.clone())
                    .unwrap_or_else(|| format!("arg{i}"));
                out.push((name, ParamValue::Unknown));
            }
        }
    }
    out
}

/// The values a `for i in left..right` loop visits. Endpoints are **inclusive and
/// directional**, matching bit slices and array ranges: `0..2` -> 0,1,2 and
/// `2..0` -> 2,1,0. (Kept in sync with `crate::ir::loop_range`, which owns the
/// canonical definition; the crate layering forbids depending on it here.)
/// Where a generated instance sits: the labelled generate scopes around it,
/// and the indices of the unlabelled loops inside the innermost one. This is
/// the one naming authority for generated instances; the IR's generate walk
/// uses it too, so the hierarchy and the signal names cannot disagree.
///
/// - An unlabelled loop appends its index, outermost first: `s_0_1`.
/// - `stages: for k in ..` opens one scope per iteration: `stages[0].s`.
/// - `tap: if ..` opens one scope for whichever branch is taken: `tap.s`.
///
/// A scope is a `.`-separated path prefix, so the waveform writer and the
/// debugger, which split instance paths on `.`, nest it for free.
#[derive(Clone, Debug, Default)]
pub struct GenPath {
    scope: String,
    loop_path: Vec<i64>,
}

impl GenPath {
    /// The elaborated name of `base` declared here.
    pub fn name(&self, base: &str) -> String {
        let mut name = format!("{}{base}", self.scope);
        for index in &self.loop_path {
            name.push_str(&format!("_{index}"));
        }
        name
    }

    /// The position inside iteration `index` of a loop labelled `label`.
    pub fn iteration(&self, label: Option<&Ident>, index: i128) -> GenPath {
        match label {
            Some(label) => GenPath {
                scope: format!("{}[{index}].", self.name(&label.text)),
                loop_path: Vec::new(),
            },
            None => {
                let mut at = self.clone();
                at.loop_path.push(index as i64);
                at
            }
        }
    }

    /// The position inside an `if` labelled `label`, whichever branch runs.
    pub fn branch(&self, label: Option<&Ident>) -> GenPath {
        match label {
            Some(label) => GenPath {
                scope: format!("{}.", self.name(&label.text)),
                loop_path: Vec::new(),
            },
            None => self.clone(),
        }
    }
}

fn loop_range(a: i128, b: i128) -> Vec<i128> {
    if a <= b {
        (a..=b).collect()
    } else {
        (b..=a).rev().collect()
    }
}

/// Constant-evaluate a parameter expression (spec 3.3 const exprs), resolving
/// bare identifiers against `env`.
fn eval(e: &Expr, env: &HashMap<String, i128>) -> ParamValue {
    use ParamValue::{Int, Unknown};
    match e {
        Expr::Int { text, .. } => parse_int(text).map(Int).unwrap_or(Unknown),
        // `if true { … }` is a generate condition, as `if 1 == 1` is.
        Expr::Path(p)
            if p.segments
                .last()
                .is_some_and(|s| s.text == "true" || s.text == "false")
                && !env.contains_key(&p.segments[0].text) =>
        {
            Int(i128::from(
                p.segments.last().is_some_and(|s| s.text == "true"),
            ))
        }
        Expr::Path(p) if p.segments.len() == 1 => env
            .get(&p.segments[0].text)
            .copied()
            .map(Int)
            .unwrap_or(Unknown),
        // `std::sim::FS`, `pkg::N`: a qualified constant is the module
        // constant of that name; it read unknown (#614). A path through an
        // alias (`sim::FS` after `use std::sim`) is the one constant whose
        // qualified name ends in it.
        Expr::Path(p) => {
            let path = path_text(p);
            if let Some(&value) = env.get(&path) {
                return Int(value);
            }
            let suffix = format!("::{path}");
            let mut found = env.iter().filter(|(name, _)| name.ends_with(&suffix));
            match (found.next(), found.next()) {
                (Some((_, &value)), None) => Int(value),
                _ => Unknown,
            }
        }
        // `integer(State::Done)`: the number the source declares.
        Expr::Call { callee, args, .. } => match (callee.as_ref(), args.as_slice()) {
            (Expr::Path(target), [value]) if matches!(target.segments.as_slice(), [name] if name.text == "integer") => {
                variant_number(value, env).map_or_else(|| eval(value, env), Int)
            }
            _ => Unknown,
        },
        Expr::Unary { op, rhs, .. } => match (op, eval(rhs, env)) {
            (UnOp::Neg, Int(v)) => v.checked_neg().map(Int).unwrap_or(Unknown),
            // `not` is boolean negation, as lowering folds it: bitwise, `not
            // true` was -2, nonzero, and a generate `if not c` took the
            // wrong branch (#611).
            (UnOp::Not, Int(v)) => Int(i128::from(v == 0)),
            _ => Unknown,
        },
        Expr::Binary { op, lhs, rhs, .. } => match (eval(lhs, env), eval(rhs, env)) {
            (Int(a), Int(b)) => match op {
                BinOp::Add => a.checked_add(b).map(Int).unwrap_or(Unknown),
                BinOp::Sub => a.checked_sub(b).map(Int).unwrap_or(Unknown),
                BinOp::Mul => a.checked_mul(b).map(Int).unwrap_or(Unknown),
                BinOp::Div => a.checked_div(b).map(Int).unwrap_or(Unknown),
                BinOp::Rem => a.checked_rem(b).map(Int).unwrap_or(Unknown),
                BinOp::Shl => u32::try_from(b)
                    .ok()
                    .and_then(|shift| a.checked_shl(shift))
                    .map(Int)
                    .unwrap_or(Unknown),
                BinOp::Shr => u32::try_from(b)
                    .ok()
                    .and_then(|shift| a.checked_shr(shift))
                    .map(Int)
                    .unwrap_or(Unknown),
                BinOp::And => Int(a & b),
                BinOp::Or => Int(a | b),
                // Comparisons yield 1/0, for `if`-generate conditions.
                BinOp::Eq => Int(i128::from(a == b)),
                BinOp::Ne => Int(i128::from(a != b)),
                BinOp::Lt => Int(i128::from(a < b)),
                BinOp::Le => Int(i128::from(a <= b)),
                BinOp::Gt => Int(i128::from(a > b)),
                BinOp::Ge => Int(i128::from(a >= b)),
                _ => Unknown,
            },
            _ => Unknown,
        },
        _ => Unknown,
    }
}

/// Resolve a port/signal type to a structured [`EType`] with `env` substituted.
/// The type of a connected element or slice (`wires[0]`, `bus[0..3]`) of a
/// declared signal.
fn project_signal(
    signal: &str,
    signals: &HashMap<String, EType>,
    nominal: &dyn Fn(&str) -> bool,
    field: &dyn Fn(&str, &str) -> Option<EType>,
    families: &HashMap<String, EType>,
) -> Option<EType> {
    let first = signal.find(['[', '.'])?;
    let mut current = signals.get(&signal[..first])?.clone();
    let mut rest = &signal[first..];
    // `mat[0][1]`, `pkt.a`, `pts[0].a`: each step projects the type the
    // previous one gave (#719).
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('[') {
            let (inner, after) = after.split_once(']')?;
            if inner.contains('[') {
                return None;
            }
            current = project_once(&current, inner, nominal, families)?;
            rest = after;
        } else if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['[', '.']).unwrap_or(after.len());
            let EType::Named(owner) = &current else {
                return None;
            };
            current = field(owner, &after[..end])?;
            rest = &after[end..];
        } else {
            return None;
        }
    }
    Some(current)
}

/// One index or slice (`0`, `2..5`) of an array type.
fn project_once(
    ty: &EType,
    inner: &str,
    nominal: &dyn Fn(&str) -> bool,
    families: &HashMap<String, EType>,
) -> Option<EType> {
    let EType::Array { elem, .. } = ty else {
        return None;
    };
    match inner.split_once("..") {
        Some((lo, hi)) => {
            let (lo, hi) = (
                lo.trim().parse::<i64>().ok()?,
                hi.trim().parse::<i64>().ok()?,
            );
            Some(EType::Array {
                elem: elem.clone(),
                len: u32::try_from(lo.abs_diff(hi) + 1).ok(),
            })
        }
        None => {
            inner.trim().parse::<i64>().ok()?;
            match elem.as_ref() {
                EType::Array { .. } => Some(elem.as_ref().clone()),
                // A vector's element names its family (`unsigned<8>`): the
                // type of `v[3]` is what the family is declared over.
                EType::Named(name) if families.contains_key(name) => families.get(name).cloned(),
                EType::Named(name)
                    if matches!(
                        name.as_str(),
                        "integer"
                            | "natural"
                            | "real"
                            | "Bit"
                            | "Logic"
                            | "ULogic"
                            | "Bool"
                            | "Char"
                    ) =>
                {
                    Some(elem.as_ref().clone())
                }
                // An element of an array of records, enums or newtypes
                // (`pts[0]` of `[Other; 2]`) is that type (#719).
                EType::Named(name) if nominal(name) => Some(elem.as_ref().clone()),
                _ => None,
            }
        }
    }
}

fn concrete_ty(t: &Type, env: &HashMap<String, i128>) -> EType {
    match t {
        // A bare type name — `integer`, a bit-vector family (`unsigned`), a scalar
        // enum (`Bit`), or a struct — is just its name here (no width; the
        // width check skips it).
        Type::Path(p) => match p.segments.last().map(|s| s.text.as_str()) {
            Some(name) => EType::Named(name.to_string()),
            None => EType::Other(String::new()),
        },
        Type::Indexed { base, index, .. } => {
            let len = index.as_deref().and_then(|i| index_width(i, env));
            EType::Array {
                elem: Box::new(concrete_ty(base, env)),
                len,
            }
        }
        // Bus-mode and generic types don't carry a simple scalar width; keep a
        // rendered form for display and skip width checking on them.
        Type::Generic { .. } | Type::View { .. } | Type::Tuple { .. } => {
            EType::Other(render_concrete(t, env))
        }
    }
}

/// The bit width implied by a type index: a single value is the width itself
/// (`unsigned<8>` -> 8); a descending/ascending range is its span (`[31..0]` -> 32).
fn index_width(index: &Expr, env: &HashMap<String, i128>) -> Option<u32> {
    if let Expr::Range { lo, hi, .. } = index {
        if let (ParamValue::Int(a), ParamValue::Int(b)) = (eval(lo, env), eval(hi, env)) {
            return u32::try_from((a - b).unsigned_abs()).ok()?.checked_add(1);
        }
        return None;
    }
    match eval(index, env) {
        ParamValue::Int(v) if v >= 0 => u32::try_from(v).ok(),
        _ => None,
    }
}

/// Render a port type with parameter widths substituted (`unsigned<W>` with `W=8`
/// becomes `unsigned<8>`; unresolved widths keep their symbolic form).
fn render_concrete(t: &Type, env: &HashMap<String, i128>) -> String {
    match t {
        Type::Path(p) => p
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::"),
        Type::Indexed {
            base,
            index: Some(index),
            vector: true,
            ..
        } => format!(
            "{}<{}>",
            render_concrete(base, env),
            render_index(index, env)
        ),
        Type::Indexed { base, index, .. } => match index {
            Some(index) => {
                format!(
                    "[{}; {}]",
                    render_concrete(base, env),
                    render_index(index, env)
                )
            }
            None => format!("[{}]", render_concrete(base, env)),
        },
        Type::Generic { base, args, .. } => {
            let inner = args
                .iter()
                .map(|a| match a {
                    GenericArg::Positional(e) => render_index(e, env),
                    GenericArg::PositionalType(ty) => render_concrete(ty, env),
                    GenericArg::Named { name, value } => {
                        format!("{} = {}", name.text, render_index(value, env))
                    }
                    GenericArg::NamedType { name, ty } => {
                        format!("{} = {}", name.text, render_concrete(ty, env))
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}<{inner}>", render_concrete(base, env))
        }
        Type::View { view, target, .. } => format!(
            "{} {}",
            view.segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("::"),
            render_concrete(target, env)
        ),
        Type::Tuple { elems, .. } => format!(
            "({})",
            elems
                .iter()
                .map(|elem| render_concrete(elem, env))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Render a type-index expression, substituting a constant value when known.
fn render_index(e: &Expr, env: &HashMap<String, i128>) -> String {
    match eval(e, env) {
        ParamValue::Int(v) => v.to_string(),
        ParamValue::Unknown => render_expr(e),
    }
}

/// Render an expression as source-like text, for tree output and
/// diagnostics.
fn render_expr(e: &Expr) -> String {
    match e {
        Expr::Path(p) => p
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::"),
        Expr::Int { text, .. } => text.clone(),
        Expr::Range { lo, hi, .. } => format!("{}..{}", render_expr(lo), render_expr(hi)),
        Expr::Index { base, index, .. } => format!("{}[{}]", render_expr(base), render_expr(index)),
        _ => "?".to_string(),
    }
}

/// Parse an integer literal, honouring `0x`/`0b` prefixes and `_`
/// separators. `None` when the text is not a literal.
/// A literal's value as the elaborator holds it. One from `2^63` to
/// `u64::MAX` (`0x8000_0000_0000_0000`) is its 64-bit pattern, as lowering
/// keeps constants; it read as unknown, so a parameter given it was missing
/// and a generate `if` on it became a process (#484).
// ponytail: such a value is negative as an `i64`, so an ordered comparison
// of it during elaboration (`MASK > 5`) reads it below zero; widen the
// elaborator's values to `i128` if that is ever needed.
/// An unsigned 64-bit literal is its value: `0x8000_0000_0000_0000` is
/// above zero, as lowering compares it, not `i64::MIN` (#624).
fn parse_int(text: &str) -> Option<i128> {
    let normalized = text.trim().replace('_', "");
    let t = normalized.as_str();
    let wide = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        u64::from_str_radix(b, 2).ok()
    } else {
        t.parse::<u64>().ok()
    };
    wide.map(i128::from)
}

/// Render the local signal a port connects to. Bare paths render as their name;
/// other expressions render to a placeholder for the tree view.
/// Collect ports of instance `inst` assigned as `inst.port = ...` anywhere in
/// a statement (walking `if`/`for`/`match` bodies). Used to treat those ports
/// as connected for the missing-connection check (spec 3.12, form 3).
fn collect_field_assign_ports(s: &Stmt, inst: &str, out: &mut HashSet<String>) {
    match s {
        Stmt::Assign {
            target: Expr::Field { base, field, .. },
            ..
        } => {
            match base.as_ref() {
                Expr::Path(p) if p.segments.len() == 1 && p.segments[0].text == inst => {
                    out.insert(field.text.clone());
                }
                // An instance-array element (`cells[0].a = ..`, `inst` being
                // `cells[0]`), which W-P012 called unconnected. A literal index
                // names one element; a computed one (`cells[k]` in a loop) may
                // name any, so it counts for all.
                // ponytail: no loop-range evaluation, so `cells[k]` over
                // `1..2` also covers `cells[0]`; a forgotten element 0 then
                // goes unwarned.
                // `grid[1][0].a` names one element of a nested array (#300).
                Expr::Index { .. } => {
                    let mut root = base.as_ref();
                    let mut labels = Vec::new();
                    while let Expr::Index { base, index, .. } = root {
                        labels.push(match index.as_ref() {
                            Expr::Int { text, .. } => Some(text.clone()),
                            _ => None,
                        });
                        root = base;
                    }
                    if let Expr::Path(p) = root {
                        let name = &p.segments[0].text;
                        let element = match labels.iter().rev().cloned().collect::<Option<Vec<_>>>()
                        {
                            Some(labels) => inst == format!("{name}[{}]", labels.join("][")),
                            None => inst.starts_with(&format!("{name}[")),
                        };
                        if p.segments.len() == 1 && element {
                            out.insert(field.text.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        Stmt::If(iff) => {
            for st in &iff.then.stmts {
                collect_field_assign_ports(st, inst, out);
            }
            let mut br = iff.else_.as_deref();
            while let Some(b) = br {
                match b {
                    ElseBranch::Block(blk) => {
                        for st in &blk.stmts {
                            collect_field_assign_ports(st, inst, out);
                        }
                        br = None;
                    }
                    ElseBranch::If(inner) => {
                        for st in &inner.then.stmts {
                            collect_field_assign_ports(st, inst, out);
                        }
                        br = inner.else_.as_deref();
                    }
                }
            }
        }
        Stmt::For { body, .. } => {
            for st in &body.stmts {
                collect_field_assign_ports(st, inst, out);
            }
        }
        Stmt::Match(m) => {
            for arm in &m.arms {
                for st in &arm.body.stmts {
                    collect_field_assign_ports(st, inst, out);
                }
            }
        }
        _ => {}
    }
}

/// Whether an expression names storage a port can drive. Mirrors the shapes
/// `render_signal` can turn into a signal path.
fn is_connection_target(e: &Expr) -> bool {
    match e {
        Expr::Path(_) => true,
        Expr::Index { base, .. } | Expr::Field { base, .. } => is_connection_target(base),
        _ => false,
    }
}

/// Render the signal path an expression names, substituting any elaboration
/// parameters it indexes with.
fn render_signal(e: &Expr, env: &HashMap<String, i128>) -> String {
    match e {
        Expr::Path(p) => p
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("::"),
        Expr::Int { text, .. } => text.clone(),
        Expr::CharLit { ch, .. } => format!("'{ch}'"),
        // An indexed connection (`wires[i]`) names the flattened element
        // signal, with the (loop/const) index evaluated.
        Expr::Index { base, index, .. } => {
            let b = render_signal(base, env);
            // A constant slice keeps its bounds (`ai[2..]`), so a testbench
            // binds the port's positions to the labels it selects (#358).
            let bound = |bound: &Option<Box<Expr>>| match bound {
                Some(bound) => match eval(bound, env) {
                    ParamValue::Int(i) => Some(i.to_string()),
                    _ => None,
                },
                None => Some(String::new()),
            };
            let slice = match index.as_ref() {
                Expr::Range { lo, hi, .. } => {
                    bound(&Some(lo.clone())).zip(bound(&Some(hi.clone())))
                }
                Expr::PartialRange { lo, hi, .. } => bound(lo).zip(bound(hi)),
                _ => None,
            };
            if let Some((lo, hi)) = slice {
                return format!("{b}[{lo}..{hi}]");
            }
            match eval(index, env) {
                ParamValue::Int(i) => format!("{b}[{i}]"),
                _ => format!("{b}[<expr>]"),
            }
        }
        Expr::Field { base, field, .. } => format!("{}.{}", render_signal(base, env), field.text),
        _ => "<expr>".to_string(),
    }
}

/// An instance array's element type and slot suffixes, outer index first:
/// `[[Cell; 2]; 3]` is three rows of `[Cell; 2]`, slots `[0][0]` to `[2][1]`.
/// `None` for a type that is not indexed, or a bound that does not fold.
pub(crate) fn instance_array_slots<'t>(
    ty: &'t Type,
    env: &HashMap<String, i64>,
) -> Option<(&'t Type, Vec<String>)> {
    let env: HashMap<String, i128> = env
        .iter()
        .map(|(name, value)| (name.clone(), i128::from(*value)))
        .collect();
    array_slots(ty, &env)
}

/// [`instance_array_slots`] over elaboration's own constants.
fn array_slots<'t>(ty: &'t Type, env: &HashMap<String, i128>) -> Option<(&'t Type, Vec<String>)> {
    let Type::Indexed {
        base,
        index: Some(index),
        ..
    } = ty
    else {
        return None;
    };
    let labels = match index.as_ref() {
        Expr::Range { lo, hi, .. } => match (eval(lo, env), eval(hi, env)) {
            (ParamValue::Int(left), ParamValue::Int(right)) => loop_range(left, right),
            _ => return None,
        },
        count => match eval(count, env) {
            ParamValue::Int(count) if count > 0 => loop_range(0, count - 1),
            _ => return None,
        },
    };
    let (element, inner) = match base.as_ref() {
        Type::Indexed { .. } => array_slots(base, env)?,
        element => (element, vec![String::new()]),
    };
    let slots = labels
        .iter()
        .flat_map(|label| inner.iter().map(move |rest| format!("[{label}]{rest}")))
        .collect();
    Some((element, slots))
}

/// The leading name of a type expression, looking through generic
/// application and indexing.
fn type_head_name(ty: &Type) -> Option<&str> {
    match ty {
        Type::Path(p) => p.segments.first().map(|s| s.text.as_str()),
        Type::Generic { base, .. } | Type::Indexed { base, .. } => type_head_name(base),
        Type::View { view, .. } => view.segments.last().map(|i| i.text.as_str()),
        Type::Tuple { .. } => None,
    }
}

/// The definition a type expression ultimately names, or `None` when it
/// resolves to nothing.
fn type_def_id(ty: &Type, resolved: &Resolved) -> Option<DefId> {
    match ty {
        Type::Path(path) => resolved.resolved(path.span),
        Type::Generic { base, .. } | Type::Indexed { base, .. } => type_def_id(base, resolved),
        Type::View { view, .. } => resolved.resolved(view.span),
        Type::Tuple { .. } => None,
    }
}

/// Render a parameter list as `<W = 8>` for tree output; empty when there
/// are no parameters.
fn format_params(params: &[(String, ParamValue)]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let inner = params
        .iter()
        .map(|(n, v)| match v {
            ParamValue::Int(i) => format!("{n}={i}"),
            ParamValue::Unknown => format!("{n}=?"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("<{inner}>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::FileId;

    /// Elaborate `src` with the minimal library types the tests need, returning
    /// the hierarchy and its error count.
    fn elaborate_src(src: &str) -> (Hierarchy, usize) {
        // unsigned/signed are `#[vector]` library types, not seeded.
        let src = format!("{src}\nstruct unsigned([Logic]);\nstruct signed([Logic]);\n");
        let src = src.as_str();
        let mut sink = DiagnosticSink::new();
        let mut module = crate::syntax::parse_module(FileId(0), src, &mut sink);
        assert_eq!(sink.error_count(), 0, "source failed to parse:\n{src}");
        let modules = std::slice::from_mut(&mut module);
        let resolved = crate::resolve::resolve(modules, &mut sink);
        let typed = crate::types::check(modules, &resolved, &mut sink);
        let before = sink.error_count();
        let hier = elaborate(modules, &resolved, &typed, &mut sink);
        (hier, sink.error_count() - before)
    }

    /// As `elaborate_src`, but through the root selection `check` uses.
    fn check_src(src: &str) -> usize {
        let src = format!("{src}\nstruct unsigned([Logic]);\nstruct signed([Logic]);\n");
        let mut sink = DiagnosticSink::new();
        let mut module = crate::syntax::parse_module(FileId(0), &src, &mut sink);
        assert_eq!(sink.error_count(), 0, "source failed to parse:\n{src}");
        let modules = std::slice::from_mut(&mut module);
        let resolved = crate::resolve::resolve(modules, &mut sink);
        let typed = crate::types::check(modules, &resolved, &mut sink);
        let before = sink.error_count();
        elaborate_for_check(modules, &resolved, &typed, &mut sink);
        sink.error_count() - before
    }

    #[test]
    /// Two entities with the same leaf name in different modules must stay
    /// distinct, since instances are keyed by definition rather than spelling.
    fn equal_entity_leaves_keep_their_resolved_identity() {
        let sources = [
            (
                "module a; pub entity Cell { a: Bit in } impl Cell {}",
                FileId(0),
            ),
            (
                "module b; pub entity Cell { b: Bit in } impl Cell {}",
                FileId(1),
            ),
            (
                "module user; entity Top { a: Bit in, b: Bit in } \
                 impl Top { \
                   let left: a::Cell = { .a = a }; \
                   let right: b::Cell = { .b = b }; \
                 }",
                FileId(2),
            ),
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<Module> = sources
            .iter()
            .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
            .collect();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let hierarchy = elaborate(&modules, &resolved, &typed, &mut sink);

        assert!(
            sink.diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.code != Some(crate::diag::codes::DUPLICATE_ITEM)),
            "separate modules may declare the same entity leaf"
        );

        let root = hierarchy.instance(hierarchy.roots[0]);
        let children: Vec<&Instance> = root
            .children
            .iter()
            .map(|child| hierarchy.instance(*child))
            .collect();
        assert_eq!(children.len(), 2);
        assert_ne!(children[0].entity_id, children[1].entity_id);
        assert_eq!(children[0].connections[0].port, "a");
        assert_eq!(children[1].connections[0].port, "b");
    }

    /// An entity instantiated inside a *behavioural* `if` — one whose
    /// condition tests a signal, i.e. a process — was gathered by nothing and
    /// dropped without a word: the design compiled, ran, and behaved as though
    /// the instance had never been written. Only a generate `if`, whose
    /// condition folds to a constant, may hold one.
    #[test]
    fn an_entity_cannot_be_instantiated_in_a_process() {
        const CELL: &str = "module m;\n\
            entity Cell { i: Bit in, o: Bit out }\n\
            impl Cell { o = i; }\n";

        // A process is behavioral regardless of whether an inner condition
        // could otherwise fold as a generate condition.
        let (_, process) = elaborate_src(&format!(
            "{CELL}entity Top {{ clk: Bit in, y: Bit out }}\n\
             impl Top {{ y = clk; build: process {{ if clk.rising() {{ let c: Cell = {{ .i = clk }}; }} }} }}\n"
        ));
        assert_eq!(process, 1, "reported, not silently dropped");

        // Nested inside a process, at depth.
        let (_, nested) = elaborate_src(&format!(
            "{CELL}entity Top {{ clk: Bit in, y: Bit out }}\n\
             impl Top {{ y = clk; build: process {{ if clk.rising() {{ if 1 == 1 {{ let c: Cell = {{ .i = clk }}; }} }} }} }}\n"
        ));
        assert_eq!(
            nested, 1,
            "a generate inside a process is still unreachable"
        );

        // The `else` branch of a process counts too.
        let (_, else_arm) = elaborate_src(&format!(
            "{CELL}entity Top {{ clk: Bit in, y: Bit out }}\n\
             impl Top {{ y = clk; build: process {{ if clk.rising() {{ y = clk; }} else {{ let c: Cell = {{ .i = clk }}; }} }} }}\n"
        ));
        assert_eq!(else_arm, 1, "the else branch of a process");

        // A generate `if` folds, so its instance is real and legal.
        let (hier, generate) = elaborate_src(&format!(
            "{CELL}entity Top {{ clk: Bit in, y: Bit out }}\n\
             impl Top {{ y = clk; if 1 == 1 {{ let c: Cell = {{ .i = clk }}; }} }}\n"
        ));
        assert_eq!(generate, 0, "a generate `if` may hold an instance");
        assert!(
            hier.instances.iter().any(|i| i.name.ends_with('c')),
            "and that instance is elaborated"
        );

        // A bare type parameter names data, not an instance, even when an
        // entity shares its name — `gather_instances` already excludes them,
        // and the report has to make the same exclusion or it invents a
        // violation out of `let held: T`.
        let (_, shadowed) = elaborate_src(
            "module m;\nentity T { i: Bit in, o: Bit out }\nimpl T { o = i; }\n\
             entity Buf<T> { clk: Bit in, d: T in, q: T out }\n\
             impl<T> Buf<T> { q = d; hold: process { if clk.rising() { let held: T; } } }\n\
             entity Top { clk: Bit in, y: Bit out }\n\
             impl Top { let b: Buf<Bit> = { .clk = clk, .d = clk }; y = b.q; }\n",
        );
        assert_eq!(shadowed, 0, "`T` here is the entity's type parameter");
    }

    #[test]
    /// An `out` port must connect to something that can be driven.
    fn an_out_port_must_connect_to_a_signal() {
        let base = "module m;\n\
            entity Sub { a: Bit in, y: Bit out }\n\
            impl Sub { y = a; }\n\
            entity Top { a: Bit in, y: Bit out }\n\
            impl Top { let d: Sub = { .a = a, .y = CONN }; y = a; }\n";
        // A value there produced a connection to a signal literally named
        // "'1'", which then flowed on in silence.
        assert_eq!(check_src(&base.replace("CONN", "'1'")), 1);
        // Naming a signal for the port to drive is the whole point of the
        // form, and stays legal.
        assert_eq!(check_src(&base.replace("CONN", "y")), 0);
        // An `in` port takes a value quite legitimately.
        let in_port = "module m;\n\
            entity Sub { a: Bit in, y: Bit out }\n\
            impl Sub { y = a; }\n\
            entity Top { y: Bit out }\n\
            impl Top { let d: Sub = { .a = '1' }; y = d.y; }\n";
        assert_eq!(check_src(in_port), 0);
    }

    /// Structural analysis only sees what elaboration reaches, so an entity
    /// written before its first use was never analysed: a misspelled port in
    /// its body reported `check ok`.
    #[test]
    fn check_analyses_an_entity_nothing_instantiates() {
        let src = "module m;\n\
            entity Sub { a: Bit in, y: Bit out }\n\
            impl Sub { y = a; }\n\
            entity Lib { a: Bit in, y: Bit out }\n\
            impl Lib { let d: Sub = { .a = a, .z = a }; y = a; }\n";
        assert_eq!(check_src(src), 1, "the misspelled port is reported");
        // Ordinary elaboration uses the same structural roots as check.
        let (_, errors) = elaborate_src(src);
        assert_eq!(errors, 1, "and is reported through the shared root model");
    }

    /// An instantiated entity arrives through its parent, so rooting the
    /// unreached ones must not report its contents twice.
    #[test]
    fn check_does_not_double_report_an_instantiated_entity() {
        let src = "module m;\n\
            entity Sub { a: Bit in, y: Bit out }\n\
            impl Sub { let d: Sub2 = { .a = a, .z = a }; y = a; }\n\
            entity Sub2 { a: Bit in, y: Bit out }\n\
            impl Sub2 { y = a; }\n";
        assert_eq!(check_src(src), 1, "reported once, through its parent");
    }

    /// A correct generic entity is elaborated with its parameters unbound.
    /// That must not invent diagnostics for code that is simply unused.
    #[test]
    fn check_is_quiet_about_a_correct_generic_entity() {
        let src = "module m;\n\
            entity Shift<W: integer> { clk: Bit in, d: unsigned<W> in, q: unsigned<W> out }\n\
            impl<W: integer> Shift<W> {\n\
              let r: unsigned<W> = 0;\n\
              if clk.rising() { r = d; }\n\
              q = r;\n\
            }\n";
        assert_eq!(check_src(src), 0);
    }

    const HARNESS: &str = "module m;\n\
        entity Counter<W: integer> {\n\
          clk: Bit in,\n\
          rst: Logic in,\n\
          count: unsigned<W> out,\n\
        }\n\
        impl<W: integer> Counter<W> {\n\
          let value: unsigned<W> = 0;\n\
          count = value;\n\
        }\n\
        entity Harness {}\n\
        impl Harness {\n\
          let clk: Bit = '0';\n\
          let rst: Logic = '1';\n\
          let count: unsigned<8>;\n\
          let dut: Counter<W = 8> = {\n\
            .clk = clk,\n\
            .rst = rst,\n\
            .count = count,\n\
          };\n\
        }\n";

    #[test]
    /// The instance tree carries substituted parameters and resolved port
    /// connections.
    fn builds_instance_tree_with_params_and_connections() {
        let (hier, errors) = elaborate_src(HARNESS);
        assert_eq!(errors, 0);
        assert_eq!(hier.roots.len(), 1);
        let root = hier.instance(hier.roots[0]);
        assert_eq!(root.entity, "Harness");
        assert_eq!(root.children.len(), 1);

        let dut = hier.instance(root.children[0]);
        assert_eq!(dut.name, "dut");
        assert_eq!(dut.entity, "Counter");
        assert_eq!(dut.params, vec![("W".to_string(), ParamValue::Int(8))]);
        // Explicit `.clk = clk` / `.count = count` connections resolve by name.
        assert!(dut
            .connections
            .iter()
            .any(|c| c.port == "clk" && c.signal == "clk"));
        assert!(dut
            .connections
            .iter()
            .any(|c| c.port == "count" && c.signal == "count"));
    }

    #[test]
    /// Every declared slot of an instance array is built, also one that a
    /// generate condition leaves unwired (it simulates on its defaults).
    fn every_declared_instance_slot_is_built() {
        let src = "module m;\n\
            entity Cell { y: Bit out }\n\
            impl Cell { y = '1'; }\n\
            entity Chain<N: integer> { y: Bit out }\n\
            impl<N: integer> Chain<N> {\n\
              let stage: [Cell; 3..1];\n\
              for i in 3..1 { if i > N { stage[i] = Cell {}; } }\n\
              y = stage[3].y;\n\
            }\n\
            entity Top { y: Bit out }\n\
            impl Top { let chain: Chain<N = 1> = { .y = y }; }\n";
        let (hier, errors) = elaborate_src(src);
        assert_eq!(errors, 0);
        let top = hier.instance(hier.roots[0]);
        let chain = hier.instance(top.children[0]);
        assert_eq!(
            chain.instance_arrays,
            vec![InstanceArrayFact {
                name: "stage".into(),
                declared: vec![3, 2, 1],
                built: vec![3, 2, 1],
                span: chain.instance_arrays[0].span,
            }]
        );
    }

    #[test]
    /// An unconnected `in` port holds its default value, so it warns (W-P012)
    /// rather than erroring.
    fn unconnected_input_warns_not_errors() {
        // A sub-instance with a forgotten `in` connection holds its default
        // value (§3.29) — a warning (W-P012), not an error.
        let src = "module m;\n\
            entity Sub { a: Bit in, b: Bit in, y: Bit out }\n\
            impl Sub { y = a and b; }\n\
            entity T {}\n\
            impl T {\n\
              let a: Bit = '0';\n\
              let y: Bit;\n\
              let dut: Sub = { .a = a, .y = y };\n\
            }\n\
            struct unsigned([Logic]);\nstruct signed([Logic]);\n";
        let mut sink = DiagnosticSink::new();
        let mut module = crate::syntax::parse_module(FileId(0), src, &mut sink);
        let modules = std::slice::from_mut(&mut module);
        let resolved = crate::resolve::resolve(modules, &mut sink);
        let typed = crate::types::check(modules, &resolved, &mut sink);
        let before = sink.error_count();
        let _ = elaborate(modules, &resolved, &typed, &mut sink);
        assert_eq!(
            sink.error_count() - before,
            0,
            "unconnected input must not error"
        );
        let warned = sink
            .diagnostics()
            .iter()
            .any(|d| format!("{:?}", d.code).contains("W-P012"));
        assert!(warned, "unconnected input `b` should warn W-P012");
    }

    #[test]
    /// A type parameter named like an entity is data, not an instance, even
    /// when an entity of that name exists.
    fn type_param_named_like_an_entity_is_not_an_instance() {
        // `Buf<T>`'s `let s: T` is data (the bound type `unsigned<8>`), even though
        // the top entity is *also* named `T`. Previously the elaborator treated
        // `s` as an instance of entity `T`, reporting a spurious cyclic
        // instantiation (and IR lowering then recursed forever). `s` must be a
        // signal: `Buf` has no child instances.
        let src = "module m;\n\
            entity Buf<T> { a: T in, y: T out }\n\
            impl Buf<T> {\n\
              let s: T;\n\
              let values: [T; 2];\n\
              s = a;\n\
              values[0] = s;\n\
              y = values[0];\n\
            }\n\
            entity T {}\n\
            impl T {\n\
              let a: unsigned<8>; let y: unsigned<8>;\n\
              let dut: Buf<unsigned<8>> = { .a = a, .y = y };\n\
            }\n";
        let (hier, errors) = elaborate_src(src);
        assert_eq!(errors, 0, "no cyclic-instantiation error");
        let root = hier.instance(hier.roots[0]);
        assert_eq!(root.entity, "T");
        // The one child is `dut: Buf`; `Buf` itself instantiates nothing.
        assert_eq!(root.children.len(), 1);
        let dut = hier.instance(root.children[0]);
        assert_eq!(dut.entity, "Buf");
        assert!(
            dut.children.is_empty(),
            "`let s: T` and `let values: [T; 2]` must be data, not instances"
        );
        assert!(
            dut.instance_arrays.is_empty(),
            "an array of the type parameter must not become an entity-array fact"
        );
    }

    #[test]
    /// The `--emit tree` rendering names the instances it contains.
    fn tree_string_is_rendered() {
        let (hier, _) = elaborate_src(HARNESS);
        let tree = hier.to_tree_string();
        assert!(tree.contains("Harness"));
        assert!(tree.contains("dut: Counter<W=8>"));
        assert!(tree.contains(".clk: Bit <- clk"));
    }

    #[test]
    /// Port types carry substituted widths, so `unsigned<W>` becomes
    /// `unsigned<8>` at an instance bound with `W = 8`.
    fn parameter_widths_are_substituted_into_port_types() {
        let (hier, _) = elaborate_src(HARNESS);
        let root = hier.instance(hier.roots[0]);
        let dut = hier.instance(root.children[0]);
        // `count: unsigned<W>` with W=8 becomes `unsigned<8>` — a bit array (element
        // names the family, length is the bit count).
        let count = dut.connections.iter().find(|c| c.port == "count").unwrap();
        assert_eq!(count.ty.to_string(), "unsigned<8>");
        assert_eq!(count.ty.width(), Some(8));
    }

    #[test]
    /// Connection widths are strict: a narrower local signal on a wider port is
    /// an error.
    fn connection_width_mismatch_is_reported() {
        // Port `a` is unsigned<8> (W=8) but the local signal `a` is unsigned<4>.
        let src = "module m;\n\
            entity Sub<W: integer> { a: unsigned<W> in, b: unsigned<W> out }\n\
            impl<W: integer> Sub<W> { b = a; }\n\
            entity Top {}\n\
            impl Top {\n\
              let a: unsigned<4>;\n\
              let b: unsigned<8>;\n\
              let dut: Sub<W = 8> = { .a = a, .b = b };\n\
            }\n";
        let (_, errors) = elaborate_src(src);
        assert_eq!(errors, 1);
    }

    #[test]
    /// Equal widths after substitution connect without complaint.
    fn matching_widths_are_fine() {
        let src = "module m;\n\
            entity Sub<W: integer> { a: unsigned<W> in, b: unsigned<W> out }\n\
            impl<W: integer> Sub<W> { b = a; }\n\
            entity Top {}\n\
            impl Top {\n\
              let a: unsigned<8>;\n\
              let b: unsigned<8>;\n\
              let dut: Sub<W = 8> = { .a = a, .b = b };\n\
            }\n";
        let (_, errors) = elaborate_src(src);
        assert_eq!(errors, 0);
    }

    #[test]
    /// A nominal newtype over an array is width-checked as a vector, recognized
    /// structurally rather than through a marker trait.
    fn nominal_array_connection_width_is_checked_without_a_marker_trait() {
        let src = "module m; \
                   struct Word([integer]); \
                   entity Sub { a: Word<8> in } impl Sub {} \
                   entity Top {} \
                   impl Top { let a: Word<4>; let dut: Sub = { .a = a }; }";
        let (_, errors) = elaborate_src(src);
        assert_eq!(errors, 1, "nominal arrays retain their written length");
    }

    #[test]
    /// A forgotten connection warns rather than erroring, since the input holds
    /// its default value.
    fn missing_connection_is_reported() {
        // `rst` is left unconnected — a warning (it holds its default), not an
        // error (§3.29). See `unconnected_input_warns_not_errors` for the code.
        let src = "module m;\n\
            entity Counter<W: integer> { clk: Bit in, rst: Logic in, count: unsigned<W> out }\n\
            impl<W: integer> Counter<W> { count = 0; }\n\
            entity H {}\n\
            impl H {\n\
              let clk: Bit = '0';\n\
              let count: unsigned<8>;\n\
              let dut: Counter<W = 8> = { .clk = clk, .count = count };\n\
            }\n";
        let (_, errors) = elaborate_src(src);
        assert_eq!(errors, 0, "an unconnected input is a warning, not an error");
    }

    #[test]
    /// Connecting a port the entity does not declare is an error.
    fn unknown_port_is_reported() {
        let src = "module m;\n\
            entity Counter { count: unsigned<8> out }\n\
            impl Counter { count = 0; }\n\
            entity H {}\n\
            impl H {\n\
              let count: unsigned<8>;\n\
              let dut: Counter = { .count = count, .nope = count };\n\
            }\n";
        let (_, errors) = elaborate_src(src);
        assert_eq!(errors, 1);
    }

    /// Stage 5 requires every entity parameter to be known after elaboration.
    /// An unbound one produced a signal of unknown width with no diagnostic,
    /// failing much later at the engine. Type parameters are exempt — they
    /// bind to a type, not a number.
    #[test]
    fn value_parameters_must_be_bound_at_instantiation() {
        let base = "module m;\nentity S<W: integer> { y: unsigned<W> out, }\nimpl<W: integer> S<W> { y = 0; }\n\
                    entity E { y: unsigned<8> out, }\n";
        let (_, errs) = elaborate_src(&format!("{base}impl E {{ let d: S = {{ .y = y }}; }}\n"));
        assert_eq!(errs, 1, "`W` was never given a value");

        let (_, errs) = elaborate_src(&format!(
            "{base}impl E {{ let d: S<W = 8> = {{ .y = y }}; }}\n"
        ));
        assert_eq!(errs, 0, "bound");

        // A *type* parameter has no numeric value and must not be demanded.
        let generic = "module m;\nentity Buf<T> { a: T in, y: T out, }\n\
                       impl Buf<T> { y = a; }\nentity H {}\n\
                       impl H { let a: unsigned<8>; let y: unsigned<8>; \
                       let d: Buf<unsigned<8>> = { .a = a, .y = y }; }\n";
        let (_, errs) = elaborate_src(generic);
        assert_eq!(errs, 0, "a type parameter is not a value parameter");
    }

    /// A named generic argument that matches no declared parameter used to be
    /// bound anyway, so a typo silently did nothing.
    #[test]
    fn unknown_generic_argument_is_reported() {
        let base = "module m;\nentity S<W: integer> { a: unsigned<W> in, y: unsigned<W> out, }\n\
                    impl<W: integer> S<W> { y = a; }\nentity E { a: unsigned<8> in, y: unsigned<8> out, }\n";
        let (_, errs) = elaborate_src(&format!(
            "{base}impl E {{ let d: S<W = 8, Z = 3> = {{ .a = a, .y = y }}; }}\n"
        ));
        assert_eq!(errs, 1, "`Z` is not a parameter of `S`");

        let (_, errs) = elaborate_src(&format!(
            "{base}impl E {{ let d: S<W = 8> = {{ .a = a, .y = y }}; }}\n"
        ));
        assert_eq!(errs, 0);
    }

    #[test]
    /// An `extern` entity elaborates as a black box: its ports are checked but
    /// nothing is built beneath it.
    fn extern_entity_is_a_black_box() {
        let src = "module m;\n\
            extern entity Ram<W: integer> { addr: unsigned<W> in, data: unsigned<8> out }\n\
            entity H {}\n\
            impl H {\n\
              let addr: unsigned<4>;\n\
              let data: unsigned<8>;\n\
              let mem: Ram<W = 4> = { .addr = addr, .data = data };\n\
            }\n";
        let (hier, errors) = elaborate_src(src);
        assert_eq!(errors, 0);
        let root = hier.instance(hier.roots[0]);
        let mem = hier.instance(root.children[0]);
        assert!(mem.is_extern);
        assert!(mem.children.is_empty());
    }

    /// Instance names of every `Cell` in elaboration order.
    fn cell_names(hier: &Hierarchy) -> Vec<String> {
        hier.instances
            .iter()
            .filter(|instance| instance.entity == "Cell")
            .map(|instance| instance.name.clone())
            .collect()
    }

    /// A generated instance is suffixed with its loop indices only, outermost
    /// loop first. The suffix came from iterating the whole binding map, which
    /// also holds the entity's generic parameters, in `HashMap` order: nested
    /// loops named `c_1_0` for row 1 in some builds and for column 1 in
    /// others, and a plain instance in `Wrap<8>` was named `only_8`. The IR
    /// already used the ordered loop path, so the tree disagreed with the
    /// waveform and the debugger about the same instance.
    #[test]
    fn generated_instance_names_use_loop_indices_in_nesting_order() {
        let src = "module m;\n\
             entity Cell { o: Bit out }\n\
             impl Cell { o = '1'; }\n\
             entity Wrap<W: integer> { y: unsigned<W> out }\n\
             impl<W: integer> Wrap<W> {\n\
                 let only: Cell = {};\n\
                 for row in 0..1 {\n\
                     for col in 0..2 {\n\
                         let c: Cell = {};\n\
                     }\n\
                 }\n\
                 y = 0;\n\
             }\n\
             entity Top { y: unsigned<8> out }\n\
             impl Top { let w: Wrap<8> = { .y = y }; }";
        // The binding map's iteration order changes with every map, so repeat:
        // one lucky order must not pass.
        for _ in 0..20 {
            let (hier, errors) = elaborate_src(src);
            assert_eq!(errors, 0);
            assert_eq!(
                cell_names(&hier),
                ["only", "c_0_0", "c_0_1", "c_0_2", "c_1_0", "c_1_1", "c_1_2"],
            );
        }
    }

    /// A generated name shares the parent's namespace, so it can collide
    /// with a declared instance or with another loop's instance. Nothing
    /// said so: two instances got the same path, the IR had two signals named
    /// `T.c.s_0.i`, and the VCD folded both into one scope.
    #[test]
    fn a_generated_instance_name_collision_is_an_error() {
        let with_declared = "module m;\n\
             entity Cell { o: Bit out }\n\
             impl Cell { o = '1'; }\n\
             entity Top {}\n\
             impl Top {\n\
                 for k in 0..1 { let s: Cell = {}; }\n\
                 let s_0: Cell = {};\n\
             }";
        assert_eq!(elaborate_src(with_declared).1, 1, "loop vs declared name");

        let two_loops = "module m;\n\
             entity Cell { o: Bit out }\n\
             impl Cell { o = '1'; }\n\
             entity Top {}\n\
             impl Top {\n\
                 for k in 0..1 { let s: Cell = {}; }\n\
                 for j in 1..2 { let s: Cell = {}; }\n\
             }";
        assert_eq!(
            elaborate_src(two_loops).1,
            1,
            "two loops, overlapping index"
        );

        let distinct = "module m;\n\
             entity Cell { o: Bit out }\n\
             impl Cell { o = '1'; }\n\
             entity Top {}\n\
             impl Top {\n\
                 for k in 0..1 { let s: Cell = {}; }\n\
                 let s_2: Cell = {};\n\
             }";
        assert_eq!(elaborate_src(distinct).1, 0, "no collision, no error");

        // A struct value is not an instance, however often it is constructed:
        // `r = Pkt { .. }` after `let r: Pkt = Pkt { .. }` is a reassignment.
        let struct_value = "module m;\n\
             struct Pkt { pub a: unsigned<8>, pub b: unsigned<8> }\n\
             entity Top {}\n\
             impl Top {\n\
                 let r: Pkt = Pkt { 5, 6 };\n\
                 r = Pkt { 12, 13 };\n\
             }";
        assert_eq!(
            elaborate_src(struct_value).1,
            0,
            "a struct value is not an instance"
        );
    }

    /// A labelled generate is a scope: a labelled `for` has one child per
    /// iteration, keyed by the loop value in square brackets, and a labelled
    /// `if` has one child whichever branch is taken. The path spells it.
    #[test]
    fn a_labelled_generate_names_its_instances_through_its_scope() {
        let src = "module m;\n\
             entity Cell { o: Bit out }\n\
             impl Cell { o = '1'; }\n\
             entity Probe { o: Bit out }\n\
             impl Probe { o = '0'; }\n\
             entity Top {}\n\
             impl Top {\n\
                 stages: for k in 2..0 { let s: Cell = {}; }\n\
                 tap: if 1 == 0 { let t: Probe = {}; } else { let t: Cell = {}; }\n\
                 rows: for r in 0..1 {\n\
                     for c in 0..1 { let x: Cell = {}; }\n\
                     inner: if 1 == 1 { let y: Cell = {}; }\n\
                 }\n\
                 for k in 0..1 { pair: if 1 == 1 { let z: Cell = {}; } }\n\
             }";
        let (hier, errors) = elaborate_src(src);
        assert_eq!(errors, 0);
        assert_eq!(
            cell_names(&hier),
            [
                "stages[2].s",
                "stages[1].s",
                "stages[0].s",
                "tap.t",
                "rows[0].x_0",
                "rows[0].x_1",
                "rows[0].inner.y",
                "rows[1].x_0",
                "rows[1].x_1",
                "rows[1].inner.y",
                "pair_0.z",
                "pair_1.z",
            ],
        );
    }

    /// A labelled scope has its own namespace: `stages[0].s` cannot collide
    /// with a hand-written `s_0` the way the flat loop name does.
    #[test]
    fn a_labelled_generate_cannot_collide_with_a_flat_name() {
        let src = "module m;\n\
             entity Cell { o: Bit out }\n\
             impl Cell { o = '1'; }\n\
             entity Top {}\n\
             impl Top {\n\
                 stages: for k in 0..1 { let s: Cell = {}; }\n\
                 let s_0: Cell = {};\n\
                 let s: Cell = {};\n\
             }";
        assert_eq!(elaborate_src(src).1, 0);
    }
}
