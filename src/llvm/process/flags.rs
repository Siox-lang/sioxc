//! Change and dirty flags, and the emitted state helper functions.

use super::*;

pub(super) fn storage_changed_ptr<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    count: u32,
    storage: u32,
) -> PointerValue<'ctx> {
    storage_flag_ptr_at(
        context,
        module,
        builder,
        count,
        context.i32_type().const_int(u64::from(storage), false),
        "sx.process.storage.changed",
    )
}

/// Declare the list of what the last commit changed: signals by id, then
/// storages, which the runtime looks up in `sx_process_waiters`.
pub(in crate::llvm) fn declare_changes<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    sources: u32,
) {
    let word = context.i32_type();
    let list = word.array_type(sources.max(1));
    module
        .add_global(list, None, "sx_process_changes")
        .set_initializer(&list.const_zero());
    module
        .add_global(word, None, "sx_process_change_count")
        .set_initializer(&word.const_zero());
}

/// Add `source` to the changes of this commit if `changed`. The entry is
/// written either way, and only a change keeps it.
pub(in crate::llvm) fn record_change<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    source: u32,
    changed: IntValue<'ctx>,
) {
    let word = context.i32_type();
    let global = |name| {
        module
            .get_global(name)
            .expect("declared change list")
            .as_pointer_value()
    };
    let count_pointer = global("sx_process_change_count");
    let count = builder
        .build_load(word, count_pointer, "process.change.count")
        .unwrap()
        .into_int_value();
    let entry = unsafe {
        builder
            .build_in_bounds_gep(
                word,
                global("sx_process_changes"),
                &[count],
                "process.change",
            )
            .unwrap()
    };
    builder
        .build_store(entry, word.const_int(u64::from(source), false))
        .unwrap();
    let one = builder
        .build_int_z_extend(changed, word, "process.change.one")
        .unwrap();
    let count = builder
        .build_int_add(count, one, "process.change.next")
        .unwrap();
    builder.build_store(count_pointer, count).unwrap();
}

pub(super) fn storage_dirty_ptr<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    count: u32,
    storage: u32,
) -> PointerValue<'ctx> {
    storage_flag_ptr_at(
        context,
        module,
        builder,
        count,
        context.i32_type().const_int(u64::from(storage), false),
        "sx.process.storage.dirty",
    )
}

pub(super) fn storage_flag_ptr_at<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    count: u32,
    storage: IntValue<'ctx>,
    name: &str,
) -> PointerValue<'ctx> {
    let byte = context.i8_type();
    let table = byte.array_type(count.max(1));
    let global = module
        .get_global(name)
        .expect("process storage change table");
    unsafe {
        builder
            .build_in_bounds_gep(
                table,
                global.as_pointer_value(),
                &[context.i32_type().const_zero(), storage],
                "process.storage.changed.pointer",
            )
            .expect("valid storage change pointer")
    }
}

