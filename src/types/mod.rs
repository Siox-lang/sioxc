//! Type system and kind checking for siox Phase 1 (spec Stage 4).
//!
//! Checks std-defined digital types (`Bit`, `Logic`, `Bool`), indexed widths
//! (`unsigned<N>`, `signed<N>`), structs, enums, arrays, entity types,
//! directional views and bus modes, function/method signatures, trait bounds,
//! attribute value typing, and pattern typing.
//!
//! Key Phase 1 rules to enforce:
//! - system attributes `::event`/`::old` exist on every digital value
//!   (spec 3.9), and range attributes `::length/::range/::high/::low/::left/
//!   ::right/::direction` on range-like values (spec 3.23)
//! - `::ddt` is rejected as Phase-2 analogue syntax (spec Stage 4)
//! - no implicit broad conversions (spec 3.17): `unsigned<8>` !-> `unsigned<16>`
//! - cannot write to `in` ports inside an entity (spec 3.18 / code E-P004)
//! - `Logic` is not a bare condition without comparison (spec 3.16)

use std::collections::{HashMap, HashSet};

use crate::diag::{codes, Diagnostic, DiagnosticSink, Span};
use crate::resolve::{is_compiler_trait, DefId, DefKind, Resolved};
use crate::syntax::ast::*;
use crate::syntax::Module;

mod assignments;
mod ast_types;
mod calls;
mod collect;
mod expand;
mod expressions;
mod helpers;
mod impls;
mod indexing;
mod inference;
mod persistent;
pub use persistent::{PersistentTy, TypeIdentityError, TypeImportContext, TypeImportError};
mod items;
mod keys;
mod literals;
mod members;
mod operators;
mod patterns;
mod statements;
mod tuples;

use helpers::*;

/// A checked, interned type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    /// The kernel base type `integer` — an unbounded mathematical number, NOT
    /// a bit collection. Coerces to/from bit vectors, supports arithmetic and
    /// comparison, but has NO per-bit boolean operators (unlike unsigned/signed).
    Integer,
    /// The kernel base type `natural`: the unsigned counterpart of `integer`,
    /// a mathematical number from 0 to 2^64 - 1 (C's `unsigned long`). It
    /// mixes with `integer` only through `natural(x)` / `integer(n)`.
    Natural,
    /// The kernel base type `real` (f64 in simulation).
    Real,
    /// The kernel character scalar. Unlike library enums, its value set is the
    /// full Unicode scalar range rather than a finite declaration.
    Char,
    /// Named struct / enum / entity, keyed by its definition, with the type
    /// arguments it is applied to (`Box<integer>` keeps its `integer`);
    /// empty for a non-generic type.
    Named(crate::resolve::DefId, Vec<Ty>),
    /// The single indexed collection representation. Plain arrays have no
    /// family; a library newtype over an unconstrained array (`unsigned`,
    /// `signed`, or a user equivalent) retains its nominal family for method
    /// and operator dispatch while using the same element/length shape.
    Array {
        /// The element type.
        elem: Box<Ty>,
        /// Element count. Widths are concrete by this stage.
        len: u32,
        /// The nominal family for a library newtype such as `unsigned`, which
        /// drives method and operator dispatch. `None` for a plain array.
        family: Option<String>,
        /// The lowest index: 0 for `unsigned<8>` (`7..0`), `-4` for
        /// `sfixed<8, 4>` (`3..-4`). With `len` it is the whole range, which
        /// for a fixed or float format *is* the format: `ufixed<8, 4>` and
        /// `ufixed<8, 2>` are different types.
        low: i64,
    },
    /// A tuple `(A, B, ..)`: an anonymous struct whose fields are its
    /// positions. Two tuples are the same type when their elements are.
    Tuple(Vec<Ty>),
    /// A declared function or method with no return type. Unlike `Error`, this
    /// is known and must be rejected anywhere a value is required.
    Void,
    /// A value argument of a generic type (`8` of `Packet<8>`), folded: it
    /// tells `Packet<8>` from `Packet<16>` (#779). Never the type of a value.
    Value(i128),
    /// Placeholder for an as-yet-unresolved/error type.
    Error,
}

impl Ty {
    /// Whether this type crosses to C by pointer: a struct, a fixed array, or
    /// a packed value wider than the 64-bit word (little-endian words).
    pub fn is_c_aggregate(&self) -> bool {
        match self {
            Ty::Named(..) | Ty::Array { family: None, .. } => true,
            Ty::Array {
                family: Some(_),
                len,
                ..
            } => *len > 64,
            _ => false,
        }
    }

