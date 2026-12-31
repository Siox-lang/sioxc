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
use crate::resolve::declarations::DeclarationIndex;
use crate::resolve::{is_compiler_trait, DefId, DefKind, Resolved};
use crate::syntax::ast::*;
use crate::syntax::Module;

mod applications;
pub(crate) use applications::nominal_application;
mod assignments;
pub use applications::{ConstantArgument, TypeArgument};
mod ast_types;
mod calls;
mod collect;
mod constants;
pub(crate) mod consteval;
pub(crate) mod conversion_heads;
pub(crate) mod enum_values;
mod expand;
mod expressions;
mod helpers;
mod impls;
mod indexing;
mod inference;
pub(crate) use inference::sized_as;
mod items;
mod keys;
mod layout_cycles;
mod layouts;
#[path = "../library/typed.rs"]
mod library;
pub(crate) use library::Elsewhere;
mod literals;
mod members;
mod operators;
pub(crate) use operators::unequal_bits;
mod persistent;
pub use persistent::{
    PersistentConstant, PersistentTy, PersistentTypeArgument, TypeIdentityError, TypeImportContext,
    TypeImportError,
};
mod patterns;
mod recorded;
mod statements;
mod trait_contracts;
mod tuples;

use helpers::*;
pub(crate) use helpers::{is_radix_literal, literals_only};
use recorded::Recorded;

/// A checked, interned type.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    /// Named struct / enum / entity and its ordered original parameter bindings.
    Named(DefId, Option<std::sync::Arc<[(DefId, TypeArgument)]>>),
    /// The single indexed collection representation. Plain arrays have no
    /// family; a library newtype over an unconstrained array (`unsigned`,
    /// `signed`, or a user equivalent) retains its nominal family for method
    /// and operator dispatch while using the same element/length shape.
    Array {
        /// The element type.
        elem: Box<Ty>,
        /// Element count. Widths are concrete by this stage.
        len: u32,
        /// The nominal family declaration for a library newtype such as
        /// `unsigned`, which drives method and operator dispatch. `None` for
        /// a plain array. An identity, never a spelling: a user namesake of
        /// a std family is a different family.
        family: Option<DefId>,
        /// The lowest declared index of any array: 10 for `integer[10..11]`,
        /// 0 for `unsigned<8>` (`7..0`), -4 for `sfixed<8, 4>` (`3..-4`).
        /// With `len` it is the whole index domain, which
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
    /// Placeholder for an as-yet-unresolved/error type.
    Error,
}

impl Ty {
    /// A declaration with no applied arguments requires no argument allocation.
    pub fn named(definition: DefId) -> Self {
        Self::Named(definition, None)
    }

    /// An aggregate may retain known components after another component failed.
    pub(crate) fn contains_error(&self) -> bool {
        match self {
            Self::Error => true,
            Self::Array { elem, .. } => elem.contains_error(),
            Self::Tuple(elems) => elems.iter().any(Self::contains_error),
            Self::Named(_, Some(arguments)) => {
                arguments.iter().any(|(_, arg)| arg.contains_error())
            }
            _ => false,
        }
    }

    /// Generic arguments require exact types, except for already-erroneous parts.
    fn same_known_type(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Error, _) | (_, Self::Error) => true,
            (Self::Named(a, aa), Self::Named(b, ba)) => {
                let aa = aa.as_deref().unwrap_or_default();
                let ba = ba.as_deref().unwrap_or_default();
                a == b
                    && aa.len() == ba.len()
                    && aa
                        .iter()
                        .zip(ba)
                        .all(|((id, a), (other, b))| id == other && a.same_known_argument(b))
            }
            (Self::Tuple(left), Self::Tuple(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| left.same_known_type(right))
            }
            (
                Self::Array {
                    elem: left,
                    len,
                    family,
                    low,
                },
                Self::Array {
                    elem: right,
                    len: other_len,
                    family: other_family,
                    low: other_low,
                },
            ) => {
                // Two parts of one array have the same type; the labels of a
                // fixed-point number are its format.
                len == other_len
                    && family == other_family
                    && (family.is_none() || low == other_low)
                    && left.same_known_type(right)
            }
            _ => self == other,
        }
    }

    /// Whether this type crosses to C by pointer: a struct, a fixed array, or
    /// a packed value wider than the 64-bit word (little-endian words).
    pub fn is_c_aggregate(&self) -> bool {
        match self {
            Ty::Named(_, _) | Ty::Array { family: None, .. } => true,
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
            Ty::Named(_, _) | Ty::Void | Ty::Error => None,
        }
    }
}

