//! A module as it was parsed, without the bodies.

use std::collections::HashMap;

use crate::diag::Span;
use crate::syntax::ast::*;
use crate::syntax::macros;

/// What the passes before resolution take from *another* module: its macros and macro
/// calls, imports, declarations, and the members of its impls. Of a body they only ask
/// whether a function assigns its parameters.
pub(crate) fn outline(module: &Module) -> Module {
    // Where the bodies that are left out are, in order.
    let mut left_out: Vec<(u32, u32)> = Vec::new();
    let mut leave_out = |span: Span| left_out.push((span.start, span.end));
    let items = (module.items.iter())
        .map(|item| match item {
            Item::Fn(function) => {
                if !macros::assigned_parameters(function).is_empty()
                    || calls_macro(function, &module.macro_args)
                {
                    return item.clone();
                }
                leave_out(function.span);
                Item::Fn(function_head(function))
            }
            Item::Impl(implementation) => {
                let members = implementation.items.iter().filter_map(|member| {
                    Some(match member {
                        ImplItem::Fn(function) => {
                            leave_out(function.span);
                            ImplItem::Fn(function_head(function))
                        }
                        ImplItem::Process(ProcessDecl { span, .. })
                        | ImplItem::Block(ImplBlock { span, .. }) => {
                            leave_out(*span);
                            return None;
                        }
                        ImplItem::Stmt(statement) => {
                            leave_out(stmt_span(statement));
                            return None;
                        }
                        ImplItem::Const(_)
                        | ImplItem::Type { .. }
                        | ImplItem::Let(_)
                        | ImplItem::ModeField { .. }
                        | ImplItem::Attr(_)
                        | ImplItem::AttrBinding(_) => member.clone(),
                    })
                });
                Item::Impl(ImplDecl {
                    items: members.collect(),
                    attrs: implementation.attrs.clone(),
                    params: implementation.params.clone(),
                    trait_: implementation.trait_.clone(),
                    trait_args: implementation.trait_args.clone(),
                    target: implementation.target.clone(),
                    associated: implementation.associated.clone(),
                    span: implementation.span,
                })
            }
            item => item.clone(),
        })
        .collect();
    let needed = |call: &Span| {
        let before = left_out.partition_point(|(start, _)| *start <= call.start);
        before == 0 || left_out[before - 1].1 < call.end
    };
    let calls = module.macro_args.iter().filter(|(call, _)| needed(call));
    Module {
        path: module.path.clone(),
        items,
        lints: Vec::new(),
        span: module.span,
        macro_args: calls.map(|(call, given)| (*call, given.clone())).collect(),
        derived_files: module.derived_files.clone(),
        block_uses: module.block_uses.clone(),
    }
}

/// A macro may expand to an assignment.
fn calls_macro<T>(function: &FnDecl, calls: &HashMap<Span, T>) -> bool {
    let body = function.span;
    !function.params.is_empty()
        && (calls.keys())
            .any(|call| call.file == body.file && body.start <= call.start && call.end <= body.end)
}

fn function_head(function: &FnDecl) -> FnDecl {
    FnDecl {
        is_pub: function.is_pub,
        name: function.name.clone(),
        generics: function.generics.clone(),
        params: function.params.clone(),
        ret: function.ret.clone(),
        body: function.body.as_ref().map(|body| Block {
            stmts: Vec::new(),
            span: body.span,
        }),
        span: function.span,
        inline: function.inline,
        track_caller: function.track_caller,
        is_static: function.is_static,
    }
}
