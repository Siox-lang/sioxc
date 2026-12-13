//! User vector families. `struct Word([Logic]);` is sized as `unsigned` is,
//! `Word<8>`, wherever `Word` is declared; the parser reads `unsigned<8>`
//! itself, and this pass, once every module is loaded, reads a user family's
//! `Word<8>` the same way. `Word<8>` would be an array of unsized words.
use crate::diag::{Diagnostic, DiagnosticSink, Span};
use crate::syntax::ast::*;
use crate::syntax::walk::{visit_item, Visit};
use std::collections::HashSet;

/// Read `Family<N>` as the family's bounds, and report `[Family; N]`.
pub fn normalize(modules: &mut [Module], sink: &mut DiagnosticSink) {
    let last = |ty: &Type| match ty {
        Type::Path(path) => path.segments.last().map(|segment| segment.text.clone()),
        _ => None,
    };
    let mut families: HashSet<String> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            // `unsigned` and `signed` the parser reads itself.
            Item::Struct(family)
                if family.fields.is_empty()
                    && family.params.params.is_empty()
                    && !matches!(family.name.text.as_str(), "unsigned" | "signed")
                    && matches!(family.base, Some(Type::Indexed { index: None, .. })) =>
            {
                Some(family.name.text.clone())
            }
            _ => None,
        })
        .collect();
    // ponytail: families by name across every module, as the parser's per-file
    // list is; a same-named non-family elsewhere reads as one. Key by
    // declaration if that collides.
    // A family's derivation (`struct Derived(Word);`), alias or renamed
    // import (`use Imported = a::Word;`) is one too.
    loop {
        let before = families.len();
        for item in modules.iter().flat_map(|module| &module.items) {
            let (name, of) = match item {
                Item::Struct(derived) if derived.fields.is_empty() => (
                    Some(derived.name.text.clone()),
                    derived.base.as_ref().and_then(last),
                ),
                Item::Using(Using {
                    kind: UsingKind::Alias { name, ty, .. },
                    ..
                }) => (Some(name.text.clone()), last(ty)),
                Item::Using(Using {
                    kind: UsingKind::Import { names, .. },
                    ..
                }) => {
                    for import in names {
                        if let Some(local) = &import.local {
                            if families.contains(&import.name.text) {
                                families.insert(local.text.clone());
                            }
                        }
                    }
                    (None, None)
                }
                _ => (None, None),
            };
            if let (Some(name), Some(of)) = (name, of) {
                if families.contains(&of) {
                    families.insert(name);
                }
            }
        }
        if families.len() == before {
            break;
        }
    }
    if families.is_empty() {
        return;
    }
    struct Sizes<'a> {
        families: &'a HashSet<String>,
        unsized_arrays: Vec<Span>,
    }
    impl Sizes<'_> {
        fn is_family(&self, ty: &Type) -> bool {
            matches!(ty, Type::Path(path) if path
                .segments
                .last()
                .is_some_and(|last| self.families.contains(&last.text)))
        }
    }
    impl Visit for Sizes<'_> {
        fn expr(&mut self, _: &mut Expr) -> bool {
            true
        }
        fn ty(&mut self, ty: &mut Type) {
            match ty {
                Type::Generic { base, args, span } if self.is_family(base) => {
                    let index = match args.as_slice() {
                        [GenericArg::Positional(value)] => value.clone(),
                        [GenericArg::PositionalType(Type::Path(path))] => Expr::Path(path.clone()),
                        _ => return,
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
                } if self.is_family(base) => self.unsized_arrays.push(*span),
                _ => {}
            }
        }
    }
    let mut sizes = Sizes {
        families: &families,
        unsized_arrays: Vec::new(),
    };
    for module in modules.iter_mut() {
        for item in &mut module.items {
            visit_item(item, &mut sizes);
        }
    }
    for span in sizes.unsized_arrays {
        sink.emit(
            Diagnostic::error("an array of vectors needs their width")
                .with_code(crate::diag::codes::RETIRED_ARRAY_SUFFIX)
                .at(span)
                .help("a vector family's width goes in angle brackets: `Word<8>`, or `[Word<8>; N]` for an array"),
        );
    }
}
