//! Formatted output and runtime instructions.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_format_integer<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    value: ProcessValueId,
    signed: bool,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let width = design.process_ir.values.get(value.0 as usize)?.bit_width?;
    // A number has 64 bits, though a signal of a range holds fewer: `{:x}` of
    // -3 in an `integer<-3..4>` was `d`.
    let number = signed && process_value_packed_width(design, value).is_none();
    let width = match number {
        true => width.max(super::super::ABI_WORD_BITS),
        false => width,
    };
    let emitted = process_value_at(
        context,
        module,
        builder,
        design,
        value,
        width,
        number,
        None,
        index_sites,
        cache,
    )?;
    emit_format_elements(context, module, builder, design, value, index_sites, cache)?;
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    // One word goes by value.
    if width <= super::super::ABI_WORD_BITS {
        let name = if signed {
            "sx_runtime_format_signed_word"
        } else {
            "sx_runtime_format_unsigned_word"
        };
        let runtime = module.get_function(name).unwrap_or_else(|| {
            module.add_function(
                name,
                context
                    .void_type()
                    .fn_type(&[i64.into(), i32.into()], false),
                Some(Linkage::External),
            )
        });
        let word = fit(builder, emitted, super::super::ABI_WORD_BITS)?;
        builder
            .build_call(
                runtime,
                &[word.into(), i32.const_int(u64::from(width), false).into()],
                "",
            )
            .ok()?;
        return Some(());
    }
    let pointer = context.ptr_type(AddressSpace::default());
    let word_count = super::super::words_for(width);
    let words = format_words(context, builder, emitted, width)?;
    let name = if signed {
        "sx_runtime_format_signed"
    } else {
        "sx_runtime_format_unsigned"
    };
    let runtime = module.get_function(name).unwrap_or_else(|| {
        module.add_function(
            name,
            context
                .void_type()
                .fn_type(&[pointer.into(), i32.into(), i32.into()], false),
            Some(Linkage::External),
        )
    });
    builder
        .build_call(
            runtime,
            &[
                words.into(),
                i32.const_int(u64::from(word_count), false).into(),
                i32.const_int(u64::from(width), false).into(),
            ],
            "",
        )
        .ok()?;
    Some(())
}

/// Put the `width` bits of `value` in memory as words, the lowest first.
fn format_words<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
    width: u32,
) -> Option<PointerValue<'ctx>> {
    let i32 = context.i32_type();
    let word_count = super::super::words_for(width);
    let array = context.i64_type().array_type(word_count);
    let words = entry_words(context, builder, word_count, "process.format.words")?;
    for word in 0..word_count {
        let offset = word.checked_mul(super::super::ABI_WORD_BITS)?;
        let part = if offset == 0 {
            value
        } else {
            builder
                .build_right_shift(
                    value,
                    value.get_type().const_int(u64::from(offset), false),
                    false,
                    "process.format.word.shift",
                )
                .ok()?
        };
        let destination = unsafe {
            builder
                .build_in_bounds_gep(
                    array,
                    words,
                    &[i32.const_zero(), i32.const_int(u64::from(word), false)],
                    "process.format.word.pointer",
                )
                .ok()?
        };
        builder
            .build_store(destination, fit(builder, part, 64)?)
            .ok()?;
    }
    Some(words)
}