/// Fill the process-frame reset/commit helpers declared before the design ABI
/// and expose storage-change queries beside signal-change queries.
pub(super) fn emit_state_helpers<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    supported_values: &ProcessValueSupport,
    activity_values: &[bool],
) {
    let builder = context.create_builder();
    let byte = context.i8_type();
    let storage_count = u32::try_from(design.process_ir.storages.len())
        .expect("ProcessStorageId is a u32 ABI index");
    let index_sites = design
        .index_sites()
        .into_iter()
        .enumerate()
        .map(|(index, site)| (site, index as u32 + 1))
        .collect::<HashMap<_, _>>();
    let range_sites = design
        .range_sites()
        .into_iter()
        .enumerate()
        .map(|(index, span)| (span, index as u32 + 1))
        .collect::<HashMap<_, _>>();

    let reset = module
        .get_function("sx.process.reset")
        .expect("process reset declaration");
    builder.position_at_end(context.append_basic_block(reset, "entry"));
    let selected_root = reset
        .get_first_param()
        .expect("process reset has a selected root")
        .into_int_value();
    let all_roots = builder
        .build_int_compare(
            IntPredicate::EQ,
            selected_root,
            context.i32_type().const_all_ones(),
            "process.reset.all_roots",
        )
        .unwrap();
    for process in &design.process_ir.processes {
        for local in &process.locals {
            let Some(width) = local_width(design, process.id, local.id) else {
                continue;
            };
            let ty = context
                .custom_width_int_type(std::num::NonZeroU32::new(width).unwrap())
                .expect("validated local width");
            store_state(
                module,
                &builder,
                &local_state_name(process.id, local.id),
                width,
                ty.const_zero(),
            )
            .expect("declared process local state");
            if let Some(meta_width) = local_meta_width(design, process.id, local.id) {
                let meta_ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(meta_width).unwrap())
                    .expect("validated local metadata width");
                store_state(
                    module,
                    &builder,
                    &local_meta_name(process.id, local.id),
                    meta_width,
                    meta_ty.const_zero(),
                )
                .expect("declared process local metadata");
            }
        }
        for block in &process.blocks {
            let ProcessTerminator::For { iterable, .. } = &block.terminator else {
                continue;
            };
            let array = array_loop_shape(design, *iterable);
            let dynamic_string = dynamic_string_value(design, *iterable);
            if range_loop_bounds(design, *iterable).is_none() && array.is_none() && !dynamic_string
            {
                continue;
            }
            for (name, width) in [
                (loop_active_name(process.id, block.id), 1),
                (loop_cursor_name(process.id, block.id), 64),
                (loop_end_name(process.id, block.id), 64),
            ] {
                let ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(width).unwrap())
                    .expect("validated loop state width");
                store_state(module, &builder, &name, width, ty.const_zero())
                    .expect("declared process loop state");
            }
            if let Some(ArrayLoop { layout, .. }) = array {
                let width = layout_width(layout).expect("declared array loop state width");
                let ty = context
                    .custom_width_int_type(std::num::NonZeroU32::new(width).unwrap())
                    .expect("validated array loop state width");
                store_state(
                    module,
                    &builder,
                    &loop_iterable_name(process.id, block.id),
                    width,
                    ty.const_zero(),
                )
                .expect("declared process array-loop state");
                if let Some(width) = layout_meta_width(design, layout) {
                    let ty = context
                        .custom_width_int_type(std::num::NonZeroU32::new(width).unwrap())
                        .expect("validated array loop metadata width");
                    store_state(
                        module,
                        &builder,
                        &loop_iterable_meta_name(process.id, block.id),
                        width,
                        ty.const_zero(),
                    )
                    .expect("declared process array-loop metadata");
                }
            } else if dynamic_string {
                store_state(
                    module,
                    &builder,
                    &loop_iterable_name(process.id, block.id),
                    64,
                    context.i64_type().const_zero(),
                )
                .expect("declared process dynamic-string loop state");
            }
        }
    }
    let mut cache = ProcessValueCache::new(activity_values, &supported_values.meta_free);
    for storage in &design.process_ir.storages {
        builder
            .build_store(
                storage_changed_ptr(context, module, &builder, storage_count, storage.id.0),
                byte.const_zero(),
            )
            .unwrap();
        builder
            .build_store(
                storage_dirty_ptr(context, module, &builder, storage_count, storage.id.0),
                byte.const_zero(),
            )
            .unwrap();
        let Some(width) = storage_state_width(design, storage.id) else {
            continue;
        };
        let ty = context
            .custom_width_int_type(std::num::NonZeroU32::new(width).unwrap())
            .expect("validated storage width");
        let initialized = storage
            .initializer
            .filter(|_| !storage_initialized_by_cfg(design, storage.id))
            .filter(|initializer| {
                storage.layout.as_ref().map_or_else(
                    || {
                        supported_values
                            .get(initializer.0 as usize)
                            .copied()
                            .unwrap_or(false)
                    },
                    |layout| {
                        if layout_width(layout).is_none() {
                            supported_values
                                .get(initializer.0 as usize)
                                .copied()
                                .unwrap_or(false)
                        } else {
                            process_value_supported_in_layout(
                                design,
                                *initializer,
                                layout,
                                supported_values,
                            )
                        }
                    },
                )
            })
            .and_then(|initializer| {
                if let Some(layout) = storage.layout.as_ref() {
                    if layout_width(layout).is_some() {
                        process_value_in_layout(
                            context,
                            module,
                            &builder,
                            design,
                            initializer,
                            layout,
                            None,
                            &index_sites,
                            &mut cache,
                        )
                    } else {
                        process_value_at(
                            context,
                            module,
                            &builder,
                            design,
                            initializer,
                            width,
                            false,
                            None,
                            &index_sites,
                            &mut cache,
                        )
                    }
                } else {
                    process_value_at(
                        context,
                        module,
                        &builder,
                        design,
                        initializer,
                        width,
                        false,
                        None,
                        &index_sites,
                        &mut cache,
                    )
                }
            });
        if initialized.is_some()
            && storage
                .initializer
                .is_some_and(|initializer| initializer_can_raise_host_error(design, initializer))
        {
            let i32 = context.i32_type();
            let note = module
                .get_function("sx_runtime_note_location")
                .unwrap_or_else(|| {
                    module.add_function(
                        "sx_runtime_note_location",
                        context
                            .void_type()
                            .fn_type(&[i32.into(), i32.into()], false),
                        Some(Linkage::External),
                    )
                });
            builder
                .build_call(
                    note,
                    &[
                        i32.const_int(u64::from(storage.span.file.0), false).into(),
                        i32.const_int(u64::from(storage.span.start), false).into(),
                    ],
                    "",
                )
                .expect("valid runtime initializer location call");
        }
        let mut value = if let Some(initialized) = initialized {
            initialized
        } else if let Some(layout) = storage.layout.as_ref() {
            layout_default_value(context, &builder, design, layout)
                .unwrap_or_else(|| ty.const_zero())
        } else {
            ty.const_int(storage_default(design, storage.id), false)
        };
        let meta_width = storage_meta_width(design, storage.id);
        let mut metadata = meta_width.map(|meta_width| {
            storage
                .initializer
                .filter(|_| !storage_initialized_by_cfg(design, storage.id))
                .zip(storage.layout.as_ref())
                .and_then(|(initializer, layout)| {
                    process_value_meta_in_layout(
                        context,
                        module,
                        &builder,
                        design,
                        initializer,
                        layout,
                        None,
                        &index_sites,
                        &mut cache,
                    )
                })
                .unwrap_or_else(|| {
                    context
                        .custom_width_int_type(std::num::NonZeroU32::new(meta_width).unwrap())
                        .expect("validated storage metadata width")
                        .const_zero()
                })
        });
        // Pure output fields are observations, not reset-time drivers. Read
        // their already-reset DUT leaves into the packed storage object.
        let observes = |direction: &LayoutDirection| matches!(direction, LayoutDirection::Out);
        for (index, binding) in storage.bindings.iter().enumerate() {
            if !observes(&binding.direction)
                || observation_overwritten(design, storage, index, observes)
            {
                continue;
            }
            let (offset, binding_width) =
                storage_binding_slice(design, storage.id, &binding.projection)
                    .expect("validated storage binding");
            let signal_width = design
                .signal_width(binding.signal)
                .expect("validated observed signal width");
            let mut observed = signal_value(
                context,
                module,
                &builder,
                design,
                &[binding.signal],
                ProcessSignalState::Current,
                signal_width,
            )
            .expect("validated observed storage binding");
            if signal_width != binding_width {
                let source = signal_layout(design, &[binding.signal])
                    .expect("validated observed signal layout");
                let target = storage_binding_layout_slice(design, storage.id, &binding.projection)
                    .expect("validated observed storage layout")
                    .layout;
                observed = adapt_binding_value(context, &builder, design, source, target, observed)
                    .expect("validated observed logic conversion");
            }
            let active = overlay_active_predicate(
                context,
                module,
                &builder,
                design,
                storage,
                &binding.projection,
            );
            let updated = insert_region(&builder, value, observed, offset, binding_width)
                .expect("validated observed storage region");
            let updated = observe_stored_codes(
                context,
                module,
                &builder,
                design,
                storage.id,
                &binding.projection,
                binding.signal,
                updated,
            )
            .expect("validated observed storage codes");
            value = match active {
                Some(active) => builder
                    .build_select(active, updated, value, "overlay.obs")
                    .unwrap()
                    .into_int_value(),
                None => updated,
            };
            if let Some(meta) = metadata.as_mut() {
                let binding_meta_width =
                    companion_width(binding_width).expect("validated observed metadata width");
                let observed = design
                    .meta_of
                    .get(&binding.signal.0)
                    .copied()
                    .map(|companion| {
                        signal_value(
                            context,
                            module,
                            &builder,
                            design,
                            &[SignalId(companion)],
                            ProcessSignalState::Current,
                            binding_meta_width,
                        )
                        .expect("validated observed metadata binding")
                    })
                    .unwrap_or_else(|| {
                        context
                            .custom_width_int_type(
                                std::num::NonZeroU32::new(binding_meta_width).unwrap(),
                            )
                            .expect("validated observed metadata type")
                            .const_zero()
                    });
                let updated_meta = insert_companion(&builder, *meta, observed, offset)
                    .expect("validated observed metadata region");
                *meta = match active {
                    Some(active) => builder
                        .build_select(active, updated_meta, *meta, "overlay.obs.meta")
                        .unwrap()
                        .into_int_value(),
                    None => updated_meta,
                };
            }
        }
        store_state(
            module,
            &builder,
            &storage_state_name(storage.id),
            width,
            value,
        )
        .expect("declared process storage state");
        let snapshot = storage_snapshot(module, storage.id);
        if snapshot {
            store_state(
                module,
                &builder,
                &storage_old_name(storage.id),
                width,
                value,
            )
            .expect("declared process storage snapshot");
        }
        if let (Some(meta_width), Some(metadata)) = (meta_width, metadata) {
            store_state(
                module,
                &builder,
                &storage_meta_name(storage.id),
                meta_width,
                metadata,
            )
            .expect("declared process storage metadata");
            if snapshot {
                store_state(
                    module,
                    &builder,
                    &storage_meta_old_name(storage.id),
                    meta_width,
                    metadata,
                )
                .expect("declared process storage metadata snapshot");
            }
        }
        let drives = storage.bindings.iter().any(|binding| {
            matches!(
                binding.direction,
                LayoutDirection::In | LayoutDirection::InOut
            )
        });
        let next = drives.then(|| {
            let write =
                context.append_basic_block(reset, &format!("storage{}.bindings", storage.id.0));
            let next = context.append_basic_block(reset, &format!("storage{}.next", storage.id.0));
            let selected = builder
                .build_int_compare(
                    IntPredicate::EQ,
                    selected_root,
                    context
                        .i32_type()
                        .const_int(u64::from(storage.owner.0), false),
                    "process.reset.selected_root",
                )
                .unwrap();
            let enabled = builder
                .build_or(all_roots, selected, "process.reset.binding_enabled")
                .unwrap();
            builder
                .build_conditional_branch(enabled, write, next)
                .unwrap();
            builder.position_at_end(write);
            next
        });
        for binding in &storage.bindings {
            if !matches!(
                binding.direction,
                LayoutDirection::In | LayoutDirection::InOut
            ) {
                continue;
            }
            let (offset, binding_width) =
                storage_binding_slice(design, storage.id, &binding.projection)
                    .expect("validated storage binding");
            let mut staged = extract_region(&builder, value, offset, binding_width)
                .expect("validated writable storage region");
            let signal_width = design
                .signal_width(binding.signal)
                .expect("validated writable signal width");
            if signal_width != binding_width {
                let source = storage_binding_layout_slice(design, storage.id, &binding.projection)
                    .expect("validated writable storage layout")
                    .layout;
                let target = signal_layout(design, &[binding.signal])
                    .expect("validated writable signal layout");
                staged = adapt_binding_value(context, &builder, design, source, target, staged)
                    .expect("validated writable logic conversion");
            }
            // The commit checks a ranged signal against the value its write
            // latched; one staged here without it was checked as zero.
            if let Some(signal) = design
                .signals
                .get(binding.signal.0 as usize)
                .filter(|signal| signal.range.is_some())
            {
                let width = staged.get_type().get_bit_width().max(64);
                let checked = if signal.integer {
                    fit_signed(&builder, staged, width)
                } else {
                    fit(&builder, staged, width)
                }
                .expect("validated ranged binding value");
                latch_range_failure(
                    context,
                    module,
                    &builder,
                    design,
                    binding.signal,
                    checked,
                    storage.span,
                    &range_sites,
                )
                .expect("declared range stage helper");
            }
            stage_signal(module, &builder, binding.signal, staged)
                .expect("validated storage binding signal");
            drive_stored_codes(
                module,
                &builder,
                design,
                storage.id,
                &binding.projection,
                binding.signal,
                value,
            )
            .expect("validated storage binding codes");
            if let (Some(metadata), Some(companion)) =
                (metadata, design.meta_of.get(&binding.signal.0).copied())
            {
                let staged = extract_companion(&builder, metadata, offset, binding_width)
                    .expect("validated writable metadata region");
                stage_signal(module, &builder, SignalId(companion), staged)
                    .expect("validated storage metadata binding");
            }
        }
        if let Some(next) = next {
            builder.build_unconditional_branch(next).unwrap();
            builder.position_at_end(next);
        }
        cache.clear();
    }
    builder.build_return(None).unwrap();

    let commit = module
        .get_function("sx.process.commit.storage")
        .expect("process storage commit declaration");
    builder.position_at_end(context.append_basic_block(commit, "entry"));
    for storage in &design.process_ir.storages {
        let Some(width) = storage_state_width(design, storage.id) else {
            continue;
        };
        let mut current = state_value(
            context,
            module,
            &builder,
            &storage_state_name(storage.id),
            width,
        )
        .expect("declared storage state");
        let before_observation = current;
        let meta_width = storage_meta_width(design, storage.id);
        let mut meta_current = meta_width.map(|meta_width| {
            state_value(
                context,
                module,
                &builder,
                &storage_meta_name(storage.id),
                meta_width,
            )
            .expect("declared storage metadata")
        });
        let meta_before_observation = meta_current;
        let observes = |direction: &LayoutDirection| {
            matches!(direction, LayoutDirection::Out | LayoutDirection::InOut)
        };
        for (index, binding) in storage.bindings.iter().enumerate() {
            if !observes(&binding.direction)
                || observation_overwritten(design, storage, index, observes)
            {
                continue;
            }
            let (offset, binding_width) =
                storage_binding_slice(design, storage.id, &binding.projection)
                    .expect("validated storage binding");
            let signal_width = design
                .signal_width(binding.signal)
                .expect("validated observed signal width");
            let mut observed = signal_value(
                context,
                module,
                &builder,
                design,
                &[binding.signal],
                ProcessSignalState::Current,
                signal_width,
            )
            .expect("validated observed storage binding");
            if signal_width != binding_width {
                let source = signal_layout(design, &[binding.signal])
                    .expect("validated observed signal layout");
                let target = storage_binding_layout_slice(design, storage.id, &binding.projection)
                    .expect("validated observed storage layout")
                    .layout;
                observed = adapt_binding_value(context, &builder, design, source, target, observed)
                    .expect("validated observed logic conversion");
            }
            let active = overlay_active_predicate(
                context,
                module,
                &builder,
                design,
                storage,
                &binding.projection,
            );
            let updated = insert_region(&builder, current, observed, offset, binding_width)
                .expect("validated observed storage region");
            let updated = observe_stored_codes(
                context,
                module,
                &builder,
                design,
                storage.id,
                &binding.projection,
                binding.signal,
                updated,
            )
            .expect("validated observed storage codes");
            current = match active {
                Some(active) => builder
                    .build_select(active, updated, current, "overlay.obs")
                    .unwrap()
                    .into_int_value(),
                None => updated,
            };
            if let Some(metadata) = meta_current.as_mut() {
                let binding_meta_width =
                    companion_width(binding_width).expect("validated observed metadata width");
                let observed = design
                    .meta_of
                    .get(&binding.signal.0)
                    .copied()
                    .map(|companion| {
                        signal_value(
                            context,
                            module,
                            &builder,
                            design,
                            &[SignalId(companion)],
                            ProcessSignalState::Current,
                            binding_meta_width,
                        )
                        .expect("validated observed metadata binding")
                    })
                    .unwrap_or_else(|| {
                        context
                            .custom_width_int_type(
                                std::num::NonZeroU32::new(binding_meta_width).unwrap(),
                            )
                            .expect("validated observed metadata type")
                            .const_zero()
                    });
                let updated_meta = insert_companion(&builder, *metadata, observed, offset)
                    .expect("validated observed metadata region");
                *metadata = match active {
                    Some(active) => builder
                        .build_select(active, updated_meta, *metadata, "overlay.obs.meta")
                        .unwrap()
                        .into_int_value(),
                    None => updated_meta,
                };
            }
        }
        store_state(
            module,
            &builder,
            &storage_state_name(storage.id),
            width,
            current,
        )
        .expect("declared storage state");
        if let (Some(meta_width), Some(metadata)) = (meta_width, meta_current) {
            store_state(
                module,
                &builder,
                &storage_meta_name(storage.id),
                meta_width,
                metadata,
            )
            .expect("declared storage metadata");
        }
        // A storage nothing observes has no snapshot to compare.
        if !storage_snapshot(module, storage.id) {
            continue;
        }
        let previous = state_value(
            context,
            module,
            &builder,
            &storage_old_name(storage.id),
            width,
        )
        .expect("declared storage snapshot");
        let meta_previous = meta_width.map(|meta_width| {
            state_value(
                context,
                module,
                &builder,
                &storage_meta_old_name(storage.id),
                meta_width,
            )
            .expect("declared storage metadata snapshot")
        });
        let dirty_pointer =
            storage_dirty_ptr(context, module, &builder, storage_count, storage.id.0);
        let dirty = builder
            .build_load(byte, dirty_pointer, "process.storage.commit.dirty")
            .unwrap()
            .into_int_value();
        let was_written = builder
            .build_int_compare(
                IntPredicate::NE,
                dirty,
                byte.const_zero(),
                "process.storage.was.written",
            )
            .unwrap();
        let previous = builder
            .build_select(
                was_written,
                previous,
                before_observation,
                "process.storage.previous",
            )
            .unwrap()
            .into_int_value();
        store_state(
            module,
            &builder,
            &storage_old_name(storage.id),
            width,
            previous,
        )
        .expect("declared storage snapshot");
        let meta_previous = match (meta_width, meta_previous, meta_before_observation) {
            (Some(meta_width), Some(previous), Some(before_observation)) => {
                let previous = builder
                    .build_select(
                        was_written,
                        previous,
                        before_observation,
                        "process.storage.meta.previous",
                    )
                    .unwrap()
                    .into_int_value();
                store_state(
                    module,
                    &builder,
                    &storage_meta_old_name(storage.id),
                    meta_width,
                    previous,
                )
                .expect("declared storage metadata snapshot");
                Some(previous)
            }
            _ => None,
        };
        builder
            .build_store(dirty_pointer, byte.const_zero())
            .unwrap();
        let value_changed = builder
            .build_int_compare(
                IntPredicate::NE,
                previous,
                current,
                "process.storage.changed",
            )
            .unwrap();
        let changed = match (meta_previous, meta_current) {
            (Some(previous), Some(current)) => {
                let meta_changed = builder
                    .build_int_compare(
                        IntPredicate::NE,
                        previous,
                        current,
                        "process.storage.meta.changed",
                    )
                    .unwrap();
                builder
                    .build_or(
                        value_changed,
                        meta_changed,
                        "process.storage.changed.any_plane",
                    )
                    .unwrap()
            }
            _ => value_changed,
        };
        builder
            .build_store(
                storage_changed_ptr(context, module, &builder, storage_count, storage.id.0),
                builder
                    .build_int_z_extend(changed, byte, "process.storage.changed.byte")
                    .unwrap(),
            )
            .unwrap();
        let source = design.signals.len() as u32 + storage.id.0;
        record_change(context, module, &builder, source, changed);
    }
    builder.build_return(None).unwrap();
}