    /// Concrete storage width known at Stage 4. Named types need declaration
    /// metadata and therefore return `None` here.
    pub fn bit_width(&self) -> Option<u32> {
        match self {
            Ty::Integer | Ty::Natural | Ty::Real => Some(64),
            Ty::Char => Some(32),
            Ty::Array {
                elem, len, family, ..
            } => {
                if family.is_some() {
                    (*len != 0).then_some(*len)
                } else if *len == 0 {
                    // Runtime `String` / `Vec<T>` handles have no static bit
                    // width of their own; returning `Some(0)` made tuples
                    // containing a `String` report width 64 instead of 128 (#843).
                    None
                } else {
                    elem.bit_width()?.checked_mul(*len)
                }
            }
            Ty::Tuple(elems) => elems
                .iter()
                .try_fold(0u32, |total, elem| total.checked_add(elem.bit_width()?)),
            Ty::Named(..) | Ty::Void | Ty::Value(_) | Ty::Error => None,
        }
    }
}

/// Resolved method requirements retained for downstream semantic consumers.
/// Method IDs refer to declarations owned by the trait, not an implementation.
#[derive(Clone, Debug, Default)]
pub struct TraitContract {
    /// Methods an implementation must provide.
    pub required_methods: Vec<DefId>,
    /// Methods with a default body, which an implementation may omit.
    pub default_methods: Vec<DefId>,
}

/// Outcome of type checking: a type for every expression/signal, ready for the
/// elaborator and IR lowering.
#[derive(Clone, Default)]
pub struct Typed {
    /// Nominal array family keys mapped to their defining declarations.
    array_families: HashMap<String, DefId>,
    /// Trait requirements keyed by resolved declaration identity.
    trait_contracts: HashMap<DefId, TraitContract>,
    /// Checked type of each expression, keyed by its span.
    expr_types: HashMap<Span, Ty>,
    /// The element enum a string literal spells out (`"1X0Z"` stored into a
    /// vector of them), by the literal's span.
    literal_elements: HashMap<Span, DefId>,
    /// Each read of a type attribute (`x::integers`), keyed by the read's
    /// span, to the attribute's declared value in terms of `self`. See
    /// [`expand_type_attrs`].
    type_attr_reads: HashMap<Span, Expr>,
    /// Each operand of a mixed numeric operation that widens, keyed by its
    /// span, to the type it widens to (spec 3.17, ``From``).
    promotions: HashMap<Span, Ty>,
    /// Each value an `impl Into` converts where it is stored, keyed by its
    /// span (conversions proposal).
    conversions: HashMap<Span, Conversion>,
    /// Each `match` whose arms cover its scrutinee without a `_` (every
    /// combination of a tuple, every value of a number), by the match's
    /// span: its last arm needs no condition.
    covered_tuple_matches: HashSet<Span>,
    /// Each unsized family constructor (`ufixed(x)`) whose declared target
    /// names its format (`let f: ufixed<8, 4> = ufixed(x);`), by the
    /// call's span, to the target's index. See
    /// [`expand_constructor_formats`].
    constructor_formats: HashMap<Span, Expr>,
    /// Each partial range index (`v[..4]`), by its span, to the explicit
    /// range it means, in written order. See [`expand_partial_ranges`].
    partial_ranges: HashMap<Span, (i64, i64)>,
    /// Calls a tuple comparison reads once per position (`f() == (a, b)` is
    /// `f().0 == a and f().1 == b`), by span: one value, evaluated once in
    /// a statement (#917). See [`lower_tuples`].
    shared_calls: std::collections::HashSet<Span>,
    /// The constant value of each bound and index in a slice chain
    /// (`arr[LO..HI][OOB]`), by span. See [`flatten_slice_chains`].
    slice_constants: HashMap<Span, i64>,
    /// Each sliced range in a chain whose array is a packed vector (`v[5..2]`
    /// of `unsigned<8>`), by the range's span: its index 0 is its right end.
    packed_slices: HashSet<Span>,
    /// A call of a specialized impl's method (`a.cross(b)` on a `Vector<T,
    /// 3>`), by the receiver's (or qualifier path's) span and the method
    /// name's, to the name the method takes after checking: a macro body's
    /// call has one name span for every expansion, its `$a` receiver the
    /// caller's (#886). See [`rename_specialized_methods`].
    specialized_calls: HashMap<(Span, Span), String>,
}

/// A value converted where it is stored, through `impl Into<T> for S`.
#[derive(Clone, Debug)]
pub struct Conversion {
    /// The type stored into, `T` at its declared width.
    pub target: Ty,
    /// `T`'s key: a type's head, or `[Logic]` for a plain array.
    pub target_key: String,
    /// The value's type `S`, keyed the same way.
    pub source_key: String,
}

