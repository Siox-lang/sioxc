//! Shared value functions: one internal LLVM function per Process IR
//! function, for the calls [`super::super::calls`] chose to make.

use super::*;
use inkwell::types::BasicMetadataTypeEnum;

/// What a shared function's body takes from its parameters' metavalue planes,
/// which a call does not pass.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::llvm) enum ParameterMetadata {
    /// Nothing: no value is computed from one.
    Unread,
    /// Whether a vector has a number: `integer(v)` is 0 for one with a
    /// metavalue, and nothing else reads `v`. The caller can pass that 0.
    Numbers,
    /// More than a call can pass.
    Read,
}

/// How `shared`'s body reads its parameters' metavalue planes. A value carries
/// them through ordinary operations; a kernel integer or real is out of the
/// logic domain and has none.
pub(in crate::llvm) fn parameter_metadata(
    design: &Design,
    shared: &siox::ir::ProcessFunction,
) -> ParameterMetadata {
    let values = &design.process_ir.values;
    let first = shared
        .parameters
        .iter()
        .map(|parameter| parameter.0)
        .min()
        .unwrap_or(shared.result.0) as usize;
    let last = shared.result.0 as usize;
    let mut carries = vec![false; last + 1 - first];
    // Those that a vector among the parameters does.
    let mut vectors = vec![false; last + 1 - first];
    // The parameters themselves, resized at most to more bits.
    let mut whole = vec![false; last + 1 - first];
    let (mut numbers, mut bits) = (false, false);
    for index in first..=last {
        let value = &values[index];
        let of = |facts: &[bool], operand: ProcessValueId| {
            let operand = operand.0 as usize;
            operand >= first && facts[operand - first]
        };
        let (mut from_parameter, mut from_vector) = (false, false);
        siox::ir::for_each_process_value_dependency(&value.kind, |dependency| {
            from_parameter |= of(&carries, dependency);
            from_vector |= of(&vectors, dependency);
        });
        // What a call shows a debugger (`given`) is not computed with.
        if let ProcessValueKind::InlineCall { operand, .. } = value.kind {
            from_vector = of(&vectors, operand);
        }
        let number = number_of_vector(design, value).filter(|vector| of(&carries, *vector));
        let reads_metadata = matches!(
            value.kind,
            ProcessValueKind::MetaCompare { .. }
                | ProcessValueKind::TableLookup { .. }
                | ProcessValueKind::Index { .. }
                | ProcessValueKind::BitSlice { .. }
                | ProcessValueKind::PackedSlice { .. }
                | ProcessValueKind::Field { .. }
                | ProcessValueKind::Match { .. }
        ) || number.is_some_and(|vector| !of(&whole, vector));
        if reads_metadata && from_parameter {
            return ParameterMetadata::Read;
        }
        whole[index - first] = match value.kind {
            ProcessValueKind::Parameter { .. } => true,
            ProcessValueKind::InlineCall { operand, .. } => of(&whole, operand),
            ProcessValueKind::RawResize { operand } => {
                number.is_none()
                    && of(&whole, operand)
                    && value.bit_width >= values[operand.0 as usize].bit_width
            }
            _ => false,
        };
        numbers |= number.is_some();
        bits |= from_vector && number.is_none() && !whole[index - first];
        let leaves_logic = matches!(
            value.ty,
            Some(siox::types::Ty::Integer | siox::types::Ty::Natural | siox::types::Ty::Real)
        );
        let parameter = matches!(value.kind, ProcessValueKind::Parameter { .. });
        carries[index - first] = parameter || from_parameter && !leaves_logic;
        vectors[index - first] = (parameter || from_vector) && !leaves_logic;
    }
    match (numbers, bits || whole[last - first]) {
        (false, _) => ParameterMetadata::Unread,
        (true, false) => ParameterMetadata::Numbers,
        (true, true) => ParameterMetadata::Read,
    }
}

