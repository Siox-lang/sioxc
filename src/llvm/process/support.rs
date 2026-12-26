//! Fail-closed support checks for values and runtime instructions.

use super::*;

/// Immutable arena facts shared by support preflight and every emitted CFG.
pub(super) struct ProcessValueSupport {
    pub(super) values: Vec<bool>,
    pub(super) meta_free: Vec<bool>,
}

impl std::ops::Deref for ProcessValueSupport {
    type Target = [bool];

    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

/// Assertions, warnings, and prints use a deliberately small fixed ABI.
/// Whether every part of a runtime message can be rendered from finalized
/// Process metadata (a `print!`'s, or a `format!` value's).
pub(super) fn format_parts_supported(
    design: &Design,
    parts: &[ProcessFormatPart],
    values: &[bool],
) -> bool {
    parts.iter().all(|part| match part {
        ProcessFormatPart::Text(_) | ProcessFormatPart::Open { .. } | ProcessFormatPart::Close => {
            true
        }
        ProcessFormatPart::Value {
            value,
            kind: ProcessDisplayKind::String,
            ..
        } => {
            process_string(design, *value).is_some()
                || dynamic_string_value(design, *value)
                    && values.get(value.0 as usize).copied().unwrap_or(false)
                || process_empty_string(design, *value)
                || values.get(value.0 as usize).copied().unwrap_or(false)
                    && process_value_layout(design, *value)
                        .and_then(process_fixed_string_layout)
                        .is_some()
        }
        ProcessFormatPart::Value { value, kind, .. } => {
            values.get(value.0 as usize).copied().unwrap_or(false)
                && design
                    .process_ir
                    .values
                    .get(value.0 as usize)
                    .and_then(|value| value.bit_width)
                    .is_some_and(|width| {
                        width > 0
                            && width <= super::super::emit::LLVM_MAX_INT_BITS
                            && match kind {
                                ProcessDisplayKind::Real => width == 64,
                                ProcessDisplayKind::Character => width <= 32,
                                ProcessDisplayKind::Enum(name)
                                | ProcessDisplayKind::Symbol(name) => {
                                    width <= 64 && design.enum_syms.contains_key(name)
                                }
                                ProcessDisplayKind::Unsigned | ProcessDisplayKind::Signed => true,
                                ProcessDisplayKind::String => false,
                            }
                    })
        }
    })
}

/// Accept formatting only when finalized Process metadata is sufficient to
/// render the value without consulting source syntax.
pub(super) fn runtime_instruction_supported(
    design: &Design,
    operation: &ProcessRuntimeOp,
    arguments: &[ProcessValueId],
    format: &Option<Vec<ProcessFormatPart>>,
    values: &[bool],
) -> bool {
    let format_supported =
        |parts: &[ProcessFormatPart]| format_parts_supported(design, parts, values);
    let condition = arguments
        .first()
        .and_then(|id| values.get(id.0 as usize))
        .copied()
        .unwrap_or(false);
    match operation {
        ProcessRuntimeOp::Assert | ProcessRuntimeOp::Warn => {
            condition
                && format.as_ref().map_or_else(
                    || {
                        arguments.len() <= 2
                            && arguments
                                .get(1)
                                .is_none_or(|message| process_string(design, *message).is_some())
                    },
                    |format| format_supported(format),
                )
        }
        ProcessRuntimeOp::Print => format.as_ref().map_or_else(
            || arguments.len() == 1 && process_string(design, arguments[0]).is_some(),
            |format| format_supported(format),
        ),
        ProcessRuntimeOp::Seed => {
            format.is_none()
                && arguments.len() == 1
                && arguments.first().is_some_and(|argument| {
                    values.get(argument.0 as usize).copied().unwrap_or(false)
                        && design
                            .process_ir
                            .values
                            .get(argument.0 as usize)
                            .and_then(|value| value.bit_width)
                            .is_some_and(|width| (1..=64).contains(&width))
                })
        }
        ProcessRuntimeOp::Call(_) => false,
    }
}

/// Emit externally visible `const char *const[]` test names. The logical
/// length is always `sx_test_count`; an empty design carries one null sentinel.
pub(super) fn test_name_table<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
) {
    let pointer = context.ptr_type(AddressSpace::default());
    let values = design
        .process_ir
        .tests
        .iter()
        .enumerate()
        .map(|(index, test)| {
            private_string(
                context,
                module,
                &format!("sx.test.name.{index}"),
                &test.qualified_name,
            )
        })
        .collect::<Vec<_>>();
    let fallback = [pointer.const_null()];
    let initializer = pointer.const_array(if values.is_empty() {
        &fallback
    } else {
        &values
    });
    let global = module.add_global(initializer.get_type(), None, "sx_test_names");
    global.set_initializer(&initializer);
    global.set_constant(true);
}

