//! LLVM support for the canonical process representation.
//!
//! The design object owns the source-independent metadata boundary: the linked
//! runtime discovers tests and scheduled processes from immutable tables and
//! invokes the emitted Process IR entry points beside them.

use std::collections::{BTreeMap, HashMap};

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;
use inkwell::{FloatPredicate, IntPredicate};

use siox::ir::storage::{
    companion_parts, companion_width, companion_words, group_mask, CompanionPart, CODE_BITS, GROUPS,
};
use siox::ir::{
    Design, ElementSpan, IndexSite, LayoutDirection, LayoutKind, LayoutRange, ProcessActivation,
    ProcessAssignment, ProcessBinaryOp, ProcessCfg, ProcessDisplayKind, ProcessFormatPart,
    ProcessHostValueOp, ProcessId, ProcessInstruction, ProcessLocalId, ProcessNumber,
    ProcessPattern, ProcessRuntimeOp, ProcessSensitivity, ProcessSignalState, ProcessStorageId,
    ProcessTerminator, ProcessUnaryOp, ProcessValueId, ProcessValueKind, ScalarDomain, SignalId,
    SourceLayout,
};

mod activation_locals;
mod aggregate_logic;
mod binary;
mod bindings;
mod blocks;
mod bodies;
mod callers;
mod checks;
mod composites;
mod connected;
mod debug;
mod entry;
mod flags;
mod frames;
mod functions;
pub(super) mod grouped;
mod hardware;
mod instructions;
mod logic;
mod loops;
mod metadata;
mod names;
mod objects;
mod places;
mod planes;
mod shared;
mod slices;
mod state;
mod support;
mod tables;
mod together;
mod value_types;
mod values;
mod words;
mod writes;

pub(super) use activation_locals::promote_activation_locals;
use aggregate_logic::*;
use binary::*;
use bindings::*;
use blocks::*;
pub(super) use blocks::{reject_unlowered_returns, reject_unsupported_blocks};
pub use blocks::{unsupported_code, UNSUPPORTED_CODE};
pub(super) use bodies::scheduled_count;
use bodies::*;
use callers::*;
use checks::*;
use composites::*;
use connected::*;
pub(super) use debug::{DebugInfo, MARK, MARK_ALL};
use entry::*;
use flags::*;
pub(super) use flags::{declare_changes, record_change};
pub(super) use flags::{storage_change_known, STORAGE_WAKES};
use frames::*;
use functions::*;
pub(super) use functions::{failing_call, parameter_metadata, ParameterMetadata};
use grouped::BundleEntry;
pub(super) use hardware::HardwareValueFacts;
use instructions::*;
pub(super) use logic::meta_free_process_values;
use logic::*;
use loops::*;
pub(super) use metadata::emit_metadata;
use names::*;
use objects::*;
use places::*;
use planes::*;
pub(super) use shared::{give_indices, SharedBodies};
use shared::{index_operand, range_operand, signal_operand, state_slot};
use slices::*;
pub(super) use state::declare_state;
pub(super) use state::process_stop;
pub(super) use state::validate_metadata_widths;
use state::*;
pub(super) use state::{arithmetic_can_fail, settle_given};
use support::*;
use tables::*;
use value_types::*;
use values::*;
use words::*;
use writes::*;

/// Version of the native process metadata ABI emitted into every object.
///
/// This is deliberately a data version rather than the compiler package
/// version: the reusable native runtime only needs to change when one of the
/// exported table layouts, encodings or runtime call signatures changes.
const PROCESS_ABI_VERSION: u32 = 30;

/// A process returned normally and has no pending resume.
const PROCESS_COMPLETED: u8 = 0;
/// The process yielded after registering a runtime resume operation.
const PROCESS_SUSPENDED: u8 = 1;
/// The process stopped itself while leaving the simulation alive.
const PROCESS_STOPPED: u8 = 2;
/// The process requested termination of the complete simulation.
const PROCESS_FINISHED: u8 = 3;
/// The process yielded until all reactive work caused by its foreground drive
/// reaches a fixed point at the current simulation time.
const PROCESS_SETTLING: u8 = 4;
/// This migration build encountered an instruction/terminator whose direct
/// lowering is not implemented yet. The runtime must report this, never treat
/// it as successful completion.
const PROCESS_UNSUPPORTED: u8 = u8::MAX;

#[cfg(test)]
mod tests;