/// Whether `kind` is a call to make only where it is selected: elsewhere a
/// recursive one need not end.
pub(super) fn selected_call(design: &Design, kind: &ProcessValueKind) -> bool {
    match kind {
        ProcessValueKind::Call { .. } => true,
        ProcessValueKind::SharedCall { function, .. } => (design.process_ir.functions)
            .get(function.0 as usize)
            .is_none_or(|function| function.recursive),
        _ => false,
    }
}

/// Whether `kind` is a call that may fail. It is made wherever its value is
/// built, as other arithmetic is, and its failure counts where it is
/// selected.
pub(in crate::llvm) fn failing_call(design: &Design, kind: &ProcessValueKind) -> bool {
    matches!(kind, ProcessValueKind::SharedCall { function, .. }
        if (design.process_ir.functions.get(function.0 as usize))
            .is_none_or(|function| function.fails))
}

/// Emit `id`, a call of a shared function.
#[allow(clippy::too_many_arguments)]
pub(super) fn shared_call<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    let ProcessValueKind::SharedCall {
        function: called,
        arguments: passed,
        caller,
    } = &design.process_ir.values.get(id.0 as usize)?.kind
    else {
        return None;
    };
    let shared = design.process_ir.functions.get(called.0 as usize)?;
    if cache.debug.is_some() {
        if let Some(active) = active {
            let width = design.process_ir.values.get(id.0 as usize)?.bit_width?;
            return debug::active_value(
                context,
                builder,
                width,
                active,
                cache,
                |builder, cache| {
                    shared_call(
                        context,
                        module,
                        builder,
                        design,
                        id,
                        None,
                        index_sites,
                        cache,
                    )
                },
            );
        }
    }
    let width = design.process_ir.values.get(id.0 as usize)?.bit_width?;
    debug::call_value(
        context,
        builder,
        (id, width, false, None),
        cache,
        |builder, cache| {
            let function = shared_function(context, module, design, shared, index_sites, cache)?;
            // Each argument at its parameter's width, extended as its own type is.
            let mut arguments = Vec::with_capacity(passed.len());
            for (argument, parameter) in passed.iter().zip(&shared.parameters) {
                let width = design
                    .process_ir
                    .values
                    .get(parameter.0 as usize)?
                    .bit_width?;
                let value = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *argument,
                    width,
                    process_value_is_signed(design, *argument),
                    active,
                    index_sites,
                    cache,
                )?;
                let unknown = (shared.numbers).then(|| {
                    meta_operand_unknown(
                        context,
                        module,
                        builder,
                        design,
                        *argument,
                        active,
                        index_sites,
                        cache,
                    )
                });
                let value = match unknown.flatten() {
                    Some(unknown) => {
                        let zero = value.get_type().const_zero();
                        builder
                            .build_select(unknown, zero, value, "pv.shared.known")
                            .ok()?
                            .into_int_value()
                    }
                    None => value,
                };
                arguments.push(value.into());
            }
            if takes_caller(shared) {
                arguments.push(passed_caller(context, builder, design, *caller)?.into());
            }
            // One made only where it is selected, as a recursive one is,
            // latches its failure itself.
            let failure = (shared.fails && !shared.recursive && active.is_some())
                .then(|| CalledFailure::expect(context, module, builder));
            let returned = debug::call_return(
                context,
                builder,
                function,
                &arguments,
                "pv.shared",
                cache.debug,
            )?;
            if let Some(failure) = failure {
                let check = failure?.taken(context, builder)?;
                cache.check(context, module, builder, design, id, check, active)?;
            } else if shared.fails {
                latch_emitted();
            }
            // A recursion too deep for the stack set the test's error; the
            // calling process stops on it. Inside a shared body there is no
            // failure block, and the check is a no-op.
            if shared.recursive {
                let span = design.process_ir.values.get(id.0 as usize)?.span;
                emit_host_read_check(context, module, builder, design, span)?;
            }
            Some(returned)
        },
    )
}