/// Give the runtime the elements of the vector `value` before it writes it as
/// a number: one with an unknown element is written by its elements. Nothing
/// for a value that is known here.
#[allow(clippy::too_many_arguments)]
fn emit_format_elements<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    value: ProcessValueId,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    let Some(layout) = process_value_layout(design, value)
        .filter(|layout| layout_has_packed_metadata(design, layout))
    else {
        return Some(());
    };
    let Some((width, encoding)) = packed_logic_layout(design, layout) else {
        return Some(());
    };
    let LayoutKind::Packed {
        element_enum: Some(element),
        ..
    } = &layout.kind
    else {
        return Some(());
    };
    let meta = process_packed_meta_in_layout(
        context,
        module,
        builder,
        design,
        value,
        layout,
        None,
        index_sites,
        cache,
    )?;
    if meta.is_const() && meta.is_null() {
        return Some(());
    }
    // The elements as they are stored: read as a number, an unknown one is 0.
    let elements = process_value_in_layout(
        context,
        module,
        builder,
        design,
        value,
        layout,
        None,
        index_sites,
        cache,
    )?;
    let groups = meta.get_type().get_bit_width() / width;
    // One character for each code the bits can hold.
    let names = design.enum_syms.get(element)?;
    let symbols: String = (0..2u64 << groups)
        .map(|code| {
            let symbol = names.get(&code).map(|name| name.trim_matches('\''));
            symbol.and_then(|name| name.chars().next()).unwrap_or('?')
        })
        .collect();
    let mask = |codes: &std::collections::HashSet<u64>| {
        codes.iter().fold(0u64, |mask, code| mask | 1 << code)
    };
    let pointer = context.ptr_type(AddressSpace::default());
    let (i32, i64) = (context.i32_type(), context.i64_type());
    let name = "sx_runtime_format_elements";
    let runtime = module.get_function(name).unwrap_or_else(|| {
        let parameters = [
            pointer.into(),
            pointer.into(),
            i32.into(),
            i32.into(),
            pointer.into(),
            i64.into(),
            i64.into(),
        ];
        module.add_function(
            name,
            context.void_type().fn_type(&parameters, false),
            Some(Linkage::External),
        )
    });
    let arguments = [
        format_words(context, builder, elements, width)?.into(),
        format_words(context, builder, meta, groups * width)?.into(),
        i32.const_int(u64::from(width), false).into(),
        i32.const_int(u64::from(groups), false).into(),
        private_string(
            context,
            module,
            &format!("sx.process.format.symbols.{element}"),
            &symbols,
        )
        .into(),
        i64.const_int(mask(&encoding.unknown), false).into(),
        i64.const_int(mask(&encoding.high_impedance), false).into(),
    ];
    builder.build_call(runtime, &arguments, "").ok()?;
    Some(())
}

pub(super) fn emit_format_character<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    value: IntValue<'ctx>,
) -> Option<()> {
    let value = fit(builder, value, 32)?;
    let runtime = module
        .get_function("sx_runtime_format_char")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_format_char",
                context
                    .void_type()
                    .fn_type(&[context.i32_type().into()], false),
                Some(Linkage::External),
            )
        });
    builder.build_call(runtime, &[value.into()], "").ok()?;
    Some(())
}