impl Typed {
    /// Nominal array families, independent of import alias spelling.
    pub fn array_families(&self) -> &HashMap<String, DefId> {
        &self.array_families
    }

    /// Resolved trait contracts; IDs map through `Resolved::persistent_id`.
    /// These method requirements are not yet importable compiled metadata.
    pub fn trait_contracts(&self) -> &HashMap<DefId, TraitContract> {
        &self.trait_contracts
    }

    /// Whether the `match` at `span` covers its scrutinee without a `_`
    /// arm: its arms name every variant of an enum, every value of a number
    /// or every combination of a tuple.
    pub fn covers_match(&self, span: Span) -> bool {
        self.covered_tuple_matches.contains(&span)
    }

    /// The type an operand widens to in a mixed numeric operation.
    pub fn promotion(&self, span: Span) -> Option<&Ty> {
        self.promotions.get(&span)
    }

    /// The `impl Into` a stored value converts through.
    pub fn conversion(&self, span: Span) -> Option<&Conversion> {
        self.conversions.get(&span)
    }

    /// Every implicit conversion, keyed by the converted value's span.
    pub fn conversions(&self) -> &HashMap<Span, Conversion> {
        &self.conversions
    }

    /// The matches [`Self::covers_match`] answers for.
    pub fn covered_matches(&self) -> &HashSet<Span> {
        &self.covered_tuple_matches
    }

    /// Every operand promotion, keyed by the operand's span.
    pub fn promotions(&self) -> &HashMap<Span, Ty> {
        &self.promotions
    }

    /// Whether the call at `span` is one a tuple comparison split into
    /// positions reads more than once (#917).
    pub fn is_shared_call(&self, span: Span) -> bool {
        self.shared_calls.contains(&span)
    }

    /// Checked type of the expression covering this exact source span.
    pub fn expr_type(&self, span: Span) -> Option<&Ty> {
        self.expr_types.get(&span)
    }

    /// Every expression type, keyed by the expression's span.
    pub fn expr_types(&self) -> &HashMap<Span, Ty> {
        &self.expr_types
    }

    /// The element enum each string literal of a vector spells out, by its span.
    pub fn literal_elements(&self) -> &HashMap<Span, DefId> {
        &self.literal_elements
    }
}

pub use expand::{
    expand_constructor_formats, expand_partial_ranges, expand_type_attrs, flatten_slice_chains,
    fold_type_attributes, fold_value_lengths, inline_loop_ranges, rename_specialized_methods,
    type_instance_slots,
};
pub use tuples::{lower_tuples, tuple_struct_arity, tuple_struct_name};

/// Type-check resolved modules.
///
/// Incremental Stage-4 checker. It builds a light type-inference core (resolve
/// type annotations to [`Ty`], a per-impl symbol table, and `type_of` for
/// expressions) and enforces the digital rules that do not need elaboration:
/// - **Phase-2 guard** (spec Stage 4): `::ddt` -> [`codes::PHASE2_SYNTAX`].
/// - **Write to input port** (spec 3.18): bare `in` port on an assignment LHS
///   -> [`codes::WRITE_TO_INPUT_PORT`].
/// - **`Logic` as a bare condition** (spec 3.16): a condition of type `Logic`
///   that is not an explicit comparison -> [`codes::TYPE_MISMATCH`].
/// - **Attribute target** (spec 3.5): an attribute applied to a target its
///   declaration does not allow -> [`codes::INVALID_ATTR_TARGET`].
///
/// Deferred to elaboration, where the needed information exists: width-level
/// conversions (`unsigned<8>` !-> `unsigned<16>`) and method-call resolution.
pub fn check<'a>(
    modules: &'a [Module],
    resolved: &'a Resolved,
    sink: &'a mut DiagnosticSink,
) -> Typed {
    let mut checker = Checker::new(sink, resolved, modules);
    checker.collect(modules);
    checker.check_struct_field_cycles();
    checker.check_type_attr_cycles();
    checker.collect_aggregate_extern_fns(modules);
    for m in modules {
        for item in &m.items {
            checker.check_item(item);
        }
    }
    checker.check_hardware_fn_calls();
    checker.finish()
}

/// Analogue (Phase-2) system attributes that must error rather than be silently
/// accepted in Phase 1 (spec Stage 4). The full analogue set is a Phase-2
/// concern; `::ddt` is kept here only as the guard the spec calls out.
const PHASE2_ATTRS: &[&str] = PHASE2_ATTRIBUTES;

/// Every system attribute the compiler implements (spec 3.9 / 3.23). Anything
/// else after a `'` is reported rather than lowered: an unrecognized one used
/// to pass every stage and become an `Unknown` in the IR, surfacing only as
/// "no engine can run this design" with nothing naming the attribute.
const SYS_ATTRS: &[&str] = SYSTEM_ATTRIBUTES;