/// The rungs of the numeric promotion ladder (spec 3.17), each the std
/// family that registers the lang role: `(role, rung, signed)`. Rung 1 is
/// an integer word, 2 fixed point, 3 floating point. The role, never the
/// spelling, makes a family numeric: a user `signed` is an ordinary family.
const NUMERIC_ROLES: [(&str, u8, bool); 5] = [
    ("packed_word", 1, false),
    ("signed_word", 1, true),
    ("unsigned_fixed", 2, false),
    ("signed_fixed", 2, true),
    ("floating_point", 3, true),
];

/// The `(rung, signed)` a family's lang role places it on the numeric
/// promotion ladder, if any.
pub(crate) fn numeric_rung(resolved: &Resolved, family: DefId) -> Option<(u8, bool)> {
    let role = resolved.lang_of(family)?;
    NUMERIC_ROLES
        .iter()
        .find(|(name, ..)| *name == role)
        .map(|&(_, rung, signed)| (rung, signed))
}

/// The family registered for one rung of the numeric ladder.
pub(crate) fn numeric_family(resolved: &Resolved, rung: u8, signed: bool) -> Option<DefId> {
    let (role, ..) = NUMERIC_ROLES
        .iter()
        .find(|(_, r, s)| *r == rung && *s == signed)?;
    resolved.lang(role)
}

/// Whether a family is the two's-complement integer word (`signed`), whose
/// top bit is a sign: by its lang role, never by its name.
pub(crate) fn is_signed_word(resolved: &Resolved, family: DefId) -> bool {
    numeric_rung(resolved, family) == Some((1, true))
}

/// The scheduler's delay operand follows the registered duration type.
pub(crate) fn is_time_operand(ty: Option<&Ty>, resolved: &Resolved) -> bool {
    let time = resolved.lang("time");
    time.is_some() && matches!(ty, Some(Ty::Named(owner, _)) if Some(*owner) == time)
}

