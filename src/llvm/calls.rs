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
//! those, a function is called where one copy and its calls are less code than
//! its expansions ([`Sizes`]). What nothing reads any more, which is
//! most of what was expanded, is dropped, so the analyses and the emitter only
//! see what is run.

mod bodies;
mod merge;

use super::process::{
    arithmetic_can_fail, failing_call, meta_free_process_values, parameter_metadata, settle_given,
    ParameterMetadata,
};
use crate::ir::process::{
    for_each_process_value_dependency, process_instruction_values, process_terminator_values,
    remap_process_value_bindings, remap_process_value_dependencies, remap_process_values,
};
use siox::ir::{
    Calls, Design, ProcessBinaryOp, ProcessCall, ProcessFunctionId, ProcessIr, ProcessValueId,
    ProcessValueKind,
};

/// Choose for each call of `design` whether it is made or run in place, and
/// keep only the values that are then read. A debugger steps into a function
/// as it is written and shows what it was given, so with `debug` a function
/// of some size is called however often it is, and what is only shown is kept.
pub(crate) fn choose_calls(design: &mut Design, calls: Calls, debug: bool) {
    settle_given(design);
    bodies::choose_bodies(design, calls);
    design.layouts_by_type = Default::default();
    // A debugger shows each copy with the names and types of its call.
    if !debug {
        merge::merge_equal_functions(design);
    }
    let metadata: Vec<ParameterMetadata> = (design.process_ir.functions.iter())
        .map(|function| parameter_metadata(design, function))
        .collect();
    for (function, metadata) in design.process_ir.functions.iter_mut().zip(&metadata) {
        function.numbers = *metadata == ParameterMetadata::Numbers;
    }
    let callable = callable(design, &metadata);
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
    if calls == Calls::Chosen && debug {
        // What is worth a frame of its own, with all it calls in place.
        const FRAME: usize = 16;
        let mut sizes = Sizes::new(ir, &vec![false; made.len()]);
        let framed: Vec<bool> = (ir.functions.iter())
            .map(|function| {
                function.never_inline
                    || recursive[function.id.0 as usize]
                    || sizes.size(function.result, &[]) > FRAME
            })
            .collect();
        for (call, made) in ir.calls.iter().zip(&mut made) {
            *made &= framed[call.function.0 as usize];
        }
    } else if calls == Calls::Chosen {
        // In place, one over constants only is a constant.
        let folds = Sizes::new(ir, &fixed_calls(ir, &made, &recursive)).folds;
        for (call, made) in ir.calls.iter().zip(&mut made) {
            let function = &ir.functions[call.function.0 as usize];
            *made &= function.never_inline || !folds[call.value.0 as usize];
        }
        choose_functions(ir, &mut made, &recursive);
    }
    let read = read(ir, &made, debug);
    keep(design, read, &made, &recursive);
    mark_failing(design);
}

/// Leave in `made` the calls of the functions that are less code called.
///
/// Each choice changes the others: in place, the calls in a function's body are
/// made where it was called. So one function turns at a time, the one that
/// saves most.
fn choose_functions(ir: &ProcessIr, made: &mut [bool], recursive: &[bool]) {
    let possible = made.to_vec();
    // The sizes are an estimate; a function that keeps turning stays as it is.
    const TURNS: u32 = 3;
    let mut turns = vec![0; ir.functions.len()];
    let mut called = vec![true; ir.functions.len()];
    loop {
        let computed = computed(ir, made);
        let mut sites = vec![Vec::new(); ir.functions.len()];
        for (index, call) in ir.calls.iter().enumerate() {
            let times = computed[call.value.0 as usize];
            if possible[index] && times > 0 {
                sites[call.function.0 as usize].push((index, times));
            }
        }
        let mut sizes = Sizes::new(ir, made);
        let turned = (ir.functions.iter().zip(&sites))
            .filter(|(function, sites)| {
                let function_index = function.id.0 as usize;
                let fixed = function.never_inline || recursive[function_index];
                !fixed && !sites.is_empty() && turns[function_index] < TURNS
            })
            .filter_map(|(function, sites)| {
                let saved = sizes.saved(function, sites);
                let index = function.id.0 as usize;
                ((saved > 0) != called[index]).then_some((saved.abs(), index))
            })
            .max_by_key(|(saved, _)| *saved);
        let Some((_, turned)) = turned else {
            return;
        };
        turns[turned] += 1;
        called[turned] = !called[turned];
        for (index, call) in ir.calls.iter().enumerate() {
            if call.function.0 as usize == turned {
                made[index] = possible[index] && called[turned];
            }
        }
    }
}