/// Emit `sx_source_directory`, what a relative path of a test's file is
/// relative to. An object without tests has none, and stays the same
/// wherever it is built.
pub(super) fn source_directory<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
) {
    let directory = match design.process_ir.tests.is_empty() {
        true => Default::default(),
        false => design.base_dir.to_string_lossy(),
    };
    public_string(context, module, "sx_source_directory", &directory);
}

/// Compute which arena nodes the direct scalar emitter can lower. Values are
/// dependency ordered, so this stays iterative and cannot overflow the Rust
/// stack on a large generated expression graph.
pub(super) fn process_value_supported_in_layout(
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    supported: &ProcessValueSupport,
) -> bool {
    InLayout {
        design,
        supported,
        seen: HashMap::new(),
    }
    .check(id, layout)
}

/// One question of [`process_value_supported_in_layout`], each value and
/// layout answered once: both sides of a `select` can lead to the same
/// value, and a loop's chain of them (`leading_zeros` of 64 bits) was walked
/// once per path through it, twice as often for each step.
struct InLayout<'a> {
    design: &'a Design,
    supported: &'a ProcessValueSupport,
    /// By the layout's address: the same layout is the same question.
    seen: HashMap<(ProcessValueId, *const SourceLayout), bool>,
}

impl InLayout<'_> {
    fn check(&mut self, id: ProcessValueId, layout: &SourceLayout) -> bool {
        let key = (id, std::ptr::from_ref(layout));
        if let Some(&known) = self.seen.get(&key) {
            return known;
        }
        let answer = self.answer(id, layout);
        self.seen.insert(key, answer);
        answer
    }

    fn answer(&mut self, id: ProcessValueId, layout: &SourceLayout) -> bool {
        let (design, supported) = (self.design, self.supported);
        // A place in another frame of the same shape converts element by
        // element.
        if let Some(own) = reframed_from(design, id, layout) {
            return self.check(id, own);
        }
        let Some(width) = process_value_width_in_layout(design, id, layout) else {
            return false;
        };
        if width > super::super::emit::LLVM_MAX_INT_BITS {
            return false;
        }
        let Some(value) = design.process_ir.values.get(id.0 as usize) else {
            return false;
        };
        let has = |id: ProcessValueId| supported.get(id.0 as usize).copied().unwrap_or(false);
        match &value.kind {
            ProcessValueKind::Default => true,
            ProcessValueKind::Storage(storage) => storage_state_width(design, *storage)
                .is_some_and(|storage_width| {
                    storage_width == width
                        || matches!(
                            layout.kind,
                            LayoutKind::Scalar { .. } | LayoutKind::Packed { .. }
                        ) && has(id)
                }),
            ProcessValueKind::StorageState {
                storage,
                state: ProcessSignalState::Old,
            } => storage_state_width(design, *storage) == Some(width),
            ProcessValueKind::StorageState {
                state: ProcessSignalState::Event,
                ..
            } => width == 1 && has(id),
            ProcessValueKind::StorageState { .. } => false,
            ProcessValueKind::Local { process, local } => local_width(design, *process, *local)
                .is_some_and(|local_width| {
                    local_width == width
                        || matches!(
                            layout.kind,
                            LayoutKind::Scalar { .. } | LayoutKind::Packed { .. }
                        ) && has(id)
                }),
            ProcessValueKind::Signal { signals, state } => {
                if matches!(state, ProcessSignalState::Event) {
                    width == 1 && !signals.is_empty()
                } else {
                    let stored_width = signal_group_width(design, signals, Some(layout));
                    stored_width == Some(width)
                        || signals.len() == 1
                            && stored_width.is_some()
                            && matches!(
                                layout.kind,
                                LayoutKind::Scalar { .. } | LayoutKind::Packed { .. }
                            )
                            && has(id)
                }
            }
            ProcessValueKind::Field { base, field } => {
                let Some(base_layout) = process_value_layout(design, *base) else {
                    return false;
                };
                field_slice(base_layout, field).is_some_and(|selected| {
                    if selected.width == width {
                        return self.check(*base, base_layout);
                    }
                    // A narrow constrained integer field widens by its own
                    // range, as a variable of it does.
                    number_scalar(layout) && number_scalar(selected.layout) && has(id)
                })
            }
            ProcessValueKind::Index { base, index } => {
                let Some(base_layout) = process_value_layout(design, *base) else {
                    return false;
                };
                if matches!(base_layout.kind, LayoutKind::Packed { .. }) {
                    // Scalar packed projections use the ordinary source enum
                    // decoder, not the array-layout slicing path below.
                    return has(id);
                }
                let selected = match process_constant_i64(design, *index) {
                    Some(index) => array_slice(base_layout, index),
                    None => match &base_layout.kind {
                        LayoutKind::Array { element, .. } => Some(LayoutSlice {
                            layout: element,
                            offset: 0,
                            width: layout_width(element).unwrap_or(0),
                        }),
                        _ => None,
                    },
                };
                has(*index)
                    && selected.is_some_and(|selected| {
                        selected.width == width
                        && self.check(*base, base_layout)
                        // A narrow constrained integer element widens by its
                        // own range, as a variable of it does.
                        || matches!(selected.layout.kind, LayoutKind::Scalar { .. })
                            && matches!(layout.kind, LayoutKind::Scalar { .. })
                            && has(id)
                    })
            }
            ProcessValueKind::String(text) => {
                if let LayoutKind::Packed {
                    width,
                    field,
                    element_enum: Some(element),
                    ..
                } = &layout.kind
                {
                    return u32::try_from(text.chars().count()).ok() == width.checked_div(*field)
                        && (*field > 1 || design.logic_encodings.contains_key(element))
                        && (text.chars())
                            .all(|character| character_code(design, element, character).is_some());
                }
                let LayoutKind::Array {
                    range: Some(range),
                    element,
                } = &layout.kind
                else {
                    return false;
                };
                range.len().and_then(|length| usize::try_from(length).ok())
                    == Some(text.chars().count())
                    && matches!(
                        element.kind,
                        LayoutKind::Scalar {
                            domain: siox::ir::ScalarDomain::Character,
                            ..
                        }
                    )
                    && layout_width(element).is_some()
            }
            ProcessValueKind::Construct { fields, spread, .. } => {
                let LayoutKind::Struct {
                    fields: layout_fields,
                    ..
                } = &layout.kind
                else {
                    return false;
                };
                if spread.is_some_and(|spread| !self.check(spread, layout)) {
                    return false;
                }
                let mut positional = 0usize;
                fields.iter().all(|field| {
                    let index = match &field.name {
                        Some(name) => layout_fields
                            .iter()
                            .position(|candidate| candidate.name == *name),
                        None => {
                            let index = positional;
                            positional = positional.saturating_add(1);
                            Some(index)
                        }
                    };
                    index
                        .and_then(|index| layout_fields.get(index))
                        .zip(field.value)
                        .is_some_and(|(field_layout, value)| {
                            self.check(value, &field_layout.layout)
                        })
                })
            }
            // Elements apart into an array of vectors or structs, each into its
            // field.
            ProcessValueKind::Array(elements) | ProcessValueKind::Concat(elements)
                if layout.composite_element().is_some() =>
            {
                composite_concat_supported(design, elements, layout, supported) == Some(true)
            }
            ProcessValueKind::Array(elements) => {
                let LayoutKind::Array {
                    range: Some(range),
                    element,
                } = &layout.kind
                else {
                    return false;
                };
                range.len().and_then(|len| usize::try_from(len).ok()) == Some(elements.len())
                    && elements
                        .iter()
                        .all(|element_value| self.check(*element_value, element))
            }
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => {
                has(*condition)
                    && self.check(*then_value, layout)
                    && self.check(*else_value, layout)
            }
            ProcessValueKind::RawResize { operand } => {
                has(*operand)
                    || process_value_layout(design, *operand)
                        .is_some_and(|source| self.check(*operand, source))
            }
            ProcessValueKind::InlineCall { operand, .. } => self.check(*operand, layout),
            ProcessValueKind::Match { scrutinee, arms } => {
                has(*scrutinee)
                    && !arms.is_empty()
                    && arms.iter().all(|arm| {
                        process_pattern_supported(&arm.pattern) && self.check(arm.value, layout)
                    })
            }
            _ => has(id),
        }
    }
}