/// Whether `value` formats a message of its own to be computed: a `format!`
/// in it or in anything it reads.
fn builds_format(design: &Design, value: ProcessValueId) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![value];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = design.process_ir.values.get(id.0 as usize) else {
            continue;
        };
        // `StringFrom` formats its fixed text into the buffer too.
        if matches!(
            node.kind,
            ProcessValueKind::Format { .. }
                | ProcessValueKind::HostCall {
                    operation: ProcessHostValueOp::StringFrom,
                    ..
                }
        ) {
            return true;
        }
        crate::ir::process::for_each_process_value_dependency(&node.kind, |operand| {
            pending.push(operand)
        });
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_process_format<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    block: siox::ir::ProcessBlockId,
    instruction: usize,
    format: &[ProcessFormatPart],
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<PointerValue<'ctx>> {
    let pointer = context.ptr_type(AddressSpace::default());
    // A `format!` among the parts formats into the same runtime buffer:
    // evaluated inside this message it reset what was already written
    // (`print!("[{}]", format!(..))` lost its `[`). Evaluate those first;
    // the message then reads them from the cache. A later one's guarded
    // effect clears the cache, so each is put back: all dominate the message.
    // What can fail or has an effect before one stays before it.
    let mut built = Vec::new();
    let formats = |part: &ProcessFormatPart| matches!(part, ProcessFormatPart::Value { value, .. } if builds_format(design, *value));
    let last = format.iter().rposition(formats).map_or(0, |last| last + 1);
    for part in &format[..last] {
        if let ProcessFormatPart::Value { value, kind, .. } = part {
            let one =
                !matches!(kind, ProcessDisplayKind::String) || dynamic_string_value(design, *value);
            if formats(part) || one && cache.activity_sensitive[value.0 as usize] {
                let emitted = process_value(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    None,
                    index_sites,
                    cache,
                )?;
                built.push((cache.key(*value, None, None), emitted));
            }
        }
    }
    cache.emitted.extend(built);
    let begin = module
        .get_function("sx_runtime_format_begin")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_format_begin",
                context.void_type().fn_type(&[], false),
                Some(Linkage::External),
            )
        });
    builder.build_call(begin, &[], "").ok()?;
    let append_text = module
        .get_function("sx_runtime_format_text")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_format_text",
                context.void_type().fn_type(&[pointer.into()], false),
                Some(Linkage::External),
            )
        });
    let append_bytes = module
        .get_function("sx_runtime_format_bytes")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_format_bytes",
                context
                    .void_type()
                    .fn_type(&[pointer.into(), context.i64_type().into()], false),
                Some(Linkage::External),
            )
        });
    let runtime = |name: &str, parameters: &[inkwell::types::BasicMetadataTypeEnum<'ctx>]| {
        module.get_function(name).unwrap_or_else(|| {
            module.add_function(
                name,
                context.void_type().fn_type(parameters, false),
                Some(Linkage::External),
            )
        })
    };
    let i32 = context.i32_type();
    // Adjacent constant parts, text and constant strings, are one append:
    // the index of the first and their text.
    let mut pending: Option<(usize, String)> = None;
    let flush = |pending: &mut Option<(usize, String)>| -> Option<()> {
        let Some((first, text)) = pending.take().filter(|(_, text)| !text.is_empty()) else {
            return Some(());
        };
        let global = private_string(
            context,
            module,
            &format!(
                "sx.process.format.{}.{}.{}.{}",
                process.0, block.0, instruction, first
            ),
            &text,
        );
        // By length: a `\0` in the text is a character (#908).
        let length = context.i64_type().const_int(text.len() as u64, false);
        builder
            .build_call(append_bytes, &[global.into(), length.into()], "")
            .ok()?;
        Some(())
    };
    for (part_index, part) in format.iter().enumerate() {
        let text = match part {
            ProcessFormatPart::Text(text) => Some(text.as_str()),
            ProcessFormatPart::Value {
                value,
                kind: ProcessDisplayKind::String,
                ..
            } => process_string(design, *value),
            _ => None,
        };
        if let Some(text) = text {
            if let ProcessFormatPart::Value { value, .. } = part {
                debug::literal_value(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    None,
                    index_sites,
                    cache,
                )?;
            }
            pending
                .get_or_insert_with(|| (part_index, String::new()))
                .1
                .push_str(text);
            continue;
        }
        flush(&mut pending)?;
        match part {
            ProcessFormatPart::Open {
                fill,
                align,
                width,
                zero,
            } => {
                let open = runtime(
                    "sx_runtime_format_open",
                    &[i32.into(), i32.into(), i32.into(), i32.into()],
                );
                let align = match align {
                    siox::syntax::format::FormatAlign::Left => 0,
                    siox::syntax::format::FormatAlign::Center => 1,
                    siox::syntax::format::FormatAlign::Right => 2,
                };
                let arguments = [
                    u64::from(u32::from(*fill)),
                    align,
                    u64::from(*width),
                    u64::from(*zero),
                ]
                .map(|argument| i32.const_int(argument, false).into());
                builder.build_call(open, &arguments, "").ok()?;
                continue;
            }
            ProcessFormatPart::Close => {
                builder
                    .build_call(runtime("sx_runtime_format_close", &[]), &[], "")
                    .ok()?;
                continue;
            }
            ProcessFormatPart::Value { spec, kind, .. }
                if !spec.is_plain()
                    && matches!(
                        kind,
                        ProcessDisplayKind::Unsigned
                            | ProcessDisplayKind::Signed
                            | ProcessDisplayKind::Real
                    ) =>
            {
                // How the next number is written; the runtime resets it after.
                let notation = runtime(
                    "sx_runtime_format_notation",
                    &[i32.into(), i32.into(), i32.into()],
                );
                let form = match spec.kind {
                    siox::syntax::format::FormatKind::Display
                    | siox::syntax::format::FormatKind::Debug => 0,
                    siox::syntax::format::FormatKind::LowerExp => 1,
                    siox::syntax::format::FormatKind::UpperExp => 2,
                    siox::syntax::format::FormatKind::LowerHex => 3,
                    siox::syntax::format::FormatKind::UpperHex => 4,
                    siox::syntax::format::FormatKind::Binary => 5,
                    siox::syntax::format::FormatKind::Octal => 6,
                };
                let precision = spec.precision.map_or(-1i64, i64::from);
                let flags = u64::from(spec.plus)
                    | (u64::from(spec.alternate) << 1)
                    | (u64::from(spec.kind == siox::syntax::format::FormatKind::Debug) << 2);
                let arguments = [form, precision as u64, flags]
                    .map(|argument| i32.const_int(argument, true).into());
                builder.build_call(notation, &arguments, "").ok()?;
            }
            _ => {}
        }
        let ProcessFormatPart::Value { value, kind, .. } = part else {
            return None;
        };
        match kind {
            ProcessDisplayKind::Unsigned | ProcessDisplayKind::Signed => {
                emit_format_integer(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    matches!(kind, ProcessDisplayKind::Signed),
                    index_sites,
                    cache,
                )?;
            }
            ProcessDisplayKind::Real => {
                let value = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    64,
                    false,
                    None,
                    index_sites,
                    cache,
                )?;
                let runtime = module
                    .get_function("sx_runtime_format_real")
                    .unwrap_or_else(|| {
                        module.add_function(
                            "sx_runtime_format_real",
                            context
                                .void_type()
                                .fn_type(&[context.i64_type().into()], false),
                            Some(Linkage::External),
                        )
                    });
                builder.build_call(runtime, &[value.into()], "").ok()?;
            }
            ProcessDisplayKind::Character => {
                let value = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    32,
                    false,
                    None,
                    index_sites,
                    cache,
                )?;
                emit_format_character(context, module, builder, value)?;
            }
            ProcessDisplayKind::Enum(name) | ProcessDisplayKind::Symbol(name) => {
                let bare = matches!(kind, ProcessDisplayKind::Symbol(_));
                let value = process_value_at(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    64,
                    false,
                    None,
                    index_sites,
                    cache,
                )?;
                let fallback = private_string(
                    context,
                    module,
                    &format!(
                        "sx.process.format.enum.{}.{}.{}.{}.fallback",
                        process.0, block.0, instruction, part_index
                    ),
                    "?",
                );
                let mut selected = fallback;
                let mut symbols = design.enum_syms.get(name)?.iter().collect::<Vec<_>>();
                symbols.sort_by_key(|(discriminant, _)| **discriminant);
                for (symbol_index, (discriminant, symbol)) in symbols.into_iter().enumerate() {
                    let symbol = if bare {
                        symbol.trim_matches('\'')
                    } else {
                        symbol.as_str()
                    };
                    let symbol = private_string(
                        context,
                        module,
                        &format!(
                            "sx.process.format.enum.{}.{}.{}.{}.{}",
                            process.0, block.0, instruction, part_index, symbol_index
                        ),
                        symbol,
                    );
                    let matches = builder
                        .build_int_compare(
                            IntPredicate::EQ,
                            value,
                            context.i64_type().const_int(*discriminant, false),
                            "process.format.enum.matches",
                        )
                        .ok()?;
                    selected = builder
                        .build_select(matches, symbol, selected, "process.format.enum.symbol")
                        .ok()?
                        .into_pointer_value();
                }
                builder
                    .build_call(append_text, &[selected.into()], "")
                    .ok()?;
            }
            ProcessDisplayKind::String => {
                // A runtime string (`read<string>`, an element of `string[]`)
                // is its handle's UTF-8 text. Its unconstrained layout used
                // to read as an empty literal, printing nothing.
                if process_string(design, *value).is_none() && dynamic_string_value(design, *value)
                {
                    let handle = process_value_at(
                        context,
                        module,
                        builder,
                        design,
                        *value,
                        64,
                        false,
                        None,
                        index_sites,
                        cache,
                    )?;
                    // All its bytes, NULs included (#908).
                    let append = runtime("sx_runtime_format_string", &[context.i64_type().into()]);
                    builder.build_call(append, &[handle.into()], "").ok()?;
                    continue;
                }
                if process_empty_string(design, *value) {
                    continue;
                }
                let layout = process_value_layout(design, *value)?;
                let (element, length) = process_fixed_string_layout(layout)?;
                let element_width = layout_width(element)?;
                let aggregate = process_value_in_layout(
                    context,
                    module,
                    builder,
                    design,
                    *value,
                    layout,
                    None,
                    index_sites,
                    cache,
                )?;
                for position in 0..length {
                    let character = extract_region(
                        builder,
                        aggregate,
                        position.checked_mul(element_width)?,
                        element_width,
                    )?;
                    emit_format_character(context, module, builder, character)?;
                }
            }
        }
    }
    flush(&mut pending)?;
    let end = module
        .get_function("sx_runtime_format_end")
        .unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_format_end",
                pointer.fn_type(&[], false),
                Some(Linkage::External),
            )
        });
    match builder
        .build_call(end, &[], "process.format.message")
        .ok()?
        .try_as_basic_value()
    {
        inkwell::values::ValueKind::Basic(value) => Some(value.into_pointer_value()),
        _ => None,
    }
}