/// The LLVM function for `shared`, emitted on first use: its parameters bind
/// the body's `Parameter` values and it returns the body's result.
/// A shared function's result. A struct's, a payload enum's included, is
/// built in its layout: a payload enum's variants share bits that only the
/// layout places, and the plain emitter could build neither from branches
/// (#872: a recursive function returning one).
#[allow(clippy::too_many_arguments)]
fn shared_result_value<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &inkwell::builder::Builder<'ctx>,
    design: &Design,
    id: ProcessValueId,
    active: Option<inkwell::values::IntValue<'ctx>>,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<inkwell::values::IntValue<'ctx>> {
    match design
        .process_ir
        .value_layouts
        .get(id.0 as usize)
        .and_then(Option::as_ref)
        .filter(|layout| {
            matches!(
                layout.kind,
                siox::ir::LayoutKind::Struct { .. }
                    | siox::ir::LayoutKind::Array { range: Some(_), .. }
            )
        }) {
        Some(layout) => process_value_in_layout(
            context,
            module,
            builder,
            design,
            id,
            layout,
            active,
            index_sites,
            cache,
        ),
        None => process_value(
            context,
            module,
            builder,
            design,
            id,
            active,
            index_sites,
            cache,
        ),
    }
}

/// Whether the native stack has room for another frame of the function
/// `named`, called `name` in the module. The runtime reports that it has not.
pub(super) fn frame_room<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
    named: &str,
) -> Option<IntValue<'ctx>> {
    let named = private_string(context, module, &format!("{name}.name"), named);
    let byte = context.i8_type();
    let room = module
        .get_function("sx_runtime_frame_room")
        .unwrap_or_else(|| {
            let pointer = context.ptr_type(AddressSpace::default());
            module.add_function(
                "sx_runtime_frame_room",
                byte.fn_type(&[pointer.into()], false),
                Some(Linkage::External),
            )
        });
    let inkwell::values::ValueKind::Basic(room) = builder
        .build_call(room, &[named.into()], "pv.frame.room")
        .ok()?
        .try_as_basic_value()
    else {
        return None;
    };
    builder
        .build_int_compare(
            IntPredicate::NE,
            room.into_int_value(),
            byte.const_zero(),
            "pv.frame.ok",
        )
        .ok()
}

/// Whether `shared` reports its failures at the call it is given.
fn takes_caller(shared: &siox::ir::ProcessFunction) -> bool {
    shared.tracked && shared.fails
}

