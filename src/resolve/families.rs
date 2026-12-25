//! Resolve angle-bracket sizing of nominal vector families.

use super::{declarations::DeclarationIndex, DefId, DefKind, Resolved};
use crate::diag::{codes, Diagnostic, DiagnosticSink, Span};
use crate::syntax::ast::{Expr, GenericArg, Module, Type};
use crate::syntax::walk::{visit_item, Visit};
use std::collections::{HashMap, HashSet};

/// One resolution-local set for generic arity and the subsequent AST rewrite,
/// and the parameterless structs over an array that are not families (`struct
/// Word([Logic]);` without `#[vector]`), with the declaration span the
/// missing directive goes before.
pub(super) fn collect(
    resolved: &Resolved,
    modules: &[Module],
) -> (HashSet<DefId>, HashMap<DefId, Span>) {
    let declarations = DeclarationIndex::collect(resolved, modules);
    let plain = declarations
        .structures()
        .filter(|(_, declaration)| {
            !declaration.vector
                && declaration.params.params.is_empty()
                && matches!(declaration.fields.as_slice(), [field]
                    if field.name.text == "0"
                        && matches!(field.ty, Type::Indexed { vector: false, .. }))
        })
        .map(|(id, declaration)| (id, declaration.span))
        .collect();
    let mut families: HashSet<_> = declarations
        .structures()
        .filter_map(|(id, declaration)| {
            let base = declaration.base.as_ref()?;
            (declarations.vector_family(id)
                && declaration.params.params.is_empty()
                && matches!(
                    declarations.array_representation(base).as_deref(),
                    Some(Type::Indexed { index: None, .. })
                ))
            .then_some(id)
        })
        .collect();
    // Transparent aliases of a bare family keep its syntax. Aliases of
    // already-sized types, and ordinary aliases to arrays, do not.
    let aliases: Vec<_> = resolved
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.kind == DefKind::TypeAlias)
        .filter_map(|(index, _)| {
            let alias = DefId(index as u32);
            if declarations.alias_arity(alias)? != 0 {
                return None;
            }
            let target = declarations.normalize_type(declarations.alias_target(alias)?)?;
            let Type::Path(path) = target.as_ref() else {
                return None;
            };
            families
                .contains(&resolved.resolved(path.span)?)
                .then_some(alias)
        })
        .collect();
    families.extend(aliases);
    (families, plain)
}

fn argument_span(argument: &GenericArg) -> Span {
    match argument {
        GenericArg::Positional(value) | GenericArg::Named { value, .. } => {
            crate::syntax::ast::expr_span(value)
        }
        GenericArg::PositionalType(ty) | GenericArg::NamedType { ty, .. } => {
            crate::syntax::ast::type_span(ty)
        }
    }
}

