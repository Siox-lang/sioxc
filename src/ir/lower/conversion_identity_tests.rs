//! Process conversion bodies are selected by resolved owners, not names.

use super::*;

#[test]
fn process_conversion_bodies_keep_aliased_owners_and_array_rank() {
    let left = "module left; pub enum Code { On, Off }
        type Alias = Code;
        impl From<[Alias; 2]> for integer {
            static fn from(value: [Alias; 2]) -> integer { return 11; }
        }";
    let right = "module right; pub enum Code { On, Off }";
    for (first, second) in [(left, right), (right, left)] {
        let mut sink = DiagnosticSink::new();
        let mut modules = [first, second]
            .into_iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(crate::diag::FileId(index as u32), source, &mut sink)
            })
            .collect::<Vec<_>>();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut lowering = Lowering::new(&mut sink, &resolved);
        let _ = lowering.collect(&modules);
        let array = |elem| crate::types::Ty::Array {
            elem: Box::new(elem),
            len: 2,
            family: None,
            low: 0,
        };
        for module in &modules {
            let ast::Item::Enum(declaration) = &module.items[0] else {
                panic!("enum")
            };
            let owner = resolved.declared(declaration.name.span).unwrap();
            let source = crate::types::Ty::named(owner);
            let target = crate::types::Ty::Integer;
            assert_eq!(
                lowering
                    .free_fns
                    .get_conversion(&target, &array(source.clone()))
                    .is_some(),
                module.path.segments[0].text == "left"
            );
            assert!(lowering.free_fns.get_conversion(&target, &source).is_none());
            assert!(lowering
                .free_fns
                .get_conversion(&target, &array(array(source)))
                .is_none());
        }
    }
}
