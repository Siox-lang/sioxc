//! Where a failure is reported whose place is that of a call.
//!
//! What is expanded where it is called has its caller's place in its spans
//! ([`Caller::At`]). A body that calls of a `#[track_caller]` function share
//! takes its caller as a last argument: the number of the call among
//! [`Design::callers`], which the tables of the sites are laid out by. Nothing
//! else passes one.

use super::*;
use siox::diag::Span;
use siox::ir::process::Caller;

const ARGUMENT: &str = "sx.caller";

/// Say that the last parameter of `function` is its caller.
pub(super) fn name_caller(function: FunctionValue<'_>) {
    let last = function.get_last_param().expect("it takes its caller");
    last.set_name(ARGUMENT);
}

/// Whether `function` takes its caller.
pub(super) fn names_caller(function: FunctionValue<'_>) -> bool {
    let last = function.get_last_param();
    last.is_some_and(|last| last.get_name().to_bytes() == ARGUMENT.as_bytes())
}

/// The caller that the code of `draft` asked [`given_caller`] for. A draft has
/// no parameters while it is written: this is a phi, for one to replace.
pub(super) fn requested_caller(draft: FunctionValue<'_>) -> Option<IntValue<'_>> {
    let first = draft.get_first_basic_block()?;
    (first.get_instructions())
        .filter_map(|instruction| inkwell::values::PhiValue::try_from(instruction).ok())
        .find(|phi| phi.get_name().to_bytes() == ARGUMENT.as_bytes())
        .map(|phi| phi.as_basic_value().into_int_value())
}

/// The caller the function being written is given.
pub(super) fn given_caller<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
) -> Option<IntValue<'ctx>> {
    let function = builder.get_insert_block()?.get_parent()?;
    if names_caller(function) {
        return Some(function.get_last_param()?.into_int_value());
    }
    if let Some(requested) = requested_caller(function) {
        return Some(requested);
    }
    let first = context.create_builder();
    let entry = function.get_first_basic_block()?;
    match entry.get_first_instruction() {
        Some(instruction) => first.position_before(&instruction),
        None => first.position_at_end(entry),
    }
    let requested = first.build_phi(context.i32_type(), ARGUMENT).ok()?;
    Some(requested.as_basic_value().into_int_value())
}

/// What a call by `caller` passes a tracked function.
pub(super) fn passed_caller<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    caller: Option<Caller>,
) -> Option<IntValue<'ctx>> {
    let number = match caller {
        Some(Caller::Given) => return given_caller(context, builder),
        Some(Caller::At(span)) => design.caller_number(span),
        None => None,
    };
    let number = number.unwrap_or(0).into();
    Some(context.i32_type().const_int(number, false))
}

/// The site of a check at `span`, by the numbers of the sites that are known
/// here. `None` where it has none.
fn site<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    span: Span,
    number: impl FnOnce(Span) -> Option<u32>,
) -> Option<IntValue<'ctx>> {
    match design.process_ir.tracked.reported(span) {
        None => given_caller(context, builder),
        Some(span) => {
            let number = u64::from(number(span)?);
            Some(context.i32_type().const_int(number, false))
        }
    }
}

/// The site of arithmetic at `span`.
pub(super) fn arithmetic_site<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    span: Span,
) -> Option<IntValue<'ctx>> {
    site(context, builder, design, span, |span| {
        design.arithmetic_site(span)
    })
}

/// The site of a write at `span`, 0 for one without.
pub(super) fn range_site<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    span: Span,
    range_sites: &HashMap<Span, u32>,
) -> IntValue<'ctx> {
    let site = site(context, builder, design, span, |span| {
        range_sites.get(&span).copied()
    });
    site.unwrap_or(context.i32_type().const_zero())
}

/// The site of the checked index `checked`.
pub(super) fn index_site<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    checked: IndexSite,
    index_sites: &HashMap<IndexSite, u32>,
) -> Option<IntValue<'ctx>> {
    let span = design.index_site_span(checked.span);
    let number = *index_sites.get(&IndexSite { span, ..checked })?;
    let number = context.i32_type().const_int(u64::from(number), false);
    match design.process_ir.tracked.caller(checked.span) {
        Some(Caller::Given) => {
            let caller = given_caller(context, builder)?;
            builder.build_int_add(caller, number, "pv.index.site").ok()
        }
        _ => Some(number),
    }
}

/// The file and offset the runtime looks up where `span` is reported: for a
/// caller that is given, none of the files there are, and its number.
pub(super) fn source_place<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    span: Span,
) -> Option<[IntValue<'ctx>; 2]> {
    let number = |number: u32| context.i32_type().const_int(u64::from(number), false);
    Some(match design.process_ir.tracked.reported(span) {
        Some(span) => [number(span.file.0), number(span.start)],
        None => [number(GIVEN_FILE), given_caller(context, builder)?],
    })
}

/// See [`source_place`].
pub(super) const GIVEN_FILE: u32 = u32::MAX;
