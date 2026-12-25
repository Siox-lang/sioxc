use super::*;

fn inspect(sources: &[&str], query: impl FnOnce(&mut Checker<'_>, &[Module])) {
    let mut sink = DiagnosticSink::new();
    let modules = sources
        .iter()
        .enumerate()
        .map(|(index, source)| crate::syntax::parse_module(FileId(index as u32), source, &mut sink))
        .collect();
    let mut modules = with_core(modules, &mut sink);
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    query(&mut checker, &modules);
}

fn attribute(expression: &Expr) -> (&Expr, &Ident, Span) {
    let Expr::SysAttr { base, attr, span } = expression else {
        panic!("source attribute")
    };
    (base, attr, *span)
}

#[test]
fn type_attributes_select_the_applied_receiver_and_result_type() {
    let source = "module applied;
        struct Packet<T, N: integer> { pub items: [T; N] }
        impl<T, N: integer> Packet<T, N> { pub attr initial: T = 0; }
        struct Other<T, N: integer> { pub items: [T; N] }
        impl<T, N: integer> Other<T, N> { pub attr other: T = 0; }
        fn probe(a: Packet<integer, 4>, b: Packet<integer, 8>, c: Packet<real, 4>,
                 d: Other<integer, 4>) {}";
    inspect(&[source], |checker, modules| {
        let probe = modules[0]
            .items
            .iter()
            .find_map(|item| match item {
                Item::Fn(function) if function.name.text == "probe" => Some(function),
                _ => None,
            })
            .unwrap();
        let receivers = probe
            .params
            .iter()
            .map(|param| checker.ast_ty(param.ty.as_ref().unwrap()))
            .collect::<Vec<_>>();
        let (small, _, small_ty) = checker.select_type_attr(&receivers[0], "initial").unwrap();
        let (large, _, large_ty) = checker.select_type_attr(&receivers[1], "initial").unwrap();
        assert_eq!(
            small, large,
            "applications share their original nominal owner"
        );
        assert_eq!((small_ty, large_ty), (Ty::Integer, Ty::Integer));
        assert!(checker.select_type_attr(&receivers[3], "initial").is_none());
        assert!(checker.select_type_attr(&receivers[2], "other").is_none());
        assert_eq!(
            checker
                .select_type_attr(&receivers[0], "initial")
                .unwrap()
                .2,
            Ty::Integer
        );
        assert_eq!(
            checker
                .select_type_attr(&receivers[2], "initial")
                .unwrap()
                .2,
            Ty::Real
        );
    });
}

#[test]
fn type_attribute_contracts_borrow_original_declarations_and_keep_reads_independent() {
    let mut sources = [
        "module left; pub struct Token {} impl Token { pub attr mark: integer = 19; }
         fn probe(value: Token) -> integer { let first: integer = value::mark; return value::mark; }",
        "module right; pub struct Token {} impl Token { pub attr mark: integer = 31; }
         fn probe(value: Token) -> integer { let first: integer = value::mark; return value::mark; }",
    ];
    for _ in 0..2 {
        inspect(&sources, |checker, modules| {
            for module in modules
                .iter()
                .filter(|module| matches!(module.path.segments[0].text.as_str(), "left" | "right"))
            {
                let function = module
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Item::Fn(function) => Some(function),
                        _ => None,
                    })
                    .unwrap();
                let declaration = module
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Item::Impl(implementation) => {
                            implementation.items.iter().find_map(|item| match item {
                                ImplItem::Attr(declaration) => Some(declaration),
                                _ => None,
                            })
                        }
                        _ => None,
                    })
                    .unwrap();
                let symbol = HashMap::from([(
                    "value".to_string(),
                    checker.ast_ty(function.params[0].ty.as_ref().unwrap()),
                )]);
                let body = function.body.as_ref().unwrap();
                let Stmt::Let(first) = &body.stmts[0] else {
                    panic!("first read")
                };
                let Stmt::Return {
                    value: Some(last), ..
                } = &body.stmts[1]
                else {
                    panic!("second read")
                };
                let mut spans = Vec::new();
                for expression in [first.value.as_ref().unwrap(), last] {
                    let (base, name, span) = attribute(expression);
                    let (owner, borrowed, _) =
                        checker.type_attr(base, &name.text, &symbol).unwrap();
                    assert!(std::ptr::eq(borrowed, declaration));
                    // The declaration borrow must not prevent recording a checked read.
                    checker.check_type_attr_read(owner, borrowed, span, None);
                    let materialized = checker.type_attr_reads.get(&span).unwrap();
                    assert!(!std::ptr::eq(
                        materialized,
                        declaration.default.as_ref().unwrap()
                    ));
                    let Expr::Int { text, .. } = materialized else {
                        panic!("shape value")
                    };
                    assert_eq!(
                        text,
                        if module.path.segments[0].text == "left" {
                            "19"
                        } else {
                            "31"
                        }
                    );
                    spans.push(span);
                }
                assert_ne!(spans[0], spans[1]);
                assert!(!std::ptr::eq(
                    &checker.type_attr_reads[&spans[0]],
                    &checker.type_attr_reads[&spans[1]]
                ));
            }
            assert!(
                !checker.sink.has_errors(),
                "{:?}",
                checker.sink.diagnostics()
            );
        });
        sources.reverse();
    }
}