/// Outcome of type checking: a type for every expression/signal, ready for the
/// elaborator and IR lowering.
#[derive(Clone, Default)]
pub struct Typed {
    /// Checked nominal array families at the portable type boundary.
    array_families: HashMap<DefId, crate::resolve::PersistentDefId>,
    /// Source-owned enum values computed once by resolved declaration identity.
    pub(crate) enum_values: std::sync::Arc<enum_values::EnumValues>,
    /// Checked type of each expression, keyed by its span.
    expr_types: HashMap<Span, Ty>,
    /// The element enum a string literal spells out (`"1X0Z"` stored into a
    /// vector of them), by the literal's span.
    literal_elements: HashMap<Span, DefId>,
    /// Each read of a type attribute (`x::integers`), keyed by the read's
    /// span, to the attribute's declared value in terms of `self`. See
    /// [`expand_type_attrs`].
    type_attr_reads: HashMap<Span, Expr>,
    /// Checked integer metadata values, including copied reads, by value span.
    metadata_constants: HashMap<Span, i64>,
    /// Each operand of a mixed numeric operation that widens, keyed by its
    /// span, to the type it widens to (spec 3.17, ``From``).
    promotions: HashMap<Span, Ty>,
    /// Each value an `impl Assign` converts where it is stored, keyed by its
    /// span (conversions proposal).
    conversions: HashMap<Span, Conversion>,
    /// Explicit applied `From` calls selected with a concrete array operand.
    array_from_calls: HashMap<Span, ArrayFromCall>,
    /// Specialized or applied-view receiver calls, keyed by the callee span.
    specialized_calls: HashMap<Span, DefId>,
    /// Each `match` whose arms cover its scrutinee without a `_` (every
    /// combination of a tuple, every value of a number), by the match's
    /// span: its last arm needs no condition.
    covered_tuple_matches: HashSet<Span>,
    /// Each number stored in an `unsigned` or a `signed` without a written
    /// conversion, by its span: it must fit. And each array stored in a `Vec`
    /// or a `String`: see [`Typed::stored_counted`].
    stored_numbers: HashSet<Span>,
    /// Each unsized family constructor (`ufixed(x)`) whose declared target
    /// names its format (`let f: ufixed<8, 4> = ufixed(x);`), by the
    /// call's span, to the target's index. See
    /// [`expand_constructor_formats`].
    constructor_formats: HashMap<Span, Expr>,
    /// Each partial range index (`v[..4]`), by its span, to the explicit
    /// range it means, in written order. See [`expand_partial_ranges`].
    partial_ranges: HashMap<Span, (i64, i64)>,
    /// The method calls whose method reads a signal's change (`::event`), as
    /// `clk.rising()` does.
    change_reads: HashSet<Span>,
    /// Calls a tuple comparison reads once per position (`f() == (a, b)` is
    /// `f().0 == a and f().1 == b`), by span: one value, evaluated once in
    /// a statement (#917). See [`lower_tuples`].
    shared_calls: std::collections::HashSet<Span>,
    /// The constant value of each bound and index in a slice chain
    /// (`arr[LO..HI][OOB]`), by span. See [`flatten_slice_chains`].
    slice_constants: HashMap<Span, i64>,
    /// The labels a run-time index into a slice (`arr[1..3][i]`) may name, by
    /// the index's span: once the chain is `arr[i]`, only these still say so.
    slice_labels: HashMap<Span, (i64, i64)>,
    /// The functions each function calls, and those that do what only a testbench
    /// can, with the operation: a call in hardware must reach none of them.
    fn_callees: HashMap<DefId, Vec<DefId>>,
    instantiated_callees: HashMap<DefId, Vec<DefId>>,
    testbench_only_fns: HashMap<DefId, String>,
    /// What the tables above held before instantiations of generic bodies
    /// changed them. See [`Typed::outside_instantiations`].
    outside: Box<Outside>,
}

/// For each table of [`Typed`], the spans an instantiation of a generic body
/// changed, with what checking outside instantiations recorded there.
#[derive(Clone, Default)]
struct Outside {
    expr_types: HashMap<Span, Option<Ty>>,
    literal_elements: HashMap<Span, Option<DefId>>,
    type_attr_reads: HashMap<Span, Option<Expr>>,
    metadata_constants: HashMap<Span, Option<i64>>,
    promotions: HashMap<Span, Option<Ty>>,
    conversions: HashMap<Span, Option<Conversion>>,
    array_from_calls: HashMap<Span, Option<ArrayFromCall>>,
    specialized_calls: HashMap<Span, Option<DefId>>,
    covered_tuple_matches: HashMap<Span, Option<()>>,
    stored_numbers: HashMap<Span, Option<()>>,
    constructor_formats: HashMap<Span, Option<Expr>>,
    partial_ranges: HashMap<Span, Option<(i64, i64)>>,
    change_reads: HashMap<Span, Option<()>>,
    slice_constants: HashMap<Span, Option<i64>>,
}

/// A value converted where it is stored, through `impl Assign<S> for T`.
#[derive(Clone, Debug)]
pub struct Conversion {
    /// The checked source representation, including an array literal's context.
    pub source: Ty,
    /// The type stored into, `T` at its declared width.
    pub target: Ty,
    /// The exact `assign` declaration selected by semantic checking.
    pub function: DefId,
    /// `T`'s layout name, not a conversion lookup key.
    pub target_key: String,
    /// The source layout name, not a conversion lookup key.
    pub source_key: String,
}