/// Preserve source spans so the rewritten bound and its base keep their
/// original declaration references.
pub(super) fn normalize(
    modules: &mut [Module],
    resolved: &Resolved,
    families: &HashSet<DefId>,
    sink: &mut DiagnosticSink,
) {
    struct Sizes<'a> {
        resolved: &'a Resolved,
        families: &'a HashSet<DefId>,
        problems: Vec<(Span, bool)>,
    }

    impl Sizes<'_> {
        fn bare_family(&self, ty: &Type) -> bool {
            matches!(ty, Type::Path(path) if self.resolved.resolved(path.span)
                .is_some_and(|id| self.families.contains(&id)))
        }
    }

    impl Sizes<'_> {
        /// `Word<8>`, the head of a call or an attribute read, as the indexed
        /// form later stages read.
        fn head(&self, callee: &Expr, type_args: &[GenericArg], end: Span) -> Option<Expr> {
            let Expr::Path(path) = callee else {
                return None;
            };
            let family = self.resolved.resolved(path.span)?;
            if !self.families.contains(&family) {
                return None;
            }
            let index = match type_args {
                [GenericArg::Positional(value)] => value.clone(),
                [GenericArg::PositionalType(Type::Path(path))] => Expr::Path(path.clone()),
                _ => return None,
            };
            Some(Expr::Index {
                span: path.span.to(end),
                base: Box::new(callee.clone()),
                index: Box::new(index),
            })
        }
    }

    impl Visit for Sizes<'_> {
        fn expr(&mut self, expression: &mut Expr) -> bool {
            match expression {
                // `Word<8>::left`: the parser reads the applied type as a
                // call without arguments.
                Expr::SysAttr { base, .. } => {
                    if let Expr::Call {
                        callee,
                        type_args,
                        args,
                        span,
                        ..
                    } = base.as_ref()
                    {
                        if let Some(head) = self
                            .head(callee, type_args, *span)
                            .filter(|_| args.is_empty())
                        {
                            **base = head;
                        }
                    }
                }
                Expr::Call {
                    callee, type_args, ..
                } => {
                    let bound = type_args.first().map(argument_span);
                    if let Some(head) = bound.and_then(|bound| self.head(callee, type_args, bound))
                    {
                        **callee = head;
                        type_args.clear();
                    }
                }
                _ => {}
            }
            true
        }

        fn ty(&mut self, ty: &mut Type) {
            match ty {
                Type::Generic { base, args, span } if self.bare_family(base) => {
                    let index = match args.as_slice() {
                        [GenericArg::Positional(value)] => value.clone(),
                        [GenericArg::PositionalType(Type::Path(path))] => Expr::Path(path.clone()),
                        [_] => {
                            self.problems.push((*span, true));
                            return;
                        }
                        _ => return, // generic arity already diagnosed it
                    };
                    *ty = Type::Indexed {
                        base: base.clone(),
                        index: Some(Box::new(index)),
                        vector: true,
                        span: *span,
                    };
                }
                Type::Indexed {
                    base,
                    index: Some(_),
                    vector: false,
                    span,
                } if self.bare_family(base) => self.problems.push((*span, false)),
                _ => {}
            }
        }
    }

    let mut sizes = Sizes {
        resolved,
        families,
        problems: Vec::new(),
    };
    for module in modules {
        if resolved.is_imported(module) {
            continue;
        }
        for item in &mut module.items {
            visit_item(item, &mut sizes);
        }
    }
    for (span, argument) in sizes.problems {
        let diagnostic = if argument {
            Diagnostic::error("a vector family needs one positional width or range")
                .with_code(codes::TYPE_MISMATCH)
                .help("write `Word<8>` or `Word<7..0>`")
        } else {
            Diagnostic::error("an array of vectors needs their width")
                .with_code(codes::RETIRED_ARRAY_SUFFIX)
                .help("a vector family's width goes in angle brackets: `Word<8>`, or `[Word<8>; N]` for an array")
        };
        sink.emit(diagnostic.at(span));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::FileId;
    use crate::syntax::ast::{Item, UsingKind};

    #[test]
    fn family_sizing_uses_the_resolved_head_and_plain_arrays_keep_nesting() {
        let texts = [
            "module packed; #[vector] pub struct Word([integer]);",
            "module records; pub struct Word<T> { pub data: T }",
            "module consumer;
             type Packed = packed::Word;
             type Sized = Packed<4>;
             type Record = records::Word<integer>;
             type Text = [Char];
             type Labels = [Text; 5];
             type Invalid = [packed::Word; 2];",
        ];
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<_> = texts
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert_eq!(sink.error_count(), 1, "{:?}", sink.diagnostics());
        assert!(sink
            .diagnostics()
            .iter()
            .any(|d| d.code == Some(codes::RETIRED_ARRAY_SUFFIX)));
        let alias = |name| {
            modules[2]
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Using(using) => match &using.kind {
                        UsingKind::Alias {
                            name: alias, ty, ..
                        } if alias.text == name => Some(ty),
                        _ => None,
                    },
                    _ => None,
                })
                .unwrap()
        };
        assert!(matches!(alias("Sized"), Type::Indexed { vector: true, .. }));
        assert!(matches!(alias("Record"), Type::Generic { .. }));
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        let nested = declarations.normalize_type(alias("Labels")).unwrap();
        assert!(matches!(nested.as_ref(), Type::Indexed {
            vector: false, base, index: Some(_), ..
        } if matches!(base.as_ref(), Type::Indexed { index: None, vector: false, .. })));
    }
}