/// A specialized impl's constant arguments by position (`None` for a bound
/// name) and the owner key its methods are kept under (`Vector<_, 3>`).
type Specialization = (Vec<Option<i128>>, String);

/// A port as seen by the checker: its name, resolved type, and direction.
#[derive(Clone)]
struct PortInfo {
    /// Port name as declared.
    name: String,
    /// Resolved port type.
    ty: Ty,
    /// The type as written, re-resolved while a generic entity is checked
    /// for one instantiation (`a: T` is `integer` in `Adder<integer>`).
    declared: Type,
    /// Declared direction, or `None` when the port is view-typed and its
    /// directions come from `view` instead.
    dir: Option<Direction>,
    /// Named directional view when this port is view-typed.
    view: Option<String>,
    /// Declared bounds of a ranged numeric (`integer<0..10>`); `Ty` does not
    /// carry them, and an out-of-range constant otherwise wrapped at store
    /// time so the runtime range assert could never see it.
    range: Option<(i64, i64)>,
    /// Declared labels of a packed vector or data array. Unlike `range`, this
    /// is an index domain rather than a numeric value constraint.
    index_bounds: Option<(i64, i64)>,
}

/// The value type an attribute declaration expects (spec 3.5).
#[derive(Clone, Copy, PartialEq, Eq)]
enum AttrValueTy {
    /// `true` / `false`.
    Bool,
    /// A string literal.
    Str,
    /// An integer literal.
    Integer,
    /// Anything else, which the checker accepts without constraining.
    Other,
}

/// `(operator trait, implementing type)` to its overloads, each
/// `(input type, output type)`.
type OperatorSignatures = HashMap<(String, String), Vec<(Option<String>, Option<OperatorOutput>)>>;
/// An operator's output type key, and the type as written when it is more
/// than its head (`unsigned<3>`, an alias), which the result keeps (#143).
type OperatorOutput = (String, Option<Type>);
/// Each `Into` impl by its (target, source) keys: its declared target and
/// source types and whether it is generic (#491).
type IntoSignatures = HashMap<(String, String), Vec<(Ty, Ty, bool)>>;
/// Each `Index`/`IndexAssign` impl by (trait, owner): its index and value
/// type keys, and the value type as written, whose width, elements or
/// tuple shape a key drops (#630, #637, #640).
type IndexSignatures =
    HashMap<(String, String), Vec<(Option<String>, Option<String>, Option<Type>)>>;
/// A generic function's declared parameters and their written types.
type GenericFnSignature = (Vec<Param>, Vec<Option<Type>>);
/// A method's declared non-`self` parameter types, `None` where the
/// type was left to inference.
type MethodParams = Vec<Option<Type>>;
/// A trait's defaulted method: name, return type, parameters, and
/// whether it takes `self`.
type TraitDefaultSignature = (String, Option<Type>, MethodParams, bool);
/// A method a type inherits from a trait: owner, name, return type,
/// parameters, and whether it takes `self`.
type InheritedMethodSignature = (String, String, Option<Type>, MethodParams, bool);
/// The environment one impl body is checked in: port directions,
/// named types in scope, and declared numeric ranges.
type ImplEnvironment = (PortDirs, HashMap<String, Ty>, HashMap<String, (i64, i64)>);

/// Where a member may be named from, resolved once at collection so
/// every later access checks against the same answer.
#[derive(Clone)]
struct MemberVisibility {
    /// Whether the member is declared `pub`.
    is_pub: bool,
    /// Inherent members and representation fields belong to the owning type.
    /// Trait methods instead inherit the trait declaration's module boundary.
    type_private: bool,
    /// Type or trait that declares the member.
    owner: String,
    /// Module the visibility boundary is drawn around.
    module: String,
    /// Declaration span, so a violation can point at it.
    span: Span,
}