pub(super) fn process_packed_meta_supported(
    design: &Design,
    id: ProcessValueId,
    layout: &SourceLayout,
    supported: &ProcessValueSupport,
) -> bool {
    let Some((width, _)) = packed_logic_layout(design, layout) else {
        return false;
    };
    let Some(value) = design.process_ir.values.get(id.0 as usize) else {
        return false;
    };
    if width == 1 && process_scalar_logic_encoding(design, id).is_some() {
        return supported.get(id.0 as usize).copied().unwrap_or(false);
    }
    if supported
        .meta_free
        .get(id.0 as usize)
        .copied()
        .unwrap_or(false)
    {
        return true;
    }
    if aggregate_metadata_projection(design, id) {
        return process_aggregate_projection_meta_supported(design, id, layout, supported);
    }
    if let Some((_, index, _, element, _)) = composite_index(design, id) {
        return layout_width(element) == Some(width)
            && supported.get(index.0 as usize).copied().unwrap_or(false);
    }
    match &value.kind {
        ProcessValueKind::Number(_)
        | ProcessValueKind::BitString { .. }
        | ProcessValueKind::Default => true,
        ProcessValueKind::String(text) => {
            let LayoutKind::Packed {
                element_enum: Some(element),
                ..
            } = &layout.kind
            else {
                return false;
            };
            u32::try_from(text.chars().count()).ok() == Some(width)
                && design.logic_encodings.contains_key(element)
                && (text.chars())
                    .all(|character| character_code(design, element, character).is_some())
        }
        ProcessValueKind::Storage(storage) => {
            storage_meta_width(design, *storage) == companion_width(width)
        }
        ProcessValueKind::StorageState {
            storage,
            state: ProcessSignalState::Old,
        } => storage_meta_width(design, *storage) == companion_width(width),
        ProcessValueKind::Local { process, local } => {
            local_meta_width(design, *process, *local) == companion_width(width)
        }
        ProcessValueKind::Signal { signals, state } => {
            !matches!(state, ProcessSignalState::Event)
                && signals.iter().try_fold(0u32, |total, signal| {
                    total.checked_add(design.signal_width(*signal)?)
                }) == Some(width)
        }
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Not,
            operand,
        } => process_packed_meta_supported(design, *operand, layout, supported),
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::Neg,
            operand,
        } => packed_arithmetic_operand_layout(design, layout, *operand).is_some_and(
            |operand_layout| {
                process_packed_meta_supported(design, *operand, &operand_layout, supported)
            },
        ),
        ProcessValueKind::Unary {
            operation:
                ProcessUnaryOp::RealToInteger
                | ProcessUnaryOp::IntegerToReal
                | ProcessUnaryOp::IntegerToNatural
                | ProcessUnaryOp::NaturalToInteger
                | ProcessUnaryOp::RealToNatural
                | ProcessUnaryOp::Fits { .. }
                | ProcessUnaryOp::WordToNumber { .. }
                | ProcessUnaryOp::NaturalToReal,
            ..
        } => false,
        ProcessValueKind::Binary {
            operation,
            left,
            right,
        } => match operation {
            // Each operand in its own layout: a narrower one zero-extends,
            // as in hardware (#322).
            ProcessBinaryOp::And
            | ProcessBinaryOp::Or
            | ProcessBinaryOp::Xor
            | ProcessBinaryOp::Resolve => {
                packed_arithmetic_operand_layout(design, layout, *left).is_some_and(|left_layout| {
                    process_packed_meta_supported(design, *left, &left_layout, supported)
                }) && packed_arithmetic_operand_layout(design, layout, *right).is_some_and(
                    |right_layout| {
                        process_packed_meta_supported(design, *right, &right_layout, supported)
                    },
                )
            }
            ProcessBinaryOp::Add
            | ProcessBinaryOp::Sub
            | ProcessBinaryOp::Mul
            | ProcessBinaryOp::Div
            | ProcessBinaryOp::Rem
            | ProcessBinaryOp::SignedAdd
            | ProcessBinaryOp::SignedSub
            | ProcessBinaryOp::SignedMul
            | ProcessBinaryOp::SignedDiv
            | ProcessBinaryOp::SignedRem => {
                packed_arithmetic_operand_layout(design, layout, *left).is_some_and(|left_layout| {
                    process_packed_meta_supported(design, *left, &left_layout, supported)
                }) && packed_arithmetic_operand_layout(design, layout, *right).is_some_and(
                    |right_layout| {
                        process_packed_meta_supported(design, *right, &right_layout, supported)
                    },
                )
            }
            ProcessBinaryOp::Shl | ProcessBinaryOp::Shr => {
                packed_shift_operand_layout(design, layout, (*left, *right)).is_some_and(
                    |left_layout| {
                        process_packed_meta_supported(design, *left, &left_layout, supported)
                    },
                ) && supported.get(right.0 as usize).copied().unwrap_or(false)
            }
            ProcessBinaryOp::ArithmeticShr => {
                packed_shift_operand_layout(design, layout, (*left, *right)).is_some_and(
                    |left_layout| {
                        process_packed_meta_supported(design, *left, &left_layout, supported)
                    },
                ) && (process_constant_i64(design, *right).is_some_and(|right| right >= 0)
                    || (process_constant_i64(design, *right).is_none()
                        && supported.get(right.0 as usize).copied().unwrap_or(false)))
            }
            _ => false,
        },
        ProcessValueKind::PackedSlice { base, .. } => process_value_layout(design, *base)
            .is_some_and(|base_layout| {
                process_packed_meta_supported(design, *base, base_layout, supported)
            }),
        ProcessValueKind::Index { base, index } if width == 1 => {
            supported.get(index.0 as usize).copied().unwrap_or(false)
                && process_value_layout(design, *base).is_some_and(|base_layout| {
                    packed_logic_layout(design, base_layout).is_some()
                        && process_packed_meta_supported(design, *base, base_layout, supported)
                })
        }
        ProcessValueKind::Select {
            condition,
            then_value,
            else_value,
        } => {
            supported
                .get(condition.0 as usize)
                .copied()
                .unwrap_or(false)
                && process_packed_meta_supported(design, *then_value, layout, supported)
                && process_packed_meta_supported(design, *else_value, layout, supported)
        }
        ProcessValueKind::Match { scrutinee, arms } => {
            supported
                .get(scrutinee.0 as usize)
                .copied()
                .unwrap_or(false)
                && !arms.is_empty()
                && arms.iter().all(|arm| {
                    process_pattern_supported(&arm.pattern)
                        && process_packed_meta_supported(design, arm.value, layout, supported)
                })
        }
        ProcessValueKind::Concat(parts) => {
            let LayoutKind::Packed {
                family,
                owner,
                signed,
                element_enum,
                element_owner,
                ..
            } = &layout.kind
            else {
                return false;
            };
            parts.iter().all(|part| {
                let Some(part_value) = design.process_ir.values.get(part.0 as usize) else {
                    return false;
                };
                let Some(part_width) = concat_part_width(design, *part, false) else {
                    return false;
                };
                let part_layout = SourceLayout {
                    span: part_value.span,
                    kind: LayoutKind::Packed {
                        width: part_width,
                        field: 1,
                        family: family.clone(),
                        owner: *owner,
                        signed: *signed,
                        range: Some(LayoutRange {
                            left: 0,
                            right: i64::from(part_width) - 1,
                        }),
                        element_enum: element_enum.clone(),
                        element: None,
                        element_owner: *element_owner,
                    },
                };
                process_packed_meta_supported(design, *part, &part_layout, supported)
            })
        }
        ProcessValueKind::RawResize { operand } | ProcessValueKind::InlineCall { operand, .. } => {
            packed_operand_layout(design, layout, *operand).is_some_and(|operand_layout| {
                process_packed_meta_supported(design, *operand, &operand_layout, supported)
            })
        }
        _ => false,
    }
}