/// Checked source contract of an explicit nominal array conversion.
#[derive(Clone, Debug)]
pub(crate) struct ArrayFromCall {
    pub(crate) source: Ty,
    pub(crate) target: Ty,
    pub(crate) function: DefId,
}

impl Typed {
    /// The tables as checking every body by itself recorded them, without what
    /// the instantiations of generic bodies added or changed. For the modules
    /// of a library this part does not depend on the program that uses it.
    pub fn outside_instantiations(&self) -> Typed {
        fn table<V: Clone>(facts: &mut HashMap<Span, V>, outside: &HashMap<Span, Option<V>>) {
            for (span, value) in outside {
                match value {
                    Some(value) => facts.insert(*span, value.clone()),
                    None => facts.remove(span),
                };
            }
        }
        fn set(facts: &mut HashSet<Span>, outside: &HashMap<Span, Option<()>>) {
            for (span, value) in outside {
                match value {
                    Some(()) => facts.insert(*span),
                    None => facts.remove(span),
                };
            }
        }
        let mut typed = self.clone();
        let outside = std::mem::take(&mut typed.outside);
        table(&mut typed.expr_types, &outside.expr_types);
        table(&mut typed.literal_elements, &outside.literal_elements);
        table(&mut typed.type_attr_reads, &outside.type_attr_reads);
        table(&mut typed.metadata_constants, &outside.metadata_constants);
        table(&mut typed.promotions, &outside.promotions);
        table(&mut typed.conversions, &outside.conversions);
        table(&mut typed.array_from_calls, &outside.array_from_calls);
        table(&mut typed.specialized_calls, &outside.specialized_calls);
        table(&mut typed.constructor_formats, &outside.constructor_formats);
        table(&mut typed.partial_ranges, &outside.partial_ranges);
        table(&mut typed.slice_constants, &outside.slice_constants);
        set(
            &mut typed.covered_tuple_matches,
            &outside.covered_tuple_matches,
        );
        set(&mut typed.stored_numbers, &outside.stored_numbers);
        set(&mut typed.change_reads, &outside.change_reads);
        typed
    }

    /// The labels of the slice the run-time index at `span` reads through.
    pub(crate) fn slice_labels(&self, span: Span) -> Option<(i64, i64)> {
        self.slice_labels.get(&span).copied()
    }

    pub(crate) fn specialized_calls(&self) -> &HashMap<Span, DefId> {
        &self.specialized_calls
    }

    pub(crate) fn array_from_calls(&self) -> &HashMap<Span, ArrayFromCall> {
        &self.array_from_calls
    }

    /// Whether the `match` at `span` covers its scrutinee without a `_`
    /// arm: its arms name every variant of an enum, every value of a number
    /// or every combination of a tuple.
    pub fn covers_match(&self, span: Span) -> bool {
        self.covered_tuple_matches.contains(&span)
    }

    /// Whether the number at `span` is stored in a vector without a written
    /// conversion, and so must fit it.
    pub fn stores_number(&self, span: Span) -> bool {
        self.stored_numbers.contains(&span)
    }

    /// Whether the value at `span` is an array or a text stored in a `Vec` or
    /// a `String`, which counts from 0 whatever the labels it had.
    pub(crate) fn stored_counted(&self, span: Span) -> bool {
        self.stored_numbers.contains(&span)
            && matches!(self.expr_type(span), Some(Ty::Array { .. }))
    }

    /// The type an operand widens to in a mixed numeric operation.
    pub fn promotion(&self, span: Span) -> Option<&Ty> {
        self.promotions.get(&span)
    }

    /// The `impl Assign` a stored value converts through.
    pub fn conversion(&self, span: Span) -> Option<&Conversion> {
        self.conversions.get(&span)
    }