/// Which storages, by id, have a change that something can observe: a
/// `::old` or `::event` reader, a process sensitive to the storage, or a
/// condition `await` in a process that reads it, which the commit's change
/// wakes to test again. Only these keep a snapshot (`.old`) of the value
/// before the first write of a delta and a changed flag; a write to any
/// other storage is a store, and the commit does not compare it.
pub(in crate::llvm) fn observed_storages(design: &Design) -> Vec<bool> {
    let ir = &design.process_ir;
    let mut observed = vec![false; ir.storages.len()];
    let mut mark = |storage: ProcessStorageId| {
        if let Some(slot) = observed.get_mut(storage.0 as usize) {
            *slot = true;
        }
    };
    for value in &ir.values {
        if let ProcessValueKind::StorageState { storage, .. } = value.kind {
            mark(storage);
        }
    }
    for process in &ir.processes {
        if let ProcessActivation::Reactive { sensitivity } = &process.activation {
            for item in sensitivity {
                if let ProcessSensitivity::Storage(storage) = item {
                    mark(*storage);
                }
            }
        }
        let waits = process.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                ProcessTerminator::Suspend {
                    operation: siox::ir::ProcessSuspendOp::AwaitCondition
                        | siox::ir::ProcessSuspendOp::AwaitConditionFor { .. },
                    ..
                }
            )
        });
        if !waits {
            continue;
        }
        let mut seen = vec![false; ir.values.len()];
        let mut pending = process_value_roots(process);
        while let Some(value) = pending.pop() {
            let Some(slot) = seen.get_mut(value.0 as usize).filter(|seen| !**seen) else {
                continue;
            };
            *slot = true;
            let node = &ir.values[value.0 as usize];
            if let ProcessValueKind::Storage(storage) = node.kind {
                mark(storage);
            }
            siox::ir::for_each_process_value_dependency(&node.kind, |dependency| {
                pending.push(dependency)
            });
        }
    }
    observed
}

