//! Source-enum inspection of packed value/metadata planes; never raw codes.

use super::*;

pub(super) enum LogicSource {
    Signal(SignalId),
    State(String),
}

impl LogicSource {
    fn load<'ctx>(
        &self,
        context: &'ctx Context,
        module: &Module<'ctx>,
        builder: &Builder<'ctx>,
        design: &Design,
        width: u32,
    ) -> IntValue<'ctx> {
        match self {
            // Loaded whole where it lies, which is then a copy of its bytes.
            #[cfg(not(feature = "bitpack"))]
            Self::Signal(signal)
                if super::super::super::wide::in_memory(width)
                    && design.signal_width(*signal) == Some(width) =>
            {
                signal_whole(module, builder, *signal)
            }
            Self::Signal(signal) => signal_value(
                context,
                module,
                builder,
                design,
                &[*signal],
                ProcessSignalState::Current,
                width,
            ),
            Self::State(name) => state_value(context, module, builder, name, width),
        }
        .expect("declared inspection source")
    }
}

/// Elements above this many are copied in a loop.
const FEW_ELEMENTS: u32 = 32;

pub(super) struct LogicMirror<'ctx> {
    source: LogicSource,
    metadata: Option<LogicSource>,
    layout: SourceLayout,
    buffer: GlobalValue<'ctx>,
}

/// Whether the debugger shows `layout` by its symbols: a vector beside a
/// companion, or an array of vectors whose fields keep their codes.
pub(super) fn shows_logic(design: &Design, layout: &SourceLayout) -> bool {
    layout_has_packed_metadata(design, layout) || keeps_codes(design, layout)
}

/// Whether `layout` has an array of vectors that keeps its elements' codes in
/// their fields: shown by its symbols without a companion.
fn keeps_codes(design: &Design, layout: &SourceLayout) -> bool {
    match &layout.kind {
        LayoutKind::Packed {
            element: Some(_), ..
        } => composite_holds_codes(design, layout),
        LayoutKind::Array { element, .. } => keeps_codes(design, element),
        LayoutKind::Struct { fields, .. } => {
            (fields.iter()).any(|field| keeps_codes(design, &field.layout))
        }
        _ => false,
    }
}

/// Replace only packed enum leaves; keep struct fields, array labels and all
/// other scalar types. This layout belongs to debugger snapshots, not the IR.
pub(super) fn inspection_layout(design: &Design, layout: &SourceLayout) -> Option<SourceLayout> {
    // An array of vectors or structs shows its elements, as any array does.
    if layout.composite_element().is_some() {
        return inspection_layout(design, &layout.spread());
    }
    let mut result = layout.clone();
    match &mut result.kind {
        LayoutKind::Packed {
            width,
            element_enum: Some(name),
            range,
            ..
        } if design.logic_encodings.contains_key(name) && shared_elements(layout).is_none() => {
            let elements = LayoutKind::Array {
                range: Some(range.unwrap_or(siox::ir::LayoutRange {
                    left: 0,
                    right: i64::from(width.checked_sub(1)?),
                })),
                element: Box::new(SourceLayout {
                    span: layout.span,
                    kind: LayoutKind::Scalar {
                        width: 8, // A byte for each element's code.
                        domain: ScalarDomain::Enum(name.clone()),
                        nominal: Some(name.clone()),
                        owner: None,
                        value_range: None,
                    },
                }),
            };
            result.kind = if range.is_some() {
                elements
            } else {
                // No source labels are known. Explicitly distinguish physical
                // LSB-first positions from a fabricated source index range.
                LayoutKind::Struct {
                    name: format!("{name} bit positions"),
                    view: None,
                    owner: None,
                    overlay: false,
                    fields: vec![siox::ir::LayoutField {
                        name: "bits".into(),
                        direction: None,
                        layout: SourceLayout {
                            span: layout.span,
                            kind: elements,
                        },
                    }],
                }
            };
        }
        LayoutKind::Struct { fields, .. } => {
            for field in fields {
                field.layout = inspection_layout(design, &field.layout)?;
            }
        }
        LayoutKind::Array { element, .. } => {
            **element = inspection_layout(design, element)?;
        }
        _ => {}
    }
    Some(result)
}