/// Give a runtime declaration the function attributes `names`, which its C
/// implementation must allow.
pub(super) fn add_function_attributes<'ctx>(
    context: &'ctx Context,
    function: FunctionValue<'ctx>,
    names: &[&str],
) {
    for name in names {
        let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
        debug_assert_ne!(kind, 0, "LLVM provides the `{name}` attribute");
        function.add_attribute(
            inkwell::attributes::AttributeLoc::Function,
            context.create_enum_attribute(kind, 0),
        );
    }
}

/// Weigh a conditional branch: almost always to its `then` target when
/// `then_likely`, else to its `else` target. LLVM lays out the other one
/// out of line.
pub(super) fn expect_taken<'ctx>(
    context: &'ctx Context,
    branch: inkwell::values::InstructionValue<'ctx>,
    then_likely: bool,
) -> Option<()> {
    let i32 = context.i32_type();
    let (then_weight, else_weight) = if then_likely { (2000, 1) } else { (1, 2000) };
    let weights = context.metadata_node(&[
        context.metadata_string("branch_weights").into(),
        i32.const_int(then_weight, false).into(),
        i32.const_int(else_weight, false).into(),
    ]);
    branch
        .set_metadata(weights, context.get_kind_id("prof"))
        .ok()
}

/// The text of `format` when every part is known at compile time: literal
/// text and constant strings, with no padding or number to render.
fn constant_format_text(design: &Design, format: &[ProcessFormatPart]) -> Option<String> {
    let mut text = String::new();
    for part in format {
        match part {
            ProcessFormatPart::Text(part) => text.push_str(part),
            ProcessFormatPart::Value {
                value,
                kind: ProcessDisplayKind::String,
                ..
            } => text.push_str(process_string(design, *value)?),
            _ => return None,
        }
    }
    Some(text)
}