/// Every value the instructions and terminators of `process` read or
/// write through.
pub(super) fn process_value_roots(process: &ProcessCfg) -> Vec<ProcessValueId> {
    let mut roots = Vec::new();
    for block in &process.blocks {
        for instruction in &block.instructions {
            match instruction {
                ProcessInstruction::Declare { initializer, .. } => roots.extend(*initializer),
                ProcessInstruction::Assign { target, value, .. } => roots.extend([*target, *value]),
                ProcessInstruction::Schedule {
                    target,
                    value,
                    delay,
                    ..
                } => roots.extend([*target, *value, *delay]),
                ProcessInstruction::Runtime {
                    arguments, format, ..
                } => {
                    roots.extend(arguments);
                    for part in format.iter().flatten() {
                        if let ProcessFormatPart::Value { value, .. } = part {
                            roots.push(*value);
                        }
                    }
                }
            }
        }
        match &block.terminator {
            ProcessTerminator::Return { value, .. } => roots.extend(*value),
            ProcessTerminator::Branch { condition, .. } => roots.push(*condition),
            ProcessTerminator::Match { scrutinee, .. } => roots.push(*scrutinee),
            ProcessTerminator::For { iterable, .. } => roots.push(*iterable),
            ProcessTerminator::Suspend { arguments, .. } => roots.extend(arguments),
            ProcessTerminator::Goto(_)
            | ProcessTerminator::Stop { .. }
            | ProcessTerminator::Finish { .. } => {}
        }
    }
    roots
}