/// `layout` with every span set to one placeholder, for keying what
/// depends on its shape only.
fn layout_shape(layout: &SourceLayout) -> SourceLayout {
    let mut shape = layout.clone();
    fn erase(layout: &mut SourceLayout) {
        layout.span = Span::new(siox::diag::FileId(0), 0..0);
        match &mut layout.kind {
            LayoutKind::Struct { fields, .. } => {
                for field in fields {
                    erase(&mut field.layout);
                }
            }
            LayoutKind::Array { element, .. } => erase(element),
            _ => {}
        }
    }
    erase(&mut shape);
    shape
}

impl<'ctx> DebugInfo<'ctx, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn logic_global(
        &self,
        module: &Module<'ctx>,
        design: &Design,
        layout: &SourceLayout,
        scope: DIScope<'ctx>,
        name: &str,
        span: Span,
        source: LogicSource,
        metadata: Option<LogicSource>,
    ) {
        if !shows_logic(design, layout) {
            return;
        }
        let Some(view) = inspection_layout(design, layout) else {
            return;
        };
        let Some(ty) = self.ty(design, &view, true) else {
            return;
        };
        let bytes =
            u32::try_from(inspection_bits(&view).unwrap() / 8).expect("validated inspection width");
        let buffer_name = format!("sx.logic.debug.{}", self.logic_mirrors.borrow().len());
        let buffer = self.inspection_buffer(module, &buffer_name, bytes);
        self.logic_mirrors.borrow_mut().push(LogicMirror {
            source,
            metadata,
            layout: layout.clone(),
            buffer,
        });
        let info = self.builder.create_global_variable_expression(
            scope,
            &format!("{name}$logic"),
            "",
            self.file(span.file),
            self.sources.line_col(span.file, span.start).0,
            ty,
            true,
            None,
            None,
            0,
        );
        self.attach_global(module, &buffer_name, info);
    }

    pub(super) fn refresh_logic(
        &self,
        module: &Module<'ctx>,
        design: &Design,
        builder: &Builder<'ctx>,
    ) {
        for mirror in self.logic_mirrors.borrow().iter() {
            let width = mirror.layout.packed_width().unwrap();
            let value = mirror
                .source
                .load(self.context, module, builder, design, width);
            let metadata = mirror.metadata.as_ref().map(|source| {
                source.load(
                    self.context,
                    module,
                    builder,
                    design,
                    companion_width(width).unwrap(),
                )
            });
            self.copy_logic_fields(
                builder,
                design,
                mirror.buffer,
                value,
                metadata,
                &mirror.layout,
            );
        }
    }

    /// Copy `value`'s elements into `buffer` as their discriminants, through
    /// one function per layout. Unrolled at every inspection point, a
    /// 32-element local copied at each of 1800 statements made 57,600 inline
    /// element conversions in one testbench (`float_sqrt_test`).
    pub(super) fn copy_logic_fields(
        &self,
        builder: &Builder<'ctx>,
        design: &Design,
        buffer: GlobalValue<'ctx>,
        value: IntValue<'ctx>,
        metadata: Option<IntValue<'ctx>>,
        layout: &SourceLayout,
    ) {
        let buffer = buffer.as_pointer_value();
        let called = self.call_logic_copier(builder, design, buffer, value, metadata, layout);
        if called.is_none() {
            self.emit_logic_fields(
                builder, design, buffer, value, metadata, layout, &mut 0, &mut 0,
            );
        }
    }

    /// Call the function that copies the elements of `layout`, and say how
    /// many bytes it writes.
    fn call_logic_copier(
        &self,
        builder: &Builder<'ctx>,
        design: &Design,
        buffer: PointerValue<'ctx>,
        value: IntValue<'ctx>,
        metadata: Option<IntValue<'ctx>>,
        layout: &SourceLayout,
    ) -> Option<u32> {
        let (copy, bytes) = self.logic_copier(builder, design, value, metadata, layout)?;
        let mut arguments: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = vec![buffer.into()];
        for value in [Some(value), metadata].into_iter().flatten() {
            // A wide one is given by its address (`llvm::wide`).
            let ty = value.get_type();
            if !super::super::super::wide::in_memory(ty.get_bit_width()) {
                arguments.push(value.into());
                continue;
            }
            let body = builder.get_insert_block()?.get_parent()?;
            let start = self.context.create_builder();
            let entry = body.get_first_basic_block()?;
            match entry.get_first_instruction() {
                Some(first) => start.position_before(&first),
                None => start.position_at_end(entry),
            }
            let slot = start.build_alloca(ty, "debug.wide").ok()?;
            builder.build_store(slot, value).ok()?;
            arguments.push(slot.into());
        }
        // The copy is inspection bookkeeping, off the line table: a located
        // call would become the first statement after the prologue, and a
        // breakpoint there would run before the copied values are published.
        let location = builder.get_current_debug_location();
        builder.unset_current_debug_location();
        builder.build_call(copy, &arguments, "").unwrap();
        if let Some(location) = location {
            builder.set_current_debug_location(location);
        }
        Some(bytes)
    }

    /// The function copying one layout's elements, made once per layout and
    /// value and metadata widths, and the bytes it writes.
    fn logic_copier(
        &self,
        builder: &Builder<'ctx>,
        design: &Design,
        value: IntValue<'ctx>,
        metadata: Option<IntValue<'ctx>>,
        layout: &SourceLayout,
    ) -> Option<(FunctionValue<'ctx>, u32)> {
        // Keyed by shape alone: the copy reads no span, and keying by the
        // declaring one made a byte-identical copier per declaration.
        let key = (
            layout_shape(layout),
            value.get_type().get_bit_width(),
            metadata.map(|metadata| metadata.get_type().get_bit_width()),
        );
        if let Some(copy) = self.logic_copiers.borrow().get(&key) {
            return Some(*copy);
        }
        let caller = builder.get_insert_block()?.get_parent()?;
        // SAFETY: the caller is a function of a live module, whose handle the
        // copy joins; nothing here takes ownership of that module.
        let module = unsafe { inkwell::llvm_sys::core::LLVMGetGlobalParent(caller.as_value_ref()) };
        let pointer = self.context.ptr_type(AddressSpace::default());
        let mut parameters: Vec<inkwell::types::BasicMetadataTypeEnum<'ctx>> = vec![pointer.into()];
        for value in [Some(value), metadata].into_iter().flatten() {
            let ty = value.get_type();
            parameters.push(
                match super::super::super::wide::in_memory(ty.get_bit_width()) {
                    true => pointer.into(),
                    false => ty.into(),
                },
            );
        }
        let ty = self.context.void_type().fn_type(&parameters, false);
        let name = std::ffi::CString::new(format!(
            "sx.debug.logic.copy.{}",
            self.logic_copiers.borrow().len()
        ))
        .ok()?;
        // SAFETY: `module` and `ty` are live; LLVM returns a new function.
        let copy = unsafe {
            FunctionValue::new(inkwell::llvm_sys::core::LLVMAddFunction(
                module,
                name.as_ptr(),
                inkwell::types::AsTypeRef::as_type_ref(&ty),
            ))
        }?;
        copy.set_linkage(inkwell::module::Linkage::Internal);
        // Unlocated calls are valid in a located function only when the
        // callee cannot be inlined into it.
        copy.add_attribute(
            inkwell::attributes::AttributeLoc::Function,
            self.context.create_enum_attribute(
                inkwell::attributes::Attribute::get_named_enum_kind_id("noinline"),
                0,
            ),
        );
        let body = self.context.create_builder();
        body.position_at_end(self.context.append_basic_block(copy, "entry"));
        // Named apart from the start: an element of it may need one of its own.
        let given = |at: u32, like: IntValue<'ctx>| match copy.get_nth_param(at)? {
            inkwell::values::BasicValueEnum::PointerValue(address) => {
                let held = body.build_load(like.get_type(), address, "debug.wide");
                Some(held.ok()?.into_int_value())
            }
            value => Some(value.into_int_value()),
        };
        let held = given(1, value)?;
        let held_metadata = match metadata {
            Some(metadata) => Some(given(2, metadata)?),
            None => None,
        };
        let mut bytes = 0;
        self.emit_logic_fields(
            &body,
            design,
            copy.get_nth_param(0)?.into_pointer_value(),
            held,
            held_metadata,
            layout,
            &mut 0,
            &mut bytes,
        );
        body.build_return(None).ok()?;
        self.logic_copiers.borrow_mut().insert(key, (copy, bytes));
        Some((copy, bytes))
    }

    /// Copy `count` elements of `value`, which is read from memory: the first
    /// from its bit `low` on, each next a field lower and `stride` bytes on in
    /// `buffer`, from `byte` on.
    fn copy_elements(
        &self,
        builder: &Builder<'ctx>,
        design: &Design,
        buffer: PointerValue<'ctx>,
        value: IntValue<'ctx>,
        element: &SourceLayout,
        (byte, (low, count, field, stride)): (u32, (u32, u32, u32, u32)),
    ) -> Option<()> {
        // What it was read from has not changed: a copier writes `buffer`.
        let load = (value.as_instruction())
            .filter(|load| load.get_opcode() == inkwell::values::InstructionOpcode::Load)?;
        let from = load.get_operand(0)?.value()?.into_pointer_value();
        if !(low.is_multiple_of(8) && field.is_multiple_of(8) && cfg!(target_endian = "little")) {
            return None;
        }
        let (i8, i64) = (self.context.i8_type(), self.context.i64_type());
        let constant = |number: u32| i64.const_int(u64::from(number), false);
        let before = builder.get_insert_block()?;
        let function = before.get_parent()?;
        let each = self.context.append_basic_block(function, "elements");
        let after = self.context.append_basic_block(function, "elements.done");
        builder.build_unconditional_branch(each).ok()?;
        builder.position_at_end(each);
        let phi = builder.build_phi(i64, "element").ok()?;
        let at = phi.as_basic_value().into_int_value();
        let place = |base, start: IntValue<'ctx>, step: u32, down: bool| {
            let steps = builder.build_int_mul(at, constant(step), "step").ok()?;
            let offset = match down {
                true => builder.build_int_sub(start, steps, "offset"),
                false => builder.build_int_add(start, steps, "offset"),
            }
            .ok()?;
            // SAFETY: both have the bytes of every element.
            unsafe { builder.build_in_bounds_gep(i8, base, &[offset], "debug.element") }.ok()
        };
        let stored = place(from, constant(low / 8), field / 8, true)?;
        let ty = (self.context)
            .custom_width_int_type(std::num::NonZeroU32::new(field)?)
            .ok()?;
        let stored = builder
            .build_load(ty, stored, "debug.stored")
            .ok()?
            .into_int_value();
        stored.as_instruction()?.set_alignment(1).ok()?;
        let (value, metadata) = element_from_stored(builder, design, element, stored)?;
        let to = place(buffer, constant(byte), stride, false)?;
        self.call_logic_copier(builder, design, to, value, metadata, element)?;
        let next = builder
            .build_int_add(at, constant(1), "element.next")
            .ok()?;
        phi.add_incoming(&[
            (&i64.const_zero(), before),
            (&next, builder.get_insert_block()?),
        ]);
        let more = builder
            .build_int_compare(inkwell::IntPredicate::ULT, next, constant(count), "more")
            .ok()?;
        builder.build_conditional_branch(more, each, after).ok()?;
        builder.position_at_end(after);
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_logic_fields(
        &self,
        builder: &Builder<'ctx>,
        design: &Design,
        buffer: PointerValue<'ctx>,
        value: IntValue<'ctx>,
        metadata: Option<IntValue<'ctx>>,
        layout: &SourceLayout,
        logical: &mut u32,
        byte: &mut u32,
    ) {
        if let Some((elements, element)) =
            shared_elements(layout).filter(|_| layout.composite_element().is_some())
        {
            // An array of vectors or structs: each element's value and codes
            // are in its field.
            let element = layout.composite_element().unwrap_or(&element);
            // One by one, or the rest of many of them in a loop.
            let many = elements.count() > FEW_ELEMENTS && !elements.reversed();
            let start = *byte;
            for position in elements.positions() {
                if many && *byte != start {
                    let first = *logical + (elements.count() - 2) * elements.field;
                    let stride = *byte - start;
                    let rest = (first, elements.count() - 1, elements.field, stride);
                    let copied =
                        self.copy_elements(builder, design, buffer, value, element, (*byte, rest));
                    if copied.is_some() {
                        *byte = start + stride * elements.count();
                        break;
                    }
                }
                let (_, low) = ElementSpan::one(position, elements.field).bits();
                let stored =
                    extract_region(builder, value, *logical + low, elements.field).unwrap();
                let (value, metadata) =
                    element_from_stored(builder, design, element, stored).unwrap();
                // SAFETY: the buffer has the bytes of every element.
                let buffer = unsafe {
                    builder.build_in_bounds_gep(
                        self.context.i8_type(),
                        buffer,
                        &[self.context.i64_type().const_int(u64::from(*byte), false)],
                        "debug.element",
                    )
                }
                .unwrap();
                *byte += self
                    .call_logic_copier(builder, design, buffer, value, metadata, element)
                    .expect("code is written in a function");
            }
            *logical += elements.width();
            return;
        }
        match &layout.kind {
            LayoutKind::Packed { width, range, .. }
                if shared_elements(layout).is_none()
                    && packed_logic_layout(design, layout).is_some() =>
            {
                let (_, encoding) = packed_logic_layout(design, layout).unwrap();
                for ordinal in 0..*width {
                    let position = if let Some(range) = range {
                        let label = if range.ascending() {
                            range.left + i64::from(ordinal)
                        } else {
                            range.left - i64::from(ordinal)
                        };
                        packed_label_position(*range, label).unwrap()
                    } else {
                        ordinal
                    };
                    let position = *logical + position;
                    let bit = extract_region(builder, value, position, 1).unwrap();
                    let meta = metadata
                        .map(|value| extract_companion(builder, value, position, 1).unwrap());
                    let discriminant =
                        packed_discriminant(self.context, builder, encoding, bit, meta, 8).unwrap();
                    let pointer = unsafe {
                        builder
                            .build_in_bounds_gep(
                                self.context.i8_type(),
                                buffer,
                                &[self.context.i64_type().const_int(u64::from(*byte), false)],
                                "debug.logic.element",
                            )
                            .unwrap()
                    };
                    builder
                        .build_store(pointer, discriminant)
                        .unwrap()
                        .set_alignment(1)
                        .unwrap();
                    *byte += 1;
                }
                *logical += width;
            }
            LayoutKind::Struct { fields, .. } => {
                each_field(fields, layout.is_overlay(), logical, |field, logical| {
                    self.emit_logic_fields(
                        builder, design, buffer, value, metadata, field, logical, byte,
                    );
                });
            }
            LayoutKind::Array {
                range: Some(range),
                element,
            } => {
                for _ in 0..range.len().unwrap() {
                    self.emit_logic_fields(
                        builder, design, buffer, value, metadata, element, logical, byte,
                    );
                }
            }
            _ => self.copy_fields(builder, buffer, value, layout, logical, byte),
        }
    }
}
