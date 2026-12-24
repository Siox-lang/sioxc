//! Unified execution and digital simulation IR for siox Phase 1 (spec Stage 6).
//!
//! [`Design::process_ir`] owns independently scheduled process CFGs, locals,
//! suspension, activation, and test descriptors. Source hardware lowers into
//! this same canonical product before scheduler decomposition. Explicit event
//! dependencies, combinational drivers, and sequential next-state updates in
//! the `Driver`/`EventBlock` view are derived compatibility optimizations.
//! `'event` and `'old` are explicit IR operations.
//!
//! Current compatibility forms:
//! ```text
//! Driver(signal, expression, condition)              // combinational
//! OnEvent(event_condition): next(signal) = expression // sequential
//! ```
//! and `Rising(clk)` lowers to
//! `Event(clk) && Old(clk) == '0' && Current(clk) == '1'`.
//!
//! The IR data types are deliberately **language-neutral** — they use their own
//! `BinOp`/`UnOp` and never reference the siox AST — so that other HDL frontends
//! could target the same IR. Only `lower` (the siox frontend lowering) consumes
//! the siox AST.
//!
//! Phase-1 scope: lowers the behaviour of each non-extern entity in the design,
//! with the entity's declared (possibly parametric) widths. Per-instance width
//! specialization and cross-instance flattening/connection are follow-ups.

use std::collections::{HashMap, HashSet};

use crate::diag::DiagnosticSink;
use crate::elab::Hierarchy;
use crate::resolve::{DefId, Resolved};
use crate::syntax::ast::{self, BinOp as AstBinOp};
use crate::syntax::Module;

mod companions;
pub(crate) mod derive;
pub(crate) mod design;
mod element_loops;
pub(crate) mod expr;
mod functions;
pub(crate) mod item_facts;
mod known_locals;
pub(crate) mod layout;
pub(crate) mod logic_planes;
mod lower;
mod lower_helpers;
mod passes;
mod ports;
pub(crate) mod process;
pub(crate) mod query;
mod reduce;
pub(crate) mod sensitivity;
pub(crate) mod storage;

pub(crate) use derive::derive_scheduler_forms;
pub use design::*;
pub(crate) use element_loops::merge_element_loops;
pub use expr::*;
pub(crate) use functions::{ConstMember, SelectedOperator};
pub use functions::{FunctionIndex, Intrinsic};
pub(crate) use known_locals::mark_known_locals;
pub use layout::*;
use lower::AccessStep;
pub use lower::{lower, lower_in};
use lower_helpers::*;
pub use lower_helpers::{
    array_families, derived_widths, enum_discriminants, enum_first_discriminants, eval_const_fns,
    eval_const_stmts, loop_range, subst_expr_paths, subst_stmt_paths,
};
pub use passes::call_fn_key;
use passes::*;
#[cfg(feature = "llvm")]
pub(crate) use ports::remove_processes;
pub(crate) use ports::share_connected_signals;
pub use process::*;
pub use query::{read_set, IndexSite, Process, ProcessKind};
pub(crate) use reduce::reduce_processes;
#[cfg(feature = "llvm")]
pub(crate) use reduce::{reduce_changed_processes, retarget};
pub use storage::companion_width;

/// The resolved owner an implementation is selected by: its target's
/// declaration and, for an applied view (`Sink@Stream`), the backing
/// declaration the view is applied to. Namesakes from different modules are
/// different owners however lowering spells their type keys.
pub(crate) type ImplOwner = (DefId, Option<DefId>);

/// `(operator symbol or hook trait, implementing owner)` to the `fn`
/// declarations that implement it, its declared right-operand type (`None`
/// reads as `Self`), and its borrowed implementation. Shared default bodies
/// keep that identity. The symbol is the source spelling (`"+"`, `"mix"`);
/// the owner is the resolved declaration identity.
#[derive(Default)]
struct OperatorImpls<'a>(HashMap<String, HashMap<ImplOwner, OperatorCandidates<'a>>>);

/// The implementations of one operator or hook trait for one owner type.
type OperatorCandidates<'a> = Vec<(&'a ast::FnDecl, Option<OperatorInput>, &'a ast::ImplDecl)>;

/// A right operand (or conversion source) by identity: one an implementation
/// declares (`Add<integer, _>`, `From<[Logic]>`, its own type parameter),
/// or one an operand has. A written `Self` is recorded as the owner's type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OperatorInput {
    /// A declaration: a nominal type or a kernel builtin.
    Type(DefId),
    /// An unconstrained array of a declaration's values (`[Logic]`).
    Array(DefId),
    /// The implementation's own type parameter, which takes any operand.
    Any,
    /// A written type no declaration answers, which takes no operand.
    Unresolved,
}

impl OperatorInput {
    /// Whether this declared input is exactly `operand`. An unresolved type
    /// is no operand's, not even another unresolved one's.
    pub(crate) fn is(&self, operand: &OperatorInput) -> bool {
        self == operand && *self != OperatorInput::Unresolved
    }
}

impl<'a> OperatorImpls<'a> {
    /// The implementations of `name` for `owner`.
    fn get(&self, name: &str, owner: ImplOwner) -> Option<&OperatorCandidates<'a>> {
        self.0.get(name)?.get(&owner)
    }

    fn entry(&mut self, name: &str, owner: ImplOwner) -> &mut OperatorCandidates<'a> {
        self.0
            .entry(name.to_owned())
            .or_default()
            .entry(owner)
            .or_default()
    }

    /// Every `(name, owner, implementations)`.
    fn iter(&self) -> impl Iterator<Item = (&str, ImplOwner, &OperatorCandidates<'a>)> {
        self.0.iter().flat_map(|(name, owners)| {
            owners
                .iter()
                .map(move |(owner, functions)| (name.as_str(), *owner, functions))
        })
    }
}
/// A value-range-constrained numeric type, as
/// `(storage width, is_real, declared bounds)`.
type NumericRangeInfo = (u32, bool, Option<(i64, i64)>);

#[cfg(test)]
mod tests;