/// Whether each call can be made: its value holds no codes, and an argument
/// holds some only where the body does without them ([`ParameterMetadata`]). The body then gives
/// what the expansion gives from the value planes alone.
fn callable(design: &Design, metadata: &[ParameterMetadata]) -> Vec<bool> {
    let free = meta_free_process_values(design);
    let ir = &design.process_ir;
    (ir.calls.iter())
        .map(|call| {
            let function = call.function.0 as usize;
            let in_parts = |value: &ProcessValueId| in_parts(ir, *value);
            !in_parts(&call.value)
                && !call.arguments.iter().any(in_parts)
                && free[call.value.0 as usize]
                && free[ir.functions[function].result.0 as usize]
                && (metadata[function] != ParameterMetadata::Read
                    || (call.arguments.iter()).all(|argument| free[argument.0 as usize]))
        })
        .collect()
}

/// In how many blocks and called functions each value is computed: one computes
/// a value once, and not what another has computed.
fn computed(ir: &ProcessIr, made: &[bool]) -> Vec<usize> {
    let mut calls = vec![None; ir.values.len()];
    for (call, _) in ir.calls.iter().zip(made).filter(|(_, made)| **made) {
        calls[call.value.0 as usize] = Some(call);
    }
    let mut times = vec![0; ir.values.len()];
    let mut seen = vec![0; ir.values.len()];
    let mut called = vec![false; ir.functions.len()];
    let mut functions: Vec<usize> = Vec::new();
    let mut initializers = Some(
        (ir.storages.iter())
            .filter_map(|storage| storage.initializer)
            .collect(),
    );
    let mut blocks = (ir.processes.iter()).flat_map(|process| &process.blocks);
    let mut place = 0;
    loop {
        let mut pending: Vec<ProcessValueId> = if let Some(values) = initializers.take() {
            values
        } else if let Some(block) = blocks.next() {
            (block.instructions.iter())
                .flat_map(process_instruction_values)
                .chain(process_terminator_values(&block.terminator))
                .collect()
        } else if let Some(function) = functions.pop() {
            vec![ir.functions[function].result]
        } else {
            return times;
        };
        place += 1;
        while let Some(value) = pending.pop() {
            let index = value.0 as usize;
            if index >= seen.len() || std::mem::replace(&mut seen[index], place) == place {
                continue;
            }
            times[index] += 1;
            let Some(call) = calls[index] else {
                for_each_process_value_dependency(&ir.values[index].kind, |operand| {
                    pending.push(operand)
                });
                continue;
            };
            pending.extend(&call.arguments);
            let function = call.function.0 as usize;
            if !std::mem::replace(&mut called[function], true) {
                functions.push(function);
            }
        }
    }
}

/// Those of `made` that are made whatever they save.
fn fixed_calls(ir: &ProcessIr, made: &[bool], recursive: &[bool]) -> Vec<bool> {
    (ir.calls.iter().zip(made))
        .map(|(call, made)| {
            let function = call.function.0 as usize;
            *made && (ir.functions[function].never_inline || recursive[function])
        })
        .collect()
}

/// Whether `value` is an aggregate built from its parts, which its readers take
/// as they are: a call would pack them for nothing.
fn in_parts(ir: &ProcessIr, value: ProcessValueId) -> bool {
    match &ir.values[value.0 as usize].kind {
        ProcessValueKind::Construct { .. } | ProcessValueKind::Array(_) => true,
        ProcessValueKind::InlineCall { operand, .. } => in_parts(ir, *operand),
        ProcessValueKind::Select {
            then_value,
            else_value,
            ..
        } => in_parts(ir, *then_value) || in_parts(ir, *else_value),
        _ => false,
    }
}

