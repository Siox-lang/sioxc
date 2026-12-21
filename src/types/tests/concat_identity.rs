use super::*;

#[test]
fn concatenation_uses_selected_family_element_without_logic_name_fallback() {
    let mut sources = [
        "module wire;
         pub enum Digit { Zero, One }
         impl core::ops::LogicEncoding for Digit {
             fn to_bool() -> core::primitive::Bool {
                 return match self { Digit::Zero => false, _ => true };
             }
             fn is_binary() -> core::primitive::Bool { return true; }
             fn is_high_impedance() -> core::primitive::Bool { return false; }
             fn to_x01() -> Self { return self; }
         }",
        "module std::bits;
         #[vector] pub struct Word([wire::Digit]);
         attr lang for Word = \"packed_word\";",
        "module std::decoy;
         pub enum Logic { Wrong, Other }
         #[vector] pub struct unsigned([Logic]);",
        "module client;
         fn scalar(a: wire::Digit, b: wire::Digit) -> std::bits::Word<2> { return { a, b }; }
         fn vectors(a: std::bits::Word<2>, b: std::bits::Word<3>)
             -> std::bits::Word<5> { return { a, b }; }
         fn resized(a: integer) -> [wire::Digit; 3] { return resize(a, 3); }",
    ];
    for _ in 0..2 {
        let mut sink = DiagnosticSink::new();
        let modules = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        let mut modules = with_core(modules, &mut sink);
        let file = FileId(
            modules
                .iter()
                .map(|module| module.span.file.0)
                .max()
                .unwrap()
                + 1,
        );
        for (index, source) in [
            include_str!("../../../core/attrs.siox"),
            include_str!("../../../core/ops.siox"),
        ]
        .iter()
        .enumerate()
        {
            modules.push(crate::syntax::parse_module(
                FileId(file.0 + index as u32),
                source,
                &mut sink,
            ));
        }
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        crate::resolve::attributes::attach(&mut modules, &resolved, &mut sink);
        crate::resolve::attributes::fold_reads(&mut modules, &resolved, &mut sink);
        crate::types::check(&modules, &resolved, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut checker = Checker::new(&mut sink, &resolved, &modules);
        checker.collect(&modules);
        let (family, expected) = checker.default_packed_word();
        assert_eq!(
            family.and_then(|family| resolved.qualified_name(family)),
            Some("std::bits::Word".to_string())
        );
        assert!(!matches!(expected, Ty::Error));
        let decoy = resolved
            .defs()
            .iter()
            .position(|def| def.module.as_deref() == Some("std::decoy") && def.name == "Logic")
            .map(|index| DefId(index as u32))
            .unwrap();
        assert_ne!(
            expected,
            Ty::named(decoy),
            "fixture must expose the removed guess"
        );
        for function in modules
            .iter()
            .filter(|module| module.path.segments[0].text == "client")
            .flat_map(|module| &module.items)
            .filter_map(|item| match item {
                Item::Fn(function) => Some(function),
                _ => None,
            })
        {
            let symbols = function
                .params
                .iter()
                .map(|parameter| {
                    (
                        parameter.name.as_ref().unwrap().text.clone(),
                        checker.ast_ty(parameter.ty.as_ref().unwrap()),
                    )
                })
                .collect();
            let Stmt::Return {
                value: Some(expression),
                ..
            } = &function.body.as_ref().unwrap().stmts[0]
            else {
                panic!("source concat")
            };
            let (expected_family, width) = match function.name.text.as_str() {
                "resized" => {
                    assert!(matches!(expression, Expr::Call { .. }));
                    (None, 3)
                }
                "scalar" => {
                    assert!(matches!(expression, Expr::Concat { .. }));
                    (family, 2)
                }
                _ => {
                    assert!(matches!(expression, Expr::Concat { .. }));
                    (family, 5)
                }
            };
            let Ty::Array {
                elem,
                family: selected,
                len,
                low,
            } = checker.type_of(expression, &symbols)
            else {
                panic!("concat array")
            };
            assert_eq!(*elem, expected);
            assert_eq!(selected, expected_family);
            assert_eq!(len, width);
            assert_eq!(low, 0);
            assert_eq!(
                checker.ast_ty(function.ret.as_ref().unwrap()),
                checker.type_of(expression, &symbols)
            );
        }
        assert!(
            !checker.sink.has_errors(),
            "{:?}",
            checker.sink.diagnostics()
        );
        sources.reverse();
    }
}
