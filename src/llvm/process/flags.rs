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
    source: IntValue<'ctx>,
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
    builder.build_store(entry, source).unwrap();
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
    bodies: &SharedBodies,
    supported_values: &ProcessValueSupport,
    activity_values: &[bool],
) {
    let builder = context.create_builder();
    let byte = context.i8_type();
    let storage_count = u32::try_from(design.process_ir.storages.len())
        .expect("ProcessStorageId is a u32 ABI index");
    let index_sites = design.index_site_numbers();
    let range_sites = design
        .range_sites()
        .into_iter()
        .enumerate()
        .map(|(index, span)| (span, index as u32 + 1))
        .collect::<HashMap<_, _>>();

    let reset = module
        .get_function("sx.process.reset")
        .expect("process reset declaration");
    let entry = context.append_basic_block(reset, "entry");
    let failed = context.append_basic_block(reset, "runtime.failed");
    builder.position_at_end(failed);
    builder.build_return(None).unwrap();
    builder.position_at_end(entry);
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
        // Its body keeps its own, and hands nothing on.
        if bodies.keeps_state(process) {
            continue;
        }
        for (name, width) in process_state(design, process) {
            let zero = state_type(context, width).const_zero();
            store_state(module, &builder, &name, width, zero).expect("declared process state");
        }
    }
    let mut cache = ProcessValueCache::new(activity_values, &supported_values.meta_free);
    let planes = StatePlanes::new(design);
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
        for moved in observed(&builder, design, storage, observes) {
            let binding = match moved {
                Moved::One(index) => &storage.bindings[index],
                Moved::Rows(columns) => {
                    // They are put into what the state has, and it is read back.
                    let name = storage_state_name(storage.id);
                    store_state(module, &builder, &name, width, value)
                        .expect("declared process storage state");
                    let state = (name.as_str(), width);
                    observe_rows(context, module, &builder, design, &planes, state, &columns)
                        .expect("validated observed storage bindings");
                    value = state_value(context, module, &builder, &name, width)
                        .expect("declared process storage state");
                    continue;
                }
            };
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
        let seen = storage_seen(module, storage.id);
        if seen {
            store_state(
                module,
                &builder,
                &storage_seen_name(storage.id),
                width,
                value,
            )
            .expect("declared process storage seen value");
        }
        if let (Some(meta_width), Some(metadata)) = (meta_width, metadata) {
            if seen {
                store_state(
                    module,
                    &builder,
                    &storage_meta_seen_name(storage.id),
                    meta_width,
                    metadata,
                )
                .expect("declared process storage seen metadata");
            }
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
        for moved in driven(&builder, design, storage, &[]) {
            let binding = match moved {
                Moved::One(index) => &storage.bindings[index],
                Moved::Rows(columns) => {
                    let state = (&*storage_state_name(storage.id), width);
                    stage_rows(
                        context,
                        module,
                        &builder,
                        design,
                        state,
                        &columns,
                        (storage.span, &range_sites),
                    )
                    .expect("validated storage bindings");
                    continue;
                }
            };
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
            let tags = written_tags(&builder, design, storage, &binding.projection, value)
                .expect("validated payload tags");
            let signal = binding.signal;
            staged = variant_written(context, module, &builder, design, signal, staged, tags)
                .expect("validated payload value");
            // What a ranged port starts with is checked as any write to it.
            if let Some(signal) = design
                .signals
                .get(binding.signal.0 as usize)
                .filter(|signal| signal.range.is_some())
            {
                let checked = range_candidate(&builder, signal, staged)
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
    if failed.get_first_use().is_none() {
        // SAFETY: nothing branches to the block or refers to it after.
        unsafe { failed.delete() }.expect("an unused block is deleted");
    }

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
        for moved in observed(&builder, design, storage, observes) {
            let binding = match moved {
                Moved::One(index) => &storage.bindings[index],
                Moved::Rows(columns) => {
                    let name = storage_state_name(storage.id);
                    store_state(module, &builder, &name, width, current)
                        .expect("declared storage state");
                    let state = (name.as_str(), width);
                    observe_rows(context, module, &builder, design, &planes, state, &columns)
                        .expect("validated observed storage bindings");
                    current = state_value(context, module, &builder, &name, width)
                        .expect("declared storage state");
                    continue;
                }
            };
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
        // A signal: the processes see from here on what was written, and
        // what they saw is its value before.
        let seen_before = storage_seen(module, storage.id).then(|| {
            let name = storage_seen_name(storage.id);
            let before = state_value(context, module, &builder, &name, width)
                .expect("declared storage seen value");
            store_state(module, &builder, &name, width, current)
                .expect("declared storage seen value");
            let meta_before = meta_width.zip(meta_current).map(|(meta_width, metadata)| {
                let name = storage_meta_seen_name(storage.id);
                let before = state_value(context, module, &builder, &name, meta_width)
                    .expect("declared storage seen metadata");
                store_state(module, &builder, &name, meta_width, metadata)
                    .expect("declared storage seen metadata");
                before
            });
            (before, meta_before)
        });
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
        // A signal keeps the value before its last change, as VHDL's
        // `'last_value`: its snapshot is written below, once it is known
        // whether this commit changed it.
        let kept = seen_before.map(|_| previous);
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
        let previous = match seen_before {
            Some((before, _)) => before,
            None => previous,
        };
        if kept.is_none() {
            store_state(
                module,
                &builder,
                &storage_old_name(storage.id),
                width,
                previous,
            )
            .expect("declared storage snapshot");
        }
        let meta_previous = match (meta_width, meta_previous, meta_before_observation) {
            (Some(meta_width), Some(previous), Some(before_observation)) => {
                let kept = previous;
                let previous = builder
                    .build_select(
                        was_written,
                        previous,
                        before_observation,
                        "process.storage.meta.previous",
                    )
                    .unwrap()
                    .into_int_value();
                let previous = match seen_before {
                    Some((_, Some(before))) => before,
                    _ => previous,
                };
                if seen_before.is_none() {
                    store_state(
                        module,
                        &builder,
                        &storage_meta_old_name(storage.id),
                        meta_width,
                        previous,
                    )
                    .expect("declared storage metadata snapshot");
                }
                Some((previous, kept, meta_width))
            }
            _ => None,
        };
        let meta_kept = meta_previous;
        let meta_previous = meta_previous.map(|(previous, _, _)| previous);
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
        if let Some(kept) = kept {
            let keep = |before: IntValue<'ctx>, kept: IntValue<'ctx>, name: &str, width: u32| {
                let old = builder
                    .build_select(changed, before, kept, "process.storage.last")
                    .unwrap()
                    .into_int_value();
                store_state(module, &builder, name, width, old).expect("declared storage snapshot");
            };
            keep(previous, kept, &storage_old_name(storage.id), width);
            if let Some((before, kept, meta_width)) = meta_kept {
                keep(before, kept, &storage_meta_old_name(storage.id), meta_width);
            }
        }
        builder
            .build_store(
                storage_changed_ptr(context, module, &builder, storage_count, storage.id.0),
                builder
                    .build_int_z_extend(changed, byte, "process.storage.changed.byte")
                    .unwrap(),
            )
            .unwrap();
        let source = design.signals.len() as u32 + storage.id.0;
        let source = context.i32_type().const_int(u64::from(source), false);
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

/// Which storages, by id, are signals: a variable of a test that the design
/// or a second process sees, as a signal of a VHDL testbench is. What a
/// process writes to one is seen from the next delta cycle on, by itself as
/// by the others, so the order the processes of a delta cycle run in changes
/// nothing. A storage that one process alone uses is that process's own
/// variable, and its writes are seen at once.
///
/// A signal that a process reads has a seen value beside the written one
/// (`.seen`), which the commit brings up to date.
pub(in crate::llvm) fn signal_storages(design: &Design) -> Vec<bool> {
    let ir = &design.process_ir;
    let count = ir.storages.len();
    // The one process that uses each, or more than one.
    let mut users: Vec<Option<Option<ProcessId>>> = vec![None; count];
    let mut read = vec![false; count];
    let mut signal: Vec<bool> = (ir.storages.iter())
        .map(|storage| !storage.bindings.is_empty())
        .collect();
    // A `static let` of a function or process is a variable whoever calls
    // it, as a shared variable of VHDL: `<static:..>`, not a name of the
    // test.
    let declared: Vec<bool> = (ir.storages.iter())
        .map(|storage| !storage.name.starts_with('<'))
        .collect();
    for value in &ir.values {
        // Only a signal has an event or a value before.
        if let ProcessValueKind::StorageState { storage, .. } = value.kind {
            if let Some(slot) = signal.get_mut(storage.0 as usize) {
                *slot = true;
            }
        }
    }
    for process in &ir.processes {
        if let ProcessActivation::Reactive { sensitivity } = &process.activation {
            for item in sensitivity {
                if let ProcessSensitivity::Storage(storage) = item {
                    if let Some(slot) = signal.get_mut(storage.0 as usize) {
                        *slot = true;
                    }
                }
            }
        }
        // The declarations give the values the storages start with.
        if matches!(process.activation, ProcessActivation::Initialization) {
            continue;
        }
        // The places written are not read; what selects in them is.
        let mut targets = Vec::new();
        for instruction in process.blocks.iter().flat_map(|block| &block.instructions) {
            if let ProcessInstruction::Assign { target, .. }
            | ProcessInstruction::Schedule { target, .. } = instruction
            {
                targets.push(*target);
            }
        }
        let mut seen = vec![false; ir.values.len()];
        let mut pending: Vec<(ProcessValueId, bool)> = (process_value_roots(process).into_iter())
            .filter(|root| !targets.contains(root))
            .map(|root| (root, false))
            .collect();
        pending.extend(targets.iter().map(|target| (*target, true)));
        while let Some((value, place)) = pending.pop() {
            let Some(node) = ir.values.get(value.0 as usize) else {
                continue;
            };
            let storage = match node.kind {
                ProcessValueKind::Storage(storage) => Some(storage),
                ProcessValueKind::StorageState { storage, .. } => Some(storage),
                _ => None,
            };
            if let Some(slot) = storage.and_then(|storage| users.get_mut(storage.0 as usize)) {
                *slot = match *slot {
                    None => Some(Some(process.id)),
                    Some(Some(user)) if user == process.id => Some(Some(user)),
                    Some(_) => Some(None),
                };
                if !place {
                    read[storage.unwrap().0 as usize] = true;
                }
            }
            // The base of a written place is written; a place read as well
            // is walked again as a value.
            let base = match (&node.kind, place) {
                (
                    ProcessValueKind::Field { base, .. }
                    | ProcessValueKind::Index { base, .. }
                    | ProcessValueKind::PackedSlice { base, .. },
                    true,
                ) => Some(*base),
                _ => None,
            };
            let parts = matches!((&node.kind, place), (ProcessValueKind::Concat(_), true));
            if !place && std::mem::replace(&mut seen[value.0 as usize], true) {
                continue;
            }
            siox::ir::for_each_process_value_dependency(&node.kind, |dependency| {
                pending.push((dependency, parts || base == Some(dependency)));
            });
        }
    }
    for (index, users) in users.iter().enumerate() {
        signal[index] |= matches!(users, Some(None));
    }
    (signal.iter().zip(&read).zip(&declared))
        .map(|((signal, read), declared)| *signal && *read && *declared)
        .collect()
}

/// Whether `storage` is a signal a process reads: see [`signal_storages`],
/// which decides it when the state is declared.
pub(super) fn storage_seen(module: &Module<'_>, storage: ProcessStorageId) -> bool {
    module.get_global(&storage_seen_name(storage)).is_some()
}

/// Bring the seen value of `storage` up to date with the written one at
/// once: a declaration gives the value a signal starts with, which is also
/// its value before until it changes.
pub(super) fn publish_storage<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    design: &Design,
    storage: ProcessStorageId,
) -> Option<()> {
    if !storage_seen(module, storage) {
        return Some(());
    }
    let width = storage_state_width(design, storage)?;
    let value = state_value(
        context,
        module,
        builder,
        &storage_state_name(storage),
        width,
    )?;
    let snapshot = storage_snapshot(module, storage);
    store_state(module, builder, &storage_seen_name(storage), width, value)?;
    if snapshot {
        store_state(module, builder, &storage_old_name(storage), width, value)?;
    }
    if let Some(width) = storage_meta_width(design, storage) {
        let value = state_value(context, module, builder, &storage_meta_name(storage), width)?;
        store_state(
            module,
            builder,
            &storage_meta_seen_name(storage),
            width,
            value,
        )?;
        if snapshot {
            store_state(
                module,
                builder,
                &storage_meta_old_name(storage),
                width,
                value,
            )?;
        }
    }
    Some(())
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

/// The tag of `variant` in a payload enum laid out as `layout`.
pub(super) fn variant_tag(design: &Design, layout: &SourceLayout, variant: &str) -> Option<u64> {
    let LayoutKind::Struct { fields, .. } = &layout.kind else {
        return None;
    };
    let LayoutKind::Scalar {
        domain: ScalarDomain::Enum(tag),
        ..
    } = &fields.first()?.layout.kind
    else {
        return None;
    };
    let mut symbols = design.enum_syms.get(tag)?.iter();
    symbols.find_map(|(&code, symbol)| (symbol == variant).then_some(code))
}

/// For a binding projection traversing one or more payload-enum overlays
/// (e.g. `.Big.v0` or `.Wrap.v0.Big.v0`), return each `(tag_signal, discriminant)`
/// guard that must hold for this leaf to be active (#845).
pub(super) fn overlay_guards(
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
                let tag_proj = format!("{prefix}.tag");
                let tag_signal = storage
                    .bindings
                    .iter()
                    .find(|b| b.projection == tag_proj)
                    .map(|b| b.signal);
                if let (Some(signal), Some(disc)) = (tag_signal, variant_tag(design, layout, name))
                {
                    guards.push((signal, disc));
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

/// The tags of [`overlay_guards`] as `value`, all of `storage`, has them, each
/// with the discriminant it has where the leaf is active.
pub(super) fn written_tags<'ctx>(
    builder: &Builder<'ctx>,
    design: &Design,
    storage: &crate::ir::ProcessStorage,
    projection: &str,
    value: IntValue<'ctx>,
) -> Option<Vec<(IntValue<'ctx>, u64)>> {
    (overlay_guards(design, storage, projection).into_iter())
        .map(|(tag, code)| {
            let binding = (storage.bindings.iter()).find(|binding| binding.signal == tag)?;
            let (offset, width) = storage_binding_slice(design, storage.id, &binding.projection)?;
            Some((extract_region(builder, value, offset, width)?, code))
        })
        .collect()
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