fn shared_function<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    shared: &siox::ir::ProcessFunction,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &ProcessValueCache<'ctx, '_>,
) -> Option<FunctionValue<'ctx>> {
    let name = format!("sx.fn.{}.{}", shared.id.0, shared.name);
    if let Some(function) = module.get_function(&name) {
        return Some(function);
    }
    let int = |value: ProcessValueId| {
        let width = design.process_ir.values.get(value.0 as usize)?.bit_width?;
        context
            .custom_width_int_type(std::num::NonZeroU32::new(width)?)
            .ok()
    };
    let mut parameters = shared
        .parameters
        .iter()
        .map(|parameter| int(*parameter).map(BasicMetadataTypeEnum::from))
        .collect::<Option<Vec<_>>>()?;
    if takes_caller(shared) {
        parameters.push(context.i32_type().into());
    }
    let result = if let (
        Some(debug),
        ProcessValueKind::InlineCall {
            operand,
            source: Some(source),
            ..
        },
    ) = (
        cache.debug,
        &design.process_ir.values[shared.result.0 as usize].kind,
    ) {
        debug::source_return_type(
            debug,
            module,
            design,
            source,
            *operand,
            int(shared.result)?.get_bit_width(),
            cache.debug_root,
        )?
    } else {
        debug::SourceReturn::Direct(int(shared.result)?.into())
    };
    let function = module.add_function(
        &name,
        result.fn_type(context, &parameters),
        Some(Linkage::Internal),
    );
    if takes_caller(shared) {
        name_caller(function);
    }
    result.declare(context, function, cache.debug);
    let builder = context.create_builder();
    builder.position_at_end(context.append_basic_block(function, "entry"));
    let mut body = ProcessValueCache::new(cache.activity_sensitive, cache.meta_free);
    body.debug = cache.debug;
    body.debug_root = cache.debug_root;
    body.deferred = (cache.deferred.as_ref()).map(|deferred| Deferred::new(deferred.keyed));
    for (index, parameter) in shared.parameters.iter().enumerate() {
        let argument = function
            .get_nth_param(index as u32 + result.parameter_offset())?
            .into_int_value();
        body.parameters.insert(*parameter, argument);
    }
    // A recursive body first asks the runtime for stack room: recursion too
    // deep for the native stack returns at once with the test's error set,
    // which the calling process reports, instead of crashing the executable.
    if shared.recursive {
        let room = frame_room(context, module, &builder, &name, &shared.name)?;
        let enter = context.append_basic_block(function, "frame.enter");
        let refuse = context.append_basic_block(function, "frame.refuse");
        builder.build_conditional_branch(room, enter, refuse).ok()?;
        builder.position_at_end(refuse);
        result.emit_return(body.debug, &builder, int(shared.result)?.const_zero())?;
        builder.position_at_end(enter);
    }
    let returned = if body.debug.is_some() {
        if let ProcessValueKind::InlineCall {
            operand,
            source: Some(source),
            ..
        } = &design.process_ir.values[shared.result.0 as usize].kind
        {
            debug::inline_body(
                module,
                &builder,
                design,
                Some(function),
                *operand,
                source,
                &mut body,
                |builder, cache, active| {
                    evaluate_written(
                        context,
                        module,
                        builder,
                        design,
                        shared.result,
                        active,
                        index_sites,
                        cache,
                    )?;
                    shared_result_value(
                        context,
                        module,
                        builder,
                        design,
                        *operand,
                        active,
                        index_sites,
                        cache,
                    )
                },
            )
        } else {
            // Hand-built IR may have no source-call descriptor. Do not invent
            // formal names or source statements for a generated native body.
            body.source_location = body.debug?.generated_location(&builder, shared.span);
            shared_result_value(
                context,
                module,
                &builder,
                design,
                shared.result,
                None,
                index_sites,
                &mut body,
            )
        }
    } else {
        shared_result_value(
            context,
            module,
            &builder,
            design,
            shared.result,
            None,
            index_sites,
            &mut body,
        )
    }
    .and_then(|value| {
        flush_checks(context, module, &builder, design, &body)?;
        result.emit_return(body.debug, &builder, value)
    });
    if returned.is_none() {
        // SAFETY: the function was created above and nothing calls it yet.
        unsafe { function.delete() };
        return None;
    }
    Some(function)
}

/// The arithmetic failure latched before a call that may fail, which is made
/// where it need not be selected: what the call latches is taken out again,
/// for the caller to latch where it is.
struct CalledFailure<'ctx> {
    /// `arith_error` and `arith_kind`, with what they held.
    before: [(PointerValue<'ctx>, IntValue<'ctx>); 2],
}

impl<'ctx> CalledFailure<'ctx> {
    fn expect(
        context: &'ctx Context,
        module: &Module<'ctx>,
        builder: &Builder<'ctx>,
    ) -> Option<Self> {
        let i32 = context.i32_type();
        let held = |name| {
            let pointer = module.get_global(name)?.as_pointer_value();
            let value = builder.build_load(i32, pointer, "pv.call.before").ok()?;
            Some((pointer, value.into_int_value()))
        };
        let before = [held("arith_error")?, held("arith_kind")?];
        builder.build_store(before[0].0, i32.const_zero()).ok()?;
        Some(Self { before })
    }

    fn taken(self, context: &'ctx Context, builder: &Builder<'ctx>) -> Option<Check<'ctx>> {
        let i32 = context.i32_type();
        let [site, kind] = self.before.map(|(pointer, held)| {
            let value = builder.build_load(i32, pointer, "pv.call.failure").ok()?;
            builder.build_store(pointer, held).ok()?;
            Some(value.into_int_value())
        });
        let site = site?;
        let failed = builder
            .build_int_compare(IntPredicate::NE, site, i32.const_zero(), "pv.call.failed")
            .ok()?;
        Some(Check::Called {
            failed,
            site,
            kind: kind?,
        })
    }
}