/// How much code a value is, counted in values that are computed at run time.
struct Sizes<'a> {
    ir: &'a ProcessIr,
    /// Of each value, the call that is made for it.
    made: Vec<Option<usize>>,
    /// The builder folds what depends on constants only, but no call.
    folds: Vec<bool>,
    /// The last count that passed each value.
    seen: Vec<u32>,
    count: u32,
}

impl<'a> Sizes<'a> {
    /// What a function has around its body.
    const FUNCTION: usize = 4;

    fn new(ir: &'a ProcessIr, made: &[bool]) -> Self {
        let mut calls = vec![None; ir.values.len()];
        for (index, call) in ir
            .calls
            .iter()
            .enumerate()
            .filter(|(index, _)| made[*index])
        {
            calls[call.value.0 as usize] = Some(index);
        }
        let mut folds = vec![false; ir.values.len()];
        for (index, value) in ir.values.iter().enumerate() {
            let mut fixed = !matches!(
                value.kind,
                ProcessValueKind::Local { .. }
                    | ProcessValueKind::Storage(_)
                    | ProcessValueKind::StorageState { .. }
                    | ProcessValueKind::Signal { .. }
                    | ProcessValueKind::Parameter { .. }
                    | ProcessValueKind::Call { .. }
                    | ProcessValueKind::ForeignCall { .. }
                    | ProcessValueKind::HostCall { .. }
            );
            for_each_process_value_dependency(&value.kind, |operand| {
                let operand = operand.0 as usize;
                fixed &= folds.get(operand) == Some(&true) && calls[operand].is_none();
            });
            folds[index] = fixed;
        }
        Self {
            ir,
            made: calls,
            folds,
            seen: vec![0; ir.values.len()],
            count: 0,
        }
    }

    /// How much less code `function` and its calls at `sites` are than running
    /// it in place at each, which is computed so many times.
    fn saved(&mut self, function: &siox::ir::ProcessFunction, sites: &[(usize, usize)]) -> isize {
        let ir = self.ir;
        let mut called = Self::FUNCTION + self.size(function.result, &[]);
        let mut in_place = 0;
        for (site, times) in sites {
            let call = &ir.calls[*site];
            called += times * (1 + call.arguments.len());
            in_place += times * self.size(call.value, &call.arguments);
        }
        in_place as isize - called as isize
    }

    /// The size of `result` given `known`, with the calls made in it as calls.
    fn size(&mut self, result: ProcessValueId, known: &[ProcessValueId]) -> usize {
        self.count += 1;
        for value in known {
            self.seen[value.0 as usize] = self.count;
        }
        let mut size = 0;
        let mut pending = vec![result];
        while let Some(value) = pending.pop() {
            let index = value.0 as usize;
            let call = self.made[index].filter(|_| value != result);
            if self.seen[index] == self.count || self.folds[index] && call.is_none() {
                continue;
            }
            self.seen[index] = self.count;
            if let Some(call) = call {
                let arguments = &self.ir.calls[call].arguments;
                size += 1 + arguments.len();
                pending.extend(arguments);
                continue;
            }
            let kind = &self.ir.values[index].kind;
            size += match kind {
                ProcessValueKind::InlineCall { .. } | ProcessValueKind::Parameter { .. } => 0,
                // An amount past the width is a case of its own.
                ProcessValueKind::Binary {
                    operation:
                        ProcessBinaryOp::Shl | ProcessBinaryOp::Shr | ProcessBinaryOp::ArithmeticShr,
                    right,
                    ..
                } if !self.folds[right.0 as usize] => 6,
                _ => 1,
            };
            for_each_process_value_dependency(kind, |operand| pending.push(operand));
        }
        size
    }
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
                let node = &design.process_ir.values[value.0 as usize];
                let kind = &node.kind;
                if failing_call(design, kind) || arithmetic_can_fail(design, node) {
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
            if let (
                ProcessValueKind::InlineCall {
                    source: Some(source),
                    ..
                },
                true,
            ) = (kind, shown)
            {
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
                caller: call.caller,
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
