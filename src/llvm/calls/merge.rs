//! One shared function for all whose bodies are equal.
//!
//! Lowering builds a shared function per signature, and a signature says more
//! than a body depends on: a literal argument has no layout where a variable
//! has one, and the caller's expectation of the result is part of it. Two
//! functions of the source may be the same too. Each copy then has fewer calls
//! than the function, and may be run in place where one of them all would be
//! called.

use std::collections::HashMap;

use super::super::process::arithmetic_can_fail;
use siox::diag::{FileId, Span};
use siox::ir::process::{
    for_each_process_value_dependency, remap_process_value_dependencies, Caller,
};
use siox::ir::{
    Design, LayoutKind, ProcessFunction, ProcessFunctionId, ProcessValueId, ProcessValueKind,
    ScalarDomain, SourceLayout,
};
use siox::types::Ty;

/// What a value does: everything the emitter reads of it, with each operand
/// as the number of what it does.
#[derive(PartialEq, Eq, Hash)]
struct Node<'a> {
    form: Form,
    width: Option<u32>,
    ty: Option<&'a Ty>,
    layout: Option<SourceLayout>,
    /// Where it is written, for a value that may report that.
    span: Option<Span>,
}

#[derive(PartialEq, Eq, Hash)]
enum Form {
    Value(ProcessValueKind),
    /// The boundary of a call run in place. Which one is for a debugger.
    InlineCall(ProcessValueId),
    /// A call of a function that calls itself: of the function it is in, or
    /// of the one all like it became.
    Recursion(
        Option<ProcessFunctionId>,
        Vec<ProcessValueId>,
        Option<Caller>,
    ),
}

/// Let every call of functions with equal bodies name one of them.
pub(super) fn merge_equal_functions(design: &mut Design) {
    let recursion: HashMap<ProcessValueId, usize> = (design.process_ir.calls.iter().enumerate())
        .filter(|(_, call)| {
            matches!(
                design.process_ir.values[call.value.0 as usize].kind,
                ProcessValueKind::Call { .. }
            )
        })
        .map(|(index, call)| (call.value, index))
        .collect();
    let mut merged: Vec<ProcessFunctionId> = (design.process_ir.functions.iter())
        .map(|function| function.id)
        .collect();
    // Bodies hold what they call, expanded, except for a call of a function
    // that calls itself: those of two such functions are equal once the
    // functions are one.
    loop {
        let next = equal_functions(design, &recursion, &merged);
        if next == merged {
            break;
        }
        merged = next;
    }
    for call in &mut design.process_ir.calls {
        call.function = merged[call.function.0 as usize];
    }
}

/// For each function the first that does the same, taking the calls of
/// recursive functions to be of those in `merged`.
fn equal_functions(
    design: &Design,
    recursion: &HashMap<ProcessValueId, usize>,
    merged: &[ProcessFunctionId],
) -> Vec<ProcessFunctionId> {
    let ir = &design.process_ir;
    let mut nodes: HashMap<Node<'_>, ProcessValueId> = HashMap::new();
    let mut numbers: HashMap<ProcessValueId, ProcessValueId> = HashMap::new();
    let mut functions = HashMap::new();
    (ir.functions.iter())
        .map(|function| {
            let body = body_values(design, function);
            let mut recursive = false;
            for id in body {
                let mut node = node(design, id, &numbers);
                if let Some(&call) = recursion.get(&id) {
                    let call = &ir.calls[call];
                    let own = call.function == function.id;
                    recursive |= own;
                    node.form = Form::Recursion(
                        (!own).then(|| merged[call.function.0 as usize]),
                        call.arguments.iter().map(|value| numbers[value]).collect(),
                        call.caller,
                    );
                }
                let next = ProcessValueId(nodes.len() as u32);
                numbers.insert(id, *nodes.entry(node).or_insert(next));
            }
            // A recursion too deep names the function.
            let name = recursive.then_some(function.name.as_str());
            let parameters: Vec<_> = (function.parameters.iter())
                .map(|parameter| numbers[parameter])
                .collect();
            let does = (
                numbers[&function.result],
                parameters,
                function.never_inline,
                name,
            );
            *functions.entry(does).or_insert(function.id)
        })
        .collect()
}

/// The values of `function`'s body and its parameters, operands first.
fn body_values(design: &Design, function: &ProcessFunction) -> Vec<ProcessValueId> {
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![function.result];
    pending.extend(&function.parameters);
    while let Some(value) = pending.pop() {
        if seen.insert(value.0) {
            let kind = &design.process_ir.values[value.0 as usize].kind;
            for_each_process_value_dependency(kind, |operand| pending.push(operand));
        }
    }
    seen.into_iter().map(ProcessValueId).collect()
}

fn node<'a>(
    design: &'a Design,
    id: ProcessValueId,
    numbers: &HashMap<ProcessValueId, ProcessValueId>,
) -> Node<'a> {
    let ir = &design.process_ir;
    let value = &ir.values[id.0 as usize];
    let reports = matches!(
        value.kind,
        ProcessValueKind::Call { .. }
            | ProcessValueKind::HostCall { .. }
            | ProcessValueKind::ForeignCall { .. }
            | ProcessValueKind::Format { .. }
    ) || arithmetic_can_fail(design, &value.kind);
    let form = if let ProcessValueKind::InlineCall { operand, .. } = &value.kind {
        Form::InlineCall(numbers[operand])
    } else {
        let mut kind = value.kind.clone();
        remap_process_value_dependencies(&mut kind, |operand| numbers[&operand]);
        match &mut kind {
            ProcessValueKind::Parameter { function, .. } => *function = ProcessFunctionId(0),
            ProcessValueKind::Match { arms, .. } => {
                arms.iter_mut().for_each(|arm| arm.span = NOWHERE);
            }
            ProcessValueKind::Construct { fields, .. } => {
                fields.iter_mut().for_each(|field| field.span = NOWHERE);
            }
            _ => {}
        }
        Form::Value(kind)
    };
    Node {
        form,
        width: value.bit_width,
        ty: value.ty.as_ref(),
        layout: (ir.value_layouts.get(id.0 as usize))
            .and_then(Option::as_ref)
            .filter(|layout| !says_no_more(layout, value.ty.as_ref()))
            .map(shape),
        span: reports.then_some(value.span),
    }
}

/// Whether `layout` is that of any number of the kernel type `ty`, which a
/// value of it has or lacks by how it was built: a literal argument has none.
fn says_no_more(layout: &SourceLayout, ty: Option<&Ty>) -> bool {
    let LayoutKind::Scalar {
        width: 64,
        domain,
        nominal: None,
        owner: None,
        value_range: None,
    } = &layout.kind
    else {
        return false;
    };
    matches!(
        (domain, ty),
        (ScalarDomain::Integer, Some(Ty::Integer))
            | (ScalarDomain::Natural, Some(Ty::Natural))
            | (ScalarDomain::Real, Some(Ty::Real))
    )
}

const NOWHERE: Span = Span {
    file: FileId(0),
    start: 0,
    end: 0,
    expansion: 0,
};

/// `layout` without where each part of it is declared.
fn shape(layout: &SourceLayout) -> SourceLayout {
    let mut kind = layout.kind.clone();
    match &mut kind {
        LayoutKind::Packed {
            element: Some(element),
            ..
        }
        | LayoutKind::Array { element, .. } => **element = shape(element),
        LayoutKind::Struct { fields, .. } => {
            for field in fields {
                field.layout = shape(&field.layout);
            }
        }
        _ => {}
    }
    SourceLayout {
        span: NOWHERE,
        kind,
    }
}