    /// Every implicit conversion, keyed by the converted value's span.
    pub fn conversions(&self) -> &HashMap<Span, Conversion> {
        &self.conversions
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

pub use enum_values::refresh_enum_values;
pub use expand::{
    expand_constructor_formats, expand_partial_ranges, expand_type_attrs, flatten_slice_chains,
    fold_metadata_constants, fold_type_attributes, fold_value_lengths, inline_loop_ranges,
    type_instance_slots,
};
pub(crate) use tuples::call_spans;
use tuples::format_call;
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
    check_unit(modules, resolved, sink, Typed::default())
}

/// [`check`] on top of `base`, what is known of the modules that
/// [`Resolved::is_imported`]: their bodies are checked only where this unit
/// instantiates them.
pub(crate) fn check_unit<'a>(
    modules: &'a [Module],
    resolved: &'a Resolved,
    sink: &'a mut DiagnosticSink,
    base: Typed,
) -> Typed {
    let mut checker = Checker::new(sink, resolved, modules, base);
    checker.collect(modules);
    checker.check_struct_field_cycles();
    checker.check_source_layouts(modules);
    checker.check_type_constants(modules);
    checker.check_type_attr_cycles();
    checker.collect_aggregate_extern_fns(modules);
    for m in modules.iter().filter(|m| !resolved.is_imported(m)) {
        for item in &m.items {
            checker.check_item(item);
        }
    }
    checker.check_hardware_fn_calls();
    checker.report_oversized_literals();
    checker.sink.release_held();
    checker.finish()
}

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
    view: Option<DefId>,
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

/// Symbols are syntax; the receivers and borrowed contracts are declaration identities.
type OperatorSignatures<'a> = HashMap<String, HashMap<DefId, Vec<&'a ImplDecl>>>;
/// Index overloads keyed by the resolved hook and receiver declaration.
type IndexSignatures<'a> = HashMap<(DefId, DefId), Vec<&'a ImplDecl>>;
/// Function and ordered binder identities, with complete checked argument types.
type GenericInstantiation = (DefId, Vec<(DefId, Ty)>);
/// The environment one impl body is checked in: port directions,
/// named types in scope, and declared numeric ranges.
type ImplEnvironment = (PortDirs, HashMap<String, Ty>, HashMap<String, (i64, i64)>);

/// What decides an integer literal's type, weakest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LiteralSite {
    /// Nothing does, so the literal is an `integer`.
    Default,
    /// A place whose type is unknown here, so nothing is reported.
    Unknown,
    /// A generic parameter, inferred from the arguments alone.
    Inferred,
    /// The type it is stored into, or the operand beside it.
    Typed,
}

/// Resolved owner of a collected method: the implementing declaration and,
/// for a view applied to a backing type (`impl Source for Stream`), that
/// backing declaration. Spelling, imports and module order never enter it.
type MethodOwner = (DefId, Option<DefId>);

/// An owner-qualified member. A `None` owner is a blanket `impl<T> Tr for T`,
/// whose members every type has; only member labels are text.
type MethodKey = (Option<MethodOwner>, String);

/// Signature and implementation context belong to the original declarations.
#[derive(Clone, Copy)]
struct MethodContract<'a> {
    function: &'a FnDecl,
    implementation: &'a ImplDecl,
}

#[derive(Clone, Copy)]
struct TypeAttributeContract<'a> {
    declaration: &'a AttrDecl,
    implementation: &'a ImplDecl,
}

impl<'a> MethodContract<'a> {
    fn parameters(self) -> impl Iterator<Item = &'a FnParam> + Clone {
        self.function
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
    }

    fn has_receiver(self) -> bool {
        self.function
            .params
            .iter()
            .any(|parameter| parameter.is_self)
    }
}

