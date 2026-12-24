//! Which functions the simulation calls, and which it runs in place.
//!
//! Lowering expands every call of a value function and lists those that are
//! also a call of one shared copy ([`ProcessIr::calls`]). The expansion is
//! what the call means: it is what the scheduler, the lints and an export of
//! the hardware read. Only the native code has a choice, so it is made here,
//! on the finished design and after everything else has read it.
//!
//! Functions with equal bodies are one first ([`merge`]). A call is possible
//! where the shared copy gives what the expansion gives ([`callable`]). Of
//! those, a function with one call is run in place, as a function of its own
//! saves nothing; the others are called. What nothing reads any more, which is
//! most of what was expanded, is dropped, so the analyses and the emitter only
//! see what is run.

mod merge;

use super::process::{
    arithmetic_can_fail, body_ignores_parameter_metadata, failing_call, meta_free_process_values,
};
use crate::ir::derive::SchedulerError;
use crate::ir::process::{
    for_each_process_value_dependency, process_instruction_values, process_terminator_values,
    remap_process_value_bindings, remap_process_value_dependencies, remap_process_values,
};
use siox::ir::{
    Calls, Design, ProcessCall, ProcessFunctionId, ProcessIr, ProcessValueId, ProcessValueKind,
};

/// Choose for each call of `design` whether it is made or run in place, and
/// keep only the values that are then read. A debugger steps into a function
/// as it is written and shows what it was given, so with `debug` a function
/// called once is called too, and what is only shown is kept.
pub(crate) fn choose_calls(
    design: &mut Design,
    calls: Calls,
    debug: bool,
) -> Result<(), SchedulerError> {
    // A debugger shows each copy with the names and types of its call.
    if !debug {
        merge::merge_equal_functions(design);
    }
    let callable = callable(design);
    let ir = &design.process_ir;
    // The value of a function's call of itself has no expansion: it is a
    // `Call` still, and the function is always called.
    let own = |call: &ProcessCall| {
        matches!(
            ir.values[call.value.0 as usize].kind,
            ProcessValueKind::Call { .. }
        )
    };
    let mut recursive = vec![false; ir.functions.len()];
    for call in ir.calls.iter().filter(|call| own(call)) {
        recursive[call.function.0 as usize] = true;
    }
    let mut made: Vec<bool> = (ir.calls.iter().zip(callable))
        .map(|(call, callable)| {
            callable && (calls != Calls::InPlace || recursive[call.function.0 as usize])
        })
        .collect();
    // Running a function in place moves the calls in its body to where it
    // is run, which may leave another with one call.
    loop {
        let read = read(ir, &made, debug);
        let mut sites = vec![Vec::new(); ir.functions.len()];
        for (index, call) in ir.calls.iter().enumerate() {
            if made[index] && read.values[call.value.0 as usize] {
                sites[call.function.0 as usize].push(index);
            }
        }
        let mut changed = false;
        for (function, sites) in ir.functions.iter().zip(sites) {
            let fixed = function.never_inline || recursive[function.id.0 as usize];
            if let ([only], Calls::Chosen, false) = (&sites[..], calls, fixed || debug) {
                made[*only] = false;
                changed = true;
            }
        }
        if !changed {
            keep(design, read, &made, &recursive);
            mark_failing(design);
            // The scheduler's view names values by number.
            return crate::ir::derive_scheduler_forms(design);
        }
    }
}

/// Whether each call can be made: its value holds no codes, and an argument
/// holds some only where no node of the body reads them. The body then gives
/// what the expansion gives from the value planes alone.
fn callable(design: &Design) -> Vec<bool> {
    let free = meta_free_process_values(design);
    let ir = &design.process_ir;
    let ignores: Vec<bool> = (ir.functions.iter())
        .map(|function| body_ignores_parameter_metadata(design, function))
        .collect();
    (ir.calls.iter())
        .map(|call| {
            let function = call.function.0 as usize;
            free[call.value.0 as usize]
                && free[ir.functions[function].result.0 as usize]
                && (ignores[function]
                    || (call.arguments.iter()).all(|argument| free[argument.0 as usize]))
        })
        .collect()
}

/// Mark the functions that may fail.
fn mark_failing(design: &mut Design) {
    // A body may call a function listed after it, so until none is added.
    loop {
        let mut found = Vec::new();
        for function in &design.process_ir.functions {
            let mut pending = vec![function.result];
            let mut seen = std::collections::HashSet::new();
            while let Some(value) = pending.pop().filter(|_| !function.fails) {
                if !seen.insert(value) {
                    continue;
                }
                let kind = &design.process_ir.values[value.0 as usize].kind;
                if failing_call(design, kind) || arithmetic_can_fail(design, kind) {
                    found.push(function.id);
                    break;
                }
                for_each_process_value_dependency(kind, |operand| pending.push(operand));
            }
        }
        if found.is_empty() {
            return;
        }
        for function in found {
            design.process_ir.functions[function.0 as usize].fails = true;
        }
    }
}