/// Whether the commit keeps a snapshot of `storage`: see
/// [`observed_storages`], which decides it when the state is declared.
pub(super) fn storage_snapshot(module: &Module<'_>, storage: ProcessStorageId) -> bool {
    module.get_global(&storage_old_name(storage)).is_some()
}

/// For a binding projection traversing one or more payload-enum overlays
/// (e.g. `.Big.v0` or `.Wrap.v0.Big.v0`), return each `(tag_signal, discriminant)`
/// guard that must hold for this leaf to be active (#845).
fn overlay_guards(
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    projection: &str,
) -> Vec<(SignalId, u64)> {
    let Some(mut layout) = storage.layout.as_ref() else {
        return Vec::new();
    };
    let mut guards = Vec::new();
    let mut prefix = String::new();
    let mut rest = projection;
    while !rest.is_empty() {
        if let Some(field) = rest.strip_prefix('.') {
            let boundary = field.find(['.', '[']).unwrap_or(field.len());
            let (name, tail) = field.split_at(boundary);
            rest = tail;
            if layout.is_overlay() && name != "tag" {
                if let LayoutKind::Struct { fields, .. } = &layout.kind {
                    if let Some(tag_enum) = fields.first().and_then(|tag| match &tag.layout.kind {
                        LayoutKind::Scalar {
                            domain: siox::ir::ScalarDomain::Enum(enum_name),
                            ..
                        } => Some(enum_name.as_str()),
                        _ => None,
                    }) {
                        let disc = design.enum_syms.get(tag_enum).and_then(|syms| {
                            syms.iter().find_map(|(&d, sym)| (sym == name).then_some(d))
                        });
                        let tag_proj = format!("{prefix}.tag");
                        let tag_signal = storage
                            .bindings
                            .iter()
                            .find(|b| b.projection == tag_proj)
                            .map(|b| b.signal);
                        if let (Some(signal), Some(disc)) = (tag_signal, disc) {
                            guards.push((signal, disc));
                        }
                    }
                }
            }
            let Some(child) = field_slice(layout, name) else {
                break;
            };
            prefix.push('.');
            prefix.push_str(name);
            layout = child.layout;
        } else if let Some(index) = rest.strip_prefix('[') {
            let Some((idx, tail)) = index.split_once(']') else {
                break;
            };
            rest = tail;
            let Some(parsed) = idx.parse().ok() else {
                break;
            };
            let Some(child) = array_slice(layout, parsed) else {
                break;
            };
            prefix.push('[');
            prefix.push_str(idx);
            prefix.push(']');
            layout = child.layout;
        } else {
            break;
        }
    }
    guards
}