/// Visibility of one selected original member, including its diagnostic span.
#[derive(Clone)]
struct MemberVisibility {
    /// Whether the member is declared `pub`.
    is_pub: bool,
    /// Inherent members and representation fields belong to the owning type.
    /// Trait methods instead inherit the trait declaration's module boundary.
    type_private: bool,
    /// Resolved type that declares the member; `None` for a blanket impl.
    owner: Option<MethodOwner>,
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
    /// Source declarations and contracts, borrowed by resolved identity.
    declarations: DeclarationIndex<'a>,
    enum_values: enum_values::EnumValues,
    /// Type parameters bound while a generic body is checked for one call.
    type_bindings: std::cell::RefCell<HashMap<DefId, Ty>>,
    value_bindings: std::cell::RefCell<HashMap<DefId, ConstantArgument>>,
    /// Original nodes with diagnosed layout errors. Macro copies may share spans.
    invalid_type_layouts: HashSet<usize>,
    /// Source-owned type parameters that actually occupy each struct's storage.
    stored_layout_parameters: HashMap<DefId, HashSet<DefId>>,
    /// Instantiations already checked, by function and type arguments.
    instantiated: std::cell::RefCell<HashSet<GenericInstantiation>>,
    /// Generic functions whose body is being checked, against recursion.
    instantiating: std::cell::RefCell<Vec<DefId>>,
    /// Walk-local impl identity and concrete owner; no copied declaration registry.
    checked_impl_instances: HashSet<(usize, Ty)>,
    checking_impls: HashSet<usize>,
    /// Entities carrying `#[test]`: testbenches, where the stimulus
    /// primitives (`await`, `assert!`, `print!`, `warn!`) are meaningful.
    test_entities: HashSet<DefId>,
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
    /// What is checked is a branch a constant condition does not select.
    unselected: std::cell::Cell<bool>,
    /// The `if` or `match` that initializes a `String` or `Vec` local: its
    /// arms are checked against that type, not against each other (#900).
    growable_arms: std::cell::Cell<Option<Span>>,
    /// Whether the walk is inside a `process`, which is sequential code and,
    /// like a `match` arm, never had its instances gathered.
    in_process: std::cell::Cell<bool>,
    /// What the statements being checked may not write.
    write_dirs: std::cell::RefCell<PortDirs>,
    /// Whether this impl/method scope is generic, for static-state checks.
    in_generic_scope: std::cell::Cell<bool>,
    /// Where type diagnostics are emitted.
    sink: &'a mut DiagnosticSink,
    /// Name resolution results, for definition lookup.
    resolved: &'a Resolved,
    /// Entity identity -> its checked port facts.
    entities: HashMap<DefId, Vec<PortInfo>>,
    /// Resolved attribute identity -> allowed target kinds or type references.
    attr_targets: HashMap<DefId, Vec<Ident>>,
    /// Resolved attribute identity -> the value type it expects.
    attr_value_kinds: HashMap<DefId, AttrValueTy>,
    /// Trait name -> set of type (head) names that implement it.
    trait_impls: HashMap<DefId, HashSet<DefId>>,
    /// (operator trait, implementing type) -> (input type, output type).
    /// Multiple entries are overloads selected by the right operand.
    operator_sigs: OperatorSignatures<'a>,
    /// (`Index`/`IndexAssign`, target) -> original implementations.
    index_sigs: IndexSignatures<'a>,
    /// Custom operator symbol to its declared precedence and declaration
    /// span. The span makes a conflicting redeclaration reportable at both
    /// sites.
    operator_precedence: HashMap<String, (u8, Span)>,
    /// Enum name -> its EFFECTIVE variant names (inherited + own).
    /// Explicit `impl From<Source> for Target` conversion routes. Keeping the
    /// source in the key prevents an unrelated `From` implementation from
    /// making every one-argument constructor appear legal.
    conversion_sigs: HashSet<(
        conversion_heads::ConversionHead,
        conversion_heads::ConversionHead,
    )>,
    /// Nominal newtypes whose representation is an array (`struct F([T])`).
    array_families: HashSet<DefId>,
    /// Resolved array owner -> resolved element, following derived array bases.
    array_elements: HashMap<DefId, DefId>,
    /// Trait/operator keys implemented generically for an unconstrained array
    /// target (`impl<T: Tr> Tr for [T]`). A nominal array family may forward
    /// one of these only when its element type implements the same key.
    blanket_array_impls: HashMap<String, DefId>,
    /// `extern "C"` functions declared without a result: C `void`.
    void_extern_fns: HashSet<DefId>,
    /// `extern "C"` functions taking a struct or array by pointer, which only
    /// a testbench can call (hardware holds an aggregate as separate leaves).
    aggregate_extern_fns: HashSet<DefId>,
    /// Functions of an `extern "runtime"` block (`std::sim`'s `now`): the
    /// simulator answers them, so only a testbench calls them.
    runtime_fns: HashSet<DefId>,
    /// How far a time literal goes that is not limited as a `time` is: the
    /// delay of an `await` or `after`, and the literal after a minus.
    time_limits: HashMap<Span, i128>,
    /// The function whose body is being checked, if any.
    current_fn: std::cell::Cell<Option<DefId>>,
    /// Functions whose bodies call an operation only a testbench can run
    /// (a C `void` function, `rand`), with that operation's name.
    testbench_only_fns: std::cell::RefCell<HashMap<DefId, String>>,
    /// The functions each function body calls.
    fn_callees: std::cell::RefCell<HashMap<DefId, Vec<DefId>>>,
    /// The same, for what instantiations of a generic function call.
    instantiated_callees: std::cell::RefCell<HashMap<DefId, Vec<DefId>>>,
    /// Calls from hardware to functions, checked once every body has been
    /// seen against `testbench_only_fns`, and whether each is in a signal
    /// initializer, which elaboration runs.
    hardware_fn_calls: std::cell::RefCell<Vec<(DefId, Span, String, bool)>>,
    /// Literal suffix -> original implementations, including input and target.
    /// Interpret after family discovery; more than one is ambiguous at use.
    suffix_types: HashMap<String, Vec<&'a ImplDecl>>,
    /// Bit-string prefix (`x`, `o`) -> borrowed targets declared via
    /// `impl Prefix<sym, _> for T` (spec 3.24). std declares which prefixes
    /// exist; the compiler evaluates the known radix ones intrinsically.
    prefix_types: HashMap<String, Vec<&'a Type>>,
    /// Indexed local -> its inclusive declared labels. Range direction is not
    /// retained in `Ty`: both `unsigned<15..8>` and `unsigned<8..15>` have
    /// length 8, while their valid labels are 8..15 rather than 0..7. The
    /// declaration is therefore authoritative for vectors and data arrays.
    array_bounds: std::cell::RefCell<HashMap<String, (i64, i64)>>,
    /// Original inherent/trait method contracts by resolved owner and member.
    methods: HashMap<MethodKey, MethodContract<'a>>,
    /// Methods of blanket `impl .. for [T]` blocks, which every array has.
    array_methods: HashSet<String>,
    /// Every parameter list declared for a `(type, method)`: trait impls may
    /// overload one name by argument type (`Index<integer, _>` and
    /// `Index<Range, _>` both give `index`).
    method_overloads: HashMap<MethodKey, Vec<MethodContract<'a>>>,
    /// Entity implementation state is never part of the entity's structural
    /// interface. Keep its declaration site so `instance.hidden` is diagnosed
    /// as a privacy violation instead of falling through as an unchecked
    /// field access.
    private_entity_members: HashMap<(DefId, String), Span>,
    /// Persistent Stage-4 facts keyed by the AST expression's stable span.
    expr_types: std::cell::RefCell<Recorded<Ty>>,
    /// As [`Typed::literal_elements`]; `None` for a literal that a generic body
    /// or a macro reads as more than one.
    literal_elements: std::cell::RefCell<Recorded<Option<DefId>>>,
    /// Integer literals past `integer`, by span: the strongest site that
    /// decides the type, and the error when the value does not fit it. The
    /// deciding site is checked before or after the literal itself.
    oversized_literals: HashMap<Span, (LiteralSite, Option<Diagnostic>)>,
    /// Per-statement memo table for [`Self::type_of`], keyed by `(expr_ptr, sym_ptr)`
    /// so repeated `type_of` queries on nested operator trees stay linear.
    type_cache: std::cell::RefCell<HashMap<(usize, usize), Ty>>,
    /// Tuple matches proven covered; handed on in [`Typed`].
    covered_tuple_matches: Recorded<()>,
    /// Numbers stored in vectors; handed on in [`Typed`].
    stored_numbers: Recorded<()>,
    /// Struct literals are reached both from their contextual consumer and
    /// from the ordinary expression walk. Keep structural/privacy diagnostics
    /// single-shot while still checking the consumer's expected type on every
    /// contextual visit. Original node identity distinguishes generated copies;
    /// each actual generic-body check uses its own seen set.
    checked_struct_literals: std::cell::RefCell<HashSet<usize>>,
    /// Concrete meaning of the `Self` type while checking one impl. The
    /// resolver correctly binds `Self` locally, but its synthetic definition
    /// is not the impl target and must not become a distinct nominal type.
    current_self_ty: std::cell::RefCell<Option<Ty>>,
    /// Semantic impl target while checking an implementation. Applied views
    /// have the backing struct as `Self` but remain a distinct method owner,
    /// so privacy checks need both identities.
    current_impl_owner: std::cell::RefCell<Option<MethodOwner>>,
    /// The actual implementation target, distinct from a view's backing Self.
    current_impl_target: std::cell::RefCell<Option<Ty>>,
    /// Whether the implementation being checked is an entity's inherent one,
    /// the only place a process may stand, generate-built or not.
    in_entity_impl: std::cell::Cell<bool>,
    /// Source file to its declared module path. Privacy belongs to the
    /// module, never to the file that happened to hold the declaration.
    file_modules: HashMap<crate::diag::FileId, String>,
    /// Nominal owner and member -> original declarations, selected by application.
    type_attrs: HashMap<(DefId, String), Vec<TypeAttributeContract<'a>>>,
    /// Each type attribute read, by span, to the declared value it expands
    /// to; handed on in [`Typed`].
    type_attr_reads: Recorded<Expr>,
    /// Unsized family constructors to give their target's format; handed
    /// on in [`Typed`].
    constructor_formats: Recorded<Expr>,
    /// Partial range indices and the explicit range each means; handed on in
    /// [`Typed`].
    partial_ranges: Recorded<(i64, i64)>,
    /// The method calls whose method reads a signal's change (`::event`), as
    /// `clk.rising()` does.
    change_reads: Recorded<()>,
    /// Slice-chain constants and packed slices; handed on in [`Typed`].
    slice_constants: Recorded<i64>,
    /// The labels a test's signal of an open type (`[T]`) has from its value,
    /// by its declaration.
    open_labels: std::cell::RefCell<HashMap<Span, (i64, i64)>>,
    metadata_constants: Recorded<i64>,
    /// Operand promotions of mixed numeric operations; handed on in [`Typed`].
    promotions: Recorded<Ty>,
    /// Original conversion implementations by their `into` declaration ID.
    assign_sigs: HashMap<DefId, &'a ImplDecl>,
    /// `impl From<S> for [T]` by its `from`: what `[T; N](x)` calls.
    array_from_sigs: HashMap<DefId, &'a ImplDecl>,
    /// Values converted by an `impl Assign` where stored; handed on in [`Typed`].
    conversions: Recorded<Conversion>,
    array_from_calls: Recorded<ArrayFromCall>,
    specialized_calls: Recorded<DefId>,
}

#[cfg(test)]
mod tests;