pub(super) fn process_value_supported_for_target(
    design: &Design,
    target: ProcessValueId,
    assigned: ProcessValueId,
    supported: &ProcessValueSupport,
) -> bool {
    let value_supported = match process_value_layout(design, target) {
        Some(layout) => process_value_supported_in_layout(design, assigned, layout, supported),
        None => supported.get(assigned.0 as usize).copied().unwrap_or(false),
    };
    if !value_supported {
        return false;
    }
    let root = static_place(design, target)
        .map(|place| place.root)
        .or_else(|| dynamic_place(design, target).map(|place| place.root));
    let Some(root @ (StaticPlaceRoot::Local(_, _) | StaticPlaceRoot::Storage(_))) = root else {
        return true;
    };
    let Some(root_layout) = place_root_layout(design, root) else {
        return true;
    };
    let part = composite_index(design, target)
        .map(|(_, _, _, element, _)| element)
        .or_else(|| composite_part(design, target).map(|(_, part, _, _)| part));
    if let Some(element) = part {
        return !layout_has_packed_metadata(design, element)
            || process_value_meta_supported(design, assigned, element, supported);
    }
    if !layout_has_packed_metadata(design, root_layout) {
        return true;
    }
    if packed_bit_place_layout(design, target).is_some() {
        return design
            .process_ir
            .values
            .get(assigned.0 as usize)
            .and_then(|value| value.bit_width)
            .is_some_and(|width| width != 0 && width <= CODE_BITS);
    }
    process_value_layout(design, target)
        .is_some_and(|layout| process_value_meta_supported(design, assigned, layout, supported))
}