/// A runtime instruction's message as a C string: one private constant when
/// every part is known, else formatted at run time.
#[allow(clippy::too_many_arguments)]
fn runtime_message<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    process: ProcessId,
    block: siox::ir::ProcessBlockId,
    instruction: usize,
    format: &[ProcessFormatPart],
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<PointerValue<'ctx>> {
    // The runtime knows the length of what it formats: a NUL does not end it.
    let text = constant_format_text(design, format).filter(|text| !text.contains('\0'));
    let Some(text) = text else {
        return emit_process_format(
            context,
            module,
            builder,
            design,
            process,
            block,
            instruction,
            format,
            index_sites,
            cache,
        );
    };
    for part in format {
        if let ProcessFormatPart::Value { value, .. } = part {
            debug::literal_value(
                context,
                module,
                builder,
                design,
                *value,
                None,
                index_sites,
                cache,
            )?;
        }
    }
    Some(private_string(
        context,
        module,
        &format!(
            "sx.process.runtime.message.{}.{}.{}",
            process.0, block.0, instruction
        ),
        &text,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_runtime_instruction<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    function: FunctionValue<'ctx>,
    failed_block: BasicBlock<'ctx>,
    design: &Design,
    process: ProcessId,
    block: siox::ir::ProcessBlockId,
    instruction: usize,
    operation: &ProcessRuntimeOp,
    arguments: &[ProcessValueId],
    format: &Option<Vec<ProcessFormatPart>>,
    span: siox::diag::Span,
    index_sites: &HashMap<IndexSite, u32>,
    cache: &mut ProcessValueCache<'ctx, '_>,
) -> Option<()> {
    if matches!(operation, ProcessRuntimeOp::Print) {
        let message = match format {
            Some(format) => runtime_message(
                context,
                module,
                builder,
                design,
                process,
                block,
                instruction,
                format,
                index_sites,
                cache,
            )?,
            None => {
                let [message] = arguments else { return None };
                debug::literal_value(
                    context,
                    module,
                    builder,
                    design,
                    *message,
                    None,
                    index_sites,
                    cache,
                )?;
                let message = process_string(design, *message)?;
                private_string(
                    context,
                    module,
                    &format!(
                        "sx.process.runtime.message.{}.{}.{}",
                        process.0, block.0, instruction
                    ),
                    message,
                )
            }
        };
        let runtime = module.get_function("sx_runtime_print").unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_print",
                context
                    .void_type()
                    .fn_type(&[context.ptr_type(AddressSpace::default()).into()], false),
                Some(Linkage::External),
            )
        });
        stop_on_failure(context, module, builder, design, cache)?;
        builder.build_call(runtime, &[message.into()], "").ok()?;
        return Some(());
    }

    if matches!(operation, ProcessRuntimeOp::Seed) {
        let [seed] = arguments else { return None };
        let seed = process_value_at(
            context,
            module,
            builder,
            design,
            *seed,
            64,
            false,
            None,
            index_sites,
            cache,
        )?;
        let runtime = module.get_function("sx_runtime_seed").unwrap_or_else(|| {
            module.add_function(
                "sx_runtime_seed",
                context
                    .void_type()
                    .fn_type(&[context.i64_type().into()], false),
                Some(Linkage::External),
            )
        });
        stop_on_failure(context, module, builder, design, cache)?;
        builder.build_call(runtime, &[seed.into()], "").ok()?;
        return Some(());
    }

    let condition = process_value(
        context,
        module,
        builder,
        design,
        *arguments.first()?,
        None,
        index_sites,
        cache,
    )
    .and_then(|value| as_condition(builder, value))?;
    let fallback = match operation {
        ProcessRuntimeOp::Assert => "assertion failed",
        ProcessRuntimeOp::Warn => "warning",
        ProcessRuntimeOp::Print | ProcessRuntimeOp::Seed | ProcessRuntimeOp::Call(_) => {
            return None;
        }
    };
    // A message given as a call stays a source call for the debugger,
    // evaluated where the check is, as before the report moved aside.
    let literal_message = arguments
        .get(1)
        .filter(|_| format.is_none())
        .filter(|id| process_string(design, **id).is_some());
    if let Some(message) = literal_message {
        debug::literal_value(
            context,
            module,
            builder,
            design,
            *message,
            None,
            index_sites,
            cache,
        )?;
    }
    // A condition that failed is no answer: nothing is reported on it.
    stop_on_failure(context, module, builder, design, cache)?;
    // A check that holds costs its compare and a branch. The report is
    // built only when it fails, on a cold path: an assert's never comes
    // back, so what follows has one predecessor and keeps what it knew.
    let report = context.append_basic_block(
        function,
        &format!("bb{}.runtime{}.report", block.0, instruction),
    );
    let continuation = context.append_basic_block(
        function,
        &format!("bb{}.runtime{}.continue", block.0, instruction),
    );
    let branch = builder
        .build_conditional_branch(condition, continuation, report)
        .ok()?;
    expect_taken(context, branch, true)?;
    builder.position_at_end(report);
    // What the report computes does not dominate the continuation.
    let dominating = cache.dominating_values();
    let checks = cache.checks();
    let message = match format {
        Some(format) => runtime_message(
            context,
            module,
            builder,
            design,
            process,
            block,
            instruction,
            format,
            index_sites,
            cache,
        )?,
        None => {
            let message = arguments
                .get(1)
                .and_then(|message| process_string(design, *message))
                .unwrap_or(fallback);
            private_string(
                context,
                module,
                &format!(
                    "sx.process.runtime.message.{}.{}.{}",
                    process.0, block.0, instruction
                ),
                message,
            )
        }
    };
    stop_on_failure(context, module, builder, design, cache)?;
    let i8 = context.i8_type();
    let i32 = context.i32_type();
    // The check failed: the runtime reports it.
    let [file, offset] = source_place(context, builder, design, span)?;
    let arguments = &[
        i8.const_zero().into(),
        message.into(),
        file.into(),
        offset.into(),
    ];
    let parameters = [
        i8.into(),
        context.ptr_type(AddressSpace::default()).into(),
        i32.into(),
        i32.into(),
    ];
    match operation {
        ProcessRuntimeOp::Assert => {
            // `sx_runtime_assert` of a failed check always reports failure.
            let runtime = module.get_function("sx_runtime_assert").unwrap_or_else(|| {
                let runtime = module.add_function(
                    "sx_runtime_assert",
                    i8.fn_type(&parameters, false),
                    Some(Linkage::External),
                );
                add_function_attributes(context, runtime, &["cold", "nounwind"]);
                runtime
            });
            builder.build_call(runtime, arguments, "").ok()?;
            if is_called(&design.process_ir.processes[process.0 as usize]) {
                stop_process(context, module, builder)?;
            }
            builder.build_unconditional_branch(failed_block).ok()?;
        }
        ProcessRuntimeOp::Warn => {
            let runtime = module.get_function("sx_runtime_warn").unwrap_or_else(|| {
                let runtime = module.add_function(
                    "sx_runtime_warn",
                    context.void_type().fn_type(&parameters, false),
                    Some(Linkage::External),
                );
                add_function_attributes(context, runtime, &["cold", "nounwind"]);
                runtime
            });
            builder.build_call(runtime, arguments, "").ok()?;
            builder.build_unconditional_branch(continuation).ok()?;
        }
        ProcessRuntimeOp::Print | ProcessRuntimeOp::Seed | ProcessRuntimeOp::Call(_) => {
            return None;
        }
    }
    cache.retain_dominating(&dominating);
    cache.restore_checks(checks);
    builder.position_at_end(continuation);
    Some(())
}
