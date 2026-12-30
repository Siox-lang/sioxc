//! Project shared typed constants into the existing canonical Process arena.

use super::*;
use crate::ir::lower::constant_values::{materialize_value, ConstantTarget};
use crate::types::consteval::Value;

struct ProcessConstant<'c, 'a> {
    span: crate::diag::Span,
    context: &'c mut LoweringContext<'a>,
}

impl ProcessConstant<'_, '_> {
    fn emit(
        &mut self,
        value: &Value,
        layout: &SourceLayout,
        kind: ProcessValueKind,
    ) -> Option<ProcessValueId> {
        let width = layout.packed_width().filter(|width| *width != 0)?;
        let id = push_value(self.span, value.ty(), Some(width), kind, self.context);
        // Written array labels/direction are more precise than the semantic Ty.
        self.context.process_ir.value_layouts[id.0 as usize] = Some(layout.clone());
        Some(id)
    }
}

impl ConstantTarget for ProcessConstant<'_, '_> {
    type Output = ProcessValueId;

    fn scalar(
        &mut self,
        value: &Value,
        layout: &SourceLayout,
        number: ProcessNumber,
    ) -> Option<ProcessValueId> {
        self.emit(value, layout, ProcessValueKind::Number(number))
    }

    fn aggregate(
        &mut self,
        value: &Value,
        layout: &SourceLayout,
        children: Vec<ProcessValueId>,
    ) -> Option<ProcessValueId> {
        // The variants of a payload enum share their bits, so only the tagged
        // one is written.
        let tag = match (&layout.kind, children.first()) {
            (LayoutKind::Struct { fields, .. }, Some(tag)) if layout.is_overlay() => {
                match &self.context.process_ir.values[tag.0 as usize].kind {
                    ProcessValueKind::Number(ProcessNumber::Integer(words)) => {
                        Some((&fields[0], *words.first()?))
                    }
                    _ => return None,
                }
            }
            _ => None,
        };
        let context = &*self.context;
        let held = |name: &str| {
            tag.is_none_or(|(tag, code)| {
                name == tag.name || payload_code(&tag.layout, name, context) == Some(code)
            })
        };
        let kind = match &layout.kind {
            LayoutKind::Struct { fields, .. } => ProcessValueKind::Construct {
                ty: value.ty(),
                fields: fields
                    .iter()
                    .zip(children)
                    .filter(|(field, _)| held(&field.name))
                    .map(|(field, value)| ProcessAggregateField {
                        name: Some(field.name.clone()),
                        value: Some(value),
                        span: field.layout.span,
                    })
                    .collect(),
                spread: None,
            },
            LayoutKind::Array { .. } => ProcessValueKind::Array(children),
            // Elements that share a register are joined, the first one highest.
            _ if is_plain_packed(layout) => ProcessValueKind::Concat(children),
            _ => return None,
        };
        self.emit(value, layout, kind)
    }

    /// A bit pattern as the literal spelling it: binary bits, or a logic
    /// string in the packed layout (value and companion planes).
    fn bits(&mut self, value: &Value, layout: &SourceLayout, text: &str) -> Option<ProcessValueId> {
        let width = layout.packed_width().filter(|width| *width != 0)?;
        if !text.chars().all(|bit| matches!(bit, '0' | '1')) {
            return self.emit(value, layout, ProcessValueKind::String(text.to_string()));
        }
        let mut words = vec![0u64; width.div_ceil(64) as usize];
        for (position, _) in text
            .chars()
            .rev()
            .enumerate()
            .filter(|(_, bit)| *bit == '1')
        {
            words[position / 64] |= 1 << (position % 64);
        }
        self.emit(value, layout, ProcessValueKind::BitString { width, words })
    }
}

/// `declared`, when given, restores the written ranges a checked type
/// drops (`Word<0..3>` ascends), as a local's layout does.
pub(super) fn materialize(
    value: &Value,
    target: &crate::types::Ty,
    declared: Option<&ast::Type>,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let mut layout = process_layout_for_type(target, span, context)?;
    if let Some(declared) = declared {
        super::apply_process_declared_ranges(
            &mut layout,
            declared,
            context,
            &mut Default::default(),
        )?;
    }
    let first = context.process_ir.values.len();
    let functions = context.functions;
    let mut builder = ProcessConstant { span, context };
    match materialize_value(value, &mut layout, functions, &mut builder) {
        Some(id) => {
            let node = &mut builder.context.process_ir.values[id.0 as usize];
            node.ty = Some(target.clone());
            if let ProcessValueKind::Construct { ty, .. } = &mut node.kind {
                *ty = Some(target.clone());
            }
            Some(id)
        }
        None => {
            truncate_process_values(builder.context, first);
            None
        }
    }
}

/// Deferred ordinary calls retain effects that a value-only expansion would drop.
pub(super) fn selected_call(
    function: &ast::FnDecl,
    implementation: Option<&ast::ImplDecl>,
    target: &crate::types::Ty,
    span: crate::diag::Span,
    context: &mut LoweringContext<'_>,
) -> Option<ProcessValueId> {
    let implementation = implementation?;
    let trait_path = implementation.trait_.as_ref()?;
    let trait_id = context.resolved.resolved(trait_path.span)?;
    let owner = context.functions.impl_owner(&implementation.target)?;
    let selected = context
        .functions
        .get_trait_associated(owner, trait_id, &function.name.text)?;
    if !std::ptr::eq(selected, function) {
        return None;
    }
    let layout = process_layout_for_type(target, span, context)?;
    let width = layout.packed_width().filter(|width| *width != 0)?;
    let callee = push_value(
        span,
        None,
        None,
        // Its consumer selects by the same identities.
        ProcessValueKind::Associated {
            owner: Some(owner),
            trait_: Some(trait_id),
            name: function.name.text.clone(),
            self_type: None,
        },
        context,
    );
    let id = push_value(
        span,
        Some(target.clone()),
        Some(width),
        ProcessValueKind::Call {
            callee,
            type_arguments: Vec::new(),
            arguments: Vec::new(),
            bang: false,
        },
        context,
    );
    context.process_ir.value_layouts[id.0 as usize] = Some(layout);
    Some(id)
}

pub(super) fn unsupported(
    span: crate::diag::Span,
    target: &crate::types::Ty,
    context: &mut LoweringContext<'_>,
) -> ProcessValueId {
    context.rejected.borrow_mut().push(
        crate::diag::Diagnostic::error(
            "the selected Default implementation cannot be lowered in this context",
        )
        .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
        .at(span),
    );
    unsupported_process_value(span, Some(target), context)
}