#[test]
fn borrowed_type_attributes_preserve_private_and_self_contexts() {
    inspect(
        &["module privacy;
        struct Token {} impl Token {
            attr hidden: integer = 7;
            pub static fn inside() -> integer { return Self::hidden; }
        }
        fn outside(value: Token) -> integer { return value::hidden; }"],
        |checker, modules| {
            let module = modules
                .iter()
                .find(|module| module.path.segments[0].text == "privacy")
                .unwrap();
            let implementation = module
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Impl(implementation) => Some(implementation),
                    _ => None,
                })
                .unwrap();
            let declaration = implementation
                .items
                .iter()
                .find_map(|item| match item {
                    ImplItem::Attr(declaration) => Some(declaration),
                    _ => None,
                })
                .unwrap();
            let inside = implementation
                .items
                .iter()
                .find_map(|item| match item {
                    ImplItem::Fn(function) => Some(function),
                    _ => None,
                })
                .unwrap();
            let outside = module
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Fn(function) => Some(function),
                    _ => None,
                })
                .unwrap();
            let symbol = HashMap::from([(
                "value".to_string(),
                checker.ast_ty(outside.params[0].ty.as_ref().unwrap()),
            )]);
            let returned = |function: &FnDecl| {
                let Stmt::Return {
                    value: Some(value), ..
                } = &function.body.as_ref().unwrap().stmts[0]
                else {
                    panic!("source read")
                };
                attribute(value).2
            };
            let Stmt::Return {
                value: Some(value), ..
            } = &outside.body.as_ref().unwrap().stmts[0]
            else {
                panic!("outside")
            };
            let (base, name, span) = attribute(value);
            let (owner, borrowed, _) = checker.type_attr(base, &name.text, &symbol).unwrap();
            assert!(std::ptr::eq(borrowed, declaration));
            checker.check_type_attr_read(owner, borrowed, span, None);
            assert_eq!(
                checker.sink.diagnostics().last().unwrap().code,
                Some(codes::PRIVATE_MEMBER)
            );
            let count = checker.sink.diagnostics().len();
            let previous = checker.current_impl_target.replace(Some(Ty::named(owner)));
            let Stmt::Return {
                value: Some(value), ..
            } = &inside.body.as_ref().unwrap().stmts[0]
            else {
                panic!("inside")
            };
            let (base, name, span) = attribute(value);
            let (owner, borrowed, _) = checker
                .type_attr(base, &name.text, &HashMap::new())
                .unwrap();
            assert!(std::ptr::eq(borrowed, declaration));
            checker.check_type_attr_read(owner, borrowed, span, None);
            assert_eq!(checker.sink.diagnostics().len(), count);
            checker.current_impl_target.replace(previous);
            assert_ne!(returned(inside), returned(outside));
        },
    );
}
