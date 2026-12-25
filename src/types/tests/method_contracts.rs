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

#[test]
fn collected_methods_borrow_original_signatures_and_implementation_contexts() {
    let declaration = "pub trait Defaulted<N: integer> {
        fn inherited(value: integer) -> integer { return value; }
    }";
    let implementation = "impl Defaulted<9> for Owner {}";
    for reversed in [false, true] {
        let (first, last) = if reversed {
            (implementation, declaration)
        } else {
            (declaration, implementation)
        };
        let source = format!(
            "module contracts;
            struct Owner {{}}
            impl Owner {{
                fn own(value: integer) -> integer {{ return value; }}
                pub static fn associated(value: real) -> real {{ return value; }}
            }}
            {first} {last}"
        );
        inspect(&[&source], |checker, modules| {
            let owner = checker
                .declarations
                .structures()
                .find(|(_, declaration)| declaration.name.text == "Owner")
                .unwrap()
                .0;
            let owner = (owner, None);
            for item in modules.iter().flat_map(|module| &module.items) {
                let Item::Impl(implementation) = item else {
                    continue;
                };
                if checker.type_owner(&implementation.target) != Some(owner) {
                    continue;
                }
                for item in &implementation.items {
                    let ImplItem::Fn(function) = item else {
                        continue;
                    };
                    let key = (Some(owner), function.name.text.clone());
                    let method = checker.methods[&key];
                    assert!(std::ptr::eq(method.function, function));
                    assert!(std::ptr::eq(method.implementation, implementation));
                    assert_eq!(
                        method.has_receiver(),
                        function.params.iter().any(|p| p.is_self)
                    );
                    for (actual, original) in method
                        .parameters()
                        .zip(function.params.iter().filter(|p| !p.is_self))
                    {
                        assert!(std::ptr::eq(actual, original));
                    }
                    assert!(checker.method_overloads[&key].iter().any(|overload| {
                        std::ptr::eq(overload.function, function)
                            && std::ptr::eq(overload.implementation, implementation)
                    }));
                }
                if implementation.trait_.is_some() {
                    let id = checker
                        .resolved
                        .resolved(implementation.trait_.as_ref().unwrap().span)
                        .unwrap();
                    let declaration = checker.declarations.trait_decl(id).unwrap();
                    let method = checker.methods[&(Some(owner), "inherited".to_string())];
                    assert!(std::ptr::eq(method.function, &declaration.items[0]));
                    assert!(std::ptr::eq(method.implementation, implementation));
                    assert_eq!(method.implementation.trait_args.len(), 1);
                    assert_eq!(method.parameters().count(), 1);
                    assert!(method.has_receiver());
                }
            }
        });
    }
}

#[test]
fn explicit_method_contracts_beat_defaults_without_mixing_signature_facts() {
    let declaration = "pub trait Defaulted {
        fn shared(value: integer) -> integer { return value; }
    } impl Defaulted for Owner {}";
    let inherent = "impl Owner {
        pub static fn shared(value: real) -> real { return value; }
    }";
    for reversed in [false, true] {
        let (first, last) = if reversed {
            (inherent, declaration)
        } else {
            (declaration, inherent)
        };
        let source = format!("module priority; struct Owner {{}} {first} {last}");
        inspect(&[&source], |checker, modules| {
            let implementation = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| match item {
                    Item::Impl(implementation)
                        if implementation.trait_.is_none()
                            && checker.type_key(&implementation.target).as_deref()
                                == Some("priority::Owner") =>
                    {
                        Some(implementation)
                    }
                    _ => None,
                })
                .unwrap();
            let ImplItem::Fn(function) = &implementation.items[0] else {
                panic!("method")
            };
            let key = (
                checker.type_owner(&implementation.target),
                "shared".to_string(),
            );
            let selected = checker.methods[&key];
            assert!(std::ptr::eq(selected.function, function));
            assert!(std::ptr::eq(selected.implementation, implementation));
            assert!(!selected.has_receiver());
            assert_eq!(selected.parameters().count(), 1);
            assert!(std::ptr::eq(
                selected.function.ret.as_ref().unwrap(),
                function.ret.as_ref().unwrap()
            ));
            assert_eq!(checker.method_overloads[&key].len(), 1);
        });
    }
}

#[test]
fn borrowed_method_visibility_keeps_original_trait_and_type_boundaries() {
    let provider = "module provider;
        pub struct Owner {}
        trait Hidden { fn hidden() -> integer { return 1; } }
        pub trait Visible { fn visible() -> integer { return 2; } }
        impl Hidden for Owner {}
        impl Visible for Owner {}
        impl Owner {
            fn own_hidden() -> integer { return 3; }
            pub fn own_visible() -> integer { return 4; }
        }";
    let consumer = "module consumer; fn caller() {}";
    inspect(&[provider, consumer], |checker, modules| {
        let caller = modules
            .iter()
            .flat_map(|module| &module.items)
            .find_map(|item| match item {
                Item::Fn(function) if function.name.text == "caller" => Some(function.name.span),
                _ => None,
            })
            .unwrap();
        let owner = checker
            .declarations
            .structures()
            .find(|(_, declaration)| declaration.name.text == "Owner")
            .unwrap()
            .0;
        let key = |name: &str| (Some((owner, None)), name.to_string());
        assert!(checker.check_method_visibility(&key("visible"), caller));
        assert!(checker.check_method_visibility(&key("own_visible"), caller));
        assert!(!checker.check_method_visibility(&key("hidden"), caller));
        let hidden = modules
            .iter()
            .flat_map(|module| &module.items)
            .find_map(|item| match item {
                Item::Trait(declaration) if declaration.name.text == "Hidden" => Some(declaration),
                _ => None,
            })
            .unwrap();
        let diagnostic = checker.sink.diagnostics().last().unwrap();
        assert_eq!(diagnostic.code, Some(codes::PRIVATE_MEMBER));
        assert!(diagnostic
            .labels
            .iter()
            .any(|label| label.span == hidden.name.span));
        assert!(!checker.check_method_visibility(&key("own_hidden"), caller));
        let own = checker.methods[&key("own_hidden")].function.name.span;
        assert!(checker
            .sink
            .diagnostics()
            .last()
            .unwrap()
            .labels
            .iter()
            .any(|label| label.span == own));

        // Same module is insufficient without the owning implementation context.
        assert!(!checker.check_method_visibility(&key("own_hidden"), own));
        checker.current_self_ty.replace(Some(Ty::named(owner)));
        checker.current_impl_owner.replace(Some((owner, None)));
        assert!(checker.check_method_visibility(&key("own_hidden"), own));
        assert!(!checker.check_method_visibility(&key("own_hidden"), caller));
    });
}