/// What is read once the calls in `made` are made, and with `shown` what a
/// debugger shows of the source's calls.
struct Read {
    values: Vec<bool>,
    functions: Vec<bool>,
}

fn read(ir: &ProcessIr, made: &[bool], shown: bool) -> Read {
    let mut read = Read {
        values: vec![false; ir.values.len()],
        functions: vec![false; ir.functions.len()],
    };
    let mut pending: Vec<ProcessValueId> = (ir.processes.iter())
        .flat_map(|process| &process.blocks)
        .flat_map(|block| {
            (block.instructions.iter())
                .flat_map(process_instruction_values)
                .chain(process_terminator_values(&block.terminator))
        })
        .chain(ir.storages.iter().filter_map(|storage| storage.initializer))
        .collect();
    let calls = (ir.processes.iter())
        .filter(|_| shown)
        .flat_map(|process| &process.inline_calls);
    for call in calls {
        pending.extend(call.result);
        pending.extend(call.parameters.iter().map(|parameter| parameter.value));
    }
    while let Some(value) = pending.pop() {
        let Some(seen) = read.values.get_mut(value.0 as usize) else {
            continue;
        };
        if std::mem::replace(seen, true) {
            continue;
        }
        let call = (ir.calls)
            .binary_search_by_key(&value.0, |call| call.value.0)
            .ok()
            .filter(|call| made[*call]);
        let kind = &ir.values[value.0 as usize].kind;
        let Some(call) = call else {
            if let (ProcessValueKind::InlineCall { source, .. }, true) = (kind, shown) {
                pending.extend(source.branches.iter().map(|(selection, _)| *selection));
                for binding in source.parameters.iter().chain(&source.locals) {
                    pending.extend(binding.value);
                    pending.extend(binding.fields.iter().filter_map(|(_, value)| *value));
                }
            }
            for_each_process_value_dependency(kind, |operand| pending.push(operand));
            continue;
        };
        let call = &ir.calls[call];
        pending.extend(&call.arguments);
        let function = call.function.0 as usize;
        if !std::mem::replace(&mut read.functions[function], true) {
            pending.push(ir.functions[function].result);
            pending.extend(&ir.functions[function].parameters);
        }
    }
    read
}

/// Make the calls in `made`, and renumber what is `read`, in its order.
fn keep(design: &mut Design, read: Read, made: &[bool], recursive: &[bool]) {
    let ir = &mut design.process_ir;
    let number = |kept: &[bool]| {
        let mut next = 0;
        (kept.iter())
            .map(|kept| {
                kept.then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect::<Vec<Option<u32>>>()
    };
    let values = number(&read.values);
    let functions = number(&read.functions);
    for (call, made) in std::mem::take(&mut ir.calls).into_iter().zip(made) {
        if *made && read.values[call.value.0 as usize] {
            ir.values[call.value.0 as usize].kind = ProcessValueKind::SharedCall {
                function: call.function,
                arguments: call.arguments,
            };
        }
    }
    let moved = |value: ProcessValueId| {
        // One that does not exist is reported as it was.
        let new = values.get(value.0 as usize).copied().flatten();
        new.map_or(value, ProcessValueId)
    };
    let kept = |value: ProcessValueId| Some(ProcessValueId(values[value.0 as usize]?));
    let moved_function = |function: ProcessFunctionId| {
        let new = functions.get(function.0 as usize).copied().flatten();
        new.map_or(function, ProcessFunctionId)
    };
    let mut index = 0;
    ir.value_layouts.retain(|_| {
        index += 1;
        read.values[index - 1]
    });
    index = 0;
    ir.values.retain_mut(|value| {
        index += 1;
        if !read.values[index - 1] {
            return false;
        }
        remap_process_value_dependencies(&mut value.kind, moved);
        remap_process_value_bindings(&mut value.kind, kept);
        match &mut value.kind {
            ProcessValueKind::Parameter { function, .. }
            | ProcessValueKind::SharedCall { function, .. } => {
                *function = moved_function(*function)
            }
            _ => {}
        }
        true
    });
    index = 0;
    ir.functions.retain_mut(|function| {
        index += 1;
        if !read.functions[index - 1] {
            return false;
        }
        function.recursive = recursive[index - 1];
        function.id = moved_function(function.id);
        function.result = moved(function.result);
        for parameter in &mut function.parameters {
            *parameter = moved(*parameter);
        }
        true
    });
    for storage in &mut ir.storages {
        storage.initializer = storage.initializer.map(moved);
    }
    for process in &mut ir.processes {
        remap_process_values(process, moved);
        for call in &mut process.inline_calls {
            call.result = call.result.and_then(kept);
            call.parameters.retain_mut(|parameter| {
                kept(parameter.value)
                    .map(|value| parameter.value = value)
                    .is_some()
            });
        }
    }
}