fn overlay_active_predicate<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    projection: &str,
) -> Option<IntValue<'ctx>> {
    let guards = overlay_guards(design, storage, projection);
    if guards.is_empty() {
        return None;
    }
    let mut active = context.bool_type().const_all_ones();
    for (tag_signal, discriminant) in guards {
        let tag_width = design.signal_width(tag_signal)?;
        let tag_val = signal_value(
            context,
            module,
            builder,
            design,
            &[tag_signal],
            ProcessSignalState::Current,
            tag_width,
        )?;
        let expected = tag_val.get_type().const_int(discriminant, false);
        let matches = builder
            .build_int_compare(IntPredicate::EQ, tag_val, expected, "overlay.tag.eq")
            .ok()?;
        active = builder.build_and(active, matches, "overlay.active").ok()?;
    }
    Some(active)
}

/// Whether a later observed binding of `storage` covers every bit of binding
/// `index`. Observations are inserted in order, so such a binding's read
/// would be overwritten unseen; skipping it leaves no dead reads behind.
/// Overlay variant bindings are conditional on `tag`, so they never
/// statically overwrite or get overwritten by sibling variants (#845).
fn observation_overwritten(
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    index: usize,
    observes: impl Fn(&LayoutDirection) -> bool,
) -> bool {
    if !overlay_guards(design, storage, &storage.bindings[index].projection).is_empty() {
        return false;
    }
    let Some((offset, width)) =
        storage_binding_slice(design, storage.id, &storage.bindings[index].projection)
    else {
        return false;
    };
    storage.bindings[index + 1..].iter().any(|later| {
        observes(&later.direction)
            && overlay_guards(design, storage, &later.projection).is_empty()
            && storage_binding_slice(design, storage.id, &later.projection).is_some_and(
                |(later_offset, later_width)| {
                    later_offset <= offset && offset + width <= later_offset + later_width
                },
            )
    })
}
