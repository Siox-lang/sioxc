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
        let Some(copy) = self.logic_copier(builder, design, value, metadata, layout) else {
            return self.emit_logic_fields(
                builder,
                design,
                buffer.as_pointer_value(),
                value,
                metadata,
                layout,
                &mut 0,
                &mut 0,
            );
        };
        let mut arguments: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
            vec![buffer.as_pointer_value().into(), value.into()];
        if let Some(metadata) = metadata {
            arguments.push(metadata.into());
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
    }

    /// The function copying one layout's elements, made once per layout and
    /// value and metadata widths.
    fn logic_copier(
        &self,
        builder: &Builder<'ctx>,
        design: &Design,
        value: IntValue<'ctx>,
        metadata: Option<IntValue<'ctx>>,
        layout: &SourceLayout,
    ) -> Option<FunctionValue<'ctx>> {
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
        let mut parameters = vec![
            self.context.ptr_type(AddressSpace::default()).into(),
            value.get_type().into(),
        ];
        if let Some(metadata) = metadata {
            parameters.push(metadata.get_type().into());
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
        self.emit_logic_fields(
            &body,
            design,
            copy.get_nth_param(0)?.into_pointer_value(),
            copy.get_nth_param(1)?.into_int_value(),
            metadata
                .and_then(|_| copy.get_nth_param(2))
                .map(|metadata| metadata.into_int_value()),
            layout,
            &mut 0,
            &mut 0,
        );
        body.build_return(None).ok()?;
        self.logic_copiers.borrow_mut().insert(key, copy);
        Some(copy)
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
            for position in elements.positions() {
                let (_, low) = ElementSpan::one(position, elements.field).bits();
                let stored =
                    extract_region(builder, value, *logical + low, elements.field).unwrap();
                let (value, metadata) =
                    element_from_stored(builder, design, element, stored).unwrap();
                self.emit_logic_fields(
                    builder, design, buffer, value, metadata, element, &mut 0, byte,
                );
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
            LayoutKind::Struct {
                fields,
                overlay: true,
                ..
            } => {
                let shared = *logical + fields[0].layout.packed_width().unwrap();
                for (index, field) in fields.iter().enumerate() {
                    let mut at = if index == 0 { *logical } else { shared };
                    self.emit_logic_fields(
                        builder,
                        design,
                        buffer,
                        value,
                        metadata,
                        &field.layout,
                        &mut at,
                        byte,
                    );
                }
                *logical += layout.packed_width().unwrap();
            }
            LayoutKind::Struct { fields, .. } => {
                for field in fields {
                    self.emit_logic_fields(
                        builder,
                        design,
                        buffer,
                        value,
                        metadata,
                        &field.layout,
                        logical,
                        byte,
                    );
                }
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
