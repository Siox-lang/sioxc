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

/// The last parameter of a tracked function, which `function` is.
pub(super) fn name_caller(function: FunctionValue<'_>) {
    let last = function.get_last_param().expect("it takes its caller");
    last.set_name(ARGUMENT);
}

/// The caller the function being written was given.
fn given<'ctx>(builder: &Builder<'ctx>) -> IntValue<'ctx> {
    let function = builder
        .get_insert_block()
        .and_then(|block| block.get_parent());
    let last = function.and_then(|function| function.get_last_param());
    let last = last.filter(|last| last.get_name().to_bytes() == ARGUMENT.as_bytes());
    last.expect("a tracked body takes its caller")
        .into_int_value()
}

/// What a call by `caller` passes a tracked function.
pub(super) fn passed_caller<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    design: &Design,
    caller: Option<Caller>,
) -> IntValue<'ctx> {
    let number = match caller {
        Some(Caller::Given) => return given(builder),
        Some(Caller::At(span)) => design.caller_number(span),
        None => None,
    };
    (context.i32_type()).const_int(number.unwrap_or(0).into(), false)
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
        None => Some(given(builder)),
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
            let caller = given(builder);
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
) -> [IntValue<'ctx>; 2] {
    let number = |number: u32| context.i32_type().const_int(u64::from(number), false);
    match design.process_ir.tracked.reported(span) {
        Some(span) => [number(span.file.0), number(span.start)],
        None => [number(GIVEN_FILE), given(builder)],
    }
}

/// See [`source_place`].
pub(super) const GIVEN_FILE: u32 = u32::MAX;