/// Type and kind checker for one set of resolved modules.
///
/// Most fields are registries collected in a first pass over every
/// declaration, so the checking walk can answer questions about items
/// it has not reached yet. The `Cell`/`RefCell` fields are walk state
/// rather than registries: they track where in the tree the checker
/// currently is, and are borrowed from `&self` methods.
struct Checker<'a> {
    /// Generic module functions' declarations, checked once per distinct set
    /// of type arguments at their calls (spec: "each call is").
    generic_bodies: HashMap<DefId, &'a FnDecl>,
    /// Inherent impls with generic parameters, re-checked for each
    /// instantiation of their entity (#481).
    generic_impls: Vec<&'a ImplDecl>,
    /// Type parameters bound while a generic body is checked for one call.
    type_bindings: std::cell::RefCell<HashMap<String, Ty>>,
    /// Instantiations already checked, by function and type arguments.
    instantiated: std::cell::RefCell<HashSet<String>>,
    /// Generic functions whose body is being checked, against recursion.
    instantiating: std::cell::RefCell<Vec<DefId>>,
    /// Entities carrying `#[test]`: testbenches, where the stimulus
    /// primitives (`await`, `assert!`, `print!`, `warn!`) are meaningful.
    test_entities: HashSet<String>,
    /// Whether the statements being checked belong to a testbench impl.
    in_testbench: std::cell::Cell<bool>,
    /// Whether the statements being checked are a function body. `return`
    /// belongs to a function; in hardware statement position there is nothing
    /// to return from, and lowering silently dropped it.
    in_fn_body: std::cell::Cell<bool>,
    /// The process or function body being checked: a name declared inside
    /// it is a local, which `after` cannot delay.
    body_span: std::cell::Cell<Option<Span>>,
    /// Whether the expression being checked is a hardware signal's
    /// initializer, which elaboration evaluates (compile-time file reads).
    in_initializer: std::cell::Cell<bool>,
    /// Whether the walk is inside a `match` arm. An entity may be instantiated
    /// at the root of another entity's body, or inside a generate `for`/`if` —
    /// a `match` is neither, and elaboration never gathered instances from one.
    in_match_arm: std::cell::Cell<bool>,
    /// The `if` or `match` that initializes a `String` or `Vec` local: its
    /// arms are checked against that type, not against each other (#900).
    growable_arms: std::cell::Cell<Option<Span>>,
    /// Whether the walk is inside a `process`, which is sequential code and,
    /// like a `match` arm, never had its instances gathered.
    in_process: std::cell::Cell<bool>,
    /// Generic parameter names in scope (an impl's binder, a fn's own). A
    /// parameter is never an entity instantiation even when an entity happens
    /// to share its name — elaboration excludes them the same way.
    type_params: std::cell::RefCell<HashSet<String>>,
    /// Where type diagnostics are emitted.
    sink: &'a mut DiagnosticSink,
    /// Name resolution results, for definition lookup.
    resolved: &'a Resolved,
    /// Entity name -> its ports.
    entities: HashMap<String, Vec<PortInfo>>,
    /// Attribute name -> the target keywords it may be applied to.
    attr_targets: HashMap<String, Vec<String>>,
    /// Attribute name -> the value type it expects.
    attr_value_kinds: HashMap<String, AttrValueTy>,
    /// Trait name -> set of type (head) names that implement it.
    trait_impls: HashMap<String, HashSet<String>>,
    /// Trait name -> its defaulted methods (name -> declared return type). A
    /// trait method *with* a body is a default the impl may omit — which
    /// `trait_required` already allows — so the implementing type has to be
    /// able to call it.
    trait_defaults: HashMap<String, Vec<TraitDefaultSignature>>,
    /// The default methods of each trait without parameters, checked
    /// against every type that inherits them (#574).
    trait_default_bodies: HashMap<String, Vec<FnDecl>>,
    /// Each non-generic trait impl's (trait, arguments, type), to report a
    /// second one (#603).
    trait_impl_sites: HashSet<(String, String, String)>,
    /// Type identity -> the traits it implements, for that inheritance.
    trait_impls_by_type: HashMap<String, Vec<String>>,
    /// (trait, owner) -> the trait bounds a generic impl puts on its owner's
    /// type arguments, by position: `impl<T: Eq> Eq<Box<T>> for Box<T>` is
    /// `[(0, "Eq")]`. A key alone took `Box<NoEq>` for comparable (#403).
    impl_bounds: HashMap<(String, String), Vec<(usize, String)>>,
    /// Owner -> its impls' type parameters, by the position each takes in
    /// the owner's arguments: `impl<T> Add<T, Box<T>> for Box<T>` records
    /// `T` at 0, so a signature's `T` reads as `Box<Bit>`'s `Bit` (#608).
    // ponytail: one map per owner; two impls naming different positions
    // with the same letter would collide, key by impl if that turns up.
    type_param_positions: HashMap<String, HashMap<String, usize>>,
    /// Trait name -> the methods an implementation must provide (those the
    /// trait declares without a default body). Spec 3.20: a trait is a
    /// compile-time contract, so a partial impl is an error.
    trait_required: HashMap<String, Vec<String>>,
    /// Each trait's parameter names and declared methods, to hold an impl's
    /// methods to their signatures (#615).
    trait_signatures: HashMap<String, (Vec<String>, Vec<FnDecl>)>,
    /// Trait name -> exported flag, owning module, and declaration span.
    /// Methods in a trait impl inherit this visibility.
    trait_visibility: HashMap<String, (bool, String, Span)>,
    /// (operator trait, implementing type) -> (input type, output type).
    /// Multiple entries are overloads selected by the right operand.
    operator_sigs: OperatorSignatures,
    /// (`Index`/`IndexAssign`, target) -> (index type, value/output type).
    index_sigs: IndexSignatures,
    /// Custom operator symbol to its declared precedence and declaration
    /// span. The span makes a conflicting redeclaration reportable at both
    /// sites.
    operator_precedence: HashMap<String, (u8, Span)>,
    /// Enum name -> its EFFECTIVE variant names (inherited + own).
    enum_variants: HashMap<String, Vec<String>>,
    /// Enum name -> only its own declared variants (pre-inheritance).
    own_variants: HashMap<String, Vec<String>>,
    /// The numbers the source writes beside an enum's own variants, in order.
    own_numbers: HashMap<String, Vec<Option<Expr>>>,
    /// Enum name -> the head name after `:` (a base enum or numeric repr).
    enum_bases: HashMap<String, String>,
    /// Explicit `impl From<Source> for Target` conversion routes. Keeping the
    /// source in the key prevents an unrelated `From` implementation from
    /// making every one-argument constructor appear legal.
    conversion_sigs: HashSet<(String, String)>,
    /// Struct name -> (derivation base, own field names) for inheritance.
    structs: HashMap<String, (Option<Type>, Vec<String>)>,
    /// Raw representation fields are private unless exported. Views are
    /// checked separately because applying one is an explicit interface.
    field_visibility: HashMap<(String, String), MemberVisibility>,
    /// Struct name -> each field's `(name, declared type head, span)`. A
    /// struct that transitively contains itself has no finite layout, and
    /// flattening one in elaboration recursed until the stack gave out with
    /// typecheck reporting nothing at all.
    struct_field_types: HashMap<String, Vec<(String, String, Span)>>,
    /// Struct name -> field name -> the field's *full* declared type. The map
    /// above keeps only the head name (`unsigned<16>` -> `unsigned`), which is
    /// enough to name a type and not enough to compare a width — so a field
    /// target typed as `Ty::Error` and the strict assignment-width rule had
    /// nothing to check.
    field_decl_types: HashMap<String, HashMap<String, Type>>,
    /// Struct key -> its generic parameter names, in order.
    struct_params: HashMap<String, Vec<String>>,
    /// While a literal of an instantiated generic struct is checked
    /// (`Box<integer> { .val = 3.14 }`), its key and parameter bindings, so a
    /// field's declared `T` is checked as `integer` (#486).
    literal_bindings: std::cell::RefCell<Vec<(String, HashMap<String, GenericArg>)>>,
    /// View name -> underlying struct type.
    views: HashMap<String, Type>,
    /// Nominal newtypes whose representation is an array (`struct F([T])`).
    array_families: HashSet<String>,
    /// Trait identity -> its required and defaulted method declarations,
    /// handed on in [`Typed`] for persistent metadata.
    trait_contracts: HashMap<DefId, TraitContract>,
    /// Nominal array family -> element type, following derived array bases.
    array_elements: HashMap<String, String>,
    /// Trait/operator keys implemented generically for an unconstrained array
    /// target (`impl<T: Tr> Tr for [T]`). A nominal array family may forward
    /// one of these only when its element type implements the same key.
    blanket_array_impls: HashMap<String, String>,
    /// Generic module fns: definition -> (type params with bounds, value params).
    /// Bounds are checked at each call (spec: generic bounds).
    generic_fns: HashMap<DefId, GenericFnSignature>,
    /// Generic methods by (type head, name): their parameters and declared
    /// value parameter types, for call-site bound checks (#477).
    generic_methods: HashMap<(String, String), GenericFnSignature>,
    /// `(type_key, method_name)` -> parameter types of `static fn` impl members,
    /// used to check generic sum-type constructors against an expected target (#841).
    static_method_params: HashMap<(String, String), Vec<Option<Type>>>,
    /// Declared free function -> its parameter count, for call-arity checking.
    /// Covers module `fn`s and `extern "C"` declarations; runtime-provided std
    /// functions (rand/fs) have no declaration and are not listed.
    fn_arity: HashMap<DefId, usize>,
    /// Free-function definition -> its declared parameter types. Arguments were
    /// checked for count but never for type, so a value of the wrong type was
    /// reinterpreted bit-for-bit at the call.
    fn_param_types: HashMap<DefId, Vec<Option<Type>>>,
    /// Free-function definition -> its declared return type. A call expression used
    /// to type as `Error` even for a known declaration, suppressing checks in
    /// assignments, conditions, arguments, and enclosing expressions.
    fn_return_types: HashMap<DefId, Option<Type>>,
    /// `extern "C"` functions declared without a result: C `void`.
    void_extern_fns: HashSet<DefId>,
    /// `extern "C"` functions taking a struct or array by pointer, which only
    /// a testbench can call (hardware holds an aggregate as separate leaves).
    aggregate_extern_fns: HashSet<DefId>,
    /// The function whose body is being checked, if any.
    current_fn: std::cell::Cell<Option<DefId>>,
    /// Functions whose bodies call an operation only a testbench can run
    /// (a C `void` function, `rand`), with that operation's name.
    testbench_only_fns: std::cell::RefCell<HashMap<DefId, String>>,
    /// The functions each function body calls.
    fn_callees: std::cell::RefCell<HashMap<DefId, Vec<DefId>>>,
    /// Calls from hardware to functions, checked once every body has been
    /// seen against `testbench_only_fns`.
    hardware_fn_calls: std::cell::RefCell<Vec<(DefId, Span, String)>>,
    /// Module constant definition -> its declared value type. Constant paths
    /// are values, not nominal types; retaining the declaration identity lets
    /// equal leaves in different modules keep distinct contracts.
    const_types: HashMap<DefId, Type>,
    /// Constant definition -> its initializer, folded on demand where a
    /// static analysis needs a value (match-arm ranges).
    const_values: HashMap<DefId, Expr>,
    /// Literal suffix -> the type names defining it via `impl Suffix<sym, _>
    /// for T` (more than one is an ambiguity error at the use site).
    suffix_types: HashMap<String, Vec<String>>,
    /// Suffixes whose impl takes an `integer` (`ns`): a fractional literal
    /// of one has no value (#612).
    integer_suffixes: HashSet<String>,
    /// Bit-string prefix (`x`, `o`) -> the type names defining it via
    /// `impl Prefix<sym, _> for T` (spec 3.24). std declares which prefixes
    /// exist; the compiler evaluates the known radix ones intrinsically.
    prefix_types: HashMap<String, Vec<String>>,
    /// `type X = T;` aliases, resolved through when typing.
    aliases: HashMap<String, Type>,
    /// Indexed local -> its inclusive declared labels. Range direction is not
    /// retained in `Ty`: both `unsigned<15..8>` and `unsigned<8..15>` have
    /// length 8, while their valid labels are 8..15 rather than 0..7. The
    /// declaration is therefore authoritative for vectors and data arrays.
    array_bounds: std::cell::RefCell<HashMap<String, (i64, i64)>>,
    /// Aliases currently being expanded, so a cycle (`type A = B; type B =
    /// A`) is caught instead of recursing until the stack overflows.
    expanding: std::cell::RefCell<HashSet<String>>,
    /// (type head, method name) -> the method's declared return type, for
    /// typing method calls `recv.method(args)` (spec 3.20). Covers both
    /// inherent (`impl T`) and trait (`impl Tr for T`) impl methods.
    methods: HashMap<(String, String), Option<Type>>,
    /// (type head, method name) -> the declarations defining it, so a
    /// method call joins the call graph the testbench-only check walks.
    method_ids: HashMap<(String, String), Vec<DefId>>,
    /// Struct and trait members with a receiver, which a bare call cannot
    /// supply (`read_v(2)` for `self.read_v(2)`).
    receiver_members: HashSet<DefId>,
    /// Each `static fn`'s name to its owner's key, for a bare call's
    /// `Owner::name(..)` suggestion (#710); `None` where several types
    /// declare it (`default`).
    static_owners: HashMap<String, Option<String>>,
    /// `(type head, method name)` -> the traits whose impls define it, so a
    /// method two traits share is ambiguous unqualified.
    method_traits: HashMap<(String, String), Vec<String>>,
    /// Methods of blanket `impl .. for [T]` blocks, which every array has.
    array_methods: HashSet<String>,
    /// `(type head, method name)` -> declared non-`self` parameter types.
    /// Method calls used to check only that a name existed, so wrong counts
    /// and raw-bit reinterpretations both passed semantic analysis.
    method_param_types: HashMap<(String, String), MethodParams>,
    /// Every parameter list declared for a `(type, method)`: trait impls may
    /// overload one name by argument type (`Index<integer, _>` and
    /// `Index<Range, _>` both give `index`).
    method_overloads: HashMap<(String, String), Vec<MethodParams>>,
    /// Whether a collected method declares a `self` receiver. Instance and
    /// associated call syntax are distinct and cannot substitute for each
    /// other merely because the owner/name pair exists.
    method_has_self: HashMap<(String, String), bool>,
    /// `(type head, method name)` to where the method may be named from.
    method_visibility: HashMap<(String, String), MemberVisibility>,
    /// Entity implementation state is never part of the entity's structural
    /// interface. Keep its declaration site so `instance.hidden` is diagnosed
    /// as a privacy violation instead of falling through as an unchecked
    /// field access.
    private_entity_members: HashMap<(String, String), Span>,
    /// Named view -> per-field directions.
    view_dirs: HashMap<String, HashMap<String, Direction>>,
    /// Persistent Stage-4 facts keyed by the AST expression's stable span.
    expr_types: std::cell::RefCell<HashMap<Span, Ty>>,
    /// As [`Typed::literal_elements`]; `None` for a literal that a generic body
    /// or a macro reads as more than one.
    literal_elements: std::cell::RefCell<HashMap<Span, Option<DefId>>>,
    /// Expressions of a generic body two instantiations typed differently;
    /// their type is left unrecorded.
    conflicting_expr_types: HashSet<Span>,
    /// Per-statement memo table for [`Self::type_of`], keyed by `(expr_ptr, sym_ptr)`
    /// so repeated `type_of` queries on nested operator trees stay linear.
    type_cache: std::cell::RefCell<HashMap<(usize, usize), Ty>>,
    /// Tuple matches proven covered; handed on in [`Typed`].
    covered_tuple_matches: HashSet<Span>,
    /// Struct literals are reached both from their contextual consumer and
    /// from the ordinary expression walk. Keep structural/privacy diagnostics
    /// single-shot while still checking the consumer's expected type on every
    /// contextual visit.
    checked_struct_literals: std::cell::RefCell<HashSet<Span>>,
    /// Concrete meaning of the `Self` type while checking one impl. The
    /// resolver correctly binds `Self` locally, but its synthetic definition
    /// is not the impl target and must not become a distinct nominal type.
    current_self_ty: std::cell::RefCell<Option<Ty>>,
    /// Semantic impl target while checking an implementation. Applied views
    /// have the backing struct as `Self` but remain a distinct method owner,
    /// so privacy checks need both identities.
    current_impl_owner: std::cell::RefCell<Option<String>>,
    /// Whether the implementation being checked is an entity's inherent one,
    /// the only place a process may stand, generate-built or not.
    in_entity_impl: std::cell::Cell<bool>,
    /// Source file to its declared module path. Privacy belongs to the
    /// module, never to the file that happened to hold the declaration.
    file_modules: HashMap<crate::diag::FileId, String>,
    /// Every entity name, so a type that is not an entity is not mistaken
    /// for an instantiation.
    entity_names: HashSet<String>,
    /// (type key, name) -> a type attribute its implementation declares
    /// (`pub attr integers: integer = self::high + 1;`).
    type_attrs: HashMap<(String, String), AttrDecl>,
    /// Each type attribute read, by span, to the declared value it expands
    /// to; handed on in [`Typed`].
    /// Attribute reads two instantiations of one generic body expanded
    /// differently (`x::length` with `x: T`): left to lowering, not expanded
    /// to either value.
    conflicting_attr_reads: HashSet<Span>,
    /// Unsized family constructors to give their target's format; handed
    /// on in [`Typed`].
    constructor_formats: HashMap<Span, Expr>,
    /// Partial range indices and the explicit range each means; handed on in
    /// [`Typed`].
    partial_ranges: HashMap<Span, (i64, i64)>,
    /// Slice-chain constants and packed slices; handed on in [`Typed`].
    slice_constants: HashMap<Span, i64>,
    packed_slices: HashSet<Span>,
    /// A type head's specialized impls (`impl<T> Vector<T, 3>`): each one's
    /// constant arguments by position (`None` for a bound name) and the owner
    /// key its methods are kept under (`Vector<_, 3>`), which also holds the
    /// general impl's methods.
    specializations: HashMap<String, Vec<Specialization>>,
    /// (specialized owner key, method) for the methods a specialized impl
    /// declares itself.
    specialized_methods: HashMap<(String, String), String>,
    /// Calls of those methods; handed on in [`Typed`].
    specialized_calls: std::cell::RefCell<HashMap<(Span, Span), String>>,
    type_attr_reads: HashMap<Span, Expr>,
    /// Operand promotions of mixed numeric operations; handed on in [`Typed`].
    promotions: HashMap<Span, Ty>,
    /// `impl Into<T> for S` as `(T, S)` keys (see `conversion_key`).
    /// Each `Into` impl's (target, source) keys, to the declared target and
    /// source types and whether the impl is generic: a key alone took
    /// `Source<real>` into `Target<integer>` (#491).
    into_sigs: IntoSignatures,
    /// Values converted by an `impl Into` where stored; handed on in [`Typed`].
    conversions: HashMap<Span, Conversion>,
}

#[cfg(test)]
mod tests;