pub(super) fn supported_process_values(design: &Design) -> ProcessValueSupport {
    let mut supported = ProcessValueSupport {
        values: Vec::with_capacity(design.process_ir.values.len()),
        meta_free: meta_free_process_values(design),
    };
    let has = |supported: &[bool], id: ProcessValueId| {
        supported.get(id.0 as usize).copied().unwrap_or(false)
    };
    for (index, value) in design.process_ir.values.iter().enumerate() {
        let id = ProcessValueId(index as u32);
        let packed_width = value
            .bit_width
            .is_some_and(|width| width != 0 && width <= super::super::emit::LLVM_MAX_INT_BITS);
        let shape = match &value.kind {
            ProcessValueKind::Number(_)
            | ProcessValueKind::BitString { .. }
            | ProcessValueKind::Char(_)
            | ProcessValueKind::Default => true,
            ProcessValueKind::Signal { signals, state } => {
                !signals.is_empty()
                    && signals
                        .iter()
                        .all(|signal| design.signals.get(signal.0 as usize).is_some())
                    && if matches!(state, ProcessSignalState::Event) {
                        value.bit_width == Some(1)
                    } else {
                        let layout = process_value_layout(design, id);
                        let stored_width = signal_group_width(design, signals, layout);
                        stored_width == value.bit_width
                            || signals.len() == 1
                                && matches!(
                                    value.ty,
                                    Some(siox::types::Ty::Integer | siox::types::Ty::Natural)
                                )
                                && stored_width.is_some()
                    }
            }
            ProcessValueKind::BitSlice { base, high, low } => {
                has(&supported, *base)
                    && low <= high
                    && high
                        .checked_sub(*low)
                        .and_then(|width| width.checked_add(1))
                        == value.bit_width
            }
            ProcessValueKind::PackedSlice { base, left, right } => {
                has(&supported, *base)
                    && process_value_layout(design, *base)
                        .and_then(|layout| packed_span(layout, *left, *right))
                        .is_some_and(|span| value.bit_width == Some(span.width()))
            }
            ProcessValueKind::CheckedIndex { index, valid, .. } => {
                has(&supported, *index)
                    && has(&supported, *valid)
                    && value.bit_width
                        == design
                            .process_ir
                            .values
                            .get(index.0 as usize)
                            .and_then(|index| index.bit_width)
            }
            ProcessValueKind::TableLookup { table, index } => {
                has(&supported, *index)
                    && design.lookup_tables.get(table.0).is_some_and(|table| {
                        !table.values.is_empty()
                            && table.values.len() <= u32::MAX as usize
                            && (1..=64).contains(&table.element_width)
                    })
            }
            ProcessValueKind::Parameter { .. } => packed_width,
            ProcessValueKind::BodyCall {
                body, arguments, ..
            } => body_call_supported(design, *body, arguments, &supported),
            ProcessValueKind::ForeignCall {
                arguments,
                float_arguments,
                integer_arguments,
                pointer_arguments,
                ..
            } => {
                arguments.len() == float_arguments.len()
                    && arguments.len() == integer_arguments.len()
                    && arguments.iter().enumerate().all(|(index, argument)| {
                        // An aggregate is emitted in its own layout.
                        has(&supported, *argument)
                            || pointer_arguments.get(index).copied().unwrap_or(false)
                    })
            }
            // `format!`: its parts render as a print's would, into a handle.
            ProcessValueKind::Format { parts } => {
                value.bit_width == Some(64)
                    && format_parts_supported(design, parts, &supported.values)
            }
            ProcessValueKind::HostCall {
                operation,
                arguments,
            } => {
                let scalar = |argument: ProcessValueId| {
                    has(&supported, argument)
                        && design
                            .process_ir
                            .values
                            .get(argument.0 as usize)
                            .and_then(|argument| argument.bit_width)
                            .is_some_and(|width| (1..=64).contains(&width))
                };
                match (operation, arguments.as_slice()) {
                    (ProcessHostValueOp::Random | ProcessHostValueOp::Uniform, []) => true,
                    (ProcessHostValueOp::RandomRange, [left, right]) => {
                        scalar(*left) && scalar(*right)
                    }
                    (
                        ProcessHostValueOp::ReadUtf8
                        | ProcessHostValueOp::ReadUtf8Fixed
                        | ProcessHostValueOp::ReadBinary
                        | ProcessHostValueOp::FileExists,
                        [path],
                    )
                    | (ProcessHostValueOp::ReadBinary, [path, ..]) => {
                        process_string(design, *path).is_some()
                            || has(&supported, *path)
                                && (dynamic_string_value(design, *path)
                                    || process_value_layout(design, *path)
                                        .and_then(process_fixed_string_layout)
                                        .is_some())
                    }
                    (ProcessHostValueOp::ReadArray, [path, bytes, ..]) => {
                        scalar(*bytes)
                            && (process_string(design, *path).is_some()
                                || has(&supported, *path)
                                    && (dynamic_string_value(design, *path)
                                        || process_value_layout(design, *path)
                                            .and_then(process_fixed_string_layout)
                                            .is_some()))
                    }
                    (ProcessHostValueOp::StringLength, [handle]) => scalar(*handle),
                    (ProcessHostValueOp::StringFrom, [fixed]) => {
                        process_string(design, *fixed).is_some()
                            || has(&supported, *fixed)
                                && process_value_layout(design, *fixed)
                                    .and_then(process_fixed_string_layout)
                                    .is_some()
                    }
                    (ProcessHostValueOp::ArrayFrom, [fixed, count, element_width]) => {
                        scalar(*count)
                            && scalar(*element_width)
                            && has(&supported, *fixed)
                            && design
                                .process_ir
                                .values
                                .get(fixed.0 as usize)
                                .and_then(|fixed| fixed.bit_width)
                                .is_some()
                    }
                    (ProcessHostValueOp::ArrayCopy, [handle, depth]) => {
                        scalar(*handle) && scalar(*depth)
                    }
                    (ProcessHostValueOp::ArraySlice, [handle, left, right]) => {
                        scalar(*handle) && scalar(*left) && scalar(*right)
                    }
                    (
                        ProcessHostValueOp::ArrayWalk | ProcessHostValueOp::ArrayResize,
                        arguments,
                    ) => arguments.iter().all(|argument| scalar(*argument)),
                    (ProcessHostValueOp::ArrayText, [handle, kind, width, debug]) => {
                        scalar(*handle) && scalar(*kind) && scalar(*width) && scalar(*debug)
                    }
                    (ProcessHostValueOp::ReadSymbols, [path, alphabet, ..]) => {
                        process_string(design, *alphabet).is_some()
                            && (process_string(design, *path).is_some()
                                || has(&supported, *path)
                                    && (dynamic_string_value(design, *path)
                                        || process_value_layout(design, *path)
                                            .and_then(process_fixed_string_layout)
                                            .is_some()))
                    }
                    (ProcessHostValueOp::ArrayPush, [handle, pushed]) => {
                        scalar(*handle)
                            && has(&supported, *pushed)
                            && design
                                .process_ir
                                .values
                                .get(pushed.0 as usize)
                                .and_then(|pushed| pushed.bit_width)
                                .is_some()
                    }
                    (ProcessHostValueOp::ArrayStore, [handle, index, stored]) => {
                        scalar(*handle)
                            && scalar(*index)
                            && has(&supported, *stored)
                            && design
                                .process_ir
                                .values
                                .get(stored.0 as usize)
                                .and_then(|stored| stored.bit_width)
                                .is_some()
                    }
                    (ProcessHostValueOp::StringIndex, [handle, index]) => {
                        scalar(*handle) && scalar(*index)
                    }
                    (ProcessHostValueOp::FramePush, [saved]) => {
                        has(&supported, *saved)
                            && design
                                .process_ir
                                .values
                                .get(saved.0 as usize)
                                .and_then(|saved| saved.bit_width)
                                .is_some()
                    }
                    (ProcessHostValueOp::FramePop, []) => value.bit_width.is_some(),
                    (ProcessHostValueOp::FrameRestore, [place]) => matches!(
                        design
                            .process_ir
                            .values
                            .get(place.0 as usize)
                            .map(|place| &place.kind),
                        Some(ProcessValueKind::Local { .. })
                    ),
                    (ProcessHostValueOp::StringEqualsUtf8, [handle, literal]) => {
                        scalar(*handle) && process_string(design, *literal).is_some()
                    }
                    (ProcessHostValueOp::StringEquals, [left, right]) => {
                        scalar(*left) && scalar(*right)
                    }
                    _ => false,
                }
            }
            ProcessValueKind::Local { process, local } => {
                local_width(design, *process, *local).is_some() && value.bit_width.is_some()
            }
            ProcessValueKind::Storage(storage) => {
                storage_state_width(design, *storage).is_some()
                    && value.bit_width.is_some()
                    && design
                        .process_ir
                        .storages
                        .get(storage.0 as usize)
                        .is_some_and(|storage| {
                            storage_initialized_by_cfg(design, storage.id)
                                || storage.initializer.is_none_or(|initializer| {
                                    storage.layout.as_ref().map_or_else(
                                        || has(&supported, initializer),
                                        |layout| {
                                            if layout_width(layout).is_none() {
                                                has(&supported, initializer)
                                            } else {
                                                process_value_supported_in_layout(
                                                    design,
                                                    initializer,
                                                    layout,
                                                    &supported,
                                                ) && (!layout_has_packed_metadata(design, layout)
                                                    || process_value_meta_supported(
                                                        design,
                                                        initializer,
                                                        layout,
                                                        &supported,
                                                    ))
                                            }
                                        },
                                    )
                                })
                        })
            }
            ProcessValueKind::StorageState { storage, state } => match state {
                ProcessSignalState::Current => false,
                ProcessSignalState::Old => {
                    storage_state_width(design, *storage).is_some() && value.bit_width.is_some()
                }
                ProcessSignalState::Event => {
                    design.process_ir.storages.get(storage.0 as usize).is_some()
                        && value.bit_width == Some(1)
                }
            },
            ProcessValueKind::Unary { operand, .. }
            | ProcessValueKind::RawResize { operand }
            | ProcessValueKind::InlineCall { operand, .. } => has(&supported, *operand),
            ProcessValueKind::Binary {
                operation,
                left,
                right,
            } => {
                process_empty_string_comparison(design, operation, *left, *right).is_some()
                    || !matches!(operation, ProcessBinaryOp::Custom(_))
                        && has(&supported, *left)
                        && has(&supported, *right)
            }
            ProcessValueKind::Select {
                condition,
                then_value,
                else_value,
            } => {
                has(&supported, *condition)
                    && ((has(&supported, *then_value) && has(&supported, *else_value))
                        || process_value_layout(design, id).is_some_and(|layout| {
                            process_value_supported_in_layout(
                                design,
                                *then_value,
                                layout,
                                &supported,
                            ) && process_value_supported_in_layout(
                                design,
                                *else_value,
                                layout,
                                &supported,
                            )
                        }))
            }
            // An operand whose companion cannot be read compares as known
            // (the comparison's ordinary result), as it did before the rule.
            ProcessValueKind::MetaCompare {
                operands, inner, ..
            } => has(&supported, *inner) && !operands.is_empty(),
            ProcessValueKind::Match { scrutinee, arms } => {
                has(&supported, *scrutinee)
                    && !arms.is_empty()
                    && process_value_layout(design, id).map_or_else(
                        || {
                            arms.iter().all(|arm| {
                                process_pattern_supported(&arm.pattern)
                                    && has(&supported, arm.value)
                            })
                        },
                        |layout| {
                            arms.iter().all(|arm| {
                                process_pattern_supported(&arm.pattern)
                                    && process_value_supported_in_layout(
                                        design, arm.value, layout, &supported,
                                    )
                            })
                        },
                    )
            }
            ProcessValueKind::Attribute { base, attribute } => {
                process_layout_attribute(design, *base, attribute).is_some()
            }
            ProcessValueKind::Field { base, .. } => {
                has(&supported, *base) && process_value_layout(design, id).is_some()
            }
            ProcessValueKind::Index { base, index } => {
                if !has(&supported, *base) || !has(&supported, *index) {
                    false
                } else {
                    let selected = process_constant_i64(design, *index);
                    match process_value_layout(design, *base) {
                        Some(
                            layout @ SourceLayout {
                                kind: LayoutKind::Array { .. },
                                ..
                            },
                        ) => selected.map_or_else(
                            || {
                                matches!(
                                    &layout.kind,
                                    LayoutKind::Array { element, .. }
                                        if layout_width(element) == value.bit_width
                                )
                            },
                            |index| array_slice(layout, index).is_some(),
                        ),
                        Some(SourceLayout {
                            kind:
                                LayoutKind::Packed {
                                    field,
                                    range: Some(range),
                                    element_enum,
                                    ..
                                },
                            ..
                        }) => {
                            selected.is_none_or(|index| {
                                (range.left.min(range.right)..=range.left.max(range.right))
                                    .contains(&index)
                            }) && match element_enum {
                                Some(element)
                                    if *field == 1
                                        && design.logic_encodings.contains_key(element) =>
                                {
                                    value.bit_width.is_some_and(|width| width != 0)
                                        && process_value_layout(design, *base).is_some_and(
                                            |layout| {
                                                process_packed_meta_supported(
                                                    design, *base, layout, &supported,
                                                )
                                            },
                                        )
                                }
                                // The field is the element's own code, or an
                                // array's vector or struct.
                                _ => match process_value_layout(design, *base)
                                    .and_then(SourceLayout::composite_element)
                                {
                                    Some(element) => value.bit_width == layout_width(element),
                                    None => value.bit_width == Some(*field),
                                },
                            }
                        }
                        _ => false,
                    }
                }
            }
            ProcessValueKind::Construct { fields, spread, .. } => {
                process_value_layout(design, id).is_some()
                    && fields
                        .iter()
                        .all(|field| field.value.is_some_and(|value| has(&supported, value)))
                    && spread.is_none_or(|spread| has(&supported, spread))
            }
            ProcessValueKind::Array(elements) => {
                process_value_layout(design, id).is_some()
                    && elements.iter().all(|element| has(&supported, *element))
            }
            ProcessValueKind::Concat(parts)
                if process_value_layout(design, id)
                    .is_some_and(|layout| layout.composite_element().is_some()) =>
            {
                process_value_layout(design, id).and_then(|layout| {
                    composite_concat_supported(design, parts, layout, &supported)
                }) == Some(true)
            }
            ProcessValueKind::Concat(parts) => {
                let codes = concat_joins_codes(design, id);
                parts.iter().all(|part| has(&supported, *part))
                    && parts.iter().try_fold(0u32, |width, part| {
                        width.checked_add(concat_part_width(design, *part, codes)?)
                    }) == value.bit_width
            }
            ProcessValueKind::String(text) => {
                u32::try_from(text.chars().count())
                    .ok()
                    .and_then(|length| length.checked_mul(32))
                    .is_some_and(|width| width != 0 && value.bit_width == Some(width))
                    || value.bit_width.is_some_and(|width| {
                        super::values::text_vector_layout(design, id, width).is_some_and(|layout| {
                            process_value_supported_in_layout(design, id, layout, &supported)
                        })
                    })
            }
            ProcessValueKind::Suffixed { .. }
            | ProcessValueKind::Definition(_)
            | ProcessValueKind::Intrinsic(_)
            | ProcessValueKind::Associated { .. }
            | ProcessValueKind::Range { .. }
            | ProcessValueKind::Invalid => false,
            // One that is no call of a shared function.
            ProcessValueKind::Call { .. } => false,
            ProcessValueKind::SharedCall { arguments, .. } => {
                arguments.iter().all(|argument| has(&supported, *argument))
            }
        };
        supported.values.push(packed_width && shape);
    }
    supported
}

/// Call the LLVM intrinsic `name` (`llvm.sqrt.f64`) on f64 operands: the
/// built-in `real` functions of `core::intrinsics`.
pub(super) fn real_intrinsic<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    name: &str,
    operands: &[inkwell::values::FloatValue<'ctx>],
) -> Option<inkwell::values::FloatValue<'ctx>> {
    let float = context.f64_type();
    let function = module.get_function(name).unwrap_or_else(|| {
        let parameters = vec![float.into(); operands.len()];
        module.add_function(name, float.fn_type(&parameters, false), None)
    });
    let arguments = operands
        .iter()
        .map(|operand| (*operand).into())
        .collect::<Vec<inkwell::values::BasicMetadataValueEnum>>();
    let inkwell::values::ValueKind::Basic(result) = builder
        .build_call(function, &arguments, "pv.real.fn")
        .ok()?
        .try_as_basic_value()
    else {
        return None;
    };
    Some(result.into_float_value())
}
